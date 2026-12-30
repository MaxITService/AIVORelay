//! API key storage.
//!
//! On Windows, API keys are stored in the OS credential vault (Credential Manager),
//! unless a portable copy has opted into the plaintext `Data\api-keys.json` file.
//! On Linux and macOS they are stored in the app's settings store file, under a
//! dedicated entry that is separate from the serialized settings, matching upstream
//! Handy's plain settings-file storage.

use anyhow::{anyhow, Result};
use crate::managers::remote_stt_keys::shared::{self, KeyUse};
use log::{debug, warn};

const SERVICE_NAME: &str = "fi.maxits.aivorelay";

#[cfg(target_os = "windows")]
pub(crate) mod connector;

/// Key type prefix for credential storage
#[derive(Debug, Clone, Copy)]
pub enum KeyType {
    /// Post-processing LLM API key (per provider)
    PostProcess,
    /// AI Replace LLM API key (per provider)
    AiReplace,
    /// Voice Command LLM API key (per provider)
    VoiceCommand,
    /// Soniox cloud STT API key
    SonioxStt,
    /// Deepgram cloud STT API key
    DeepgramStt,
    /// Text-to-Speech API key stored separately per provider
    Tts,
    /// TTS LLM preprocessing API key stored separately per provider
    TtsLlm,
}

impl KeyType {
    fn prefix(&self) -> &'static str {
        match self {
            KeyType::PostProcess => "post_process_api_key",
            KeyType::AiReplace => "ai_replace_api_key",
            KeyType::VoiceCommand => "voice_command_api_key",
            KeyType::SonioxStt => "soniox_api_key",
            KeyType::DeepgramStt => "deepgram_api_key",
            KeyType::Tts => "tts_api_key",
            KeyType::TtsLlm => "tts_llm_api_key",
        }
    }

    /// Build the credential user/account name
    fn credential_name(&self, provider_id: Option<&str>) -> String {
        match provider_id {
            Some(id) => format!("{}_{}", self.prefix(), id),
            None => self.prefix().to_string(),
        }
    }
}

// ============================================================================
// Windows implementation using keyring crate
// ============================================================================

#[cfg(target_os = "windows")]
pub fn set_api_key(key_type: KeyType, provider_id: Option<&str>, key: &str) -> Result<()> {
    let credential_name = key_type.credential_name(provider_id);
    debug!("Storing API key in credential manager: {}", credential_name);
    set_named_key(&credential_name, key)
}

#[cfg(target_os = "windows")]
fn set_named_key(credential_name: &str, key: &str) -> Result<()> {
    if plaintext::set(credential_name, key)? {
        return Ok(());
    }

    let entry = keyring::Entry::new(SERVICE_NAME, credential_name)?;

    if key.trim().is_empty() {
        // If key is empty, delete the credential instead of storing empty string
        match entry.delete_password() {
            Ok(()) => {
                debug!("Deleted empty credential: {}", credential_name);
                Ok(())
            }
            Err(keyring::Error::NoEntry) => {
                // Already doesn't exist, that's fine
                Ok(())
            }
            Err(e) => Err(anyhow!("Failed to delete credential: {}", e)),
        }
    } else {
        entry
            .set_password(key)
            .map_err(|e| anyhow!("Failed to store API key: {}", e))
    }
}

#[cfg(target_os = "windows")]
pub fn get_api_key(key_type: KeyType, provider_id: Option<&str>) -> Result<String> {
    get_named_key(&key_type.credential_name(provider_id))
}

#[cfg(target_os = "windows")]
fn get_named_key(credential_name: &str) -> Result<String> {
    if let Some(key) = plaintext::get(credential_name)? {
        return Ok(key);
    }

    let entry = keyring::Entry::new(SERVICE_NAME, credential_name)?;
    match entry.get_password() {
        Ok(key) => Ok(key),
        Err(keyring::Error::NoEntry) => {
            // No credential stored - return empty string (not an error)
            Ok(String::new())
        }
        Err(e) => Err(anyhow!("Failed to read API key: {}", e)),
    }
}

// ============================================================================
// Windows portable opt-in: plaintext key file in the portable Data folder
// ============================================================================

/// Opt-in plaintext key storage for portable Windows copies.
///
/// While switched on and the portable Data folder is active, every key read and
/// write goes to `api-keys.json` (in the Data folder or a folder the user chose)
/// instead of Credential Manager. An unreadable or missing file is an error, never
/// a silent fallback to Credential Manager.
#[cfg(target_os = "windows")]
pub mod plaintext {
    use anyhow::{anyhow, bail, Context, Result};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    pub const FILE_NAME: &str = "api-keys.json";
    /// Lives in the Data folder. Its existence switches plaintext storage on; it
    /// records the folder holding the key file (`null` = the Data folder itself).
    const LOCATION_FILE_NAME: &str = "api-keys-location.json";

