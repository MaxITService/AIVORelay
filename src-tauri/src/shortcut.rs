use crate::managers::subscription_cli::catalog;
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashSet;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Listener, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::actions::ACTION_MAP;
use crate::managers::audio::AudioRecordingManager;
use crate::managers::key_listener::{KeyListenerState, ShortcutEvent};
use crate::managers::model::ModelManager;
use crate::managers::remote_stt::RemoteSttManager;
use crate::settings::ShortcutBinding;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use crate::settings::APPLE_INTELLIGENCE_DEFAULT_MODEL_ID;
use crate::settings::{
    self, get_settings, AutoSubmitKey, ClipboardHandling, LLMPrompt, NativeStreamingLatencyPreset,
    OutputWhitespaceMode, OverlayPosition, PasteMethod, RecordingOverlayAnimatedBorderMode,
    RecordingOverlayAppearanceSettings, RecordingOverlayBackgroundMode, RecordingOverlayBarStyle,
    RecordingOverlayCenterpieceMode, RecordingOverlayDecapitalizeIndicatorMode,
    RecordingOverlayMaterialMode, RecordingOverlayStatusIconStyle, RecordingOverlayTheme,
    RecordingOverlayUserPreset, RemoteSttDebugMode, ShortcutEngine, SonioxLivePreviewPosition,
    SonioxLivePreviewSize, SonioxLivePreviewTheme, SoundTheme, TranscriptionProvider, TypingTool,
    APPLE_INTELLIGENCE_PROVIDER_ID,
    DEEPGRAM_DEFAULT_ENDPOINTING_MS, DEEPGRAM_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS,
    DEEPGRAM_DEFAULT_MODEL, SONIOX_DEFAULT_ENDPOINT_SENSITIVITY,
    SONIOX_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS, SONIOX_DEFAULT_MAX_ENDPOINT_DELAY_MS,
    SONIOX_DEFAULT_MODEL,
};
use crate::shortcut_handy_keys;
use crate::tray;
use crate::url_security::{
    canonical_llm_provider_base_url, remote_stt_base_url_for_preset,
    remote_stt_default_model_for_preset, validate_remote_stt_base_url,
    REMOTE_STT_CUSTOM_DEFAULT_BASE_URL, REMOTE_STT_CUSTOM_DEFAULT_MODEL, REMOTE_STT_PRESET_CUSTOM,
    REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_PRESET_OPENAI, REMOTE_STT_PRESET_RESON8,
    REMOTE_STT_PRESET_VERCEL,
};
use crate::{ManagedToggleState, ShortcutPressState};

/// Track which shortcuts are registered via rdev (not tauri-plugin-global-shortcut)
pub type RdevShortcutsSet = std::sync::Mutex<HashSet<String>>;

/// Track which shortcut engine is actually running (set at startup, doesn't change until restart)
pub type ActiveShortcutEngine = std::sync::Mutex<ShortcutEngine>;

const DECAPITALIZE_MONITOR_SHORTCUT_ID_PRIMARY: &str = "__text_replacement_decapitalize_monitor__";
const DECAPITALIZE_MONITOR_SHORTCUT_ID_SECONDARY: &str =
    "__text_replacement_decapitalize_monitor__secondary";
const MIN_DECAPITALIZE_TIMEOUT_MS: u32 = 100;
const MAX_DECAPITALIZE_TIMEOUT_MS: u32 = 60_000;
const MIN_DECAPITALIZE_STANDARD_POST_MONITOR_MS: u32 = 0;
const MAX_DECAPITALIZE_STANDARD_POST_MONITOR_MS: u32 = 60_000;
const SONIOX_LIVE_PREVIEW_MIN_OPACITY_PERCENT: u8 = 35;
const SONIOX_LIVE_PREVIEW_MAX_OPACITY_PERCENT: u8 = 100;
const SONIOX_LIVE_PREVIEW_MIN_INTERIM_OPACITY_PERCENT: u8 = 20;
const SONIOX_LIVE_PREVIEW_MAX_INTERIM_OPACITY_PERCENT: u8 = 95;
const SONIOX_LIVE_PREVIEW_MIN_CURSOR_OFFSET_PX: u16 = 24;
const SONIOX_LIVE_PREVIEW_MAX_CURSOR_OFFSET_PX: u16 = 320;
const SONIOX_LIVE_PREVIEW_MIN_CUSTOM_WIDTH_PX: u16 = 320;
const SONIOX_LIVE_PREVIEW_MAX_CUSTOM_WIDTH_PX: u16 = 2200;
const SONIOX_LIVE_PREVIEW_MIN_CUSTOM_HEIGHT_PX: u16 = 100;
const SONIOX_LIVE_PREVIEW_MAX_CUSTOM_HEIGHT_PX: u16 = 1400;
const SONIOX_LIVE_PREVIEW_MIN_CUSTOM_COORD_PX: i32 = -10_000;
const SONIOX_LIVE_PREVIEW_MAX_CUSTOM_COORD_PX: i32 = 10_000;
const LOCAL_PREVIEW_AUTO_FLUSH_MIN_INTERVAL_MS: u64 = 1_000;
const LOCAL_PREVIEW_AUTO_FLUSH_MAX_INTERVAL_MS: u64 = 30_000;
const LOCAL_PREVIEW_AUTO_FLUSH_MIN_OVERLAP_MS: u16 = 0;
const LOCAL_PREVIEW_AUTO_FLUSH_MAX_OVERLAP_MS: u16 = 2_000;
const SONIOX_LIVE_PREVIEW_SLIDING_LM_MIN_TAIL_WORDS: u16 = 20;
const SONIOX_LIVE_PREVIEW_SLIDING_LM_MAX_TAIL_WORDS: u16 = 240;
const MIN_CONNECTOR_PASSWORD_LEN: usize = 64;
const CONNECTOR_PASSWORD_ROTATION_WAIT_MS: u64 = 15_000;
const CONNECTOR_PASSWORD_ROTATION_POLL_MS: u64 = 250;

fn generate_random_connector_password() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| format!("Failed to generate connector password: {}", e))?;

    let mut password = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        password.push_str(&format!("{:02x}", byte));
    }
    Ok(password)
}
const SONIOX_LIVE_PREVIEW_DEFAULT_FONT_COLOR: &str = "#f5f5f5";
const SONIOX_LIVE_PREVIEW_DEFAULT_INTERIM_FONT_COLOR: &str = "#f5f5f5";
const SONIOX_LIVE_PREVIEW_DEFAULT_ACCENT_COLOR: &str = "#ff4d8d";
const RECORDING_OVERLAY_STATUS_ICON_DEFAULT_COLOR: &str = "#faa2ca";
const RECORDING_OVERLAY_CANCEL_ICON_DEFAULT_COLOR: &str = "#faa2ca";
const RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_DEFAULT_COLOR: &str = "#72f29a";
pub(crate) const RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MIN_FONT_SIZE_PX: u8 = 6;
pub(crate) const RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_FONT_SIZE_PX: u8 = 48;
const RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_TEXT_CHARS: usize = 24;
const RECORDING_OVERLAY_SYSTEM_FONT_FAMILIES: &[&str] = &[
    "Segoe UI",
    "Segoe UI Emoji",
    "Bahnschrift",
    "Arial",
    "Verdana",
    "Tahoma",
    "Trebuchet MS",
    "Georgia",
    "Times New Roman",
    "Consolas",
    "Cascadia Mono",
];

fn clamp_decapitalize_timeout_ms(value: u32) -> u32 {
    value.clamp(MIN_DECAPITALIZE_TIMEOUT_MS, MAX_DECAPITALIZE_TIMEOUT_MS)
}

fn clamp_decapitalize_standard_post_monitor_ms(value: u32) -> u32 {
    value.clamp(
        MIN_DECAPITALIZE_STANDARD_POST_MONITOR_MS,
        MAX_DECAPITALIZE_STANDARD_POST_MONITOR_MS,
    )
}

fn is_transcribe_binding_id_for_decapitalize(binding_id: &str) -> bool {
    binding_id == "transcribe" || binding_id.starts_with("transcribe_")
}

fn uses_live_streaming_for_settings(settings: &settings::AppSettings) -> bool {
    match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            settings.soniox_live_enabled
                && crate::managers::soniox_realtime::SonioxRealtimeManager::is_realtime_model(
                    &settings.soniox_model,
                )
        }
        TranscriptionProvider::RemoteDeepgram => {
            settings.deepgram_live_enabled
                && crate::managers::deepgram_realtime::DeepgramRealtimeManager::is_realtime_model(
                    &settings.deepgram_model,
                )
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            (!settings.openai_realtime_whisper_flatten_enabled
                && settings.remote_stt.provider_preset == REMOTE_STT_PRESET_OPENAI
                && crate::managers::openai_realtime_whisper::OpenAiRealtimeWhisperManager::is_realtime_model(
                    &settings.remote_stt.model_id,
                ))
                || ((settings.remote_stt.provider_preset == REMOTE_STT_PRESET_VERCEL
                    || settings.remote_stt.provider_preset == REMOTE_STT_PRESET_GOOGLE)
                    && crate::managers::gemini_realtime::GeminiRealtimeManager::is_realtime_model(
                        &settings.remote_stt.model_id,
                    ))
                || (settings.remote_stt.provider_preset == REMOTE_STT_PRESET_RESON8
                    && crate::managers::reson8_realtime::Reson8RealtimeManager::is_realtime_model(
                        &settings.remote_stt.model_id,
                    ))
                || (settings.remote_stt.provider_preset == "elevenlabs"
                    && crate::managers::elevenlabs_realtime::ElevenLabsRealtimeManager::is_realtime_model(
                        &settings.remote_stt.model_id,
                    ))
        }
        TranscriptionProvider::Local => settings
            .native_streaming_live_output_models
            .iter()
            .any(|model_id| model_id == &settings.selected_model),
    }
}

fn should_arm_standard_output_for_decapitalize(app: &AppHandle) -> bool {
    let state = app.state::<crate::session_manager::ManagedSessionState>();
    let recording_info = {
        let Ok(state_guard) = state.lock() else {
            return false;
        };

        match &*state_guard {
            crate::session_manager::SessionState::Recording {
                binding_id,
                operation_id,
                captured_settings,
                ..
            } => Some((
                is_transcribe_binding_id_for_decapitalize(binding_id),
                uses_live_streaming_for_settings(captured_settings),
                *operation_id,
            )),
            _ => None,
        }
    };

    let Some((is_transcribe, uses_live, operation_id)) = recording_info else {
        return false;
    };

    is_transcribe && (!uses_live || crate::clipboard::dictation_output_is_buffered(operation_id))
}

fn clamp_soniox_live_preview_opacity_percent(value: u8) -> u8 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_OPACITY_PERCENT,
        SONIOX_LIVE_PREVIEW_MAX_OPACITY_PERCENT,
    )
}

fn clamp_soniox_live_preview_interim_opacity_percent(value: u8) -> u8 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_INTERIM_OPACITY_PERCENT,
        SONIOX_LIVE_PREVIEW_MAX_INTERIM_OPACITY_PERCENT,
    )
}

fn clamp_soniox_live_preview_cursor_offset_px(value: u16) -> u16 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_CURSOR_OFFSET_PX,
        SONIOX_LIVE_PREVIEW_MAX_CURSOR_OFFSET_PX,
    )
}

fn clamp_soniox_live_preview_custom_width_px(value: u16) -> u16 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_CUSTOM_WIDTH_PX,
        SONIOX_LIVE_PREVIEW_MAX_CUSTOM_WIDTH_PX,
    )
}

fn clamp_soniox_live_preview_custom_height_px(value: u16) -> u16 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_CUSTOM_HEIGHT_PX,
        SONIOX_LIVE_PREVIEW_MAX_CUSTOM_HEIGHT_PX,
    )
}

fn clamp_soniox_live_preview_custom_coord_px(value: i32) -> i32 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_MIN_CUSTOM_COORD_PX,
        SONIOX_LIVE_PREVIEW_MAX_CUSTOM_COORD_PX,
    )
}

fn clamp_local_preview_auto_flush_interval_ms(value: u64) -> u64 {
    value.clamp(
        LOCAL_PREVIEW_AUTO_FLUSH_MIN_INTERVAL_MS,
        LOCAL_PREVIEW_AUTO_FLUSH_MAX_INTERVAL_MS,
    )
}

fn clamp_local_preview_auto_flush_overlap_ms(value: u16) -> u16 {
    value.clamp(
        LOCAL_PREVIEW_AUTO_FLUSH_MIN_OVERLAP_MS,
        LOCAL_PREVIEW_AUTO_FLUSH_MAX_OVERLAP_MS,
    )
}

fn clamp_soniox_live_preview_sliding_lm_tail_words(value: u16) -> u16 {
    value.clamp(
        SONIOX_LIVE_PREVIEW_SLIDING_LM_MIN_TAIL_WORDS,
        SONIOX_LIVE_PREVIEW_SLIDING_LM_MAX_TAIL_WORDS,
    )
}

fn normalize_soniox_live_preview_color(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed.chars().skip(1).all(|c| c.is_ascii_hexdigit())
    {
        return format!("#{}", trimmed[1..].to_ascii_lowercase());
    }
    warn!(
        "Invalid live preview color '{}', defaulting to {}",
        value, fallback
    );
    fallback.to_string()
}

fn normalize_soniox_live_preview_hotkey(value: &str) -> String {
    value.trim().to_lowercase()
}

fn refresh_soniox_live_preview_window(app: &AppHandle) {
    crate::overlay::update_soniox_live_preview_window(app);
}

fn active_local_output_model(settings: &settings::AppSettings) -> Option<&str> {
    if settings.active_profile_id != "default" {
        if let Some(selection) = settings.transcription_profile(&settings.active_profile_id)
            .and_then(|profile| profile.stt_model_selection_override.as_ref())
        {
            return (selection.provider == settings::TranscriptionProvider::Local)
                .then(|| selection.model_id.trim());
        }
    }
    (settings.transcription_provider == settings::TranscriptionProvider::Local)
        .then_some(settings.selected_model.as_str())
}

fn synchronize_active_profile_preview(settings: &mut settings::AppSettings) {
    let preview_enabled = if settings.active_profile_id == "default" {
        settings.preview_output_only_enabled
    } else {
        settings.transcription_profile(&settings.active_profile_id)
            .is_some_and(|profile| profile.preview_output_only_enabled)
    };
    settings.soniox_live_preview_enabled = preview_enabled;
    if preview_enabled {
        if let Some(model_id) = active_local_output_model(settings).map(str::to_owned) {
            settings.native_streaming_live_output_models.retain(|id| id != &model_id);
        }
    }
}

/// Preview flags of the active profile before direct output turned them off.
pub(crate) struct DisabledPreview {
    profile_id: String,
    live_preview: bool,
    output_only: bool,
}

impl DisabledPreview {
    pub(crate) fn restore(self, settings: &mut settings::AppSettings) {
        if settings.active_profile_id == self.profile_id {
            settings.soniox_live_preview_enabled = self.live_preview;
        }
        if let Some(output_only) = profile_preview_flag(settings, &self.profile_id) {
            *output_only = self.output_only;
        }
    }
}

fn profile_preview_flag<'a>(settings: &'a mut settings::AppSettings, profile_id: &str) -> Option<&'a mut bool> {
    if profile_id == "default" {
        return Some(&mut settings.preview_output_only_enabled);
    }
    settings.transcription_profiles.iter_mut()
        .find(|profile| profile.id == profile_id)
        .map(|profile| &mut profile.preview_output_only_enabled)
}

/// Returns the previous flags, or `None` if Preview was already off.
fn disable_active_profile_preview(settings: &mut settings::AppSettings) -> Option<DisabledPreview> {
    let profile_id = settings.active_profile_id.clone();
    let live_preview = std::mem::take(&mut settings.soniox_live_preview_enabled);
    let output_only = profile_preview_flag(settings, &profile_id).is_some_and(std::mem::take);
    (live_preview || output_only).then_some(DisabledPreview { profile_id, live_preview, output_only })
}

/// Call after `model` becomes the global model. Direct output is chosen per model and
/// wins at runtime, so Preview must not stay enabled next to it.
pub(crate) fn disable_preview_for_direct_output(
    settings: &mut settings::AppSettings,
    model: &crate::managers::model::ModelInfo,
) -> Option<DisabledPreview> {
    let direct_output = matches!(model.engine_type, crate::managers::model::EngineType::TranscribeCpp)
        && model.supports_streaming
        && !crate::managers::moonshine_streaming_shim::is_moonshine_streaming_hint(&model.id)
        && settings.native_streaming_live_output_models.contains(&model.id);
    if !direct_output || active_local_output_model(settings) != Some(model.id.as_str()) {
        return None;
    }
    disable_active_profile_preview(settings)
}

/// Call after the settings are saved.
pub(crate) fn announce_preview_disabled(app: &AppHandle, model_name: &str) {
    refresh_soniox_live_preview_window(app);
    let _ = app.emit("preview-disabled-by-direct-output", model_name);
}

fn set_default_preview(settings: &mut settings::AppSettings, enabled: bool) {
    settings.preview_output_only_enabled = enabled;
    if settings.active_profile_id == "default" {
        synchronize_active_profile_preview(settings);
    }
}

fn refresh_recording_overlay_window(app: &AppHandle) {
    crate::overlay::update_overlay_position(app);
}

fn refresh_auto_positioned_windows(app: &AppHandle) {
    refresh_recording_overlay_window(app);
    crate::overlay::update_soniox_live_preview_window(app);
    crate::overlay::update_command_confirm_position(app);
    crate::overlay::update_voice_activation_button_position(app);
}

fn normalize_recording_overlay_color(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed.chars().skip(1).all(|ch| ch.is_ascii_hexdigit())
    {
        return format!("#{}", trimmed[1..].to_ascii_lowercase());
    }

    warn!(
        "Invalid recording overlay color '{}', defaulting to #ff4d8d",
        value
    );
    "#ff4d8d".to_string()
}

fn normalize_recording_overlay_color_with_fallback(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed.chars().skip(1).all(|ch| ch.is_ascii_hexdigit())
    {
        return format!("#{}", trimmed[1..].to_ascii_lowercase());
    }

    warn!(
        "Invalid recording overlay color '{}', defaulting to {}",
        value, fallback
    );
    fallback.to_string()
}

fn clamp_recording_overlay_bar_count(value: u8) -> u8 {
    value.clamp(3, 16)
}

fn clamp_recording_overlay_width_px(value: u16) -> u16 {
    value.clamp(172, 420)
}

fn clamp_recording_overlay_bar_width_px(value: u8) -> u8 {
    value.clamp(2, 12)
}

fn clamp_recording_overlay_decapitalize_indicator_font_size_px(value: u8) -> u8 {
    value.clamp(
        RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MIN_FONT_SIZE_PX,
        RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_FONT_SIZE_PX,
    )
}

fn normalize_recording_overlay_font_family(value: &str) -> String {
    let trimmed = value.trim();
    RECORDING_OVERLAY_SYSTEM_FONT_FAMILIES
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(trimmed))
        .copied()
        .unwrap_or("Segoe UI")
        .to_string()
}

fn sanitize_recording_overlay_indicator_text(value: &str) -> String {
    value
        .replace('\r', " ")
        .replace('\n', " ")
        .trim()
        .chars()
        .take(RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_TEXT_CHARS)
        .collect()
}

fn clamp_recording_overlay_audio_reactive_scale_max_percent(value: u8) -> u8 {
    value.clamp(0, 24)
}

fn clamp_recording_overlay_voice_sensitivity_percent(value: u8) -> u8 {
    value.clamp(0, 100)
}

fn clamp_recording_overlay_animation_softness_percent(value: u8) -> u8 {
    value.clamp(0, 100)
}

fn clamp_recording_overlay_depth_parallax_percent(value: u8) -> u8 {
    value.clamp(0, 100)
}

fn clamp_recording_overlay_opacity_percent(value: u8) -> u8 {
    value.clamp(20, 100)
}

fn clamp_recording_overlay_silence_opacity_percent(value: u8) -> u8 {
    value.clamp(20, 100)
}

fn is_decapitalize_monitor_shortcut_id(id: &str) -> bool {
    matches!(
        id,
        DECAPITALIZE_MONITOR_SHORTCUT_ID_PRIMARY | DECAPITALIZE_MONITOR_SHORTCUT_ID_SECONDARY
    )
}

fn build_decapitalize_monitor_bindings(settings: &settings::AppSettings) -> Vec<ShortcutBinding> {
    if !settings.text_replacement_decapitalize_after_edit_key_enabled {
        return Vec::new();
    }

    let normalized_primary_binding =
        normalize_shortcut_binding(&settings.text_replacement_decapitalize_after_edit_key);
    let mut bindings = Vec::new();

    if !normalized_primary_binding.is_empty() {
        bindings.push(ShortcutBinding {
            id: DECAPITALIZE_MONITOR_SHORTCUT_ID_PRIMARY.to_string(),
            name: "Text Replacement Decapitalize Monitor".to_string(),
            description: "Passive monitor key for decapitalizing the next chunk after manual edits"
                .to_string(),
            default_binding: normalized_primary_binding.clone(),
            current_binding: normalized_primary_binding.clone(),
        });
    }

    if settings.text_replacement_decapitalize_after_edit_secondary_key_enabled {
        let normalized_secondary_binding = normalize_shortcut_binding(
            &settings.text_replacement_decapitalize_after_edit_secondary_key,
        );

        if !normalized_secondary_binding.is_empty()
            && normalized_secondary_binding != normalized_primary_binding
        {
            bindings.push(ShortcutBinding {
                id: DECAPITALIZE_MONITOR_SHORTCUT_ID_SECONDARY.to_string(),
                name: "Text Replacement Decapitalize Monitor (Secondary)".to_string(),
                description:
                    "Optional second passive monitor key for decapitalizing the next chunk"
                        .to_string(),
                default_binding: normalized_secondary_binding.clone(),
                current_binding: normalized_secondary_binding,
            });
        }
    }

    bindings
}

/// Consult the running engine, not the saved next-start choice. This keeps
/// bindings coherent while a backend change is waiting for a restart.
pub(crate) fn shortcuts_disabled(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    { active_shortcut_engine(app) == ShortcutEngine::None }
    #[cfg(not(target_os = "linux"))]
    { let _ = app; false }
}

fn sync_decapitalize_monitor_shortcut(
    app: &AppHandle,
    settings: &settings::AppSettings,
) -> Result<(), String> {
    if let Some(rdev_set) = app.try_state::<RdevShortcutsSet>() {
        let mut rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        for monitor_id in [
            DECAPITALIZE_MONITOR_SHORTCUT_ID_PRIMARY,
            DECAPITALIZE_MONITOR_SHORTCUT_ID_SECONDARY,
        ] {
            if rdev_shortcuts.contains(monitor_id) {
                unregister_shortcut_via_rdev(app, monitor_id, &mut rdev_shortcuts)?;
            }
        }
    }

    if shortcuts_disabled(app) { return Ok(()); }

    let monitor_bindings = build_decapitalize_monitor_bindings(settings);
    if monitor_bindings.is_empty() {
        return Ok(());
    }

    // The monitor key must be passive, so it is always registered via rdev.
    start_rdev_listener(app);
    for binding in monitor_bindings {
        register_shortcut_via_rdev(app, binding)?;
    }

    Ok(())
}

/// Whether a binding should be active based on feature toggle settings.
pub(crate) fn is_binding_enabled_for_settings(settings: &settings::AppSettings, binding_id: &str) -> bool {
    if let Some(preset_id) = binding_id.strip_prefix(settings::SEND_SELECTED_TEXT_BINDING_PREFIX) {
        return settings
            .send_selected_text
            .presets
            .iter()
            .any(|preset| preset.id == preset_id && preset.enabled);
    }
    match binding_id {
        "send_to_extension" => settings.send_to_extension_enabled,
        "send_to_extension_with_selection" => settings.send_to_extension_with_selection_enabled,
        "send_screenshot_to_extension" => settings.send_screenshot_to_extension_enabled,
        "annotate_screenshot" => settings.annotate_screenshot_enabled,
        "voice_command" => settings.voice_command_enabled,
        settings::NOTE_RECORD_BINDING_ID => settings::notes_enabled(settings),
        "read_clipboard" | "read_selection_tts" => settings.tts.enabled,
        "read_selection_direct_tts" => cfg!(target_os = "windows") && settings.tts.enabled,
        settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID => {
            settings.tts.enabled
                && settings.tts.interactive_history_enabled
                && settings.tts.play_history_when_overlay_closed
        }
        _ => true,
    }
}

/// Best-effort check whether a binding is currently registered.
fn is_binding_currently_registered(app: &AppHandle, binding: &ShortcutBinding) -> bool {
    if shortcuts_disabled(app) { return false; }
    if let Some(rdev_set) = app.try_state::<RdevShortcutsSet>() {
        let rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        if rdev_shortcuts.contains(&binding.id) {
            return true;
        }
    }

    #[cfg(target_os = "windows")]
    if crate::media_key_shortcuts::is_registered(app, &binding.id) {
        return true;
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    if shortcut_handy_keys::is_registered(app, &binding.id) {
        return true;
    }

    if binding.current_binding.trim().is_empty() {
        return false;
    }

    let normalized_tauri =
        crate::media_key_shortcuts::normalize_shortcut_for_tauri(&binding.current_binding);
    match normalized_tauri.parse::<Shortcut>() {
        Ok(shortcut) => app.global_shortcut().is_registered(shortcut),
        Err(_) => false,
    }
}

/// Synchronize the physical registration lifecycle for feature-gated shortcuts.
fn sync_feature_shortcut_registration(
    app: &AppHandle,
    settings: &settings::AppSettings,
    binding_id: &str,
    enabled: bool,
) -> Result<(), String> {
    let Some(binding) = settings.bindings.get(binding_id).cloned() else {
        return Ok(());
    };

    if enabled {
        if binding.current_binding.trim().is_empty() {
            return Ok(());
        }
        validate_assignment(settings, binding_id)?;
        if !is_binding_currently_registered(app, &binding) {
            if let Some(other) =
                find_conflicting_binding(settings, binding_id, &binding.current_binding, true)
            {
                return Err(shortcut_conflict_error(&binding.current_binding, other));
            }
            register_shortcut(app, binding)?;
        }
        return Ok(());
    }

    if is_binding_currently_registered(app, &binding) {
        unregister_shortcut(app, binding)?;
    }

    Ok(())
}

pub fn commit_tts_settings(
    app: &AppHandle,
    before: &settings::AppSettings,
    tts: &settings::TtsSettings,
) -> Result<(), String> {
    let id = settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID;
    let mut next = before.clone();
    next.tts = tts.clone();
    let hotkey = tts.play_pause_hotkey.trim();
    if is_binding_enabled_for_settings(&next, id) && hotkey.is_empty() {
        return Err("Set a Play / Pause key before enabling the Interactive History fallback".into());
    }
    next.bindings.get_mut(id).ok_or("TTS Play history fallback shortcut is unavailable")?
        .current_binding = hotkey.to_owned();
    commit_bindings(app, before, next, id)
}

pub fn init_shortcuts(app: &AppHandle) {
    let default_bindings = settings::get_default_settings().bindings;
    let user_settings = settings::load_or_create_app_settings(app);
    let speech_only = crate::webview_mode::webviews_disabled();
    if shortcuts_disabled(app) {
        info!("Built-in global shortcuts disabled; use tray controls or CLI commands");
        return;
    }
    if speech_only {
        info!(
            "Speech-only runtime: registering only Transcribe, profile transcription, and dynamic Cancel shortcuts"
        );
    }

    // On Windows, only start rdev listener if rdev engine is selected
    // This avoids the overhead of processing every keystroke when using Tauri engine
    #[cfg(target_os = "windows")]
    {
        // Store the active engine at startup (this won't change until restart)
        if let Some(active_engine_state) = app.try_state::<ActiveShortcutEngine>() {
            if let Ok(mut engine) = active_engine_state.lock() {
                *engine = if user_settings.shortcut_engine == ShortcutEngine::None {
                    ShortcutEngine::Tauri
                } else { user_settings.shortcut_engine };
            }
        }

        // Always install the event bridge once so feature-specific rdev registrations can work
        // even when the main shortcut engine is Tauri.
        setup_rdev_shortcut_handler(app);

        let mut effective_engine = active_shortcut_engine(app);

        match user_settings.shortcut_engine {
            ShortcutEngine::Rdev => {
                start_rdev_listener(app);
                info!("Using rdev shortcut engine (processes all keystrokes)");
            }
            ShortcutEngine::HandyKeys => {
                if let Err(err) = shortcut_handy_keys::initialize(app) {
                    error!("Failed to initialize HandyKeys backend: {}", err);
                    warn!("Falling back to Tauri shortcut engine");

                    let mut repaired_settings = user_settings.clone();
                    repaired_settings.shortcut_engine = ShortcutEngine::Tauri;
                    settings::write_settings(app, repaired_settings);

                    effective_engine = ShortcutEngine::Tauri;
                    if let Some(active_engine_state) = app.try_state::<ActiveShortcutEngine>() {
                        if let Ok(mut engine) = active_engine_state.lock() {
                            *engine = ShortcutEngine::Tauri;
                        }
                    }
                }

                if !speech_only
                    && user_settings.text_replacement_decapitalize_after_edit_key_enabled
                {
                    start_rdev_listener(app);
                    info!(
                        "Using HandyKeys shortcut engine with rdev monitor key for text replacement decapitalize trigger"
                    );
                } else if effective_engine == ShortcutEngine::HandyKeys {
                    info!("Using HandyKeys shortcut engine");
                } else {
                    info!("Using Tauri shortcut engine (high performance, limited key support)");
                }
            }
            ShortcutEngine::Tauri | ShortcutEngine::None => {
                if !speech_only
                    && user_settings.text_replacement_decapitalize_after_edit_key_enabled
                {
                    start_rdev_listener(app);
                    info!(
                        "Using Tauri shortcut engine with rdev monitor key for text replacement decapitalize trigger"
                    );
                } else {
                    info!("Using Tauri shortcut engine (high performance, limited key support)");
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    crate::platform_shortcuts::init_macos_backend(app);

    // Repair legacy duplicates only after a backend confirms which action works.
    // Registration failures unrelated to another working shortcut keep their binding.
    let mut registered = Vec::new();
    let mut failed = Vec::new();
    let mut register = |binding: ShortcutBinding| {
        if secondary(&user_settings, &binding.id) { return; }
        match register_shortcut(app, binding.clone()) {
            Ok(()) => registered.push(binding),
            Err(error) => {
                error!("Failed to register shortcut {} during init: {}", binding.id, error);
                failed.push(binding);
            }
        }
    };

    // Register all default shortcuts, applying user customizations
    for (id, default_binding) in default_bindings {
        if id == "cancel" {
            continue; // Skip cancel shortcut, it will be registered dynamically
        }
        if speech_only && !crate::webview_mode::speech_only_shortcut_allowed(&id) {
            continue;
        }
        let binding = user_settings
            .bindings
            .get(&id)
            .cloned()
            .unwrap_or(default_binding);

        // Skip shortcuts that belong to disabled feature-toggled actions.
        if !is_binding_enabled_for_settings(&user_settings, &id) {
            continue;
        }

        // Skip empty bindings (intentionally unbound shortcuts like voice_command, cycle_profile)
        if !binding.current_binding.is_empty() {
            register(binding);
        }
    }

    // Register transcription profile shortcuts
    for profile in &user_settings.transcription_profiles {
        let binding_id = format!("transcribe_{}", profile.id);
        if let Some(binding) = user_settings.bindings.get(&binding_id) {
            // Only register if the binding has a key assigned
            if !binding.current_binding.is_empty() {
                register(binding.clone());
            }
        }
    }

    if !speech_only {
        for preset in &user_settings.send_selected_text.presets {
            if !preset.enabled {
                continue;
            }
            let binding_id = settings::send_selected_text_binding_id(&preset.id);
            if let Some(binding) = user_settings.bindings.get(&binding_id) {
                if !binding.current_binding.is_empty() {
                    register(binding.clone());
                }
            }
        }
    }

    drop(register);
    if let Err(error) = migrate_failed_shortcut_duplicates(app, &failed, &registered) {
        error!("Could not save duplicate shortcut repair: {}", error);
    }

    if !speech_only {
        if let Err(err) = sync_decapitalize_monitor_shortcut(app, &user_settings) {
            warn!(
                "Failed to sync text replacement decapitalize monitor shortcut during init: {}",
                err
            );
        }
    }
}

/// Clear only failed registrations whose physical key is owned by a working action.
/// Empty bindings make this repair idempotent without a settings-version flag.
fn clear_failed_shortcut_duplicates(
    settings: &mut settings::AppSettings,
    failed: &[ShortcutBinding],
    registered: &[ShortcutBinding],
) -> Vec<(ShortcutBinding, String)> {
    let mut cleared = Vec::new();
    for binding in failed {
        if partner(settings, &binding.id).is_some() { continue; }
        let Some(other) = registered.iter().find(|other| {
            other.id != binding.id
                && shortcuts_overlap(&binding.current_binding, &other.current_binding)
        }) else { continue; };
        let Some(current) = settings.bindings.get_mut(&binding.id) else { continue; };
        // Do not overwrite a shortcut edited since registration started.
        if current.current_binding != binding.current_binding || current.current_binding.is_empty() {
            continue;
        }
        current.current_binding.clear();
        cleared.push((binding.clone(), other.name.clone()));
    }
    cleared
}

fn migrate_failed_shortcut_duplicates(
    app: &AppHandle,
    failed: &[ShortcutBinding],
    registered: &[ShortcutBinding],
) -> Result<(), String> {
    if failed.is_empty() { return Ok(()); }
    let _guard = settings::lock_settings_mutation("repairing duplicate shortcuts")?;
    let mut settings = get_settings(app);
    let cleared = clear_failed_shortcut_duplicates(&mut settings, failed, registered);
    if cleared.is_empty() { return Ok(()); }
    settings::write_settings_checked(app, settings)?;
    let _ = app.emit("settings-changed", serde_json::json!({ "setting": "bindings" }));
    for (binding, kept_name) in cleared {
        crate::notices::raise(app, &format!("shortcut-migration:{}", binding.id), None,
            "warning", "An inactive duplicate shortcut was removed",
            Some("notices.duplicateShortcutRemoved"),
            Some(format!("{}: {} → {}", binding.current_binding, binding.name, kept_name)),
            Some("general"));
    }
    Ok(())
}

/// Start the rdev key listener
fn start_rdev_listener(app: &AppHandle) {
    if let Some(key_listener_state) = app.try_state::<KeyListenerState>() {
        let manager = key_listener_state.manager.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = manager.start().await {
                error!("Failed to start rdev key listener: {}", e);
            }
        });
    } else {
        error!("KeyListenerState not found - rdev shortcuts won't work");
    }
}

/// Set up handler for rdev-shortcut events (handles shortcuts that tauri doesn't support)
fn setup_rdev_shortcut_handler(app: &AppHandle) {
    let app_handle = app.clone();
    app.listen("rdev-shortcut", move |event| {
        if let Ok(shortcut_event) = serde_json::from_str::<ShortcutEvent>(event.payload()) {
            handle_rdev_shortcut_event(&app_handle, shortcut_event);
        } else {
            warn!("Failed to parse rdev-shortcut event payload");
        }
    });
}

/// Handle a shortcut event from rdev (mirrors the tauri-plugin-global-shortcut handler logic)
fn handle_rdev_shortcut_event(app: &AppHandle, event: ShortcutEvent) {
    handle_shortcut_event_inner(
        app,
        &event.id,
        &event.binding,
        event.pressed,
        true,
        event.down_only_pulse,
    );
}

pub(crate) fn handle_shortcut_event(
    app: &AppHandle,
    binding_id: &str,
    shortcut_string: &str,
    pressed: bool,
) {
    handle_shortcut_event_inner(app, binding_id, shortcut_string, pressed, true, false);
}

#[cfg(target_os = "windows")]
pub(crate) fn handle_media_key_shortcut_event(
    app: &AppHandle,
    binding_id: &str,
    shortcut_string: &str,
    pressed: bool,
    is_down_only_pulse: bool,
) {
    handle_shortcut_event_inner(
        app,
        binding_id,
        shortcut_string,
        pressed,
        true,
        is_down_only_pulse,
    );
}

/// Linux push-to-talk release handling. X11 key auto-repeat reports a held key
/// as repeated release/press pairs, so a release is applied only after a short
/// grace period and a press arriving within it cancels the release. Without
/// this, holding the key rapidly stops and restarts the recording.
#[cfg(target_os = "linux")]
mod linux_ptt {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    const RELEASE_GRACE: Duration = Duration::from_millis(50);

    static PENDING_RELEASES: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    fn pending() -> std::sync::MutexGuard<'static, HashMap<String, u64>> {
        PENDING_RELEASES
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Forgets every pending release (a cancel ends the recording they belong to).
    pub(super) fn clear() {
        pending().clear();
    }

    /// A press cancels a pending release for the same binding. Returns true
    /// when it did, meaning the press is an auto-repeat to swallow.
    pub(super) fn cancel_pending_release(binding_id: &str) -> bool {
        pending().remove(binding_id).is_some()
    }

    fn insert_release(pending: &mut HashMap<String, u64>, binding_id: &str, generation: u64) -> bool {
        match pending.entry(binding_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(generation);
                true
            }
            std::collections::hash_map::Entry::Occupied(_) => false,
        }
    }

    /// Defers a push-to-talk release. Returns false when one is already
    /// pending, so the caller treats the duplicate as handled.
    pub(super) fn defer_release(
        app: &tauri::AppHandle,
        binding_id: &str,
        shortcut_string: &str,
    ) -> bool {
        let generation = NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // A duplicate must not replace the generation owned by the existing timer.
        if !insert_release(&mut pending(), binding_id, generation) {
            return false;
        }

        let app = app.clone();
        let binding_id = binding_id.to_string();
        let shortcut_string = shortcut_string.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(RELEASE_GRACE);
            let still_pending = {
                let mut pending = pending();
                match pending.get(&binding_id) {
                    Some(current) if *current == generation => {
                        pending.remove(&binding_id);
                        true
                    }
                    _ => false,
                }
            };
            if still_pending {
                super::handle_shortcut_event_inner(
                    &app,
                    &binding_id,
                    &shortcut_string,
                    false,
                    false,
                    false,
                );
            }
        });
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn duplicate_release_keeps_the_generation_that_will_stop_recording() {
            let mut releases = HashMap::new();
            assert!(insert_release(&mut releases, "transcribe", 1));
            assert!(!insert_release(&mut releases, "transcribe", 2));
            assert_eq!(releases.remove("transcribe"), Some(1));
            assert!(insert_release(&mut releases, "transcribe", 3));
        }
    }
}

