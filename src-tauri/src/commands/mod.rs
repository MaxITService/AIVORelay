pub mod api_keys;
pub mod asset_preview;
pub mod audio;
pub mod benchmark;
pub mod connector;
pub mod file_transcription;
pub mod history;
pub mod key_listener;
pub mod language_detection;
pub mod live_sound_transcription;
pub mod models;
pub mod model_storage;
pub mod notes;
pub mod post_processing;
pub mod region_capture;
pub mod remote_stt;
pub mod send_selected_text;
pub mod subscription_cli;
pub mod transcription;
pub mod tts;
pub mod tts_history;
pub mod voice_activation_button;
pub mod voice_command;

use crate::managers::subscription_cli::catalog;
use crate::settings::{
    clamp_dictation_stats_count, get_settings,
    take_settings_store_reset_notice as take_settings_store_reset_notice_flag, write_settings,
    AppSettings, DictationStatsEditState, LlmFeature, LogLevel, DICTATION_STATS_WARNING_THRESHOLD,
    MAX_DICTATION_STATS_COUNT,
};
use crate::utils::cancel_current_operation;
use serde::Serialize;
use specta::Type;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

#[derive(Serialize, Type)]
pub struct DictationStatsRuntimeState {
    pub is_editing: bool,
    pub is_recording: bool,
    pub is_processing: bool,
    pub can_start_edit: bool,
    pub can_apply_edit: bool,
    pub max_count: u64,
    pub warning_threshold: u64,
}

fn dictation_stats_runtime_state(app: &AppHandle) -> DictationStatsRuntimeState {
    let session_state = app.state::<crate::session_manager::ManagedSessionState>();
    let state_guard = session_state.lock().expect("Failed to lock session state");
    let (is_recording, is_processing) = match &*state_guard {
        crate::session_manager::SessionState::Idle => (false, false),
        crate::session_manager::SessionState::Recording { .. } => (true, false),
        crate::session_manager::SessionState::Processing { .. } => (false, true),
    };
    drop(state_guard);

    let is_editing = app
        .state::<DictationStatsEditState>()
        .0
        .load(Ordering::SeqCst);

    DictationStatsRuntimeState {
        is_editing,
        is_recording,
        is_processing,
        can_start_edit: !is_editing && !is_recording && !is_processing,
        can_apply_edit: is_editing && !is_recording && !is_processing,
        max_count: MAX_DICTATION_STATS_COUNT,
        warning_threshold: DICTATION_STATS_WARNING_THRESHOLD,
    }
}

#[tauri::command]
#[specta::specta]
pub fn cancel_operation(app: AppHandle) {
    if crate::actions::cancel_preview_llm_processing_if_active(&app) {
        return;
    }

    cancel_current_operation(&app);
}

#[tauri::command]
#[specta::specta]
pub fn get_app_dir_path(app: AppHandle) -> Result<String, String> {
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    Ok(app_data_dir.to_string_lossy().to_string())
}

#[tauri::command]
#[specta::specta]
pub fn is_portable() -> bool {
    crate::portable::is_portable()
}

#[tauri::command]
#[specta::specta]
pub fn get_portable_storage(
    app: AppHandle,
) -> Result<Option<crate::portable::PortableStorageStatus>, String> {
    crate::portable::storage_status(&app)
}

#[tauri::command]
#[specta::specta]
pub fn set_portable_storage(mode: crate::portable::StorageMode) -> Result<(), String> {
    crate::portable::set_storage_mode(mode)
}