    static LOCK: Mutex<()> = Mutex::new(());

    #[derive(serde::Serialize, serde::Deserialize, Default)]
    struct Location {
        /// Relative paths are resolved against the portable app folder, so a
        /// location inside that folder travels with it.
        folder: Option<String>,
    }

    pub struct PlaintextKeyStorageStatus {
        pub available: bool,
        pub enabled: bool,
        /// The key file in use, or the default one while switched off.
        pub path: Option<String>,
        pub default_path: Option<String>,
        pub custom_location: bool,
        /// Switched on, but the key file cannot be found (for example a removed drive).
        pub missing: bool,
        /// Switched on, but the location file cannot be read.
        pub problem: Option<String>,
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn data_dir() -> Option<&'static PathBuf> {
        crate::portable::data_dir()
    }

    fn exists(path: &Path) -> Result<bool> {
        path.try_exists()
            .with_context(|| format!("Cannot check {}", path.display()))
    }

    fn resolve_folder(data_dir: &Path, folder: Option<&str>) -> PathBuf {
        match folder {
            None => data_dir.to_path_buf(),
            Some(folder) => {
                let folder = Path::new(folder);
                if folder.is_absolute() {
                    folder.to_path_buf()
                } else {
                    data_dir.parent().unwrap_or(data_dir).join(folder)
                }
            }
        }
    }

    fn read_location(data_dir: &Path) -> Result<Option<Location>> {
        let path = data_dir.join(LOCATION_FILE_NAME);
        if !exists(&path)? {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("Cannot read {}", path.display()))?;
        serde_json::from_str(&text)
            .map(Some)
            .with_context(|| format!("{} is not valid JSON", path.display()))
    }

    /// The key file while plaintext storage is on.
    fn active_path() -> Result<Option<PathBuf>> {
        let Some(data_dir) = data_dir() else {
            return Ok(None);
        };
        let Some(location) = read_location(data_dir)? else {
            return Ok(None);
        };
        let path = resolve_folder(data_dir, location.folder.as_deref()).join(FILE_NAME);
        if !exists(&path)? {
            bail!(
                "API key file {} was not found. Make the folder available again, or move keys back to Windows Credential Manager in Settings",
                path.display()
            );
        }
        Ok(Some(path))
    }

