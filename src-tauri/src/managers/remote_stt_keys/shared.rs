//! One list of saved keys per provider, shared by every kind of work.
//!
//! Each use (speech-to-text, post-processing, AI Replace, ...) still has its own
//! slot, and that slot holds the key chosen for it. The shared list is the union
//! of a provider's slots and its additional keys, so it needs no copy of its own:
//! - a use without a chosen key takes the provider's default key, which is the
//!   first saved one until a change would silently switch it. A key deleted
//!   without a replacement leaves its uses empty instead;
//! - choosing another key for a use keeps the previous one as an additional key;
//! - replacing or deleting a key applies to every slot that holds it.
//!
//! Custom servers stay out: their keys belong to one address only.

use super::*;

/// Kinds of work that can use a saved provider key, in lookup order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum KeyUse {
    Stt,
    PostProcessing,
    AiReplace,
    VoiceCommand,
    Tts,
    TtsCleanup,
}

const USES: [KeyUse; 6] = [
    KeyUse::Stt,
    KeyUse::PostProcessing,
    KeyUse::AiReplace,
    KeyUse::VoiceCommand,
    KeyUse::Tts,
    KeyUse::TtsCleanup,
];

/// Provider id, display name, and whether it does speech-to-text, LLM work and
/// text-to-speech.
const PROVIDERS: [(&str, &str, bool, bool, bool); 16] = [
    ("openrouter", "OpenRouter", true, true, false),
    ("openai", "OpenAI", true, true, true),
    ("google", "Google Gemini", true, false, false),
    ("vertex", "Vertex AI", true, false, false),
    ("vercel", "Vercel AI Gateway", true, false, false),
    ("groq", "Groq", true, true, false),
    ("elevenlabs", "ElevenLabs", true, false, true),
    ("soniox", "Soniox", true, false, true),
    ("deepgram", "Deepgram", true, false, true),
    ("reson8", "Reson8", true, false, false),
    ("anthropic", "Anthropic", false, true, false),
    ("cerebras", "Cerebras", false, true, false),
    ("zai", "Z.AI", false, true, false),
    ("bedrock_mantle", "AWS Bedrock", false, true, false),
    ("murf", "Murf", false, false, true),
    ("cartesia", "Cartesia", false, false, true),
];

impl KeyUse {
    fn title(self) -> &'static str {
        match self {
            Self::Stt => "Speech-to-text",
            Self::PostProcessing => "Post-processing",
            Self::AiReplace => "AI Replace",
            Self::VoiceCommand => "Voice commands",
            Self::Tts => "Text-to-speech",
            Self::TtsCleanup => "TTS cleanup",
        }
    }

    /// Slot of the key chosen for this use, if the provider supports it.
    fn slot(self, provider: &str) -> Option<String> {
        let (_, _, stt, llm, tts) = PROVIDERS.iter().find(|entry| entry.0 == provider)?;
        let prefix = match self {
            Self::Stt if *stt => {
                return Some(match provider {
                    "soniox" | "deepgram" => provider.to_string(),
                    _ => provider_user(provider),
                })
            }
            Self::PostProcessing if *llm => "post_process_api_key",
            Self::AiReplace if *llm => "ai_replace_api_key",
            Self::VoiceCommand if *llm => "voice_command_api_key",
            Self::TtsCleanup if *llm => "tts_llm_api_key",
            Self::Tts if *tts => "tts_api_key",
            _ => return None,
        };
        Some(format!("{prefix}_{provider}"))
    }
}

/// Where the settings make a use take the key of another one, for example
/// "same as post-processing" or a shared text-to-speech key.
pub type KeyAliases<'a> = &'a dyn Fn(KeyUse, &str) -> KeyUse;

/// Whether the provider takes part in the shared list.
pub(crate) fn is_shared(provider: &str) -> bool {
    PROVIDERS.iter().any(|entry| entry.0 == provider)
}

fn title(provider: &str) -> &'static str {
    PROVIDERS.iter().find(|entry| entry.0 == provider).map_or("API key", |entry| entry.1)
}

/// The key type and provider of a slot that `secure_keys` owns.
pub(super) fn secure_slot(user: &str) -> Option<(crate::secure_keys::KeyType, Option<&str>)> {
    use crate::secure_keys::KeyType;
    match user {
        "soniox" => return Some((KeyType::SonioxStt, None)),
        "deepgram" => return Some((KeyType::DeepgramStt, None)),
        _ => {}
    }
    [
        ("post_process_api_key_", KeyType::PostProcess),
        ("ai_replace_api_key_", KeyType::AiReplace),
        ("voice_command_api_key_", KeyType::VoiceCommand),
        ("tts_llm_api_key_", KeyType::TtsLlm),
        ("tts_api_key_", KeyType::Tts),
    ]
    .into_iter()
    .find_map(|(prefix, kind)| user.strip_prefix(prefix).map(|provider| (kind, Some(provider))))
}

