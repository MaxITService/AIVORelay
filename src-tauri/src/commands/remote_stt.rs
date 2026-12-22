use crate::managers::remote_stt::{has_remote_stt_api_key, supports_translation, RemoteSttManager};
use crate::managers::remote_stt_keys::{self, RemoteSttKeyReuseOffer};
use crate::settings::{
    apply_stt_model_selection, get_settings, SttModelSelection, TranscriptionProvider,
};
use serde::Serialize;
use specta::Type;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
#[specta::specta]
pub fn open_elevenlabs_stt_settings(app: AppHandle) -> Result<(), String> {
    crate::show_main_window(&app);
    app.emit("open-elevenlabs-stt-settings", ())
        .map_err(|error| error.to_string())
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SttModelSelectionReadiness {
    pub selection: SttModelSelection,
    pub ready: bool,
    pub reason: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub fn stt_model_selections_readiness(
    app: AppHandle,
    selections: Vec<SttModelSelection>,
) -> Vec<SttModelSelectionReadiness> {
    let settings = get_settings(&app);
    selections
        .into_iter()
        .map(|selection| {
            let mut candidate = settings.clone();
            let configuration_error = apply_stt_model_selection(&mut candidate, &selection).err();
            let ready = if configuration_error.is_some() {
                false
            } else {
                match selection.provider {
                    TranscriptionProvider::Local => true,
                    TranscriptionProvider::RemoteSoniox => {
                        crate::secure_keys::has_soniox_api_key()
                    }
                    TranscriptionProvider::RemoteDeepgram => {
                        crate::secure_keys::has_deepgram_api_key()
                    }
                    TranscriptionProvider::RemoteOpenAiCompatible => {
                        has_remote_stt_api_key(&candidate.remote_stt)
                    }
                }
            };
            let reason = configuration_error.or_else(|| {
                (!ready).then(|| {
                    if candidate.remote_stt.provider_preset == "antigravity" {
                        "Antigravity CLI (agy) was not found.".to_string()
                    } else {
                        "API key is not configured in Models.".to_string()
                    }
                })
            });
            SttModelSelectionReadiness {
                selection,
                ready,
                reason,
            }
        })
        .collect()
}

#[tauri::command]
#[specta::specta]
pub fn remote_stt_has_api_key(app: AppHandle) -> Result<bool, String> {
    let settings = get_settings(&app);
    Ok(has_remote_stt_api_key(&settings.remote_stt))
}

#[tauri::command]
#[specta::specta]
/// Saves the key for the provider and (for Custom) the server the user typed it
/// for. `provider_preset` and `base_url` are what the settings screen showed; if
/// the saved settings no longer match, the key is not stored anywhere.
pub fn remote_stt_set_api_key(
    app: AppHandle,
    api_key: String,
    provider_preset: String,
    base_url: String,
    key_name: Option<String>,
) -> Result<remote_stt_keys::KeyLabel, String> {
    let settings = get_settings(&app);
    remote_stt_keys::save_named_key(&settings.remote_stt, &provider_preset, &base_url,
        api_key.trim(), key_name.as_deref()).map_err(|e| e.to_string())
}

/// Saves the Remote STT wizard's provider settings and its key under the same
/// settings and credential locks. The credential destination is checked against
/// the exact provider/server supplied by the wizard before anything is written.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_save_wizard(
    app: AppHandle,
    provider_preset: String,
    base_url: String,
    model_id: String,
    allow_insecure_http: bool,
    api_key: String,
    key_name: Option<String>,
) -> Result<(), String> {
    let _settings_guard =
        crate::settings::lock_settings_mutation("saving Remote STT wizard settings")?;
    if api_key.trim().is_empty() {
        return Err("Remote STT API key is empty".to_string());
    }
    if !matches!(
        provider_preset.as_str(),
        "soniox" | "deepgram" | "groq" | "openai" | "vercel" | "google" | "reson8" | "elevenlabs" | "custom"
    ) {
        return Err("Unknown Remote STT wizard provider.".to_string());
    }
    let mut settings = get_settings(&app);
    let current_remote = settings.remote_stt.clone();
    let dedicated_provider = matches!(provider_preset.as_str(), "soniox" | "deepgram");
    let mut desired_remote = current_remote.clone();

    if !dedicated_provider {
        if provider_preset != "custom"
            && crate::url_security::remote_stt_base_url_for_preset(&provider_preset).is_none()
        {
            return Err("Unknown Remote STT provider preset.".to_string());
        }
        if model_id.trim().is_empty() {
            return Err("Remote STT model ID is empty".to_string());
        }

        desired_remote.provider_preset = provider_preset.clone();
        desired_remote.allow_insecure_http = provider_preset == "custom" && allow_insecure_http;
        desired_remote.model_id = model_id.trim().to_string();
        let normalized_base_url = crate::url_security::validate_remote_stt_base_url(
            &desired_remote,
            Some(&base_url),
        )?;
        desired_remote.base_url = normalized_base_url;
    }

    remote_stt_keys::save_wizard_configuration(
        &desired_remote,
        &provider_preset,
        &base_url,
        api_key.trim(),
        key_name.as_deref(),
        |remote_settings| {
            if dedicated_provider {
                return Ok(());
            }
            settings.remote_stt = remote_settings.clone();
            crate::settings::write_settings_checked(&app, settings)
        },
    )
    .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn remote_stt_key_label(
    app: AppHandle,
    provider_preset: String,
    base_url: String,
    expected: Option<u32>,
    name: Option<String>,
) -> Result<Option<remote_stt_keys::KeyLabel>, String> {
    let settings = get_settings(&app);
    remote_stt_keys::manage_key(&settings.remote_stt, &provider_preset, &base_url,
        expected, name.as_deref(), false).map_err(|e| e.to_string())
}

/// Saved keys of the given fallback providers: the main key and the additional
/// ones. Never returns the keys themselves.
#[tauri::command]
#[specta::specta]
pub fn fallback_keys_list(targets: Vec<String>) -> Result<Vec<remote_stt_keys::FallbackKey>, String> {
    remote_stt_keys::list_fallback_keys(&targets).map_err(|e| e.to_string())
}

/// Saves an additional key of a fallback provider. With `slot` and `expected`
/// (the key number the user saw) it replaces that key.
#[tauri::command]
#[specta::specta]
pub fn fallback_key_save_extra(
    app: AppHandle,
    target: String,
    slot: Option<u32>,
    expected: Option<u32>,
    api_key: String,
    name: Option<String>,
) -> Result<remote_stt_keys::FallbackKey, String> {
    let replace = match (slot, expected) {
        (Some(slot), Some(expected)) => Some((slot, expected)),
        (None, None) => None,
        _ => return Err("The saved key changed. Review it and try again.".into()),
    };
    remote_stt_keys::save_extra_key(&get_settings(&app).remote_stt, &target, replace, &api_key, name.as_deref())
        .map_err(|e| e.to_string())
}

/// Renames the main (`slot` is null) or an additional key of a fallback provider.
#[tauri::command]
#[specta::specta]
pub fn fallback_key_rename(
    app: AppHandle,
    target: String,
    slot: Option<u32>,
    expected: u32,
    name: String,
) -> Result<(), String> {
    remote_stt_keys::rename_fallback_key(&get_settings(&app).remote_stt, &target, slot, expected, &name)
        .map_err(|e| e.to_string())
}

/// Removes an additional key together with the fallback steps that use it.
#[tauri::command]
#[specta::specta]
pub fn fallback_key_remove_extra(
    app: AppHandle,
    target: String,
    slot: u32,
    expected: u32,
) -> Result<(), String> {
    let _guard = crate::settings::lock_settings_mutation("removing a fallback API key")?;
    let mut settings = get_settings(&app);
    let preset = remote_stt_keys::remove_extra_key(&settings.remote_stt, &target, slot, expected)
        .map_err(|e| e.to_string())?;
    crate::managers::astra_stt::fallback::forget_key(&mut settings, preset, slot);
    crate::managers::gemini_llm_stt::forget_key(&mut settings, preset, slot);
    crate::settings::write_settings_checked(&app, settings)
}

/// When the current provider or Custom server has no key but a saved key could
/// be used for it (another Custom server's key, or an old shared key), returns
/// all available choices. Never returns the key itself.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_key_reuse_offer(app: AppHandle) -> Result<Vec<RemoteSttKeyReuseOffer>, String> {
    let settings = get_settings(&app);
    remote_stt_keys::remote_stt_key_reuse_offer(&settings.remote_stt).map_err(|e| e.to_string())
}

/// Puts the saved key named by `source_id` into the current provider's or
/// Custom server's slot after the user chose to reuse it. The key stays in the
/// backend. `provider_preset` and `base_url` are what the user saw; nothing is
/// copied if the settings point elsewhere now.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_reuse_saved_api_key(
    app: AppHandle,
    source_id: String,
    key_number: u32,
    provider_preset: String,
    base_url: String,
) -> Result<(), String> {
    let settings = get_settings(&app);
    remote_stt_keys::reuse_saved_api_key(&settings.remote_stt, &source_id, Some(key_number), &provider_preset, &base_url)
        .map_err(|e| e.to_string())
}