/// Drops push-to-talk releases still waiting out their grace period.
pub(crate) fn clear_pending_push_to_talk_releases() {
    #[cfg(target_os = "linux")]
    linux_ptt::clear();
}

fn handle_shortcut_event_inner(
    app: &AppHandle,
    binding_id: &str,
    shortcut_string: &str,
    pressed: bool,
    defer_push_to_talk_release: bool,
    is_down_only_pulse: bool,
) {
    #[cfg(not(target_os = "linux"))]
    let _ = defer_push_to_talk_release;

    log::debug!(
        "Shortcut event received: binding='{}', shortcut='{}', pressed={}",
        binding_id,
        shortcut_string,
        pressed
    );

    if crate::webview_mode::webviews_disabled()
        && !crate::webview_mode::speech_only_shortcut_allowed(binding_id)
    {
        log::debug!("Shortcut '{}' ignored in speech-only mode", binding_id);
        return;
    }

    let received_at = std::time::Instant::now();
    let mut settings = get_settings(app);
    let shared = shared_toggle(&settings, binding_id).map(str::to_owned);

    if is_decapitalize_monitor_shortcut_id(binding_id) {
        if pressed && settings.text_replacement_decapitalize_after_edit_key_enabled {
            crate::text_replacement_decapitalize::mark_edit_key_pressed(
                clamp_decapitalize_timeout_ms(settings.text_replacement_decapitalize_timeout_ms),
                should_arm_standard_output_for_decapitalize(app),
            );
        }
        return;
    }

    let action = ACTION_MAP.get(binding_id).or_else(|| {
        if binding_id.starts_with("transcribe_") {
            ACTION_MAP.get("transcribe")
        } else if binding_id.starts_with(settings::SEND_SELECTED_TEXT_BINDING_PREFIX) {
            ACTION_MAP.get("send_selected_text")
        } else {
            None
        }
    });

    let Some(action) = action else {
        warn!(
            "No action defined for shortcut ID '{}'. Binding: '{}'",
            binding_id, shortcut_string
        );
        return;
    };

    if binding_id == "cancel" {
        let audio_manager = app.state::<Arc<AudioRecordingManager>>();
        if pressed && !audio_manager.is_recording() {
            crate::platform_shortcuts::cancel_pending_shared(app);
        } else if pressed {
            action.start(app, binding_id, shortcut_string);
        } else {
            log::debug!(
                "Cancel shortcut '{}' ignored because no recording is active",
                binding_id
            );
        }
        return;
    }

    if !is_binding_enabled_for_settings(&settings, binding_id) {
        log::debug!(
            "Shortcut '{}' ignored because its feature is disabled",
            binding_id
        );
        return;
    }

    // Resolve an application-aware profile so a fresh start's activation mode
    // matches that profile. A running recording keeps its captured mode, and
    // presses that cannot start skip the foreground-app inspection.
    if pressed
        && shared.is_none()
        && crate::platform_shortcuts::is_transcribe_binding(binding_id)
        && crate::platform_shortcuts::press_may_start(app)
    {
        settings = crate::actions::resolve_transcribe_settings(app, binding_id);
    }

    let mut use_push_to_talk = match binding_id {
        "send_to_extension" => settings.send_to_extension_push_to_talk,
        "send_to_extension_with_selection" => {
            settings.send_to_extension_with_selection_push_to_talk
        }
        "ai_replace_selection" => settings.ai_replace_selection_push_to_talk,
        "send_screenshot_to_extension" => settings.send_screenshot_to_extension_push_to_talk,
        "annotate_screenshot" => settings.annotate_screenshot_push_to_talk,
        "voice_command" => settings.voice_command_push_to_talk,
        "transcribe" => {
            if settings.active_profile_id == "default" {
                settings.push_to_talk
            } else {
                settings
                    .transcription_profile(&settings.active_profile_id)
                    .map(|p| p.push_to_talk)
                    .unwrap_or(settings.push_to_talk)
            }
        }
        id if id.starts_with("transcribe_") => settings
            .transcription_profile_by_binding(id)
            .map(|p| p.push_to_talk)
            .unwrap_or(settings.push_to_talk),
        _ => settings.push_to_talk,
    };

    let mut use_auto_shortcut_activation = match binding_id {
        "transcribe" => {
            if settings.active_profile_id == "default" {
                settings.auto_shortcut_activation
            } else {
                settings
                    .transcription_profile(&settings.active_profile_id)
                    .map(|p| p.auto_shortcut_activation)
                    .unwrap_or(false)
            }
        }
        id if id.starts_with("transcribe_") => settings
            .transcription_profile_by_binding(id)
            .map(|p| p.auto_shortcut_activation)
            .unwrap_or(false),
        _ => false,
    };

    // Down-only media buttons (such as Bluetooth headset Play/Pause) never emit
    // a physical key-up, so Push-to-Talk would abort on the synthetic pulse
    // release. Treat non-shared down-only pulses as Toggle so each tap cleanly
    // starts and stops dictation.
    if is_down_only_pulse && shared.is_none() && (use_push_to_talk || use_auto_shortcut_activation)
    {
        log::debug!(
            "Shortcut '{}' received down-only media pulse; using toggle activation",
            binding_id
        );
        use_push_to_talk = false;
        use_auto_shortcut_activation = false;
    }

    let hold_threshold = std::time::Duration::from_millis(settings.shortcut_hold_threshold_ms.into());
    if crate::platform_shortcuts::is_transcribe_binding(binding_id) {
        crate::platform_shortcuts::send_input(app, binding_id, shortcut_string, pressed,
            use_push_to_talk, use_auto_shortcut_activation, hold_threshold,
            shared.map(|toggle| (toggle, &settings, received_at)));
        return;
    }

    if action.is_instant() {
        let should_fire = if action.instant_fire_on_release() {
            !pressed
        } else {
            pressed
        };

        if should_fire {
            action.start(app, binding_id, shortcut_string);
        }
        return;
    }

    enum Dispatch {
        Ignore,
        Start,
        Stop,
    }

    #[cfg(target_os = "linux")]
    if use_push_to_talk && !use_auto_shortcut_activation {
        if pressed {
            if linux_ptt::cancel_pending_release(binding_id) {
                log::debug!(
                    "Push-to-talk press for '{}' cancelled a pending release (key auto-repeat)",
                    binding_id
                );
                return;
            }
        } else if defer_push_to_talk_release {
            let recording_by_press = {
                let toggle_state_manager = app.state::<ManagedToggleState>();
                let states = toggle_state_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                matches!(
                    states.active_presses.get(binding_id),
                    Some(ShortcutPressState::PushToTalk)
                )
            };
            if recording_by_press {
                linux_ptt::defer_release(app, binding_id, shortcut_string);
                return;
            }
        }
    }

    let dispatch = {
        let toggle_state_manager = app.state::<ManagedToggleState>();
        let mut states = match toggle_state_manager.lock() {
            Ok(states) => states,
            Err(poisoned) => {
                warn!(
                    "Toggle state lock poisoned during shortcut '{}'; recovering",
                    binding_id
                );
                poisoned.into_inner()
            }
        };

        if pressed {
            if states.active_presses.contains_key(binding_id) {
                Dispatch::Ignore
            } else if states
                .active_toggles
                .get(binding_id)
                .copied()
                .unwrap_or(false)
            {
                // A recording that outlives its key (ordinary Toggle or an
                // Auto tap) always stops on the next press, even if settings
                // or the active profile changed after it started.
                states.active_toggles.insert(binding_id.to_string(), false);
                states
                    .active_presses
                    .insert(binding_id.to_string(), ShortcutPressState::Stopping);
                Dispatch::Stop
            } else if use_auto_shortcut_activation {
                // Mark the recording active immediately so external toggle
                // controls can stop it during the keydown-to-keyup interval.
                states.active_toggles.insert(binding_id.to_string(), true);
                states.active_presses.insert(
                    binding_id.to_string(),
                    ShortcutPressState::AutoRecording {
                        recording_started_at: None,
                    },
                );
                Dispatch::Start
            } else if use_push_to_talk {
                states
                    .active_presses
                    .insert(binding_id.to_string(), ShortcutPressState::PushToTalk);
                Dispatch::Start
            } else {
                states.active_toggles.insert(binding_id.to_string(), true);
                states
                    .active_presses
                    .insert(binding_id.to_string(), ShortcutPressState::Toggle);
                Dispatch::Start
            }
        } else {
            match states.active_presses.remove(binding_id) {
                Some(ShortcutPressState::AutoRecording {
                    recording_started_at,
                }) => {
                    // Cold model/audio initialization can block this shortcut
                    // engine from receiving keyup. Do not count that delay as
                    // physical hold time or a quick tap can stop immediately.
                    let held = recording_started_at.is_some_and(|started_at| {
                        started_at.elapsed() >= hold_threshold
                    });
                    states
                        .active_toggles
                        .insert(binding_id.to_string(), !held);
                    if held {
                        Dispatch::Stop
                    } else {
                        Dispatch::Ignore
                    }
                }
                Some(ShortcutPressState::PushToTalk) => Dispatch::Stop,
                Some(ShortcutPressState::Toggle | ShortcutPressState::Stopping) | None => {
                    Dispatch::Ignore
                }
            }
        }
    };

    match dispatch {
        Dispatch::Start => {
            action.start(app, binding_id, shortcut_string);

            // Start the Auto hold timer only once recording startup has
            // returned. If keyup was handled concurrently during startup, its
            // state is already gone and the gesture remains a tap.
            let toggle_state_manager = app.state::<ManagedToggleState>();
            let mut states = match toggle_state_manager.lock() {
                Ok(states) => states,
                Err(poisoned) => {
                    warn!(
                        "Toggle state lock poisoned after starting shortcut '{}'; recovering",
                        binding_id
                    );
                    poisoned.into_inner()
                }
            };
            if let Some(ShortcutPressState::AutoRecording {
                recording_started_at,
            }) = states.active_presses.get_mut(binding_id)
            {
                if recording_started_at.is_none() {
                    *recording_started_at = Some(std::time::Instant::now());
                }
            }
        }
        Dispatch::Stop => action.stop(app, binding_id, shortcut_string),
        Dispatch::Ignore => {}
    }
}

#[derive(Serialize, Type)]
pub struct BindingResponse {
    success: bool,
    binding: Option<ShortcutBinding>,
    error: Option<String>,
}

#[derive(Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DecapitalizeOverlayStateResponse {
    decapitalize_eligible: bool,
    decapitalize_armed: bool,
}

#[tauri::command]
#[specta::specta]
pub fn change_binding(
    app: AppHandle,
    id: String,
    binding: String,
) -> Result<BindingResponse, String> {
    let _settings_guard = settings::lock_settings_mutation("updating a global shortcut binding")?;
    let mut settings = settings::get_settings(&app);

    // Get the binding to modify - unified error handling via Err
    let binding_to_modify = settings
        .bindings
        .get(&id)
        .cloned()
        .ok_or_else(|| format!("Binding with id '{}' not found", id))?;

    validate_shortcut_string(&app, &binding)?;
    let mut updated_binding = binding_to_modify;
    updated_binding.current_binding = binding;
    let before = settings.clone();
    if id == settings::PREVIEW_DELETE_LAST_WORD_BINDING_ID {
        settings.soniox_live_preview_delete_last_word_hotkey = updated_binding.current_binding.clone();
    }
    settings.bindings.insert(id.clone(), updated_binding.clone());
    commit_bindings(&app, &before, settings, &id)?;

    // Return the updated binding
    Ok(BindingResponse {
        success: true,
        binding: Some(updated_binding),
        error: None,
    })
}

#[tauri::command]
#[specta::specta]
pub fn reset_binding(app: AppHandle, id: String) -> Result<BindingResponse, String> {
    let binding = settings::get_stored_binding(&app, &id)?;

    return change_binding(app, id, binding.default_binding);
}

