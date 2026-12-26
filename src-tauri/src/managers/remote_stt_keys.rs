//! Remote STT (OpenAI-compatible and related presets) API key storage.
//!
//! Key slots:
//! - Built-in presets (Groq, OpenAI, Vercel, Google, Vertex AI, Reson8, ElevenLabs)
//!   use one slot each: `remote_stt_api_key_<preset>`.
//! - The Custom preset uses one slot per server origin (scheme, lowercase host and
//!   effective port; the path is ignored):
//!   `remote_stt_api_key_custom@https://example.com:443`. A key is therefore never
//!   sent to a host it was not saved for. Reusing a key for another host requires
//!   an explicit user action (see [`reuse_saved_api_key`]).
//! - A provider can have additional keys, `remote_stt_api_key_<preset>#<slot>`.
//!   Fallback steps can name the slot; slot numbers are never reused. Together
//!   with the slots of other work they form the shared key list (see [`shared`]).
//! - The old single Custom key is only offered for explicit reuse.
//! - `remote_stt_api_key` is the old unscoped key from before per-provider slots.
//!   Its vendor cannot be proven, so it is never used automatically; it is only
//!   offered for explicit reuse while Groq, OpenAI or a Custom server has no key.
//!
//! Keys saved by release 1.0.60 are migrated once at startup (see
//! [`migrate_previous_release_keys`]): a copy of a key that already has its own
//! slot is dropped, and a key whose only possible destination is unambiguous
//! moves there. Anything else stays where it is and is only offered for reuse.
//!
//! The list of Custom origins with a saved key and user labels are not
//! secret and live in a small JSON file in the app data folder (the OS
//! credential vault cannot be enumerated and limits the size of one entry).
//!
//! Every change to stored keys (save, clear, reuse, rename) runs under one lock
//! that covers its checks and its writes.
//!
//! All logic runs against [`RemoteSttKeyStore`] so tests never touch real
//! credentials; [`OsKeyStore`] is the production store (Credential Manager or the
//! portable plaintext file on Windows, the app key store elsewhere).

pub mod shared;

use crate::settings::RemoteSttSettings;
use crate::url_security::{
    infer_remote_stt_preset, REMOTE_STT_PRESET_CUSTOM, REMOTE_STT_PRESET_ELEVENLABS,
    REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_PRESET_GROQ, REMOTE_STT_PRESET_OPENAI,
    REMOTE_STT_PRESET_RESON8, REMOTE_STT_PRESET_VERCEL, REMOTE_STT_PRESET_VERTEX,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const REMOTE_STT_SERVICE: &str = "fi.maxits.aivorelay";
const REMOTE_STT_USER_PREFIX: &str = "remote_stt_api_key";
const META_FILE_NAME: &str = "remote-stt-keys.json";
/// Reuse source id for the old single Custom slot, whose server is unknown.
pub const LEGACY_CUSTOM_REUSE_SOURCE: &str = "legacy_custom";
/// Reuse source id for the old unscoped key, whose vendor is unknown.
pub const LEGACY_SHARED_REUSE_SOURCE: &str = "legacy_shared";

// ============================================================================
// Credential mutation lock
// ============================================================================

static CREDENTIAL_MUTATION_LOCK: Mutex<()> = Mutex::new(());

thread_local! {
    static MUTATION_LOCK_HELD: Cell<bool> = const { Cell::new(false) };
}

/// Held for the whole check-then-write sequence of a key change. Not
/// reentrant: functions taking it never call each other.
pub(crate) struct MutationGuard {
    _guard: MutexGuard<'static, ()>,
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        MUTATION_LOCK_HELD.with(|held| held.set(false));
    }
}

pub(crate) fn lock_credential_mutations() -> MutationGuard {
    let guard = CREDENTIAL_MUTATION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    MUTATION_LOCK_HELD.with(|held| held.set(true));
    MutationGuard { _guard: guard }
}

#[cfg(test)]
fn mutation_lock_held() -> bool {
    MUTATION_LOCK_HELD.with(|held| held.get())
}

// ============================================================================
// Storage
// ============================================================================

/// Non-secret bookkeeping for the key slots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyMeta {
    /// Custom origins with a saved key, most recently saved last.
    #[serde(default)]
    custom_origins: Vec<String>,
    #[serde(default)]
    labels: std::collections::BTreeMap<String, KeyLabel>,
    #[serde(default)]
    last_number: u32,
    /// Additional provider keys, in the order they were added.
    #[serde(default)]
    extra_keys: Vec<ExtraKey>,
    #[serde(default)]
    last_extra_slot: u32,
    /// Per provider, the id of the key that uses without a chosen key take.
    /// Absent: the first saved key.
    #[serde(default)]
    default_keys: std::collections::BTreeMap<String, String>,
    /// Slots whose key was deleted without a replacement: while empty, they do not
    /// take the default key.
    #[serde(default)]
    no_default_slots: std::collections::BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExtraKey {
    scope: String,
    slot: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyLabel {
    pub number: u32,
    pub name: String,
}

impl KeyLabel {
    fn display(&self) -> String {
        if self.name.is_empty() { format!("unnamed key {}", self.number) } else { self.name.clone() }
    }
}

/// Resolve the label of the exact credential sent, without rereading a mutable slot.
pub(crate) fn request_key_name(key: &str) -> Option<String> {
    if key.trim().is_empty() { return None; }
    let name = OsKeyStore.read_meta().ok()
        .and_then(|meta| meta.labels.get(&key_id(key)).map(KeyLabel::display))
        .filter(|name| !name.contains(key.trim()));
    Some(name.unwrap_or_else(|| "Unnamed key".into()))
}

pub(super) fn key_id(key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(key.trim().as_bytes()))
}

impl KeyMeta {
    fn label(&mut self, key: &str, name: Option<&str>) -> Result<KeyLabel> {
        if key.trim().is_empty() { bail!("The saved key is no longer available."); }
        let id = key_id(key);
        let mut label = match self.labels.get(&id) {
            Some(label) => label.clone(),
            None => KeyLabel {
                number: self.last_number.checked_add(1).context("No key numbers available")?,
                name: String::new(),
            },
        };
        if let Some(name) = name {
            let name = name.trim();
            let normalized = name.to_lowercase();
            if name.chars().count() > 64 || name.chars().any(char::is_control) {
                bail!("Use a key name of up to 64 characters.");
            }
            if !name.is_empty() && (name == key.trim() ||
                normalized.strip_prefix("unnamed key ").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) {
                bail!("Choose another name. Automatic key names and API keys cannot be used as names.");
            }
            if !name.is_empty() && self.labels.iter().any(|(other, value)| {
                other != &id && value.name.to_lowercase() == normalized
            }) {
                bail!("This key name is already in use.");
            }
            label.name = name.to_string();
        }
        self.last_number = self.last_number.max(label.number);
        self.labels.insert(id, label.clone());
        Ok(label)
    }
}

impl KeyMeta {
    fn touch_origin(&mut self, origin: &str) {
        self.custom_origins.retain(|existing| existing != origin);
        self.custom_origins.push(origin.to_string());
    }

    fn touch_extra(&mut self, scope: &str, slot: u32) {
        if !self.has_extra(scope, slot) {
            self.extra_keys.push(ExtraKey { scope: scope.to_string(), slot });
        }
        self.last_extra_slot = self.last_extra_slot.max(slot);
    }

    fn has_extra(&self, scope: &str, slot: u32) -> bool {
        self.extra_keys.iter().any(|extra| extra.scope == scope && extra.slot == slot)
    }

    fn forget_origin(&mut self, origin: &str) -> bool {
        let before = self.custom_origins.len();
        self.custom_origins.retain(|existing| existing != origin);
        self.custom_origins.len() != before
    }
}

pub(crate) trait RemoteSttKeyStore {
    /// Returns an empty string when no key is stored.
    fn read(&self, user: &str) -> Result<String>;
    fn write(&self, user: &str, key: &str) -> Result<()>;
    fn delete(&self, user: &str) -> Result<()>;
    /// Returns the default when nothing was saved yet and an error when saved
    /// data exists but cannot be read.
    fn read_meta(&self) -> Result<KeyMeta>;
    fn write_meta(&self, meta: &KeyMeta) -> Result<()>;
}

/// The real key store used by the app.
pub(crate) struct OsKeyStore;

static META_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Sets where the non-secret key bookkeeping is stored. Call once at startup.
pub fn init(app: &tauri::AppHandle) {
    match crate::portable::app_data_dir(app) {
        Ok(dir) => {
            let _ = META_PATH.set(dir.join(META_FILE_NAME));
        }
        Err(error) => log::warn!("Cannot locate the Remote STT key list folder: {}", error),
    }
}

fn meta_path() -> Result<&'static Path> {
    META_PATH
        .get()
        .map(PathBuf::as_path)
        .ok_or_else(|| anyhow!("Remote STT key storage is not initialized"))
}

impl RemoteSttKeyStore for OsKeyStore {
    fn read(&self, user: &str) -> Result<String> {
        if let Some((kind, provider)) = shared::secure_slot(user) { return crate::secure_keys::get_api_key(kind, provider); }
        os_read(user)
    }

    fn write(&self, user: &str, key: &str) -> Result<()> {
        if let Some((kind, provider)) = shared::secure_slot(user) { return crate::secure_keys::set_api_key(kind, provider, key); }
        os_write(user, key)
    }

    fn delete(&self, user: &str) -> Result<()> {
        if let Some((kind, provider)) = shared::secure_slot(user) { return crate::secure_keys::set_api_key(kind, provider, ""); }
        os_delete(user)
    }

    fn read_meta(&self) -> Result<KeyMeta> {
        read_meta_file(meta_path()?)
    }

    fn write_meta(&self, meta: &KeyMeta) -> Result<()> {
        write_meta_file(meta_path()?, meta)
    }
}

fn read_meta_file(path: &Path) -> Result<KeyMeta> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("{} is not valid; fix or remove it", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(KeyMeta::default()),
        Err(error) => Err(error).with_context(|| format!("Cannot read {}", path.display())),
    }
}

/// Writes a temporary file and renames it over the old one, so the file is
/// never left half written.
fn write_meta_file(path: &Path, meta: &KeyMeta) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Cannot create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(meta)?;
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

#[cfg(target_os = "windows")]
fn os_write(user: &str, key: &str) -> Result<()> {
    if crate::secure_keys::plaintext::set(user, key)? {
        return Ok(());
    }
    let entry = keyring::Entry::new(REMOTE_STT_SERVICE, user)?;
    entry
        .set_password(key)
        .map_err(|e| anyhow!("Failed to store API key: {}", e))
}

#[cfg(target_os = "windows")]
fn os_read(user: &str) -> Result<String> {
    if let Some(key) = crate::secure_keys::plaintext::get(user)? {
        return Ok(key);
    }
    let entry = keyring::Entry::new(REMOTE_STT_SERVICE, user)?;
    match entry.get_password() {
        Ok(key) => Ok(key),
        Err(keyring::Error::NoEntry) => Ok(String::new()),
        Err(e) => Err(anyhow!("Failed to read API key: {}", e)),
    }
}

#[cfg(target_os = "windows")]
fn os_delete(user: &str) -> Result<()> {
    if crate::secure_keys::plaintext::set(user, "")? {
        return Ok(());
    }
    let entry = keyring::Entry::new(REMOTE_STT_SERVICE, user)?;
    match entry.delete_password() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow!("Failed to delete API key: {}", e)),
    }
}

/// Off Windows the key lives in the app's key store, under a name that cannot
/// collide with the other key families.
#[cfg(not(target_os = "windows"))]
fn remote_stt_store_name(user: &str) -> String {
    format!("{}/{}", REMOTE_STT_SERVICE, user)
}

#[cfg(not(target_os = "windows"))]
fn os_write(user: &str, key: &str) -> Result<()> {
    crate::secure_keys::set_named_key(&remote_stt_store_name(user), key)
}

#[cfg(not(target_os = "windows"))]
fn os_read(user: &str) -> Result<String> {
    crate::secure_keys::get_named_key(&remote_stt_store_name(user))
}

#[cfg(not(target_os = "windows"))]
fn os_delete(user: &str) -> Result<()> {
    crate::secure_keys::set_named_key(&remote_stt_store_name(user), "")
}

// ============================================================================
// Slots
// ============================================================================

pub(crate) fn remote_stt_api_key_scope(settings: &RemoteSttSettings) -> &'static str {
    match settings.provider_preset.as_str() {
        "openrouter" => "openrouter",
        "codex" => "codex",
        "antigravity" => "antigravity",
        REMOTE_STT_PRESET_GROQ => REMOTE_STT_PRESET_GROQ,
        REMOTE_STT_PRESET_OPENAI => REMOTE_STT_PRESET_OPENAI,
        REMOTE_STT_PRESET_VERCEL => REMOTE_STT_PRESET_VERCEL,
        REMOTE_STT_PRESET_GOOGLE => REMOTE_STT_PRESET_GOOGLE,
        REMOTE_STT_PRESET_VERTEX => REMOTE_STT_PRESET_VERTEX,
        REMOTE_STT_PRESET_RESON8 => REMOTE_STT_PRESET_RESON8,
        REMOTE_STT_PRESET_ELEVENLABS => REMOTE_STT_PRESET_ELEVENLABS,
        REMOTE_STT_PRESET_CUSTOM => REMOTE_STT_PRESET_CUSTOM,
        _ => infer_remote_stt_preset(&settings.base_url),
    }
}