/// Clears the key of the provider and (for Custom) the server the user pressed
/// Clear for. If the saved settings no longer match, nothing is deleted.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_clear_api_key(
    app: AppHandle,
    provider_preset: String,
    base_url: String,
    expected: u32,
) -> Result<(), String> {
    let settings = get_settings(&app);
    remote_stt_keys::manage_key(&settings.remote_stt, &provider_preset, &base_url,
        Some(expected), None, true).map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn soniox_has_api_key() -> Result<bool, String> {
    Ok(crate::secure_keys::has_soniox_api_key())
}

#[tauri::command]
#[specta::specta]
pub fn soniox_set_api_key(api_key: String) -> Result<(), String> {
    if api_key.trim().is_empty() {
        return Err("API key cannot be empty".to_string());
    }
    crate::secure_keys::set_soniox_api_key(api_key.trim()).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn soniox_clear_api_key() -> Result<(), String> {
    crate::secure_keys::clear_soniox_api_key().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn deepgram_has_api_key() -> Result<bool, String> {
    Ok(crate::secure_keys::has_deepgram_api_key())
}

#[tauri::command]
#[specta::specta]
pub fn deepgram_set_api_key(api_key: String) -> Result<(), String> {
    if api_key.trim().is_empty() {
        return Err("API key cannot be empty".to_string());
    }
    crate::secure_keys::set_deepgram_api_key(api_key.trim()).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn deepgram_clear_api_key() -> Result<(), String> {
    crate::secure_keys::clear_deepgram_api_key().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub fn remote_stt_get_debug_dump(
    remote_manager: State<'_, Arc<RemoteSttManager>>,
) -> Result<Vec<String>, String> {
    Ok(remote_manager.get_debug_dump())
}

#[tauri::command]
#[specta::specta]
pub fn remote_stt_clear_debug(
    remote_manager: State<'_, Arc<RemoteSttManager>>,
) -> Result<(), String> {
    remote_manager.clear_debug();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn remote_stt_test_connection(
    app: AppHandle,
    provider_preset: String,
    base_url: String,
    remote_manager: State<'_, Arc<RemoteSttManager>>,
) -> Result<(), String> {
    let settings = get_settings(&app);
    remote_stt_keys::check_test_destination(&settings.remote_stt, &provider_preset, &base_url)
        .map_err(|e| e.to_string())?;
    remote_manager
        .test_connection(&settings.remote_stt, &base_url)
        .await
        .map_err(|e| e.to_string())
}

/// Returns whether the currently selected Remote STT model supports translation to English.
/// Uses the OpenAI-compatible /audio/translations endpoint.
/// Known support: Groq whisper-large-v3, OpenAI whisper-1/gpt-realtime-2.1/gpt-realtime-2/gpt-realtime-translate.
/// NOT supported: whisper-large-v3-turbo and OpenAI's transcription-only models.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_supports_translation(app: AppHandle) -> bool {
    let settings = get_settings(&app);
    supports_translation(&settings.remote_stt.model_id)
}

/// Returns whether the specified OpenAI-compatible STT model supports
/// translation to English. Model capability rules remain backend-owned.
#[tauri::command]
#[specta::specta]
pub fn remote_stt_model_supports_translation(model_id: String) -> bool {
    supports_translation(&model_id)
}