#[tauri::command]
#[specta::specta]
pub fn change_shared_shortcut_show_profile(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("shared shortcut profile indicator")?;
    let mut settings = settings::get_settings(&app);
    settings.shared_shortcut_show_profile = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_allow_shared_profile_shortcuts(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("shared profile shortcuts")?;
    let mut settings = get_settings(&app);
    if !enabled && settings.bindings.keys().any(|id| shared_toggle(&settings, id).is_some()) {
        return Err("shared_shortcut_disable".into());
    }
    settings.allow_shared_profile_shortcuts = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_shortcut_hold_threshold_ms(app: AppHandle, value_ms: u32) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("shortcut hold threshold")?;
    let mut settings = get_settings(&app);
    settings.shortcut_hold_threshold_ms = value_ms;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_ptt_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("profile activation")?;
    let mut settings = settings::get_settings(&app);

    // Update the setting
    settings.push_to_talk = enabled;

    validate_assignment(&settings, "transcribe_default")?;
    settings::write_settings_checked(&app, settings)?;
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({ "setting": "push_to_talk", "value": enabled }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_auto_shortcut_activation_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("profile activation")?;
    let mut settings = settings::get_settings(&app);
    settings.auto_shortcut_activation = enabled;
    validate_assignment(&settings, "transcribe_default")?;
    settings::write_settings_checked(&app, settings)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_preview_output_only_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let default_active = settings.active_profile_id == "default";
    set_default_preview(&mut settings, enabled);
    settings::write_settings_checked(&app, settings)?;
    if default_active && !enabled && crate::managers::preview_output_mode::is_active() {
        crate::managers::preview_output_mode::deactivate_session(&app);
        crate::overlay::end_soniox_live_preview_session();
        crate::overlay::reset_soniox_live_preview(&app);
        crate::overlay::hide_soniox_live_preview_window(&app);
    }
    crate::tray::refresh_tray_menu(&app, None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_audio_feedback_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.audio_feedback = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_result_ready_audio_feedback_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.result_ready_audio_feedback = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_audio_feedback_volume_setting(app: AppHandle, volume: f32) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.audio_feedback_volume = volume;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_sound_theme_setting(app: AppHandle, theme: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match theme.as_str() {
        "marimba" => SoundTheme::Marimba,
        "pop" => SoundTheme::Pop,
        "custom" => SoundTheme::Custom,
        other => {
            warn!("Invalid sound theme '{}', defaulting to marimba", other);
            SoundTheme::Marimba
        }
    };
    settings.sound_theme = parsed;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_translate_to_english_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.translate_to_english = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_selected_language_setting(app: AppHandle, language: String) -> Result<(), String> {
    let guard = settings::lock_settings_mutation("changing transcription language")?;
    let mut settings = settings::get_settings(&app);
    settings.selected_language = language;
    settings::write_settings_checked(&app, settings)?;
    drop(guard);
    crate::tray::refresh_tray_menu(&app, None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_transcription_provider_setting(
    app: AppHandle,
    provider: String,
) -> Result<(), String> {
    let parsed = match provider.as_str() {
        "local" => TranscriptionProvider::Local,
        "remote_openai_compatible" => TranscriptionProvider::RemoteOpenAiCompatible,
        "remote_soniox" => TranscriptionProvider::RemoteSoniox,
        "remote_deepgram" => TranscriptionProvider::RemoteDeepgram,
        other => {
            warn!(
                "Invalid transcription provider '{}', defaulting to local",
                other
            );
            TranscriptionProvider::Local
        }
    };

    let mut settings = settings::get_settings(&app);
    settings.transcription_provider = parsed;
    let model = app.state::<Arc<ModelManager>>().get_model_info(&settings.selected_model);
    let preview_disabled_for = model.filter(|model| {
        disable_preview_for_direct_output(&mut settings, model).is_some()
    });
    settings::write_settings_checked(&app, settings)?;
    if let Some(model) = preview_disabled_for {
        announce_preview_disabled(&app, &model.name);
    }
    crate::tray::refresh_tray_menu(&app, None);

    if parsed == TranscriptionProvider::Local {
        std::thread::spawn(crate::managers::transcription::prewarm_local_transcription_backends);
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_overlay_position_setting(app: AppHandle, position: String) -> Result<(), String> {
    // Older settings windows use "none" to disable the overlay without losing its position.
    if position == "none" {
        return change_recording_overlay_enabled_setting(app, false);
    }
    let mut settings = settings::get_settings(&app);
    match position.as_str() {
        "custom" => {
            if !settings.recording_overlay_has_saved_custom_position {
                return Err("No saved Custom recording overlay position exists".to_string());
            }
            settings.recording_overlay_use_manual_position = true;
        }
        "top" => {
            settings.overlay_position = OverlayPosition::Top;
            settings.recording_overlay_use_manual_position = false;
        }
        "top_left" => {
            settings.overlay_position = OverlayPosition::TopLeft;
            settings.recording_overlay_use_manual_position = false;
        }
        "top_right" => {
            settings.overlay_position = OverlayPosition::TopRight;
            settings.recording_overlay_use_manual_position = false;
        }
        "bottom" => {
            settings.overlay_position = OverlayPosition::Bottom;
            settings.recording_overlay_use_manual_position = false;
        }
        "bottom_left" => {
            settings.overlay_position = OverlayPosition::BottomLeft;
            settings.recording_overlay_use_manual_position = false;
        }
        "bottom_right" => {
            settings.overlay_position = OverlayPosition::BottomRight;
            settings.recording_overlay_use_manual_position = false;
        }
        other => return Err(format!("Invalid overlay position: {other}")),
    }
    settings::write_settings_checked(&app, settings)?;

    // Update overlay position without recreating window
    refresh_recording_overlay_window(&app);
    crate::overlay::emit_recording_overlay_position_settings_changed(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_enabled = enabled;
    settings::write_settings_checked(&app, settings)?;
    crate::overlay::update_recording_overlay_enabled_cache(enabled);

    if !enabled && !crate::webview_mode::webviews_disabled() {
        crate::overlay::hide_recording_overlay_immediately(&app);
    }
    crate::overlay::emit_recording_overlay_position_settings_changed(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_auto_position_allow_reserved_areas_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.auto_position_allow_reserved_areas = enabled;
    settings::write_settings(&app, settings);
    refresh_auto_positioned_windows(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_error_overlay_auto_hide_ms_setting(
    app: AppHandle,
    value_ms: u64,
) -> Result<(), String> {
    let normalized = crate::plus_overlay_state::set_error_overlay_auto_hide_ms(value_ms);
    let mut settings = settings::get_settings(&app);
    settings.error_overlay_auto_hide_ms = normalized;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_error_feedback_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.error_feedback_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn apply_recording_overlay_appearance(
    app: AppHandle,
    appearance: RecordingOverlayAppearanceSettings,
) -> Result<settings::AppSettings, String> {
    if !(172..=420).contains(&appearance.recording_overlay_width_px) {
        return Err("Invalid width_px: expected 172–420".to_string());
    }
    let status_icon_color = appearance.recording_overlay_status_icon_color.trim().to_ascii_lowercase();
    if status_icon_color.len() != 7
        || !status_icon_color.starts_with('#')
        || !status_icon_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid status_icon_color: expected a six-digit hex color".to_string());
    }
    let cancel_icon_color = appearance.recording_overlay_cancel_icon_color.trim().to_ascii_lowercase();
    if cancel_icon_color.len() != 7
        || !cancel_icon_color.starts_with('#')
        || !cancel_icon_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid cancel_icon_color: expected a six-digit hex color".to_string());
    }
    if !(6..=48).contains(&appearance.recording_overlay_decapitalize_indicator_font_size_px) {
        return Err("Invalid decapitalize_indicator_font_size_px: expected 6–48".to_string());
    }
    let decapitalize_indicator_color = appearance.recording_overlay_decapitalize_indicator_color.trim().to_ascii_lowercase();
    if decapitalize_indicator_color.len() != 7
        || !decapitalize_indicator_color.starts_with('#')
        || !decapitalize_indicator_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid decapitalize_indicator_color: expected a six-digit hex color".to_string());
    }
    let surface_base_color = appearance.recording_overlay_surface_base_color.trim().to_ascii_lowercase();
    if surface_base_color.len() != 7
        || !surface_base_color.starts_with('#')
        || !surface_base_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid surface_base_color: expected a six-digit hex color".to_string());
    }
    let body_background_color = appearance.recording_overlay_body_background_color.trim().to_ascii_lowercase();
    if body_background_color.len() != 7
        || !body_background_color.starts_with('#')
        || !body_background_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid body_background_color: expected a six-digit hex color".to_string());
    }
    if !(3..=16).contains(&appearance.recording_overlay_bar_count) {
        return Err("Invalid bar_count: expected 3–16".to_string());
    }
    if !(2..=12).contains(&appearance.recording_overlay_bar_width_px) {
        return Err("Invalid bar_width_px: expected 2–12".to_string());
    }
    let accent_color = appearance.recording_overlay_accent_color.trim().to_ascii_lowercase();
    if accent_color.len() != 7
        || !accent_color.starts_with('#')
        || !accent_color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Invalid accent_color: expected a six-digit hex color".to_string());
    }
    if !(0..=24).contains(&appearance.recording_overlay_audio_reactive_scale_max_percent) {
        return Err("Invalid audio_reactive_scale_max_percent: expected 0–24".to_string());
    }
    if !(0..=100).contains(&appearance.recording_overlay_voice_sensitivity_percent) {
        return Err("Invalid voice_sensitivity_percent: expected 0–100".to_string());
    }
    if !(0..=100).contains(&appearance.recording_overlay_animation_softness_percent) {
        return Err("Invalid animation_softness_percent: expected 0–100".to_string());
    }
    if !(0..=100).contains(&appearance.recording_overlay_depth_parallax_percent) {
        return Err("Invalid depth_parallax_percent: expected 0–100".to_string());
    }
    if !(20..=100).contains(&appearance.recording_overlay_opacity_percent) {
        return Err("Invalid opacity_percent: expected 20–100".to_string());
    }
    if !(20..=100).contains(&appearance.recording_overlay_silence_opacity_percent) {
        return Err("Invalid silence_opacity_percent: expected 20–100".to_string());
    }
    if appearance.recording_overlay_decapitalize_indicator_custom_text.chars().count()
        > RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_TEXT_CHARS
        || appearance.recording_overlay_decapitalize_indicator_custom_text.contains(['\r', '\n'])
    {
        return Err("Indicator text must be a single line of at most 24 characters".to_string());
    }
    if !RECORDING_OVERLAY_SYSTEM_FONT_FAMILIES.contains(
        &appearance.recording_overlay_decapitalize_indicator_font_family.as_str(),
    ) {
        return Err("Unsupported indicator font family".to_string());
    }
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_theme = appearance.recording_overlay_theme;
    settings.recording_overlay_show_cancel_button = appearance.recording_overlay_show_cancel_button;
    settings.recording_overlay_width_px = appearance.recording_overlay_width_px;
    settings.recording_overlay_status_icon_color = status_icon_color;
    settings.recording_overlay_cancel_icon_color = cancel_icon_color;
    settings.recording_overlay_decapitalize_indicator_mode = appearance.recording_overlay_decapitalize_indicator_mode;
    settings.recording_overlay_decapitalize_indicator_custom_text = appearance.recording_overlay_decapitalize_indicator_custom_text;
    settings.recording_overlay_decapitalize_indicator_font_family = appearance.recording_overlay_decapitalize_indicator_font_family;
    settings.recording_overlay_decapitalize_indicator_font_size_px = appearance.recording_overlay_decapitalize_indicator_font_size_px;
    settings.recording_overlay_decapitalize_indicator_color = decapitalize_indicator_color;
    settings.recording_overlay_background_mode = appearance.recording_overlay_background_mode;
    settings.recording_overlay_material_mode = appearance.recording_overlay_material_mode;
    settings.recording_overlay_centerpiece_mode = appearance.recording_overlay_centerpiece_mode;
    settings.recording_overlay_animated_border_mode = appearance.recording_overlay_animated_border_mode;
    settings.recording_overlay_surface_base_color = surface_base_color;
    settings.recording_overlay_body_background_color = body_background_color;
    settings.recording_overlay_show_status_icon = appearance.recording_overlay_show_status_icon;
    settings.recording_overlay_status_icon_style = appearance.recording_overlay_status_icon_style;
    settings.recording_overlay_cancel_button_invisible =
        appearance.recording_overlay_cancel_button_invisible;
    settings.recording_overlay_bar_count = appearance.recording_overlay_bar_count;
    settings.recording_overlay_bar_width_px = appearance.recording_overlay_bar_width_px;
    settings.recording_overlay_bar_style = appearance.recording_overlay_bar_style;
    settings.recording_overlay_accent_color = accent_color;
    settings.recording_overlay_show_drag_grip = appearance.recording_overlay_show_drag_grip;
    settings.recording_overlay_audio_reactive_scale = appearance.recording_overlay_audio_reactive_scale;
    settings.recording_overlay_audio_reactive_scale_max_percent = appearance.recording_overlay_audio_reactive_scale_max_percent;
    settings.recording_overlay_voice_sensitivity_percent = appearance.recording_overlay_voice_sensitivity_percent;
    settings.recording_overlay_animation_softness_percent = appearance.recording_overlay_animation_softness_percent;
    settings.recording_overlay_depth_parallax_percent = appearance.recording_overlay_depth_parallax_percent;
    settings.recording_overlay_opacity_percent = appearance.recording_overlay_opacity_percent;
    settings.recording_overlay_silence_fade = appearance.recording_overlay_silence_fade;
    settings.recording_overlay_silence_opacity_percent = appearance.recording_overlay_silence_opacity_percent;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(settings::get_settings(&app))
}

const RECORDING_OVERLAY_USER_PRESET_MAX_COUNT: usize = 48;
const RECORDING_OVERLAY_USER_PRESET_MAX_NAME_CHARS: usize = 40;

/// Saves `appearance` under `name`. A preset with the same name, ignoring case,
/// is updated in place and keeps its id.
fn upsert_recording_overlay_user_preset(
    presets: &mut Vec<RecordingOverlayUserPreset>,
    name: &str,
    appearance: RecordingOverlayAppearanceSettings,
    now_ms: i64,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a preset name".to_string());
    }
    if name.chars().count() > RECORDING_OVERLAY_USER_PRESET_MAX_NAME_CHARS
        || name.contains(['\r', '\n'])
    {
        return Err(format!(
            "Preset name must be a single line of at most {RECORDING_OVERLAY_USER_PRESET_MAX_NAME_CHARS} characters"
        ));
    }
    let key = name.to_lowercase();
    if let Some(existing) = presets
        .iter_mut()
        .find(|preset| preset.name.to_lowercase() == key)
    {
        existing.name = name.to_string();
        existing.appearance = appearance;
        return Ok(());
    }
    if presets.len() >= RECORDING_OVERLAY_USER_PRESET_MAX_COUNT {
        return Err(format!(
            "You can save up to {RECORDING_OVERLAY_USER_PRESET_MAX_COUNT} presets; delete one first"
        ));
    }
    let mut id = format!("user-{now_ms}");
    let mut suffix = 1;
    while presets.iter().any(|preset| preset.id == id) {
        id = format!("user-{now_ms}-{suffix}");
        suffix += 1;
    }
    presets.push(RecordingOverlayUserPreset {
        id,
        name: name.to_string(),
        appearance,
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn save_recording_overlay_user_preset(
    app: AppHandle,
    name: String,
) -> Result<settings::AppSettings, String> {
    let mut settings = settings::get_settings(&app);
    let appearance = RecordingOverlayAppearanceSettings::from_settings(&settings);
    upsert_recording_overlay_user_preset(
        &mut settings.recording_overlay_user_presets,
        &name,
        appearance,
        chrono::Utc::now().timestamp_millis(),
    )?;
    settings::write_settings_checked(&app, settings)?;
    Ok(settings::get_settings(&app))
}

#[tauri::command]
#[specta::specta]
pub fn delete_recording_overlay_user_preset(
    app: AppHandle,
    id: String,
) -> Result<settings::AppSettings, String> {
    let mut settings = settings::get_settings(&app);
    let count = settings.recording_overlay_user_presets.len();
    settings
        .recording_overlay_user_presets
        .retain(|preset| preset.id != id);
    if settings.recording_overlay_user_presets.len() == count {
        return Err("Preset not found".to_string());
    }
    settings::write_settings_checked(&app, settings)?;
    Ok(settings::get_settings(&app))
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_custom_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_custom_enabled = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_show_drag_grip_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_show_drag_grip = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_entrance_animation_setting(
    app: AppHandle,
    animation: String,
) -> Result<(), String> {
    use settings::RecordingOverlayEntranceAnimation as Entrance;
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_entrance_animation = match animation.as_str() {
        "none" => Entrance::None,
        "spring" => Entrance::Spring,
        "blur" => Entrance::Blur,
        "rise" => Entrance::Rise,
        "island" => Entrance::Island,
        "jelly" => Entrance::Jelly,
        "portal" => Entrance::Portal,
        other => return Err(format!("Invalid overlay entrance animation: {other}")),
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_exit_animation_setting(
    app: AppHandle,
    animation: String,
) -> Result<(), String> {
    use settings::RecordingOverlayExitAnimation as Exit;
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_exit_animation = match animation.as_str() {
        "none" => Exit::None,
        "shrink" => Exit::Shrink,
        "blur" => Exit::Blur,
        "island" => Exit::Island,
        "drop" => Exit::Drop,
        "portal" => Exit::Portal,
        other => return Err(format!("Invalid overlay exit animation: {other}")),
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_low_memory_overlay_design_setting(
    app: AppHandle,
    design: String,
) -> Result<(), String> {
    let design = settings::LowMemoryOverlayDesign::from_key(&design)
        .ok_or_else(|| format!("Invalid low-memory overlay design: {design}"))?;
    let mut settings = settings::get_settings(&app);
    settings.low_memory_overlay_design = design;
    settings::write_settings_checked(&app, settings)?;
    crate::native_overlay::refresh(&app, true);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_low_memory_overlay_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.low_memory_overlay_enabled = enabled;
    settings::write_settings_checked(&app, settings)?;
    if !enabled && crate::webview_mode::webviews_disabled() {
        crate::native_overlay::hide(&app, true);
    }
    Ok(())
}

/// Async: turning it off may build a WebView, which deadlocks in a sync command.
#[tauri::command]
#[specta::specta]
pub async fn change_low_memory_overlay_in_normal_mode_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.low_memory_overlay_in_normal_mode = enabled;
    settings::write_settings_checked(&app, settings)?;
    crate::native_overlay::apply_normal_mode_setting(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_low_memory_overlay_color_setting(app: AppHandle, color: String) -> Result<(), String> {
    crate::native_overlay::parse_color(&color)?;
    let mut settings = settings::get_settings(&app);
    settings.low_memory_overlay_color = color;
    settings::write_settings_checked(&app, settings)?;
    crate::native_overlay::refresh(&app, true);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_theme_setting(app: AppHandle, theme: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_theme = match theme.as_str() {
        "minimal" => RecordingOverlayTheme::Minimal,
        "glass" => RecordingOverlayTheme::Glass,
        "classic" => RecordingOverlayTheme::Classic,
        other => {
            warn!(
                "Invalid recording overlay theme '{}', defaulting to classic",
                other
            );
            RecordingOverlayTheme::Classic
        }
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_background_mode_setting(
    app: AppHandle,
    mode: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_background_mode = match mode.as_str() {
        "mist" => RecordingOverlayBackgroundMode::Mist,
        "petals_haze" => RecordingOverlayBackgroundMode::PetalsHaze,
        "soft_glow_field" => RecordingOverlayBackgroundMode::SoftGlowField,
        "stardust" => RecordingOverlayBackgroundMode::Stardust,
        "silk_fog" => RecordingOverlayBackgroundMode::SilkFog,
        "firefly_veil" => RecordingOverlayBackgroundMode::FireflyVeil,
        "rose_sparks" => RecordingOverlayBackgroundMode::RoseSparks,
        "horizon_grid" => RecordingOverlayBackgroundMode::HorizonGrid,
        "starfield_warp" => RecordingOverlayBackgroundMode::StarfieldWarp,
        "tunnel_rings" => RecordingOverlayBackgroundMode::TunnelRings,
        "galaxy_spiral" => RecordingOverlayBackgroundMode::GalaxySpiral,
        "dot_swell" => RecordingOverlayBackgroundMode::DotSwell,
        "aurora_curtain" => RecordingOverlayBackgroundMode::AuroraCurtain,
        "neon_rain" => RecordingOverlayBackgroundMode::NeonRain,
        "kintsugi" => RecordingOverlayBackgroundMode::Kintsugi,
        _ => RecordingOverlayBackgroundMode::None,
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_material_mode_setting(
    app: AppHandle,
    mode: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_material_mode = match mode.as_str() {
        "pearl" => RecordingOverlayMaterialMode::Pearl,
        "velvet_neon" => RecordingOverlayMaterialMode::VelvetNeon,
        "frost" => RecordingOverlayMaterialMode::Frost,
        "candy_chrome" => RecordingOverlayMaterialMode::CandyChrome,
        "graphite" => RecordingOverlayMaterialMode::Graphite,
        "obsidian" => RecordingOverlayMaterialMode::Obsidian,
        "gradient_mesh" => RecordingOverlayMaterialMode::GradientMesh,
        "porcelain" => RecordingOverlayMaterialMode::Porcelain,
        "clay" => RecordingOverlayMaterialMode::Clay,
        "keycap" => RecordingOverlayMaterialMode::Keycap,
        "holo_foil" => RecordingOverlayMaterialMode::HoloFoil,
        _ => RecordingOverlayMaterialMode::LiquidGlass,
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_centerpiece_mode_setting(
    app: AppHandle,
    mode: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_centerpiece_mode = match mode.as_str() {
        "halo_core" => RecordingOverlayCenterpieceMode::HaloCore,
        "aurora_ribbon" => RecordingOverlayCenterpieceMode::AuroraRibbon,
        "orbital_beads" => RecordingOverlayCenterpieceMode::OrbitalBeads,
        "bloom_heart" => RecordingOverlayCenterpieceMode::BloomHeart,
        "signal_crown" => RecordingOverlayCenterpieceMode::SignalCrown,
        "gyroscope" => RecordingOverlayCenterpieceMode::Gyroscope,
        "holo_globe" => RecordingOverlayCenterpieceMode::HoloGlobe,
        "ringed_planet" => RecordingOverlayCenterpieceMode::RingedPlanet,
        "plasma_orb" => RecordingOverlayCenterpieceMode::PlasmaOrb,
        "black_hole" => RecordingOverlayCenterpieceMode::BlackHole,
        "jellyfish" => RecordingOverlayCenterpieceMode::Jellyfish,
        _ => RecordingOverlayCenterpieceMode::None,
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_animated_border_mode_setting(
    app: AppHandle,
    mode: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_animated_border_mode = match mode.as_str() {
        "shimmer_edge" => RecordingOverlayAnimatedBorderMode::ShimmerEdge,
        "traveling_highlight" => RecordingOverlayAnimatedBorderMode::TravelingHighlight,
        "breathing_contour" => RecordingOverlayAnimatedBorderMode::BreathingContour,
        "spectrum_edge" => RecordingOverlayAnimatedBorderMode::SpectrumEdge,
        _ => RecordingOverlayAnimatedBorderMode::None,
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_status_icon_style_setting(
    app: AppHandle,
    style: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_status_icon_style = match style.as_str() {
        "capsule" => RecordingOverlayStatusIconStyle::Capsule,
        "bare" => RecordingOverlayStatusIconStyle::Bare,
        "ring" => RecordingOverlayStatusIconStyle::Ring,
        "tile" => RecordingOverlayStatusIconStyle::Tile,
        "dot" => RecordingOverlayStatusIconStyle::Dot,
        "orb" => RecordingOverlayStatusIconStyle::Orb,
        "coin" => RecordingOverlayStatusIconStyle::Coin,
        _ => RecordingOverlayStatusIconStyle::Auto,
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_show_status_icon_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_show_status_icon = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_show_cancel_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_show_cancel_button = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_cancel_button_invisible_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_cancel_button_invisible = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_bar_count_setting(app: AppHandle, count: u8) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_bar_count = clamp_recording_overlay_bar_count(count);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_width_setting(app: AppHandle, width_px: u16) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_width_px = clamp_recording_overlay_width_px(width_px);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_bar_width_setting(
    app: AppHandle,
    width_px: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_bar_width_px = clamp_recording_overlay_bar_width_px(width_px);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_bar_style_setting(
    app: AppHandle,
    style: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_bar_style = match style.as_str() {
        "aurora" => RecordingOverlayBarStyle::Aurora,
        "bloom_bounce" => RecordingOverlayBarStyle::BloomBounce,
        "capsule" => RecordingOverlayBarStyle::Capsule,
        "comet" => RecordingOverlayBarStyle::Comet,
        "constellation" => RecordingOverlayBarStyle::Constellation,
        "crown" => RecordingOverlayBarStyle::Crown,
        "daisy" => RecordingOverlayBarStyle::Daisy,
        "ember" => RecordingOverlayBarStyle::Ember,
        "fireflies" => RecordingOverlayBarStyle::Fireflies,
        "garden_sway" => RecordingOverlayBarStyle::GardenSway,
        "glow" => RecordingOverlayBarStyle::Glow,
        "hologram" => RecordingOverlayBarStyle::Hologram,
        "helix" => RecordingOverlayBarStyle::Helix,
        "lotus" => RecordingOverlayBarStyle::Lotus,
        "matrix" => RecordingOverlayBarStyle::Matrix,
        "morse" => RecordingOverlayBarStyle::Morse,
        "petals" => RecordingOverlayBarStyle::Petals,
        "petal_rain" => RecordingOverlayBarStyle::PetalRain,
        "pulse_rings" => RecordingOverlayBarStyle::PulseRings,
        "radar" => RecordingOverlayBarStyle::Radar,
        "needles" => RecordingOverlayBarStyle::Needles,
        "orbit" => RecordingOverlayBarStyle::Orbit,
        "prism" => RecordingOverlayBarStyle::Prism,
        "retro" => RecordingOverlayBarStyle::Retro,
        "shards" => RecordingOverlayBarStyle::Shards,
        "skyline" => RecordingOverlayBarStyle::Skyline,
        "solid" => RecordingOverlayBarStyle::Solid,
        "tuner" => RecordingOverlayBarStyle::Tuner,
        "vinyl" => RecordingOverlayBarStyle::Vinyl,
        "wave_line" => RecordingOverlayBarStyle::WaveLine,
        "mirror" => RecordingOverlayBarStyle::Mirror,
        "dot_matrix" => RecordingOverlayBarStyle::DotMatrix,
        "spectrum" => RecordingOverlayBarStyle::Spectrum,
        "liquid" => RecordingOverlayBarStyle::Liquid,
        "pillars" => RecordingOverlayBarStyle::Pillars,
        "orbs" => RecordingOverlayBarStyle::Orbs,
        "cubes" => RecordingOverlayBarStyle::Cubes,
        "ridgeline" => RecordingOverlayBarStyle::Ridgeline,
        "carousel" => RecordingOverlayBarStyle::Carousel,
        "twist_ribbon" => RecordingOverlayBarStyle::TwistRibbon,
        "lightning" => RecordingOverlayBarStyle::Lightning,
        "neon_tube" => RecordingOverlayBarStyle::NeonTube,
        "ink_brush" => RecordingOverlayBarStyle::InkBrush,
        "flame" => RecordingOverlayBarStyle::Flame,
        "vu_meter" => RecordingOverlayBarStyle::VuMeter,
        other => {
            warn!(
                "Invalid recording overlay bar style '{}', defaulting to solid",
                other
            );
            RecordingOverlayBarStyle::Solid
        }
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_accent_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_accent_color = normalize_recording_overlay_color(&color);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_status_icon_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_status_icon_color = normalize_recording_overlay_color_with_fallback(
        &color,
        RECORDING_OVERLAY_STATUS_ICON_DEFAULT_COLOR,
    );
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_cancel_icon_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_cancel_icon_color = normalize_recording_overlay_color_with_fallback(
        &color,
        RECORDING_OVERLAY_CANCEL_ICON_DEFAULT_COLOR,
    );
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_surface_base_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_surface_base_color = normalize_recording_overlay_color(&color);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_body_background_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_body_background_color = normalize_recording_overlay_color(&color);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_decapitalize_indicator_mode_setting(
    app: AppHandle,
    mode: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_decapitalize_indicator_mode = match mode.as_str() {
        "text" => RecordingOverlayDecapitalizeIndicatorMode::Text,
        "custom" => RecordingOverlayDecapitalizeIndicatorMode::Custom,
        "hidden" => RecordingOverlayDecapitalizeIndicatorMode::Hidden,
        other => {
            warn!(
                "Invalid recording overlay decapitalize indicator mode '{}', defaulting to text",
                other
            );
            RecordingOverlayDecapitalizeIndicatorMode::Text
        }
    };
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_decapitalize_indicator_custom_text_setting(
    app: AppHandle,
    text: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_decapitalize_indicator_custom_text =
        sanitize_recording_overlay_indicator_text(&text);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_decapitalize_indicator_font_family_setting(
    app: AppHandle,
    font_family: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_decapitalize_indicator_font_family =
        normalize_recording_overlay_font_family(&font_family);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_decapitalize_indicator_font_size_setting(
    app: AppHandle,
    size_px: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_decapitalize_indicator_font_size_px =
        clamp_recording_overlay_decapitalize_indicator_font_size_px(size_px);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_decapitalize_indicator_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_decapitalize_indicator_color =
        normalize_recording_overlay_color_with_fallback(
            &color,
            RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_DEFAULT_COLOR,
        );
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_audio_reactive_scale_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_audio_reactive_scale = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_audio_reactive_scale_max_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_audio_reactive_scale_max_percent =
        clamp_recording_overlay_audio_reactive_scale_max_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_voice_sensitivity_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_voice_sensitivity_percent =
        clamp_recording_overlay_voice_sensitivity_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_animation_softness_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_animation_softness_percent =
        clamp_recording_overlay_animation_softness_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_depth_parallax_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_depth_parallax_percent =
        clamp_recording_overlay_depth_parallax_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_opacity_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_opacity_percent = clamp_recording_overlay_opacity_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_silence_fade_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_silence_fade = enabled;
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_silence_opacity_percent_setting(
    app: AppHandle,
    value: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_silence_opacity_percent =
        clamp_recording_overlay_silence_opacity_percent(value);
    settings::write_settings_checked(&app, settings)?;
    refresh_recording_overlay_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_enabled = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_native_streaming_live_output_model_setting(
    app: AppHandle,
    model_id: String,
    enabled: bool,
) -> Result<bool, String> {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err("A model ID is required for native streaming live output".to_string());
    }

    let mut settings = settings::get_settings(&app);
    let preview_was_disabled = set_native_live_output(&mut settings, model_id, enabled);
    settings::write_settings_checked(&app, settings)?;
    if preview_was_disabled {
        refresh_soniox_live_preview_window(&app);
    }
    crate::tray::refresh_tray_menu(&app, None);
    Ok(preview_was_disabled)
}

fn set_native_live_output(settings: &mut settings::AppSettings, model_id: &str, enabled: bool) -> bool {
    let mut preview_was_disabled = false;

    // Direct final-chunk insertion and Output to Preview are mutually
    // exclusive for the active model. Disable the active profile's preview
    // route atomically with enabling direct output so the UI and runtime agree.
    if enabled && active_local_output_model(settings) == Some(model_id) {
        preview_was_disabled = disable_active_profile_preview(settings).is_some();
    }
    settings
        .native_streaming_live_output_models
        .retain(|configured_model_id| configured_model_id != model_id);
    if enabled {
        settings
            .native_streaming_live_output_models
            .push(model_id.to_string());
    }
    preview_was_disabled
}

#[tauri::command]
#[specta::specta]
pub fn change_native_streaming_show_interim_longer_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.native_streaming_show_interim_longer = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_native_streaming_latency_preset_setting(
    app: AppHandle,
    model_id: String,
    preset: NativeStreamingLatencyPreset,
) -> Result<(), String> {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err("A model ID is required for native streaming latency".to_string());
    }

    let model_manager = app.state::<Arc<ModelManager>>();
    let model = model_manager
        .get_model_info(model_id)
        .ok_or_else(|| format!("Unknown model ID: {model_id}"))?;
    if model.native_streaming_latency_kind.is_none() {
        return Err(format!(
            "Model '{model_id}' does not support configurable native streaming latency"
        ));
    }

    let mut settings = settings::get_settings(&app);
    if preset == NativeStreamingLatencyPreset::Accurate {
        settings.native_streaming_latency_presets.remove(model_id);
    } else {
        settings
            .native_streaming_latency_presets
            .insert(model_id.to_string(), preset);
    }
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_local_preview_auto_flush_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.local_preview_auto_flush_enabled = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_local_preview_auto_flush_interval_setting(
    app: AppHandle,
    interval_ms: u64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.local_preview_auto_flush_interval_ms =
        clamp_local_preview_auto_flush_interval_ms(interval_ms);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_local_preview_auto_flush_overlap_setting(
    app: AppHandle,
    overlap_ms: u16,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.local_preview_auto_flush_overlap_ms =
        clamp_local_preview_auto_flush_overlap_ms(overlap_ms);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_sliding_lm_window_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_sliding_lm_window_enabled = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_sliding_lm_window_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_sliding_lm_window_prompt = prompt;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_sliding_lm_window_tail_words_setting(
    app: AppHandle,
    tail_words: u16,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_sliding_lm_window_tail_words =
        clamp_soniox_live_preview_sliding_lm_tail_words(tail_words);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_position_setting(
    app: AppHandle,
    position: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match position.as_str() {
        "top" => SonioxLivePreviewPosition::Top,
        "bottom" => SonioxLivePreviewPosition::Bottom,
        "near_cursor" => SonioxLivePreviewPosition::NearCursor,
        "custom_xy" => SonioxLivePreviewPosition::CustomXY,
        other => {
            warn!(
                "Invalid live preview position '{}', defaulting to bottom",
                other
            );
            SonioxLivePreviewPosition::Bottom
        }
    };
    settings.soniox_live_preview_position = parsed;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_custom_x_setting(
    app: AppHandle,
    x_px: i32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_custom_x_px = clamp_soniox_live_preview_custom_coord_px(x_px);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_custom_y_setting(
    app: AppHandle,
    y_px: i32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_custom_y_px = clamp_soniox_live_preview_custom_coord_px(y_px);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_cursor_offset_setting(
    app: AppHandle,
    distance_px: u16,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_cursor_offset_px =
        clamp_soniox_live_preview_cursor_offset_px(distance_px);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_size_setting(app: AppHandle, size: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match size.as_str() {
        "small" => SonioxLivePreviewSize::Small,
        "medium" => SonioxLivePreviewSize::Medium,
        "large" => SonioxLivePreviewSize::Large,
        "custom" => SonioxLivePreviewSize::Custom,
        other => {
            warn!(
                "Invalid live preview size '{}', defaulting to medium",
                other
            );
            SonioxLivePreviewSize::Medium
        }
    };
    settings.soniox_live_preview_size = parsed;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_custom_width_setting(
    app: AppHandle,
    width_px: u16,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_custom_width_px =
        clamp_soniox_live_preview_custom_width_px(width_px);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_custom_height_setting(
    app: AppHandle,
    height_px: u16,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_custom_height_px =
        clamp_soniox_live_preview_custom_height_px(height_px);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_theme_setting(
    app: AppHandle,
    theme: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match theme.as_str() {
        "main_dark" => SonioxLivePreviewTheme::MainDark,
        "ocean" => SonioxLivePreviewTheme::Ocean,
        "light" => SonioxLivePreviewTheme::Light,
        other => {
            warn!(
                "Invalid live preview theme '{}', defaulting to main_dark",
                other
            );
            SonioxLivePreviewTheme::MainDark
        }
    };
    settings.soniox_live_preview_theme = parsed;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_opacity_setting(
    app: AppHandle,
    opacity_percent: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_opacity_percent =
        clamp_soniox_live_preview_opacity_percent(opacity_percent);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_font_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_font_color =
        normalize_soniox_live_preview_color(&color, SONIOX_LIVE_PREVIEW_DEFAULT_FONT_COLOR);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_interim_font_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_interim_font_color =
        normalize_soniox_live_preview_color(&color, SONIOX_LIVE_PREVIEW_DEFAULT_INTERIM_FONT_COLOR);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_accent_color_setting(
    app: AppHandle,
    color: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_accent_color =
        normalize_soniox_live_preview_color(&color, SONIOX_LIVE_PREVIEW_DEFAULT_ACCENT_COLOR);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_interim_opacity_setting(
    app: AppHandle,
    opacity_percent: u8,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_interim_opacity_percent =
        clamp_soniox_live_preview_interim_opacity_percent(opacity_percent);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_close_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_close_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_clear_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_clear_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_flush_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_flush_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_process_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_process_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_insert_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_insert_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_delete_until_dot_or_comma_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_delete_until_dot_or_comma_hotkey =
        normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_delete_until_dot_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_delete_until_dot_hotkey =
        normalize_soniox_live_preview_hotkey(&hotkey);
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_delete_last_word_hotkey_setting(
    app: AppHandle,
    hotkey: String,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("preview shortcut")?;
    let normalized_hotkey = normalize_soniox_live_preview_hotkey(&hotkey);
    validate_shortcut_string(&app, &normalized_hotkey)?;

    let mut settings = settings::get_settings(&app);
    let binding_id = settings::PREVIEW_DELETE_LAST_WORD_BINDING_ID.to_string();
    let before = settings.clone();
    settings.bindings.insert(binding_id.clone(), settings::build_preview_delete_last_word_binding(normalized_hotkey.clone()));
    settings.soniox_live_preview_delete_last_word_hotkey = normalized_hotkey;
    commit_bindings(&app, &before, settings, &binding_id)?;
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_clear_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_clear_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_flush_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_flush_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_process_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_process_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_insert_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_insert_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_delete_until_dot_or_comma_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_delete_until_dot_or_comma_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_delete_until_dot_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_delete_until_dot_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_delete_last_word_button_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_delete_last_word_button = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_ctrl_backspace_delete_last_word_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_ctrl_backspace_delete_last_word = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_backspace_delete_last_char_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_backspace_delete_last_char = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_preview_show_drag_grip_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_show_drag_grip = enabled;
    settings::write_settings(&app, settings);
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn remember_soniox_live_preview_window_position(
    app: AppHandle,
    x_px: i32,
    y_px: i32,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("saving the live preview position")?;
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_position = SonioxLivePreviewPosition::CustomXY;
    settings.soniox_live_preview_custom_x_px = clamp_soniox_live_preview_custom_coord_px(x_px);
    settings.soniox_live_preview_custom_y_px = clamp_soniox_live_preview_custom_coord_px(y_px);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn remember_soniox_live_preview_window_size(
    app: AppHandle,
    width_px: u16,
    height_px: u16,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("saving the live preview size")?;
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_preview_size = SonioxLivePreviewSize::Custom;
    settings.soniox_live_preview_custom_width_px =
        clamp_soniox_live_preview_custom_width_px(width_px);
    settings.soniox_live_preview_custom_height_px =
        clamp_soniox_live_preview_custom_height_px(height_px);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_debug_mode_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.debug_mode = enabled;
    settings::write_settings(&app, settings);

    // Emit event to notify frontend of debug mode change
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "debug_mode",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_start_hidden_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.start_hidden = enabled;
    settings::write_settings(&app, settings);

    // Notify frontend
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "start_hidden",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_never_launch_webview_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.never_launch_webview = enabled;
    settings::write_settings_checked(&app, settings)?;

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "never_launch_webview",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_unload_webview_on_close_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.unload_webview_on_close = enabled;
    settings::write_settings_checked(&app, settings)?;

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "unload_webview_on_close",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_show_speech_only_mode_in_tray_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.show_speech_only_mode_in_tray = enabled;
    settings::write_settings_checked(&app, settings)?;
    crate::tray::refresh_tray_menu(&app, None);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "show_speech_only_mode_in_tray",
            "value": enabled
        }),
    );

    Ok(())
}

#[cfg(target_os = "windows")]
const ADMIN_AUTOSTART_TASK_NAME: &str = "AIVORelayAutostartAdmin";

// Error codes the settings UI maps to localized messages (AutostartToggle.tsx).
#[cfg(target_os = "windows")]
const ADMIN_AUTOSTART_UAC_DECLINED: &str = "ADMIN_AUTOSTART_UAC_DECLINED";
#[cfg(target_os = "windows")]
const ADMIN_AUTOSTART_TASK_FAILED: &str = "ADMIN_AUTOSTART_TASK_FAILED";
const ADMIN_AUTOSTART_UNAVAILABLE_IN_PACKAGE: &str = "ADMIN_AUTOSTART_UNAVAILABLE_IN_PACKAGE";

#[cfg(target_os = "windows")]
fn current_user_is_administrator_account() -> Result<bool, String> {
    use std::mem::size_of;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetTokenInformation, TokenGroups, PSID,
        SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY,
        WinBuiltinAdministratorsSid,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|error| format!("Failed to inspect the current Windows account: {error}"))?;

    let result = (|| -> Result<bool, String> {
        let mut required_length = 0u32;
        let size_result = unsafe {
            GetTokenInformation(token, TokenGroups, None, 0, &mut required_length)
        };
        if required_length == 0 {
            let detail = size_result
                .err()
                .map(|error| error.to_string())
                .unwrap_or_else(|| "Windows returned an empty token-group buffer".to_string());
            return Err(format!(
                "Failed to inspect the current Windows account groups: {detail}"
            ));
        }

        let word_size = size_of::<usize>();
        let token_word_count = (required_length as usize + word_size - 1) / word_size;
        let mut token_storage = vec![0usize; token_word_count];
        let token_storage_bytes = token_storage.len() * word_size;
        let mut returned_length = required_length;
        unsafe {
            GetTokenInformation(
                token,
                TokenGroups,
                Some(token_storage.as_mut_ptr().cast()),
                token_storage_bytes as u32,
                &mut returned_length,
            )
        }
        .map_err(|error| {
            format!("Failed to read the current Windows account groups: {error}")
        })?;

        let sid_word_count = (SECURITY_MAX_SID_SIZE as usize + word_size - 1) / word_size;
        let mut administrator_sid_storage = vec![0usize; sid_word_count];
        let mut administrator_sid_length = (administrator_sid_storage.len() * word_size) as u32;
        let administrator_sid = PSID(administrator_sid_storage.as_mut_ptr().cast());
        unsafe {
            CreateWellKnownSid(
                WinBuiltinAdministratorsSid,
                None,
                Some(administrator_sid),
                &mut administrator_sid_length,
            )
        }
        .map_err(|error| format!("Failed to create the Windows Administrators SID: {error}"))?;

        let token_groups = unsafe { &*token_storage.as_ptr().cast::<TOKEN_GROUPS>() };
        let groups_start = token_groups.Groups.as_ptr();
        let groups_offset = groups_start as usize - token_storage.as_ptr() as usize;
        let groups_bytes = (token_groups.GroupCount as usize)
            .checked_mul(size_of::<SID_AND_ATTRIBUTES>())
            .and_then(|length| groups_offset.checked_add(length))
            .ok_or_else(|| "Windows returned an invalid token-group count".to_string())?;
        if groups_bytes > returned_length as usize || returned_length as usize > token_storage_bytes {
            return Err("Windows returned malformed token-group data".to_string());
        }

        for index in 0..token_groups.GroupCount as usize {
            let group = unsafe { &*groups_start.add(index) };
            if unsafe { EqualSid(group.Sid, administrator_sid) }.is_ok() {
                // UAC-filtered administrator tokens retain this SID as deny-only,
                // so presence identifies the account without requiring elevation.
                return Ok(true);
            }
        }

        Ok(false)
    })();

    let _ = unsafe { CloseHandle(token) };
    result
}

/// False for Microsoft Store (MSIX) installs; see `distribution::allows_admin_autostart`.
#[tauri::command]
#[specta::specta]
pub fn is_admin_autostart_available() -> bool {
    cfg!(target_os = "windows") && crate::distribution::allows_admin_autostart()
}

#[tauri::command]
#[specta::specta]
pub fn is_current_user_administrator_account() -> Result<bool, String> {
    #[cfg(target_os = "windows")]
    {
        current_user_is_administrator_account()
    }

    #[cfg(not(target_os = "windows"))]
    {
        Ok(false)
    }
}

/// Console helper (schtasks/powershell) without a flashing console window.
#[cfg(target_os = "windows")]
fn hidden_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Win32 ERROR_CANCELLED: the UAC prompt was declined or closed.
#[cfg(target_os = "windows")]
const ERROR_CANCELLED: i32 = 1223;

/// Runs schtasks through the UAC prompt and returns schtasks' exit code, or
/// ERROR_CANCELLED when Windows did not start it elevated.
#[cfg(target_os = "windows")]
fn run_schtasks_elevated(args: &[&str]) -> Result<i32, String> {
    // Start-Process joins ArgumentList without quoting, so quote spaced args.
    let argument_list = args
        .iter()
        .map(|arg| {
            let arg = if arg.contains(' ') {
                format!("\"{arg}\"")
            } else {
                (*arg).to_string()
            };
            format!("'{}'", arg.replace('\'', "''"))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let ps_command = format!(
        "try {{ $p = Start-Process -FilePath 'schtasks' -ArgumentList @({argument_list}) -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode }} catch {{ exit {ERROR_CANCELLED} }}"
    );
    hidden_command("powershell")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &ps_command,
        ])
        .status()
        .map(|status| status.code().unwrap_or(ERROR_CANCELLED))
        .map_err(|error| format!("Failed to request administrator permission: {error}"))
}

#[cfg(target_os = "windows")]
fn admin_autostart_task_exists() -> Result<bool, String> {
    hidden_command("schtasks")
        .args(["/query", "/tn", ADMIN_AUTOSTART_TASK_NAME])
        .output()
        .map(|output| output.status.success())
        .map_err(|error| format!("Failed to query administrator scheduled task: {error}"))
}

#[cfg(target_os = "windows")]
fn admin_autostart_task_xml(exe_str: &str) -> String {
    let exe = exe_str
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    // XML instead of /tr switches: schtasks has no switches for the power or
    // time-limit settings, whose defaults block start on battery and kill the
    // app after 3 days, and the exe path needs no command-line quoting here.
    // Priority 4 = normal (interactive); the default 7 runs the app below normal.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>
"#
    )
}

#[cfg(target_os = "windows")]
fn create_admin_autostart_task(exe_str: &str) -> Result<(), String> {
    let xml_path = std::env::temp_dir().join("aivorelay-autostart-task.xml");
    // schtasks expects UTF-16 for an XML declaring that encoding.
    let mut xml_bytes = vec![0xFF, 0xFE];
    for unit in admin_autostart_task_xml(exe_str).encode_utf16() {
        xml_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(&xml_path, xml_bytes)
        .map_err(|error| format!("Failed to write scheduled task definition: {error}"))?;
    let xml_str = xml_path.to_string_lossy().to_string();

    // First attempt direct execution (succeeds if already running elevated).
    let direct_status = hidden_command("schtasks")
        .args([
            "/create",
            "/tn",
            ADMIN_AUTOSTART_TASK_NAME,
            "/xml",
            &xml_str,
            "/f",
        ])
        .status();

    let success = match direct_status {
        Ok(status) if status.success() => Ok(()),
        // Non-elevated: request the standard one-time Windows UAC prompt.
        _ => match run_schtasks_elevated(&[
            "/create",
            "/tn",
            ADMIN_AUTOSTART_TASK_NAME,
            "/xml",
            &xml_str,
            "/f",
        ]) {
            Ok(0) => Ok(()),
            Ok(ERROR_CANCELLED) => Err(ADMIN_AUTOSTART_UAC_DECLINED.to_string()),
            Ok(_) => Err(ADMIN_AUTOSTART_TASK_FAILED.to_string()),
            Err(error) => Err(error),
        },
    };
    let _ = std::fs::remove_file(&xml_path);

    success?;
    if !admin_autostart_task_exists()? {
        return Err(ADMIN_AUTOSTART_TASK_FAILED.to_string());
    }

    Ok(())
}

#[cfg(target_os = "windows")]
fn delete_admin_autostart_task() -> Result<(), String> {
    if !admin_autostart_task_exists()? {
        return Ok(());
    }

    // First attempt direct deletion (works if elevated)
    let direct_status = hidden_command("schtasks")
        .args(["/delete", "/tn", ADMIN_AUTOSTART_TASK_NAME, "/f"])
        .status();

    if let Ok(status) = direct_status {
        if status.success() {
            return if admin_autostart_task_exists()? {
                Err("Administrator scheduled task still exists after deletion.".to_string())
            } else {
                Ok(())
            };
        }
    }

    // Fall back to elevated schtasks to request UAC once
    match run_schtasks_elevated(&["/delete", "/tn", ADMIN_AUTOSTART_TASK_NAME, "/f"])? {
        ERROR_CANCELLED => Err(ADMIN_AUTOSTART_UAC_DECLINED.to_string()),
        _ if admin_autostart_task_exists()? => {
            Err("Administrator scheduled task was not removed by Windows.".to_string())
        }
        _ => Ok(()),
    }
}

/// Compare the registered task with what `admin_autostart_task_xml` would
/// produce. Older versions registered a broken unquoted path and Windows
/// defaults (no start on battery, 3-day kill, below-normal priority); the exe
/// path also goes stale when the app is reinstalled elsewhere.
/// Returns "ok", "missing", "needsRepair" or "unknown". Read-only, no UAC.
#[cfg(target_os = "windows")]
#[cfg_attr(debug_assertions, allow(dead_code))]
fn admin_autostart_task_health(exe_str: &str) -> &'static str {
    match admin_autostart_task_exists() {
        Ok(true) => {}
        Ok(false) => return "missing",
        Err(_) => return "unknown",
    }

    // PowerShell instead of schtasks /xml: schtasks prints in the OEM code
    // page, which mangles non-ASCII install paths.
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $t=Get-ScheduledTask -TaskName '{}' -ErrorAction Stop; $a=@($t.Actions)[0]; [pscustomobject]@{{exe=$a.Execute; args=$a.Arguments; battery=$t.Settings.DisallowStartIfOnBatteries; limit=$t.Settings.ExecutionTimeLimit; priority=$t.Settings.Priority}} | ConvertTo-Json -Compress",
        ADMIN_AUTOSTART_TASK_NAME.replace('\'', "''")
    );
    let Ok(output) = hidden_command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
    else {
        return "unknown";
    };
    if !output.status.success() {
        return "unknown";
    }
    let Ok(task) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return "unknown";
    };

    let exe_matches = task["exe"]
        .as_str()
        .map(|exe| exe.trim().trim_matches('"').eq_ignore_ascii_case(exe_str))
        .unwrap_or(false);
    let no_args = task["args"].as_str().map_or(true, |args| args.trim().is_empty());
    let battery_ok = task["battery"].as_bool() == Some(false);
    let limit_ok = task["limit"].as_str() == Some("PT0S");
    let priority_ok = task["priority"].as_i64() == Some(4);

    if exe_matches && no_args && battery_ok && limit_ok && priority_ok {
        "ok"
    } else {
        "needsRepair"
    }
}

/// Settings UI check for a broken or outdated administrator autostart task.
#[tauri::command]
#[specta::specta]
pub fn get_admin_autostart_task_health(app: AppHandle) -> Result<String, String> {
    if !settings::get_settings(&app).autostart_as_admin_enabled
        || !crate::distribution::allows_admin_autostart()
    {
        return Ok("ok".to_string());
    }

    // A dev build's exe path never matches the installed one.
    #[cfg(any(debug_assertions, not(target_os = "windows")))]
    {
        Ok("ok".to_string())
    }

    #[cfg(all(not(debug_assertions), target_os = "windows"))]
    {
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to resolve current executable path: {e}"))?;
        Ok(admin_autostart_task_health(&exe_path.to_string_lossy()).to_string())
    }
}

/// Re-register the administrator autostart task; runs only on the user's
/// explicit click because it may show a UAC prompt.
#[tauri::command]
#[specta::specta]
pub fn repair_admin_autostart_task(app: AppHandle) -> Result<(), String> {
    if !settings::get_settings(&app).autostart_as_admin_enabled {
        return Err("Autostart with administrator privileges is not enabled.".to_string());
    }
    if !crate::distribution::allows_admin_autostart() {
        return Err(ADMIN_AUTOSTART_UNAVAILABLE_IN_PACKAGE.to_string());
    }

    #[cfg(debug_assertions)]
    {
        return Err(
            "Autostart as administrator cannot be repaired from a development build. Use an installed release build."
                .to_string(),
        );
    }

    #[cfg(not(target_os = "windows"))]
    {
        return Err(
            "Autostart with administrator privileges is only supported on Windows.".to_string(),
        );
    }

    #[cfg(all(not(debug_assertions), target_os = "windows"))]
    {
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to resolve current executable path: {e}"))?;
        create_admin_autostart_task(&exe_path.to_string_lossy())
    }
}

#[tauri::command]
#[specta::specta]
pub fn change_autostart_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if enabled {
        return Err(
            "Autostart cannot be enabled from a development build. Use an installed release build."
                .to_string(),
        );
    }

    let previous_settings = settings::get_settings(&app);
    if previous_settings.autostart_enabled == enabled {
        return Ok(());
    }

    // Apply OS-level autostart first so UI/store can roll back on failure.
    if enabled {
        crate::autostart::set_enabled(&app, true)
            .map_err(|e| format!("Failed to enable autostart: {e}"))?;
    } else {
        crate::autostart::set_enabled(&app, false)
            .map_err(|e| format!("Failed to disable autostart: {e}"))?;

        #[cfg(target_os = "windows")]
        if let Err(error) = delete_admin_autostart_task() {
            // Restore the previous ordinary-autostart state. In administrator
            // mode the registry entry was intentionally disabled, so there is
            // nothing to restore and the still-existing task remains active.
            if previous_settings.autostart_enabled
                && !previous_settings.autostart_as_admin_enabled
            {
                if let Err(rollback_error) = crate::autostart::set_enabled(&app, true) {
                    return Err(format!(
                        "Failed to delete administrator scheduled task: {error}; also failed to restore standard autostart: {rollback_error}"
                    ));
                }
            }
            return Err(format!(
                "Failed to delete administrator scheduled task: {error}"
            ));
        }
    }

    let mut next_settings = previous_settings.clone();
    next_settings.autostart_enabled = enabled;
    if !enabled {
        next_settings.autostart_as_admin_enabled = false;
    }
    if let Err(save_error) = settings::write_settings_checked(&app, next_settings) {
        let rollback_result: Result<(), String> = if enabled {
            crate::autostart::set_enabled(&app, false)
                .map_err(|error| format!("Failed to restore disabled autostart: {error}"))
        } else {
            #[cfg(target_os = "windows")]
            {
                if previous_settings.autostart_as_admin_enabled {
                    match std::env::current_exe() {
                        Ok(exe_path) => {
                            create_admin_autostart_task(&exe_path.to_string_lossy())
                        }
                        Err(error) => Err(format!(
                            "Failed to resolve executable for autostart rollback: {error}"
                        )),
                    }
                } else if previous_settings.autostart_enabled {
                    crate::autostart::set_enabled(&app, true).map_err(|error| {
                        format!("Failed to restore standard autostart: {error}")
                    })
                } else {
                    Ok(())
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                if previous_settings.autostart_enabled {
                    crate::autostart::set_enabled(&app, true).map_err(|error| {
                        format!("Failed to restore standard autostart: {error}")
                    })
                } else {
                    Ok(())
                }
            }
        };

        return match rollback_result {
            Ok(()) => Err(save_error),
            Err(rollback_error) => Err(format!("{save_error}; {rollback_error}")),
        };
    }

    // Notify frontend
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "autostart_enabled",
            "value": enabled
        }),
    );
    if !enabled {
        let _ = app.emit(
            "settings-changed",
            serde_json::json!({
                "setting": "autostart_as_admin_enabled",
                "value": false
            }),
        );
        crate::refresh_main_window_title(&app);
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_autostart_as_admin_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if enabled {
        return Err(
            "Autostart as administrator cannot be enabled from a development build. Use an installed release build."
                .to_string(),
        );
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, enabled);
        return Err(
            "Autostart with administrator privileges is only supported on Windows.".to_string(),
        );
    }

    #[cfg(target_os = "windows")]
    {
        if enabled && !crate::distribution::allows_admin_autostart() {
            return Err(ADMIN_AUTOSTART_UNAVAILABLE_IN_PACKAGE.to_string());
        }

        if enabled && !current_user_is_administrator_account()? {
            return Err(
                "Autostart with administrator privileges is only available when the current Windows account belongs to the Administrators group."
                    .to_string(),
            );
        }

        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to resolve current executable path: {e}"))?;
        let exe_str = exe_path.to_string_lossy().to_string();
        let previous_settings = settings::get_settings(&app);

        if previous_settings.autostart_as_admin_enabled == enabled {
            return Ok(());
        }

        if enabled {
            create_admin_autostart_task(&exe_str)?;

            // Disable standard registry autostart so the application does not start twice
            if let Err(e) = crate::autostart::set_enabled(&app, false) {
                if let Err(rollback_error) = delete_admin_autostart_task() {
                    return Err(format!(
                        "Failed to disable standard registry autostart: {e}; also failed to remove the administrator task during rollback: {rollback_error}"
                    ));
                }
                return Err(format!("Failed to disable standard registry autostart: {e}"));
            }

            let mut next_settings = previous_settings.clone();
            next_settings.autostart_as_admin_enabled = true;
            next_settings.autostart_enabled = true;
            if let Err(save_error) = settings::write_settings_checked(&app, next_settings) {
                let registry_rollback = if previous_settings.autostart_enabled {
                    crate::autostart::set_enabled(&app, true).map_err(|error| error.to_string())
                } else {
                    Ok(())
                };
                let task_rollback = delete_admin_autostart_task();
                return match (registry_rollback, task_rollback) {
                    (Ok(()), Ok(())) => Err(save_error),
                    (registry_result, task_result) => Err(format!(
                        "{save_error}; autostart rollback was incomplete (registry: {}; task: {})",
                        registry_result
                            .err()
                            .unwrap_or_else(|| "restored".to_string()),
                        task_result.err().unwrap_or_else(|| "removed".to_string())
                    )),
                };
            }
        } else {

            // Transactional rollback sequence:
            // 1. If regular autostart remains enabled, restore registry autostart first
            let restored_registry = if previous_settings.autostart_enabled {
                crate::autostart::set_enabled(&app, true)
                    .map_err(|e| format!("Failed to restore standard registry autostart: {e}"))?;
                true
            } else {
                false
            };

            // 2. Remove the scheduled task
            if let Err(e) = delete_admin_autostart_task() {
                // If scheduled task deletion fails and we re-enabled registry autostart, roll it back
                if restored_registry {
                    if let Err(rollback_error) = crate::autostart::set_enabled(&app, false) {
                        return Err(format!(
                            "Failed to delete administrator scheduled task: {e}; also failed to roll back standard autostart: {rollback_error}"
                        ));
                    }
                }
                return Err(format!("Failed to delete administrator scheduled task: {e}"));
            }

            let mut next_settings = previous_settings.clone();
            next_settings.autostart_as_admin_enabled = false;
            if let Err(save_error) = settings::write_settings_checked(&app, next_settings) {
                let task_rollback = create_admin_autostart_task(&exe_str);
                let registry_rollback = if task_rollback.is_ok() && restored_registry {
                    crate::autostart::set_enabled(&app, false).map_err(|error| error.to_string())
                } else {
                    Ok(())
                };
                return match (task_rollback, registry_rollback) {
                    (Ok(()), Ok(())) => Err(save_error),
                    (task_result, registry_result) => Err(format!(
                        "{save_error}; administrator-autostart rollback was incomplete (task: {}; registry: {})",
                        task_result
                            .err()
                            .unwrap_or_else(|| "restored".to_string()),
                        registry_result
                            .err()
                            .unwrap_or_else(|| "restored".to_string())
                    )),
                };
            }
        }

        let _ = app.emit(
            "settings-changed",
            serde_json::json!({
                "setting": "autostart_as_admin_enabled",
                "value": enabled
            }),
        );
        if enabled {
            let _ = app.emit(
                "settings-changed",
                serde_json::json!({
                    "setting": "autostart_enabled",
                    "value": true
                }),
            );
        }
        crate::refresh_main_window_title(&app);

        return Ok(());
    }
}

#[tauri::command]
#[specta::specta]
pub fn change_hide_admin_in_window_title_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.hide_admin_in_window_title = enabled;
    settings::write_settings_checked(&app, settings)?;
    crate::refresh_main_window_title(&app);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "hide_admin_in_window_title",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_update_checks_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.update_checks_enabled = enabled;
    settings::write_settings(&app, settings);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "update_checks_enabled",
            "value": enabled
        }),
    );

    Ok(())
}

/// False when this build never offers experimental Notes (Microsoft Store or packaged install).
#[tauri::command]
#[specta::specta]
pub fn is_notes_available() -> bool {
    crate::distribution::allows_experimental_notes()
}

#[tauri::command]
#[specta::specta]
pub fn change_beta_notes_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    if enabled && !crate::distribution::allows_experimental_notes() {
        return Err("Notes are not available in this edition.".to_string());
    }
    if !enabled && crate::actions::is_note_recording(&app) {
        crate::actions::cancel_note_recording(&app)?;
    }
    let mut settings = settings::get_settings(&app);
    settings.beta_notes_enabled = enabled;
    sync_feature_shortcut_registration(
        &app,
        &settings,
        settings::NOTE_RECORD_BINDING_ID,
        settings::notes_enabled(&settings),
    )?;
    settings::write_settings(&app, settings);
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "beta_notes_enabled",
            "value": enabled
        }),
    );
    crate::tray::refresh_tray_menu(&app, None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_beta_voice_commands_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.beta_voice_commands_enabled = enabled;

    let forced_voice_command_disable = !enabled && settings.voice_command_enabled;
    if !enabled {
        settings.voice_command_enabled = false;
        // Keep runtime shortcut registration aligned with visibility toggle.
        sync_feature_shortcut_registration(&app, &settings, "voice_command", false)?;
    }

    settings::write_settings(&app, settings);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "beta_voice_commands_enabled",
            "value": enabled
        }),
    );

    if forced_voice_command_disable {
        let _ = app.emit(
            "settings-changed",
            serde_json::json!({
                "setting": "voice_command_enabled",
                "value": false
            }),
        );
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_button_show_aot_toggle_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_button_show_aot_toggle = enabled;
    settings::write_settings(&app, settings);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "voice_button_show_aot_toggle",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_button_single_click_close_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_button_single_click_close = enabled;
    settings::write_settings(&app, settings);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "voice_button_single_click_close",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn update_custom_words(app: AppHandle, words: Vec<String>) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.custom_words = words;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_custom_words_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.custom_words_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_custom_words_ngram_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.custom_words_ngram_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_word_correction_threshold_setting(
    app: AppHandle,
    threshold: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.word_correction_threshold = threshold;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_paste_method_setting(app: AppHandle, method: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match method.as_str() {
        "ctrl_v" => PasteMethod::CtrlV,
        "direct" => PasteMethod::Direct,
        "none" => PasteMethod::None,
        "shift_insert" => PasteMethod::ShiftInsert,
        "ctrl_shift_v" => PasteMethod::CtrlShiftV,
        "external_script" => PasteMethod::ExternalScript,
        other => {
            warn!("Invalid paste method '{}', defaulting to ctrl_v", other);
            PasteMethod::CtrlV
        }
    };
    settings.paste_method = parsed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_available_typing_tools() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        crate::clipboard::get_available_typing_tools()
    }
    #[cfg(not(target_os = "linux"))]
    {
        vec!["auto".to_string()]
    }
}

#[tauri::command]
#[specta::specta]
pub fn change_typing_tool_setting(app: AppHandle, tool: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match tool.as_str() {
        "auto" => TypingTool::Auto,
        "wtype" => TypingTool::Wtype,
        "kwtype" => TypingTool::Kwtype,
        "dotool" => TypingTool::Dotool,
        "ydotool" => TypingTool::Ydotool,
        "xdotool" => TypingTool::Xdotool,
        other => {
            warn!("Invalid typing tool '{}', defaulting to auto", other);
            TypingTool::Auto
        }
    };
    settings.typing_tool = parsed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_external_script_path_setting(
    app: AppHandle,
    path: Option<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.external_script_path = path;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_external_script_capture_stdout_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.external_script_capture_stdout = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_paste_delay_ms_setting(app: AppHandle, delay: u64) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.paste_delay_ms = delay;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_clipboard_handling_setting(app: AppHandle, handling: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match handling.as_str() {
        "keep_transcription" => ClipboardHandling::KeepTranscription,
        "restore_plain_text" => ClipboardHandling::RestorePlainText,
        "dont_modify" => ClipboardHandling::RestorePlainText,
        // Legacy value, superseded by keep_transcription + clipboard_history_allowed.
        "copy_to_clipboard" => ClipboardHandling::KeepTranscription,
        "restore_advanced" => ClipboardHandling::RestoreAdvanced,
        "restore_advanced_owned" => ClipboardHandling::RestoreAdvancedOwned,
        other => {
            warn!(
                "Invalid clipboard handling '{}', defaulting to restore_plain_text",
                other
            );
            ClipboardHandling::RestorePlainText
        }
    };
    settings.clipboard_handling = parsed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_clipboard_history_allowed_setting(
    app: AppHandle,
    allowed: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.clipboard_history_allowed = allowed;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_auto_submit_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.auto_submit = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_transcription_output_settings(
    app: AppHandle,
    profile_id: String,
    mut output: settings::ProfileOutputSettings,
) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing profile output settings")?;
    if let Some(key) = &mut output.before_insert_key {
        *key = key.trim().to_lowercase();
        if !key.is_empty() {
            crate::clipboard::validate_output_key(key)?;
        }
    }
    if let Some(key) = &mut output.cancel_key_after_early_open {
        *key = key.trim().to_lowercase();
        if !key.is_empty() {
            crate::clipboard::validate_output_key(key)?;
        }
    }
    if let Some(key) = &mut output.recording_start_key {
        *key = key.trim().to_lowercase();
        if !key.is_empty() { crate::clipboard::validate_output_key(key)?; }
    }
    for delay in [output.paste_delay_ms, output.before_insert_delay_ms, output.auto_submit_delay_ms,
        output.live_window_resume_delay_ms, output.recording_start_delay_ms]
        .into_iter().flatten()
    {
        if delay > 5000 {
            return Err("Output delays must be between 0 and 5000 milliseconds".into());
        }
    }
    if output.live_window_wait_limit_secs.is_some_and(|secs| secs > 3600) {
        return Err("The window wait limit must be between 0 and 3600 seconds".into());
    }
    let mut settings = settings::get_settings(&app);
    if profile_id == "default" {
        macro_rules! update_default {
            ($($field:ident),+ $(,)?) => { $(
                if let Some(value) = output.$field { settings.$field = value; }
            )+ };
        }
        update_default!(paste_method, clipboard_handling, clipboard_history_allowed,
            convert_lf_to_crlf, paste_delay_ms, auto_submit, auto_submit_key);
        // The fields above live on AppSettings; keep only Default-only values
        // here so no stale copy can diverge from the saved global settings.
        settings.transcription_output_defaults = settings::ProfileOutputSettings {
            copy_on_elevated_window: output.copy_on_elevated_window,
            buffer_live_output_until_stop: output.buffer_live_output_until_stop,
            check_active_window: output.check_active_window,
            live_window_resume_delay_ms: output.live_window_resume_delay_ms,
            live_window_stop_action: output.live_window_stop_action,
            live_window_wait_limit_secs: output.live_window_wait_limit_secs,
            live_window_wait_limit_action: output.live_window_wait_limit_action,
            before_insert_key: output.before_insert_key,
            before_insert_delay_ms: output.before_insert_delay_ms,
            recording_start_key: output.recording_start_key,
            recording_start_delay_ms: output.recording_start_delay_ms,
            auto_submit_delay_ms: output.auto_submit_delay_ms,
            cancel_key_after_early_open: output.cancel_key_after_early_open,
            ..Default::default()
        };
    } else {
        let profile = settings.transcription_profiles.iter_mut()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| format!("Profile with id '{}' not found", profile_id))?;
        profile.output_settings = output;
    }
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_auto_submit_key_setting(app: AppHandle, key: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match key.as_str() {
        "enter" => AutoSubmitKey::Enter,
        "ctrl_enter" => AutoSubmitKey::CtrlEnter,
        "cmd_enter" => AutoSubmitKey::CmdEnter,
        other => {
            warn!("Invalid auto submit key '{}', defaulting to enter", other);
            AutoSubmitKey::Enter
        }
    };
    settings.auto_submit_key = parsed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_convert_lf_to_crlf_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.convert_lf_to_crlf = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_base_url_setting(app: AppHandle, base_url: String) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Remote STT base URL")?;
    let mut settings = settings::get_settings(&app);
    if settings.remote_stt.provider_preset != REMOTE_STT_PRESET_CUSTOM {
        return Err("Only the Custom Remote STT provider allows editing the base URL.".to_string());
    }

    let mut candidate = settings.remote_stt.clone();
    candidate.base_url = base_url;
    let normalized = validate_remote_stt_base_url(&candidate, None)?;

    settings.remote_stt.base_url = normalized;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_provider_preset_setting(
    app: AppHandle,
    preset: String,
) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Remote STT provider")?;
    let mut settings = settings::get_settings(&app);

    if preset != "custom" && remote_stt_base_url_for_preset(&preset).is_none() {
        return Err(format!("Unknown Remote STT provider preset '{}'.", preset));
    }

    settings.remote_stt.provider_preset = preset.clone();

    if let Some(base_url) = remote_stt_base_url_for_preset(&preset) {
        settings.remote_stt.allow_insecure_http = false;
        if let Some(default_model) = remote_stt_default_model_for_preset(&preset) {
            settings.remote_stt.model_id = default_model.to_string();
        }
        settings.remote_stt.base_url = base_url.to_string();
    } else if preset == REMOTE_STT_PRESET_CUSTOM {
        settings.remote_stt.allow_insecure_http = false;
        settings.remote_stt.base_url = REMOTE_STT_CUSTOM_DEFAULT_BASE_URL.to_string();
        settings.remote_stt.model_id = REMOTE_STT_CUSTOM_DEFAULT_MODEL.to_string();
    }

    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_allow_insecure_http_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Remote STT HTTP policy")?;
    let mut settings = settings::get_settings(&app);

    if enabled && settings.remote_stt.provider_preset != REMOTE_STT_PRESET_CUSTOM {
        return Err(
            "Plain HTTP can only be enabled for the Custom Remote STT provider.".to_string(),
        );
    }

    if !settings.remote_stt.base_url.trim().is_empty() {
        let mut candidate = settings.remote_stt.clone();
        candidate.allow_insecure_http = enabled;
        validate_remote_stt_base_url(&candidate, None)?;
    }

    settings.remote_stt.allow_insecure_http = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_model_id_setting(app: AppHandle, model_id: String) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Remote STT model ID")?;
    if model_id.trim().is_empty() {
        return Err("Remote STT model ID is empty".to_string());
    }
    let mut settings = settings::get_settings(&app);
    settings.remote_stt.model_id = model_id;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_astra_reasoning_effort_setting(app: AppHandle, effort: String) -> Result<(), String> {
    let normalized = settings::normalize_astra_reasoning_effort(&effort).ok_or_else(|| {
        format!(
            "Invalid Astra reasoning effort '{}'. Expected one of: {}",
            effort,
            settings::ASTRA_REASONING_EFFORTS.join(", ")
        )
    })?;
    let mut settings = settings::get_settings(&app);
    settings.astra_reasoning_effort = normalized.to_string();
    settings::write_settings_checked(&app, settings)
}

/// Global preference: when the Codex sign-in app-server process runs between
/// dictations. Applied immediately; never interrupts an active dictation.
#[tauri::command]
#[specta::specta]
pub fn change_astra_codex_process_mode_setting(
    app: AppHandle,
    mode: settings::AstraCodexProcessMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.astra_codex_process_mode = Some(mode);
    settings.astra_codex_keep_alive = mode == settings::AstraCodexProcessMode::Always;
    settings::write_settings_checked(&app, settings)
}

/// Global preference: idle minutes before the Codex process is stopped in the
/// idle-timeout process mode.
#[tauri::command]
#[specta::specta]
pub fn change_astra_codex_idle_timeout_setting(app: AppHandle, minutes: u32) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.astra_codex_idle_timeout_minutes =
        settings::clamp_astra_codex_idle_timeout_minutes(minutes);
    settings::write_settings_checked(&app, settings)
}

/// Global preference: request the faster service tier on every Astra route.
#[tauri::command]
#[specta::specta]
pub fn change_astra_fast_mode_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.astra_fast_mode = enabled;
    settings::write_settings_checked(&app, settings)
}

/// Global preference: how recordings are compressed before upload to the audio LLMs.
#[tauri::command]
#[specta::specta]
pub fn change_llm_stt_audio_compression_setting(
    app: AppHandle,
    compression: settings::LlmAudioCompression,
) -> Result<(), String> {
    update_settings(&app, "changing the recording compression", |current| {
        current.llm_stt_audio_compression = compression;
    })
}

/// Debug option: send the audio to OpenAI while the recording is made.
#[tauri::command]
#[specta::specta]
pub fn change_llm_stt_stream_upload_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    update_settings(&app, "changing the upload during recording", |current| {
        current.llm_stt_stream_upload = enabled;
    })
}

/// Global permission for explicitly selected Astra API fallback routes.
#[tauri::command]
#[specta::specta]
pub fn change_astra_codex_api_fallback_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("changing the Astra API fallback toggle")?;
    let mut settings = settings::get_settings(&app);
    settings.astra_codex_api_fallback = enabled;
    settings::write_settings_checked(&app, settings)
}

/// Global cooldown length for the primary Codex Astra profile.
#[tauri::command]
#[specta::specta]
pub fn change_astra_codex_fallback_cooldown_setting(
    app: AppHandle,
    hours: u32,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("changing the Astra fallback cooldown")?;
    let mut current = settings::get_settings(&app);
    current.astra_codex_fallback_cooldown_hours =
        settings::clamp_astra_fallback_cooldown_hours(hours);
    settings::write_settings_checked(&app, current)
}

/// Global absolute timeout for the complete Astra route chain. Zero preserves
/// the existing per-request timeout behavior.
#[tauri::command]
#[specta::specta]
pub fn change_astra_fallback_chain_timeout_setting(
    app: AppHandle,
    minutes: u32,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("changing the Astra fallback chain timeout")?;
    let mut current = settings::get_settings(&app);
    current.astra_fallback_chain_timeout_minutes = (minutes > 0).then_some(
        minutes.min(settings::ASTRA_FALLBACK_CHAIN_TIMEOUT_MINUTES_MAX),
    );
    settings::write_settings_checked(&app, current)
}

/// Stores the user-ordered, explicitly selected fallback route chain.
#[tauri::command]
#[specta::specta]
pub fn change_astra_fallback_chain_setting(
    app: AppHandle,
    mut chain: Vec<settings::AstraFallbackStep>,
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("changing the Astra fallback chain")?;
    let mut current = settings::get_settings(&app);
    for step in &mut chain {
        step.cooldown_hours = settings::clamp_astra_fallback_cooldown_hours(step.cooldown_hours);
    }
    crate::managers::astra_stt::fallback::validate_chain(&current, &chain)?;
    current.astra_fallback_chain = Some(chain);
    settings::write_settings_checked(&app, current)
}

/// Returns safe route availability and remaining cooldown time for the Astra UI.
#[tauri::command]
#[specta::specta]
pub fn get_astra_fallback_status(
    app: AppHandle,
) -> Vec<crate::managers::astra_stt::fallback::FallbackStatus> {
    crate::managers::astra_stt::fallback_status(&app)
}

/// Available Codex profiles except the configured primary profile.
#[tauri::command]
#[specta::specta]
pub fn get_astra_codex_fallback_profiles(app: AppHandle) -> Vec<String> {
    use std::path::Path;

    let settings = settings::get_settings(&app);
    let primary = crate::managers::subscription_cli::profiles::resolve(
        crate::settings::CliKind::Codex,
        settings.post_process_cli.codex.profile.as_deref(),
    )
    .ok()
    .flatten()
    .map(|profile| profile.path)
    .map(|path| path.canonicalize().unwrap_or(path))
    .map(|path| {
        let value = path.to_string_lossy().replace('\\', "/");
        if cfg!(windows) { value.to_lowercase() } else { value }
    });

    crate::managers::subscription_cli::profiles::list(crate::settings::CliKind::Codex)
        .into_iter()
        .filter(|profile| {
            let path = Path::new(profile);
            let canonical = path.canonicalize().unwrap_or_else(|_| path.to_owned());
            let value = canonical.to_string_lossy().replace('\\', "/");
            let value = if cfg!(windows) { value.to_lowercase() } else { value };
            primary.as_deref() != Some(value.as_str())
        })
        .collect()
}

/// Clears one route's cooldown so the next Astra request can try it.
#[tauri::command]
#[specta::specta]
pub fn reset_astra_fallback_cooldown(app: AppHandle, step_id: String) -> Result<(), String> {
    crate::managers::astra_stt::fallback::reset(&app, &step_id)
}

fn update_settings(
    app: &AppHandle,
    context: &str,
    change: impl FnOnce(&mut settings::AppSettings),
) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation(context)?;
    let mut current = settings::get_settings(app);
    change(&mut current);
    settings::write_settings_checked(app, current)
}

/// Global preference for when the Antigravity speech-to-text process runs.
#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_antigravity_process_mode_setting(
    app: AppHandle,
    mode: settings::AstraCodexProcessMode,
) -> Result<(), String> {
    update_settings(&app, "changing the Antigravity process mode", |current| {
        current.gemini_llm_antigravity_process_mode = mode;
    })?;
    crate::managers::gemini_llm_stt::set_process_mode(&settings::get_settings(&app));
    Ok(())
}

/// Idle minutes before the Antigravity process stops in idle-timeout mode.
#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_antigravity_idle_timeout_setting(
    app: AppHandle,
    minutes: u32,
) -> Result<(), String> {
    update_settings(&app, "changing the Antigravity idle timeout", |current| {
        current.gemini_llm_antigravity_idle_timeout_minutes =
            settings::clamp_astra_codex_idle_timeout_minutes(minutes);
    })?;
    crate::managers::gemini_llm_stt::set_process_mode(&settings::get_settings(&app));
    Ok(())
}

/// Global permission for the Gemini API routes behind Antigravity.
#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_antigravity_api_fallback_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    update_settings(&app, "changing the Gemini API fallback toggle", |current| {
        current.gemini_llm_antigravity_api_fallback = enabled;
    })
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_antigravity_fallback_cooldown_setting(
    app: AppHandle,
    hours: u32,
) -> Result<(), String> {
    update_settings(&app, "changing the Gemini fallback cooldown", |current| {
        current.gemini_llm_antigravity_fallback_cooldown_hours =
            settings::clamp_astra_fallback_cooldown_hours(hours);
    })
}

/// Absolute timeout for the complete Gemini route chain; zero disables it.
#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_fallback_chain_timeout_setting(
    app: AppHandle,
    minutes: u32,
) -> Result<(), String> {
    update_settings(&app, "changing the Gemini fallback chain timeout", |current| {
        current.gemini_llm_fallback_chain_timeout_minutes = (minutes > 0)
            .then_some(minutes.min(settings::ASTRA_FALLBACK_CHAIN_TIMEOUT_MINUTES_MAX));
    })
}

/// Stores the user-ordered Gemini backup routes.
#[tauri::command]
#[specta::specta]
pub fn change_gemini_llm_fallback_chain_setting(
    app: AppHandle,
    mut chain: Vec<settings::GeminiLlmFallbackStep>,
) -> Result<(), String> {
    for step in &mut chain {
        step.cooldown_hours = settings::clamp_astra_fallback_cooldown_hours(step.cooldown_hours);
    }
    crate::managers::gemini_llm_stt::validate_chain(&chain)?;
    update_settings(&app, "changing the Gemini fallback chain", |current| {
        current.gemini_llm_fallback_chain = Some(chain);
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_gemini_llm_fallback_status(
    app: AppHandle,
) -> Vec<crate::managers::astra_stt::fallback::FallbackStatus> {
    crate::managers::gemini_llm_stt::fallback_status(&app)
}

fn validate_llm_stt_prompt_fields(name: &str, prompt: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Prompt name cannot be empty".to_string());
    }
    if prompt.trim().is_empty() {
        return Err("Prompt text cannot be empty".to_string());
    }
    Ok(())
}

fn new_llm_stt_prompt_id() -> String {
    format!("astra_prompt_{}", chrono::Utc::now().timestamp_millis())
}

#[tauri::command]
#[specta::specta]
pub fn add_llm_stt_prompt(
    app: AppHandle,
    model: settings::LlmSttModel,
    name: String,
    prompt: String,
) -> Result<LLMPrompt, String> {
    validate_llm_stt_prompt_fields(&name, &prompt)?;
    let mut settings = settings::get_settings(&app);

    let new_prompt = LLMPrompt { id: new_llm_stt_prompt_id(), name, prompt };

    settings.llm_stt_prompts_mut(model).prompts.push(new_prompt.clone());
    settings::write_settings_checked(&app, settings)?;

    Ok(new_prompt)
}

#[tauri::command]
#[specta::specta]
pub fn update_llm_stt_prompt(
    app: AppHandle,
    model: settings::LlmSttModel,
    id: String,
    name: String,
    prompt: String,
) -> Result<(), String> {
    validate_llm_stt_prompt_fields(&name, &prompt)?;
    let mut settings = settings::get_settings(&app);

    let existing_prompt = settings
        .llm_stt_prompts_mut(model)
        .prompts
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Prompt with id '{}' not found", id))?;
    existing_prompt.name = name;
    existing_prompt.prompt = prompt;
    settings::write_settings_checked(&app, settings)
}

/// The model's new built-in prompt, when the user's edited one waits for a decision.
#[tauri::command]
#[specta::specta]
pub fn get_llm_stt_prompt_update(
    app: AppHandle,
    model: settings::LlmSttModel,
) -> Option<String> {
    settings::pending_llm_stt_prompt_update(&settings::get_settings(&app), model)
        .map(str::to_string)
}

/// Ends the model's pending prompt update. With `backup_name` the new text is applied and
/// the edited one is saved as a separate prompt; without it the edited text stays.
#[tauri::command]
#[specta::specta]
pub fn resolve_llm_stt_prompt_update(
    app: AppHandle,
    model: settings::LlmSttModel,
    backup_name: Option<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let backup = match backup_name {
        Some(name) if name.trim().is_empty() => {
            return Err("Prompt name cannot be empty".to_string());
        }
        name => name.map(|name| (new_llm_stt_prompt_id(), name)),
    };
    settings::resolve_llm_stt_prompt_update(&mut settings, model, backup);
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn delete_llm_stt_prompt(
    app: AppHandle,
    model: settings::LlmSttModel,
    id: String,
) -> Result<(), String> {
    if id == settings::ASTRA_DEFAULT_PROMPT_ID {
        return Err("The built-in prompt cannot be deleted".to_string());
    }
    let mut settings = settings::get_settings(&app);
    let stored = settings.llm_stt_prompts_mut(model);

    let original_len = stored.prompts.len();
    stored.prompts.retain(|p| p.id != id);
    if stored.prompts.len() == original_len {
        return Err(format!("Prompt with id '{}' not found", id));
    }

    if stored.selected_id.as_ref() == Some(&id) {
        *stored.selected_id = Some(settings::ASTRA_DEFAULT_PROMPT_ID.to_string());
    }

    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn set_llm_stt_selected_prompt(
    app: AppHandle,
    model: settings::LlmSttModel,
    id: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let stored = settings.llm_stt_prompts_mut(model);

    if !stored.prompts.iter().any(|p| p.id == id) {
        return Err(format!("Prompt with id '{}' not found", id));
    }

    *stored.selected_id = Some(id);
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_openai_realtime_whisper_delay_setting(
    app: AppHandle,
    delay: settings::OpenAiRealtimeWhisperDelay,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.openai_realtime_whisper_delay = delay;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_openai_realtime_whisper_keywords_setting(
    app: AppHandle,
    keywords: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.openai_realtime_whisper_keywords =
        crate::actions::parse_openai_realtime_keywords(&keywords)
            .map(|items| items.join("\n"))
            .unwrap_or_default();
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_openai_realtime_whisper_flatten_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.openai_realtime_whisper_flatten_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_model_setting(app: AppHandle, model: String) -> Result<(), String> {
    let trimmed_model = model.trim();
    if trimmed_model.to_ascii_lowercase().starts_with("stt-async")
        && trimmed_model.chars().count() > crate::managers::soniox_stt::SONIOX_ASYNC_MODEL_MAX_CHARS
    {
        return Err(format!(
            "Soniox async model id must not exceed {} characters",
            crate::managers::soniox_stt::SONIOX_ASYNC_MODEL_MAX_CHARS
        ));
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_model = if trimmed_model.is_empty() {
        SONIOX_DEFAULT_MODEL.to_string()
    } else {
        trimmed_model.to_string()
    };
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_timeout_setting(app: AppHandle, timeout_seconds: u32) -> Result<(), String> {
    if !(10..=300).contains(&timeout_seconds) {
        return Err("Timeout must be between 10 and 300 seconds".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_timeout_seconds = timeout_seconds;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_language_hints_setting(
    app: AppHandle,
    hints: Vec<String>,
) -> Result<(), String> {
    let normalized_hints = crate::language_resolver::normalize_soniox_hint_list(hints);
    if !normalized_hints.rejected.is_empty() {
        warn!(
            "Ignoring unsupported Soniox language hints from settings update: {}",
            normalized_hints.rejected.join(", ")
        );
    }
    if normalized_hints.normalized.len()
        > crate::managers::soniox_stt::SONIOX_LANGUAGE_HINTS_MAX_COUNT
    {
        return Err(format!(
            "Soniox accepts at most {} language hints; received {}",
            crate::managers::soniox_stt::SONIOX_LANGUAGE_HINTS_MAX_COUNT,
            normalized_hints.normalized.len()
        ));
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_language_hints = normalized_hints.normalized;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_context_general_json_setting(
    app: AppHandle,
    general_json: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings::build_soniox_context_from_parts(
        &general_json,
        &settings.soniox_context_text,
        &settings.soniox_context_terms,
    )?;
    settings.soniox_context_general_json = general_json.trim().to_string();
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_context_text_setting(app: AppHandle, text: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings::build_soniox_context_from_parts(
        &settings.soniox_context_general_json,
        &text,
        &settings.soniox_context_terms,
    )?;
    settings.soniox_context_text = text.trim().to_string();
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_context_terms_setting(
    app: AppHandle,
    terms: Vec<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let normalized_terms = settings::normalize_soniox_terms(&terms);
    settings::build_soniox_context_from_parts(
        &settings.soniox_context_general_json,
        &settings.soniox_context_text,
        &normalized_terms,
    )?;
    settings.soniox_context_terms = normalized_terms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_use_profile_language_hint_only_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_use_profile_language_hint_only = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_language_hints_strict_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_language_hints_strict = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_language_code_setting(app: AppHandle, language: String) -> Result<(), String> {
    let language = crate::gemini_config::validate_language_selection(&language)?;
    let mut settings = settings::get_settings(&app);
    settings.gemini_language_code = language;
    settings::write_settings(&app, settings);
    crate::tray::refresh_tray_menu(&app, None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_custom_vocabulary_setting(
    app: AppHandle,
    terms: Vec<String>,
) -> Result<(), String> {
    let terms = crate::gemini_config::validate_vocabulary(&terms)?;
    let mut settings = settings::get_settings(&app);
    settings.gemini_custom_vocabulary = terms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_live_mode_setting(
    app: AppHandle,
    mode: settings::GeminiTranscriptionMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.gemini_live_mode = mode;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_dictation_mode_setting(
    app: AppHandle,
    mode: settings::GeminiTranscriptionMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.gemini_dictation_mode = Some(mode);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_early_finalization_setting(
    app: AppHandle,
    enabled: Option<bool>,
    delay_ms: Option<u32>,
    append_space: Option<bool>,
) -> Result<(), String> {
    if delay_ms.is_some_and(|delay| !(100..=5000).contains(&delay)) {
        return Err("Early finalization delay must be between 100 and 5000 ms.".to_string());
    }
    let mut settings = settings::get_settings(&app);
    if let Some(enabled) = enabled {
        settings.gemini_live_early_finalization_enabled = enabled;
    }
    if let Some(delay) = delay_ms {
        settings.gemini_live_early_finalization_delay_ms = delay;
    }
    if let Some(append_space) = append_space {
        settings.gemini_live_early_finalization_append_space = append_space;
    }
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_file_mode_setting(
    app: AppHandle,
    mode: settings::GeminiTranscriptionMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if settings.gemini_dictation_mode.is_none() {
        settings.gemini_dictation_mode = Some(settings.gemini_file_mode);
    }
    if mode == settings::GeminiTranscriptionMode::Smart && settings.gemini_file_diarization {
        return Err("Disable Gemini file speaker diarization before selecting Smart mode.".to_string());
    }
    settings.gemini_file_mode = mode;
    crate::commands::file_transcription::sync_active_file_model_config(&mut settings);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_gemini_file_diarization_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if enabled && settings.gemini_file_mode == settings::GeminiTranscriptionMode::Smart {
        return Err("Gemini speaker diarization requires Verbatim file mode.".to_string());
    }
    let (file_preset, file_model) = settings
        .file_transcription_model_selection
        .as_ref()
        .map(|selection| (selection.provider_preset.as_str(), selection.model_id.as_str()))
        .unwrap_or((
            settings.remote_stt.provider_preset.as_str(),
            settings.remote_stt.model_id.as_str(),
        ));
    if enabled
        && (file_preset != "google"
            || crate::url_security::is_gemini_llm_stt(file_preset, file_model))
    {
        return Err("Gemini speaker diarization is currently available only through Google Direct.".to_string());
    }
    settings.gemini_file_diarization = enabled;
    crate::commands::file_transcription::sync_active_file_model_config(&mut settings);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_endpoint_detection_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_enable_endpoint_detection = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_max_endpoint_delay_ms_setting(
    app: AppHandle,
    delay_ms: u32,
) -> Result<(), String> {
    if !(500..=3000).contains(&delay_ms) {
        return Err("Soniox endpoint delay must be between 500 and 3000 ms".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_max_endpoint_delay_ms = delay_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_endpoint_sensitivity_setting(
    app: AppHandle,
    sensitivity: f32,
) -> Result<(), String> {
    if !sensitivity.is_finite() || !(-1.0..=1.0).contains(&sensitivity) {
        return Err("Soniox endpoint sensitivity must be between -1.0 and 1.0".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_endpoint_sensitivity = sensitivity;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_language_identification_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_enable_language_identification = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_speaker_diarization_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_enable_speaker_diarization = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_keepalive_interval_seconds_setting(
    app: AppHandle,
    seconds: u32,
) -> Result<(), String> {
    if !(5..=20).contains(&seconds) {
        return Err("Soniox keepalive interval must be between 5 and 20 seconds".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_keepalive_interval_seconds = seconds;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_finalize_timeout_ms_setting(
    app: AppHandle,
    timeout_ms: u32,
) -> Result<(), String> {
    if !(100..=20000).contains(&timeout_ms) {
        return Err("Soniox live finalize timeout must be between 100 and 20000 ms".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.soniox_live_finalize_timeout_ms = timeout_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_live_instant_stop_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_live_instant_stop = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_optimize_delivery_preconnect_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_optimize_delivery_preconnect_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_realtime_fuzzy_correction_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_realtime_fuzzy_correction_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_soniox_realtime_keep_safety_buffer_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_realtime_keep_safety_buffer_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn reset_soniox_settings_to_defaults(app: AppHandle) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.soniox_model = SONIOX_DEFAULT_MODEL.to_string();
    settings.soniox_timeout_seconds = 30;
    settings.soniox_live_enabled = true;
    settings.preview_output_only_enabled = false;
    settings.soniox_live_preview_enabled = false;
    settings.soniox_language_hints = vec!["en".to_string()];
    settings.soniox_context_general_json = String::new();
    settings.soniox_context_text = String::new();
    settings.soniox_context_terms = Vec::new();
    settings.soniox_use_profile_language_hint_only = false;
    settings.soniox_language_hints_strict = false;
    settings.soniox_enable_endpoint_detection = true;
    settings.soniox_max_endpoint_delay_ms = SONIOX_DEFAULT_MAX_ENDPOINT_DELAY_MS;
    settings.soniox_endpoint_sensitivity = SONIOX_DEFAULT_ENDPOINT_SENSITIVITY;
    settings.soniox_enable_language_identification = true;
    settings.soniox_enable_speaker_diarization = true;
    settings.soniox_keepalive_interval_seconds = 10;
    settings.soniox_live_finalize_timeout_ms = SONIOX_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS;
    settings.soniox_live_instant_stop = false;
    settings.soniox_optimize_delivery_preconnect_enabled = false;
    settings.soniox_realtime_fuzzy_correction_enabled = false;
    settings.soniox_realtime_keep_safety_buffer_enabled = false;
    settings::write_settings(&app, settings);
    if crate::managers::preview_output_mode::is_active() {
        crate::managers::preview_output_mode::deactivate_session(&app);
        crate::overlay::end_soniox_live_preview_session();
        crate::overlay::reset_soniox_live_preview(&app);
    }
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_model_setting(app: AppHandle, model: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_model = if model.trim().is_empty() {
        DEEPGRAM_DEFAULT_MODEL.to_string()
    } else {
        model.trim().to_string()
    };
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_timeout_setting(app: AppHandle, timeout_seconds: u32) -> Result<(), String> {
    if !(10..=3600).contains(&timeout_seconds) {
        return Err("Deepgram timeout must be between 10 and 3600 seconds".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.deepgram_timeout_seconds = timeout_seconds;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_live_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_live_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_keepalive_interval_seconds_setting(
    app: AppHandle,
    seconds: u32,
) -> Result<(), String> {
    if !(3..=5).contains(&seconds) {
        return Err("Deepgram keepalive interval must be between 3 and 5 seconds".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.deepgram_keepalive_interval_seconds = seconds;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_live_finalize_timeout_ms_setting(
    app: AppHandle,
    timeout_ms: u32,
) -> Result<(), String> {
    if !(100..=20000).contains(&timeout_ms) {
        return Err("Deepgram live finalize timeout must be between 100 and 20000 ms".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.deepgram_live_finalize_timeout_ms = timeout_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_live_instant_stop_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_live_instant_stop = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_interim_results_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_interim_results = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_smart_format_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_smart_format = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_diarize_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_diarize = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_endpointing_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_endpointing_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_deepgram_endpointing_ms_setting(app: AppHandle, value_ms: u32) -> Result<(), String> {
    if !(10..=5000).contains(&value_ms) {
        return Err("Deepgram endpointing must be between 10 and 5000 ms".to_string());
    }

    let mut settings = settings::get_settings(&app);
    settings.deepgram_endpointing_ms = value_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn reset_deepgram_settings_to_defaults(app: AppHandle) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.deepgram_model = DEEPGRAM_DEFAULT_MODEL.to_string();
    settings.deepgram_timeout_seconds = 3600;
    settings.deepgram_live_enabled = true;
    settings.preview_output_only_enabled = false;
    settings.soniox_live_preview_enabled = false;
    settings.deepgram_keepalive_interval_seconds = 5;
    settings.deepgram_live_finalize_timeout_ms = DEEPGRAM_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS;
    settings.deepgram_live_instant_stop = false;
    settings.deepgram_interim_results = true;
    settings.deepgram_smart_format = true;
    settings.deepgram_diarize = false;
    settings.deepgram_endpointing_enabled = true;
    settings.deepgram_endpointing_ms = DEEPGRAM_DEFAULT_ENDPOINTING_MS;
    settings::write_settings(&app, settings);
    if crate::managers::preview_output_mode::is_active() {
        crate::managers::preview_output_mode::deactivate_session(&app);
        crate::overlay::end_soniox_live_preview_session();
        crate::overlay::reset_soniox_live_preview(&app);
    }
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_elevenlabs_stt_no_verbatim_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.elevenlabs_stt_no_verbatim = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_elevenlabs_stt_numbers_as_digits_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.elevenlabs_stt_numbers_as_digits = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_elevenlabs_stt_tag_audio_events_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.elevenlabs_stt_tag_audio_events = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_elevenlabs_stt_zero_retention_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.elevenlabs_stt_zero_retention = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_transcription_prompt_setting(
    app: AppHandle,
    model_id: String,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if prompt.trim().is_empty() {
        settings.transcription_prompts.remove(&model_id);
    } else {
        settings.transcription_prompts.insert(model_id, prompt);
    }
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_debug_capture_setting(
    app: AppHandle,
    enabled: bool,
    remote_manager: State<'_, Arc<RemoteSttManager>>,
) -> Result<(), String> {
    let settings_guard = settings::lock_settings_mutation("changing Remote STT debug capture")?;
    let mut settings = settings::get_settings(&app);
    settings.remote_stt.debug_capture = enabled;
    settings::write_settings_checked(&app, settings)?;
    drop(settings_guard);

    if !enabled {
        remote_manager.clear_debug();
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_debug_mode_setting(app: AppHandle, mode: String) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Remote STT debug mode")?;
    let parsed = match mode.as_str() {
        "normal" => RemoteSttDebugMode::Normal,
        "verbose" => RemoteSttDebugMode::Verbose,
        other => {
            warn!(
                "Invalid remote STT debug mode '{}', defaulting to normal",
                other
            );
            RemoteSttDebugMode::Normal
        }
    };

    let mut settings = settings::get_settings(&app);
    settings.remote_stt.debug_mode = parsed;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_remote_stt_unsafe_log_secrets_setting(
    app: AppHandle,
    enabled: bool,
    remote_manager: State<'_, Arc<RemoteSttManager>>,
) -> Result<(), String> {
    let settings_guard = settings::lock_settings_mutation("changing Remote STT secret logging")?;
    let mut settings = settings::get_settings(&app);
    settings.remote_stt.unsafe_log_secrets = enabled;
    settings::write_settings_checked(&app, settings)?;
    drop(settings_guard);

    if !enabled {
        remote_manager.clear_debug();
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_log_transcription_text_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing transcription text logging")?;
    let mut settings = settings::get_settings(&app);
    settings.log_transcription_text = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
/// Updates the configured LLM post-processing state for the active profile.
/// The default profile owns `post_process_enabled`; custom profiles own their
/// individual `llm_post_process_enabled` value.
pub fn change_post_process_enabled_setting(
    app: AppHandle,
    enabled: bool,
    profile_id: Option<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if let Some(id) = profile_id.as_deref() {
        if id != "default" && !settings.transcription_profiles.iter().any(|p| p.id == id) {
            return Err(format!("Profile '{}' not found", id));
        }
    }
    let active_profile_id = profile_id.unwrap_or_else(|| settings.active_profile_id.clone());
    if active_profile_id == "default" {
        settings.post_process_enabled = enabled;
    } else if let Some(profile) = settings
        .transcription_profiles
        .iter_mut()
        .find(|profile| profile.id == active_profile_id)
    {
        profile.llm_post_process_enabled = enabled;
    } else {
        // Match transcription-time resolution: an invalid/missing custom
        // profile falls back to the default profile's global setting.
        settings.post_process_enabled = enabled;
    }
    settings::write_settings_checked(&app, settings)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// Updates the saved LLM post-processing state owned by the Default (Global)
/// transcription profile, regardless of which profile is currently active.
pub fn change_default_profile_post_process_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
/// Updates live insertion of the streamed LLM answer for a profile (the active one when `None`).
/// The default profile owns `post_process_live_stream_insert`; custom profiles own their
/// individual `llm_live_stream_insert` value.
pub fn change_post_process_live_stream_insert_setting(
    app: AppHandle,
    enabled: bool,
    profile_id: Option<String>,
) -> Result<(), String> {
    let _settings_guard =
        settings::lock_settings_mutation("changing live insertion of the LLM answer")?;
    let mut settings = settings::get_settings(&app);
    let target_profile_id = profile_id.unwrap_or_else(|| settings.active_profile_id.clone());
    if target_profile_id == "default" {
        settings.post_process_live_stream_insert = enabled;
    } else if let Some(profile) = settings
        .transcription_profiles
        .iter_mut()
        .find(|profile| profile.id == target_profile_id)
    {
        profile.llm_live_stream_insert = enabled;
    } else {
        return Err(format!("Profile '{}' not found", target_profile_id));
    }
    settings::write_settings_checked(&app, settings)
}

/// Global preference: skip automatic LLM post-processing for dictations shorter
/// than `post_process_skip_short_min_words`.
#[tauri::command]
#[specta::specta]
pub fn change_post_process_skip_short_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    update_settings(
        &app,
        "changing skip LLM post-processing for short dictations",
        |current| {
            current.post_process_skip_short_enabled = enabled;
        },
    )
}

/// Global preference: minimum word count required to run automatic LLM
/// post-processing when short-dictation skipping is enabled (clamped to 1..=500).
#[tauri::command]
#[specta::specta]
pub fn change_post_process_skip_short_min_words_setting(
    app: AppHandle,
    min_words: u32,
) -> Result<(), String> {
    update_settings(
        &app,
        "changing minimum word count for LLM post-processing",
        |current| {
            current.post_process_skip_short_min_words =
                settings::clamp_post_process_skip_short_min_words(min_words);
        },
    )
}

// ============================================================================
// Extended Thinking / Reasoning Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_post_process_reasoning_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(&settings.post_process_provider_id)?;
    settings.post_process_reasoning_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

/// Global preference: warm up the LLM connection when a recording starts.
#[tauri::command]
#[specta::specta]
pub fn change_post_process_connection_warmup_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_connection_warmup = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_reasoning_budget_setting(
    app: AppHandle,
    budget: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    // Enforce minimum of 1024 per OpenRouter requirements
    catalog::require_api(&settings.post_process_provider_id)?;
    settings.post_process_reasoning_budget = budget.max(1024);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_reasoning_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(settings.ai_replace_provider_id.as_deref().unwrap_or(&settings.post_process_provider_id))?;
    settings.ai_replace_reasoning_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_reasoning_budget_setting(
    app: AppHandle,
    budget: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(settings.ai_replace_provider_id.as_deref().unwrap_or(&settings.post_process_provider_id))?;
    settings.ai_replace_reasoning_budget = budget.max(1024);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_reasoning_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(settings.voice_command_provider_id.as_deref().unwrap_or(&settings.post_process_provider_id))?;
    settings.voice_command_reasoning_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_reasoning_budget_setting(
    app: AppHandle,
    budget: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(settings.voice_command_provider_id.as_deref().unwrap_or(&settings.post_process_provider_id))?;
    settings.voice_command_reasoning_budget = budget.max(1024);
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Voice Command Center Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_enabled = enabled;
    sync_feature_shortcut_registration(&app, &settings, "voice_command", enabled)?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_llm_fallback_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_llm_fallback = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_template_setting(
    app: AppHandle,
    template: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_template = template;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_keep_window_open_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_keep_window_open = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_auto_run_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_auto_run = enabled;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_auto_run_seconds_setting(
    app: AppHandle,
    seconds: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_auto_run_seconds = seconds.clamp(1, 10);
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_default_threshold_setting(
    app: AppHandle,
    threshold: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_default_threshold = threshold.clamp(0.0, 1.0);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_defaults_setting(
    app: AppHandle,
    defaults: settings::VoiceCommandDefaults,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_defaults = defaults;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_commands_setting(
    app: AppHandle,
    commands: Vec<settings::VoiceCommand>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_commands = commands;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_use_levenshtein_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_use_levenshtein = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_levenshtein_threshold_setting(
    app: AppHandle,
    threshold: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_levenshtein_threshold = threshold.clamp(0.1, 0.5);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_use_phonetic_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_use_phonetic = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_phonetic_boost_setting(
    app: AppHandle,
    boost: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_phonetic_boost = boost.clamp(0.3, 0.8);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_word_similarity_threshold_setting(
    app: AppHandle,
    threshold: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_word_similarity_threshold = threshold.clamp(0.5, 0.9);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_min_phrase_completeness_setting(
    app: AppHandle,
    completeness: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_min_phrase_completeness = completeness.clamp(0.0, 1.0);
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Transcription Profile Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_profile_switch_overlay_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.profile_switch_overlay_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_automatic_app_profiles_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.automatic_app_profiles_enabled = enabled;
    // Toggling the master switch establishes the documented dependent
    // default atomically. The dependent command can still turn the overlay
    // indicator off later while automatic profiles remain enabled.
    settings.recording_overlay_show_app = enabled;
    settings::write_settings_checked(&app, settings)?;

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "automatic_app_profiles_enabled",
            "value": enabled
        }),
    );
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "recording_overlay_show_app",
            "value": enabled
        }),
    );
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_overlay_show_app_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_overlay_show_app =
        enabled && settings.automatic_app_profiles_enabled;
    settings::write_settings_checked(&app, settings)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_base_url_setting(
    app: AppHandle,
    provider_id: String,
    base_url: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    catalog::require_api(&provider_id)?;
    let label = settings
        .post_process_provider(&provider_id)
        .map(|provider| provider.label.clone())
        .ok_or_else(|| format!("Provider '{}' not found", provider_id))?;

    let provider = settings
        .post_process_provider_mut(&provider_id)
        .expect("Provider looked up above must exist");

    if provider.id != "custom" {
        return Err(format!(
            "Provider '{}' does not allow editing the base URL",
            label
        ));
    }

    let mut candidate = provider.clone();
    candidate.base_url = base_url;
    let normalized = canonical_llm_provider_base_url(&candidate)?;

    provider.base_url = normalized;
    settings::write_settings_checked(&app, settings)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_custom_http_override_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let provider = settings
        .post_process_provider_mut("custom")
        .ok_or_else(|| "Provider 'custom' not found".to_string())?;

    if !provider.base_url.trim().is_empty() {
        let mut candidate = provider.clone();
        candidate.allow_insecure_http = enabled;
        canonical_llm_provider_base_url(&candidate)?;
    }

    provider.allow_insecure_http = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

/// Generic helper to validate provider exists
fn validate_provider_exists(
    settings: &settings::AppSettings,
    provider_id: &str,
) -> Result<(), String> {
    catalog::require_api(provider_id)?;
    if !settings
        .post_process_providers
        .iter()
        .any(|provider| provider.id == provider_id)
    {
        return Err(format!("Provider '{}' not found", provider_id));
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_api_key_setting(
    app: AppHandle,
    provider_id: String,
    api_key: String,
) -> Result<(), String> {
    let settings = settings::get_settings(&app);
    validate_provider_exists(&settings, &provider_id)?;

    crate::secure_keys::set_post_process_api_key(&provider_id, &api_key)
        .map_err(|e| format!("Failed to store API key: {}", e))
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_model_setting(
    app: AppHandle,
    provider_id: String,
    model: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if catalog::checked_kind(&settings, &provider_id)?.is_some() {
        let model = catalog::model_id(&model)?.to_owned();
        settings.post_process_models.insert(provider_id, model);
    } else {
        validate_provider_exists(&settings, &provider_id)?;
        settings.post_process_models.insert(provider_id, model);
    }
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn set_post_process_provider(app: AppHandle, provider_id: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if catalog::checked_kind(&settings, &provider_id)?.is_some() {
        settings.post_process_models.entry(provider_id.clone()).or_insert_with(|| "default".into());
    } else {
        validate_provider_exists(&settings, &provider_id)?;
    }
    settings.post_process_provider_id = provider_id;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn add_post_process_prompt(
    app: AppHandle,
    name: String,
    prompt: String,
) -> Result<LLMPrompt, String> {
    let mut settings = settings::get_settings(&app);

    // Generate unique ID using timestamp and random component
    let id = format!("prompt_{}", chrono::Utc::now().timestamp_millis());

    let new_prompt = LLMPrompt {
        id: id.clone(),
        name,
        prompt,
    };

    settings.post_process_prompts.push(new_prompt.clone());
    settings::write_settings_checked(&app, settings)?;

    Ok(new_prompt)
}

#[tauri::command]
#[specta::specta]
pub fn update_post_process_prompt(
    app: AppHandle,
    id: String,
    name: String,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);

    if let Some(existing_prompt) = settings
        .post_process_prompts
        .iter_mut()
        .find(|p| p.id == id)
    {
        existing_prompt.name = name;
        existing_prompt.prompt = prompt;
        settings::write_settings(&app, settings);
        Ok(())
    } else {
        Err(format!("Prompt with id '{}' not found", id))
    }
}

#[tauri::command]
#[specta::specta]
pub fn delete_post_process_prompt(app: AppHandle, id: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);

    // Don't allow deleting the last prompt
    if settings.post_process_prompts.len() <= 1 {
        return Err("Cannot delete the last prompt".to_string());
    }

    // Find and remove the prompt
    let original_len = settings.post_process_prompts.len();
    settings.post_process_prompts.retain(|p| p.id != id);

    if settings.post_process_prompts.len() == original_len {
        return Err(format!("Prompt with id '{}' not found", id));
    }

    // If the deleted prompt was selected, select the first one or None
    if settings.post_process_selected_prompt_id.as_ref() == Some(&id) {
        settings.post_process_selected_prompt_id =
            settings.post_process_prompts.first().map(|p| p.id.clone());
    }

    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_custom_prompt_variables_setting(
    app: AppHandle,
    variables: Vec<settings::CustomPromptVariable>,
) -> Result<(), String> {
    let validated = settings::validate_custom_prompt_variables(&variables)?;
    update_settings(&app, "updating custom prompt variables", |current| {
        current.custom_prompt_variables = validated;
    })
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_collapsed_setting(
    app: AppHandle,
    collapsed: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_collapsed = collapsed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_user_message_setting(
    app: AppHandle,
    message: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_user_message = message;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_log_setting(
    app: AppHandle,
    log: Vec<settings::LlmPostProcessBenchmarkResult>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_log = log
        .into_iter()
        .take(settings::MAX_LLM_POST_PROCESS_BENCHMARK_LOG_ITEMS)
        .collect();
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_use_selected_prompt_setting(
    app: AppHandle,
    use_selected_prompt: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_use_selected_prompt = use_selected_prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_post_process_benchmark_stream_setting(
    app: AppHandle,
    stream: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.post_process_benchmark_stream = stream;
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Transcription Profile Management
// ============================================================================

fn normalize_diarization_speaker_name_profiles(
    profiles: Vec<settings::DiarizationSpeakerNameProfile>,
) -> Result<Vec<settings::DiarizationSpeakerNameProfile>, String> {
    let mut normalized = Vec::new();

    for profile in profiles {
        let id = profile.id.trim().to_string();
        if id.is_empty() {
            return Err("Speaker name profile id cannot be empty".to_string());
        }

        let name = profile.name.trim().to_string();
        if name.is_empty() {
            return Err("Speaker name profile name cannot be empty".to_string());
        }

        let mut speaker_names: Vec<String> = profile
            .speaker_names
            .into_iter()
            .map(|speaker_name| speaker_name.trim().to_string())
            .collect();

        while speaker_names
            .last()
            .is_some_and(|speaker_name| speaker_name.is_empty())
        {
            speaker_names.pop();
        }

        if !speaker_names
            .iter()
            .any(|speaker_name| !speaker_name.is_empty())
        {
            return Err(format!(
                "Speaker name profile '{}' must contain at least one speaker name",
                name
            ));
        }

        normalized.push(settings::DiarizationSpeakerNameProfile {
            id,
            name,
            speaker_names,
        });
    }

    Ok(normalized)
}

#[tauri::command]
#[specta::specta]
pub fn change_diarization_speaker_name_profiles_setting(
    app: AppHandle,
    profiles: Vec<settings::DiarizationSpeakerNameProfile>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.diarization_speaker_name_profiles =
        normalize_diarization_speaker_name_profiles(profiles)?;
    settings::write_settings(&app, settings);
    Ok(())
}

fn profile_language_detection_window_secs() -> u32 { 5 }

fn normalize_astra_prompt_id(id: Option<String>) -> Option<String> {
    id.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalize_profile_llm_stt_prompt(
    prompt: settings::ProfileLlmSttPrompt,
) -> settings::ProfileLlmSttPrompt {
    settings::ProfileLlmSttPrompt { id: normalize_astra_prompt_id(prompt.id), ..prompt }
}

#[derive(Deserialize, Debug, Clone, Type)]
#[serde(rename_all = "camelCase")]
pub struct AddTranscriptionProfilePayload {
    pub name: String,
    pub language: String,
    #[serde(default)]
    pub spoken_languages: Vec<String>,
    #[serde(default)]
    pub language_detection: crate::language_detection::LanguageDetectionMode,
    #[serde(default = "profile_language_detection_window_secs")]
    pub language_detection_window_secs: u32,
    pub translate_to_english: bool,
    #[serde(default)]
    pub automatic_app_rules: Option<Vec<String>>,
    pub system_prompt: String,
    #[serde(default)]
    pub stt_prompt_override_enabled: bool,
    #[serde(default)]
    pub astra_prompt_mode: settings::AstraPromptMode,
    #[serde(default)]
    pub astra_prompt_id: Option<String>,
    #[serde(default)]
    pub astra_custom_prompt: String,
    #[serde(default)]
    pub gemini_neon_prompt: settings::ProfileLlmSttPrompt,
    #[serde(default)]
    pub gemini_helium_prompt: settings::ProfileLlmSttPrompt,
    #[serde(default)]
    pub stt_model_selection_override: Option<settings::SttModelSelection>,
    pub push_to_talk: bool,
    #[serde(default)]
    pub auto_shortcut_activation: bool,
    #[serde(default)]
    pub preview_output_only_enabled: bool,
    #[serde(default)]
    pub soniox_language_hints_strict: Option<bool>,
    #[serde(default)]
    pub gemini_language_code_override: Option<String>,
    #[serde(default)]
    pub gemini_custom_vocabulary_override: Option<Vec<String>>,
    pub include_in_cycle: Option<bool>,
    pub llm_settings: Option<settings::ProfileLlmSettings>,
    pub soniox_context_general_json: Option<String>,
    pub soniox_context_text: Option<String>,
    pub soniox_context_terms: Option<Vec<String>>,
    #[serde(default)]
    pub chinese_script: Option<settings::ChineseScript>,
    #[serde(default)]
    pub output_settings: settings::ProfileOutputSettings,
}

#[derive(Deserialize, Debug, Clone, Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTranscriptionProfilePayload {
    pub id: String,
    pub name: String,
    pub language: String,
    #[serde(default)]
    pub spoken_languages: Vec<String>,
    #[serde(default)]
    pub language_detection: crate::language_detection::LanguageDetectionMode,
    #[serde(default = "profile_language_detection_window_secs")]
    pub language_detection_window_secs: u32,
    pub translate_to_english: bool,
    /// `None` preserves rules for callers built before automatic profiles.
    #[serde(default)]
    pub automatic_app_rules: Option<Vec<String>>,
    pub system_prompt: String,
    pub stt_prompt_override_enabled: bool,
    #[serde(default)]
    pub astra_prompt_mode: settings::AstraPromptMode,
    #[serde(default)]
    pub astra_prompt_id: Option<String>,
    #[serde(default)]
    pub astra_custom_prompt: String,
    #[serde(default)]
    pub gemini_neon_prompt: settings::ProfileLlmSttPrompt,
    #[serde(default)]
    pub gemini_helium_prompt: settings::ProfileLlmSttPrompt,
    #[serde(default)]
    pub stt_model_selection_override: Option<settings::SttModelSelection>,
    pub include_in_cycle: bool,
    pub push_to_talk: bool,
    #[serde(default)]
    pub auto_shortcut_activation: bool,
    pub preview_output_only_enabled: bool,
    #[serde(default)]
    pub soniox_language_hints_strict: Option<bool>,
    #[serde(default)]
    pub gemini_language_code_override: Option<String>,
    #[serde(default)]
    pub gemini_custom_vocabulary_override: Option<Vec<String>>,
    pub llm_settings: settings::ProfileLlmSettings,
    pub soniox_context_general_json: Option<String>,
    pub soniox_context_text: Option<String>,
    pub soniox_context_terms: Option<Vec<String>>,
}

/// Creates a new transcription profile with its own language/translation settings.
/// This also creates a corresponding shortcut binding and registers it.
#[tauri::command]
#[specta::specta]
pub fn add_transcription_profile(
    app: AppHandle,
    payload: AddTranscriptionProfilePayload,
) -> Result<settings::TranscriptionProfile, String> {
    let _settings_guard = settings::lock_settings_mutation("creating a transcription profile")?;
    let AddTranscriptionProfilePayload {
        name,
        language,
        spoken_languages,
        language_detection,
        language_detection_window_secs,
        translate_to_english,
        automatic_app_rules,
        system_prompt,
        stt_prompt_override_enabled,
        astra_prompt_mode,
        astra_prompt_id,
        astra_custom_prompt,
        gemini_neon_prompt,
        gemini_helium_prompt,
        stt_model_selection_override,
        push_to_talk,
        auto_shortcut_activation,
        preview_output_only_enabled,
        soniox_language_hints_strict,
        gemini_language_code_override,
        gemini_custom_vocabulary_override,
        include_in_cycle,
        llm_settings,
        soniox_context_general_json,
        soniox_context_text,
        soniox_context_terms,
        chinese_script,
        mut output_settings,
    } = payload;

    let mut settings = settings::get_settings(&app);

    settings::validate_transcription_profile_name(&settings, &name, None)?;
    let name = name.trim().to_string();

    if let Some(selection) = stt_model_selection_override.as_ref() {
        let mut candidate = settings.clone();
        settings::apply_stt_model_selection(&mut candidate, selection)?;
    }

    // Distinguish rapid creations even when they share the same timestamp.
    let base_profile_id = format!("profile_{}", chrono::Utc::now().timestamp_millis());
    let mut profile_id = base_profile_id.clone();
    let mut id_suffix = 1u64;
    while settings.transcription_profiles.iter().any(|profile| profile.id == profile_id)
        || settings.bindings.contains_key(&format!("transcribe_{}", profile_id))
    {
        profile_id = format!("{base_profile_id}_{id_suffix}");
        id_suffix += 1;
    }
    let binding_id = format!("transcribe_{}", profile_id);

    // Create the profile
    let description = if translate_to_english {
        format!("{} → English", name)
    } else {
        name.clone()
    };

    // Use provided LLM settings or inherit from global default
    let (llm_post_process_enabled, llm_prompt_override, llm_model_override, llm_live_stream_insert) =
        if let Some(llm) = llm_settings {
            let live_stream_insert = llm
                .live_stream_insert
                .unwrap_or(settings.post_process_live_stream_insert);
            (llm.enabled, llm.prompt_override, llm.model_override, live_stream_insert)
        } else {
            (
                settings.post_process_enabled,
                None,
                None,
                settings.post_process_live_stream_insert,
            )
        };

    let general_json = soniox_context_general_json.unwrap_or_default();
    let context_text = soniox_context_text.unwrap_or_default();
    let context_terms = settings::normalize_soniox_terms(&soniox_context_terms.unwrap_or_default());
    settings::build_soniox_context_from_parts(&general_json, &context_text, &context_terms)?;
    let gemini_language_code_override = gemini_language_code_override
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(language) = gemini_language_code_override.as_deref() {
        if language != "auto"
            && language != "os_input"
            && !crate::gemini_config::is_supported_exact_locale(language)
        {
            return Err(format!("Unsupported Gemini language locale: '{}'", language));
        }
    }
    let gemini_custom_vocabulary_override = gemini_custom_vocabulary_override
        .map(|terms| crate::gemini_config::validate_vocabulary(&terms))
        .transpose()?;

    let automatic_app_rules =
        settings::normalize_automatic_app_rules(&automatic_app_rules.unwrap_or_default())?;
    if let Some(key) = &mut output_settings.before_insert_key {
        *key = key.trim().to_lowercase();
        if !key.is_empty() {
            crate::clipboard::validate_output_key(key)?;
        }
    }
    if let Some(key) = &mut output_settings.cancel_key_after_early_open {
        *key = key.trim().to_lowercase();
        if !key.is_empty() {
            crate::clipboard::validate_output_key(key)?;
        }
    }
    if let Some(key) = &mut output_settings.recording_start_key {
        *key = key.trim().to_lowercase();
        if !key.is_empty() { crate::clipboard::validate_output_key(key)?; }
    }
    for delay in [output_settings.paste_delay_ms, output_settings.before_insert_delay_ms,
        output_settings.auto_submit_delay_ms, output_settings.recording_start_delay_ms]
        .into_iter().flatten()
    {
        if delay > 5000 {
            return Err("Output delays must be between 0 and 5000 milliseconds".into());
        }
    }

    let spoken_languages = crate::commands::language_detection::normalized_spoken_languages(
        spoken_languages, language_detection_window_secs,
    )?;
    let new_profile = settings::TranscriptionProfile {
        id: profile_id.clone(),
        name: name.clone(),
        language,
        spoken_languages,
        language_detection,
        language_detection_window_secs,
        chinese_script,
        translate_to_english,
        description: description.clone(),
        automatic_app_rules,
        system_prompt,
        stt_prompt_override_enabled,
        astra_prompt_mode,
        astra_prompt_id: normalize_astra_prompt_id(astra_prompt_id),
        astra_custom_prompt,
        gemini_neon_prompt: normalize_profile_llm_stt_prompt(gemini_neon_prompt),
        gemini_helium_prompt: normalize_profile_llm_stt_prompt(gemini_helium_prompt),
        stt_model_selection_override,
        include_in_cycle: include_in_cycle.unwrap_or(true), // Include in cycle by default
        push_to_talk,
        auto_shortcut_activation,
        preview_output_only_enabled,
        soniox_language_hints_strict,
        gemini_language_code_override,
        gemini_custom_vocabulary_override,
        llm_post_process_enabled,
        llm_prompt_override,
        llm_model_override,
        llm_live_stream_insert,
        output_settings,
        soniox_context_general_json: general_json.trim().to_string(),
        soniox_context_text: context_text.trim().to_string(),
        soniox_context_terms: context_terms,
    };

    // Create a corresponding shortcut binding (no default key assigned)
    let binding = ShortcutBinding {
        id: binding_id.clone(),
        name: name.clone(),
        description,
        default_binding: String::new(), // User will set the shortcut
        current_binding: String::new(),
    };

    // Add to settings
    settings.transcription_profiles.push(new_profile.clone());
    settings.bindings.insert(binding_id, binding);
    settings::write_settings_checked(&app, settings)?;

    Ok(new_profile)
}

/// Updates an existing transcription profile.
#[tauri::command]
#[specta::specta]
pub fn update_transcription_profile(
    app: AppHandle,
    payload: UpdateTranscriptionProfilePayload,
) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("updating a transcription profile")?;
    let UpdateTranscriptionProfilePayload {
        id,
        name,
        language,
        spoken_languages,
        language_detection,
        language_detection_window_secs,
        translate_to_english,
        automatic_app_rules,
        system_prompt,
        stt_prompt_override_enabled,
        astra_prompt_mode,
        astra_prompt_id,
        astra_custom_prompt,
        gemini_neon_prompt,
        gemini_helium_prompt,
        stt_model_selection_override,
        include_in_cycle,
        push_to_talk,
        auto_shortcut_activation,
        preview_output_only_enabled,
        soniox_language_hints_strict,
        gemini_language_code_override,
        gemini_custom_vocabulary_override,
        llm_settings,
        soniox_context_general_json,
        soniox_context_text,
        soniox_context_terms,
    } = payload;

    let mut settings = settings::get_settings(&app);

    settings::validate_transcription_profile_name(&settings, &name, Some(&id))?;
    let name = name.trim().to_string();

    let automatic_app_rules = automatic_app_rules
        .as_deref()
        .map(settings::normalize_automatic_app_rules)
        .transpose()?;

    if let Some(selection) = stt_model_selection_override.as_ref() {
        let mut candidate = settings.clone();
        settings::apply_stt_model_selection(&mut candidate, selection)?;
    }

    // Find and update the profile
    let profile = settings
        .transcription_profiles
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Profile with id '{}' not found", id))?;

    let description = if translate_to_english {
        format!("{} → English", name)
    } else {
        name.clone()
    };

    profile.name = name.clone();
    profile.language = language;
    profile.spoken_languages = crate::commands::language_detection::normalized_spoken_languages(
        spoken_languages, language_detection_window_secs,
    )?;
    profile.language_detection = language_detection;
    profile.language_detection_window_secs = language_detection_window_secs;
    profile.translate_to_english = translate_to_english;
    profile.description = description.clone();
    if let Some(automatic_app_rules) = automatic_app_rules {
        profile.automatic_app_rules = automatic_app_rules;
    }
    profile.system_prompt = system_prompt;
    profile.stt_prompt_override_enabled = stt_prompt_override_enabled;
    profile.astra_prompt_mode = astra_prompt_mode;
    profile.astra_prompt_id = normalize_astra_prompt_id(astra_prompt_id);
    profile.astra_custom_prompt = astra_custom_prompt;
    profile.gemini_neon_prompt = normalize_profile_llm_stt_prompt(gemini_neon_prompt);
    profile.gemini_helium_prompt = normalize_profile_llm_stt_prompt(gemini_helium_prompt);
    profile.stt_model_selection_override = stt_model_selection_override;
    profile.include_in_cycle = include_in_cycle;
    profile.push_to_talk = push_to_talk;
    profile.auto_shortcut_activation = auto_shortcut_activation;
    profile.preview_output_only_enabled = preview_output_only_enabled;
    profile.soniox_language_hints_strict = soniox_language_hints_strict;
    let gemini_language_code_override = gemini_language_code_override
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(language) = gemini_language_code_override.as_deref() {
        if language != "auto"
            && language != "os_input"
            && !crate::gemini_config::is_supported_exact_locale(language)
        {
            return Err(format!("Unsupported Gemini language locale: '{}'", language));
        }
    }
    profile.gemini_language_code_override = gemini_language_code_override;
    profile.gemini_custom_vocabulary_override = gemini_custom_vocabulary_override
        .map(|terms| crate::gemini_config::validate_vocabulary(&terms))
        .transpose()?;
    profile.llm_post_process_enabled = llm_settings.enabled;
    profile.llm_prompt_override = llm_settings.prompt_override;
    profile.llm_model_override = llm_settings.model_override;
    if let Some(live_stream_insert) = llm_settings.live_stream_insert {
        profile.llm_live_stream_insert = live_stream_insert;
    }
    let general_json = soniox_context_general_json.unwrap_or_default();
    let context_text = soniox_context_text.unwrap_or_default();
    let context_terms = settings::normalize_soniox_terms(&soniox_context_terms.unwrap_or_default());
    settings::build_soniox_context_from_parts(&general_json, &context_text, &context_terms)?;
    profile.soniox_context_general_json = general_json.trim().to_string();
    profile.soniox_context_text = context_text.trim().to_string();
    profile.soniox_context_terms = context_terms;

    // Update the binding name/description as well
    let binding_id = format!("transcribe_{}", id);
    if let Some(binding) = settings.bindings.get_mut(&binding_id) {
        binding.name = name;
        binding.description = description;
    }

    synchronize_active_profile_preview(&mut settings);
    validate_assignment(&settings, &binding_id)?;
    settings::write_settings_checked(&app, settings)?;
    drop(_settings_guard);
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({ "setting": "transcription_profiles" }),
    );
    refresh_soniox_live_preview_window(&app);
    Ok(())
}

/// Apply a validated model selection to only the active custom profile.
fn apply_active_profile_stt_model_selection_override(
    settings: &mut settings::AppSettings,
    selection: settings::SttModelSelection,
) -> Result<(), String> {
    let active_profile_id = settings.active_profile_id.clone();

    if active_profile_id == "default" {
        return Err("The default profile does not use an STT model override.".to_string());
    }

    let mut candidate = settings.clone();
    settings::apply_stt_model_selection(&mut candidate, &selection)?;

    let profile = settings
        .transcription_profiles
        .iter_mut()
        .find(|profile| profile.id == active_profile_id)
        .ok_or_else(|| format!("Profile with id '{}' not found", active_profile_id))?;
    profile.stt_model_selection_override = Some(selection);
    synchronize_active_profile_preview(settings);
    Ok(())
}

/// Changes only the STT provider/model override of the active custom profile.
/// Provider credentials and model-specific infrastructure remain global.
#[tauri::command]
#[specta::specta]
pub fn change_active_profile_stt_model_selection_override(
    app: AppHandle,
    selection: settings::SttModelSelection,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let local_model_id = (selection.provider == settings::TranscriptionProvider::Local)
        .then(|| selection.model_id.trim().to_string());
    apply_active_profile_stt_model_selection_override(&mut settings, selection)?;
    if let Some(model_id) = local_model_id {
        crate::commands::models::with_model_deletion_cancelled_for_selection(
            &app, &model_id, || settings::write_settings_checked(&app, settings),
        )??;
    } else {
        settings::write_settings_checked(&app, settings)?;
    }
    crate::tray::refresh_tray_menu(&app, None);
    Ok(())
}

#[cfg(test)]
mod stt_profile_model_tests {
    use super::{apply_active_profile_stt_model_selection_override, synchronize_active_profile_preview};
    use crate::settings::{
        get_default_settings, SttModelSelection, TranscriptionProfile, TranscriptionProvider,
    };

    #[test]
    fn profile_model_save_preserves_global_and_other_profiles_after_json_reload() {
        let mut settings = get_default_settings();
        settings.selected_model = "shared-local".to_string();
        let make_profile = |id: &str| -> TranscriptionProfile {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "language": "auto", "translate_to_english": false
            })).unwrap()
        };
        settings.transcription_profiles = vec![make_profile("a"), make_profile("b")];
        let other = SttModelSelection {
            provider: TranscriptionProvider::Local, model_id: "other-local".to_string(),
            provider_preset: String::new(),
        };
        settings.transcription_profiles[1].stt_model_selection_override = Some(other.clone());
        settings.active_profile_id = "a".to_string();
        let selection = SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            provider_preset: "groq".to_string(), model_id: "whisper-large-v3-turbo".to_string(),
        };
        let shared_remote = serde_json::to_value(&settings.remote_stt).unwrap();
        let shared_provider = settings.transcription_provider;
        apply_active_profile_stt_model_selection_override(&mut settings, selection.clone()).unwrap();
        let reloaded: crate::settings::AppSettings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(reloaded.active_profile_id, "a");
        assert_eq!(reloaded.selected_model, "shared-local");
        assert_eq!(reloaded.transcription_provider, shared_provider);
        assert_eq!(serde_json::to_value(&reloaded.remote_stt).unwrap(), shared_remote);
        assert_eq!(reloaded.transcription_profiles[0].stt_model_selection_override, Some(selection));
        assert_eq!(reloaded.transcription_profiles[1].stt_model_selection_override, Some(other));
    }

    #[test]
    fn invalid_profile_model_selection_does_not_change_saved_settings() {
        let mut settings = get_default_settings();
        settings.transcription_profiles.push(serde_json::from_value(serde_json::json!({
            "id": "a", "name": "A", "language": "auto", "translate_to_english": false
        })).unwrap());
        settings.active_profile_id = "a".to_string();
        let before = serde_json::to_value(&settings).unwrap();
        let invalid = SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            provider_preset: "missing-preset".to_string(), model_id: "model".to_string(),
        };
        assert!(apply_active_profile_stt_model_selection_override(&mut settings, invalid).is_err());
        assert_eq!(serde_json::to_value(&settings).unwrap(), before);
    }

    #[test]
    fn active_profile_model_change_is_scoped_and_default_profile_is_rejected() {
        let selection = SttModelSelection {
            provider: TranscriptionProvider::RemoteDeepgram,
            model_id: "nova-3".to_string(),
            provider_preset: String::new(),
        };
        let mut default_settings = get_default_settings();
        let default_provider = default_settings.transcription_provider;
        assert!(apply_active_profile_stt_model_selection_override(
            &mut default_settings,
            selection.clone(),
        )
        .is_err());
        assert_eq!(default_settings.transcription_provider, default_provider);

        let mut settings = get_default_settings();
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_test",
            "name": "Test",
            "language": "auto",
            "translate_to_english": false
        }))
        .unwrap();
        settings.active_profile_id = profile.id.clone();
        settings.transcription_profiles.push(profile);
        let global_provider = settings.transcription_provider;

        apply_active_profile_stt_model_selection_override(&mut settings, selection.clone())
            .unwrap();

        assert_eq!(settings.transcription_provider, global_provider);
        assert_eq!(
            settings.transcription_profiles[0].stt_model_selection_override,
            Some(selection)
        );
    }

    #[test]
    fn switching_models_and_enabling_live_output_respect_the_active_profile() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::Local;
        settings.selected_model = "global".into();
        settings.active_profile_id = "default".into();
        settings.native_streaming_live_output_models = vec!["global".into(), "custom".into()];
        super::set_default_preview(&mut settings, true);
        assert!(settings.soniox_live_preview_enabled);
        assert_eq!(settings.native_streaming_live_output_models, ["custom"]);

        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "p", "name": "P", "language": "auto", "translate_to_english": false
        })).unwrap();
        profile.preview_output_only_enabled = true;
        settings.transcription_profiles.push(profile);
        settings.active_profile_id = "p".into();
        let selection = SttModelSelection {
            provider: TranscriptionProvider::Local,
            model_id: "custom".into(),
            provider_preset: String::new(),
        };
        apply_active_profile_stt_model_selection_override(&mut settings, selection).unwrap();
        assert!(settings.native_streaming_live_output_models.is_empty());
        assert!(!super::set_native_live_output(&mut settings, "global", true));
        assert!(settings.transcription_profile("p").unwrap().preview_output_only_enabled);
        assert!(settings.soniox_live_preview_enabled);
        assert!(super::set_native_live_output(&mut settings, "custom", true));
        assert!(!settings.transcription_profile("p").unwrap().preview_output_only_enabled);
        assert!(settings.preview_output_only_enabled);
        assert_eq!(settings.native_streaming_live_output_models, ["global", "custom"]);
    }

    #[test]
    fn switching_to_a_direct_output_model_disables_preview_and_can_be_undone() {
        let model = |id: &str, supports_streaming: bool| -> crate::managers::model::ModelInfo {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "description": "", "filename": "", "url": null, "sha256": null,
                "size_mb": 0, "is_downloaded": true, "is_downloading": false, "partial_size": 0,
                "is_directory": false, "engine_type": "TranscribeCpp", "accuracy_score": 0.0,
                "speed_score": 0.0, "supports_translation": false,
                "supports_streaming": supports_streaming, "native_streaming_latency_kind": null,
                "supports_language_detection": false, "is_recommended": false,
                "supported_languages": [], "is_custom": false
            })).unwrap()
        };
        let moonshine = "handy-computer/moonshine-streaming-tiny-gguf";
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::Local;
        settings.active_profile_id = "default".into();
        settings.selected_model = "a".into();
        settings.native_streaming_live_output_models = vec!["b".into(), "c".into(), moonshine.into()];
        super::set_default_preview(&mut settings, true);

        // Preview stays on for models that cannot insert text directly.
        for other in [model("a", true), model("c", false), model(moonshine, true)] {
            settings.selected_model = other.id.clone();
            assert!(super::disable_preview_for_direct_output(&mut settings, &other).is_none());
            assert!(settings.preview_output_only_enabled && settings.soniox_live_preview_enabled);
        }

        let b = model("b", true);
        settings.selected_model = "b".into();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        assert!(super::disable_preview_for_direct_output(&mut settings, &b).is_none());
        settings.transcription_provider = TranscriptionProvider::Local;
        let previous = super::disable_preview_for_direct_output(&mut settings, &b).unwrap();
        assert!(!settings.preview_output_only_enabled && !settings.soniox_live_preview_enabled);
        assert_eq!(settings.native_streaming_live_output_models, ["b", "c", moonshine]);
        previous.restore(&mut settings);
        assert!(settings.preview_output_only_enabled && settings.soniox_live_preview_enabled);

        // A custom profile that inherits the global model loses only its own Preview.
        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "p", "name": "P", "language": "auto", "translate_to_english": false
        })).unwrap();
        profile.preview_output_only_enabled = true;
        settings.transcription_profiles.push(profile);
        settings.active_profile_id = "p".into();
        let previous = super::disable_preview_for_direct_output(&mut settings, &b).unwrap();
        assert!(!settings.transcription_profile("p").unwrap().preview_output_only_enabled);
        assert!(settings.preview_output_only_enabled);
        previous.restore(&mut settings);
        assert!(settings.transcription_profile("p").unwrap().preview_output_only_enabled);

        // A profile with its own model is not affected by the global one.
        settings.transcription_profiles.last_mut().unwrap().stt_model_selection_override =
            Some(SttModelSelection {
                provider: TranscriptionProvider::Local,
                model_id: "a".into(),
                provider_preset: String::new(),
            });
        assert!(super::disable_preview_for_direct_output(&mut settings, &b).is_none());
    }

    #[test]
    fn profile_preview_disables_direct_output_of_the_profile_model_only() {
        let preview_settings = |provider: TranscriptionProvider, model_id: &str| {
            let mut settings = get_default_settings();
            settings.transcription_provider = TranscriptionProvider::Local;
            settings.selected_model = "global-streaming".to_string();
            settings.native_streaming_live_output_models =
                vec!["global-streaming".to_string(), "profile-streaming".to_string()];
            let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
                "id": "a", "name": "A", "language": "auto", "translate_to_english": false
            })).unwrap();
            profile.preview_output_only_enabled = true;
            profile.stt_model_selection_override = Some(SttModelSelection {
                provider, model_id: model_id.to_string(), provider_preset: String::new(),
            });
            settings.transcription_profiles.push(profile);
            settings.active_profile_id = "a".to_string();
            synchronize_active_profile_preview(&mut settings);
            assert!(settings.soniox_live_preview_enabled);
            settings.native_streaming_live_output_models
        };
        assert_eq!(preview_settings(TranscriptionProvider::Local, "profile-streaming"),
            vec!["global-streaming".to_string()]);
        assert_eq!(preview_settings(TranscriptionProvider::RemoteSoniox, "stt-rt-v4"),
            vec!["global-streaming".to_string(), "profile-streaming".to_string()]);
    }

    #[test]
    fn profile_payloads_deserialize_astra_prompt_modes_and_default_to_inherit() {
        let minimal_add: super::AddTranscriptionProfilePayload =
            serde_json::from_value(serde_json::json!({
                "name": "Default Astra",
                "language": "auto",
                "translateToEnglish": false,
                "systemPrompt": "",
                "pushToTalk": true,
                "includeInCycle": true,
                "llmSettings": null,
                "sonioxContextGeneralJson": null,
                "sonioxContextText": null,
                "sonioxContextTerms": null
            }))
            .unwrap();
        assert_eq!(minimal_add.astra_prompt_mode, crate::settings::AstraPromptMode::Inherit);
        assert_eq!(minimal_add.astra_prompt_id, None);
        assert_eq!(minimal_add.astra_custom_prompt, "");
        assert_eq!(minimal_add.gemini_neon_prompt, Default::default());

        let explicit_update: super::UpdateTranscriptionProfilePayload =
            serde_json::from_value(serde_json::json!({
                "id": "p1",
                "name": "Astra Preset",
                "language": "auto",
                "translateToEnglish": false,
                "systemPrompt": "keep whisper",
                "sttPromptOverrideEnabled": true,
                "astraPromptMode": "preset",
                "astraPromptId": "  astra_prompt_42  ",
                "astraCustomPrompt": "custom draft",
                "geminiHeliumPrompt": { "mode": "custom", "id": null, "custom": "helium" },
                "includeInCycle": true,
                "pushToTalk": true,
                "previewOutputOnlyEnabled": false,
                "llmSettings": { "enabled": false, "promptOverride": null, "modelOverride": null },
                "sonioxContextGeneralJson": null,
                "sonioxContextText": null,
                "sonioxContextTerms": null
            }))
            .unwrap();
        assert_eq!(explicit_update.astra_prompt_mode, crate::settings::AstraPromptMode::Preset);
        assert_eq!(
            super::normalize_astra_prompt_id(explicit_update.astra_prompt_id),
            Some("astra_prompt_42".to_string())
        );
        assert_eq!(explicit_update.astra_custom_prompt, "custom draft");
        assert_eq!(explicit_update.gemini_neon_prompt, Default::default());
        assert_eq!(explicit_update.gemini_helium_prompt.custom, "helium");
        assert_eq!(super::normalize_astra_prompt_id(Some("   ".to_string())), None);
    }

    #[test]
    fn elevenlabs_live_streaming_distinguishes_scribe_v3_live_from_scribe_v3() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();

        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        assert!(super::uses_live_streaming_for_settings(&settings));

        settings.remote_stt.model_id = "scribe_v3".to_string();
        assert!(!super::uses_live_streaming_for_settings(&settings));
    }
}

/// Deletes a transcription profile and its associated shortcut binding.
#[tauri::command]
#[specta::specta]
pub fn delete_transcription_profile(app: AppHandle, id: String) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("deleting a transcription profile")?;
    let mut settings = settings::get_settings(&app);

    // Safety check: prevent deleting a profile that is currently in use
    // This includes both the globally active profile AND any profile captured
    // for the current recording session (e.g., via a profile-specific shortcut)
    let state = app.state::<crate::session_manager::ManagedSessionState>();
    let shared = partner(&settings, &format!("transcribe_{id}")).is_some();
    let session_state = if shared {
        state.try_lock().map_err(|_| "shared_shortcut_busy".to_string())?
    } else {
        crate::session_manager::lock_session_state(&state, "delete_transcription_profile")
    };
    let profile_in_use = match &*session_state {
        crate::session_manager::SessionState::Recording {
            captured_profile_id,
            ..
        } => settings.active_profile_id == id || captured_profile_id.as_ref() == Some(&id),
        crate::session_manager::SessionState::Processing { .. } => {
            // During processing, block if it's the active profile
            // (captured_profile_id is not stored in Processing state)
            settings.active_profile_id == id
        }
        crate::session_manager::SessionState::Idle => false,
    };
    drop(session_state); // Release lock before continuing

    if profile_in_use {
        if shared {
            return Err("shared_shortcut_busy".into());
        }
        return Err(
            "Cannot delete a profile that is currently in use for recording or processing"
                .to_string(),
        );
    }

    let before = settings.clone();
    // Find and remove the profile
    let original_len = settings.transcription_profiles.len();
    settings.transcription_profiles.retain(|p| p.id != id);

    if settings.transcription_profiles.len() == original_len {
        return Err(format!("Profile with id '{}' not found", id));
    }

    // If the deleted profile was valid, check if it was active
    if settings.active_profile_id == id {
        settings.active_profile_id = "default".to_string();
        synchronize_active_profile_preview(&mut settings);
    }

    // Unregister and remove the shortcut binding
    let binding_id = format!("transcribe_{}", id);
    settings.bindings.remove(&binding_id);
    commit_bindings(&app, &before, settings, &binding_id)?;

    refresh_soniox_live_preview_window(&app);
    Ok(())
}

/// Get the currently active transcription profile ID.
#[tauri::command]
#[specta::specta]
pub fn get_active_profile(app: AppHandle) -> String {
    let settings = settings::get_settings(&app);
    settings.active_profile_id.clone()
}

/// Set the active transcription profile.
/// Use "default" to revert to global settings.
#[tauri::command]
#[specta::specta]
pub fn set_active_profile(app: AppHandle, id: String) -> Result<(), String> {
    let settings = {
        let _settings_guard =
            settings::lock_settings_mutation("changing the active transcription profile")?;
        let mut settings = settings::get_settings(&app);

        // Validate: must be "default" or an existing profile ID
        if id != "default" && !settings.transcription_profiles.iter().any(|p| p.id == id) {
            return Err(format!("Profile '{}' not found", id));
        }

        settings.active_profile_id = id.clone();
        synchronize_active_profile_preview(&mut settings);
        settings::write_settings_checked(&app, settings.clone())?;
        settings
    };
    refresh_soniox_live_preview_window(&app);

    // Show overlay notification if enabled
    // Skip overlay if recording/processing is active to avoid hiding the recording overlay
    if settings.profile_switch_overlay_enabled {
        let show_overlay = {
            let state = app.state::<crate::session_manager::ManagedSessionState>();
            let state_guard =
                crate::session_manager::lock_session_state(&state, "set_active_profile");
            matches!(*state_guard, crate::session_manager::SessionState::Idle)
        };

        if show_overlay {
            let profile_name = if id == "default" {
                "Default".to_string()
            } else {
                settings
                    .transcription_profiles
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| id.clone())
            };
            crate::overlay::show_profile_switch_overlay(&app, &profile_name);
        }
    }

    // Emit event for UI sync
    let _ = app.emit("active-profile-changed", id);

    Ok(())
}

/// Cycle to the next transcription profile in the rotation.
/// Only profiles with include_in_cycle=true participate.
/// "default" profile is always included as the first option.
#[tauri::command]
#[specta::specta]
pub fn cycle_to_next_profile(app: AppHandle) -> Result<String, String> {
    let settings = settings::get_settings(&app);

    // Build list of cycleable profile IDs: "default" first, then profiles with include_in_cycle=true
    let mut cycle_ids: Vec<String> = vec!["default".to_string()];
    for profile in &settings.transcription_profiles {
        if profile.include_in_cycle {
            cycle_ids.push(profile.id.clone());
        }
    }

    // If only "default" is available (no other profiles in cycle), just ensure we're on default
    if cycle_ids.len() <= 1 {
        if settings.active_profile_id != "default" {
            // Active profile is not in cycle, switch back to default
            set_active_profile(app, "default".to_string())?;
            return Ok("default".to_string());
        }
        // Already on default and nothing else to cycle to
        return Ok("default".to_string());
    }

    // Find current index; if active profile is not in cycle list, start from 0 (default)
    let current_idx = cycle_ids
        .iter()
        .position(|id| id == &settings.active_profile_id)
        .unwrap_or(0);
    let next_idx = (current_idx + 1) % cycle_ids.len();
    let next_id = cycle_ids[next_idx].clone();

    // Use set_active_profile to handle the rest (overlay, events, etc.)
    set_active_profile(app, next_id.clone())?;

    Ok(next_id)
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_post_process_models(
    app: AppHandle,
    provider_id: String,
) -> Result<Vec<String>, String> {
    let settings = settings::get_settings(&app);

    // Find the provider
    if let Some(kind) = catalog::checked_kind(&settings, &provider_id)? {
        return Ok(catalog::models(kind));
    }
    let provider = settings
        .post_process_providers
        .iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| format!("Provider '{}' not found", provider_id))?;

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            return Ok(vec![APPLE_INTELLIGENCE_DEFAULT_MODEL_ID.to_string()]);
        }

        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            return Err("Apple Intelligence is only available on Apple silicon Macs running macOS 15 or later.".to_string());
        }
    }

    let api_key = crate::secure_keys::get_post_process_api_key(&provider_id);

    // Skip fetching if no API key for providers that typically need one
    if api_key.trim().is_empty() && provider.id != "custom" {
        return Err(format!(
            "API key is required for {}. Please add an API key to list available models.",
            provider.label
        ));
    }

    crate::llm_client::fetch_models(provider, api_key).await
}

/// Fetch models for a specific LLM feature.
/// Uses the proper API key based on the feature's configuration.
#[tauri::command]
#[specta::specta]
pub async fn fetch_llm_models(
    app: AppHandle,
    feature: settings::LlmFeature,
) -> Result<Vec<String>, String> {
    let settings = settings::get_settings(&app);

    // Get the resolved LLM config for this feature
    let config = settings
        .llm_config_for(feature)
        .ok_or_else(|| "No provider configured for this feature".to_string())?;

    // Find the provider details
    if let Some(kind) = catalog::checked_kind(&settings, &config.provider_id)? {
        return Ok(catalog::models(kind));
    }
    let provider = settings
        .post_process_providers
        .iter()
        .find(|p| p.id == config.provider_id)
        .ok_or_else(|| format!("Provider '{}' not found", config.provider_id))?;

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            return Ok(vec![APPLE_INTELLIGENCE_DEFAULT_MODEL_ID.to_string()]);
        }

        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            return Err("Apple Intelligence is only available on Apple silicon Macs running macOS 15 or later.".to_string());
        }
    }

    // Skip fetching if no API key for providers that typically need one
    if config.api_key.trim().is_empty() && provider.id != "custom" {
        return Err(format!(
            "API key is required for {}. Please add an API key to list available models.",
            provider.label
        ));
    }

    crate::llm_client::fetch_models(provider, config.api_key).await
}

/// What Extended Thinking does for a provider and model: whether reasoning is
/// mandatory, the level used while the toggle is off, and any remembered mode.
/// Starts a background download of OpenRouter's reasoning metadata when it is
/// missing; the `reasoning-policy-changed` event follows when it arrives.
#[tauri::command]
#[specta::specta]
pub async fn get_model_reasoning_status(
    app: AppHandle,
    provider_id: String,
    model: String,
) -> Result<crate::llm_reasoning::ModelReasoningStatus, String> {
    let settings = settings::get_settings(&app);
    catalog::require_api(&provider_id)?;
    let provider = settings
        .post_process_providers
        .iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| format!("Provider '{}' not found", provider_id))?;
    let status = crate::llm_client::model_reasoning_status(provider, &model)?;

    let api_key = crate::secure_keys::get_post_process_api_key(&provider_id);
    if !api_key.trim().is_empty() && !model.trim().is_empty() {
        let provider = provider.clone();
        tauri::async_runtime::spawn(async move {
            crate::llm_client::ensure_openrouter_metadata(&provider, api_key).await;
        });
    }
    Ok(status)
}

/// Forgets the reasoning mode remembered for a provider and model.
#[tauri::command]
#[specta::specta]
pub fn reset_learned_reasoning_mode(
    app: AppHandle,
    provider_id: String,
    model: String,
) -> Result<(), String> {
    let settings = settings::get_settings(&app);
    catalog::require_api(&provider_id)?;
    let provider = settings
        .post_process_providers
        .iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| format!("Provider '{}' not found", provider_id))?;
    crate::llm_client::reset_learned_reasoning_mode(provider, &model)
}

#[tauri::command]
#[specta::specta]
pub fn set_post_process_selected_prompt(app: AppHandle, id: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);

    // Verify the prompt exists
    if !settings.post_process_prompts.iter().any(|p| p.id == id) {
        return Err(format!("Prompt with id '{}' not found", id));
    }

    settings.post_process_selected_prompt_id = Some(id);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_mute_while_recording_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.mute_while_recording = enabled;
    settings::write_settings(&app, settings);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_mute_immediately_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing immediate recording mute")?;
    let mut settings = settings::get_settings(&app);
    settings.mute_immediately = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_pause_media_while_recording_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.pause_media_while_recording = enabled;
    settings::write_settings(&app, settings);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_queue_recording_during_processing_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let _settings_guard =
        settings::lock_settings_mutation("changing recording queue during processing")?;
    let mut settings = settings::get_settings(&app);
    settings.queue_recording_during_processing = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_save_cancelled_recordings_in_history_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    update_settings(
        &app,
        "changing saving cancelled recordings in history",
        |current| {
            current.save_cancelled_recordings_in_history = enabled;
        },
    )
}

#[tauri::command]
#[specta::specta]
pub fn change_filter_silence_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let _settings_guard = settings::lock_settings_mutation("changing Filter Silence")?;

    // Don't allow recorder reconfiguration while an active capture is in progress.
    if let Some(audio_mgr) = app.try_state::<Arc<AudioRecordingManager>>() {
        if audio_mgr.is_recording() {
            return Err("Cannot change Filter Silence while recording is active".to_string());
        }
    }

    let mut settings = settings::get_settings(&app);
    let previous = settings.filter_silence;
    if previous == enabled {
        return Ok(());
    }
    settings.filter_silence = enabled;
    settings::write_settings_checked(&app, settings)?;

    if let Some(audio_mgr) = app.try_state::<Arc<AudioRecordingManager>>() {
        // Recording may start between the pre-check and invalidation; rollback to avoid
        // persisting a setting that could not be safely applied.
        if let Err(error) = audio_mgr.invalidate_recorder() {
            let mut rollback = settings::get_settings(&app);
            rollback.filter_silence = previous;
            settings::write_settings_checked(&app, rollback).map_err(|rollback_error| {
                format!("{error}; failed to restore Filter Silence setting: {rollback_error}")
            })?;
            return Err(error);
        }
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_user_prompt_setting(app: AppHandle, prompt: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_user_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_max_chars_setting(app: AppHandle, max_chars: usize) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_max_chars = max_chars;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_protect_target_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_protect_target = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_restore_on_error_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_restore_on_error = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_allow_no_selection_setting(
    app: AppHandle,
    allowed: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_allow_no_selection = allowed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_no_selection_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_no_selection_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_no_selection_user_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_no_selection_user_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_allow_quick_tap_setting(
    app: AppHandle,
    allowed: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_allow_quick_tap = allowed;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_quick_tap_threshold_ms_setting(
    app: AppHandle,
    threshold_ms: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_quick_tap_threshold_ms = threshold_ms.clamp(100, 2000);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_quick_tap_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_quick_tap_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_quick_tap_user_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_quick_tap_user_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn set_ai_replace_provider(app: AppHandle, provider_id: Option<String>) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if let Some(ref pid) = provider_id {
        validate_provider_exists(&settings, pid)?;
    }
    settings.ai_replace_provider_id = provider_id;
    settings::write_settings_checked(&app, settings)?;
    crate::commands::api_keys::notify(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_api_key_setting(
    app: AppHandle,
    provider_id: String,
    api_key: String,
) -> Result<(), String> {
    let settings = settings::get_settings(&app);
    validate_provider_exists(&settings, &provider_id)?;

    crate::secure_keys::set_ai_replace_api_key(&provider_id, &api_key)
        .map_err(|e| format!("Failed to store API key: {}", e))
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_model_setting(
    app: AppHandle,
    provider_id: String,
    model: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    validate_provider_exists(&settings, &provider_id)?;
    settings.ai_replace_models.insert(provider_id, model);
    settings::write_settings_checked(&app, settings)
}

// ============================================================================
// Voice Command LLM Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn set_voice_command_provider(
    app: AppHandle,
    provider_id: Option<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    if let Some(ref pid) = provider_id {
        validate_provider_exists(&settings, pid)?;
    }
    settings.voice_command_provider_id = provider_id;
    settings::write_settings_checked(&app, settings)?;
    crate::commands::api_keys::notify(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_api_key_setting(
    app: AppHandle,
    provider_id: String,
    api_key: String,
) -> Result<(), String> {
    let settings = settings::get_settings(&app);
    validate_provider_exists(&settings, &provider_id)?;

    crate::secure_keys::set_voice_command_api_key(&provider_id, &api_key)
        .map_err(|e| format!("Failed to store API key: {}", e))
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_model_setting(
    app: AppHandle,
    provider_id: String,
    model: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    validate_provider_exists(&settings, &provider_id)?;
    settings.voice_command_models.insert(provider_id, model);
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_enabled = enabled;
    sync_feature_shortcut_registration(&app, &settings, "send_to_extension", enabled)?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_user_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_user_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_enabled = enabled;
    sync_feature_shortcut_registration(
        &app,
        &settings,
        "send_to_extension_with_selection",
        enabled,
    )?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_allow_no_voice_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_allow_no_voice = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_quick_tap_threshold_ms_setting(
    app: AppHandle,
    threshold_ms: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_quick_tap_threshold_ms = threshold_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_to_extension_with_selection_no_voice_system_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_to_extension_with_selection_no_voice_system_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_ai_replace_selection_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.ai_replace_selection_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_voice_command_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.voice_command_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_auto_open_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.connector_auto_open_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_auto_open_url_setting(app: AppHandle, url: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.connector_auto_open_url = url;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_enabled_setting(
    app: AppHandle,
    enabled: bool,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let previous_enabled = settings.connector_enabled;
    if previous_enabled == enabled {
        return Ok(());
    }
    settings.connector_enabled = enabled;
    settings::write_settings_checked(&app, settings)?;

    if enabled {
        if let Err(err) = connector_manager.restart_server() {
            let mut rollback_settings = settings::get_settings(&app);
            rollback_settings.connector_enabled = previous_enabled;
            settings::write_settings(&app, rollback_settings);
            return Err(err);
        }
    } else {
        connector_manager.stop_server();
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_allow_any_cors_setting(
    app: AppHandle,
    enabled: bool,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let previous_enabled = settings.connector_allow_any_cors;
    if previous_enabled == enabled {
        return Ok(());
    }
    settings.connector_allow_any_cors = enabled;
    settings::write_settings_checked(&app, settings)?;

    if let Err(err) = connector_manager.restart_server() {
        let mut rollback_settings = settings::get_settings(&app);
        rollback_settings.connector_allow_any_cors = previous_enabled;
        settings::write_settings(&app, rollback_settings);
        let _ = connector_manager.restart_server();
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_cors_setting(
    app: AppHandle,
    cors: String,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let previous_cors = settings.connector_cors.clone();
    let normalized_cors = crate::managers::connector::normalize_connector_cors_setting(&cors)?;
    if previous_cors == normalized_cors {
        return Ok(());
    }
    settings.connector_cors = normalized_cors;
    settings::write_settings_checked(&app, settings)?;

    if let Err(err) = connector_manager.restart_server() {
        let mut rollback_settings = settings::get_settings(&app);
        rollback_settings.connector_cors = previous_cors;
        settings::write_settings(&app, rollback_settings);
        let _ = connector_manager.restart_server();
        return Err(err);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_encryption_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.connector_encryption_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_port_setting(
    app: AppHandle,
    port: u16,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let previous_port = settings.connector_port;

    settings.connector_port = port;
    settings::write_settings_checked(&app, settings)?;

    // Restart server on new port if it was enabled (start_server checks enabled state)
    if let Err(change_err) = connector_manager.restart_on_port(port) {
        // Rollback setting if restart failed
        let mut rollback_settings = settings::get_settings(&app);
        rollback_settings.connector_port = previous_port;
        settings::write_settings(&app, rollback_settings);
        return Err(change_err);
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_connector_password_setting(
    app: AppHandle,
    password: String,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    let trimmed = password.trim().to_string();
    if trimmed.is_empty() {
        return Err("Connector password cannot be empty".to_string());
    }
    if trimmed.len() < MIN_CONNECTOR_PASSWORD_LEN {
        return Err(format!(
            "Connector password must be at least {} characters long.",
            MIN_CONNECTOR_PASSWORD_LEN
        ));
    }

    let _guard = settings::lock_settings_mutation("changing the connector password")?;
    let mut settings = settings::get_settings(&app);

    if settings.connector_password == trimmed {
        // Going back to the current password cancels a change in progress.
        if settings.connector_pending_password.is_some() {
            settings.connector_pending_password = None.into();
            settings::write_connector_settings(&app, settings)?;
            connector_manager.clear_sessions();
        }
        return Ok(());
    }

    log::info!("User changing connector password - using two-phase commit");
    settings.connector_pending_password = Some(trimmed.clone()).into();
    settings.connector_password_user_set = true;
    settings::write_connector_settings(&app, settings.clone())?;
    connector_manager.refresh_crypto_state(
        &settings.connector_password,
        settings.connector_pending_password.as_deref(),
    );
    connector_manager.clear_sessions();

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn rotate_connector_password_now(
    app: AppHandle,
    connector_manager: State<'_, Arc<crate::managers::connector::ConnectorManager>>,
) -> Result<(), String> {
    if !connector_manager.is_online() {
        return Err(
            "Password rotation is only available while the browser extension is online."
                .to_string(),
        );
    }

    let guard = settings::lock_settings_mutation("rotating the connector password")?;
    let mut settings = settings::get_settings(&app);
    if settings.connector_pending_password.is_some() {
        return Err(
            "A connector password rotation is already pending. Wait for the extension to acknowledge it first."
                .to_string(),
        );
    }

    let mut new_password = generate_random_connector_password()?;
    if settings.connector_password == new_password {
        new_password = generate_random_connector_password()?;
    }

    log::info!("Rotating connector password now for the connected browser extension");
    settings.connector_pending_password = Some(new_password.clone()).into();
    settings.connector_password_user_set = true;
    settings::write_connector_settings(&app, settings.clone())?;
    connector_manager.refresh_crypto_state(
        &settings.connector_password,
        settings.connector_pending_password.as_deref(),
    );
    connector_manager.clear_sessions();
    drop(guard);

    let deadline = std::time::Instant::now()
        + std::time::Duration::from_millis(CONNECTOR_PASSWORD_ROTATION_WAIT_MS);

    while std::time::Instant::now() < deadline {
        let current = settings::get_settings(&app);
        if current.connector_password == new_password
            && current.connector_pending_password.is_none()
        {
            return Ok(());
        }

        tokio::time::sleep(std::time::Duration::from_millis(
            CONNECTOR_PASSWORD_ROTATION_POLL_MS,
        ))
        .await;
    }

    let current = settings::get_settings(&app);
    if current.connector_password == new_password && current.connector_pending_password.is_none() {
        return Ok(());
    }

    Err(
        "Password rotation is still pending. The app will keep accepting both the current and pending connector passwords until the browser extension acknowledges the change."
            .to_string(),
    )
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_capture_command_setting(
    app: AppHandle,
    command: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_capture_command = command;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_capture_method_setting(
    app: AppHandle,
    method: settings::ScreenshotCaptureMethod,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_capture_method = method;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_native_region_capture_mode_setting(
    app: AppHandle,
    mode: settings::NativeRegionCaptureMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.native_region_capture_mode = mode;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_folder_setting(app: AppHandle, folder: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_folder = folder;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_require_recent_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_require_recent = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_timeout_seconds_setting(
    app: AppHandle,
    seconds: u32,
) -> Result<(), String> {
    if !(settings::SCREENSHOT_TIMEOUT_MIN_SECONDS..=settings::SCREENSHOT_TIMEOUT_MAX_SECONDS)
        .contains(&seconds)
    {
        return Err(format!(
            "Screenshot timeout must be between {} and {} seconds",
            settings::SCREENSHOT_TIMEOUT_MIN_SECONDS,
            settings::SCREENSHOT_TIMEOUT_MAX_SECONDS
        ));
    }
    let mut settings = settings::get_settings(&app);
    settings.screenshot_timeout_seconds = seconds;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_include_subfolders_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_include_subfolders = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_allow_no_voice_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_allow_no_voice = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_no_voice_default_prompt_setting(
    app: AppHandle,
    prompt: String,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.screenshot_no_voice_default_prompt = prompt;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_screenshot_quick_tap_threshold_ms_setting(
    app: AppHandle,
    threshold_ms: u32,
) -> Result<(), String> {
    if !(settings::SCREENSHOT_QUICK_TAP_MIN_MS..=settings::SCREENSHOT_QUICK_TAP_MAX_MS)
        .contains(&threshold_ms)
    {
        return Err(format!(
            "Screenshot quick-tap threshold must be between {} and {} ms",
            settings::SCREENSHOT_QUICK_TAP_MIN_MS,
            settings::SCREENSHOT_QUICK_TAP_MAX_MS
        ));
    }
    let mut settings = settings::get_settings(&app);
    settings.screenshot_quick_tap_threshold_ms = threshold_ms;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_screenshot_to_extension_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_screenshot_to_extension_enabled = enabled;
    sync_feature_shortcut_registration(&app, &settings, "send_screenshot_to_extension", enabled)?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_send_screenshot_to_extension_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.send_screenshot_to_extension_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_annotate_screenshot_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.annotate_screenshot_enabled = enabled;
    sync_feature_shortcut_registration(
        &app,
        &settings,
        settings::ANNOTATE_SCREENSHOT_BINDING_ID,
        enabled,
    )?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_annotate_screenshot_push_to_talk_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.annotate_screenshot_push_to_talk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_annotate_screenshot_paste_delay_ms_setting(
    app: AppHandle,
    delay_ms: u32,
) -> Result<(), String> {
    let clamped = settings::clamp_annotate_screenshot_paste_delay_ms(delay_ms);
    let mut settings = settings::get_settings(&app);
    settings.annotate_screenshot_paste_delay_ms = clamped;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_app_language_setting(app: AppHandle, language: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.app_language = language.clone();
    settings::write_settings(&app, settings);

    // Refresh the tray menu with the new language
    tray::refresh_tray_menu(&app, Some(&language));

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_show_tray_icon_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.show_tray_icon = enabled;
    settings::write_settings_checked(&app, settings)?;

    tray::set_tray_visibility(&app, enabled);
    // Hiding the tray must cancel any active blink loop. Showing it while the
    // app is busy should resume blinking according to the current settings.
    tray::refresh_tray_icon(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_show_tray_shortcut_guide_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.show_tray_shortcut_guide = enabled;
    settings::write_settings(&app, settings);

    tray::refresh_tray_menu(&app, None);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tray_icon_blinking_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tray_icon_blinking_enabled = enabled;
    if enabled {
        settings.tray_icon_blink_on_recording = true;
        settings.tray_icon_blink_on_processing = true;
    }
    settings::write_settings_checked(&app, settings)?;

    tray::refresh_tray_icon(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tray_icon_blink_on_recording_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tray_icon_blink_on_recording = enabled;
    settings::write_settings_checked(&app, settings)?;

    tray::refresh_tray_icon(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tray_icon_blink_on_processing_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tray_icon_blink_on_processing = enabled;
    settings::write_settings_checked(&app, settings)?;

    tray::refresh_tray_icon(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tray_icon_blink_frequency_hz_setting(
    app: AppHandle,
    frequency_hz: f64,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tray_icon_blink_frequency_hz =
        settings::normalize_tray_icon_blink_frequency_hz(frequency_hz);
    settings::write_settings_checked(&app, settings)?;

    tray::refresh_tray_icon(&app);

    Ok(())
}

// ============================================================================
// Shortcut Engine Settings
// ============================================================================

/// Get the currently active (running) shortcut engine.
/// This returns the engine that was selected at app startup, not the configured one.
/// On Windows, reads from app state. On other platforms, always returns Tauri.
#[tauri::command]
#[specta::specta]
pub fn get_current_shortcut_engine(app: AppHandle) -> ShortcutEngine {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        active_shortcut_engine(&app)
    }
    #[cfg(target_os = "macos")]
    {
        if crate::platform_shortcuts::macos_uses_handy_keys(&app) { ShortcutEngine::HandyKeys }
        else { ShortcutEngine::Tauri }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = app;
        ShortcutEngine::Tauri
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn active_shortcut_engine(app: &AppHandle) -> ShortcutEngine {
    if let Some(active_engine_state) = app.try_state::<ActiveShortcutEngine>() {
        if let Ok(engine) = active_engine_state.lock() {
            return *engine;
        }
    }
    settings::get_settings(app).shortcut_engine
}

/// Set the shortcut engine setting (requires app restart to take effect).
/// Linux supports Tauri or None; macOS selects its backend automatically.
#[tauri::command]
#[specta::specta]
pub fn set_shortcut_engine_setting(app: AppHandle, engine: ShortcutEngine) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if engine == ShortcutEngine::None {
            return Err("The None shortcut backend is only available on Linux".to_string());
        }
        let _guard = settings::lock_settings_mutation("switching shortcut engine")?;
        let mut settings = settings::get_settings(&app);
        let old_engine = settings.shortcut_engine;

        // If no change, return early
        if old_engine == engine {
            return Ok(());
        }

        info!(
            "Setting shortcut engine to {:?} (was {:?}) - requires restart",
            engine, old_engine
        );

        let _edit = crate::platform_shortcuts::invalidate_shared(&app, shared_ids(&settings))?;
        settings.shortcut_engine = engine;

        // When switching to Tauri engine, clear any incompatible bindings
        // so they show as "Click to set" instead of appearing valid but not working
        if engine == ShortcutEngine::Tauri {
            for binding in settings.bindings.values_mut() {
                if !binding.current_binding.is_empty()
                    && !is_shortcut_tauri_compatible(&binding.current_binding)
                {
                    warn!(
                        "Clearing incompatible binding '{}' (was: {})",
                        binding.id, binding.current_binding
                    );
                    binding.current_binding = String::new();
                }
            }
        }

        settings::write_settings_checked(&app, settings)?;

        // Emit event to notify frontend of the change
        let _ = app.emit(
            "settings-changed",
            serde_json::json!({
                "setting": "shortcut_engine",
                "value": engine,
                "requires_restart": true
            }),
        );

        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        if !matches!(engine, ShortcutEngine::Tauri | ShortcutEngine::None) {
            return Err("Linux supports only Tauri or None shortcut backends".to_string());
        }
        let _guard = settings::lock_settings_mutation("changing the shortcut backend")?;
        let mut settings = settings::get_settings(&app);
        if settings.shortcut_engine == engine { return Ok(()); }
        settings.shortcut_engine = engine;
        // Keep every saved binding so switching back does not lose user choices.
        settings::write_settings_checked(&app, settings)?;
        let _ = app.emit("settings-changed", serde_json::json!({
            "setting": "shortcut_engine", "value": engine, "requires_restart": true
        }));
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, engine);
        Err("Shortcut engine selection is unavailable on this platform".to_string())
    }
}

/// Get the list of shortcuts that are incompatible with the Tauri engine.
/// Used by the UI to show which shortcuts will be disabled when switching to Tauri.
/// On non-Windows platforms, returns an empty list.
#[tauri::command]
#[specta::specta]
pub fn get_tauri_incompatible_shortcuts(app: AppHandle) -> Vec<ShortcutBinding> {
    #[cfg(target_os = "windows")]
    {
        let settings = settings::get_settings(&app);
        settings
            .bindings
            .values()
            .filter(|b| {
                !b.current_binding.is_empty() && !is_shortcut_tauri_compatible(&b.current_binding)
            })
            .cloned()
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Vec::new()
    }
}

/// Validate that a shortcut has valid structure.
/// Empty string is allowed and means "unbound".
/// On Windows, validation follows the configured shortcut engine.
/// On other platforms, tauri-plugin-global-shortcut requires a main key.
fn validate_shortcut_string(app: &AppHandle, raw: &str) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        let normalized = normalize_shortcut_binding(raw);
        let settings = get_settings(app);

        match settings.shortcut_engine {
            ShortcutEngine::Tauri | ShortcutEngine::None => {
                if is_shortcut_tauri_compatible(&normalized) {
                    Ok(())
                } else {
                    Err("Shortcut is not compatible with the Tauri engine. Switch to HandyKeys or rdev for lock keys or modifier-only shortcuts.".to_string())
                }
            }
            ShortcutEngine::HandyKeys => shortcut_handy_keys::validate_shortcut(&normalized),
            ShortcutEngine::Rdev => {
                crate::managers::key_listener::parse_shortcut_string(&normalized).map(|_| ())
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        if crate::platform_shortcuts::macos_uses_handy_keys(app) {
            return shortcut_handy_keys::validate_shortcut(raw);
        }
        let _ = app;
        let normalized = normalize_shortcut_binding(raw);
        let modifiers = [
            "ctrl", "control", "shift", "alt", "option", "meta", "command", "cmd", "super", "win",
            "windows",
        ];
        let has_non_modifier = normalized
            .split('+')
            .any(|part| !modifiers.contains(&part.trim().to_lowercase().as_str()));

        if has_non_modifier {
            Ok(())
        } else {
            Err("Shortcut must include a main key (letter, number, F-key, etc.) in addition to modifiers".into())
        }
    }
}

/// Temporarily unregister every active binding while the user is recording a
/// new shortcut in the UI. This prevents another action from firing or
/// swallowing the keys being captured.
pub fn suspend_all_shortcuts(app: &AppHandle) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("suspending shortcuts")?;
    let settings = get_settings(app);
    let _edit = crate::platform_shortcuts::invalidate_shared(app, shared_ids(&settings))?;
    for (id, binding) in &settings.bindings {
        if secondary(&settings, id) || id == "cancel"
            || binding.current_binding.trim().is_empty()
            || !is_binding_enabled_for_settings(&settings, id)
            || !is_binding_currently_registered(app, &binding)
        {
            continue;
        }

        if let Err(error) = unregister_shortcut(app, binding.clone()) {
            log::debug!(
                "suspend_all_shortcuts: failed to unregister '{}': {}",
                id,
                error
            );
        }
    }
    Ok(())
}

/// Re-register every binding that should currently be active after shortcut
/// recording ends. Registration is idempotent from this helper's perspective:
/// already-active or feature-disabled bindings are skipped.
pub fn resume_all_shortcuts(app: &AppHandle) {
    let Ok(_guard) = settings::lock_settings_mutation("resuming shortcuts") else {
        error!("Cannot resume shortcuts: settings lock unavailable");
        return;
    };
    let settings = get_settings(app);
    for (id, binding) in &settings.bindings {
        if secondary(&settings, id) || id == "cancel"
            || binding.current_binding.trim().is_empty()
            || !is_binding_enabled_for_settings(&settings, id)
            || is_binding_currently_registered(app, binding)
        {
            continue;
        }

        if let Err(error) = register_shortcut(app, binding.clone()) {
            log::debug!(
                "resume_all_shortcuts: failed to register '{}': {}",
                id,
                error
            );
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn suspend_all_bindings(app: AppHandle) -> Result<(), String> {
    suspend_all_shortcuts(&app)
}

#[tauri::command]
#[specta::specta]
pub fn resume_all_bindings(app: AppHandle) -> Result<(), String> {
    resume_all_shortcuts(&app);
    Ok(())
}

/// Legacy single-binding command retained for compatibility with older
/// frontend bundles. New code should use [`suspend_all_bindings`].
#[tauri::command]
#[specta::specta]
pub fn suspend_binding(app: AppHandle, id: String) -> Result<(), String> {
    let _guard = settings::lock_settings_mutation("suspending a shortcut")?;
    let settings = get_settings(&app);
    let _edit = if partner(&settings, &id).is_some() {
        crate::platform_shortcuts::invalidate_shared(&app, shared_ids(&settings))?
    } else { None };
    let owner = if secondary(&settings, &id) { partner(&settings, &id).unwrap() } else { &id };
    if let Some(b) = settings.bindings.get(owner).cloned() {
        if let Err(e) = unregister_shortcut(&app, b) {
            error!("suspend_binding error for id '{}': {}", id, e);
            return Err(e);
        }
    }
    Ok(())
}

/// Legacy single-binding command retained for compatibility with older
/// frontend bundles. New code should use [`resume_all_bindings`].
#[tauri::command]
#[specta::specta]
pub fn resume_binding(app: AppHandle, id: String) -> Result<(), String> {
    let settings = get_settings(&app);
    let owner = if secondary(&settings, &id) { partner(&settings, &id).unwrap() } else { &id };
    if let Some(b) = settings.bindings.get(owner).cloned() {
        if let Err(e) = register_shortcut(&app, b) {
            error!("resume_binding error for id '{}': {}", id, e);
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
static CANCEL_SHORTCUT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(not(target_os = "linux"))]
static CANCEL_SHORTCUT_MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn register_cancel_shortcut(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    crate::platform_shortcuts::secure_input::register_cancel_fallback(app);
    set_cancel_shortcut_registered(app, true);
}

pub fn unregister_cancel_shortcut(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    crate::platform_shortcuts::secure_input::unregister_cancel_fallback(app);
    set_cancel_shortcut_registered(app, false);
}

fn set_cancel_shortcut_registered(app: &AppHandle, registered: bool) {
    // Cancel shortcut is disabled on Linux due to instability with dynamic shortcut registration
    #[cfg(target_os = "linux")]
    {
        let _ = (app, registered);
        return;
    }

    #[cfg(not(target_os = "linux"))]
    {
        let app_clone = app.clone();
        let request = CANCEL_SHORTCUT_REQUEST.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        tauri::async_runtime::spawn_blocking(move || {
            // Start/stop can enqueue tasks faster than the runtime executes
            // them. Apply only the latest requested state, serially.
            let _mutation = CANCEL_SHORTCUT_MUTATION.lock().unwrap_or_else(|error| error.into_inner());
            if CANCEL_SHORTCUT_REQUEST.load(std::sync::atomic::Ordering::SeqCst) != request {
                return;
            }
            if let Some(cancel_binding) = get_settings(&app_clone).bindings.get("cancel").cloned() {
                if registered {
                    #[cfg(target_os = "windows")]
                    if crate::media_key_shortcuts::is_registered(&app_clone, &cancel_binding.id) {
                        return;
                    }
                    if shortcut_handy_keys::is_registered(&app_clone, &cancel_binding.id) {
                        return;
                    }
                    if let Err(e) = register_shortcut(&app_clone, cancel_binding) {
                        eprintln!("Failed to register cancel shortcut: {}", e);
                    }
                } else {
                    // It may already have been removed by engine reconfiguration.
                    let _ = unregister_shortcut(&app_clone, cancel_binding);
                }
            }
        });
    }
}

pub fn register_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    if shortcuts_disabled(app) { return Ok(()); }
    if binding.current_binding.trim().is_empty() {
        return Ok(());
    }

    // A configured engine change takes effect only after restart, so runtime
    // mutations must continue using the engine that actually owns shortcuts.
    #[cfg(target_os = "windows")]
    {
        match active_shortcut_engine(app) {
            ShortcutEngine::Tauri | ShortcutEngine::None => {
                // Check if the shortcut is compatible with Tauri engine
                if !is_shortcut_tauri_compatible(&binding.current_binding) {
                    // Return error - incompatible shortcuts are not allowed in Tauri mode
                    let error_msg = format!(
                        "Shortcut '{}' is not compatible with Tauri engine. To use lock keys or modifier-only shortcuts, switch to the HandyKeys or rdev engine in Settings → Debug → Experimental Features.",
                        binding.current_binding
                    );
                    warn!("{}", error_msg);
                    return Err(error_msg);
                }
                if crate::media_key_shortcuts::is_media_key_shortcut(&binding.current_binding) {
                    return crate::media_key_shortcuts::register_shortcut(app, binding);
                }
                register_shortcut_tauri(app, binding)
            }
            ShortcutEngine::HandyKeys => {
                if crate::media_key_shortcuts::is_media_key_shortcut(&binding.current_binding) {
                    return crate::media_key_shortcuts::register_shortcut(app, binding);
                }
                shortcut_handy_keys::register_shortcut(app, binding)
            }
            ShortcutEngine::Rdev => register_shortcut_via_rdev(app, binding),
        }
    }

    // On other platforms, use tauri-plugin-global-shortcut with rdev fallback
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        if crate::platform_shortcuts::macos_uses_handy_keys(app) {
            return shortcut_handy_keys::register_shortcut(app, binding);
        }
        crate::platform_shortcuts::tauri_backend::register_shortcut(app, binding)
    }
}

/// Check if a shortcut string is compatible with tauri-plugin-global-shortcut.
/// Returns false for keys that only rdev supports (Caps Lock, Num Lock, modifier-only, etc.)
pub fn is_shortcut_tauri_compatible(shortcut: &str) -> bool {
    let normalized = normalize_shortcut_binding(shortcut);
    let parts: Vec<&str> = normalized.split('+').map(|s| s.trim()).collect();

    // Keys that only rdev supports
    let rdev_only_keys = [
        "capslock",
        "caps_lock",
        "caps",
        "numlock",
        "num_lock",
        "scrolllock",
        "scroll_lock",
        "pause",
    ];

    // Check if any part is an rdev-only key
    for part in &parts {
        if rdev_only_keys.contains(part) {
            return false;
        }
    }

    // Check for modifier-only shortcuts (no main key)
    let modifiers = [
        "ctrl", "control", "shift", "alt", "option", "meta", "command", "cmd", "super", "win",
        "windows",
    ];
    let has_non_modifier = parts.iter().any(|part| !modifiers.contains(part));

    if !has_non_modifier {
        // Modifier-only shortcut - not supported by Tauri
        return false;
    }

    // Try to parse with tauri-plugin to verify (normalizing media-key aliases)
    let tauri_normalized = crate::media_key_shortcuts::normalize_shortcut_for_tauri(&normalized);
    tauri_normalized.parse::<Shortcut>().is_ok()
}

fn normalize_shortcut_binding(raw: &str) -> String {
    let mut normalized = raw.trim().to_lowercase();
    // Legacy frontend token used "numpad +" which collides with '+' as the delimiter.
    normalized = normalized.replace("numpad +", "numadd");
    normalized.replace("numpad+", "numadd")
}

/// Engine-agnostic shape of a shortcut: per modifier family the pressed sides
/// (empty = either side) and the main key.
#[derive(Debug, Default, PartialEq)]
struct ShortcutShape {
    modifiers: [Option<HashSet<char>>; 4],
    key: Option<String>,
}

fn shortcut_shape(raw: &str) -> Option<ShortcutShape> {
    let normalized = normalize_shortcut_binding(raw);
    if normalized.is_empty() {
        return None;
    }
    let mut shape = ShortcutShape::default();
    for part in normalized.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        let compact = part.replace(['_', ' '], "");
        let (family_and_side, side) = match compact.as_str() {
            p if p.starts_with('l') && p.len() > 1 => (&p[1..], Some('l')),
            p if p.starts_with('r') && p.len() > 1 => (&p[1..], Some('r')),
            p if p.ends_with("left") => (&p[..p.len() - 4], Some('l')),
            p if p.ends_with("right") => (&p[..p.len() - 5], Some('r')),
            p => (p, None),
        };
        let family = match family_and_side {
            "ctrl" | "control" => Some(0),
            "shift" => Some(1),
            "alt" | "opt" | "option" => Some(2),
            "win" | "windows" | "super" | "meta" | "cmd" | "command" => Some(3),
            _ => None,
        };
        let family = match (family, compact.as_str()) {
            (_, "altgr") => Some((2, Some('r'))),
            (Some(family), _) => Some((family, side)),
            (None, _) => None,
        };
        match family {
            Some((family, side)) => {
                let sides = shape.modifiers[family].get_or_insert_with(HashSet::new);
                sides.extend(side);
            }
            None => {
                shape.key = Some(
                    if let Some(media) = crate::media_key_shortcuts::MediaKey::from_token(part) {
                        media.canonical_shape_token().to_string()
                    } else {
                        match part {
                            "esc" => "escape".to_string(),
                            "return" => "enter".to_string(),
                            other => other.to_string(),
                        }
                    },
                );
            }
        }
    }
    Some(shape)
}

/// True when pressing one shortcut can also fire the other.
fn shortcuts_overlap(left: &str, right: &str) -> bool {
    let (Some(left), Some(right)) = (shortcut_shape(left), shortcut_shape(right)) else {
        return false;
    };
    left.key == right.key
        && left.modifiers.iter().zip(&right.modifiers).all(|pair| match pair {
            (None, None) => true,
            (Some(a), Some(b)) => a.is_empty() || b.is_empty() || a == b,
            _ => false,
        })
}

/// Only explicit profiles with a fixed activation mode may share a key.
fn profile_mode(s: &settings::AppSettings, id: &str) -> Option<bool> {
    if id == "transcribe_default" {
        return (!s.auto_shortcut_activation).then_some(s.push_to_talk);
    }
    if !id.starts_with("transcribe_profile_") { return None; }
    let p = s.transcription_profile_by_binding(id)?;
    (!p.auto_shortcut_activation).then_some(p.push_to_talk)
}

fn partner<'a>(s: &'a settings::AppSettings, id: &str) -> Option<&'a str> {
    let mode = profile_mode(s, id)?;
    let raw = &s.bindings.get(id)?.current_binding;
    matching_partner(s, id, raw, mode)
}

fn matching_partner<'a>(s: &'a settings::AppSettings, id: &str, raw: &str, mode: bool) -> Option<&'a str> {
    if !s.allow_shared_profile_shortcuts { return None; }
    let shape = shortcut_shape(raw)?;
    let mut matches = overlaps(s, id, raw);
    let b = matches.next()?;
    (matches.next().is_none() && profile_mode(s, &b.id) == Some(!mode)
        && shortcut_shape(&b.current_binding) == Some(shape)).then_some(b.id.as_str())
}

#[tauri::command]
#[specta::specta]
pub fn draft_profile_shortcut_conflict(
    app: AppHandle, binding: String, push_to_talk: bool, auto: bool,
) -> Option<(String, String, String)> {
    let s = settings::get_settings(&app);
    // The draft has no binding ID to exclude.
    if !auto && matching_partner(&s, "", &binding, push_to_talk).is_some() {
        return None;
    }
    let mut matches: Vec<_> = overlaps(&s, "", &binding).collect();
    matches.sort_by(|a, b| a.id.cmp(&b.id));
    let other = matches.first()?;
    let reason = if matches.len() > 1 {
        "multiple"
    } else if other.id != "transcribe_default" && !other.id.starts_with("transcribe_profile_") {
        "exclusive"
    } else if shortcut_shape(&binding) != shortcut_shape(&other.current_binding) {
        "different"
    } else if !s.allow_shared_profile_shortcuts {
        "sharingOff"
    } else if auto || profile_mode(&s, &other.id).is_none() {
        "autoOn"
    } else if push_to_talk {
        "turnOff"
    } else {
        "turnOn"
    };
    Some((other.id.clone(), other.name.clone(), reason.into()))
}

/// Swap tap and hold between two profiles that share a shortcut.
fn swap_push_to_talk(s: &mut settings::AppSettings, id: &str, other: &str, enabled: bool) -> Result<(), String> {
    if partner(s, id) != Some(other) {
        return Err("shared_shortcut_conflict".into());
    }
    for (binding, value) in [(id, enabled), (other, !enabled)] {
        if binding == "transcribe_default" {
            s.push_to_talk = value;
        } else if let Some(p) = s.transcription_profiles.iter_mut()
            .find(|p| binding.strip_prefix("transcribe_") == Some(p.id.as_str())) {
            p.push_to_talk = value;
        }
    }
    Ok(())
}

/// The ID of the profile that shares this profile's direct shortcut.
#[tauri::command]
#[specta::specta]
pub fn shared_shortcut_profile(app: AppHandle, id: String) -> Option<String> {
    let s = settings::get_settings(&app);
    partner(&s, &format!("transcribe_{id}"))?.strip_prefix("transcribe_").map(str::to_owned)
}

/// Set Push to Talk on one profile and the opposite on its shortcut partner in one save.
#[tauri::command]
#[specta::specta]
pub fn swap_shared_push_to_talk(app: AppHandle, id: String, other_id: String, enabled: bool) -> Result<(), String> {
    {
        let _guard = settings::lock_settings_mutation("shared profile activation")?;
        let before = settings::get_settings(&app);
        let mut next = before.clone();
        let binding = format!("transcribe_{id}");
        swap_push_to_talk(&mut next, &binding, &format!("transcribe_{other_id}"), enabled)?;
        // The hold profile owns the physical registration, so it moves too.
        commit_bindings(&app, &before, next, &binding)?;
    }
    for setting in ["push_to_talk", "transcription_profiles"] {
        let _ = app.emit("settings-changed", serde_json::json!({ "setting": setting }));
    }
    Ok(())
}

pub(crate) fn is_shared_profile_binding(s: &settings::AppSettings, id: &str) -> bool {
    partner(s, id).is_some()
}

pub(crate) fn shared_toggle<'a>(s: &'a settings::AppSettings, id: &str) -> Option<&'a str> {
    partner(s, id).filter(|_| profile_mode(s, id) == Some(true))
}

pub(crate) fn secondary(s: &settings::AppSettings, id: &str) -> bool {
    partner(s, id).is_some() && profile_mode(s, id) == Some(false)
}

fn overlaps<'a, 'b>(s: &'a settings::AppSettings, id: &'b str, raw: &'b str) -> impl Iterator<Item = &'a ShortcutBinding> + 'b where 'a: 'b {
    s.bindings.values().filter(move |b| b.id != id
        && (b.id != settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID || is_binding_enabled_for_settings(s, &b.id))
        && shortcuts_overlap(raw, &b.current_binding))
}

pub(crate) fn validate_assignment(s: &settings::AppSettings, id: &str) -> Result<(), String> {
    let Some(b) = s.bindings.get(id) else { return Ok(()); };
    if id == settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID && !is_binding_enabled_for_settings(s, id) {
        return Ok(());
    }
    if partner(s, id).is_none() && overlaps(s, id, &b.current_binding).next().is_some() {
        return Err("shared_shortcut_conflict".into());
    }
    Ok(())
}

fn shared_ids(s: &settings::AppSettings) -> Vec<String> {
    s.bindings.keys().filter(|id| partner(s, id).is_some()).cloned().collect()
}

fn physical(s: &settings::AppSettings, b: &ShortcutBinding) -> bool {
    b.id != "cancel" && !b.current_binding.trim().is_empty()
        && is_binding_enabled_for_settings(s, &b.id) && !secondary(s, &b.id)
}

fn commit_bindings(app: &AppHandle, before: &settings::AppSettings, next: settings::AppSettings, id: &str) -> Result<(), String> {
    validate_assignment(&next, id)?;
    let partners = partner(before, id).into_iter().chain(partner(&next, id));
    let mut affected: Vec<String> = partners.map(str::to_owned).collect();
    let _edit = if !affected.is_empty() {
        affected.push(id.to_owned());
        crate::platform_shortcuts::invalidate_shared(app, affected)?
    } else { None };
    let difference = |a: &settings::AppSettings, b: &settings::AppSettings| {
        a.bindings.values().filter(|x| physical(a, x) && !b.bindings.get(&x.id)
            .is_some_and(|y| y.current_binding == x.current_binding && physical(b, y)))
            .cloned().collect::<Vec<_>>()
    };
    let removed = difference(before, &next);
    let added = difference(&next, before);
    apply_registration_changes(
        removed.into_iter().filter(|b| is_binding_currently_registered(app, b)).collect(),
        added,
        |register, b| if register { register_shortcut(app, b) } else { unregister_shortcut(app, b) },
        || settings::write_settings_checked(app, next),
    )
}

fn apply_registration_changes(
    removed: Vec<ShortcutBinding>,
    added: Vec<ShortcutBinding>,
    mut change: impl FnMut(bool, ShortcutBinding) -> Result<(), String>,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut undo = Vec::new();
    let result = (|| {
        for b in removed {
            change(false, b.clone())?;
            undo.push((true, b));
        }
        for b in added {
            change(true, b.clone())?;
            undo.push((false, b));
        }
        save()
    })();
    if let Err(mut error) = result {
        for (restore, b) in undo.into_iter().rev() {
            if let Err(e) = change(restore, b) {
                error.push_str(&format!("; rollback: {e}"));
            }
        }
        return Err(error);
    }
    Ok(())
}

fn find_conflicting_binding<'a>(
    settings: &'a settings::AppSettings,
    binding_id: &str,
    raw: &str,
    only_enabled: bool,
) -> Option<&'a ShortcutBinding> {
    let mut candidates: Vec<&ShortcutBinding> = settings
        .bindings
        .values()
        .filter(|other| {
            other.id != binding_id
                && other.id != "cancel"
                && (other.id != settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID
                    || is_binding_enabled_for_settings(settings, &other.id))
                && (!only_enabled || is_binding_enabled_for_settings(settings, &other.id))
                && shortcuts_overlap(raw, &other.current_binding)
        })
        .collect();
    candidates.sort_by(|a, b| a.id.cmp(&b.id));
    candidates.into_iter().next()
}

fn shortcut_conflict_error(raw: &str, other: &ShortcutBinding) -> String {
    format!("Shortcut '{}' is already used by '{}'", raw, other.name)
}

/// Register shortcut via tauri-plugin-global-shortcut (used on macOS/Linux, and Windows when Tauri engine selected)
#[cfg(target_os = "windows")]
fn register_shortcut_tauri(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    // Try to parse shortcut for tauri-plugin-global-shortcut
    let normalized_tauri =
        crate::media_key_shortcuts::normalize_shortcut_for_tauri(&binding.current_binding);
    let shortcut_result = normalized_tauri.parse::<Shortcut>();

    // If tauri-plugin can't parse it, try rdev instead
    if shortcut_result.is_err() {
        info!(
            "Shortcut '{}' not supported by tauri-plugin, trying rdev fallback",
            binding.current_binding
        );
        return register_shortcut_via_rdev(app, binding);
    }

    let shortcut = shortcut_result.unwrap();

    // Check if already registered with rdev
    if let Some(rdev_set) = app.try_state::<RdevShortcutsSet>() {
        let rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        if rdev_shortcuts.contains(&binding.id) {
            let error_msg = format!("Shortcut '{}' is already registered via rdev", binding.id);
            warn!("{}", error_msg);
            return Err(error_msg);
        }
    }

    // Prevent duplicate registrations that would silently shadow one another
    if app.global_shortcut().is_registered(shortcut) {
        let error_msg = format!("Shortcut '{}' is already in use", binding.current_binding);
        warn!("_register_shortcut duplicate error: {}", error_msg);
        return Err(error_msg);
    }

    // Clone binding.id for use in the closure
    let binding_id_for_closure = binding.id.clone();

    app.global_shortcut()
        .on_shortcut(shortcut, move |ah, scut, event| {
            if scut == &shortcut {
                let shortcut_string = scut.into_string();
                handle_shortcut_event(
                    ah,
                    &binding_id_for_closure,
                    &shortcut_string,
                    event.state == ShortcutState::Pressed,
                );
            }
        })
        .map_err(|e| {
            let error_msg = format!("Couldn't register shortcut '{}': {}", binding.current_binding, e);
            error!("_register_shortcut registration error: {}", error_msg);
            error_msg
        })?;

    Ok(())
}

pub fn unregister_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    if shortcuts_disabled(app) { return Ok(()); }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        if binding.current_binding.trim().is_empty() { return Ok(()); }
        #[cfg(target_os = "macos")]
        if shortcut_handy_keys::is_registered(app, &binding.id) {
            return shortcut_handy_keys::unregister_shortcut(app, binding);
        }
        return crate::platform_shortcuts::tauri_backend::unregister_shortcut(app, binding);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    unregister_shortcut_legacy(app, binding)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn unregister_shortcut_legacy(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    // Check if this is an rdev shortcut first
    if let Some(rdev_set) = app.try_state::<RdevShortcutsSet>() {
        let mut rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        if rdev_shortcuts.contains(&binding.id) {
            // Unregister from rdev
            return unregister_shortcut_via_rdev(app, &binding.id, &mut rdev_shortcuts);
        }
    }

    #[cfg(target_os = "windows")]
    if crate::media_key_shortcuts::is_registered(app, &binding.id) {
        return crate::media_key_shortcuts::unregister_shortcut(app, &binding.id);
    }

    #[cfg(target_os = "windows")]
    {
        if active_shortcut_engine(app) == ShortcutEngine::HandyKeys {
            return shortcut_handy_keys::unregister_shortcut(app, binding);
        }
    }

    #[cfg(target_os = "windows")]
    if shortcut_handy_keys::is_registered(app, &binding.id) {
        return shortcut_handy_keys::unregister_shortcut(app, binding);
    }

    // If not found in rdev set, try tauri-plugin-global-shortcut
    // This now correctly handles both Windows (Tauri engine) and other platforms
    if binding.current_binding.is_empty() {
        return Ok(());
    }

    let normalized_tauri =
        crate::media_key_shortcuts::normalize_shortcut_for_tauri(&binding.current_binding);
    let shortcut = match normalized_tauri.parse::<Shortcut>() {
        Ok(s) => s,
        Err(e) => {
            let error_msg = format!(
                "Failed to parse shortcut '{}' for unregistration: {}",
                binding.current_binding, e
            );
            error!("_unregister_shortcut parse error: {}", error_msg);
            return Err(error_msg);
        }
    };

    app.global_shortcut().unregister(shortcut).map_err(|e| {
        let error_msg = format!(
            "Failed to unregister shortcut '{}': {}",
            binding.current_binding, e
        );
        error!("_unregister_shortcut error: {}", error_msg);
        error_msg
    })?;

    Ok(())
}

/// Register a shortcut via rdev (for keys like Caps Lock that tauri doesn't support)
fn register_shortcut_via_rdev(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    let key_listener_state = app
        .try_state::<KeyListenerState>()
        .ok_or_else(|| "KeyListenerState not found - rdev shortcuts not available".to_string())?;

    let rdev_set = app
        .try_state::<RdevShortcutsSet>()
        .ok_or_else(|| "RdevShortcutsSet not found".to_string())?;

    // Check if already registered
    {
        let rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        if rdev_shortcuts.contains(&binding.id) {
            let error_msg = format!("Shortcut '{}' is already registered via rdev", binding.id);
            warn!("{}", error_msg);
            return Err(error_msg);
        }
    }

    // Register with the key listener manager
    let manager = key_listener_state.manager.clone();
    let id = binding.id.clone();
    let current_binding = binding.current_binding.clone();

    // Use block_on since we're in sync context
    futures::executor::block_on(async {
        manager.register_shortcut(id.clone(), current_binding).await
    })?;

    // Track that this shortcut is registered via rdev
    {
        let mut rdev_shortcuts = rdev_set.lock().expect("Failed to lock rdev shortcuts");
        rdev_shortcuts.insert(binding.id.clone());
    }

    info!(
        "Registered shortcut '{}' via rdev: {}",
        binding.id, binding.current_binding
    );
    Ok(())
}

/// Unregister a shortcut from rdev
fn unregister_shortcut_via_rdev(
    app: &AppHandle,
    id: &str,
    rdev_shortcuts: &mut HashSet<String>,
) -> Result<(), String> {
    let key_listener_state = app
        .try_state::<KeyListenerState>()
        .ok_or_else(|| "KeyListenerState not found".to_string())?;

    let manager = key_listener_state.manager.clone();
    let id_owned = id.to_string();

    futures::executor::block_on(async { manager.unregister_shortcut(&id_owned).await })?;

    rdev_shortcuts.remove(id);
    info!("Unregistered shortcut '{}' from rdev", id);
    Ok(())
}

// ============================================================================
// Text Replacement Settings
// ============================================================================

#[derive(Serialize, Type)]
pub struct TextReplacementPlaygroundResult {
    final_text: String,
    changed_rule_indices: Vec<usize>,
    invalid_regex_indices: Vec<usize>,
}

/// Preview only the replacement pass, using the rules currently shown in Settings.
#[tauri::command]
#[specta::specta]
pub fn preview_text_replacements(
    text: String,
    replacements: Vec<settings::TextReplacement>,
) -> Result<TextReplacementPlaygroundResult, String> {
    if text.len() > 32_768 {
        return Err("Input is too long for the replacement playground (maximum 32 KB).".into());
    }
    let invalid_regex_indices = replacements
        .iter()
        .enumerate()
        .filter_map(|(index, rule)| {
            if !rule.enabled || !rule.is_regex || rule.from.is_empty() {
                return None;
            }
            let pattern = if rule.case_sensitive {
                rule.from.clone()
            } else {
                format!("(?i){}", rule.from)
            };
            regex::Regex::new(&pattern).err().map(|_| index)
        })
        .collect();
    let mut changed_rule_indices = Vec::new();
    let final_text = settings::walk_text_replacements(
        &text,
        &replacements,
        |index, _, before, after| {
            if before != after {
                changed_rule_indices.push(index);
            }
        },
    );
    Ok(TextReplacementPlaygroundResult {
        final_text,
        changed_rule_indices,
        invalid_regex_indices,
    })
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacements_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacements_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacements_setting(
    app: AppHandle,
    replacements: Vec<settings::TextReplacement>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let previous_rules: std::collections::HashMap<_, _> = settings
        .text_replacements
        .iter()
        .map(|rule| (rule.id.as_str(), rule))
        .collect();
    for (index, replacement) in replacements.iter().enumerate() {
        if !replacement.is_regex {
            continue;
        }
        // Existing invalid rules must not prevent deleting/disabling them or
        // editing an unrelated rule. Validate edited rules and re-enablement.
        let unchanged = previous_rules.get(replacement.id.as_str()).is_some_and(|previous| {
            previous.is_regex
                && previous.from == replacement.from
                && previous.to == replacement.to
                && previous.case_sensitive == replacement.case_sensitive
                && (previous.enabled || !replacement.enabled)
        });
        if unchanged {
            continue;
        }
        let pattern = if replacement.case_sensitive {
            replacement.from.clone()
        } else {
            format!("(?i){}", replacement.from)
        };
        regex::Regex::new(&pattern).map_err(|error| {
            format!(
                "Invalid regular expression in replacement rule {}: {}",
                index + 1, error,
            )
        })?;
    }
    settings.text_replacements = replacements;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacements_before_llm_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacements_before_llm = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_filler_word_filter_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.filler_word_filter_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_zero_width_filter_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.zero_width_filter_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_after_edit_key_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_after_edit_key_enabled = enabled;
    settings::write_settings(&app, settings.clone());
    sync_decapitalize_monitor_shortcut(&app, &settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_after_edit_key_setting(
    app: AppHandle,
    key: String,
) -> Result<(), String> {
    let normalized_key = normalize_shortcut_binding(&key);
    if !normalized_key.is_empty() {
        crate::managers::key_listener::parse_shortcut_string(&normalized_key)?;
    }

    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_after_edit_key = normalized_key;
    settings::write_settings(&app, settings.clone());
    sync_decapitalize_monitor_shortcut(&app, &settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_after_edit_secondary_key_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_after_edit_secondary_key_enabled = enabled;
    settings::write_settings(&app, settings.clone());
    sync_decapitalize_monitor_shortcut(&app, &settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_after_edit_secondary_key_setting(
    app: AppHandle,
    key: String,
) -> Result<(), String> {
    let normalized_key = normalize_shortcut_binding(&key);
    if !normalized_key.is_empty() {
        crate::managers::key_listener::parse_shortcut_string(&normalized_key)?;
    }

    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_after_edit_secondary_key = normalized_key;
    settings::write_settings(&app, settings.clone());
    sync_decapitalize_monitor_shortcut(&app, &settings)
}

#[tauri::command]
#[specta::specta]
pub fn get_text_replacement_decapitalize_overlay_state(
    app: AppHandle,
) -> DecapitalizeOverlayStateResponse {
    let settings = settings::get_settings(&app);
    let indicator = crate::text_replacement_decapitalize::indicator_state(
        settings.text_replacement_decapitalize_after_edit_key_enabled,
    );

    DecapitalizeOverlayStateResponse {
        decapitalize_eligible: indicator.eligible,
        decapitalize_armed: indicator.armed,
    }
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_timeout_ms_setting(
    app: AppHandle,
    timeout_ms: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_timeout_ms = clamp_decapitalize_timeout_ms(timeout_ms);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_text_replacement_decapitalize_standard_post_recording_monitor_ms_setting(
    app: AppHandle,
    timeout_ms: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.text_replacement_decapitalize_standard_post_recording_monitor_ms =
        clamp_decapitalize_standard_post_monitor_ms(timeout_ms);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_output_whitespace_leading_mode_setting(
    app: AppHandle,
    mode: OutputWhitespaceMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.output_whitespace_leading_mode = mode;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_output_whitespace_trailing_mode_setting(
    app: AppHandle,
    mode: OutputWhitespaceMode,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.output_whitespace_trailing_mode = mode;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_smart_spacing_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.smart_spacing_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_smart_spacing_fix_case_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.smart_spacing_fix_case = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_smart_spacing_join_sentences_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.smart_spacing_join_sentences = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Window Geometry Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_remember_window_size_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.remember_window_size = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_remember_window_position_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.remember_window_position = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// UI State Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_sidebar_pinned_setting(app: AppHandle, pinned: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.sidebar_pinned = pinned;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_sidebar_width_setting(app: AppHandle, width: u32) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.sidebar_width = width.clamp(250, 600);
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Recording Auto-Stop Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_recording_auto_stop_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_auto_stop_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_auto_stop_timeout_seconds_setting(
    app: AppHandle,
    seconds: u32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_auto_stop_timeout_seconds = seconds.clamp(10, 7200);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_auto_stop_paste_setting(app: AppHandle, paste: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_auto_stop_paste = paste;
    settings::write_settings(&app, settings);
    Ok(())
}

// ============================================================================
// Spoken End-Word Settings
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_recording_spoken_end_word_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_spoken_end_word_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_spoken_end_word_phrases_setting(
    app: AppHandle,
    phrases: Vec<String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_spoken_end_word_phrases =
        crate::spoken_end_word::normalize_phrases(phrases);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_spoken_end_word_strip_setting(
    app: AppHandle,
    strip: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_spoken_end_word_strip = strip;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_silence_auto_stop_enabled_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_silence_auto_stop_enabled = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_recording_silence_auto_stop_seconds_setting(
    app: AppHandle,
    seconds: f32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.recording_silence_auto_stop_seconds =
        settings::normalize_recording_silence_auto_stop_seconds(seconds);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_extra_recording_buffer_setting(app: AppHandle, value_ms: u64) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.extra_recording_buffer_ms = value_ms.clamp(0, 1500);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_first_start_wizard_skipped_setting(
    app: AppHandle,
    skipped: bool,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.first_start_wizard_skipped = skipped;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_dictation_quick_tap_threshold_setting(app: AppHandle, value_ms: u32) -> Result<(), String> {
    if value_ms > 5000 {
        return Err("Short press threshold must be between 0 and 5000 ms".to_string());
    }
    let mut settings = settings::get_settings(&app);
    settings.dictation_quick_tap_threshold_ms = value_ms;
    settings::write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_lazy_stream_close_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.lazy_stream_close = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[cfg(test)]
mod recording_overlay_user_preset_tests {
    use super::{
        upsert_recording_overlay_user_preset, RECORDING_OVERLAY_USER_PRESET_MAX_COUNT,
    };
    use crate::settings::{
        get_default_settings, RecordingOverlayAppearanceSettings, RecordingOverlayBarStyle,
        RecordingOverlayStatusIconStyle, RecordingOverlayUserPreset,
    };

    fn appearance(bar_style: RecordingOverlayBarStyle) -> RecordingOverlayAppearanceSettings {
        let mut settings = get_default_settings();
        settings.recording_overlay_bar_style = bar_style;
        settings.recording_overlay_decapitalize_indicator_custom_text = "✍️".to_string();
        RecordingOverlayAppearanceSettings::from_settings(&settings)
    }

    #[test]
    fn saving_snapshots_the_complete_appearance_under_a_trimmed_name() {
        let mut presets = Vec::new();
        upsert_recording_overlay_user_preset(
            &mut presets,
            "  Night  ",
            appearance(RecordingOverlayBarStyle::WaveLine),
            1_000,
        )
        .unwrap();

        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].id, "user-1000");
        assert_eq!(presets[0].name, "Night");
        assert_eq!(
            presets[0].appearance.recording_overlay_bar_style,
            RecordingOverlayBarStyle::WaveLine
        );
        assert_eq!(
            presets[0]
                .appearance
                .recording_overlay_decapitalize_indicator_custom_text,
            "✍️"
        );
    }

    #[test]
    fn presets_saved_without_a_status_icon_style_load_with_auto() {
        let preset = RecordingOverlayUserPreset {
            id: "user-1".to_string(),
            name: "Old".to_string(),
            appearance: appearance(RecordingOverlayBarStyle::Solid),
        };
        let mut json = serde_json::to_value(&preset).unwrap();
        json["appearance"]
            .as_object_mut()
            .unwrap()
            .remove("recording_overlay_status_icon_style");

        let loaded: RecordingOverlayUserPreset = serde_json::from_value(json).unwrap();

        assert_eq!(
            loaded.appearance.recording_overlay_status_icon_style,
            RecordingOverlayStatusIconStyle::Auto
        );
    }

    #[test]
    fn presets_saved_without_the_invisible_cancel_flag_keep_the_button_visible() {
        let preset = RecordingOverlayUserPreset {
            id: "user-1".to_string(),
            name: "Old".to_string(),
            appearance: appearance(RecordingOverlayBarStyle::Solid),
        };
        let mut json = serde_json::to_value(&preset).unwrap();
        json["appearance"]
            .as_object_mut()
            .unwrap()
            .remove("recording_overlay_cancel_button_invisible");

        let loaded: RecordingOverlayUserPreset = serde_json::from_value(json).unwrap();

        assert!(!loaded.appearance.recording_overlay_cancel_button_invisible);
    }

    #[test]
    fn saving_an_existing_name_updates_that_preset_and_keeps_its_id() {
        let mut presets = Vec::new();
        upsert_recording_overlay_user_preset(
            &mut presets,
            "Night",
            appearance(RecordingOverlayBarStyle::Solid),
            1_000,
        )
        .unwrap();
        upsert_recording_overlay_user_preset(
            &mut presets,
            "night",
            appearance(RecordingOverlayBarStyle::Mirror),
            2_000,
        )
        .unwrap();

        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].id, "user-1000");
        assert_eq!(presets[0].name, "night");
        assert_eq!(
            presets[0].appearance.recording_overlay_bar_style,
            RecordingOverlayBarStyle::Mirror
        );
    }

    #[test]
    fn new_presets_get_unique_ids_within_the_same_millisecond() {
        let mut presets = Vec::new();
        for name in ["One", "Two", "Three"] {
            upsert_recording_overlay_user_preset(
                &mut presets,
                name,
                appearance(RecordingOverlayBarStyle::Solid),
                5,
            )
            .unwrap();
        }
        let ids: Vec<_> = presets.iter().map(|preset| preset.id.as_str()).collect();
        assert_eq!(ids, ["user-5", "user-5-1", "user-5-2"]);
    }

    #[test]
    fn invalid_names_and_a_full_list_are_rejected_without_changes() {
        let mut presets = Vec::new();
        let long_name = "x".repeat(41);
        for name in ["", "   ", "two\nlines", long_name.as_str()] {
            assert!(upsert_recording_overlay_user_preset(
                &mut presets,
                name,
                appearance(RecordingOverlayBarStyle::Solid),
                1,
            )
            .is_err());
        }
        assert!(presets.is_empty());

        let mut full: Vec<RecordingOverlayUserPreset> = (0..RECORDING_OVERLAY_USER_PRESET_MAX_COUNT)
            .map(|index| RecordingOverlayUserPreset {
                id: format!("user-{index}"),
                name: format!("Preset {index}"),
                appearance: appearance(RecordingOverlayBarStyle::Solid),
            })
            .collect();
        assert!(upsert_recording_overlay_user_preset(
            &mut full,
            "One more",
            appearance(RecordingOverlayBarStyle::Solid),
            1,
        )
        .is_err());
        assert_eq!(full.len(), RECORDING_OVERLAY_USER_PRESET_MAX_COUNT);
        // Updating an existing preset still works when the list is full.
        upsert_recording_overlay_user_preset(
            &mut full,
            "preset 0",
            appearance(RecordingOverlayBarStyle::DotMatrix),
            1,
        )
        .unwrap();
        assert_eq!(
            full[0].appearance.recording_overlay_bar_style,
            RecordingOverlayBarStyle::DotMatrix
        );
    }

    #[test]
    fn stored_presets_round_trip_through_settings_json() {
        let mut settings = get_default_settings();
        upsert_recording_overlay_user_preset(
            &mut settings.recording_overlay_user_presets,
            "Night",
            appearance(RecordingOverlayBarStyle::DotMatrix),
            7,
        )
        .unwrap();
        let value = serde_json::to_value(&settings).unwrap();
        let restored: crate::settings::AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(restored.recording_overlay_user_presets.len(), 1);
        assert_eq!(
            restored.recording_overlay_user_presets[0]
                .appearance
                .recording_overlay_bar_style,
            RecordingOverlayBarStyle::DotMatrix
        );
    }
}

#[cfg(test)]
mod shortcut_conflict_tests {
    use super::{clear_failed_shortcut_duplicates, find_conflicting_binding, shortcuts_overlap};
    use crate::settings::get_default_settings;

    #[test]
    fn shared_shortcut_rollback() {
        let s = get_default_settings();
        let old = s.bindings["transcribe_default"].clone();
        let new = s.bindings["transcribe"].clone();
        for fail_registration in [true, false] {
            let mut active = vec![old.id.clone()];
            let result = super::apply_registration_changes(vec![old.clone()], vec![new.clone()], |register, b| {
                if register {
                    if fail_registration && b.id == new.id { return Err("register".into()); }
                    active.push(b.id);
                } else {
                    active.retain(|id| id != &b.id);
                }
                Ok(())
            }, || Err("save".into()));
            assert_eq!(result.unwrap_err(), if fail_registration { "register" } else { "save" });
            assert_eq!(active, [old.id.clone()]);
        }
    }

    #[test]
    fn shared_shortcut_matrix() {
        let mut s = get_default_settings();
        let a = "transcribe_default";
        let b = "transcribe_profile_1";
        let mut binding = s.bindings[a].clone();
        binding.id = b.into();
        binding.current_binding = "Control+F8".into();
        s.bindings.insert(b.into(), binding);
        s.bindings.get_mut(a).unwrap().current_binding = "ctrl+f8".into();
        s.transcription_profiles = vec![serde_json::from_value(serde_json::json!({
            "id": "profile_1", "name": "one", "language": "auto", "translate_to_english": false
        })).unwrap()];
        for bits in 0..32 {
            s.allow_shared_profile_shortcuts = bits & 1 != 0;
            s.push_to_talk = bits & 2 != 0;
            s.transcription_profiles[0].push_to_talk = bits & 4 != 0;
            s.auto_shortcut_activation = bits & 8 != 0;
            s.transcription_profiles[0].auto_shortcut_activation = bits & 16 != 0;
            let valid = matches!(bits, 3 | 5);
            assert_eq!(super::validate_assignment(&s, a).is_ok(), valid);
            assert_eq!(super::validate_assignment(&s, b).is_ok(), valid);
            if valid {
                assert_eq!(super::physical(&s, &s.bindings[a]), s.push_to_talk);
                assert_eq!(super::physical(&s, &s.bindings[b]), !s.push_to_talk);
                for (id, other) in [(a, b), (b, a)] {
                    let enabled = super::profile_mode(&s, id) == Some(false);
                    let mut swapped = s.clone();
                    super::swap_push_to_talk(&mut swapped, id, other, enabled).unwrap();
                    assert_eq!(super::profile_mode(&swapped, id), Some(enabled));
                    assert_eq!(super::profile_mode(&swapped, other), Some(!enabled));
                    assert!(super::validate_assignment(&swapped, id).is_ok());
                }
            } else {
                assert!(super::swap_push_to_talk(&mut s.clone(), a, b, true).is_err());
            }
        }
        s.auto_shortcut_activation = false;
        s.transcription_profiles[0].auto_shortcut_activation = false;
        s.push_to_talk = false;
        s.bindings.get_mut("transcribe").unwrap().current_binding = "Ctrl+F8".into();
        assert!(super::validate_assignment(&s, a).is_err());
        s.bindings.get_mut("transcribe").unwrap().current_binding.clear();
        s.bindings.get_mut(b).unwrap().current_binding = "ctrl_left+f8".into();
        assert!(super::validate_assignment(&s, b).is_err());
        s.bindings.remove(b);
        assert!(super::physical(&s, &s.bindings[a]));
    }

    #[test]
    fn overlap_ignores_engine_spelling_and_modifier_order() {
        assert!(shortcuts_overlap("ctrl+f8", "F8+Control"));
        assert!(shortcuts_overlap("ctrl+f8", "ctrl_left+f8"));
        assert!(shortcuts_overlap("win+esc", "super+escape"));
        assert!(shortcuts_overlap("playpause", "MediaPlayPause"));
        assert!(shortcuts_overlap("ctrl+playpause", "Control+MediaPlayPause"));
        assert!(shortcuts_overlap("prevtrack", "MediaTrackPrevious"));
        assert!(shortcuts_overlap("nexttrack", "MediaTrackNext"));
        assert!(shortcuts_overlap("stop", "MediaStop"));
        assert!(!shortcuts_overlap("ctrlleft+f8", "ctrlright+f8"));
        assert!(!shortcuts_overlap("ctrl+f8", "ctrl+shift+f8"));
        assert!(!shortcuts_overlap("ctrl+f8", "f8"));
        assert!(!shortcuts_overlap("", ""));
    }

    #[test]
    fn tauri_compatibility_accepts_media_keys_in_all_spellings() {
        assert!(super::is_shortcut_tauri_compatible("playpause"));
        assert!(super::is_shortcut_tauri_compatible("MediaPlayPause"));
        assert!(super::is_shortcut_tauri_compatible("ctrl+playpause"));
        assert!(super::is_shortcut_tauri_compatible("stop"));
        assert!(super::is_shortcut_tauri_compatible("prevtrack"));
        assert!(super::is_shortcut_tauri_compatible("nexttrack"));
        assert!(super::is_shortcut_tauri_compatible("MediaTrackNext"));
    }

    #[test]
    fn migration_keeps_the_working_action_and_clears_only_its_failed_duplicate() {
        let mut settings = get_default_settings();
        settings.bindings.get_mut("transcribe").unwrap().current_binding = "ctrl+f8".into();
        settings.bindings.get_mut("send_to_extension").unwrap().current_binding = "Control+F8".into();
        let kept = settings.bindings["transcribe"].clone();
        let failed = settings.bindings["send_to_extension"].clone();
        let cleared = clear_failed_shortcut_duplicates(&mut settings, &[failed.clone()], &[kept.clone()]);
        assert_eq!(cleared.len(), 1);
        assert_eq!(settings.bindings["transcribe"].current_binding, "ctrl+f8");
        assert!(settings.bindings["send_to_extension"].current_binding.is_empty());
        assert!(clear_failed_shortcut_duplicates(&mut settings, &[failed], &[kept]).is_empty());
    }

    #[test]
    fn migration_preserves_unrelated_failures_and_later_user_edits() {
        let mut settings = get_default_settings();
        settings.bindings.get_mut("transcribe").unwrap().current_binding = "ctrl+f8".into();
        settings.bindings.get_mut("send_to_extension").unwrap().current_binding = "ctrl+f9".into();
        let kept = settings.bindings["transcribe"].clone();
        let mut failed = settings.bindings["send_to_extension"].clone();
        assert!(clear_failed_shortcut_duplicates(&mut settings, &[failed.clone()], &[kept.clone()]).is_empty());
        failed.current_binding = "ctrl+f8".into();
        assert!(clear_failed_shortcut_duplicates(&mut settings, &[failed], &[kept]).is_empty());
        assert_eq!(settings.bindings["send_to_extension"].current_binding, "ctrl+f9");
    }

    #[test]
    fn disabled_features_still_reserve_their_shortcut() {
        let mut settings = get_default_settings();
        settings.send_to_extension_enabled = false;
        settings.bindings.get_mut("send_to_extension").unwrap().current_binding =
            "ctrl+f8".to_string();

        let other = find_conflicting_binding(&settings, "transcribe", "Control+F8", false);
        assert_eq!(other.map(|b| b.id.as_str()), Some("send_to_extension"));
        assert!(find_conflicting_binding(&settings, "transcribe", "ctrl+f8", true).is_none());
        assert!(find_conflicting_binding(&settings, "send_to_extension", "ctrl+f8", false).is_none());
    }
}
