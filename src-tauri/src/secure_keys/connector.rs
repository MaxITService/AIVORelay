//! The current and unacknowledged passwords move together. Each settings file
//! points to its own credential, even for two portable copies on one account.
use crate::settings::{AppSettings, SecretOptionString, SecretString};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use tauri_plugin_store::StoreExt;

const REFERENCE: &str = "connector_credential_id";
const UNAVAILABLE: &str = "The saved browser connector password is unavailable";

#[derive(Clone, Serialize, Deserialize)]
struct Passwords {
    current: SecretString,
    pending: SecretOptionString,
}

// Settings are read on hot paths, including every connector poll. A rotation
// always gets a new ID, so a cached pair cannot mask a later password change.
static CACHE: Mutex<Option<(String, Passwords)>> = Mutex::new(None);

fn name(id: &str) -> Result<String> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid connector credential ID"
    );
    Ok(format!("connector_password_{id}"))
}

pub(crate) fn account(value: &Value) -> Result<Option<String>> {
    value.get(REFERENCE).map(|id| name(id.as_str().unwrap_or_default())).transpose()
}

pub(crate) fn saved_account(app: &tauri::AppHandle) -> Result<Option<String>> {
    let store = app.store(crate::portable::store_path(crate::settings::SETTINGS_STORE_PATH))
        .map_err(|error| anyhow!("Cannot open the settings store: {error}"))?;
    account(&store.get("settings").unwrap_or(Value::Null))
}

fn read(account: &str) -> Result<Passwords> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached, passwords)) = cache.as_ref() {
        if cached == account {
            return Ok(passwords.clone());
        }
    }
    let encoded = super::get_named_key(account)?;
    let passwords: Passwords = serde_json::from_str(&encoded).map_err(|_| anyhow!(UNAVAILABLE))?;
    ensure!(!passwords.current.is_empty(), UNAVAILABLE);
    *cache = Some((account.to_owned(), passwords.clone()));
    Ok(passwords)
}

pub(crate) fn restore(value: &Value, settings: &mut AppSettings) -> Result<()> {
    if value.get(REFERENCE).is_none() {
        return Ok(());
    }
    settings.connector_password = SecretString::default();
    settings.connector_pending_password = SecretOptionString::default();
    let passwords = read(&account(value)?.ok_or_else(|| anyhow!(UNAVAILABLE))?)?;
    settings.connector_password = passwords.current;
    settings.connector_pending_password = passwords.pending;
    Ok(())
}

// An unrelated settings save can be based on a snapshot from before a
// rotation. Only connector operations may replace these fields.
pub(crate) fn preserve(previous: &Value, next: &mut Value) {
    if let Some(id) = previous.get(REFERENCE) {
        next[REFERENCE] = id.clone();
        next["connector_password"] = Value::String(String::new());
        next["connector_pending_password"] = Value::Null;
    } else {
        for field in ["connector_password", "connector_pending_password"] {
            if let Some(value) = previous.get(field) {
                next[field] = value.clone();
            }
        }
    }
    if let Some(flag) = previous.get("connector_password_user_set") {
        next["connector_password_user_set"] = flag.clone();
    }
}

fn remove(account: &str) {
    if let Err(error) = super::set_named_key(account, "") {
        log::warn!("Failed to remove a superseded connector credential: {error}");
    }
}

pub(crate) fn save(
    previous: &Value,
    settings: &AppSettings,
    next: Value,
    persist: impl FnOnce(Value) -> Result<(), String>,
) -> Result<(), String> {
    let stage = |new: &str, encoded: &str| -> Result<()> {
        super::set_named_key(new, encoded)?;
        ensure!(super::get_named_key(new)? == encoded, "Connector credential verification failed");
        Ok(())
    };
    let old = account(previous).map_err(|e| e.to_string())?;
    let file_mode = super::plaintext::status().map_or(true, |s| s.enabled);
    replace(old, settings, next, file_mode, stage, persist, remove)
}

