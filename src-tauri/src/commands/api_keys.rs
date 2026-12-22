//! Commands of the shared list of saved API keys.

use crate::managers::remote_stt_keys::shared::{self, KeyUse, SharedKeyProvider};
use crate::settings::{get_settings, AppSettings, TtsKeySource};
use tauri::{AppHandle, Emitter};

/// Tells every open settings screen to read the list again.
const CHANGED_EVENT: &str = "shared-api-keys-changed";

/// The use whose key `key_use` takes with the current settings.
fn effective_use(settings: &AppSettings, key_use: KeyUse, provider: &str) -> KeyUse {
    let same_as_post_processing = |chosen: &Option<String>| chosen.as_deref() != Some(provider);
    match key_use {
        KeyUse::AiReplace if same_as_post_processing(&settings.ai_replace_provider_id) => {
            KeyUse::PostProcessing
        }
        KeyUse::VoiceCommand if same_as_post_processing(&settings.voice_command_provider_id) => {
            KeyUse::PostProcessing
        }
        KeyUse::TtsCleanup if !settings.tts.llm_preprocessing.uses_own_key(provider) => {
            KeyUse::PostProcessing
        }
        KeyUse::Tts => match provider {
            "soniox" if settings.tts.soniox_key_source == TtsKeySource::Shared => KeyUse::Stt,
            "deepgram" if settings.tts.deepgram_key_source == TtsKeySource::Shared => KeyUse::Stt,
            "openai" if settings.tts.openai_key_source == TtsKeySource::Shared => {
                KeyUse::PostProcessing
            }
            _ => key_use,
        },
        _ => key_use,
    }
}

/// Where to write a key chosen for `key_use`, and whether `settings` changed so
/// that the use reads its own slot from now on.
fn prepare_own_key(settings: &mut AppSettings, key_use: KeyUse, provider: &str) -> (KeyUse, bool) {
    let effective = effective_use(settings, key_use, provider);
    if effective == key_use {
        return (key_use, false);
    }
    let tts = &mut settings.tts;
    let source = match (key_use, provider) {
        (KeyUse::TtsCleanup, _) => {
            // The source setting also covers other providers, so it stays.
            tts.llm_preprocessing.own_key_providers.push(provider.to_string());
            return (key_use, true);
        }
        (KeyUse::Tts, "soniox") => &mut tts.soniox_key_source,
        (KeyUse::Tts, "deepgram") => &mut tts.deepgram_key_source,
        (KeyUse::Tts, "openai") => &mut tts.openai_key_source,
        // "Same as post-processing": the key of post-processing is the one in use.
        _ => return (effective, false),
    };
    *source = TtsKeySource::Separate;
    (key_use, true)
}

fn message(error: anyhow::Error) -> String {
    error.to_string()
}

/// Call after a settings change that decides which saved key a use takes.
pub(crate) fn notify(app: &AppHandle) {
    let _ = app.emit(CHANGED_EVENT, ());
}

/// Runs `change` with the slot to write for `key_use`, then saves the settings
/// if that use had to be switched to its own key.
fn change_for_use<T>(
    app: &AppHandle,
    provider: &str,
    key_use: KeyUse,
    change: impl FnOnce(KeyUse) -> anyhow::Result<T>,
) -> Result<T, String> {
    let _guard = crate::settings::lock_settings_mutation("choosing an API key")?;
    let mut settings = get_settings(app);
    let (target, changed) = prepare_own_key(&mut settings, key_use, provider);
    let result = change(target).map_err(message)?;
    if changed {
        crate::settings::write_settings_checked(app, settings)?;
        let _ = app.emit("settings-changed", serde_json::json!({ "setting": "tts" }));
    }
    Ok(result)
}

/// Saved keys of every built-in provider and what each key is used for. Never
/// returns the keys themselves.
#[tauri::command]
#[specta::specta]
pub fn shared_api_keys_list(app: AppHandle) -> Result<Vec<SharedKeyProvider>, String> {
    let settings = get_settings(&app);
    shared::list(&|key_use, provider| effective_use(&settings, key_use, provider)).map_err(message)
}