/// Origin of a Custom base URL: `scheme://lowercase-host:effective-port`.
/// Returns `None` for an empty, unparsable or non-HTTP(S) URL.
pub(crate) fn remote_stt_custom_origin(base_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(base_url.trim()).ok()?;
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let port = url.port_or_known_default()?;
    Some(format!("{}://{}:{}", scheme, host, port))
}

struct OriginParts {
    scheme: String,
    host: String,
    /// `None` when the port is the scheme's default.
    port: Option<u16>,
}

fn origin_parts(origin: &str) -> Option<OriginParts> {
    let url = reqwest::Url::parse(origin).ok()?;
    Some(OriginParts {
        scheme: url.scheme().to_string(),
        host: url.host_str()?.to_string(),
        port: url.port(),
    })
}

/// Full origin for messages: `scheme://host`, plus the port when it is not the
/// scheme's default. `http://` is always visible.
pub(crate) fn remote_stt_origin_display(origin: &str) -> String {
    match origin_parts(origin) {
        Some(parts) => match parts.port {
            Some(port) => format!("{}://{}:{}", parts.scheme, parts.host, port),
            None => format!("{}://{}", parts.scheme, parts.host),
        },
        None => origin.to_string(),
    }
}

/// True when the bare host name says everything about the origin: HTTPS on
/// the default port.
fn host_alone_is_unambiguous(parts: &OriginParts) -> bool {
    parts.scheme == "https" && parts.port.is_none()
}

/// Label of one origin: the bare host for HTTPS on the default port, else the
/// full origin (so `http://` and non-default ports are always visible).
pub(crate) fn remote_stt_origin_label(origin: &str) -> String {
    match origin_parts(origin) {
        Some(parts) if host_alone_is_unambiguous(&parts) => parts.host,
        _ => remote_stt_origin_display(origin),
    }
}

/// Labels for two origins shown side by side. Bare hosts are only used when
/// both are HTTPS on the default port and the hosts differ; otherwise both are
/// shown in full, so a scheme or port change is never hidden.
pub(crate) fn remote_stt_origin_label_pair(from: &str, to: &str) -> (String, String) {
    match (origin_parts(from), origin_parts(to)) {
        (Some(a), Some(b))
            if host_alone_is_unambiguous(&a)
                && host_alone_is_unambiguous(&b)
                && !a.host.eq_ignore_ascii_case(&b.host) =>
        {
            (a.host, b.host)
        }
        _ => (
            remote_stt_origin_display(from),
            remote_stt_origin_display(to),
        ),
    }
}

fn custom_origin_user(origin: &str) -> String {
    format!("{}_{}@{}", REMOTE_STT_USER_PREFIX, REMOTE_STT_PRESET_CUSTOM, origin)
}

fn provider_user(scope: &str) -> String {
    format!("{}_{}", REMOTE_STT_USER_PREFIX, scope)
}

fn extra_user(scope: &str, slot: u32) -> String {
    format!("{}#{}", provider_user(scope), slot)
}

/// The old single slot shared by every Custom server.
fn legacy_custom_user() -> String {
    provider_user(REMOTE_STT_PRESET_CUSTOM)
}