/// Every slot a shared provider can keep a key in, besides additional keys.
pub(super) fn all_use_slots() -> impl Iterator<Item = String> {
    PROVIDERS
        .iter()
        .flat_map(|entry| USES.iter().filter_map(move |key_use| key_use.slot(entry.0)))
}

/// Whether a slot belongs to a kind of work other than speech-to-text.
pub(super) fn is_other_work_slot(user: &str) -> bool {
    PROVIDERS.iter().any(|entry| {
        USES.iter().any(|key_use| {
            *key_use != KeyUse::Stt && key_use.slot(entry.0).as_deref() == Some(user)
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Use(KeyUse),
    Extra(u32),
}

struct SavedKey {
    value: String,
    /// Every slot holding this value, with its credential name.
    places: Vec<(Place, String)>,
}

fn places(meta: &KeyMeta, provider: &str) -> Vec<(Place, String)> {
    let extras = meta.extra_keys.iter().filter(|extra| extra.scope == provider);
    USES.iter()
        .filter_map(|key_use| key_use.slot(provider).map(|user| (Place::Use(*key_use), user)))
        .chain(extras.map(|extra| (Place::Extra(extra.slot), extra_user(provider, extra.slot))))
        .collect()
}

/// The distinct saved keys of a provider. Any unreadable slot is an error, so a
/// change is never based on an incomplete list.
fn saved_keys(store: &dyn RemoteSttKeyStore, meta: &KeyMeta, provider: &str) -> Result<Vec<SavedKey>> {
    let mut keys: Vec<SavedKey> = Vec::new();
    for (place, user) in places(meta, provider) {
        let value = store.read(&user)?.trim().to_string();
        if value.is_empty() { continue; }
        match keys.iter_mut().find(|key| key.value == value) {
            Some(key) => key.places.push((place, user)),
            None => keys.push(SavedKey { value, places: vec![(place, user)] }),
        }
    }
    Ok(keys)
}

/// Position of the key that uses without a chosen key take.
fn default_index<'a>(meta: &KeyMeta, provider: &str, keys: impl Iterator<Item = &'a str>) -> usize {
    let Some(id) = meta.default_keys.get(provider) else { return 0 };
    keys.map(key_id).position(|other| other == *id).unwrap_or(0)
}

/// The key for one use: the chosen one, otherwise the provider's default key.
/// Empty when the provider has no key at all or this use may not take the default.
pub(super) fn resolve_in(
    store: &dyn RemoteSttKeyStore, provider: &str, key_use: KeyUse,
) -> Result<String> {
    let user = key_use.slot(provider).context("This provider does not use a shared key.")?;
    let own = store.read(&user)?.trim().to_string();
    if !own.is_empty() { return Ok(own); }
    let meta = store.read_meta().unwrap_or_default();
    if meta.no_default_slots.contains(&user) { return Ok(String::new()); }
    let mut keys = Vec::new();
    for (_, other) in places(&meta, provider) {
        match store.read(&other) {
            Ok(key) if !key.trim().is_empty() => keys.push(key.trim().to_string()),
            Ok(_) => {}
            Err(error) => log::warn!("Failed to read a saved API key: {}", error),
        }
    }
    let index = default_index(&meta, provider, keys.iter().map(String::as_str));
    Ok(keys.into_iter().nth(index).unwrap_or_default())
}

fn unique_name(meta: &KeyMeta, base: &str) -> String {
    let taken = |name: &str| {
        let name = name.to_lowercase();
        meta.labels.values().any(|label| label.name.to_lowercase() == name)
    };
    let base: String = base.chars().take(58).collect();
    if !taken(&base) { return base; }
    (2u32..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).unwrap_or(base)
}

fn is_named(meta: &KeyMeta, key: &str) -> bool {
    meta.labels.get(&key_id(key)).is_some_and(|label| !label.name.is_empty())
}

/// Labels a key, giving it `name`, or an automatic name when it has none.
fn label_key(meta: &mut KeyMeta, key: &str, name: Option<&str>, automatic: &str) -> Result<KeyLabel> {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => meta.label(key, Some(name)),
        None if is_named(meta, key) => meta.label(key, None),
        None => {
            let name = unique_name(meta, automatic);
            meta.label(key, Some(&name))
        }
    }
}

/// Names keys saved by earlier versions after the work they were saved for, for
/// example "OpenRouter · Post-processing". Names chosen by the user stay.
/// Safe to repeat, changes no key.
pub(super) fn name_saved_keys_in(store: &dyn RemoteSttKeyStore) -> Result<()> {
    let _guard = lock_credential_mutations();
    let mut meta = read_meta_or_refuse(store)?;
    let before = meta.clone();
    for (provider, title, ..) in PROVIDERS {
        let keys = match saved_keys(store, &meta, provider) {
            Ok(keys) => keys,
            Err(error) => {
                log::warn!("Could not read the saved {title} keys: {error:#}");
                continue;
            }
        };
        for key in keys {
            let uses: Vec<_> = key.places.iter()
                .filter_map(|(place, _)| match place {
                    Place::Use(key_use) => Some(key_use.title()),
                    Place::Extra(_) => None,
                })
                .collect();
            let automatic = match uses.len() {
                1 | 2 => format!("{title} · {}", uses.join(" + ")),
                _ => title.to_string(),
            };
            label_key(&mut meta, &key.value, None, &automatic)?;
        }
    }
    if meta != before { store.write_meta(&meta)?; }
    Ok(())
}

/// Before `user` gets another key: the provider's default key is written down, so
/// choosing a key for one use never changes another, and the current key stays as
/// an additional one unless another slot holds it. Returns the new slot. The
/// caller saves `meta`.
pub(super) fn keep_displaced(
    store: &dyn RemoteSttKeyStore, meta: &mut KeyMeta, provider: &str, user: &str, new_key: &str,
) -> Result<Option<u32>> {
    if !is_shared(provider) { return Ok(None); }
    meta.no_default_slots.remove(user);
    let old = store.read(user)?.trim().to_string();
    let saved = saved_keys(store, meta, provider)?;
    let default = default_index(meta, provider, saved.iter().map(|key| key.value.as_str()));
    if let Some(key) = saved.get(default) {
        meta.default_keys.insert(provider.into(), key_id(&key.value));
    }
    if old.is_empty() || old == new_key.trim() { return Ok(None); }
    for (_, other) in places(meta, provider) {
        if other != user && store.read(&other)?.trim() == old { return Ok(None); }
    }
    let slot = meta.last_extra_slot.checked_add(1).context("No key slots available")?;
    copy_key_verified(store, &extra_user(provider, slot), &old)?;
    label_key(meta, &old, None, title(provider))?;
    meta.touch_extra(provider, slot);
    Ok(Some(slot))
}

pub(super) fn drop_unlisted_extra(store: &dyn RemoteSttKeyStore, provider: &str, slot: Option<u32>) {
    if let Some(slot) = slot {
        if let Err(error) = store.delete(&extra_user(provider, slot)) {
            log::warn!("Failed to remove an unused API key copy: {}", error);
        }
    }
}

/// Puts `key` into the slot of `key_use`; the caller holds the credential lock.
pub(super) fn choose_key(
    store: &dyn RemoteSttKeyStore, provider: &str, key_use: KeyUse, key: &str, name: Option<&str>,
) -> Result<KeyLabel> {
    let user = key_use.slot(provider).context("This provider cannot be used here.")?;
    let previous = read_meta_or_refuse(store)?;
    let mut meta = previous.clone();
    let label = label_key(&mut meta, key, name, title(provider))?;
    let displaced = keep_displaced(store, &mut meta, provider, &user, key)?;
    if let Err(error) = store.write_meta(&meta) {
        drop_unlisted_extra(store, provider, displaced);
        return Err(error);
    }
    if let Err(error) = store.write(&user, key.trim()) {
        store.write_meta(&previous).context("Failed to restore key names after a failed key save")?;
        drop_unlisted_extra(store, provider, displaced);
        return Err(error);
    }
    Ok(label)
}

/// Saves the key of one use. An empty key clears only that slot.
pub(super) fn save_for_use_in(
    store: &dyn RemoteSttKeyStore, provider: &str, key_use: KeyUse, key: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    if !key.trim().is_empty() {
        return choose_key(store, provider, key_use, key, None).map(|_| ());
    }
    let user = key_use.slot(provider).context("This provider cannot be used here.")?;
    let old = store.read(&user)?;
    store.delete(&user)?;
    if !old.trim().is_empty() {
        // Names are secondary here: the key itself is already gone.
        if let Ok(mut meta) = store.read_meta() {
            forget_last_copy(store, &mut meta, &user, &old);
            write_meta_after_key_change(store, &meta);
        }
    }
    Ok(())
}

fn find_key(
    store: &dyn RemoteSttKeyStore, meta: &KeyMeta, provider: &str, number: u32,
) -> Result<SavedKey> {
    saved_keys(store, meta, provider)?
        .into_iter()
        .find(|key| meta.labels.get(&key_id(&key.value)).is_some_and(|label| label.number == number))
        .context("The saved key changed. Review it and try again.")
}

/// A saved key of a provider, without its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SharedApiKey {
    pub number: u32,
    pub name: String,
    /// The uses that currently take this key.
    pub uses: Vec<KeyUse>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SharedKeyProvider {
    pub id: String,
    pub title: String,
    /// Everything this provider's key can be used for.
    pub uses: Vec<KeyUse>,
    pub keys: Vec<SharedApiKey>,
}

/// Position of the key that `key_use` takes, if it takes any.
fn index_in_use(
    meta: &KeyMeta, provider: &str, saved: &[SavedKey], key_use: KeyUse, alias: KeyAliases,
) -> Option<usize> {
    let target = alias(key_use, provider);
    let own = saved.iter().position(|key| key.places.iter().any(|(place, _)| *place == Place::Use(target)));
    if own.is_some() { return own; }
    if saved.is_empty() || meta.no_default_slots.contains(&target.slot(provider)?) { return None; }
    Some(default_index(meta, provider, saved.iter().map(|key| key.value.as_str())))
}

pub(super) fn list_in(
    store: &dyn RemoteSttKeyStore, alias: KeyAliases,
) -> Result<Vec<SharedKeyProvider>> {
    let _guard = lock_credential_mutations();
    let mut meta = read_meta_or_refuse(store)?;
    let before = meta.clone();
    let mut providers = Vec::new();
    for (provider, title, ..) in PROVIDERS {
        let saved = saved_keys(store, &meta, provider)?;
        let uses: Vec<_> = USES.into_iter().filter(|key_use| key_use.slot(provider).is_some()).collect();
        let in_use: Vec<_> = uses.iter()
            .map(|key_use| (*key_use, index_in_use(&meta, provider, &saved, *key_use, alias)))
            .collect();
        let mut keys = Vec::new();
        for (index, key) in saved.iter().enumerate() {
            let label = label_key(&mut meta, &key.value, None, title)?;
            keys.push(SharedApiKey {
                number: label.number,
                name: label.name,
                uses: in_use.iter().filter(|(_, used)| *used == Some(index)).map(|(key_use, _)| *key_use).collect(),
            });
        }
        providers.push(SharedKeyProvider { id: provider.into(), title: title.into(), uses, keys });
    }
    if meta != before { store.write_meta(&meta)?; }
    Ok(providers)
}

/// Adds a key to the shared list and, with `key_use`, chooses it for that work.
/// A key that is already saved is not stored twice. Returns its number.
pub(super) fn add_in(
    store: &dyn RemoteSttKeyStore, provider: &str, key: &str, name: Option<&str>, key_use: Option<KeyUse>,
) -> Result<u32> {
    let _guard = lock_credential_mutations();
    let key = key.trim();
    if key.is_empty() { bail!("Enter an API key."); }
    if !is_shared(provider) { bail!("Unknown provider."); }
    if let Some(key_use) = key_use {
        return choose_key(store, provider, key_use, key, name).map(|label| label.number);
    }
    let previous = read_meta_or_refuse(store)?;
    let mut meta = previous.clone();
    let exists = saved_keys(store, &meta, provider)?.iter().any(|saved| saved.value == key);
    let label = label_key(&mut meta, key, name, title(provider))?;
    if exists {
        store.write_meta(&meta)?;
        return Ok(label.number);
    }
    let slot = meta.last_extra_slot.checked_add(1).context("No key slots available")?;
    meta.touch_extra(provider, slot);
    store.write_meta(&meta)?;
    if let Err(error) = copy_key_verified(store, &extra_user(provider, slot), key) {
        store.write_meta(&previous).context("Failed to restore key names after a failed key save")?;
        return Err(error);
    }
    Ok(label.number)
}

/// Chooses a saved key for one use.
pub(super) fn select_in(
    store: &dyn RemoteSttKeyStore, provider: &str, number: u32, key_use: KeyUse,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    let key = find_key(store, &read_meta_or_refuse(store)?, provider, number)?;
    choose_key(store, provider, key_use, &key.value, None).map(|_| ())
}

pub(super) fn rename_in(
    store: &dyn RemoteSttKeyStore, provider: &str, number: u32, name: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    if name.trim().is_empty() { bail!("Enter a key name."); }
    let mut meta = read_meta_or_refuse(store)?;
    let key = find_key(store, &meta, provider, number)?;
    meta.label(&key.value, Some(name))?;
    store.write_meta(&meta)
}

/// Puts a new value in place of a saved key everywhere this provider uses it.
/// The name stays.
pub(super) fn replace_in(
    store: &dyn RemoteSttKeyStore, provider: &str, number: u32, new_key: &str,
) -> Result<()> {
    let _guard = lock_credential_mutations();
    let new_key = new_key.trim();
    if new_key.is_empty() { bail!("Enter an API key."); }
    let previous = read_meta_or_refuse(store)?;
    let old = find_key(store, &previous, provider, number)?;
    if old.value == new_key { return Ok(()); }
    if saved_keys(store, &previous, provider)?.iter().any(|saved| saved.value == new_key) {
        bail!("This key is already saved for this provider.");
    }

    let mut meta = previous.clone();
    let old_id = key_id(&old.value);
    if meta.default_keys.get(provider) == Some(&old_id) {
        meta.default_keys.insert(provider.into(), key_id(new_key));
    }
    // The same value may also be saved elsewhere; then it keeps its own name.
    let still_used = std::iter::once(legacy_custom_user())
        .chain([legacy_unscoped_user().to_string()])
        .chain(scoped_key_users(&meta))
        .filter(|user| !old.places.iter().any(|(_, place)| place == user))
        .any(|user| store.read(&user).map_or(true, |key| key.trim() == old.value));
    if still_used {
        label_key(&mut meta, new_key, None, title(provider))?;
    } else if let Some(label) = meta.labels.remove(&old_id) {
        meta.labels.entry(key_id(new_key)).or_insert(label);
    }
    store.write_meta(&meta)?;
    for (index, (_, user)) in old.places.iter().enumerate() {
        let Err(error) = store.write(user, new_key) else { continue };
        for (_, user) in &old.places[..=index] {
            if store.write(user, &old.value).is_err() {
                log::warn!("Failed to restore the previous API key in {user}");
            }
        }
        store.write_meta(&previous).context("Failed to restore key names after a failed key save")?;
        return Err(error);
    }
    Ok(())
}

/// Deletes a key from every use of this provider. Its uses then take the default
/// key or, with `without_fallback`, stay without a key until one is chosen.
/// Returns the additional slots that are gone, for fallback steps that named them.
pub(super) fn delete_in(
    store: &dyn RemoteSttKeyStore, provider: &str, number: u32, without_fallback: bool, alias: KeyAliases,
) -> Result<Vec<u32>> {
    let _guard = lock_credential_mutations();
    let mut meta = read_meta_or_refuse(store)?;
    let key = find_key(store, &meta, provider, number)?;
    let saved = saved_keys(store, &meta, provider)?;
    let previous_slots = meta.no_default_slots.clone();
    if saved.len() == 1 {
        // Nothing is left to fall back to, so the next key added works everywhere.
        let slots: Vec<_> = USES.iter().filter_map(|key_use| key_use.slot(provider)).collect();
        meta.no_default_slots.retain(|slot| !slots.contains(slot));
    } else if without_fallback {
        let index = saved.iter().position(|other| other.value == key.value);
        for key_use in USES.into_iter().filter(|key_use| key_use.slot(provider).is_some()) {
            if index_in_use(&meta, provider, &saved, key_use, alias) == index {
                meta.no_default_slots.extend(alias(key_use, provider).slot(provider));
            }
        }
        // Saved before the key goes, so no use can switch if this fails.
        store.write_meta(&meta)?;
    }
    let mut removed = Vec::new();
    let mut failure = None;
    let mut last_user = None;
    for (place, user) in &key.places {
        if let Err(error) = store.delete(user) {
            failure = Some(error);
            break;
        }
        last_user = Some(user);
        if let Place::Extra(slot) = place {
            meta.extra_keys.retain(|extra| extra.scope != provider || extra.slot != *slot);
            removed.push(*slot);
        }
    }
    if let (None, Some(user)) = (&failure, last_user) {
        forget_last_copy(store, &mut meta, user, &key.value);
    }
    if failure.is_some() { meta.no_default_slots = previous_slots; }
    store.write_meta(&meta)
        .context("The key was removed, but the list of key names could not be updated")?;
    match failure {
        Some(error) => Err(error).context("The key could not be removed everywhere"),
        None => Ok(removed),
    }
}

/// Makes keys saved for other work available to fallback steps, which name keys
/// by their additional slot. Returns whether the list changed.
pub(super) fn add_missing_extras(
    store: &dyn RemoteSttKeyStore, meta: &mut KeyMeta, provider: &str,
) -> Result<bool> {
    let mut changed = false;
    let main = resolve_in(store, provider, KeyUse::Stt)?;
    for key in saved_keys(store, meta, provider)? {
        // The main key is already offered as such.
        if key.value == main { continue; }
        if key.places.iter().any(|(place, _)| matches!(place, Place::Extra(_))) { continue; }
        let slot = meta.last_extra_slot.checked_add(1).context("No key slots available")?;
        copy_key_verified(store, &extra_user(provider, slot), &key.value)?;
        meta.touch_extra(provider, slot);
        changed = true;
    }
    Ok(changed)
}

// ============================================================================
// The real store
// ============================================================================

/// The key a use sends to `provider`; empty when none is saved or readable.
pub(crate) fn key_for(key_use: KeyUse, provider: &str) -> String {
    resolve_in(&OsKeyStore, provider, key_use).unwrap_or_else(|error| {
        log::warn!("Failed to read the saved {} API key: {}", title(provider), error);
        String::new()
    })
}

pub(crate) fn save_for_use(key_use: KeyUse, provider: &str, key: &str) -> Result<()> {
    save_for_use_in(&OsKeyStore, provider, key_use, key)
}

/// Call once at startup, after the migrations that move keys between slots.
pub fn name_saved_keys() {
    if let Err(error) = name_saved_keys_in(&OsKeyStore) {
        log::warn!("Could not name the saved API keys: {error:#}");
    }
}

pub fn list(alias: KeyAliases) -> Result<Vec<SharedKeyProvider>> { list_in(&OsKeyStore, alias) }

pub fn add(provider: &str, key: &str, name: Option<&str>, key_use: Option<KeyUse>) -> Result<u32> {
    add_in(&OsKeyStore, provider, key, name, key_use)
}

pub fn select(provider: &str, number: u32, key_use: KeyUse) -> Result<()> {
    select_in(&OsKeyStore, provider, number, key_use)
}

pub fn rename(provider: &str, number: u32, name: &str) -> Result<()> {
    rename_in(&OsKeyStore, provider, number, name)
}

pub fn replace(provider: &str, number: u32, key: &str) -> Result<()> {
    replace_in(&OsKeyStore, provider, number, key)
}

pub fn delete(provider: &str, number: u32, without_fallback: bool, alias: KeyAliases) -> Result<Vec<u32>> {
    delete_in(&OsKeyStore, provider, number, without_fallback, alias)
}

#[cfg(test)]
mod tests {
    use super::super::tests::MemoryStore;
    use super::*;

    const STT: &str = "remote_stt_api_key_openrouter";
    const POST: &str = "post_process_api_key_openrouter";
    const REPLACE: &str = "ai_replace_api_key_openrouter";

    fn own(key_use: KeyUse, _: &str) -> KeyUse { key_use }

    fn keys(store: &MemoryStore, provider: &str) -> Vec<SharedApiKey> {
        list_in(store, &own).unwrap().into_iter().find(|entry| entry.id == provider).unwrap().keys
    }

    fn names(store: &MemoryStore, provider: &str) -> Vec<String> {
        keys(store, provider).into_iter().map(|key| key.name).collect()
    }

    fn number(store: &MemoryStore, provider: &str, name: &str) -> u32 {
        keys(store, provider).into_iter().find(|key| key.name == name).unwrap().number
    }

    fn key(store: &MemoryStore, key_use: KeyUse) -> String {
        resolve_in(store, "openrouter", key_use).unwrap()
    }

    #[test]
    fn migration_names_keys_after_their_work_and_changes_no_key() {
        let store = MemoryStore::with(&[
            (POST, "sk-post"), (REPLACE, "sk-replace"),
            ("post_process_api_key_openai", "sk-same"), ("ai_replace_api_key_openai", "sk-same"),
            ("tts_api_key_murf", "murf"), ("post_process_api_key_custom", "sk-custom"),
        ]);
        let count = store.key_count();
        name_saved_keys_in(&store).unwrap();
        assert_eq!(names(&store, "openrouter"), ["OpenRouter · Post-processing", "OpenRouter · AI Replace"]);
        assert_eq!(names(&store, "openai"), ["OpenAI · Post-processing + AI Replace"]);
        assert_eq!(names(&store, "murf"), ["Murf · Text-to-speech"]);
        assert_eq!(store.key_count(), count);
        assert_eq!(key(&store, KeyUse::PostProcessing), "sk-post");
        assert_eq!(key(&store, KeyUse::AiReplace), "sk-replace");
        // Speech-to-text had no key and now works with the saved one.
        assert_eq!(key(&store, KeyUse::Stt), "sk-post");

        let meta = store.raw_meta();
        name_saved_keys_in(&store).unwrap();
        assert_eq!(store.raw_meta(), meta);
        assert!(!meta.unwrap().contains("sk-"));
        assert!(!list_in(&store, &own).unwrap().iter().any(|entry| entry.id == "custom"));
    }

    #[test]
    fn migration_keeps_names_chosen_by_the_user() {
        let store = MemoryStore::with(&[(POST, "sk-post")]);
        name_saved_keys_in(&store).unwrap();
        rename_in(&store, "openrouter", number(&store, "openrouter", "OpenRouter · Post-processing"), "Work").unwrap();
        name_saved_keys_in(&store).unwrap();
        assert_eq!(names(&store, "openrouter"), ["Work"]);
    }

    #[test]
    fn a_key_added_once_is_used_everywhere() {
        let store = MemoryStore::default();
        add_in(&store, "openrouter", " sk-one ", Some("Mine"), None).unwrap();
        for key_use in [KeyUse::Stt, KeyUse::PostProcessing, KeyUse::AiReplace, KeyUse::TtsCleanup] {
            assert_eq!(key(&store, key_use), "sk-one");
        }
        assert_eq!(keys(&store, "openrouter")[0].uses.len(), 5);
        add_in(&store, "openrouter", "sk-one", None, None).unwrap();
        assert_eq!(names(&store, "openrouter"), ["Mine"]);
        assert!(add_in(&store, "custom", "sk", None, None).is_err());
        assert!(add_in(&store, "openrouter", "  ", None, None).is_err());
    }

    #[test]
    fn choosing_a_key_for_one_use_changes_no_other_and_loses_nothing() {
        let store = MemoryStore::with(&[(POST, "sk-old")]);
        name_saved_keys_in(&store).unwrap();
        add_in(&store, "openrouter", "sk-new", Some("New"), Some(KeyUse::PostProcessing)).unwrap();
        assert_eq!(key(&store, KeyUse::PostProcessing), "sk-new");
        for key_use in [KeyUse::Stt, KeyUse::AiReplace, KeyUse::VoiceCommand, KeyUse::TtsCleanup] {
            assert_eq!(key(&store, key_use), "sk-old");
        }
        // The first key can also be displaced everywhere and still stays saved.
        let new = number(&store, "openrouter", "New");
        for key_use in USES.into_iter().filter(|key_use| key_use.slot("openrouter").is_some()) {
            select_in(&store, "openrouter", new, key_use).unwrap();
        }
        assert_eq!(names(&store, "openrouter"), ["New", "OpenRouter · Post-processing"]);
        assert!(keys(&store, "openrouter")[1].uses.is_empty());
    }

    #[test]
    fn a_new_openai_key_never_reaches_the_slot_a_custom_speech_server_can_use() {
        let store = MemoryStore::with(&[("remote_stt_api_key_openai", "sk-stt")]);
        add_in(&store, "openai", "sk-tts", None, Some(KeyUse::Tts)).unwrap();
        let second = add_in(&store, "openai", "sk-stt2", None, Some(KeyUse::Stt)).unwrap();
        assert_eq!(store.get("post_process_api_key_openai"), None);
        // Post-processing without a key of its own keeps the one it used before.
        let post = |store: &MemoryStore| resolve_in(store, "openai", KeyUse::PostProcessing).unwrap();
        assert_eq!(post(&store), "sk-stt");
        let used = keys(&store, "openai").into_iter()
            .find(|key| key.uses.contains(&KeyUse::PostProcessing)).unwrap();
        assert_ne!(used.number, second);

        replace_in(&store, "openai", used.number, "sk-stt-new").unwrap();
        assert_eq!(post(&store), "sk-stt-new");
        delete_in(&store, "openai", used.number, false, &own).unwrap();
        assert_eq!(post(&store), "sk-stt2");
    }

    #[test]
    fn replace_and_delete_apply_everywhere() {
        let store = MemoryStore::with(&[(STT, "sk-a"), (POST, "sk-a"), (REPLACE, "sk-b")]);
        rename_in(&store, "openrouter", keys(&store, "openrouter")[0].number, "Main").unwrap();
        let main = number(&store, "openrouter", "Main");
        replace_in(&store, "openrouter", main, "sk-c").unwrap();
        assert_eq!((store.get(STT).unwrap(), store.get(POST).unwrap()), ("sk-c".into(), "sk-c".into()));
        assert_eq!(number(&store, "openrouter", "Main"), main);
        assert!(replace_in(&store, "openrouter", main, "sk-b").is_err());

        assert!(delete_in(&store, "openrouter", main, false, &own).unwrap().is_empty());
        assert_eq!(key(&store, KeyUse::Stt), "sk-b");
        assert!(delete_in(&store, "openrouter", main, false, &own).is_err());

        let extra = add_in(&store, "openrouter", "sk-d", None, None).unwrap();
        assert_eq!(delete_in(&store, "openrouter", extra, false, &own).unwrap().len(), 1);
        assert_eq!(keys(&store, "openrouter").len(), 1);
    }

    #[test]
    fn a_key_deleted_without_fallback_leaves_its_uses_empty_until_one_is_chosen() {
        let store = MemoryStore::with(&[(POST, "sk-post"), (REPLACE, "sk-replace")]);
        let post = keys(&store, "openrouter")[0].number;
        // Voice commands follow post-processing; the rest take the default key.
        let follow = |key_use, _: &str| match key_use {
            KeyUse::VoiceCommand => KeyUse::PostProcessing,
            other => other,
        };
        delete_in(&store, "openrouter", post, true, &follow).unwrap();
        for key_use in [KeyUse::Stt, KeyUse::PostProcessing, KeyUse::TtsCleanup] {
            assert_eq!(key(&store, key_use), "");
        }
        assert_eq!(key(&store, KeyUse::AiReplace), "sk-replace");
        let listed = list_in(&store, &follow).unwrap();
        let left = &listed.iter().find(|entry| entry.id == "openrouter").unwrap().keys;
        assert_eq!((left.len(), &left[0].uses), (1, &vec![KeyUse::AiReplace]));

        // Choosing a key for one use affects that use only and ends its empty state.
        select_in(&store, "openrouter", left[0].number, KeyUse::Stt).unwrap();
        assert_eq!((key(&store, KeyUse::Stt), key(&store, KeyUse::PostProcessing)), ("sk-replace".into(), String::new()));

        // Without any key left, the next one works everywhere again.
        delete_in(&store, "openrouter", left[0].number, true, &follow).unwrap();
        add_in(&store, "openrouter", "sk-next", None, None).unwrap();
        assert_eq!(key(&store, KeyUse::PostProcessing), "sk-next");
    }

    #[test]
    fn a_failed_delete_without_fallback_changes_no_use() {
        let store = MemoryStore::with(&[(POST, "sk-post"), (REPLACE, "sk-replace")]);
        let post = keys(&store, "openrouter")[0].number;
        *store.fail_meta_writes.lock().unwrap() = true;
        assert!(delete_in(&store, "openrouter", post, true, &own).is_err());
        *store.fail_meta_writes.lock().unwrap() = false;
        assert_eq!((key(&store, KeyUse::Stt), key(&store, KeyUse::PostProcessing)), ("sk-post".into(), "sk-post".into()));
    }

    #[test]
    fn failed_changes_keep_the_previous_keys_and_names() {
        let store = MemoryStore::with(&[(STT, "sk-a"), (POST, "sk-a")]);
        let first = keys(&store, "openrouter")[0].clone();
        store.failing_writes.lock().unwrap().insert(POST.into());
        assert!(replace_in(&store, "openrouter", first.number, "sk-new").is_err());
        assert_eq!(store.get(STT).unwrap(), "sk-a");
        assert_eq!(keys(&store, "openrouter")[0].name, first.name);

        assert!(add_in(&store, "openrouter", "sk-new", None, Some(KeyUse::PostProcessing)).is_err());
        assert_eq!(key(&store, KeyUse::PostProcessing), "sk-a");
        assert_eq!(keys(&store, "openrouter").len(), 1);

        *store.fail_meta_writes.lock().unwrap() = true;
        store.failing_writes.lock().unwrap().clear();
        assert!(add_in(&store, "openrouter", "sk-new", None, None).is_err());
        *store.fail_meta_writes.lock().unwrap() = false;
        assert_eq!(keys(&store, "openrouter").len(), 1);
    }

    #[test]
    fn fallback_steps_can_use_keys_saved_for_other_work() {
        let store = MemoryStore::with(&[(STT, "sk-stt"), (POST, "sk-post")]);
        name_saved_keys_in(&store).unwrap();
        let listed = list_fallback_keys_in(&store, &["astra_fallback_openrouter".into()]).unwrap();
        let names: Vec<_> = listed.iter().map(|key| (key.slot.is_some(), key.label.name.as_str())).collect();
        assert_eq!(names, [(false, "OpenRouter · Speech-to-text"), (true, "OpenRouter · Post-processing")]);
        let again = list_fallback_keys_in(&store, &["astra_fallback_openrouter".into()]).unwrap();
        assert_eq!(again.len(), 2);

        // The main key of speech-to-text is not always the first one of the list.
        let store = MemoryStore::with(&[(POST, "sk-old")]);
        add_in(&store, "openrouter", "sk-new", Some("New"), Some(KeyUse::PostProcessing)).unwrap();
        let listed = list_fallback_keys_in(&store, &["astra_fallback_openrouter".into()]).unwrap();
        let names: Vec<_> = listed.iter().map(|key| (key.slot.is_some(), key.label.name.as_str())).collect();
        assert_eq!(names, [(false, "OpenRouter"), (true, "OpenRouter"), (true, "New")]);
    }

    #[test]
    fn list_follows_the_settings() {
        let store = MemoryStore::with(&[(POST, "sk-post"), (REPLACE, "sk-replace")]);
        let follow = |key_use, _: &str| match key_use {
            KeyUse::AiReplace => KeyUse::PostProcessing,
            other => other,
        };
        let listed = list_in(&store, &follow).unwrap();
        let openrouter = listed.iter().find(|entry| entry.id == "openrouter").unwrap();
        assert!(openrouter.keys[0].uses.contains(&KeyUse::AiReplace));
        assert!(openrouter.keys[1].uses.is_empty());
    }
}