/// Saves a key once for all kinds of work and, with `key_use`, chooses it there.
#[tauri::command]
#[specta::specta]
pub fn shared_api_key_add(
    app: AppHandle,
    provider: String,
    api_key: String,
    name: Option<String>,
    key_use: Option<KeyUse>,
) -> Result<u32, String> {
    let number = match key_use {
        Some(key_use) => change_for_use(&app, &provider, key_use, |target| {
            shared::add(&provider, &api_key, name.as_deref(), Some(target))
        })?,
        None => shared::add(&provider, &api_key, name.as_deref(), None).map_err(message)?,
    };
    notify(&app);
    Ok(number)
}

/// Chooses a saved key for one kind of work.
#[tauri::command]
#[specta::specta]
pub fn shared_api_key_select(
    app: AppHandle,
    provider: String,
    number: u32,
    key_use: KeyUse,
) -> Result<(), String> {
    change_for_use(&app, &provider, key_use, |target| shared::select(&provider, number, target))?;
    notify(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn shared_api_key_rename(
    app: AppHandle,
    provider: String,
    number: u32,
    name: String,
) -> Result<(), String> {
    shared::rename(&provider, number, &name).map_err(message)?;
    notify(&app);
    Ok(())
}

/// Puts a new key in place of a saved one, everywhere it is used.
#[tauri::command]
#[specta::specta]
pub fn shared_api_key_replace(
    app: AppHandle,
    provider: String,
    number: u32,
    api_key: String,
) -> Result<(), String> {
    shared::replace(&provider, number, &api_key).map_err(message)?;
    notify(&app);
    Ok(())
}

/// Deletes a saved key everywhere, together with the fallback steps that use it.
#[tauri::command]
#[specta::specta]
pub fn shared_api_key_delete(
    app: AppHandle,
    provider: String,
    number: u32,
    without_fallback: bool,
) -> Result<(), String> {
    let _guard = crate::settings::lock_settings_mutation("deleting an API key")?;
    let mut settings = get_settings(&app);
    let removed = shared::delete(&provider, number, without_fallback, &|key_use, provider| {
        effective_use(&settings, key_use, provider)
    })
    .map_err(message)?;
    if !removed.is_empty() {
        for slot in removed {
            crate::managers::astra_stt::fallback::forget_key(&mut settings, &provider, slot);
            crate::managers::gemini_llm_stt::forget_key(&mut settings, &provider, slot);
        }
        crate::settings::write_settings_checked(&app, settings)?;
    }
    notify(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_follow_the_settings_and_get_their_own_key_when_one_is_chosen() {
        let mut settings = crate::settings::get_default_settings();
        settings.ai_replace_provider_id = None;
        settings.voice_command_provider_id = Some("groq".into());
        settings.tts.soniox_key_source = TtsKeySource::Shared;
        settings.tts.llm_preprocessing.key_source = TtsKeySource::Shared;

        let effective = |s: &AppSettings, u, p| effective_use(s, u, p);
        assert_eq!(effective(&settings, KeyUse::AiReplace, "groq"), KeyUse::PostProcessing);
        assert_eq!(effective(&settings, KeyUse::VoiceCommand, "groq"), KeyUse::VoiceCommand);
        assert_eq!(effective(&settings, KeyUse::VoiceCommand, "openai"), KeyUse::PostProcessing);
        assert_eq!(effective(&settings, KeyUse::Tts, "soniox"), KeyUse::Stt);
        assert_eq!(effective(&settings, KeyUse::Tts, "murf"), KeyUse::Tts);

        assert_eq!(
            prepare_own_key(&mut settings, KeyUse::AiReplace, "groq"),
            (KeyUse::PostProcessing, false)
        );
        assert_eq!(prepare_own_key(&mut settings, KeyUse::Tts, "soniox"), (KeyUse::Tts, true));
        assert_eq!(effective(&settings, KeyUse::Tts, "soniox"), KeyUse::Tts);
        assert_eq!(
            prepare_own_key(&mut settings, KeyUse::TtsCleanup, "openai"),
            (KeyUse::TtsCleanup, true)
        );
        assert_eq!(effective(&settings, KeyUse::TtsCleanup, "openai"), KeyUse::TtsCleanup);
        assert_eq!(effective(&settings, KeyUse::TtsCleanup, "groq"), KeyUse::PostProcessing);
        assert_eq!(settings.tts.llm_preprocessing.key_source, TtsKeySource::Shared);
    }
}