/// Stage a verified pair under a fresh name before replacing the reference.
/// A failed settings save leaves the previous pair usable.
fn replace(
    old: Option<String>,
    settings: &AppSettings,
    mut next: Value,
    file_mode: bool,
    stage: impl FnOnce(&str, &str) -> Result<()>,
    persist: impl FnOnce(Value) -> Result<(), String>,
    discard: impl FnOnce(&str),
) -> Result<(), String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| e.to_string())?;
    let id = format!("{:032x}", u128::from_le_bytes(bytes));
    let new = name(&id).map_err(|e| e.to_string())?;
    let encoded = serde_json::to_string(&Passwords {
        current: settings.connector_password.clone(),
        pending: settings.connector_pending_password.clone(),
    }).map_err(|e| e.to_string())?;
    if let Err(error) = stage(&new, &encoded) {
        discard(&new);
        if old.is_some() || file_mode {
            return Err(format!("Failed to save the connector password: {error}"));
        }
        // Windows policies can disable the vault. Keep pre-migration installs
        // usable and retry on the next launch. Never downgrade a migrated pair.
        log::warn!("Connector password remains in settings because the vault is unavailable: {error}");
        return persist(next);
    }
    next[REFERENCE] = Value::String(id);
    next["connector_password"] = Value::String(String::new());
    next["connector_pending_password"] = Value::Null;
    if let Err(error) = persist(next) {
        discard(&new);
        return Err(error);
    }
    if let Some(old) = old {
        discard(&old);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    #[test]
    fn migration_keeps_both_passwords_out_of_settings_and_later_repairs() {
        let mut settings = get_default_settings();
        settings.connector_password = "test-current".into();
        settings.connector_pending_password = Some("test-pending".to_string()).into();
        let original = serde_json::to_value(&settings).unwrap();
        let mut staged = String::new();
        let mut saved = Value::Null;
        replace(None, &settings, original.clone(), false, |name, encoded| {
            staged = name.to_string();
            let pair: Passwords = serde_json::from_str(encoded)?;
            assert_eq!(pair.current, settings.connector_password);
            assert_eq!(pair.pending, settings.connector_pending_password);
            Ok(())
        }, |value| {
            saved = value;
            Ok(())
        }, |_| panic!("unexpected deletion")).unwrap();

        assert_eq!(account(&saved).unwrap().unwrap(), staged);
        let mut stale = original;
        preserve(&saved, &mut stale);
        for document in [saved, stale] {
            assert_eq!(document["connector_password"], "");
            assert!(document["connector_pending_password"].is_null());
            assert_eq!(account(&document).unwrap().unwrap(), staged);
        }
    }

    #[test]
    fn successful_rotation_replaces_the_reference_before_deleting_the_old_pair() {
        let mut settings = get_default_settings();
        settings.connector_password = "test-confirmed".into();
        let mut staged = String::new();
        let saved = std::cell::OnceCell::new();
        let mut removed = false;
        replace(
            Some("old".into()),
            &settings,
            serde_json::to_value(&settings).unwrap(),
            true,
            |name, encoded| {
                staged = name.to_string();
                let pair: Passwords = serde_json::from_str(encoded)?;
                assert_eq!(pair.current, settings.connector_password);
                assert!(pair.pending.is_none());
                Ok(())
            },
            |value| {
                saved.set(value).unwrap();
                Ok(())
            },
            |name| {
                assert!(saved.get().is_some());
                assert_eq!(name, "old");
                removed = true;
            },
        ).unwrap();
        assert!(removed);
        assert_eq!(account(saved.get().unwrap()).unwrap().unwrap(), staged);
    }

    #[test]
    fn initial_vault_failure_keeps_the_legacy_pair_for_a_retry() {
        let mut settings = get_default_settings();
        settings.connector_password = "test-current".into();
        settings.connector_pending_password = Some("test-next".to_owned()).into();
        let original = serde_json::to_value(&settings).unwrap();
        let mut saved = Value::Null;
        replace(
            None,
            &settings,
            original.clone(),
            false,
            |_, _| Err(anyhow!("unavailable")),
            |value| {
                saved = value;
                Ok(())
            },
            |_| {},
        ).unwrap();
        assert_eq!(saved, original);
    }

    #[test]
    fn failed_rotation_preserves_the_previous_credential() {
        let settings = get_default_settings();
        let mut staged = String::new();
        let mut discarded = String::new();
        let result = replace(Some("old".into()), &settings, serde_json::json!({}), false,
            |name, _| {
                staged = name.to_owned();
                Ok(())
            },
            |_| Err("disk full".into()),
            |name| discarded = name.to_owned(),
        );
        assert!(result.is_err());
        assert_ne!(staged, "old");
        assert_eq!(discarded, staged);
    }

    #[test]
    fn unavailable_storage_cannot_downgrade_a_migrated_password() {
        let settings = get_default_settings();
        let result = replace(Some("old".into()), &settings, serde_json::json!({}), false,
            |_, _| Err(anyhow!("unavailable")),
            |_| panic!("must not persist plaintext"),
            |name| assert_ne!(name, "old"),
        );
        assert!(result.is_err());
    }
}