/// Whether this copy may keep API keys in the plaintext portable key file.
/// Only a Windows portable copy using its Data folder offers this; other builds
/// report `available: false`.
#[tauri::command]
#[specta::specta]
pub fn get_plaintext_key_storage() -> Result<PlaintextKeyStorageStatus, String> {
    #[cfg(target_os = "windows")]
    {
        let status = crate::secure_keys::plaintext::status().map_err(|e| format!("{e:#}"))?;
        Ok(PlaintextKeyStorageStatus {
            available: status.available,
            enabled: status.enabled,
            path: status.path,
            default_path: status.default_path,
            custom_location: status.custom_location,
            missing: status.missing,
            problem: status.problem,
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(PlaintextKeyStorageStatus {
            available: false,
            enabled: false,
            path: None,
            default_path: None,
            custom_location: false,
            missing: false,
            problem: None,
        })
    }
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct PlaintextKeyStorageStatus {
    pub available: bool,
    pub enabled: bool,
    pub path: Option<String>,
    pub default_path: Option<String>,
    pub custom_location: bool,
    pub missing: bool,
    pub problem: Option<String>,
}

/// Turns the plaintext key file on (in `folder`, or the Data folder when `None`)
/// or off (keys moved back to Windows Credential Manager, then the file is deleted).
#[tauri::command]
#[specta::specta]
pub fn set_plaintext_key_storage(
    app: AppHandle,
    enabled: bool,
    folder: Option<String>,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _guard = crate::settings::lock_settings_mutation("switching key storage")?;
        let result = if enabled {
            crate::secure_keys::plaintext::enable(&app, folder.as_deref())
        } else {
            crate::secure_keys::plaintext::disable()
        };
        result.map_err(|e| format!("{e:#}"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, enabled, folder);
        Err("Plaintext API key storage is available only in the Windows portable version".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn get_app_settings(app: AppHandle) -> Result<AppSettings, String> {
    let mut settings = get_settings(&app);
    catalog::inject_allowed(&mut settings);

    // These keys live in the key storage. Legacy plaintext values must never be
    // returned to the webview, including when migration failed.
    settings.post_process_api_keys.clear();
    settings.ai_replace_api_keys.clear();
    settings.voice_command_api_keys.clear();

    // The user sees one connector password: the newest one, even while the
    // extension has not picked it up yet.
    if let Some(pending) = std::mem::take(&mut settings.connector_pending_password).as_deref() {
        settings.connector_password = pending.to_string().into();
    }

    Ok(settings)
}

#[tauri::command]
#[specta::specta]
pub fn take_settings_store_reset_notice() -> bool {
    take_settings_store_reset_notice_flag()
}

#[tauri::command]
#[specta::specta]
pub fn consume_speech_only_recovery_notice(app: AppHandle) -> Result<bool, String> {
    crate::webview_mode::consume_recovery_notice(&app)
}

#[tauri::command]
#[specta::specta]
pub async fn get_default_settings() -> Result<AppSettings, String> {
    Ok(crate::settings::get_default_settings())
}

#[tauri::command]
#[specta::specta]
pub fn get_log_dir_path(app: AppHandle) -> Result<String, String> {
    let log_dir = crate::portable::app_log_dir(&app)
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    Ok(log_dir.to_string_lossy().to_string())
}

#[specta::specta]
#[tauri::command]
pub fn set_log_level(app: AppHandle, level: LogLevel) -> Result<(), String> {
    let tauri_log_level: tauri_plugin_log::LogLevel = level.into();
    let log_level: log::Level = tauri_log_level.into();
    // Update the file log level atomic so the filter picks up the new level
    crate::FILE_LOG_LEVEL.store(
        log_level.to_level_filter() as u8,
        std::sync::atomic::Ordering::Relaxed,
    );

    let mut settings = get_settings(&app);
    settings.log_level = level;
    write_settings(&app, settings);

    Ok(())
}

/// Debug-build-only, process-local console filter. This deliberately does not
/// alter the persistent file-log setting or write anything to AppSettings.
#[cfg(debug_assertions)]
#[specta::specta]
#[tauri::command]
pub fn get_dev_console_log_level() -> LogLevel {
    crate::dev_console_log_level()
}

/// Debug-build-only, process-local console filter. It resets to Info when the
/// debug process restarts.
#[cfg(debug_assertions)]
#[specta::specta]
#[tauri::command]
pub fn set_dev_console_log_level(level: LogLevel) {
    crate::set_dev_console_log_level(level);
}

#[specta::specta]
#[tauri::command]
pub fn change_dictation_stats_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.dictation_stats_enabled = enabled;
    if enabled {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        if settings.dictation_word_count_since_ms.is_none() {
            settings.dictation_word_count_since_ms = Some(now);
        }
        if settings.dictation_character_count_since_ms.is_none() {
            settings.dictation_character_count_since_ms = Some(now);
        }
    }
    write_settings(&app, settings);
    let _ = app.emit("dictation-stats-updated", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn get_dictation_stats_runtime_state(app: AppHandle) -> DictationStatsRuntimeState {
    dictation_stats_runtime_state(&app)
}

#[specta::specta]
#[tauri::command]
pub fn begin_dictation_stats_edit_session(app: AppHandle) -> Result<(), String> {
    let runtime = dictation_stats_runtime_state(&app);
    if runtime.is_recording || runtime.is_processing {
        return Err(
            "Dictation stats cannot be edited while recording or processing is active.".to_string(),
        );
    }

    app.state::<DictationStatsEditState>()
        .0
        .store(true, Ordering::SeqCst);
    let _ = app.emit("dictation-stats-editing-changed", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn cancel_dictation_stats_edit_session(app: AppHandle) -> Result<(), String> {
    app.state::<DictationStatsEditState>()
        .0
        .store(false, Ordering::SeqCst);
    let _ = app.emit("dictation-stats-editing-changed", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn update_dictation_stats_counts(
    app: AppHandle,
    word_count: u64,
    character_count: u64,
) -> Result<(), String> {
    let runtime = dictation_stats_runtime_state(&app);
    if !runtime.is_editing {
        return Err("Start an edit session before applying dictation stats changes.".to_string());
    }
    if !runtime.can_apply_edit {
        return Err(
            "Finish the current recording or processing task before saving dictation stats."
                .to_string(),
        );
    }

    let mut settings = get_settings(&app);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;

    let next_word_count = clamp_dictation_stats_count(word_count);
    let next_character_count = clamp_dictation_stats_count(character_count);

    if settings.dictation_word_count != next_word_count {
        settings.dictation_word_count = next_word_count;
        settings.dictation_word_count_since_ms = Some(now);
    }

    if settings.dictation_character_count != next_character_count {
        settings.dictation_character_count = next_character_count;
        settings.dictation_character_count_since_ms = Some(now);
    }

    write_settings(&app, settings);
    app.state::<DictationStatsEditState>()
        .0
        .store(false, Ordering::SeqCst);
    let _ = app.emit("dictation-stats-updated", ());
    let _ = app.emit("dictation-stats-editing-changed", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn reset_dictation_word_count(app: AppHandle) -> Result<(), String> {
    let mut settings = get_settings(&app);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    settings.dictation_word_count = 0;
    settings.dictation_word_count_since_ms = Some(now);
    write_settings(&app, settings);
    let _ = app.emit("dictation-stats-updated", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn reset_dictation_character_count(app: AppHandle) -> Result<(), String> {
    let mut settings = get_settings(&app);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    settings.dictation_character_count = 0;
    settings.dictation_character_count_since_ms = Some(now);
    write_settings(&app, settings);
    let _ = app.emit("dictation-stats-updated", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn reset_dictation_stats(app: AppHandle) -> Result<(), String> {
    let mut settings = get_settings(&app);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    settings.dictation_word_count = 0;
    settings.dictation_word_count_since_ms = Some(now);
    settings.dictation_character_count = 0;
    settings.dictation_character_count_since_ms = Some(now);
    write_settings(&app, settings);
    let _ = app.emit("dictation-stats-updated", ());
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_recordings_folder(app: AppHandle) -> Result<(), String> {
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    let recordings_dir = app_data_dir.join("recordings");

    let path = recordings_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open recordings folder: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_log_dir(app: AppHandle) -> Result<(), String> {
    let log_dir = crate::portable::app_log_dir(&app)
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    let path = log_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open log directory: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_app_data_dir(app: AppHandle) -> Result<(), String> {
    let app_data_dir = crate::portable::app_data_dir(&app)
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    let path = app_data_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open app data directory: {}", e))?;

    Ok(())
}

/// Check if Apple Intelligence is available on this device.
/// Called by the frontend when the user selects Apple Intelligence provider.
#[specta::specta]
#[tauri::command]
pub fn check_apple_intelligence_available() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        crate::apple_intelligence::check_apple_intelligence_availability()
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        false
    }
}

/// Whether packaging forces update checks off (AIVORELAY_DISABLE_UPDATER).
#[specta::specta]
#[tauri::command]
pub fn is_update_checks_locked() -> bool {
    crate::settings::update_checks_forced_disabled()
}

/// Try to initialize Enigo (keyboard/mouse simulation).
/// On macOS this fails until Accessibility permission is granted; the frontend
/// retries after the user grants it. Idempotent, and a no-op elsewhere because
/// the state is created at startup.
#[specta::specta]
#[tauri::command]
pub fn initialize_enigo(app: AppHandle) -> Result<(), String> {
    use crate::input::EnigoState;

    if app.try_state::<EnigoState>().is_some() {
        log::debug!("Enigo already initialized");
        return Ok(());
    }

    match EnigoState::new() {
        Ok(enigo_state) => {
            app.manage(enigo_state);
            log::info!("Enigo initialized successfully");
            Ok(())
        }
        Err(e) => {
            log::warn!(
                "Failed to initialize Enigo: {} (accessibility permissions may not be granted)",
                e
            );
            Err(format!("Failed to initialize input system: {}", e))
        }
    }
}

/// Marker state to track if shortcuts have been initialized.
pub struct ShortcutsInitialized;

/// Initialize keyboard shortcuts.
/// On macOS, this is called after Accessibility is available. Idempotent, and a
/// no-op elsewhere because shortcuts are registered at startup.
#[specta::specta]
#[tauri::command]
pub fn initialize_shortcuts(app: AppHandle) -> Result<(), String> {
    if app.try_state::<ShortcutsInitialized>().is_some() {
        log::debug!("Shortcuts already initialized");
        return Ok(());
    }

    crate::shortcut::init_shortcuts(&app);
    app.manage(ShortcutsInitialized);

    #[cfg(target_os = "macos")]
    {
        use tauri::Emitter;
        let _ = app.emit("shortcuts-initialized", ());
    }

    log::info!("Shortcuts initialized successfully");
    Ok(())
}

/// Show an error overlay for debugging purposes.
/// Takes an error category string and displays the corresponding overlay.
#[specta::specta]
#[tauri::command]
pub fn debug_show_error_overlay(app: AppHandle, category: String) {
    use crate::plus_overlay_state::{show_error_overlay, OverlayErrorCategory};

    let error_category = match category.as_str() {
        "Auth" => OverlayErrorCategory::Auth,
        "RateLimited" => OverlayErrorCategory::RateLimited,
        "Billing" => OverlayErrorCategory::Billing,
        "BadRequest" => OverlayErrorCategory::BadRequest,
        "TlsCertificate" => OverlayErrorCategory::TlsCertificate,
        "TlsHandshake" => OverlayErrorCategory::TlsHandshake,
        "Timeout" => OverlayErrorCategory::Timeout,
        "NetworkError" => OverlayErrorCategory::NetworkError,
        "ServerError" => OverlayErrorCategory::ServerError,
        "ParseError" => OverlayErrorCategory::ParseError,
        "ExtensionOffline" => OverlayErrorCategory::ExtensionOffline,
        "MicrophoneUnavailable" => OverlayErrorCategory::MicrophoneUnavailable,
        _ => OverlayErrorCategory::Unknown,
    };

    show_error_overlay(&app, error_category);
}

/// Returns whether a feature-specific LLM API key is stored.
#[specta::specta]
#[tauri::command]
pub fn llm_has_stored_api_key(
    app: AppHandle,
    feature: LlmFeature,
    provider_id: String,
) -> Result<bool, String> {
    let provider_id = provider_id.trim();
    if provider_id.is_empty() || catalog::reserved(provider_id) {
        return Ok(false);
    }

    let settings = get_settings(&app);
    let has_key = match feature {
        LlmFeature::PostProcessing => {
            !crate::secure_keys::get_post_process_api_key(provider_id)
                .trim()
                .is_empty()
        }
        LlmFeature::AiReplace => {
            let use_post_process_key =
                settings.ai_replace_provider_id.as_deref() != Some(provider_id);

            if use_post_process_key {
                !crate::secure_keys::get_post_process_api_key(provider_id)
                    .trim()
                    .is_empty()
            } else {
                !crate::secure_keys::get_ai_replace_api_key(provider_id)
                    .trim()
                    .is_empty()
            }
        }
        LlmFeature::VoiceCommand => {
            let use_post_process_key =
                settings.voice_command_provider_id.as_deref() != Some(provider_id);

            if use_post_process_key {
                !crate::secure_keys::get_post_process_api_key(provider_id)
                    .trim()
                    .is_empty()
            } else {
                crate::secure_keys::get_voice_command_api_key(provider_id).is_some()
            }
        }
    };
    Ok(has_key)
}

const MAX_SETTINGS_TARGET_ID_LEN: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSettingsSectionPayload {
    pub section: String,
    pub target_id: Option<String>,
    pub ready_id: Option<String>,
    pub fallback_id: Option<String>,
}

fn validate_settings_section(section: &str) -> Result<String, String> {
    let trimmed = section.trim();
    match trimmed {
        "general"
        | "notes"
        | "models"
        | "advanced"
        | "postprocessing"
        | "aiReplace"
        | "sendSelectedText"
        | "voiceCommands"
        | "browserConnector"
        | "textReplacement"
        | "userInterface"
        | "history"
        | "benchmark"
        | "audioProcessing"
        | "debug"
        | "liveSoundTranscription"
        | "transcribeFile"
        | "textToSpeech"
        | "ttsFiles"
        | "help"
        | "about" => Ok(trimmed.to_string()),
        _ => Err(format!("Unknown settings section: {}", trimmed)),
    }
}

fn validate_optional_settings_dom_id(
    field_name: &str,
    value: Option<String>,
) -> Result<Option<String>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_SETTINGS_TARGET_ID_LEN
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!("Invalid settings target ID for {field_name}."));
    }
    Ok(Some(trimmed.to_string()))
}

fn build_open_settings_section_payload(
    section: String,
    target_id: Option<String>,
    ready_id: Option<String>,
    fallback_id: Option<String>,
) -> Result<OpenSettingsSectionPayload, String> {
    Ok(OpenSettingsSectionPayload {
        section: validate_settings_section(&section)?,
        target_id: validate_optional_settings_dom_id("target_id", target_id)?,
        ready_id: validate_optional_settings_dom_id("ready_id", ready_id)?,
        fallback_id: validate_optional_settings_dom_id("fallback_id", fallback_id)?,
    })
}

/// Opens the main window and asks the frontend to navigate to a validated settings section
/// and optional DOM anchor IDs.
#[specta::specta]
#[tauri::command]
pub fn open_settings_section(
    app: AppHandle,
    section: String,
    target_id: Option<String>,
    ready_id: Option<String>,
    fallback_id: Option<String>,
) -> Result<(), String> {
    let payload = build_open_settings_section_payload(section, target_id, ready_id, fallback_id)?;
    crate::webview_on_demand::request_ui(&app, "open-settings-section", payload)
}

#[cfg(test)]
mod open_settings_section_tests {
    use super::{build_open_settings_section_payload, OpenSettingsSectionPayload};

    #[test]
    fn accepts_valid_section_and_dom_ids() {
        let payload = build_open_settings_section_payload(
            "textToSpeech".to_string(),
            Some("settings-section-textToSpeech".to_string()),
            Some("settings-api-keys".to_string()),
            Some("   ".to_string()),
        )
        .expect("valid settings navigation payload");

        assert_eq!(
            payload,
            OpenSettingsSectionPayload {
                section: "textToSpeech".to_string(),
                target_id: Some("settings-section-textToSpeech".to_string()),
                ready_id: Some("settings-api-keys".to_string()),
                fallback_id: None,
            }
        );
    }

    #[test]
    fn rejects_unknown_section() {
        assert!(build_open_settings_section_payload(
            "nonexistent".to_string(),
            None,
            None,
            None,
        )
        .is_err());
    }

    #[test]
    fn rejects_malformed_dom_ids() {
        let too_long = "a".repeat(129);
        for bad_id in ["#settings-api-keys", "settings api", "foo/bar", too_long.as_str()] {
            assert!(
                build_open_settings_section_payload(
                    "models".to_string(),
                    Some(bad_id.to_string()),
                    None,
                    None,
                )
                .is_err(),
                "expected error for {bad_id:?}"
            );
        }
    }
}