    fn read_map(path: &Path) -> Result<BTreeMap<String, String>> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("Cannot read API key file {}", path.display()))?;
        // A healthy file always holds at least `{}`; an empty one means it was
        // truncated, so report it instead of treating it as "no keys".
        if text.trim().is_empty() {
            bail!("API key file {} is empty or damaged", path.display());
        }
        serde_json::from_str(&text)
            .with_context(|| format!("API key file {} is not valid JSON", path.display()))
    }

    fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
        use std::io::Write;
        let text = serde_json::to_string_pretty(value)?;
        let temp = path.with_extension("json.tmp");
        let written = std::fs::File::create(&temp).and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written {
            let _ = std::fs::remove_file(&temp);
            return Err(error).with_context(|| format!("Cannot write {}", temp.display()));
        }
        if let Err(error) = std::fs::rename(&temp, path) {
            let _ = std::fs::remove_file(&temp);
            return Err(error).with_context(|| format!("Cannot replace {}", path.display()));
        }
        Ok(())
    }

    /// Returns `None` when plaintext storage is off, so the caller uses Credential Manager.
    pub fn get(credential_name: &str) -> Result<Option<String>> {
        let _guard = lock();
        let Some(path) = active_path()? else {
            return Ok(None);
        };
        Ok(Some(
            read_map(&path)?
                .get(credential_name)
                .cloned()
                .unwrap_or_default(),
        ))
    }

    /// Returns `false` when plaintext storage is off. An empty key removes the entry.
    pub fn set(credential_name: &str, key: &str) -> Result<bool> {
        let _guard = lock();
        let Some(path) = active_path()? else {
            return Ok(false);
        };
        let mut map = read_map(&path)?;
        let changed = if key.trim().is_empty() {
            map.remove(credential_name).is_some()
        } else {
            map.insert(credential_name.to_string(), key.to_string()).as_deref() != Some(key)
        };
        if changed {
            write_json(&path, &map)?;
        }
        Ok(true)
    }

    pub fn status() -> Result<PlaintextKeyStorageStatus> {
        let _guard = lock();
        let Some(data_dir) = data_dir() else {
            return Ok(PlaintextKeyStorageStatus {
                available: false,
                enabled: false,
                path: None,
                default_path: None,
                custom_location: false,
                missing: false,
                problem: None,
            });
        };
        let default_path = data_dir.join(FILE_NAME);
        let location = match read_location(data_dir) {
            Ok(location) => location,
            Err(error) => {
                return Ok(PlaintextKeyStorageStatus {
                    available: true,
                    enabled: true,
                    path: None,
                    default_path: Some(default_path.display().to_string()),
                    custom_location: false,
                    missing: true,
                    problem: Some(format!("{error:#}")),
                })
            }
        };
        let folder = location.as_ref().and_then(|location| location.folder.as_deref());
        let path = resolve_folder(data_dir, folder).join(FILE_NAME);
        let missing = location.is_some() && !exists(&path)?;
        Ok(PlaintextKeyStorageStatus {
            available: true,
            enabled: location.is_some(),
            path: Some(path.display().to_string()),
            default_path: Some(default_path.display().to_string()),
            custom_location: folder.is_some(),
            missing,
            problem: None,
        })
    }

    /// Keep the browser pairing across the switch. Provider API keys are
    /// never copied from Credential Manager into the plaintext file.
    pub fn enable(app: &tauri::AppHandle, folder: Option<&str>) -> Result<()> {
        let data_dir = data_dir().ok_or_else(|| {
            anyhow!("Plaintext API key storage is available only in the portable Data folder mode")
        })?;
        let account = super::connector::saved_account(app)?;
        let _credentials = crate::managers::remote_stt_keys::lock_credential_mutations();
        {
            let _guard = lock();
            enable_in(data_dir, folder, account.as_deref(), &KeyringVault)?;
        }
        // A disabled Windows vault may have left an existing pairing in
        // settings. Now that the file is active we can migrate it immediately.
        if account.is_none() {
            let settings = crate::settings::get_settings(app);
            if crate::managers::connector::has_connector_password(&settings) {
                migrate_after_enable(data_dir, || {
                    crate::settings::write_connector_settings(app, settings)
                })?;
            }
        }
        Ok(())
    }

    fn migrate_after_enable(data_dir: &Path, migrate: impl FnOnce() -> Result<(), String>) -> Result<()> {
        if let Err(error) = migrate() {
            // The caller holds the credential mutation lock. Restore the
            // switch without importing or deleting an existing portable file.
            let _guard = lock();
            std::fs::remove_file(data_dir.join(LOCATION_FILE_NAME))
                .with_context(|| format!("{error}. Could not undo the storage switch"))?;
            bail!("{error}");
        }
        Ok(())
    }

    fn enable_in(
        data_dir: &Path,
        folder: Option<&str>,
        connector: Option<&str>,
        vault: &dyn Vault,
    ) -> Result<()> {
        if read_location(data_dir)?.is_some() {
            bail!("Plaintext API key storage is already on");
        }
        let folder = folder.map(str::trim).filter(|folder| !folder.is_empty());
        let stored_folder = match folder {
            None => None,
            Some(folder) => {
                let folder = PathBuf::from(folder);
                if !folder.is_absolute() {
                    bail!("Choose a full folder path for the API key file");
                }
                if !folder.is_dir() {
                    bail!("Folder {} does not exist", folder.display());
                }
                // Inside the portable app folder, store a relative path so the
                // location keeps working after the folder is moved.
                // Canonical forms make the comparison immune to drive-letter and
                // folder-name case differences.
                let app_dir = data_dir.parent().unwrap_or(data_dir);
                let canonical_folder = folder.canonicalize().unwrap_or_else(|_| folder.clone());
                let canonical_app_dir =
                    app_dir.canonicalize().unwrap_or_else(|_| app_dir.to_path_buf());
                let stored = match canonical_folder.strip_prefix(&canonical_app_dir) {
                    Ok(relative) if relative.as_os_str().is_empty() => ".".to_string(),
                    Ok(relative) => relative.display().to_string(),
                    Err(_) => folder.display().to_string(),
                };
                let points_to_data_dir = matches!(
                    (
                        resolve_folder(data_dir, Some(&stored)).canonicalize(),
                        data_dir.canonicalize(),
                    ),
                    (Ok(chosen), Ok(data)) if chosen == data
                );
                (!points_to_data_dir).then_some(stored)
            }
        };
        let path = resolve_folder(data_dir, stored_folder.as_deref()).join(FILE_NAME);
        let previous = if exists(&path)? {
            Some(read_map(&path)?)
        } else {
            None
        };
        let mut map = previous.clone().unwrap_or_default();
        if let Some(name) = connector {
            if !map.contains_key(name) {
                let pair = vault.get(name)?
                    .context("Cannot read the browser connector password")?;
                map.insert(name.to_owned(), pair);
            }
        }
        if previous.as_ref() != Some(&map) {
            write_json(&path, &map)?;
        }
        let result = write_json(
            &data_dir.join(LOCATION_FILE_NAME),
            &Location {
                folder: stored_folder,
            },
        );
        if result.is_err() && previous.as_ref() != Some(&map) {
            if let Some(previous) = previous {
                write_json(&path, &previous)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
        result
    }

    /// Copies every stored key into Credential Manager, then deletes the key file
    /// and switches plaintext storage off. Nothing is deleted if any key cannot be
    /// written. If the key file is missing, storage is switched off without moving
    /// anything.
    pub fn disable() -> Result<()> {
        let _credentials = crate::managers::remote_stt_keys::lock_credential_mutations();
        let _guard = lock();
        let Some(data_dir) = data_dir() else {
            return Ok(());
        };
        disable_in(data_dir, &KeyringVault)
    }

    fn disable_in(data_dir: &Path, vault: &dyn Vault) -> Result<()> {
        let location_path = data_dir.join(LOCATION_FILE_NAME);
        let location = match read_location(data_dir) {
            Ok(Some(location)) => location,
            Ok(None) => return Ok(()),
            Err(error) => {
                // The key file's folder is unknown, so leave it untouched and only
                // drop the damaged switch to get back to Credential Manager.
                log::warn!("Removing unreadable API key location file: {error:#}");
                return std::fs::remove_file(&location_path)
                    .with_context(|| format!("Cannot delete {}", location_path.display()));
            }
        };
        let path = resolve_folder(data_dir, location.folder.as_deref()).join(FILE_NAME);
        if !exists(&path)? {
            return std::fs::remove_file(&location_path)
                .with_context(|| format!("Cannot delete {}", location_path.display()));
        }
        let map = read_map(&path)?;
        copy_all_to_vault(vault, &map)?;
        std::fs::remove_file(&location_path)
            .with_context(|| format!("Cannot delete {}", location_path.display()))?;
        std::fs::remove_file(&path).with_context(|| {
            format!(
                "Keys were moved to Credential Manager, but {} could not be deleted",
                path.display()
            )
        })
    }

    /// Windows Credential Manager limits one credential's secret to 2560 bytes
    /// (stored as UTF-16).
    const CREDENTIAL_BLOB_LIMIT_BYTES: usize = 2560;

    fn fits_in_credential(value: &str) -> bool {
        value.encode_utf16().count() * 2 <= CREDENTIAL_BLOB_LIMIT_BYTES
    }

    /// The credential vault, as far as moving keys into it is concerned.
    trait Vault {
        fn get(&self, name: &str) -> Result<Option<String>>;
        fn set(&self, name: &str, value: &str) -> Result<()>;
        fn delete(&self, name: &str) -> Result<()>;
    }

    struct KeyringVault;

    impl Vault for KeyringVault {
        fn get(&self, name: &str) -> Result<Option<String>> {
            match keyring::Entry::new(super::SERVICE_NAME, name)?.get_password() {
                Ok(value) => Ok(Some(value)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(error) => Err(anyhow!("{}", error)),
            }
        }

        fn set(&self, name: &str, value: &str) -> Result<()> {
            keyring::Entry::new(super::SERVICE_NAME, name)?
                .set_password(value)
                .map_err(|error| anyhow!("{}", error))
        }

        fn delete(&self, name: &str) -> Result<()> {
            match keyring::Entry::new(super::SERVICE_NAME, name)?.delete_password() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(error) => Err(anyhow!("{}", error)),
            }
        }
    }

    /// Writes every non-empty key into the vault, all or nothing: entries too
    /// large for a credential are refused before anything is written, and if
    /// one write fails, the entries already written are put back as they were.
    fn copy_all_to_vault(vault: &dyn Vault, map: &BTreeMap<String, String>) -> Result<()> {
        let entries: Vec<(&String, &String)> =
            map.iter().filter(|(_, key)| !key.trim().is_empty()).collect();

        let too_large: Vec<&str> = entries
            .iter()
            .filter(|(_, key)| !fits_in_credential(key))
            .map(|(name, _)| name.as_str())
            .collect();
        if !too_large.is_empty() {
            bail!(
                "{} API key(s) are too large for Windows Credential Manager ({}); nothing was moved and the key file was kept",
                too_large.len(),
                too_large.join(", ")
            );
        }

        let mut previous = Vec::with_capacity(entries.len());
        for (name, _) in &entries {
            let existing = vault.get(name).with_context(|| {
                format!(
                    "Cannot read {} from Windows Credential Manager; nothing was moved and the key file was kept",
                    name
                )
            })?;
            previous.push(existing);
        }

        for (index, (name, key)) in entries.iter().enumerate() {
            if let Err(error) = vault.set(name, key) {
                log::warn!("Failed to move API key {} to Credential Manager: {:#}", name, error);
                let mut failed = Vec::new();
                for ((written, _), old) in entries[..index].iter().zip(&previous) {
                    let restored = match old {
                        Some(old) => vault.set(written, old),
                        None => vault.delete(written),
                    };
                    if let Err(error) = restored {
                        failed.push(written.as_str());
                        log::warn!(
                            "Failed to restore Credential Manager entry {}: {:#}",
                            written,
                            error
                        );
                    }
                }
                if !failed.is_empty() {
                    bail!(
                        "Could not move API key {} to Windows Credential Manager. Could not restore {}. The key file was kept and remains active.",
                        name, failed.join(", ")
                    );
                }
                bail!(
                    "Could not move API key {} to Windows Credential Manager; Credential Manager was restored and the key file was kept",
                    name
                );
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::RefCell;
        use std::collections::BTreeSet;

        #[derive(Default)]
        struct FakeVault {
            entries: RefCell<BTreeMap<String, String>>,
            failing: BTreeSet<String>,
            fail_delete: bool,
            writes: RefCell<usize>,
        }

        impl Vault for FakeVault {
            fn get(&self, name: &str) -> Result<Option<String>> {
                Ok(self.entries.borrow().get(name).cloned())
            }

            fn set(&self, name: &str, value: &str) -> Result<()> {
                if self.failing.contains(name) {
                    bail!("simulated failure");
                }
                if !fits_in_credential(value) {
                    bail!("simulated size limit");
                }
                *self.writes.borrow_mut() += 1;
                self.entries
                    .borrow_mut()
                    .insert(name.to_string(), value.to_string());
                Ok(())
            }

            fn delete(&self, name: &str) -> Result<()> {
                if self.fail_delete { bail!("simulated rollback failure"); }
                self.entries.borrow_mut().remove(name);
                Ok(())
            }
        }

        fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
            entries
                .iter()
                .map(|(name, key)| (name.to_string(), key.to_string()))
                .collect()
        }

        #[test]
        fn portable_switch_keeps_pairing_and_returns_rotated_password_to_vault() {
            let directory = tempfile::tempdir().unwrap();
            let data = directory.path();
            let file = data.join(FILE_NAME);
            let vault = FakeVault::default();
            let account = "connector_password_00000000000000000000000000000001";
            let rotated = "connector_password_00000000000000000000000000000002";
            let pair = r#"{"current":"test-current","pending":"test-next"}"#;
            let confirmed = r#"{"current":"test-next","pending":null}"#;
            vault.set(account, pair).unwrap();
            vault.set("desktop_key", "test-desktop").unwrap();
            write_json(&file, &map(&[("portable_key", "test-portable")])).unwrap();

            enable_in(data, None, Some(account), &vault).unwrap();
            assert!(read_location(data).unwrap().is_some());
            let mut keys = read_map(&file).unwrap();
            assert_eq!(keys, map(&[(account, pair), ("portable_key", "test-portable")]));

            keys.remove(account);
            keys.insert(rotated.to_owned(), confirmed.to_owned());
            write_json(&file, &keys).unwrap();
            disable_in(data, &vault).unwrap();
            assert_eq!(vault.get(rotated).unwrap().as_deref(), Some(confirmed));
            assert_eq!(vault.get("portable_key").unwrap().as_deref(), Some("test-portable"));
            assert!(read_location(data).unwrap().is_none());
            assert!(!file.exists());
        }

        #[test]
        fn failed_legacy_migration_restores_the_switch_without_importing_the_key_file() {
            let directory = tempfile::tempdir().unwrap();
            let data = directory.path();
            let file = data.join(FILE_NAME);
            let keys = map(&[("portable_key", "test-portable")]);
            let vault = FakeVault::default();
            write_json(&file, &keys).unwrap();
            enable_in(data, None, None, &vault).unwrap();
            let result = migrate_after_enable(data, || {
                assert!(read_location(data).unwrap().is_some());
                Err("settings write failed".into())
            });
            assert!(result.is_err());
            assert!(read_location(data).unwrap().is_none());
            assert_eq!(read_map(&file).unwrap(), keys);
            assert!(vault.entries.borrow().is_empty());
        }

        #[test]
        fn missing_pair_does_not_activate_or_modify_the_portable_file() {
            let directory = tempfile::tempdir().unwrap();
            let data = directory.path();
            let file = data.join(FILE_NAME);
            let keys = map(&[("portable_key", "test-portable")]);
            write_json(&file, &keys).unwrap();
            assert!(enable_in(data, None, Some("missing"), &FakeVault::default()).is_err());
            assert!(read_location(data).unwrap().is_none());
            assert_eq!(read_map(&file).unwrap(), keys);
        }

        /// Finding 10: an entry over the Credential Manager size limit stops
        /// the move before anything is written.
        #[test]
        fn oversized_entry_is_refused_before_any_write() {
            let vault = FakeVault::default();
            vault
                .entries
                .borrow_mut()
                .insert("a_key".to_string(), "old-a".to_string());
            let large = "x".repeat(1281);
            let error = copy_all_to_vault(
                &vault,
                &map(&[("a_key", "new-a"), ("big_entry", &large), ("z_key", "new-z")]),
            )
            .unwrap_err();

            assert!(error.to_string().contains("big_entry"));
            assert_eq!(*vault.writes.borrow(), 0);
            assert_eq!(vault.entries.borrow().get("a_key").map(String::as_str), Some("old-a"));
            assert!(fits_in_credential(&"x".repeat(1280)));
        }

        #[test]
        fn failed_rollback_names_unrestored_entries() {
            let mut vault = FakeVault { fail_delete: true, ..Default::default() };
            vault.failing.insert("b".into());
            let error = copy_all_to_vault(&vault, &map(&[("a", "first"), ("b", "second")]))
                .unwrap_err().to_string();
            assert!(error.contains("Could not restore a"));
            assert!(!error.contains("was restored"));
            assert!(!error.contains("first"));
        }

        /// Finding 10: a failed write restores the entries already written.
        #[test]
        fn failed_write_restores_entries_already_written() {
            let mut vault = FakeVault::default();
            vault
                .entries
                .borrow_mut()
                .insert("a_key".to_string(), "old-a".to_string());
            vault.failing.insert("c_key".to_string());

            assert!(copy_all_to_vault(
                &vault,
                &map(&[("a_key", "new-a"), ("b_key", "new-b"), ("c_key", "new-c")]),
            )
            .is_err());
            assert_eq!(
                *vault.entries.borrow(),
                map(&[("a_key", "old-a")])
            );

            vault.failing.clear();
            copy_all_to_vault(&vault, &map(&[("a_key", "new-a"), ("b_key", ""), ("c_key", "new-c")]))
                .unwrap();
            assert_eq!(
                *vault.entries.borrow(),
                map(&[("a_key", "new-a"), ("c_key", "new-c")])
            );
        }
    }
}

// ============================================================================
// Non-Windows implementation using the settings store file
// ============================================================================

#[cfg(not(target_os = "windows"))]
static APP_HANDLE: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

/// Registers the app handle used by the non-Windows key store. No-op on Windows.
pub fn init(app: &tauri::AppHandle) {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = APP_HANDLE.set(app.clone());
        // A store written by an earlier version may still be readable by others.
        crate::settings::restrict_settings_store_permissions(app);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = app;
    }
}

#[cfg(not(target_os = "windows"))]
const STORE_ENTRY: &str = "provider_api_keys";

#[cfg(not(target_os = "windows"))]
fn key_store() -> Result<std::sync::Arc<tauri_plugin_store::Store<tauri::Wry>>> {
    use tauri_plugin_store::StoreExt;

    let app = APP_HANDLE
        .get()
        .ok_or_else(|| anyhow!("API key storage is not initialized"))?;
    app.store(crate::portable::store_path(
        crate::settings::SETTINGS_STORE_PATH,
    ))
    .map_err(|e| anyhow!("Failed to open API key store: {}", e))
}

/// Serializes read-modify-write cycles so concurrent saves cannot lose a key.
#[cfg(not(target_os = "windows"))]
static KEY_STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The stored keys. An entry of the wrong shape is an error, not an empty map:
/// treating it as empty would let the next save silently wipe every key.
#[cfg(not(target_os = "windows"))]
fn read_key_map(
    store: &tauri_plugin_store::Store<tauri::Wry>,
) -> Result<std::collections::HashMap<String, String>> {
    match store.get(STORE_ENTRY) {
        None => Ok(Default::default()),
        Some(value) => serde_json::from_value(value)
            .map_err(|e| anyhow!("Stored API keys are unreadable: {}", e)),
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_api_key(key_type: KeyType, provider_id: Option<&str>, key: &str) -> Result<()> {
    set_named_key(&key_type.credential_name(provider_id), key)
}

#[cfg(not(target_os = "windows"))]
pub fn get_api_key(key_type: KeyType, provider_id: Option<&str>) -> Result<String> {
    get_named_key(&key_type.credential_name(provider_id))
}

/// Stores a key under an arbitrary name (an empty value deletes it). Used for keys
/// whose naming lives elsewhere, such as the remote OpenAI-compatible STT key.
#[cfg(not(target_os = "windows"))]
pub fn set_named_key(credential_name: &str, key: &str) -> Result<()> {
    let credential_name = credential_name.to_string();
    let _guard = KEY_STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let store = key_store()?;
    let previous = store.get(STORE_ENTRY);
    let mut keys = read_key_map(&store)?;

    if key.trim().is_empty() {
        keys.remove(&credential_name);
    } else {
        keys.insert(credential_name, key.to_string());
    }

    store.set(STORE_ENTRY, serde_json::to_value(&keys)?);
    let app = APP_HANDLE
        .get()
        .ok_or_else(|| anyhow!("API key storage is not initialized"))?;
    if let Err(error) = crate::settings::save_store_privately(app, &store) {
        // Keep memory and disk in agreement: a key that was not saved must not
        // look saved until the next restart.
        match previous {
            Some(value) => store.set(STORE_ENTRY, value),
            None => {
                store.delete(STORE_ENTRY);
            }
        }
        return Err(anyhow!("Failed to store API key: {}", error));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn get_named_key(credential_name: &str) -> Result<String> {
    let _guard = KEY_STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let store = key_store()?;
    Ok(read_key_map(&store)?
        .remove(credential_name)
        .unwrap_or_default())
}

// ============================================================================
// Convenience functions for specific key types
// ============================================================================

/// The key for one kind of work. Built-in providers share one list of saved
/// keys; custom servers only ever get the key saved for them.
fn key_for(key_type: KeyType, key_use: KeyUse, provider_id: &str) -> String {
    if shared::is_shared(provider_id) {
        return shared::key_for(key_use, provider_id);
    }
    get_api_key(key_type, Some(provider_id)).unwrap_or_default()
}

fn save_key_for(key_type: KeyType, key_use: KeyUse, provider_id: &str, key: &str) -> Result<()> {
    if shared::is_shared(provider_id) {
        return shared::save_for_use(key_use, provider_id, key);
    }
    set_api_key(key_type, Some(provider_id), key)
}

/// Get a post-processing API key for a specific provider
pub fn get_post_process_api_key(provider_id: &str) -> String {
    if crate::managers::subscription_cli::catalog::reserved(provider_id) {
        return String::new();
    }
    key_for(KeyType::PostProcess, KeyUse::PostProcessing, provider_id)
}

/// Set a post-processing API key for a specific provider
pub fn set_post_process_api_key(provider_id: &str, key: &str) -> Result<()> {
    save_key_for(KeyType::PostProcess, KeyUse::PostProcessing, provider_id, key)
}

/// Get an AI Replace API key for a specific provider
pub fn get_ai_replace_api_key(provider_id: &str) -> String {
    key_for(KeyType::AiReplace, KeyUse::AiReplace, provider_id)
}

/// Set an AI Replace API key for a specific provider
pub fn set_ai_replace_api_key(provider_id: &str, key: &str) -> Result<()> {
    save_key_for(KeyType::AiReplace, KeyUse::AiReplace, provider_id, key)
}

/// Get a Voice Command API key for a specific provider (returns Option for fallback logic)
pub fn get_voice_command_api_key(provider_id: &str) -> Option<String> {
    Some(key_for(KeyType::VoiceCommand, KeyUse::VoiceCommand, provider_id)).filter(|k| !k.is_empty())
}

/// Set a Voice Command API key for a specific provider
pub fn set_voice_command_api_key(provider_id: &str, key: &str) -> Result<()> {
    save_key_for(KeyType::VoiceCommand, KeyUse::VoiceCommand, provider_id, key)
}

/// Get Soniox STT API key
pub fn get_soniox_api_key() -> String {
    shared::key_for(KeyUse::Stt, "soniox")
}

/// Set Soniox STT API key
pub fn set_soniox_api_key(key: &str) -> Result<()> {
    shared::save_for_use(KeyUse::Stt, "soniox", key)
}

/// Clear Soniox STT API key
pub fn clear_soniox_api_key() -> Result<()> {
    shared::save_for_use(KeyUse::Stt, "soniox", "")
}

/// Returns whether Soniox STT API key is present
pub fn has_soniox_api_key() -> bool {
    !get_soniox_api_key().trim().is_empty()
}

/// Get Deepgram STT API key
pub fn get_deepgram_api_key() -> String {
    shared::key_for(KeyUse::Stt, "deepgram")
}

/// Set Deepgram STT API key
pub fn set_deepgram_api_key(key: &str) -> Result<()> {
    shared::save_for_use(KeyUse::Stt, "deepgram", key)
}

/// Clear Deepgram STT API key
pub fn clear_deepgram_api_key() -> Result<()> {
    shared::save_for_use(KeyUse::Stt, "deepgram", "")
}

/// Returns whether Deepgram STT API key is present
pub fn has_deepgram_api_key() -> bool {
    !get_deepgram_api_key().trim().is_empty()
}

/// Get a provider-specific Text-to-Speech API key.
pub fn get_tts_api_key(provider_id: &str) -> String {
    key_for(KeyType::Tts, KeyUse::Tts, provider_id)
}

/// Store a provider-specific Text-to-Speech API key.
pub fn set_tts_api_key(provider_id: &str, key: &str) -> Result<()> {
    save_key_for(KeyType::Tts, KeyUse::Tts, provider_id, key)
}

/// Clear a provider-specific Text-to-Speech API key.
pub fn clear_tts_api_key(provider_id: &str) -> Result<()> {
    save_key_for(KeyType::Tts, KeyUse::Tts, provider_id, "")
}

/// Returns whether a provider-specific Text-to-Speech API key is present.
pub fn has_tts_api_key(provider_id: &str) -> bool {
    !get_tts_api_key(provider_id).trim().is_empty()
}

/// Get a provider-specific key used only by TTS LLM preprocessing.
pub fn get_tts_llm_api_key(provider_id: &str) -> String {
    key_for(KeyType::TtsLlm, KeyUse::TtsCleanup, provider_id)
}

/// Store a provider-specific key used only by TTS LLM preprocessing.
pub fn set_tts_llm_api_key(provider_id: &str, key: &str) -> Result<()> {
    save_key_for(KeyType::TtsLlm, KeyUse::TtsCleanup, provider_id, key)
}

/// Clear a provider-specific TTS LLM preprocessing key.
pub fn clear_tts_llm_api_key(provider_id: &str) -> Result<()> {
    save_key_for(KeyType::TtsLlm, KeyUse::TtsCleanup, provider_id, "")
}

/// Returns whether a provider-specific TTS LLM preprocessing key is present.
pub fn has_tts_llm_api_key(provider_id: &str) -> bool {
    !get_tts_llm_api_key(provider_id).trim().is_empty()
}

// ============================================================================
// Migration from JSON settings to secure storage
// ============================================================================

/// Migrate API keys from JSON settings to the key storage of this platform.
/// Returns true if any keys were migrated.
pub fn migrate_keys_from_settings(
    post_process_keys: &std::collections::HashMap<String, String>,
    ai_replace_keys: &std::collections::HashMap<String, String>,
    voice_command_keys: &std::collections::HashMap<String, String>,
) -> (bool, Vec<String>, Vec<String>, Vec<String>) {
    let mut migrated = false;
    let mut migrated_post_process = Vec::new();
    let mut migrated_ai_replace = Vec::new();
    let mut migrated_voice_command = Vec::new();

    // Migrate post-processing keys
    for (provider_id, key) in post_process_keys {
        if !key.trim().is_empty() {
            match set_api_key(KeyType::PostProcess, Some(provider_id), key) {
                Ok(()) => {
                    debug!(
                        "Migrated post-processing API key for provider: {}",
                        provider_id
                    );
                    migrated_post_process.push(provider_id.clone());
                    migrated = true;
                }
                Err(e) => {
                    warn!(
                        "Failed to migrate post-processing API key for {}: {}",
                        provider_id, e
                    );
                }
            }
        }
    }

    // Migrate AI Replace keys
    for (provider_id, key) in ai_replace_keys {
        if !key.trim().is_empty() {
            match set_api_key(KeyType::AiReplace, Some(provider_id), key) {
                Ok(()) => {
                    debug!("Migrated AI Replace API key for provider: {}", provider_id);
                    migrated_ai_replace.push(provider_id.clone());
                    migrated = true;
                }
                Err(e) => {
                    warn!(
                        "Failed to migrate AI Replace API key for {}: {}",
                        provider_id, e
                    );
                }
            }
        }
    }

    // Migrate Voice Command keys
    for (provider_id, key) in voice_command_keys {
        if !key.trim().is_empty() {
            match set_api_key(KeyType::VoiceCommand, Some(provider_id), key) {
                Ok(()) => {
                    debug!(
                        "Migrated Voice Command API key for provider: {}",
                        provider_id
                    );
                    migrated_voice_command.push(provider_id.clone());
                    migrated = true;
                }
                Err(e) => {
                    warn!(
                        "Failed to migrate Voice Command API key for {}: {}",
                        provider_id, e
                    );
                }
            }
        }
    }

    (
        migrated,
        migrated_post_process,
        migrated_ai_replace,
        migrated_voice_command,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_secret_family_has_a_stable_distinct_credential_namespace() {
        let cases = [
            (KeyType::PostProcess, "post_process_api_key"),
            (KeyType::AiReplace, "ai_replace_api_key"),
            (KeyType::VoiceCommand, "voice_command_api_key"),
            (KeyType::SonioxStt, "soniox_api_key"),
            (KeyType::DeepgramStt, "deepgram_api_key"),
            (KeyType::Tts, "tts_api_key"),
            (KeyType::TtsLlm, "tts_llm_api_key"),
        ];

        let mut prefixes = std::collections::HashSet::new();
        for (key_type, expected) in cases {
            assert_eq!(key_type.prefix(), expected);
            assert!(
                prefixes.insert(key_type.prefix()),
                "duplicate namespace {expected}"
            );
        }
    }

    #[test]
    fn provider_scoped_credentials_cannot_collide_with_global_credentials() {
        assert_eq!(KeyType::SonioxStt.credential_name(None), "soniox_api_key");
        assert_eq!(
            KeyType::Tts.credential_name(Some("openai")),
            "tts_api_key_openai"
        );
        assert_eq!(
            KeyType::TtsLlm.credential_name(Some("openai")),
            "tts_llm_api_key_openai"
        );
        assert_ne!(
            KeyType::Tts.credential_name(Some("openai")),
            KeyType::TtsLlm.credential_name(Some("openai"))
        );
    }
}