/// The old unscoped slot from before per-provider keys.
fn legacy_unscoped_user() -> &'static str {
    REMOTE_STT_USER_PREFIX
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeySlot {
    Provider { scope: &'static str, user: String },
    CustomOrigin { origin: String, user: String },
    /// An additional key of a provider, used only by fallback steps naming it.
    /// Built only by tests; the app edits these slots through `shared`.
    #[cfg_attr(not(test), allow(dead_code))]
    Extra { scope: &'static str, slot: u32, user: String },
    /// Custom preset without a usable base URL: no key can be read or written.
    CustomInvalid,
}

fn key_slot(settings: &RemoteSttSettings) -> KeySlot {
    let scope = remote_stt_api_key_scope(settings);
    if scope != REMOTE_STT_PRESET_CUSTOM {
        return KeySlot::Provider {
            scope,
            user: provider_user(scope),
        };
    }
    match remote_stt_custom_origin(&settings.base_url) {
        Some(origin) => KeySlot::CustomOrigin {
            user: custom_origin_user(&origin),
            origin,
        },
        None => KeySlot::CustomInvalid,
    }
}

/// The slot of `current`, provided it is the slot the user was looking at
/// (`typed_preset`, `typed_base_url`). If the provider or the Custom server
/// changed in the meantime, the action is refused.
fn slot_for_context(
    current: &RemoteSttSettings,
    typed_preset: &str,
    typed_base_url: &str,
    action: &str,
) -> Result<KeySlot> {
    let mut typed = current.clone();
    typed.provider_preset = typed_preset.trim().to_string();
    typed.base_url = typed_base_url.trim().to_string();

    let current_slot = key_slot(current);
    let typed_slot = key_slot(&typed);
    if current_slot == typed_slot {
        return Ok(current_slot);
    }
    match (&current_slot, &typed_slot) {
        (KeySlot::CustomOrigin { .. }, KeySlot::CustomOrigin { .. })
        | (KeySlot::CustomOrigin { .. }, KeySlot::CustomInvalid)
        | (KeySlot::CustomInvalid, KeySlot::CustomOrigin { .. }) => bail!(
            "The Custom API base URL changed while the key was being {}. Nothing was changed; check the URL and try again.",
            action
        ),
        _ => bail!(
            "The Remote STT provider changed while the key was being {}. Nothing was changed; try again.",
            action
        ),
    }
}

pub(crate) fn check_test_destination(
    current: &RemoteSttSettings,
    preset: &str,
    base_url: &str,
) -> Result<()> {
    if preset != remote_stt_api_key_scope(current) {
        bail!("The speech provider changed before the connection test. Try again.");
    }
    if matches!(slot_for_context(current, preset, base_url, "tested")?, KeySlot::CustomInvalid) {
        bail!("Enter a valid server address before testing.");
    }
    Ok(())
}

/// Storage name of the slot the settings would use, if any.
#[cfg(test)]
pub(crate) fn remote_stt_api_key_user(settings: &RemoteSttSettings) -> Option<String> {
    match key_slot(settings) {
        KeySlot::Provider { user, .. } | KeySlot::CustomOrigin { user, .. }
        | KeySlot::Extra { user, .. } => Some(user),
        KeySlot::CustomInvalid => None,
    }
}

pub(crate) fn remote_stt_api_key_provider_label(settings: &RemoteSttSettings) -> &'static str {
    match remote_stt_api_key_scope(settings) {
        REMOTE_STT_PRESET_GROQ => "Groq",
        "openrouter" => "OpenRouter",
        REMOTE_STT_PRESET_OPENAI => "OpenAI",
        REMOTE_STT_PRESET_VERCEL => "Vercel AI Gateway",
        REMOTE_STT_PRESET_GOOGLE => "Google Gemini API",
        REMOTE_STT_PRESET_VERTEX => "Vertex AI",
        REMOTE_STT_PRESET_RESON8 => "Reson8",
        REMOTE_STT_PRESET_ELEVENLABS => "ElevenLabs",
        REMOTE_STT_PRESET_CUSTOM => "Custom API",
        _ => "Remote API",
    }
}

fn missing_remote_stt_api_key_message(settings: &RemoteSttSettings) -> String {
    let label = remote_stt_api_key_provider_label(settings);
    match key_slot(settings) {
        KeySlot::CustomOrigin { origin, .. } => format!(
            "Remote API key is missing for {} ({}). Add it in Settings -> Models -> Remote via {}.",
            label,
            remote_stt_origin_label(&origin),
            label
        ),
        KeySlot::CustomInvalid => format!(
            "The {} base URL is missing or invalid, so no API key can be used. Set it in Settings -> Models -> Remote via {}.",
            label, label
        ),
        KeySlot::Provider { .. } | KeySlot::Extra { .. } => {
            format!("No {label} API key is saved. Add it in Settings -> Models -> API keys.")
        }
    }
}

// ============================================================================
// Key selection
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteSttApiKey {
    pub(crate) value: String,
}

/// The key saved for exactly this provider or Custom origin. Old shared slots
/// are never used here; they are only offered for explicit reuse.
pub(crate) fn get_api_key_for_request_in(
    store: &dyn RemoteSttKeyStore,
    settings: &RemoteSttSettings,
) -> Result<RemoteSttApiKey> {
    get_api_key_in(store, settings, None)
}

/// The provider's main key (without one, its first saved key), or exactly the
/// additional key in slot `extra`.
fn get_api_key_in(
    store: &dyn RemoteSttKeyStore,
    settings: &RemoteSttSettings,
    extra: Option<u32>,
) -> Result<RemoteSttApiKey> {
    let missing = || anyhow!(missing_remote_stt_api_key_message(settings));
    let key = match (key_slot(settings), extra) {
        (KeySlot::Provider { scope, .. }, Some(slot)) => store.read(&extra_user(scope, slot))?,
        (KeySlot::Provider { scope, .. }, None) if shared::is_shared(scope) => {
            shared::resolve_in(store, scope, shared::KeyUse::Stt)?
        }
        (KeySlot::CustomOrigin { user, .. } | KeySlot::Provider { user, .. }, None) => store.read(&user)?,
        _ => return Err(missing()),
    };
    let key = key.trim();
    if key.is_empty() {
        return Err(missing());
    }
    Ok(RemoteSttApiKey {
        value: key.to_string(),
    })
}

/// Writes `key` to the empty slot `to_user` and reads it back. If the check
/// fails, the new entry is removed again so no unconfirmed copy is left.
/// Callers hold the mutation lock and have checked that `to_user` was empty.
fn copy_key_verified(store: &dyn RemoteSttKeyStore, to_user: &str, key: &str) -> Result<()> {
    store.write(to_user, key)?;
    let confirmed = store
        .read(to_user)
        .map(|stored| stored.trim() == key.trim())
        .unwrap_or(false);
    if !confirmed {
        if let Err(error) = store.delete(to_user) {
            log::warn!("Failed to remove an unconfirmed API key copy: {}", error);
        }
        bail!("The API key could not be confirmed after saving it");
    }
    Ok(())
}

fn read_meta_or_refuse(store: &dyn RemoteSttKeyStore) -> Result<KeyMeta> {
    store.read_meta().map_err(|error| {
        anyhow!(
            "The list of saved Custom API servers cannot be read, so nothing was changed: {:#}",
            error
        )
    })
}

/// Saves bookkeeping after the key itself was stored. The list only powers
/// the reuse offer, so a failure is logged instead of undoing the key change.
fn write_meta_after_key_change(store: &dyn RemoteSttKeyStore, meta: &KeyMeta) {
    if let Err(error) = store.write_meta(meta) {
        log::warn!("Failed to update the Remote STT custom server list: {:#}", error);
    }
}

// ============================================================================
// Save / clear
// ============================================================================

/// Every slot a key can be saved in on purpose: one per built-in provider and
/// kind of work, one per known Custom origin and the additional keys.
fn scoped_key_users(meta: &KeyMeta) -> Vec<String> {
    let mut users: Vec<String> = shared::all_use_slots().collect();
    users.extend(meta.custom_origins.iter().map(|origin| custom_origin_user(origin)));
    users.extend(meta.extra_keys.iter().map(|extra| extra_user(&extra.scope, extra.slot)));
    users
}

// Only drop the label when no other saved copy uses it. If a vault read
// fails, keep the label rather than losing the name of an inaccessible copy.
fn forget_last_copy(store: &dyn RemoteSttKeyStore, meta: &mut KeyMeta, user: &str, key: &str) {
    if key.trim().is_empty() { return; }
    let id = key_id(key);
    if !meta.labels.contains_key(&id) { return; }
    let mut users = vec![legacy_custom_user(), legacy_unscoped_user().into()];
    users.extend(scoped_key_users(meta));
    for other in users {
        if other == user { continue; }
        match store.read(&other) {
            Ok(value) if value.trim() != key.trim() => {}
            _ => return,
        }
    }
    meta.labels.remove(&id);
}

fn save_to_slot(
    store: &dyn RemoteSttKeyStore, slot: KeySlot, key: &str, name: Option<&str>,
) -> Result<KeyLabel> {
    let user = slot_user(&slot)?;
    let mut meta = read_meta_or_refuse(store)?;
    let previous = meta.clone();
    let old = store.read(user)?;
    if old.trim() != key.trim() {
        forget_last_copy(store, &mut meta, user, &old);
    }
    let label = meta.label(key, name.filter(|n| !n.trim().is_empty()))?;
    meta.no_default_slots.remove(user);
    match &slot {
        KeySlot::CustomOrigin { origin, .. } => meta.touch_origin(origin),
        KeySlot::Extra { scope, slot, .. } => meta.touch_extra(scope, *slot),
        _ => {}
    }
    store.write_meta(&meta)?;
    if let Err(error) = store.write(user, key) {
        store.write_meta(&previous).context("Failed to restore key names after a failed key save")?;
        return Err(error);
    }
    Ok(label)
}

/// Saves the wizard's key and settings as one serialized operation. The caller
/// holds the settings mutation lock before this function takes the credential
/// lock, so the endpoint cannot change between slot validation and persistence.
/// If either write fails, the prior key and key labels are restored.
fn save_wizard_configuration_in<F>(
    store: &dyn RemoteSttKeyStore,
    desired: &RemoteSttSettings,
    typed_preset: &str,
    typed_base_url: &str,
    key: &str,
    name: Option<&str>,
    persist_settings: F,
) -> Result<()>
where
    F: FnOnce(&RemoteSttSettings) -> Result<(), String>,
{
    let _guard = lock_credential_mutations();
    let typed_preset = typed_preset.trim();
    let is_dedicated_provider = matches!(typed_preset, "soniox" | "deepgram");
    if !is_dedicated_provider && desired.provider_preset != typed_preset {
        bail!("The Remote STT provider changed while the key was being saved. Nothing was changed; try again.");
    }

    let slot = save_slot(desired, typed_preset, typed_base_url)?;
    let user = slot_user(&slot)?;
    let previous_key = store
        .read(user)
        .map_err(|_| anyhow!("The existing Remote STT key could not be read; nothing was changed."))?;
    let previous_meta = read_meta_or_refuse(store)
        .map_err(|_| anyhow!("The saved Remote STT key names could not be read; nothing was changed."))?;
    let mut kept_meta = previous_meta.clone();
    let mut displaced = None;
    // The key being replaced stays in the shared list. It is saved first, so a
    // failure below cannot lose it.
    if let Some(provider) = shared_provider(&slot) {
        let extra = shared::keep_displaced(store, &mut kept_meta, provider, user, key)
            .map_err(|_| anyhow!("The previous API key could not be kept; nothing was changed."))?;
        displaced = extra.map(|extra| (provider, extra));
        if kept_meta != previous_meta && store.write_meta(&kept_meta).is_err() {
            drop_displaced(store, displaced);
            bail!("The saved Remote STT key names could not be updated; nothing was changed.");
        }
    }
    let mut next_meta = kept_meta.clone();
    if previous_key.trim() != key.trim() {
        forget_last_copy(store, &mut next_meta, user, &previous_key);
    }
    next_meta.label(key, name.filter(|value| !value.trim().is_empty()))?;
    if let KeySlot::CustomOrigin { origin, .. } = &slot {
        next_meta.touch_origin(origin);
    }

    // Some keychain implementations can report an error after changing an
    // entry. Always attempt restoration on a failed or unconfirmed write.
    let write_result = store.write(user, key);
    let key_confirmed = write_result.is_ok()
        && store
            .read(user)
            .map(|saved| saved.trim() == key.trim())
            .unwrap_or(false);
    if !key_confirmed {
        let rollback = restore_wizard_key(store, user, &previous_key, &previous_meta, &kept_meta, displaced);
        return Err(anyhow!(match rollback {
            Ok(()) => "The API key could not be saved; the previous key was restored.",
            Err(()) => "The API key could not be saved and rollback failed; the keychain may need review.",
        }));
    }

    if store.write_meta(&next_meta).is_err() {
        let rollback = restore_wizard_key(store, user, &previous_key, &previous_meta, &kept_meta, displaced);
        return Err(anyhow!(match rollback {
            Ok(()) => "The API key could not be saved; the previous key was restored.",
            Err(()) => "The API key could not be saved and rollback failed; the keychain may need review.",
        }));
    }

    if let Err(_settings_error) = persist_settings(desired) {
        let rollback = restore_wizard_key(store, user, &previous_key, &previous_meta, &kept_meta, displaced);
        return Err(anyhow!(match rollback {
            Ok(()) => "Remote STT settings could not be saved; the previous API key was restored.".to_string(),
            Err(()) => "Remote STT settings could not be saved and API-key rollback failed; the keychain may need review.".to_string(),
        }));
    }

    Ok(())
}

fn drop_displaced(store: &dyn RemoteSttKeyStore, displaced: Option<(&str, u32)>) {
    if let Some((provider, slot)) = displaced {
        shared::drop_unlisted_extra(store, provider, Some(slot));
    }
}

/// Best-effort compensation for a wizard save. The copy of the previous key goes
/// only once that key is back in its slot. Errors deliberately omit store
/// diagnostics because a keychain error must never echo the submitted secret.
fn restore_wizard_key(
    store: &dyn RemoteSttKeyStore,
    user: &str,
    previous_key: &str,
    previous_meta: &KeyMeta,
    kept_meta: &KeyMeta,
    displaced: Option<(&str, u32)>,
) -> std::result::Result<(), ()> {
    let restored = if previous_key.is_empty() {
        store.delete(user)
    } else {
        store.write(user, previous_key)
    }
    .is_ok()
        && store
            .read(user)
            .map(|saved| saved == previous_key)
            .unwrap_or(false);
    let meta_restored = store.write_meta(if restored { previous_meta } else { kept_meta }).is_ok();
    if restored && meta_restored {
        drop_displaced(store, displaced);
        Ok(())
    } else {
        Err(())
    }
}

pub(crate) fn save_wizard_configuration(
    desired: &RemoteSttSettings,
    typed_preset: &str,
    typed_base_url: &str,
    key: &str,
    name: Option<&str>,
    persist_settings: impl FnOnce(&RemoteSttSettings) -> Result<(), String>,
) -> Result<()> {
    save_wizard_configuration_in(
        &OsKeyStore,
        desired,
        typed_preset,
        typed_base_url,
        key,
        name,
        persist_settings,
    )
}

fn clear_slot(store: &dyn RemoteSttKeyStore, slot: KeySlot) -> Result<()> {
    let user = slot_user(&slot)?;
    let key = store.read(user)?;
    if key.is_empty() { return Ok(()); }
    let mut meta = read_meta_or_refuse(store)?;
    forget_last_copy(store, &mut meta, user, &key);
    match &slot {
        KeySlot::CustomOrigin { origin, .. } => { meta.forget_origin(origin); }
        KeySlot::Extra { scope, slot, .. } => {
            meta.extra_keys.retain(|extra| extra.scope != *scope || extra.slot != *slot);
        }
        _ => {}
    }
    store.delete(user)?;
    store.write_meta(&meta).context("The key was removed, but the list of key names could not be updated")
}

#[cfg(test)]
pub(crate) fn set_api_key_in(
    store: &dyn RemoteSttKeyStore,
    settings: &RemoteSttSettings,
    key: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    save_to_slot(store, key_slot(settings), key, None).map(|_| ())
}

/// Saves a key only if the settings still match what the user typed it for.
/// `typed_preset` and `typed_base_url` describe the screen the key was entered
/// on; if the provider or the Custom server changed in the meantime, nothing is
/// stored, so a key typed for server A can never land in server B's slot.
#[cfg(test)]
pub(crate) fn set_api_key_for_context_in(
    store: &dyn RemoteSttKeyStore,
    current: &RemoteSttSettings,
    typed_preset: &str,
    typed_base_url: &str,
    key: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    let slot = slot_for_context(current, typed_preset, typed_base_url, "saved")?;
    save_to_slot(store, slot, key, None).map(|_| ())
}

#[cfg(test)]
pub(crate) fn clear_api_key_in(
    store: &dyn RemoteSttKeyStore,
    settings: &RemoteSttSettings,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    clear_slot(store, key_slot(settings))
}

/// Clears a key only if the settings still show the provider and Custom server
/// the user pressed Clear for.
#[cfg(test)]
pub(crate) fn clear_api_key_for_context_in(
    store: &dyn RemoteSttKeyStore,
    current: &RemoteSttSettings,
    typed_preset: &str,
    typed_base_url: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    let slot = slot_for_context(current, typed_preset, typed_base_url, "cleared")?;
    clear_slot(store, slot)
}

// ============================================================================
// Explicit reuse of a saved key
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSttKeyReuseSourceKind {
    /// A key saved for another Custom server.
    CustomOrigin,
    /// The old single Custom slot, whose server is unknown.
    LegacyCustom,
    /// The old key shared by all providers, whose vendor is unknown.
    LegacyShared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSttKeyReuseOffer {
    /// Origin of the saved key, [`LEGACY_CUSTOM_REUSE_SOURCE`] or
    /// [`LEGACY_SHARED_REUSE_SOURCE`].
    pub source_id: String,
    pub source_kind: RemoteSttKeyReuseSourceKind,
    /// Server of the saved key; `None` for the old slots, whose server is unknown.
    pub source_label: Option<String>,
    pub key_name: String,
    pub key_number: u32,
    /// Custom server or provider the key would be sent to.
    pub target_label: String,
}

/// Presets that may be offered the old shared key: the only ones that existed
/// when keys were not scoped.
fn may_offer_legacy_shared(slot: &KeySlot) -> bool {
    match slot {
        KeySlot::Provider { scope, .. } => {
            matches!(*scope, REMOTE_STT_PRESET_GROQ | REMOTE_STT_PRESET_OPENAI)
        }
        KeySlot::CustomOrigin { .. } => true,
        KeySlot::Extra { .. } | KeySlot::CustomInvalid => false,
    }
}

/// Offers a saved key when the current provider or Custom server has none.
/// Never copies anything by itself.
pub(crate) fn key_reuse_offers_in(
    store: &dyn RemoteSttKeyStore,
    settings: &RemoteSttSettings,
) -> Result<Vec<RemoteSttKeyReuseOffer>> {
    let slot = key_slot(settings);
    let (user, origin) = match &slot {
        KeySlot::Extra { .. } | KeySlot::CustomInvalid => return Ok(Vec::new()),
        KeySlot::Provider { user, .. } => (user.clone(), None),
        KeySlot::CustomOrigin { origin, user } => (user.clone(), Some(origin.clone())),
    };
    if !store.read(&user)?.trim().is_empty() {
        return Ok(Vec::new());
    }
    let target_label = match &origin {
        Some(origin) => remote_stt_origin_label(origin),
        None => remote_stt_api_key_provider_label(settings).to_string(),
    };

    let _guard = lock_credential_mutations();
    let mut meta = store.read_meta()?;
    let before = meta.last_number;
    let mut offers = Vec::new();
    if let Some(origin) = &origin {
        for candidate in meta.custom_origins.clone().iter().rev() {
            if candidate == origin {
                continue;
            }
            match store.read(&custom_origin_user(candidate)) {
                Ok(key) if !key.trim().is_empty() => {
                    let (source_label, target_label) =
                        remote_stt_origin_label_pair(candidate, origin);
                    let label = meta.label(&key, None)?;
                    offers.push(RemoteSttKeyReuseOffer {
                        source_id: candidate.clone(),
                        source_kind: RemoteSttKeyReuseSourceKind::CustomOrigin,
                        source_label: Some(source_label),
                        key_name: label.display(),
                        key_number: label.number,
                        target_label,
                    });
                }
                Ok(_) => {}
                Err(error) => log::warn!("Failed to read a saved Custom API key: {}", error),
            }
        }

        let old = store.read(&legacy_custom_user())?;
        if !old.trim().is_empty() {
            let label = meta.label(&old, None)?;
            offers.push(RemoteSttKeyReuseOffer {
                source_id: LEGACY_CUSTOM_REUSE_SOURCE.to_string(),
                source_kind: RemoteSttKeyReuseSourceKind::LegacyCustom,
                key_name: label.display(),
                key_number: label.number,
                source_label: None,
                target_label: target_label.clone(),
            });
        }
    }

    let old = if may_offer_legacy_shared(&slot) { store.read(legacy_unscoped_user())? } else { String::new() };
    if !old.trim().is_empty() {
        let label = meta.label(&old, None)?;
        offers.push(RemoteSttKeyReuseOffer {
            source_id: LEGACY_SHARED_REUSE_SOURCE.to_string(),
            source_kind: RemoteSttKeyReuseSourceKind::LegacyShared,
            key_name: label.display(),
            key_number: label.number,
            source_label: None,
            target_label,
        });
    }
    if before != meta.last_number { store.write_meta(&meta)?; }
    Ok(offers)
}

/// Puts the saved key named by `source_id` into the current slot, after the
/// user explicitly agreed. `typed_preset` and `typed_base_url` are what the
/// user saw; if the settings moved to another provider or server meanwhile,
/// nothing is copied. The source remains available until explicitly deleted.
pub(crate) fn reuse_saved_api_key_in(
    store: &dyn RemoteSttKeyStore,
    current: &RemoteSttSettings,
    source_id: &str,
    expected: Option<u32>,
    typed_preset: &str,
    typed_base_url: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    let slot = slot_for_context(current, typed_preset, typed_base_url, "reused")?;
    let (user, origin) = match &slot {
        KeySlot::CustomOrigin { origin, user } => (user.clone(), Some(origin.clone())),
        KeySlot::Provider { user, .. } if may_offer_legacy_shared(&slot) => (user.clone(), None),
        _ => bail!("Saved keys can only be reused for Groq, GPT Realtime or the Custom API provider."),
    };
    let target_label = match &origin {
        Some(origin) => remote_stt_origin_label(origin),
        None => remote_stt_api_key_provider_label(current).to_string(),
    };
    if !store.read(&user)?.trim().is_empty() {
        bail!("An API key is already saved for {}.", target_label);
    }
    // Read the list before any key is written, so an unreadable list stops
    // the change instead of being overwritten.
    let mut meta = match &origin {
        Some(_) => Some(read_meta_or_refuse(store)?),
        None => None,
    };

    let read_source = |source_user: &str| -> Result<String> {
        let key = store.read(source_user)?;
        if key.trim().is_empty() {
            bail!("The saved key no longer exists.");
        }
        if let Some(number) = expected {
            if store.read_meta()?.labels.get(&key_id(&key)).map(|l| l.number) != Some(number) {
                bail!("The saved key changed. Choose it again.");
            }
        }
        Ok(key.trim().to_string())
    };

    match source_id {
        LEGACY_SHARED_REUSE_SOURCE => {
            let key = read_source(legacy_unscoped_user())?;
            copy_key_verified(store, &user, &key)?;
        }
        LEGACY_CUSTOM_REUSE_SOURCE => {
            if origin.is_none() {
                bail!("The saved Custom API key can only be reused for a Custom server.");
            }
            let legacy_user = legacy_custom_user();
            let key = read_source(&legacy_user)?;
            copy_key_verified(store, &user, &key)?;
        }
        _ => {
            let Some(target_origin) = &origin else {
                bail!("A Custom server's key can only be reused for another Custom server.");
            };
            // Normalize so the id can only ever address another Custom origin slot.
            let source_origin = remote_stt_custom_origin(source_id)
                .ok_or_else(|| anyhow!("The saved key's server is not a valid URL."))?;
            if &source_origin == target_origin {
                bail!("The saved key already belongs to this server.");
            }
            let key = read_source(&custom_origin_user(&source_origin))?;
            copy_key_verified(store, &user, &key)?;
        }
    }

    if let (Some(origin), Some(meta)) = (&origin, meta.as_mut()) {
        meta.touch_origin(origin);
        write_meta_after_key_change(store, meta);
    }
    Ok(())
}

// ============================================================================
// One-time migration of keys saved by release 1.0.60
// ============================================================================

/// Release 1.0.60 kept one Custom key for whatever server was configured and
/// an older unscoped key that served Groq, OpenAI and Custom. Per legacy slot:
/// 1. a key already saved in a slot of its own is a duplicate and is deleted;
/// 2. otherwise it moves to the slot 1.0.60 would have sent it to for the
///    current settings, if that slot is empty;
/// 3. otherwise it stays, and the user decides (reuse or delete).
///
/// Runs under the credential lock, is safe to repeat, and never stops the app:
/// problems are logged and the key stays where it is. A key is always written
/// and read back before the old copy is deleted.
fn migrate_previous_release_keys_in(store: &dyn RemoteSttKeyStore, settings: &RemoteSttSettings) {
    let _guard = lock_credential_mutations();
    // Custom first: a moved Custom key can then make the shared key a duplicate.
    let custom_target = matches!(key_slot(settings), KeySlot::CustomOrigin { .. });
    for (legacy_user, may_move) in [
        (legacy_custom_user(), custom_target),
        (legacy_unscoped_user().to_string(), may_offer_legacy_shared(&key_slot(settings))),
    ] {
        if let Err(error) = migrate_previous_key(store, settings, &legacy_user, may_move) {
            log::warn!("Could not migrate the saved API key {}: {:#}", legacy_user, error);
        }
    }
}

fn migrate_previous_key(
    store: &dyn RemoteSttKeyStore, settings: &RemoteSttSettings, legacy_user: &str, may_move: bool,
) -> Result<()> {
    let key = store.read(legacy_user)?;
    let key = key.trim();
    if key.is_empty() {
        return Ok(());
    }
    let slot = key_slot(settings);
    let mut meta = store.read_meta().unwrap_or_default();
    if let KeySlot::CustomOrigin { origin, .. } = &slot {
        meta.custom_origins.push(origin.clone());
    }
    // Keys saved for other work do not count: the old key may belong to a server
    // that never uses them.
    let duplicate = scoped_key_users(&meta)
        .iter()
        .filter(|user| !shared::is_other_work_slot(user))
        .any(|user| store.read(user).is_ok_and(|saved| saved.trim() == key));
    if duplicate {
        store.delete(legacy_user)?;
        log::info!("Removed the old API key {}: the same key is saved for its provider.", legacy_user);
        return Ok(());
    }
    if !may_move {
        return Ok(());
    }
    let target = slot_user(&slot)?.to_string();
    if !store.read(&target)?.trim().is_empty() {
        return Ok(());
    }
    save_to_slot(store, slot, key, None)?;
    if store.read(&target)?.trim() != key {
        if let Err(error) = store.delete(&target) {
            log::warn!("Failed to remove an unconfirmed API key copy: {}", error);
        }
        bail!("The API key could not be confirmed after moving it");
    }
    store.delete(legacy_user)?;
    log::info!("Moved the old API key {} to {}.", legacy_user, target);
    Ok(())
}

// ============================================================================
// Public API on the real store
// ============================================================================

/// Call once at startup, after [`init`] and the key store are ready.
pub fn migrate_previous_release_keys(settings: &RemoteSttSettings) {
    migrate_previous_release_keys_in(&OsKeyStore, settings)
}

pub(crate) fn get_remote_stt_api_key_for_request(
    settings: &RemoteSttSettings,
) -> Result<RemoteSttApiKey> {
    get_api_key_for_request_in(&OsKeyStore, settings)
}

/// Key of a fallback step: the main key, or the additional key in slot `extra`.
pub(crate) fn get_fallback_api_key(
    settings: &RemoteSttSettings,
    extra: Option<u32>,
) -> Result<RemoteSttApiKey> {
    get_api_key_in(&OsKeyStore, settings, extra)
}

pub fn get_remote_stt_api_key(settings: &RemoteSttSettings) -> Result<String> {
    get_remote_stt_api_key_for_request(settings).map(|api_key| api_key.value)
}

fn managed_slot(current: &RemoteSttSettings, preset: &str, url: &str) -> Result<KeySlot> {
    match preset {
        "soniox" | "deepgram" => Ok(KeySlot::Provider { scope: "dedicated", user: preset.into() }),
        LEGACY_CUSTOM_REUSE_SOURCE => Ok(KeySlot::Provider { scope: "legacy", user: legacy_custom_user() }),
        LEGACY_SHARED_REUSE_SOURCE => Ok(KeySlot::Provider { scope: "legacy", user: legacy_unscoped_user().into() }),
        _ => slot_for_context(current, preset, url, "updated"),
    }
}

/// The provider of a main key slot that belongs to the shared key list.
fn shared_provider(slot: &KeySlot) -> Option<&str> {
    match slot {
        KeySlot::Provider { scope: "dedicated", user } => Some(user),
        KeySlot::Provider { scope, .. } if shared::is_shared(scope) => Some(scope),
        _ => None,
    }
}

fn slot_user(slot: &KeySlot) -> Result<&str> {
    match slot {
        KeySlot::Provider { user, .. } | KeySlot::CustomOrigin { user, .. }
        | KeySlot::Extra { user, .. } => Ok(user),
        KeySlot::CustomInvalid => bail!("Enter a valid server address."),
    }
}

pub fn save_named_key(
    current: &RemoteSttSettings, preset: &str, url: &str, key: &str, name: Option<&str>,
) -> Result<KeyLabel> {
    let _guard = lock_credential_mutations();
    let slot = save_slot(current, preset, url)?;
    if matches!(slot, KeySlot::Provider { scope: "legacy", .. }) {
        bail!("Previous-version keys cannot be replaced.");
    }
    if let Some(provider) = shared_provider(&slot) {
        return shared::choose_key(&OsKeyStore, provider, shared::KeyUse::Stt, key, name);
    }
    save_to_slot(&OsKeyStore, slot, key, name)
}

/// Primary preset and key provider of a fallback destination.
fn fallback_target(target: &str) -> Option<(&'static str, &'static str)> {
    Some(match target {
        "astra_fallback_openai" => ("codex", REMOTE_STT_PRESET_OPENAI),
        "astra_fallback_openrouter" => ("codex", "openrouter"),
        "gemini_fallback_google" => ("antigravity", "google"),
        "gemini_fallback_vertex" => ("antigravity", "vertex"),
        "gemini_fallback_vercel" => ("antigravity", "vercel"),
        "gemini_fallback_openrouter" => ("antigravity", "openrouter"),
        _ => return None,
    })
}

// Explicit fallback destinations keep ordinary provider edits bound to their original context.
fn save_slot(current: &RemoteSttSettings, preset: &str, url: &str) -> Result<KeySlot> {
    let Some((primary, scope)) = fallback_target(preset) else {
        return managed_slot(current, preset, url);
    };
    if current.provider_preset != primary || !url.is_empty() {
        bail!("The primary route changed. Review the fallback destination and try again.");
    }
    Ok(KeySlot::Provider { scope, user: provider_user(scope) })
}

/// A saved key of a fallback destination, without its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct FallbackKey {
    pub target: String,
    /// `None` is the provider's main key.
    pub slot: Option<u32>,
    pub label: KeyLabel,
}

fn list_fallback_keys_in(
    store: &dyn RemoteSttKeyStore, targets: &[String],
) -> Result<Vec<FallbackKey>> {
    let _guard = lock_credential_mutations();
    let mut meta = read_meta_or_refuse(store)?;
    let before = meta.last_number;
    let mut added = false;
    let mut keys = Vec::new();
    for target in targets {
        let (_, scope) = fallback_target(target).context("Unknown fallback provider.")?;
        added |= shared::add_missing_extras(store, &mut meta, scope)?;
        let extras = meta.extra_keys.iter().filter(|extra| extra.scope == scope).map(|extra| extra.slot);
        for slot in std::iter::once(None).chain(extras.map(Some)).collect::<Vec<_>>() {
            let key = match slot {
                None => shared::resolve_in(store, scope, shared::KeyUse::Stt)?,
                Some(slot) => store.read(&extra_user(scope, slot))?,
            };
            if !key.trim().is_empty() {
                keys.push(FallbackKey { target: target.clone(), slot, label: meta.label(&key, None)? });
            }
        }
    }
    if added || before != meta.last_number { store.write_meta(&meta)?; }
    Ok(keys)
}

/// The main (`None`) or additional key slot of a fallback destination.
#[cfg(test)]
fn fallback_slot(current: &RemoteSttSettings, target: &str, slot: Option<u32>) -> Result<KeySlot> {
    let (_, scope) = fallback_target(target).context("Unknown fallback provider.")?;
    let main = save_slot(current, target, "")?;
    Ok(slot.map_or(main, |slot| KeySlot::Extra { scope, slot, user: extra_user(scope, slot) }))
}

/// Saves an additional key: a new one, or a replacement of `replace` (its slot
/// and the label number the user saw).
#[cfg(test)]
fn save_extra_key_in(
    store: &dyn RemoteSttKeyStore, current: &RemoteSttSettings, target: &str,
    replace: Option<(u32, u32)>, key: &str, name: Option<&str>,
) -> Result<FallbackKey> {
    let _guard = lock_credential_mutations();
    if key.trim().is_empty() { bail!("Enter an API key."); }
    let meta = read_meta_or_refuse(store)?;
    let slot = match replace {
        Some((slot, _)) => slot,
        None => meta.last_extra_slot.checked_add(1).context("No key slots available")?,
    };
    let key_slot = fallback_slot(current, target, Some(slot))?;
    let KeySlot::Extra { scope, .. } = &key_slot else { bail!("Unknown fallback provider.") };
    if let Some((_, expected)) = replace {
        let old = store.read(slot_user(&key_slot)?)?;
        if !meta.has_extra(scope, slot) || meta.labels.get(&key_id(&old)).map(|l| l.number) != Some(expected) {
            bail!("The saved key changed. Review it and try again.");
        }
    }
    let others = meta.extra_keys.iter()
        .filter(|extra| extra.scope == *scope && extra.slot != slot)
        .map(|extra| extra_user(scope, extra.slot));
    for user in std::iter::once(provider_user(scope)).chain(others) {
        if store.read(&user)?.trim() == key.trim() {
            bail!("This key is already saved for this provider.");
        }
    }
    let label = save_to_slot(store, key_slot, key.trim(), name)?;
    Ok(FallbackKey { target: target.into(), slot: Some(slot), label })
}

pub fn list_fallback_keys(targets: &[String]) -> Result<Vec<FallbackKey>> {
    list_fallback_keys_in(&OsKeyStore, targets)
}

fn manage_in(
    store: &dyn RemoteSttKeyStore, slot: KeySlot, expected: Option<u32>,
    name: Option<&str>, remove: bool,
) -> Result<Option<KeyLabel>> {
    let _guard = lock_credential_mutations();
    let key = store.read(slot_user(&slot)?)?;
    if key.trim().is_empty() {
        if remove || name.is_some() { bail!("The key no longer exists."); }
        return Ok(None);
    }
    let mut meta = read_meta_or_refuse(store)?;
    let old_number = meta.last_number;
    if (remove || name.is_some()) && (expected.is_none() ||
        meta.labels.get(&key_id(&key)).map(|l| l.number) != expected) {
        bail!("The saved key changed. Review it and try again.");
    }
    if remove {
        clear_slot(store, slot)?;
        return Ok(None);
    }
    let label = meta.label(&key, name)?;
    if name.is_some() || old_number != meta.last_number { store.write_meta(&meta)?; }
    Ok(Some(label))
}

pub fn manage_key(
    current: &RemoteSttSettings, preset: &str, url: &str, expected: Option<u32>,
    name: Option<&str>, remove: bool,
) -> Result<Option<KeyLabel>> {
    manage_in(&OsKeyStore, managed_slot(current, preset, url)?, expected, name, remove)
}

pub fn has_remote_stt_api_key(settings: &RemoteSttSettings) -> bool {
    if settings.provider_preset == "codex" {
        return super::astra_stt::codex_path().is_ok();
    }
    if settings.provider_preset == "antigravity" {
        return super::subscription_cli::antigravity_stt_exe().is_ok();
    }
    get_remote_stt_api_key(settings)
        .map(|key| !key.trim().is_empty())
        .unwrap_or(false)
}

pub fn remote_stt_key_reuse_offer(
    settings: &RemoteSttSettings,
) -> Result<Vec<RemoteSttKeyReuseOffer>> {
    key_reuse_offers_in(&OsKeyStore, settings)
}

pub fn reuse_saved_api_key(
    current: &RemoteSttSettings,
    source_id: &str,
    expected: Option<u32>,
    typed_preset: &str,
    typed_base_url: &str,
) -> Result<()> {
    reuse_saved_api_key_in(&OsKeyStore, current, source_id, expected, typed_preset, typed_base_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Duration;

    /// In-memory key store with failure injection. Never touches real
    /// credentials. Every change asserts that it runs under the mutation lock.
    #[derive(Default)]
    pub(super) struct MemoryStore {
        keys: Mutex<BTreeMap<String, String>>,
        /// Raw JSON of the bookkeeping file; `None` when it does not exist.
        meta: Mutex<Option<String>>,
        pub(super) failing_writes: Mutex<BTreeSet<String>>,
        /// Users whose next write mutates the value and then reports failure.
        partial_write_failures: Mutex<BTreeSet<String>>,
        failing_deletes: Mutex<BTreeSet<String>>,
        /// Users whose stored value reads back differently (a broken vault).
        corrupt_reads: Mutex<BTreeSet<String>>,
        pub(super) fail_meta_writes: Mutex<bool>,
        slow_reads: Mutex<BTreeSet<String>>,
    }

    impl MemoryStore {
        pub(super) fn with(entries: &[(&str, &str)]) -> Self {
            let store = Self::default();
            for (user, key) in entries {
                store
                    .keys
                    .lock()
                    .unwrap()
                    .insert(user.to_string(), key.to_string());
            }
            store
        }

        pub(super) fn get(&self, user: &str) -> Option<String> {
            self.keys.lock().unwrap().get(user).cloned()
        }

        pub(super) fn raw_meta(&self) -> Option<String> {
            self.meta.lock().unwrap().clone()
        }

        fn set_raw_meta(&self, text: &str) {
            *self.meta.lock().unwrap() = Some(text.to_string());
        }

        pub(super) fn key_count(&self) -> usize {
            self.keys.lock().unwrap().len()
        }
    }

    impl RemoteSttKeyStore for MemoryStore {
        fn read(&self, user: &str) -> Result<String> {
            if self.slow_reads.lock().unwrap().contains(user) {
                std::thread::sleep(Duration::from_millis(60));
            }
            let value = self.get(user).unwrap_or_default();
            if !value.is_empty() && self.corrupt_reads.lock().unwrap().contains(user) {
                return Ok(format!("{value}-garbled"));
            }
            Ok(value)
        }

        fn write(&self, user: &str, key: &str) -> Result<()> {
            assert!(mutation_lock_held(), "key written outside the mutation lock");
            if self.failing_writes.lock().unwrap().contains(user) {
                bail!("simulated write failure");
            }
            self.keys
                .lock()
                .unwrap()
                .insert(user.to_string(), key.to_string());
            if self.partial_write_failures.lock().unwrap().remove(user) {
                bail!("simulated write failure after changing the value");
            }
            Ok(())
        }

        fn delete(&self, user: &str) -> Result<()> {
            assert!(mutation_lock_held(), "key deleted outside the mutation lock");
            if self.failing_deletes.lock().unwrap().contains(user) {
                bail!("simulated delete failure");
            }
            self.keys.lock().unwrap().remove(user);
            Ok(())
        }

        fn read_meta(&self) -> Result<KeyMeta> {
            match self.raw_meta() {
                Some(text) => Ok(serde_json::from_str(&text)?),
                None => Ok(KeyMeta::default()),
            }
        }

        fn write_meta(&self, meta: &KeyMeta) -> Result<()> {
            assert!(mutation_lock_held(), "key list written outside the mutation lock");
            if *self.fail_meta_writes.lock().unwrap() {
                bail!("simulated key list write failure");
            }
            *self.meta.lock().unwrap() = Some(serde_json::to_string(meta)?);
            Ok(())
        }
    }

    const GROQ_KEY: &str = "gsk_testgroqkey0000";
    const OPENAI_KEY: &str = "sk-proj-testopenaikey0000";
    const LEGACY_CUSTOM: &str = "remote_stt_api_key_custom";
    const LEGACY_SHARED: &str = "remote_stt_api_key";

    fn settings(preset: &str, base_url: &str) -> RemoteSttSettings {
        RemoteSttSettings {
            base_url: base_url.to_string(),
            provider_preset: preset.to_string(),
            allow_insecure_http: false,
            model_id: "test-model".to_string(),
            debug_capture: false,
            debug_mode: crate::settings::RemoteSttDebugMode::Normal,
            unsafe_log_secrets: false,
        }
    }

    fn custom(base_url: &str) -> RemoteSttSettings {
        settings(REMOTE_STT_PRESET_CUSTOM, base_url)
    }

    fn groq() -> RemoteSttSettings {
        settings(REMOTE_STT_PRESET_GROQ, "https://api.groq.com/openai/v1")
    }

    fn openai() -> RemoteSttSettings {
        settings(REMOTE_STT_PRESET_OPENAI, "https://api.openai.com/v1")
    }

    fn key_for(store: &MemoryStore, settings: &RemoteSttSettings) -> Option<String> {
        get_api_key_for_request_in(store, settings)
            .ok()
            .map(|key| key.value)
    }

    fn key_reuse_offer_in(store: &MemoryStore, settings: &RemoteSttSettings) -> Result<Option<RemoteSttKeyReuseOffer>> {
        Ok(key_reuse_offers_in(store, settings)?.into_iter().next())
    }

    fn reuse(
        store: &MemoryStore,
        current: &RemoteSttSettings,
        source_id: &str,
    ) -> Result<()> {
        reuse_saved_api_key_in(
            store,
            current,
            source_id,
            None,
            &current.provider_preset,
            &current.base_url,
        )
    }

    #[test]
    fn custom_origin_normalizes_scheme_host_and_port_and_ignores_path() {
        assert_eq!(
            remote_stt_custom_origin("https://API.Example.com/v1/").as_deref(),
            Some("https://api.example.com:443")
        );
        assert_eq!(
            remote_stt_custom_origin(" HTTP://localhost:8080/openai/v1 ").as_deref(),
            Some("http://localhost:8080")
        );
        assert_eq!(
            remote_stt_custom_origin("http://[::1]/v1").as_deref(),
            Some("http://[::1]:80")
        );
        assert_eq!(
            remote_stt_custom_origin("https://example.com:443/a"),
            remote_stt_custom_origin("https://example.com/b")
        );
        assert_ne!(
            remote_stt_custom_origin("https://example.com:8443/v1"),
            remote_stt_custom_origin("https://example.com/v1")
        );
        assert_ne!(
            remote_stt_custom_origin("http://example.com/v1"),
            remote_stt_custom_origin("https://example.com/v1")
        );
        assert_eq!(remote_stt_custom_origin(""), None);
        assert_eq!(remote_stt_custom_origin("example.com/v1"), None);
        assert_eq!(remote_stt_custom_origin("ftp://example.com"), None);
    }

    #[test]
    fn custom_keys_are_isolated_per_origin() {
        let store = MemoryStore::default();
        let a = custom("https://a.example.com/v1");
        let b = custom("https://b.example.com/v1");

        set_api_key_in(&store, &a, "key-a").unwrap();

        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));
        assert_eq!(key_for(&store, &b), None);
        let error = get_api_key_for_request_in(&store, &b).unwrap_err();
        assert!(error.to_string().contains("b.example.com"));

        set_api_key_in(&store, &b, "key-b").unwrap();
        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));
        assert_eq!(key_for(&store, &b).as_deref(), Some("key-b"));

        // Switching back to A reuses A's key automatically.
        clear_api_key_in(&store, &b).unwrap();
        assert_eq!(key_for(&store, &b), None);
        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));
    }

    #[test]
    fn same_origin_with_different_path_shares_the_key() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://Example.com/v1"), "shared").unwrap();

        assert_eq!(
            key_for(&store, &custom("https://example.com:443/openai/v2/")).as_deref(),
            Some("shared")
        );
        assert_eq!(key_for(&store, &custom("https://example.com:8443/v1")), None);
        assert_eq!(key_for(&store, &custom("http://example.com/v1")), None);
    }

    #[test]
    fn custom_preset_without_valid_base_url_has_no_key_and_refuses_saves() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old")]);
        let invalid = custom("not a url");

        assert_eq!(key_for(&store, &invalid), None);
        assert!(set_api_key_in(&store, &invalid, "key").is_err());
        assert_eq!(remote_stt_api_key_user(&invalid), None);
    }

    /// Finding 8: no provider ever uses an old shared slot automatically,
    /// whatever the key looks like.
    #[test]
    fn old_shared_slots_are_never_used_automatically() {
        for legacy in [GROQ_KEY, OPENAI_KEY, "sk-litellm-proxy-key"] {
            let store = MemoryStore::with(&[(LEGACY_SHARED, legacy), (LEGACY_CUSTOM, "old-custom")]);
            for preset in ["groq", "openai", "vercel", "google", "vertex", "reson8", "elevenlabs"] {
                assert_eq!(key_for(&store, &settings(preset, "")), None, "{preset}");
            }
            assert_eq!(key_for(&store, &custom("https://my-server.example.com/v1")), None);
            assert_eq!(
                key_for(&store, &settings("something-else", "https://my-server.example.com/v1")),
                None
            );
            // Both old entries are preserved until the user acts.
            assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some(legacy));
            assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        }
    }

    /// Finding 8: the old shared key is only offered, for Groq, OpenAI and
    /// Custom while they have no key, and is copied only on explicit reuse.
    #[test]
    fn old_shared_key_is_offered_and_copied_only_on_explicit_reuse() {
        let store = MemoryStore::with(&[(LEGACY_SHARED, "sk-unknown-vendor")]);

        for target in [groq(), openai(), custom("https://my-server.example.com/v1")] {
            let offer = key_reuse_offer_in(&store, &target).unwrap().unwrap();
            assert_eq!(offer.source_id, LEGACY_SHARED_REUSE_SOURCE);
            assert_eq!(offer.source_kind, RemoteSttKeyReuseSourceKind::LegacyShared);
            assert_eq!(offer.source_label, None);
        }
        assert_eq!(
            key_reuse_offer_in(&store, &groq()).unwrap().unwrap().target_label,
            "Groq"
        );
        for preset in ["vercel", "google", "vertex", "reson8", "elevenlabs"] {
            assert_eq!(key_reuse_offer_in(&store, &settings(preset, "")).unwrap(), None);
            assert!(reuse(&store, &settings(preset, ""), LEGACY_SHARED_REUSE_SOURCE).is_err());
        }
        // Offering copies nothing.
        assert_eq!(store.key_count(), 1);

        reuse(&store, &openai(), LEGACY_SHARED_REUSE_SOURCE).unwrap();
        assert_eq!(key_for(&store, &openai()).as_deref(), Some("sk-unknown-vendor"));
        assert!(store.get(LEGACY_SHARED).is_some());
        assert!(key_reuse_offer_in(&store, &groq()).unwrap().is_some());
    }

    /// Findings 6 and 8: a provider with its own key is never offered the old
    /// key, explicit reuse never overwrites it, and clearing never brings the
    /// old key back.
    #[test]
    fn old_shared_key_never_overwrites_or_resurrects_a_provider_key() {
        let store = MemoryStore::with(&[(LEGACY_SHARED, GROQ_KEY)]);
        set_api_key_in(&store, &groq(), "gsk_newer").unwrap();

        assert_eq!(key_reuse_offer_in(&store, &groq()).unwrap(), None);
        assert!(reuse(&store, &groq(), LEGACY_SHARED_REUSE_SOURCE).is_err());
        assert_eq!(key_for(&store, &groq()).as_deref(), Some("gsk_newer"));

        clear_api_key_in(&store, &groq()).unwrap();
        assert_eq!(key_for(&store, &groq()), None);
        // The old entry is still there, but only as an offer.
        assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some(GROQ_KEY));
        assert_eq!(key_for(&store, &groq()), None);
    }

    /// Finding 5: Clear only deletes the key of the provider and server the
    /// user saw.
    #[test]
    fn clear_is_refused_when_provider_or_custom_origin_changed_meanwhile() {
        let store = MemoryStore::default();
        let a = custom("https://a.example.com/v1");
        let b = custom("https://b.example.com/v1");
        set_api_key_in(&store, &a, "key-a").unwrap();
        set_api_key_in(&store, &b, "key-b").unwrap();
        set_api_key_in(&store, &groq(), GROQ_KEY).unwrap();

        // The user pressed Clear on A, but the settings already point at B.
        let error =
            clear_api_key_for_context_in(&store, &b, "custom", "https://a.example.com/v1")
                .unwrap_err();
        assert!(error.to_string().contains("base URL changed"));
        assert_eq!(key_for(&store, &b).as_deref(), Some("key-b"));
        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));

        assert!(clear_api_key_for_context_in(&store, &b, "groq", "").is_err());
        assert!(clear_api_key_for_context_in(&store, &groq(), "custom", "https://b.example.com")
            .is_err());
        assert_eq!(key_for(&store, &groq()).as_deref(), Some(GROQ_KEY));

        clear_api_key_for_context_in(&store, &b, "custom", "https://B.example.com/v2").unwrap();
        assert_eq!(key_for(&store, &b), None);
        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));
    }

    #[test]
    fn label_is_released_only_after_the_last_copy_is_removed() {
        let store = MemoryStore::default();
        let a = custom("https://a.example");
        let b = custom("https://b.example");
        set_api_key_in(&store, &a, "secret").unwrap();
        let label = manage_in(&store, key_slot(&a), None, None, false).unwrap().unwrap();
        manage_in(&store, key_slot(&a), Some(label.number), Some("Work"), false).unwrap();
        reuse(&store, &b, "https://a.example").unwrap();
        clear_api_key_in(&store, &a).unwrap();
        assert_eq!(manage_in(&store, key_slot(&b), None, None, false).unwrap().unwrap().name, "Work");
        clear_api_key_in(&store, &b).unwrap();
        let mut meta = store.read_meta().unwrap();
        assert!(meta.label("other", Some("work")).is_ok());
    }

    #[test]
    fn failed_save_does_not_reserve_a_number_or_replace_a_label() {
        let store = MemoryStore::default();
        let target = custom("https://a.example");
        set_api_key_in(&store, &target, "old").unwrap();
        let before = store.read_meta().unwrap();
        store.failing_writes.lock().unwrap().insert(remote_stt_api_key_user(&target).unwrap());
        assert!(set_api_key_in(&store, &target, "replacement").is_err());
        assert_eq!(store.read_meta().unwrap(), before);
        assert_eq!(key_for(&store, &target).as_deref(), Some("old"));
    }

    #[test]
    fn names_are_unique_and_automatic_numbers_survive_renames_and_restart() {
        let mut meta = KeyMeta::default();
        assert_eq!(meta.label("first-secret", None).unwrap().display(), "unnamed key 1");
        assert_eq!(meta.label("second-secret", None).unwrap().display(), "unnamed key 2");
        assert_eq!(meta.label("first-secret", Some(" Work ")).unwrap().display(), "Work");
        assert!(meta.label("second-secret", Some("work")).is_err());
        assert!(meta.label("second-secret", Some("UNNAMED KEY 3")).is_err());
        let serialized = serde_json::to_string(&meta).unwrap();
        assert!(!serialized.contains("first-secret"));
        let mut meta: KeyMeta = serde_json::from_str(&serialized).unwrap();
        assert_eq!(meta.label("first-secret", None).unwrap().display(), "Work");
        assert_eq!(meta.label("first-secret", Some("")).unwrap().display(), "unnamed key 1");
        assert_eq!(meta.label("third-secret", None).unwrap().display(), "unnamed key 3");
    }

    #[test]
    fn stale_confirmation_cannot_delete_or_copy_a_replaced_key() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "original")]);
        let current = custom("https://a.example");
        let slot = managed_slot(&current, LEGACY_CUSTOM_REUSE_SOURCE, "").unwrap();
        let label = manage_in(&store, slot.clone(), None, None, false).unwrap().unwrap();
        store.keys.lock().unwrap().insert(LEGACY_CUSTOM.into(), "replacement".into());
        assert!(manage_in(&store, slot.clone(), Some(label.number), None, true).is_err());
        assert!(reuse_saved_api_key_in(&store, &current, LEGACY_CUSTOM_REUSE_SOURCE,
            Some(label.number), "custom", &current.base_url).is_err());
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("replacement"));
        let new = manage_in(&store, slot.clone(), None, None, false).unwrap().unwrap();
        manage_in(&store, slot, Some(new.number), None, true).unwrap();
        assert_eq!(store.get(LEGACY_CUSTOM), None);
    }

    #[test]
    fn wizard_test_rejects_another_preset_or_server() {
        assert!(check_test_destination(&groq(), "openai", "").is_err());
        let current = custom("https://a.example/v1");
        assert!(check_test_destination(&current, "custom", "https://b.example").is_err());
        assert!(check_test_destination(&current, "custom", "https://a.example/v2").is_ok());
        assert!(check_test_destination(&groq(), "groq", "").is_ok());
    }

    #[test]
    fn save_is_refused_when_custom_origin_changed_meanwhile() {
        let store = MemoryStore::default();
        let now_b = custom("https://b.example.com/v1");

        let error =
            set_api_key_for_context_in(&store, &now_b, "custom", "https://a.example.com/v1", "key-a")
                .unwrap_err();
        assert!(error.to_string().contains("base URL changed"));
        assert_eq!(key_for(&store, &now_b), None);
        assert_eq!(key_for(&store, &custom("https://a.example.com/v1")), None);
        assert_eq!(store.key_count(), 0);

        // Same origin with another path is the same server.
        set_api_key_for_context_in(&store, &now_b, "custom", "https://B.example.com/v2", "key-b")
            .unwrap();
        assert_eq!(key_for(&store, &now_b).as_deref(), Some("key-b"));
    }

    #[test]
    fn save_is_refused_when_provider_changed_meanwhile() {
        let store = MemoryStore::default();
        let now_openai = openai();

        assert!(set_api_key_for_context_in(
            &store,
            &now_openai,
            "groq",
            "https://api.groq.com/openai/v1",
            GROQ_KEY
        )
        .is_err());
        assert!(set_api_key_for_context_in(
            &store,
            &now_openai,
            "custom",
            "https://api.openai.com/v1",
            "key"
        )
        .is_err());
        assert_eq!(store.key_count(), 0);

        // Built-in presets ignore the typed base URL.
        set_api_key_for_context_in(&store, &now_openai, "openai", "", OPENAI_KEY).unwrap();
        assert_eq!(key_for(&store, &now_openai).as_deref(), Some(OPENAI_KEY));
    }

    #[test]
    fn reuse_offer_appears_only_for_a_new_origin_without_key() {
        let store = MemoryStore::default();
        let a = custom("https://a.example.com/v1");
        let b = custom("https://b.example.com:8443/v1");

        assert_eq!(key_reuse_offer_in(&store, &b).unwrap(), None);
        set_api_key_in(&store, &a, "key-a").unwrap();

        assert_eq!(key_reuse_offer_in(&store, &a).unwrap(), None);
        assert_eq!(
            key_reuse_offer_in(&store, &b).unwrap(),
            Some(RemoteSttKeyReuseOffer {
                key_name: "unnamed key 1".into(),
                key_number: 1,
                source_id: "https://a.example.com:443".to_string(),
                source_kind: RemoteSttKeyReuseSourceKind::CustomOrigin,
                source_label: Some("https://a.example.com".to_string()),
                target_label: "https://b.example.com:8443".to_string(),
            })
        );
        // The offer copies nothing by itself.
        assert_eq!(key_for(&store, &b), None);
        assert_eq!(key_reuse_offer_in(&store, &groq()).unwrap(), None);
    }

    /// Finding 11: bare hosts only when nothing else differs.
    #[test]
    fn origin_labels_show_scheme_and_port_whenever_host_alone_is_ambiguous() {
        assert_eq!(
            remote_stt_origin_label_pair("https://a.example.com:443", "https://b.example.com:443"),
            ("a.example.com".to_string(), "b.example.com".to_string())
        );
        assert_eq!(
            remote_stt_origin_label_pair("https://example.com:443", "http://example.com:80"),
            ("https://example.com".to_string(), "http://example.com".to_string())
        );
        assert_eq!(
            remote_stt_origin_label_pair("https://example.com:443", "https://example.com:8443"),
            (
                "https://example.com".to_string(),
                "https://example.com:8443".to_string()
            )
        );
        assert_eq!(
            remote_stt_origin_label_pair("http://a.example.com:80", "https://b.example.com:443"),
            (
                "http://a.example.com".to_string(),
                "https://b.example.com".to_string()
            )
        );
        assert_eq!(remote_stt_origin_label("https://example.com:443"), "example.com");
        assert_eq!(remote_stt_origin_label("http://localhost:80"), "http://localhost");
        assert_eq!(
            remote_stt_origin_label("http://localhost:8080"),
            "http://localhost:8080"
        );
        assert_eq!(
            remote_stt_origin_label("https://example.com:8443"),
            "https://example.com:8443"
        );

        let store = MemoryStore::default();
        let error =
            get_api_key_for_request_in(&store, &custom("http://example.com/v1")).unwrap_err();
        assert!(error.to_string().contains("(http://example.com)"));
    }

    #[test]
    fn reuse_offer_prefers_most_recent_origin_and_skips_cleared_ones() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://a.example.com"), "key-a").unwrap();
        set_api_key_in(&store, &custom("https://b.example.com"), "key-b").unwrap();
        let target = custom("https://c.example.com");

        let offer = key_reuse_offer_in(&store, &target).unwrap().unwrap();
        assert_eq!(offer.source_label.as_deref(), Some("b.example.com"));

        clear_api_key_in(&store, &custom("https://b.example.com")).unwrap();
        let offer = key_reuse_offer_in(&store, &target).unwrap().unwrap();
        assert_eq!(offer.source_label.as_deref(), Some("a.example.com"));
    }

    #[test]
    fn reuse_copies_key_to_new_origin_and_keeps_source() {
        let store = MemoryStore::default();
        let a = custom("https://a.example.com/v1");
        let b = custom("https://b.example.com/v1");
        set_api_key_in(&store, &a, "key-a").unwrap();
        let offer = key_reuse_offer_in(&store, &b).unwrap().unwrap();

        reuse(&store, &b, &offer.source_id).unwrap();

        assert_eq!(key_for(&store, &b).as_deref(), Some("key-a"));
        assert_eq!(key_for(&store, &a).as_deref(), Some("key-a"));
        assert_eq!(key_reuse_offer_in(&store, &b).unwrap(), None);
        // Refuses to overwrite now that B has a key.
        assert!(reuse(&store, &b, &offer.source_id).is_err());
    }

    #[test]
    fn reuse_is_refused_when_settings_moved_to_another_origin() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://a.example.com"), "key-a").unwrap();
        let now_c = custom("https://c.example.com");

        assert!(reuse_saved_api_key_in(
            &store,
            &now_c,
            "https://a.example.com:443",
            None,
            "custom",
            "https://b.example.com"
        )
        .is_err());
        assert_eq!(key_for(&store, &now_c), None);
        assert_eq!(key_for(&store, &custom("https://b.example.com")), None);

        // A Custom key is never reused for a built-in provider.
        assert!(reuse(&store, &groq(), "https://a.example.com:443").is_err());
        assert!(reuse_saved_api_key_in(
            &store,
            &groq(),
            LEGACY_SHARED_REUSE_SOURCE,
            None,
            "openai",
            ""
        )
        .is_err());
    }

    #[test]
    fn reuse_source_id_cannot_address_other_key_families() {
        let store = MemoryStore::with(&[("remote_stt_api_key_groq", GROQ_KEY)]);
        let target = custom("https://b.example.com");

        for source in ["groq", "remote_stt_api_key_groq", "../groq", ""] {
            assert!(reuse(&store, &target, source).is_err(), "{source}");
        }
        assert_eq!(key_for(&store, &target), None);
    }

    #[test]
    fn all_sources_remain_selectable_and_offering_never_moves_keys() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "custom-old"), (LEGACY_SHARED, "shared")]);
        for name in ["a", "b"] {
            set_api_key_in(&store, &custom(&format!("https://{name}.example")), name).unwrap();
        }
        let target = custom("https://c.example");
        let offers = key_reuse_offers_in(&store, &target).unwrap();
        assert_eq!(offers.len(), 4);
        assert_eq!(key_for(&store, &target), None);
        reuse(&store, &target, &offers[1].source_id).unwrap();
        assert_eq!(key_for(&store, &target).as_deref(), Some("a"));
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("custom-old"));
        assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some("shared"));
    }

    fn migrate(store: &MemoryStore, settings: &RemoteSttSettings) {
        migrate_previous_release_keys_in(store, settings);
    }

    const CUSTOM_SLOT: &str = "remote_stt_api_key_custom@https://stt.example.com:443";

    #[test]
    fn migration_drops_legacy_copies_of_keys_saved_in_their_own_slot() {
        let store = MemoryStore::with(&[
            (LEGACY_CUSTOM, "dup-custom"), (LEGACY_SHARED, "dup-deepgram"),
            ("deepgram", "dup-deepgram"), ("remote_stt_api_key_vercel", "dup-custom"),
        ]);
        migrate(&store, &openai());
        assert_eq!(store.get(LEGACY_CUSTOM), None);
        assert_eq!(store.get(LEGACY_SHARED), None);
        assert_eq!(store.get("remote_stt_api_key_vercel").as_deref(), Some("dup-custom"));
        assert_eq!(store.get("deepgram").as_deref(), Some("dup-deepgram"));
        assert_eq!(store.get("remote_stt_api_key_openai"), None);
    }

    #[test]
    fn migration_drops_a_legacy_copy_of_a_custom_origin_key() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://other.example.com"), "same").unwrap();
        store.keys.lock().unwrap().insert(LEGACY_SHARED.into(), " same \n".into());
        migrate(&store, &groq());
        assert_eq!(store.get(LEGACY_SHARED), None);
        assert_eq!(store.get("remote_stt_api_key_groq"), None);
    }

    #[test]
    fn migration_moves_the_old_custom_key_to_the_current_server() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom")]);
        let current = custom("https://STT.example.com/v1");
        migrate(&store, &current);
        assert_eq!(store.get(CUSTOM_SLOT).as_deref(), Some("old-custom"));
        assert_eq!(store.get(LEGACY_CUSTOM), None);
        assert_eq!(key_for(&store, &current).as_deref(), Some("old-custom"));
        let meta = store.read_meta().unwrap();
        assert_eq!(meta.custom_origins, vec!["https://stt.example.com:443".to_string()]);
        assert_eq!(meta.labels.get(&key_id("old-custom")).map(|l| l.number), Some(1));
        // The moved key is now a known origin that can be reused elsewhere.
        let offer = key_reuse_offer_in(&store, &custom("https://third.example.com")).unwrap().unwrap();
        assert_eq!(offer.source_kind, RemoteSttKeyReuseSourceKind::CustomOrigin);
        assert_eq!(offer.key_number, 1);
    }

    #[test]
    fn migration_keeps_the_label_of_an_already_labelled_key() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom")]);
        let current = custom("https://stt.example.com");
        // The reuse offer labelled the legacy key before the move.
        key_reuse_offers_in(&store, &current).unwrap();
        let before = store.read_meta().unwrap().labels.get(&key_id("old-custom")).cloned().unwrap();
        migrate(&store, &current);
        assert_eq!(store.read_meta().unwrap().labels.get(&key_id("old-custom")), Some(&before));
        assert_eq!(store.get(LEGACY_CUSTOM), None);
    }

    #[test]
    fn migration_keeps_the_old_custom_key_when_there_is_no_clear_destination() {
        let key = [(LEGACY_CUSTOM, "old-custom")];
        // Not on Custom, Custom without a usable URL, or the server already has another key.
        for current in [groq(), custom(""), custom("ftp://stt.example.com")] {
            let store = MemoryStore::with(&key);
            migrate(&store, &current);
            assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
            assert_eq!(store.key_count(), 1);
        }
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom"), (CUSTOM_SLOT, "other")]);
        migrate(&store, &custom("https://stt.example.com"));
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        assert_eq!(store.get(CUSTOM_SLOT).as_deref(), Some("other"));
    }

    #[test]
    fn migration_moves_the_unscoped_key_to_the_current_groq_openai_or_custom_slot() {
        for (current, slot) in [
            (groq(), "remote_stt_api_key_groq"),
            (openai(), "remote_stt_api_key_openai"),
            (custom("https://stt.example.com"), CUSTOM_SLOT),
        ] {
            let store = MemoryStore::with(&[(LEGACY_SHARED, "shared")]);
            migrate(&store, &current);
            assert_eq!(store.get(slot).as_deref(), Some("shared"), "{slot}");
            assert_eq!(store.get(LEGACY_SHARED), None);
            assert_eq!(key_for(&store, &current).as_deref(), Some("shared"));
        }
    }

    #[test]
    fn migration_keeps_the_unscoped_key_for_other_providers_or_a_taken_slot() {
        for current in [
            settings(REMOTE_STT_PRESET_VERCEL, "https://ai-gateway.vercel.sh/v1"),
            settings("openrouter", "https://openrouter.ai/api/v1"),
            custom(""),
        ] {
            let store = MemoryStore::with(&[(LEGACY_SHARED, "shared")]);
            migrate(&store, &current);
            assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some("shared"));
            assert_eq!(store.key_count(), 1);
        }
        let store = MemoryStore::with(&[(LEGACY_SHARED, "shared"), ("remote_stt_api_key_groq", "own")]);
        migrate(&store, &groq());
        assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some("shared"));
        assert_eq!(store.get("remote_stt_api_key_groq").as_deref(), Some("own"));
    }

    #[test]
    fn migration_of_both_legacy_slots_on_custom_keeps_the_different_unscoped_key() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom"), (LEGACY_SHARED, "shared")]);
        migrate(&store, &custom("https://stt.example.com"));
        assert_eq!(store.get(CUSTOM_SLOT).as_deref(), Some("old-custom"));
        assert_eq!(store.get(LEGACY_CUSTOM), None);
        assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some("shared"));

        // Same key in both: the moved Custom key makes the unscoped copy a duplicate.
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "same"), (LEGACY_SHARED, "same")]);
        migrate(&store, &custom("https://stt.example.com"));
        assert_eq!(store.get(CUSTOM_SLOT).as_deref(), Some("same"));
        assert_eq!(store.get(LEGACY_CUSTOM), None);
        assert_eq!(store.get(LEGACY_SHARED), None);
    }

    #[test]
    fn migration_is_idempotent() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom"), (LEGACY_SHARED, "shared")]);
        let current = groq();
        migrate(&store, &current);
        let keys = store.keys.lock().unwrap().clone();
        let meta = store.raw_meta();
        migrate(&store, &current);
        migrate(&store, &current);
        assert_eq!(*store.keys.lock().unwrap(), keys);
        assert_eq!(store.raw_meta(), meta);
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        assert_eq!(store.get("remote_stt_api_key_groq").as_deref(), Some("shared"));
    }

    #[test]
    fn migration_never_deletes_the_old_key_when_the_new_copy_fails() {
        let current = custom("https://stt.example.com");
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom")]);
        store.failing_writes.lock().unwrap().insert(CUSTOM_SLOT.to_string());
        migrate(&store, &current);
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        assert_eq!(store.get(CUSTOM_SLOT), None);
        assert!(store.read_meta().unwrap().custom_origins.is_empty());

        // A copy that reads back differently is removed and the old key stays.
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom")]);
        store.corrupt_reads.lock().unwrap().insert(CUSTOM_SLOT.to_string());
        migrate(&store, &current);
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        assert_eq!(store.get(CUSTOM_SLOT), None);

        // Unreadable key list: nothing moves.
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom")]);
        store.set_raw_meta("not json");
        migrate(&store, &current);
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom"));
        assert_eq!(store.get(CUSTOM_SLOT), None);
    }

    #[test]
    fn migration_survives_a_failed_delete_and_finishes_next_time() {
        let store = MemoryStore::with(&[(LEGACY_SHARED, "shared")]);
        store.failing_deletes.lock().unwrap().insert(LEGACY_SHARED.to_string());
        migrate(&store, &groq());
        // Both copies exist; nothing was lost.
        assert_eq!(store.get(LEGACY_SHARED).as_deref(), Some("shared"));
        assert_eq!(store.get("remote_stt_api_key_groq").as_deref(), Some("shared"));
        store.failing_deletes.lock().unwrap().clear();
        migrate(&store, &groq());
        assert_eq!(store.get(LEGACY_SHARED), None);
        assert_eq!(store.get("remote_stt_api_key_groq").as_deref(), Some("shared"));
    }

    #[test]
    fn failed_verification_preserves_the_original() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "custom-old")]);
        let target = custom("https://c.example");
        store.corrupt_reads.lock().unwrap().insert(remote_stt_api_key_user(&target).unwrap());
        assert!(reuse(&store, &target, LEGACY_CUSTOM_REUSE_SOURCE).is_err());
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("custom-old"));
        assert_eq!(key_for(&store, &target), None);
    }

    #[test]
    fn old_custom_slot_is_offered_and_copied_on_explicit_reuse() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom-key")]);
        let target = custom("https://new.example.com/v1");

        let offer = key_reuse_offer_in(&store, &target).unwrap().unwrap();
        assert_eq!(offer.source_id, LEGACY_CUSTOM_REUSE_SOURCE);
        assert_eq!(offer.source_label, None);
        assert_eq!(key_for(&store, &target), None);

        reuse(&store, &target, &offer.source_id).unwrap();
        assert_eq!(key_for(&store, &target).as_deref(), Some("old-custom-key"));
        assert!(store.get(LEGACY_CUSTOM).is_some());

        // Afterwards the key is offered from its now-known host.
        let offer = key_reuse_offer_in(&store, &custom("https://third.example.com"))
            .unwrap()
            .unwrap();
        assert_eq!(offer.source_label.as_deref(), Some("new.example.com"));
    }

    /// Finding 7: two reuses racing for the same empty server cannot both
    /// pass the "destination is empty" check; exactly one wins and its key is
    /// the one stored.
    #[test]
    fn concurrent_reuse_for_one_server_lets_only_one_win() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://a.example.com"), "key-a").unwrap();
        set_api_key_in(&store, &custom("https://b.example.com"), "key-b").unwrap();
        let target = custom("https://c.example.com");
        // Widen the window between the emptiness check and the write.
        store
            .slow_reads
            .lock()
            .unwrap()
            .insert("remote_stt_api_key_custom@https://c.example.com:443".to_string());

        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = ["https://a.example.com:443", "https://b.example.com:443"]
                .into_iter()
                .map(|source| {
                    let store = &store;
                    let target = &target;
                    scope.spawn(move || (source, reuse(store, target, source).is_ok()))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });

        let winners: Vec<_> = results.iter().filter(|(_, ok)| *ok).collect();
        assert_eq!(winners.len(), 1, "{results:?}");
        let expected = if winners[0].0.starts_with("https://a.") {
            "key-a"
        } else {
            "key-b"
        };
        assert_eq!(key_for(&store, &target).as_deref(), Some(expected));
    }

    /// Finding 7: a save racing a reuse for the same server never has its
    /// key replaced by the reuse.
    #[test]
    fn reuse_never_overwrites_a_key_saved_concurrently() {
        let store = MemoryStore::default();
        set_api_key_in(&store, &custom("https://a.example.com"), "key-a").unwrap();
        let target = custom("https://c.example.com");
        store
            .slow_reads
            .lock()
            .unwrap()
            .insert("remote_stt_api_key_custom@https://c.example.com:443".to_string());

        std::thread::scope(|scope| {
            let reuse_handle =
                scope.spawn(|| reuse(&store, &target, "https://a.example.com:443").is_ok());
            let save_handle = scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(10));
                set_api_key_for_context_in(
                    &store,
                    &target,
                    "custom",
                    "https://c.example.com",
                    "typed-key",
                )
                .unwrap()
            });
            save_handle.join().unwrap();
            reuse_handle.join().unwrap();
        });
        // The save ran after the reuse (it waited for the lock), so the typed
        // key is the final one; the reuse never wrote over it.
        assert_eq!(key_for(&store, &target).as_deref(), Some("typed-key"));
    }

    /// Finding 12: an unreadable key list is never replaced, and the error is
    /// reported instead of acting on an empty list.
    #[test]
    fn unreadable_key_list_is_reported_and_never_overwritten() {
        let store = MemoryStore::with(&[(LEGACY_CUSTOM, "old-custom-key")]);
        store.set_raw_meta("{not json");
        let a = custom("https://a.example.com");

        let error = set_api_key_in(&store, &a, "key-a").unwrap_err();
        assert!(error.to_string().contains("cannot be read"));
        assert_eq!(key_for(&store, &a), None);
        assert!(key_reuse_offer_in(&store, &a).is_err());
        assert!(reuse(&store, &a, LEGACY_CUSTOM_REUSE_SOURCE).is_err());
        clear_api_key_in(&store, &a).unwrap();

        assert_eq!(store.raw_meta().as_deref(), Some("{not json"));
        assert_eq!(store.get(LEGACY_CUSTOM).as_deref(), Some("old-custom-key"));
        // An existing provider can still read its credential independently.
        store.keys.lock().unwrap().insert(provider_user("groq"), GROQ_KEY.into());
        assert_eq!(key_for(&store, &groq()).as_deref(), Some(GROQ_KEY));
    }

    fn temp_meta_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aivorelay-remote-stt-keys-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(META_FILE_NAME)
    }

    /// Finding 10: the origin list is a file with no Credential Manager size
    /// limit (2560 bytes per entry), so many long origins still round-trip.
    #[test]
    fn key_list_file_holds_more_than_a_credential_entry_can() {
        let path = temp_meta_path("large");
        let mut meta = KeyMeta::default();
        for index in 0..200 {
            meta.touch_origin(&format!(
                "https://a-rather-long-self-hosted-server-name-{index:03}.example.internal:8443"
            ));
        }
        let json_bytes = serde_json::to_string(&meta).unwrap().encode_utf16().count() * 2;
        assert!(json_bytes > 2560, "{json_bytes}");

        assert_eq!(read_meta_file(&path).unwrap(), KeyMeta::default());
        write_meta_file(&path, &meta).unwrap();
        assert_eq!(read_meta_file(&path).unwrap(), meta);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Finding 12: a damaged list file is an error, not an empty list.
    #[test]
    fn damaged_key_list_file_is_an_error() {
        let path = temp_meta_path("damaged");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"customOrigins\": [").unwrap();
        assert!(read_meta_file(&path).is_err());
        std::fs::write(&path, "").unwrap();
        assert!(read_meta_file(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn astra_fallback_saves_only_to_explicit_api_slots_from_codex() {
        let codex = settings("codex", "");
        for preset in ["openai", "openrouter"] {
            let target = format!("astra_fallback_{preset}");
            let api = settings(preset, "");
            assert_eq!(save_slot(&codex, &target, "").unwrap(), key_slot(&api));
            assert!(save_slot(&api, &target, "").is_err());
            assert!(save_slot(&codex, &target, "https://example.org").is_err());
            assert!(save_slot(&codex, preset, "").is_err());
        }
    }

    #[test]
    fn gemini_fallback_saves_only_to_explicit_api_slots_from_antigravity() {
        let primary = settings("antigravity", "");
        for preset in ["google", "vertex", "vercel", "openrouter"] {
            let target = format!("gemini_fallback_{preset}");
            let api = settings(preset, "");
            assert_eq!(save_slot(&primary, &target, "").unwrap(), key_slot(&api));
            assert!(save_slot(&api, &target, "").is_err());
            assert!(save_slot(&primary, &target, "https://example.org").is_err());
            assert!(save_slot(&primary, preset, "").is_err());
        }
    }

    #[test]
    fn additional_keys_are_separate_and_their_slots_are_never_reused() {
        let store = MemoryStore::with(&[("remote_stt_api_key_openai", OPENAI_KEY)]);
        let codex = settings("codex", "");
        let target = "astra_fallback_openai";
        let slot = |n| fallback_slot(&codex, target, Some(n)).unwrap();
        let add = |key: &str, name: &str| save_extra_key_in(&store, &codex, target, None, key, Some(name));

        let first = add("sk-second", "work").unwrap();
        assert_eq!((first.slot, first.label.name.as_str()), (Some(1), "work"));
        assert!(add(OPENAI_KEY, "").is_err());
        assert!(add("sk-second", "").is_err());
        assert_eq!(add("sk-third", "").unwrap().slot, Some(2));

        let value = |extra| get_api_key_in(&store, &openai(), extra).map(|key| key.value).ok();
        assert_eq!(value(None).as_deref(), Some(OPENAI_KEY));
        assert_eq!(value(Some(1)).as_deref(), Some("sk-second"));
        assert_eq!(value(Some(9)), None);

        assert!(save_extra_key_in(&store, &codex, target, Some((1, 99)), "sk-new", None).is_err());
        let replaced = save_extra_key_in(
            &store, &codex, target, Some((1, first.label.number)), "sk-new", Some("work"),
        ).unwrap();
        assert_eq!((replaced.slot, replaced.label.name.as_str()), (Some(1), "work"));
        manage_in(&store, slot(1), Some(replaced.label.number), Some("office"), false).unwrap();
        let keys = list_fallback_keys_in(&store, &[target.to_string()]).unwrap();
        assert_eq!(keys.iter().map(|key| key.slot).collect::<Vec<_>>(), [None, Some(1), Some(2)]);
        assert_eq!(keys[1].label.name, "office");

        manage_in(&store, slot(2), Some(keys[2].label.number), None, true).unwrap();
        assert_eq!(value(Some(2)), None);
        assert_eq!(value(None).as_deref(), Some(OPENAI_KEY));
        assert_eq!(add("sk-fourth", "").unwrap().slot, Some(3));
        assert!(save_extra_key_in(&store, &openai(), target, None, "sk-fifth", None).is_err());
    }

    #[test]
    fn an_old_key_is_no_duplicate_of_a_key_saved_for_other_work() {
        for (other, removed) in [("post_process_api_key_openai", false), ("remote_stt_api_key_openai", true)] {
            let legacy = legacy_custom_user();
            let store = MemoryStore::with(&[(legacy.as_str(), "sk-old"), (other, "sk-old")]);
            migrate_previous_release_keys_in(&store, &openai());
            assert_eq!(store.get(&legacy).is_none(), removed, "{other}");
        }
    }

    #[test]
    fn a_failed_additional_key_save_leaves_no_entry() {
        let store = MemoryStore::default();
        store.failing_writes.lock().unwrap().insert("remote_stt_api_key_vertex#1".into());
        let current = settings("antigravity", "");
        assert!(save_extra_key_in(&store, &current, "gemini_fallback_vertex", None, "key", None).is_err());
        assert!(store.read_meta().unwrap().extra_keys.is_empty());
        assert_eq!(store.key_count(), 0);
    }

    #[test]
    fn vertex_and_google_keys_are_separate() {
        let vertex = settings(REMOTE_STT_PRESET_VERTEX, "");
        let google = settings(REMOTE_STT_PRESET_GOOGLE, "");
        assert_eq!(
            remote_stt_api_key_user(&vertex).as_deref(),
            Some("remote_stt_api_key_vertex")
        );
        assert_eq!(remote_stt_api_key_provider_label(&vertex), "Vertex AI");
        let store = MemoryStore::with(&[(&provider_user(REMOTE_STT_PRESET_GOOGLE), "google-key")]);
        assert_eq!(key_for(&store, &vertex), None);
        set_api_key_in(&store, &vertex, "vertex-key").unwrap();
        assert_eq!(key_for(&store, &vertex).as_deref(), Some("vertex-key"));
        assert_eq!(key_for(&store, &google).as_deref(), Some("google-key"));
    }

    #[test]
    fn gemini_on_vercel_uses_the_transcribe_key_slot() {
        let mut transcribe = settings(REMOTE_STT_PRESET_VERCEL, "https://ai-gateway.vercel.sh/v4/ai");
        transcribe.model_id = "google/gemini-3.5-transcribe".to_string();
        let mut neon = settings(REMOTE_STT_PRESET_VERCEL, "https://ai-gateway.vercel.sh/v1");
        neon.model_id = crate::url_security::ROUTER_GEMINI_NEON_MODEL.to_string();
        assert_eq!(key_slot(&neon), key_slot(&transcribe));
    }

    #[test]
    fn built_in_presets_keep_their_fixed_slots() {
        assert_eq!(
            remote_stt_api_key_user(&settings("reson8", "https://example.com")).as_deref(),
            Some("remote_stt_api_key_reson8")
        );
        assert_eq!(
            remote_stt_api_key_user(&settings("groq", "https://example.com")).as_deref(),
            Some("remote_stt_api_key_groq")
        );
        assert_eq!(
            remote_stt_api_key_user(&custom("https://Example.com/v1")).as_deref(),
            Some("remote_stt_api_key_custom@https://example.com:443")
        );
    }

    #[test]
    fn wizard_save_restores_prior_key_after_partial_keychain_write_failure() {
        let user = provider_user("groq");
        let store = MemoryStore::with(&[(&user, "previous-secret")]);
        store.partial_write_failures.lock().unwrap().insert(user.clone());
        let desired = groq();
        let mut settings_written = false;

        let error = save_wizard_configuration_in(
            &store,
            &desired,
            "groq",
            "https://api.groq.com/openai/v1",
            "replacement-secret",
            None,
            |_| {
                settings_written = true;
                Ok(())
            },
        )
        .unwrap_err()
        .to_string();

        assert!(!settings_written);
        assert_eq!(store.get(&user).as_deref(), Some("previous-secret"));
        assert_eq!(store.read_meta().unwrap(), KeyMeta::default());
        assert!(error.contains("previous key was restored"));
        assert!(!error.contains("previous-secret"));
        assert!(!error.contains("replacement-secret"));
    }

    #[test]
    fn wizard_save_reports_when_keychain_refuses_rollback() {
        let user = provider_user("groq");
        let store = MemoryStore::default();
        store.partial_write_failures.lock().unwrap().insert(user.clone());
        store.failing_deletes.lock().unwrap().insert(user.clone());
        let desired = groq();
        let mut settings_written = false;

        let error = save_wizard_configuration_in(
            &store,
            &desired,
            "groq",
            "https://api.groq.com/openai/v1",
            "replacement-secret",
            None,
            |_| {
                settings_written = true;
                Ok(())
            },
        )
        .unwrap_err()
        .to_string();

        assert!(!settings_written);
        assert_eq!(store.get(&user).as_deref(), Some("replacement-secret"));
        assert!(error.contains("rollback failed"));
        assert!(!error.contains("replacement-secret"));
    }

    #[test]
    fn wizard_save_restores_prior_key_and_labels_when_settings_write_fails() {
        let user = provider_user("groq");
        let store = MemoryStore::with(&[(&user, "previous-secret")]);
        let mut previous_meta = KeyMeta::default();
        previous_meta.label("previous-secret", Some("Existing")).unwrap();
        store.set_raw_meta(&serde_json::to_string(&previous_meta).unwrap());
        let mut desired = groq();
        desired.model_id = "new-model".to_string();

        let error = save_wizard_configuration_in(
            &store,
            &desired,
            "groq",
            "https://api.groq.com/openai/v1",
            "replacement-secret",
            Some("Replacement"),
            |_| Err("simulated settings disk failure".to_string()),
        )
        .unwrap_err()
        .to_string();

        assert_eq!(store.get(&user).as_deref(), Some("previous-secret"));
        assert_eq!(store.read_meta().unwrap(), previous_meta);
        assert!(error.contains("Remote STT settings could not be saved"));
        assert!(error.contains("previous API key was restored"));
        assert!(!error.contains("previous-secret"));
        assert!(!error.contains("replacement-secret"));
    }

    #[test]
    fn wizard_save_rejects_an_endpoint_changed_after_key_entry() {
        let desired = custom("https://new.example.com/v1");
        let store = MemoryStore::with(&[(
            "remote_stt_api_key_custom@https://old.example.com:443",
            "previous-secret",
        )]);
        let mut settings_written = false;

        let error = save_wizard_configuration_in(
            &store,
            &desired,
            "custom",
            "https://old.example.com/v1",
            "replacement-secret",
            None,
            |_| {
                settings_written = true;
                Ok(())
            },
        )
        .unwrap_err()
        .to_string();

        assert!(!settings_written);
        assert_eq!(store.key_count(), 1);
        assert_eq!(
            store.get("remote_stt_api_key_custom@https://old.example.com:443").as_deref(),
            Some("previous-secret")
        );
        assert!(error.contains("Custom API base URL changed"));
        assert!(!error.contains("previous-secret"));
        assert!(!error.contains("replacement-secret"));
    }
}
