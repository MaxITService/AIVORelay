#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use crate::apple_intelligence;
use crate::active_app::ActiveAppContext;
use crate::audio_feedback::{
    play_feedback_sound, play_feedback_sound_blocking, play_result_ready_sound, SoundType,
};
use crate::audio_toolkit::{
    apply_custom_words, is_microphone_access_denied, is_no_input_device_error,
};
use crate::managers::audio::{AudioRecordingManager, StartRecordingError};
use crate::managers::connector::ConnectorManager;
use crate::managers::deepgram_realtime::{
    DeepgramRealtimeManager, DeepgramRealtimeOptions,
    FinalChunkCallback as DeepgramFinalChunkCallback,
};
use crate::managers::deepgram_stt::{DeepgramSttManager, DeepgramTranscriptionOptions};
use crate::managers::elevenlabs_realtime::{
    ElevenLabsRealtimeManager, ElevenLabsRealtimeOptions,
    FinalChunkCallback as ElevenLabsFinalChunkCallback, ELEVENLABS_LIVE_FINALIZE_TIMEOUT_MS,
};
use crate::managers::gemini_realtime::{
    GeminiRealtimeManager, GeminiRealtimeOptions, GEMINI_LIVE_FINALIZE_TIMEOUT_MS,
};
use crate::managers::history::HistoryManager;
use crate::managers::llm_operation::LlmOperationTracker;
use crate::llm_dispatch::{self, Request as CompletionRequest};
use crate::managers::model::{self, EngineType, ModelManager};
use crate::managers::openai_realtime_whisper::{
    FinalChunkCallback as OpenAiRealtimeWhisperFinalChunkCallback, OpenAiRealtimeWhisperManager,
    OpenAiRealtimeWhisperOptions,
};
use crate::managers::remote_stt::RemoteSttManager;
use crate::managers::reson8_realtime::{
    FinalChunkCallback as Reson8FinalChunkCallback, Reson8RealtimeManager, Reson8RealtimeOptions,
    RESON8_LIVE_FINALIZE_TIMEOUT_MS,
};
use crate::managers::soniox_realtime::{
    FinalChunkCallback, SonioxRealtimeManager, SonioxRealtimeOptions,
};
use crate::managers::soniox_stt::{SonioxAsyncTranscriptionOptions, SonioxSttManager};
use crate::managers::transcription::TranscriptionManager;
use crate::session_manager::{self, ManagedSessionState};
use crate::settings::{
    apply_output_whitespace_policy_for_settings, get_settings, AppSettings, LlmFeature,
    LlmPostProcessBenchmarkResult, TranscriptionProvider, APPLE_INTELLIGENCE_PROVIDER_ID,
};
use crate::stream_chunk_processor::StreamChunkProcessor;
use crate::tray::{change_tray_icon, claim_tray_state, commit_tray_sync, TrayIconState};
use crate::url_security::{
    REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_PRESET_OPENAI, REMOTE_STT_PRESET_RESON8,
    REMOTE_STT_PRESET_VERCEL,
};
use crate::utils::{
    self, show_finalizing_overlay, show_recording_overlay, show_sending_overlay,
    show_thinking_overlay, show_transcribing_overlay,
};
use crate::ManagedToggleState;
use log::{debug, error, info, warn};
use natural::phonetics::soundex;
use once_cell::sync::Lazy;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use strsim::normalized_levenshtein;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

#[cfg(target_os = "windows")]
static MICROPHONE_PERMISSION_WARNING_SHOWN: AtomicBool = AtomicBool::new(false);

// Shortcut Action Trait
pub trait ShortcutAction: Send + Sync {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);
    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);

    /// Returns true if this action is instant (fires on every keypress).
    /// Instant actions bypass toggle state management entirely - each press
    /// triggers `start()` without tracking start/stop state.
    ///
    /// Examples: profile cycling, repaste, cancel - these are one-shot
    /// operations that make no sense as "toggle on/off" actions.
    fn is_instant(&self) -> bool {
        false
    }

    /// Instant actions normally fire on key press. Override this for actions
    /// that need modifiers to be released before they synthesize input.
    fn instant_fire_on_release(&self) -> bool {
        false
    }
}

// Transcribe Action
struct TranscribeAction;
pub const LIVE_SOUND_TRANSCRIPTION_BINDING_ID: &str = "live_sound_transcription";
pub const NOTE_RECORD_BINDING_ID: &str = crate::settings::NOTE_RECORD_BINDING_ID;

struct RecordNoteAction;

struct AiReplaceSelectionAction;

struct SendToExtensionAction;
struct SendToExtensionWithSelectionAction;
struct SendScreenshotToExtensionAction;

struct RepastLastAction;
struct ReadClipboardAction;
struct ReadSelectionTtsAction;
struct ReadSelectionDirectTtsAction;
struct TtsPlayHistoryFallbackAction;
struct SendSelectedTextAction;

const REPASTE_LAST_PRE_PASTE_DELAY_MS: u64 = 100;

struct CycleProfileAction;
struct PreviewDeleteLastWordShortcutAction;
#[cfg(target_os = "windows")]
struct SpawnVoiceButtonAction;

use crate::settings::TranscriptionProfile;

enum PostProcessTranscriptionOutcome {
    Skipped,
    Cancelled,
    Failed {
        prompt_template: Option<String>,
        metadata: crate::managers::history::PostProcessHistoryMetadata,
    },
    Processed {
        text: String,
        prompt_template: String,
        metadata: crate::managers::history::PostProcessHistoryMetadata,
    },
}

fn post_process_provider_display_name(provider: &crate::settings::PostProcessProvider) -> String {
    let label = provider.label.trim();
    if label.is_empty() {
        provider.id.clone()
    } else {
        label.to_string()
    }
}

fn build_post_process_history_metadata(
    provider: &crate::settings::PostProcessProvider,
    model: &str,
    reasoning: Option<String>,
) -> crate::managers::history::PostProcessHistoryMetadata {
    let trimmed_model = model.trim();
    crate::managers::history::PostProcessHistoryMetadata {
        provider: Some(post_process_provider_display_name(provider)),
        model: (!trimmed_model.is_empty()).then(|| trimmed_model.to_string()),
        reasoning,
        status: None,
        ..Default::default()
    }
}

#[derive(Clone, Debug)]
struct StopRecordingContext {
    operation_id: u64,
    audio_cancel_generation: u64,
    captured_profile_id: Option<String>,
    current_app: String,
    recording_settings: AppSettings,
    recording_elapsed: Duration,
}

impl StopRecordingContext {
    fn operation_stamp(&self) -> OperationStamp {
        OperationStamp {
            operation_id: self.operation_id,
            audio_cancel_generation: self.audio_cancel_generation,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct OperationStamp {
    operation_id: u64,
    audio_cancel_generation: u64,
}

fn operation_owns_session_cleanup(
    session_state: &session_manager::SessionState,
    operation_id: u64,
    was_cancelled: bool,
) -> bool {
    !was_cancelled
        && matches!(
            session_state,
            session_manager::SessionState::Recording { operation_id: active, .. }
                | session_manager::SessionState::Processing { operation_id: active, .. }
                if *active == operation_id
        )
}

impl OperationStamp {
    fn is_current(self, app: &AppHandle) -> bool {
        session_manager::is_operation_current(app, self.operation_id)
    }

    fn was_cancelled(self, app: &AppHandle) -> bool {
        app.state::<Arc<AudioRecordingManager>>()
            .was_cancelled_since(self.audio_cancel_generation)
    }

    fn owns_session_cleanup(self, app: &AppHandle) -> bool {
        let was_cancelled = self.was_cancelled(app);
        let state = app.state::<ManagedSessionState>();
        let state_guard = session_manager::lock_session_state(&state, "owns_session_cleanup");
        operation_owns_session_cleanup(&state_guard, self.operation_id, was_cancelled)
    }

    /// Another recording has taken over, so the shared preview and live sound
    /// windows belong to it now.
    fn is_replaced(self, app: &AppHandle) -> bool {
        let state = app.state::<ManagedSessionState>();
        let state_guard = session_manager::lock_session_state(&state, "is_replaced");
        operation_is_replaced(&state_guard, self.operation_id)
    }
}

fn operation_is_replaced(session_state: &session_manager::SessionState, operation_id: u64) -> bool {
    matches!(
        session_state,
        session_manager::SessionState::Recording { operation_id: active, .. }
            | session_manager::SessionState::Processing { operation_id: active, .. }
            if *active != operation_id
    )
}

#[derive(Clone, Debug, Default)]
struct LlmTemplateContext {
    output: String,
    custom_words: String,
    instruction: String,
    selection: String,
    current_app: String,
    short_prev_transcript: String,
    language: String,
    profile_name: String,
    time_local: String,
    date_iso: String,
    translate_to_english: String,
    custom_variables: Vec<crate::settings::CustomPromptVariable>,
}

/// Tracks the frontmost app captured at recording start, keyed by binding_id.
static RECORDING_APP_CONTEXT: Lazy<Mutex<HashMap<String, String>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
type SharedStreamChunkProcessor = Arc<Mutex<StreamChunkProcessor>>;
static STREAM_CHUNK_PROCESSORS: Lazy<Mutex<HashMap<String, SharedStreamChunkProcessor>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static SONIOX_STREAM_EMITTED: Lazy<Mutex<HashMap<String, bool>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static DEEPGRAM_STREAM_EMITTED: Lazy<Mutex<HashMap<String, bool>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static OPENAI_REALTIME_WHISPER_STREAM_EMITTED: Lazy<Mutex<HashMap<String, bool>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static RESON8_STREAM_EMITTED: Lazy<Mutex<HashMap<String, bool>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static ELEVENLABS_STREAM_EMITTED: Lazy<Mutex<HashMap<String, bool>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
#[derive(Debug)]
struct PendingGeminiBackgroundFinalization {
    binding_id: String,
    operation_id: u64,
    overlay_generation: u64,
    delivery_confirmed: AtomicBool,
    session_detached: AtomicBool,
    foreground_released: AtomicBool,
    output_withheld: AtomicBool,
}
static PENDING_GEMINI_BACKGROUND_FINALIZATIONS: Lazy<
    Mutex<HashMap<u64, Arc<PendingGeminiBackgroundFinalization>>>,
> = Lazy::new(|| Mutex::new(HashMap::new()));
static FORCE_POST_PROCESS_BINDINGS: Lazy<Mutex<HashSet<String>>> =
    Lazy::new(|| Mutex::new(HashSet::new()));
const RECORDING_SAMPLE_RATE_HZ: f32 = 16_000.0;
const SONIOX_REALTIME_FALLBACK_ASYNC_THRESHOLD_SECS: f32 = 20.0;
const SONIOX_LONG_AUDIO_TIMEOUT_MULTIPLIER: f32 = 2.0;
const SONIOX_LONG_AUDIO_TIMEOUT_PADDING_SECS: f32 = 30.0;
const SONIOX_LONG_AUDIO_MAX_TIMEOUT_SECS: u32 = 600;
pub(crate) const OPENAI_REALTIME_WHISPER_LIVE_FINALIZE_TIMEOUT_MS: u32 = 5_000;
const LOCAL_PREVIEW_AUTO_MIN_SAMPLES: usize = 16_000;
const LOCAL_PREVIEW_MANUAL_MIN_SAMPLES: usize = 1;

type LocalFlushResult = Result<Option<String>, String>;
type PendingLocalFlush = tokio::sync::oneshot::Receiver<LocalFlushResult>;

#[derive(Debug, Default)]
struct LocalPreviewAutoFlushRuntime {
    active_generations: HashMap<String, u64>,
    in_flight: HashMap<String, (u64, PendingLocalFlush)>,
    recovery_audio: HashMap<String, (u64, Vec<f32>)>,
    sliding_lm_in_flight: HashSet<String>,
    sliding_lm_dirty: HashSet<String>,
    sliding_lm_states: HashMap<String, SlidingLmWindowState>,
    /// In-flight flushes whose text was cleared before it arrived.
    discarded_flushes: HashMap<String, u64>,
}

static LOCAL_PREVIEW_AUTO_FLUSH: Lazy<Mutex<LocalPreviewAutoFlushRuntime>> =
    Lazy::new(|| Mutex::new(LocalPreviewAutoFlushRuntime::default()));

#[derive(Clone, Debug, Default)]
struct SlidingLmWindowState {
    stable_context: String,
    editable_tail: String,
    current_preview: String,
    editable_start_byte: usize,
    editable_start_char: usize,
}

#[derive(Clone, Debug, Default)]
struct SlidingLmPromptContext {
    stable_context: String,
    editable_tail: String,
    new_chunk: String,
    current_preview: String,
    deterministic_notes: String,
    language: String,
    profile_name: String,
    current_app: String,
    custom_variables: Vec<crate::settings::CustomPromptVariable>,
}

#[derive(Clone, Debug)]
struct SlidingLmRequest {
    binding_id: String,
    generation: u64,
    settings: AppSettings,
    profile_id: Option<String>,
    stable_context: String,
    editable_tail: String,
    current_preview: String,
    editable_start_byte: usize,
    editable_start_char: usize,
    new_chunk: String,
    deterministic_notes: String,
    current_app: String,
}

fn prompt_needs_app_context(settings: &AppSettings, text: &str) -> bool {
    text.contains("${current_app}")
        || (settings.llm_context_prev_transcript_enabled
            && text.contains("${short_prev_transcript}"))
}

fn active_post_process_prompt<'a>(
    settings: &'a AppSettings,
    profile_id: Option<&str>,
) -> Option<&'a str> {
    let profile_override = profile_id
        .and_then(|id| settings.transcription_profiles.iter().find(|p| p.id == id))
        .and_then(|profile| profile.llm_prompt_override.as_deref())
        .filter(|prompt| !prompt.trim().is_empty());

    profile_override.or_else(|| {
        settings
            .post_process_selected_prompt_id
            .as_deref()
            .and_then(|id| settings.post_process_prompts.iter().find(|p| p.id == id))
            .map(|prompt| prompt.prompt.as_str())
    })
}

fn post_process_provider_and_model_are_configured(
    settings: &AppSettings,
    profile_id: Option<&str>,
) -> bool {
    let Some(provider) = settings.active_post_process_provider() else {
        return false;
    };
    let profile_model = profile_id
        .and_then(|id| settings.transcription_profiles.iter().find(|p| p.id == id))
        .and_then(|profile| profile.llm_model_override.as_deref())
        .filter(|model| !model.trim().is_empty());
    let global_model = settings
        .post_process_models
        .get(&provider.id)
        .map(String::as_str)
        .unwrap_or_default();

    !profile_model.unwrap_or(global_model).trim().is_empty()
}

fn resolve_active_app_window_title(
    captured_active_app: Option<&ActiveAppContext>,
    allow_active_app_lookup: bool,
    lookup: impl FnOnce() -> Option<String>,
) -> String {
    match captured_active_app {
        Some(context) => context.window_title.clone(),
        None if allow_active_app_lookup => lookup().unwrap_or_default(),
        None => String::new(),
    }
}

fn current_app_for_post_process_prompt(
    settings: &AppSettings,
    profile_id: Option<&str>,
    captured_active_app: Option<&ActiveAppContext>,
    allow_active_app_lookup: bool,
) -> String {
    let needs_app_context = post_process_provider_and_model_are_configured(settings, profile_id)
        && active_post_process_prompt(settings, profile_id)
            .is_some_and(|prompt| prompt_needs_app_context(settings, prompt));

    if needs_app_context {
        return resolve_active_app_window_title(
            captured_active_app,
            allow_active_app_lookup,
            crate::active_app::get_frontmost_app_name,
        );
    }

    String::new()
}

fn prompt_templates_require_current_app(
    app: &AppHandle,
    settings: &AppSettings,
    binding_id: &str,
    profile_id: Option<&str>,
) -> bool {
    const VAR_APP: &str = "${current_app}";
    let profile =
        profile_id.and_then(|id| settings.transcription_profiles.iter().find(|p| p.id == id));

    // LLM speech-to-text prompts are sent for every recording action.
    if crate::settings::active_llm_stt_model(settings).is_some_and(|model| {
        crate::settings::resolve_llm_stt_template(settings, profile, model).contains(VAR_APP)
    }) {
        return true;
    }

    // 1. Sliding LM window prompt (only if sliding LM is actually enabled).
    // Sliding-LM templates expose `${current_app}`, but not the transcript
    // context variable used by ordinary LLM prompt templates.
    if should_use_local_preview_auto_flush(app, settings, profile, binding_id)
        && settings.soniox_live_preview_sliding_lm_window_enabled
        && settings
            .soniox_live_preview_sliding_lm_window_prompt
            .contains(VAR_APP)
    {
        return true;
    }

    // 2. AI Replace action. Selection and quick-tap state are known only
    // after recording, so include every prompt variant that can be selected
    // for this configured action.
    if binding_id == "ai_replace_selection" {
        if prompt_needs_app_context(settings, &settings.ai_replace_system_prompt)
            || prompt_needs_app_context(settings, &settings.ai_replace_user_prompt)
        {
            return true;
        }
        if settings.ai_replace_allow_quick_tap
            && (prompt_needs_app_context(settings, &settings.ai_replace_quick_tap_system_prompt)
                || prompt_needs_app_context(settings, &settings.ai_replace_quick_tap_user_prompt))
        {
            return true;
        }
        if settings.ai_replace_allow_no_selection
            && (prompt_needs_app_context(settings, &settings.ai_replace_no_selection_system_prompt)
                || prompt_needs_app_context(
                    settings,
                    &settings.ai_replace_no_selection_user_prompt,
                ))
        {
            return true;
        }

        return false;
    }

    // 3. Voice Commands (only if voice commands are enabled and action is voice command)
    if binding_id == "voice_command" {
        return settings.voice_command_enabled
            && prompt_needs_app_context(settings, &settings.voice_command_system_prompt);
    }

    // 4. The selection-aware extension action applies its own user template
    // after ordinary transcription post-processing.
    if binding_id == "send_to_extension_with_selection"
        && prompt_needs_app_context(
            settings,
            &settings.send_to_extension_with_selection_user_prompt,
        )
    {
        return true;
    }

    // Only transcription actions execute the ordinary post-processing prompt.
    // Other recording actions (AI Replace, Voice Command, Screenshot) have
    // their own prompt paths covered above and must not inherit this check.
    if !is_transcribe_binding_id(binding_id)
        && binding_id != "send_to_extension"
        && binding_id != "send_to_extension_with_selection"
        && binding_id != crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID
    {
        return false;
    }

    // 5. LLM Post-Processing (only if LLM post-processing is actually enabled for this session)
    let force_post_process = force_post_process_requested(binding_id);
    let llm_enabled = profile
        .map(|profile| profile.llm_post_process_enabled)
        .unwrap_or(settings.post_process_enabled);
    let output_route_allows_post_process =
        post_process_allowed_for_binding(settings, profile, Some(binding_id));
    let post_process_can_run =
        (force_post_process || llm_enabled) && output_route_allows_post_process;

    if post_process_can_run && post_process_provider_and_model_are_configured(settings, profile_id)
    {
        if let Some(prompt) = active_post_process_prompt(settings, profile_id) {
            if prompt_needs_app_context(settings, prompt) {
                return true;
            }
        }
    }

    false
}

fn capture_recording_app_context(
    app: &AppHandle,
    binding_id: &str,
    settings: &AppSettings,
    profile_id: Option<&str>,
    captured_active_app: Option<&ActiveAppContext>,
    allow_active_app_lookup: bool,
) {
    let app_name = if prompt_templates_require_current_app(app, settings, binding_id, profile_id) {
        resolve_active_app_window_title(
            captured_active_app,
            allow_active_app_lookup,
            crate::active_app::get_frontmost_app_name,
        )
    } else {
        String::new()
    };

    if let Ok(mut context) = RECORDING_APP_CONTEXT.lock() {
        context.insert(binding_id.to_string(), app_name);
    }
}

fn take_recording_app_context(binding_id: &str) -> String {
    if let Ok(mut context) = RECORDING_APP_CONTEXT.lock() {
        return context.remove(binding_id).unwrap_or_default();
    }
    String::new()
}

fn peek_recording_app_context(binding_id: &str) -> String {
    if let Ok(context) = RECORDING_APP_CONTEXT.lock() {
        return context.get(binding_id).cloned().unwrap_or_default();
    }
    String::new()
}

fn force_post_process_requested(binding_id: &str) -> bool {
    FORCE_POST_PROCESS_BINDINGS
        .lock()
        .map(|bindings| bindings.contains(binding_id))
        .unwrap_or(false)
}

pub(crate) fn force_post_process_for_next_transcription(binding_id: &str) {
    match FORCE_POST_PROCESS_BINDINGS.lock() {
        Ok(mut bindings) => {
            bindings.insert(binding_id.to_string());
        }
        Err(err) => {
            warn!(
                "Failed to mark forced post-processing for '{}': {}",
                binding_id, err
            );
        }
    }
}

fn take_force_post_process_for_binding(binding_id: &str) -> bool {
    FORCE_POST_PROCESS_BINDINGS
        .lock()
        .map(|mut bindings| bindings.remove(binding_id))
        .unwrap_or(false)
}

pub(crate) fn clear_forced_post_processing() {
    FORCE_POST_PROCESS_BINDINGS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}

fn quick_tap_threshold_samples(threshold_ms: u32) -> usize {
    ((threshold_ms.max(1) as f32 / 1000.0) * RECORDING_SAMPLE_RATE_HZ) as usize
}

fn recording_duration_secs(sample_count: usize) -> f32 {
    sample_count as f32 / RECORDING_SAMPLE_RATE_HZ
}

fn should_use_soniox_async_file_for_realtime_fallback(sample_count: usize) -> bool {
    recording_duration_secs(sample_count) >= SONIOX_REALTIME_FALLBACK_ASYNC_THRESHOLD_SECS
}

fn effective_soniox_timeout_seconds(configured_timeout_seconds: u32, sample_count: usize) -> u32 {
    if !should_use_soniox_async_file_for_realtime_fallback(sample_count) {
        return configured_timeout_seconds;
    }

    let duration_secs = recording_duration_secs(sample_count);
    let duration_based_timeout = (duration_secs * SONIOX_LONG_AUDIO_TIMEOUT_MULTIPLIER
        + SONIOX_LONG_AUDIO_TIMEOUT_PADDING_SECS)
        .ceil() as u32;

    configured_timeout_seconds
        .max(duration_based_timeout)
        .min(SONIOX_LONG_AUDIO_MAX_TIMEOUT_SECS)
}

fn should_skip_transcription_for_quick_tap(
    binding_id: &str,
    recording_settings: &AppSettings,
    sample_count: usize,
) -> bool {
    if binding_id.starts_with("ai_replace") {
        if !recording_settings.ai_replace_allow_quick_tap {
            return false;
        }

        return sample_count
            < quick_tap_threshold_samples(recording_settings.ai_replace_quick_tap_threshold_ms);
    }

    if binding_id == "send_to_extension_with_selection" {
        if !recording_settings.send_to_extension_with_selection_allow_no_voice {
            return false;
        }

        return sample_count
            < quick_tap_threshold_samples(
                recording_settings.send_to_extension_with_selection_quick_tap_threshold_ms,
            );
    }

    if binding_id == "send_screenshot_to_extension" {
        if !recording_settings.screenshot_allow_no_voice {
            return false;
        }

        return sample_count
            < quick_tap_threshold_samples(
                recording_settings.screenshot_quick_tap_threshold_ms.clamp(
                    crate::settings::SCREENSHOT_QUICK_TAP_MIN_MS,
                    crate::settings::SCREENSHOT_QUICK_TAP_MAX_MS,
                ),
            );
    }

    false
}

fn set_last_remote_recording_retry(request: RemoteRecordingRetryRequest) -> bool {
    match LAST_REMOTE_RECORDING_RETRY.lock() {
        Ok(mut slot) => {
            *slot = Some(RemoteRecordingRetryState::Ready(request));
            true
        }
        Err(err) => {
            warn!(
                "Failed to store remote transcription retry request: {}",
                err
            );
            false
        }
    }
}

fn clear_last_remote_recording_retry() {
    match LAST_REMOTE_RECORDING_RETRY.lock() {
        Ok(mut slot) => {
            *slot = None;
        }
        Err(err) => {
            warn!(
                "Failed to clear remote transcription retry request: {}",
                err
            );
        }
    }
}

fn has_last_remote_recording_retry() -> bool {
    match LAST_REMOTE_RECORDING_RETRY.lock() {
        Ok(slot) => matches!(&*slot, Some(RemoteRecordingRetryState::Ready(_))),
        Err(err) => {
            warn!(
                "Failed to check remote transcription retry request: {}",
                err
            );
            false
        }
    }
}

fn remote_recording_retry_is_in_flight(retry_id: Option<u64>) -> bool {
    LAST_REMOTE_RECORDING_RETRY.lock().is_ok_and(|slot| {
        matches!(
            &*slot,
            Some(RemoteRecordingRetryState::InFlight(active_id))
                if retry_id.is_none_or(|retry_id| retry_id == *active_id)
        )
    })
}

// Locale keys shown to the user by `emit_repaste_error`.
const REPASTE_BUSY: &str = "errors.repasteBusy";
const REPASTE_RETRY_RUNNING: &str = "errors.repasteRetryRunning";
const REPASTE_NOTHING_TO_RETRY: &str = "errors.repasteNothingToRetry";
const REPASTE_AI_MISSING: &str = "errors.repasteAiMissing";
const REPASTE_NO_TEXT: &str = "errors.repasteNoText";
const REPASTE_NO_HISTORY: &str = "errors.repasteNoHistory";
const REPASTE_HISTORY_FAILED: &str = "errors.repasteHistoryFailed";

fn begin_last_remote_recording_retry(
    app: &AppHandle,
) -> Result<RemoteRecordingRetryRequest, String> {
    let state = app.state::<ManagedSessionState>();
    let state_guard =
        session_manager::lock_session_state(&state, "begin_last_remote_recording_retry");
    if session_manager::recording_start_is_blocked() {
        return Err(REPASTE_BUSY.to_string());
    }
    if !matches!(&*state_guard, session_manager::SessionState::Idle) {
        return Err(REPASTE_BUSY.to_string());
    }

    match LAST_REMOTE_RECORDING_RETRY.lock() {
        Ok(mut slot) => match &*slot {
            Some(RemoteRecordingRetryState::Ready(req)) => {
                let req_clone = req.clone();
                *slot = Some(RemoteRecordingRetryState::InFlight(req.retry_id));
                Ok(req_clone)
            }
            Some(RemoteRecordingRetryState::InFlight(_)) => {
                Err(REPASTE_RETRY_RUNNING.to_string())
            }
            None => Err(REPASTE_NOTHING_TO_RETRY.to_string()),
        },
        Err(err) => Err(format!("Failed to lock retry slot: {}", err)),
    }
}

fn restore_last_remote_recording_retry(
    retry_id: u64,
    request: RemoteRecordingRetryRequest,
) -> bool {
    if let Ok(mut slot) = LAST_REMOTE_RECORDING_RETRY.lock() {
        if let Some(RemoteRecordingRetryState::InFlight(id)) = &*slot {
            if *id == retry_id {
                *slot = Some(RemoteRecordingRetryState::Ready(request));
                return true;
            }
        }
    }
    false
}

fn clear_last_remote_recording_retry_by_id(retry_id: u64) {
    if let Ok(mut slot) = LAST_REMOTE_RECORDING_RETRY.lock() {
        if let Some(state) = &*slot {
            let matches = match state {
                RemoteRecordingRetryState::Ready(req) => req.retry_id == retry_id,
                RemoteRecordingRetryState::InFlight(id) => *id == retry_id,
            };
            if matches {
                *slot = None;
            }
        }
    }
}

pub fn clear_ready_remote_recording_retry_by_id(retry_id: u64) {
    if let Ok(mut slot) = LAST_REMOTE_RECORDING_RETRY.lock() {
        if let Some(RemoteRecordingRetryState::Ready(req)) = &*slot {
            if req.retry_id != retry_id {
                return;
            }
            *slot = None;
        }
    }
}

pub fn clear_any_ready_remote_recording_retry() {
    if let Ok(mut slot) = LAST_REMOTE_RECORDING_RETRY.lock() {
        if matches!(&*slot, Some(RemoteRecordingRetryState::Ready(_))) {
            *slot = None;
        }
    }
}

fn emit_remote_stt_error(app: &AppHandle, err_str: &str, include_retry_action: bool) {
    if include_retry_action {
        let _ = app.emit(
            "remote-stt-error",
            RemoteSttErrorEvent {
                message: err_str.to_string(),
                retry_action: Some(RemoteSttRetryActionEvent {
                    command: "retry_last_remote_transcription",
                    label: "Retry",
                }),
            },
        );
    } else {
        let _ = app.emit("remote-stt-error", err_str.to_string());
    }
}

fn handle_remote_transcription_error(app: &AppHandle, err_str: &str, include_retry_action: bool) {
    emit_remote_stt_error(app, err_str, include_retry_action);
    if include_retry_action {
        crate::plus_overlay_state::handle_transcription_error_with_retry(app, err_str, None);
    } else {
        crate::plus_overlay_state::handle_transcription_error(app, err_str);
    }
}

fn handle_remote_transcription_error_with_retry_session(
    app: &AppHandle,
    err_str: &str,
    retry_id: u64,
) -> bool {
    let retry_visible = crate::plus_overlay_state::handle_transcription_error_with_retry(
        app,
        err_str,
        Some(retry_id),
    );
    emit_remote_stt_error(app, err_str, retry_visible);
    retry_visible
}

fn empty_transcription_error_category(
    recording_elapsed: Duration,
    quick_tap_threshold_ms: u32,
    early_gemini_finalization: bool,
) -> Option<crate::plus_overlay_state::OverlayErrorCategory> {
    if is_short_dictation_tap(recording_elapsed, quick_tap_threshold_ms) {
        return None;
    }
    Some(if early_gemini_finalization {
        crate::plus_overlay_state::OverlayErrorCategory::GeminiEarlyFinalizationNoText
    } else {
        crate::plus_overlay_state::OverlayErrorCategory::NoText
    })
}

fn report_empty_transcription(
    app: &AppHandle,
    operation_stamp: OperationStamp,
    recording_elapsed: Duration,
    quick_tap_threshold_ms: u32,
    early_gemini_finalization: bool,
) -> bool {
    if !operation_stamp.is_current(app) || operation_stamp.was_cancelled(app) {
        return false;
    }
    let Some(category) = empty_transcription_error_category(
        recording_elapsed,
        quick_tap_threshold_ms,
        early_gemini_finalization,
    ) else {
        return false;
    };
    let message = category.display_text();
    let message_key = if early_gemini_finalization {
        "overlay.errors.geminiEarlyNoText.hint"
    } else {
        "overlay.errors.noText.hint"
    };
    error!("{} (operation={}, recording_ms={})", message, operation_stamp.operation_id, recording_elapsed.as_millis());
    let _ = app.emit("remote-stt-error", serde_json::json!({
        "message": message,
        "messageKey": message_key,
    }));
    crate::plus_overlay_state::show_error_overlay(app, category);
    true
}

fn register_stream_chunk_processor(
    binding_id: &str,
    settings: &AppSettings,
) -> SharedStreamChunkProcessor {
    let processor = Arc::new(Mutex::new(StreamChunkProcessor::from_settings(settings)));
    if let Ok(mut processors) = STREAM_CHUNK_PROCESSORS.lock() {
        processors.insert(binding_id.to_string(), Arc::clone(&processor));
    }
    processor
}

fn take_stream_chunk_processor(binding_id: &str) -> Option<SharedStreamChunkProcessor> {
    STREAM_CHUNK_PROCESSORS
        .lock()
        .ok()
        .and_then(|mut processors| processors.remove(binding_id))
}

/// Universal output adapter for all cloud live models (`should_use_live_streaming`).
/// Keeps provider transports agnostic of whether finalized chunks are routed to
/// Preview, held in memory until stop, or pasted incrementally while recording.
enum CloudLiveOutputRoute {
    /// Preview window owns output (`on_final_chunk = None`); providers update preview state.
    Preview,
    /// Providers stream and recognize speech in real time while a no-op sink accepts
    /// finalized chunks without touching clipboard, `StreamChunkProcessor`, or realtime
    /// Decapitalize. `complete_dictation_output` inserts the complete transcript once on stop.
    BufferedUntilStop,
    /// Chunks are processed incrementally and pasted live while recording.
    DirectLive(SharedStreamChunkProcessor),
}

impl CloudLiveOutputRoute {
    fn resolve(
        preview_output_only_enabled: bool,
        buffered_live_output: bool,
        binding_id: &str,
        settings: &AppSettings,
    ) -> Self {
        if preview_output_only_enabled {
            Self::Preview
        } else if buffered_live_output {
            Self::BufferedUntilStop
        } else {
            Self::DirectLive(register_stream_chunk_processor(binding_id, settings))
        }
    }

    fn chunk_callback<F>(&self, build_direct: F) -> Option<Arc<dyn Fn(String) + Send + Sync>>
    where
        F: FnOnce(SharedStreamChunkProcessor) -> Arc<dyn Fn(String) + Send + Sync>,
    {
        match self {
            Self::Preview => None,
            Self::BufferedUntilStop => Some(Arc::new(|_chunk: String| {})),
            Self::DirectLive(processor) => Some(build_direct(Arc::clone(processor))),
        }
    }

    fn chunk_callback_factory<T, F>(
        &self,
        build_direct: F,
    ) -> Option<Arc<dyn Fn(Arc<T>) -> Arc<dyn Fn(String) + Send + Sync> + Send + Sync>>
    where
        T: Send + Sync + 'static,
        F: FnOnce(
            SharedStreamChunkProcessor,
        ) -> Arc<dyn Fn(Arc<T>) -> Arc<dyn Fn(String) + Send + Sync> + Send + Sync>,
    {
        match self {
            Self::Preview => None,
            Self::BufferedUntilStop => {
                let sink: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_chunk: String| {});
                Some(Arc::new(move |_scope: Arc<T>| Arc::clone(&sink)))
            }
            Self::DirectLive(processor) => Some(build_direct(Arc::clone(processor))),
        }
    }
}

/// Queues text released by the spoken end-word gate behind earlier live chunks.
fn insert_end_word_remainder(app: &AppHandle, text: String, operation_stamp: OperationStamp) {
    if text.is_empty() {
        return;
    }
    let app = app.clone();
    if let Err(error) = crate::output_dispatch::run(move || {
        if operation_stamp.was_cancelled(&app) {
            return;
        }
        if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(
            text,
            app,
            operation_stamp.operation_id,
        ) {
            warn!("Failed to insert text held for the spoken end word: {}", error);
        }
    }) {
        warn!("Failed to queue text held for the spoken end word: {}", error);
    }
}

fn set_soniox_stream_emitted(binding_id: &str, emitted: bool) {
    if let Ok(mut map) = SONIOX_STREAM_EMITTED.lock() {
        map.insert(binding_id.to_string(), emitted);
    }
}

fn mark_soniox_stream_emitted(binding_id: &str) {
    set_soniox_stream_emitted(binding_id, true);
}

fn take_soniox_stream_emitted(binding_id: &str) -> bool {
    SONIOX_STREAM_EMITTED
        .lock()
        .ok()
        .and_then(|mut map| map.remove(binding_id))
        .unwrap_or(false)
}

fn set_deepgram_stream_emitted(binding_id: &str, emitted: bool) {
    if let Ok(mut map) = DEEPGRAM_STREAM_EMITTED.lock() {
        map.insert(binding_id.to_string(), emitted);
    }
}

fn mark_deepgram_stream_emitted(binding_id: &str) {
    set_deepgram_stream_emitted(binding_id, true);
}

fn take_deepgram_stream_emitted(binding_id: &str) -> bool {
    DEEPGRAM_STREAM_EMITTED
        .lock()
        .ok()
        .and_then(|mut map| map.remove(binding_id))
        .unwrap_or(false)
}

fn set_openai_realtime_whisper_stream_emitted(binding_id: &str, emitted: bool) {
    if let Ok(mut map) = OPENAI_REALTIME_WHISPER_STREAM_EMITTED.lock() {
        map.insert(binding_id.to_string(), emitted);
    }
}

fn mark_openai_realtime_whisper_stream_emitted(binding_id: &str) {
    set_openai_realtime_whisper_stream_emitted(binding_id, true);
}

fn take_openai_realtime_whisper_stream_emitted(binding_id: &str) -> bool {
    OPENAI_REALTIME_WHISPER_STREAM_EMITTED
        .lock()
        .ok()
        .and_then(|mut map| map.remove(binding_id))
        .unwrap_or(false)
}

fn set_reson8_stream_emitted(binding_id: &str, emitted: bool) {
    if let Ok(mut map) = RESON8_STREAM_EMITTED.lock() {
        map.insert(binding_id.to_string(), emitted);
    }
}

fn mark_reson8_stream_emitted(binding_id: &str) {
    set_reson8_stream_emitted(binding_id, true);
}

fn take_reson8_stream_emitted(binding_id: &str) -> bool {
    RESON8_STREAM_EMITTED
        .lock()
        .ok()
        .and_then(|mut map| map.remove(binding_id))
        .unwrap_or(false)
}

fn set_elevenlabs_stream_emitted(binding_id: &str, emitted: bool) {
    if let Ok(mut map) = ELEVENLABS_STREAM_EMITTED.lock() {
        map.insert(binding_id.to_string(), emitted);
    }
}

fn mark_elevenlabs_stream_emitted(binding_id: &str) {
    set_elevenlabs_stream_emitted(binding_id, true);
}

fn take_elevenlabs_stream_emitted(binding_id: &str) -> bool {
    ELEVENLABS_STREAM_EMITTED
        .lock()
        .ok()
        .and_then(|mut map| map.remove(binding_id))
        .unwrap_or(false)
}

fn register_gemini_background_finalization(
    binding_id: &str,
    operation_id: u64,
    overlay_generation: u64,
) -> Arc<PendingGeminiBackgroundFinalization> {
    let pending = Arc::new(PendingGeminiBackgroundFinalization {
        binding_id: binding_id.to_string(),
        operation_id,
        overlay_generation,
        delivery_confirmed: AtomicBool::new(false),
        session_detached: AtomicBool::new(false),
        foreground_released: AtomicBool::new(false),
        output_withheld: AtomicBool::new(false),
    });
    if let Ok(mut map) = PENDING_GEMINI_BACKGROUND_FINALIZATIONS.lock() {
        map.insert(operation_id, Arc::clone(&pending));
    }
    pending
}

fn take_gemini_background_finalization(
    operation_id: u64,
) -> Option<Arc<PendingGeminiBackgroundFinalization>> {
    let mut map = PENDING_GEMINI_BACKGROUND_FINALIZATIONS.lock().ok()?;
    map.remove(&operation_id)
}

fn gemini_background_finalization_can_deliver(operation_id: u64) -> bool {
    PENDING_GEMINI_BACKGROUND_FINALIZATIONS
        .lock()
        .ok()
        .and_then(|map| map.get(&operation_id).cloned())
        .is_some_and(|pending| pending.session_detached.load(Ordering::Acquire))
}

/// Background text is typed only while no newer recording or transcription owns the
/// session. After the first skip the rest stays out too, the insertion is reported as
/// incomplete once, and History keeps the full text.
fn gemini_background_output_allowed(app: &AppHandle, operation_stamp: OperationStamp) -> bool {
    let pending = PENDING_GEMINI_BACKGROUND_FINALIZATIONS
        .lock()
        .ok()
        .and_then(|map| map.get(&operation_stamp.operation_id).cloned());
    let Some(pending) = pending else {
        return false;
    };
    gemini_background_output_may_continue(
        &pending.output_withheld,
        || !operation_stamp.was_cancelled(app)
            && operation_allows_final_output(
                operation_stamp.is_current(app), session_manager::is_idle(app),
                session_manager::is_latest_operation(operation_stamp.operation_id),
            ),
        || {
            warn!(
                "Skipping late Gemini text of operation {}: a newer recording or transcription owns the session",
                operation_stamp.operation_id
            );
            crate::clipboard::drop_held_trailing_whitespace(operation_stamp.operation_id);
            let _ = app.emit("paste-error", ());
            show_native_paste_error(app, PasteFailureNotice::Generic);
        },
    )
}

fn confirm_gemini_background_delivery(
    app: &AppHandle,
    operation_id: u64,
) -> bool {
    let pending = PENDING_GEMINI_BACKGROUND_FINALIZATIONS
        .lock()
        .ok()
        .and_then(|map| map.get(&operation_id).cloned());
    let Some(pending) = pending else {
        return false;
    };

    pending.delivery_confirmed.store(true, Ordering::Release);
    release_gemini_finalization_foreground(app, &pending)
}

fn release_gemini_finalization_foreground(
    app: &AppHandle,
    pending: &PendingGeminiBackgroundFinalization,
) -> bool {
    if !pending.delivery_confirmed.load(Ordering::Acquire)
        || !pending.session_detached.load(Ordering::Acquire)
        || pending.foreground_released.swap(true, Ordering::AcqRel)
    {
        return false;
    }

    if let Err(error) = crate::clipboard::release_streaming_paste_session_if_matches(
        app,
        pending.operation_id,
    ) {
        warn!(
            "Failed to restore clipboard while detaching Gemini finalization: {}",
            error
        );
    }

    let released = session_manager::exit_processing_if_matches(app, pending.operation_id);
    if released {
        reset_toggle_state(app, &pending.binding_id);
        change_tray_icon(app, TrayIconState::Idle);
        debug!(
            "Detached delivered Vercel Gemini operation {} for background finalization",
            pending.operation_id
        );
    } else {
        debug!(
            "Vercel Gemini operation {} no longer owns the foreground session",
            pending.operation_id
        );
    }
    released
}

fn mark_gemini_finalizing_session_detached(
    app: &AppHandle,
    pending: Arc<PendingGeminiBackgroundFinalization>,
    timeout_ms: u64,
) {
    pending.session_detached.store(true, Ordering::Release);
    if !pending.delivery_confirmed.load(Ordering::Acquire) {
        return;
    }

    let app_for_release = app.clone();
    if let Err(error) = crate::output_dispatch::run_sync(timeout_ms, move || {
        release_gemini_finalization_foreground(&app_for_release, &pending);
    }) {
        warn!(
            "Failed to release delivered Gemini finalization from the foreground: {}",
            error
        );
    }
}

struct GeminiBackgroundFinalizationGuard {
    operation_id: u64,
}

impl Drop for GeminiBackgroundFinalizationGuard {
    fn drop(&mut self) {
        let operation_id = self.operation_id;
        if crate::output_dispatch::run(move || {
            let _ = take_gemini_background_finalization(operation_id);
        })
        .is_err()
        {
            let _ = take_gemini_background_finalization(operation_id);
        }
    }
}

fn clamp_prev_transcript_words(settings: &AppSettings) -> usize {
    settings
        .llm_context_prev_transcript_max_words
        .clamp(1, 2000)
}

fn clamp_prev_transcript_expiry(settings: &AppSettings) -> Duration {
    Duration::from_secs(
        settings
            .llm_context_prev_transcript_expiry_seconds
            .clamp(10, 86_400),
    )
}

fn resolve_effective_language(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> String {
    let requested = profile
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());

    if settings.transcription_provider != TranscriptionProvider::Local {
        return requested;
    }

    let mm = app.state::<Arc<ModelManager>>();
    let Some(model_info) = mm.get_model_info(&settings.selected_model) else {
        return requested;
    };

    model::effective_language(
        &requested,
        &model_info.supported_languages,
        model_info.supports_language_detection,
    )
}

fn resolve_effective_translate_to_english(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    crate::managers::remote_stt::resolve_effective_translate_to_english(settings, profile)
}

fn resolve_profile_name(profile: Option<&TranscriptionProfile>) -> String {
    profile
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Default".to_string())
}

fn resolve_short_prev_transcript(settings: &AppSettings, current_app: &str) -> String {
    if !settings.llm_context_prev_transcript_enabled || current_app.trim().is_empty() {
        return String::new();
    }

    crate::transcript_context::get_short_prev_transcript(
        current_app,
        clamp_prev_transcript_words(settings),
        clamp_prev_transcript_expiry(settings),
    )
}

fn update_short_prev_transcript(settings: &AppSettings, current_app: &str, transcription: &str) {
    if !settings.llm_context_prev_transcript_enabled
        || current_app.trim().is_empty()
        || transcription.trim().is_empty()
    {
        return;
    }

    crate::transcript_context::update_transcript_context(
        current_app,
        transcription,
        clamp_prev_transcript_words(settings),
        clamp_prev_transcript_expiry(settings),
    );
}

fn build_llm_template_context(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    current_app: &str,
    output: &str,
    instruction: &str,
    selection: &str,
) -> LlmTemplateContext {
    let now = chrono::Local::now();
    let translate_to_english = resolve_effective_translate_to_english(settings, profile);

    LlmTemplateContext {
        output: output.to_string(),
        custom_words: if settings.custom_words_enabled && !settings.custom_words.is_empty() {
            settings.custom_words.join("\n")
        } else {
            "(none provided)".to_string()
        },
        instruction: instruction.to_string(),
        selection: selection.to_string(),
        current_app: current_app.to_string(),
        short_prev_transcript: resolve_short_prev_transcript(settings, current_app),
        language: resolve_effective_language(app, settings, profile),
        profile_name: resolve_profile_name(profile),
        time_local: now.format("%A, %B %-d, %Y %-I:%M:%S %p").to_string(),
        date_iso: now.to_rfc3339(),
        translate_to_english: translate_to_english.to_string(),
        custom_variables: settings.custom_prompt_variables.clone(),
    }
}

fn apply_llm_template_vars(template: &str, context: &LlmTemplateContext) -> String {
    crate::settings::expand_template_vars_once(
        template,
        &[
            ("output", &context.output),
            ("custom_words", &context.custom_words),
            ("instruction", &context.instruction),
            ("selection", &context.selection),
            ("current_app", &context.current_app),
            ("short_prev_transcript", &context.short_prev_transcript),
            ("language", &context.language),
            ("profile_name", &context.profile_name),
            ("time_local", &context.time_local),
            ("date_iso", &context.date_iso),
            ("translate_to_english", &context.translate_to_english),
        ],
        &context.custom_variables,
    )
}

#[cfg(test)]
mod llm_template_regression_tests {
    use super::*;

    #[test]
    fn llm_template_only_expands_placeholders_from_the_original_template() {
        let context = LlmTemplateContext {
            output: "Unicode: почта ${language}; quotes: \"x\"; slash: \\; dollars: $$"
                .to_string(),
            custom_words: "AivoRelay\nБренд ${output}".to_string(),
            instruction: String::new(),
            selection: "${output}".to_string(),
            language: "en".to_string(),
            ..Default::default()
        };

        assert_eq!(
            apply_llm_template_vars(
                "${output}|${output}|${custom_words}|${custom_words}|${instruction}|${selection}|${unknown}|${unfinished",
                &context,
            ),
            "Unicode: почта ${language}; quotes: \"x\"; slash: \\; dollars: $$|Unicode: почта ${language}; quotes: \"x\"; slash: \\; dollars: $$|AivoRelay\nБренд ${output}|AivoRelay\nБренд ${output}||${output}|${unknown}|${unfinished"
        );
    }

    #[test]
    fn default_ai_replace_prompt_preserves_placeholder_text_inside_selection() {
        let settings = crate::settings::get_default_settings();
        let context = LlmTemplateContext {
            output: "const label = \"${language}\";".to_string(),
            instruction: "Add a comment".to_string(),
            language: "en".to_string(),
            ..Default::default()
        };

        assert_eq!(
            apply_llm_template_vars(&settings.ai_replace_user_prompt, &context),
            "INSTRUCTION:\nAdd a comment\n\nTEXT:\nconst label = \"${language}\";"
        );
    }

    #[test]
    fn llm_template_expands_custom_variables_single_pass_without_shadowing_builtins() {
        let context = LlmTemplateContext {
            output: "Dictated ${about_me} text".to_string(),
            language: "en".to_string(),
            custom_variables: vec![
                crate::settings::CustomPromptVariable {
                    id: "v1".to_string(),
                    name: "about_me".to_string(),
                    value: "Name: Alex\nLine 2: Привет 世界\nLiteral: ${output} ${style_rules}"
                        .to_string(),
                    enabled: true,
                },
                crate::settings::CustomPromptVariable {
                    id: "v2".to_string(),
                    name: "style_rules".to_string(),
                    value: "Keep it brief".to_string(),
                    enabled: true,
                },
                crate::settings::CustomPromptVariable {
                    id: "v3".to_string(),
                    name: "disabled_note".to_string(),
                    value: "SECRET".to_string(),
                    enabled: false,
                },
                // Hand-edited reserved collision must never shadow built-in variables.
                crate::settings::CustomPromptVariable {
                    id: "v4".to_string(),
                    name: "output".to_string(),
                    value: "HIJACKED".to_string(),
                    enabled: true,
                },
            ],
            ..Default::default()
        };

        assert_eq!(
            apply_llm_template_vars(
                "${about_me}|${style_rules}|[${disabled_note}]|${output}|${unknown}|${unfinished",
                &context,
            ),
            "Name: Alex\nLine 2: Привет 世界\nLiteral: ${output} ${style_rules}|Keep it brief|[]|Dictated ${about_me} text|${unknown}|${unfinished"
        );
    }
}

fn is_blank_transcription(transcription: &str) -> bool {
    transcription.trim().is_empty()
}

/// Inserts a streamed LLM answer while it arrives, through the recording's dictation
/// output session: window protection, early opening key, held trailing whitespace and
/// clipboard backup work as for live transcription.
struct LlmLiveInsert {
    app: AppHandle,
    stamp: OperationStamp,
    processor: crate::llm_live_output::LlmLiveOutputProcessor,
    clipboard_session: bool,
    completed: bool,
    pending: Arc<Mutex<PendingLlmOutput>>,
}

/// Answer text waiting for the output worker. A clipboard paste occupies it for
/// about a quarter second, so pieces that arrive meanwhile join the next paste
/// instead of queueing one paste per token.
#[derive(Default)]
struct PendingLlmOutput {
    text: String,
    paste_queued: bool,
}

impl PendingLlmOutput {
    /// Adds text and returns true when no queued paste will pick it up yet.
    fn append(&mut self, text: &str) -> bool {
        self.text.push_str(text);
        !std::mem::replace(&mut self.paste_queued, true)
    }

    /// Takes all waiting text for the paste that runs now.
    fn take(&mut self) -> String {
        self.paste_queued = false;
        std::mem::take(&mut self.text)
    }
}

fn lock_pending_llm_output(pending: &Mutex<PendingLlmOutput>) -> std::sync::MutexGuard<'_, PendingLlmOutput> {
    pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl LlmLiveInsert {
    fn new(app: &AppHandle, stamp: OperationStamp, settings: &AppSettings) -> Self {
        Self {
            app: app.clone(),
            stamp,
            processor: crate::llm_live_output::LlmLiveOutputProcessor::from_settings(settings),
            clipboard_session: false,
            completed: false,
            pending: Arc::default(),
        }
    }

    /// Queues the next answer piece for insertion. Returns false once the
    /// recording was cancelled, which stops the stream.
    fn deliver(&mut self, piece: &str) -> bool {
        if self.stamp.was_cancelled(&self.app) {
            return false;
        }
        let text = self.processor.push(piece);
        self.dispatch(text);
        true
    }

    /// Queues the text still held back once the answer has ended.
    fn complete(&mut self) {
        let text = self.processor.finish();
        self.dispatch(text);
        self.completed = true;
    }

    fn has_emitted_text(&self) -> bool {
        self.processor.has_emitted_text()
    }

    fn dispatch(&mut self, text: String) {
        if text.is_empty() || self.stamp.was_cancelled(&self.app) {
            return;
        }
        let operation_id = self.stamp.operation_id;
        if !self.clipboard_session {
            self.clipboard_session = true;
            crate::clipboard::release_cloud_live_buffering_for_llm_stream(operation_id);
            queue_streaming_paste_session_begin(&self.app, operation_id);
        }
        if !lock_pending_llm_output(&self.pending).append(&text) {
            return;
        }
        let app = self.app.clone();
        let stamp = self.stamp;
        let pending = Arc::clone(&self.pending);
        if let Err(error) = crate::output_dispatch::run(move || {
            let text = lock_pending_llm_output(&pending).take();
            if stamp.was_cancelled(&app) {
                debug!("Skipping queued LLM output for cancelled operation {}", operation_id);
                return;
            }
            if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(text, app, operation_id) {
                warn!("Failed to insert streamed LLM output: {}", error);
            }
        }) {
            // The text stays pending, so the next piece queues it again.
            lock_pending_llm_output(&self.pending).paste_queued = false;
            warn!("Failed to queue streamed LLM output insert: {}", error);
        }
    }
}

#[cfg(test)]
mod llm_live_insert_tests {
    use super::PendingLlmOutput;

    #[test]
    fn answer_pieces_join_while_a_paste_is_queued() {
        let mut pending = PendingLlmOutput::default();
        assert!(pending.append("Hel"));
        assert!(!pending.append("lo"));
        assert!(!pending.append(" world"));
        assert_eq!(pending.take(), "Hello world");
        assert!(pending.append("!"), "a piece after the paste took the text queues a new one");
        assert_eq!(pending.take(), "!");
        assert_eq!(pending.take(), "");
    }

    #[test]
    fn forced_post_processing_plans_live_insertion_for_window_protection() {
        let mut settings = crate::settings::get_default_settings();
        settings.transcription_provider = crate::settings::TranscriptionProvider::RemoteDeepgram;
        settings.deepgram_live_enabled = false;
        settings.post_process_enabled = false;
        settings.post_process_live_stream_insert = true;
        assert!(!super::llm_live_insert_planned(&settings, None, false, false));
        assert!(super::llm_live_insert_planned(&settings, None, false, true));
        settings.post_process_live_stream_insert = false;
        assert!(!super::llm_live_insert_planned(&settings, None, false, true));
    }

    #[test]
    fn answer_forced_at_stop_streams_only_into_a_protected_window() {
        let mut output = crate::settings::ResolvedOutputSettings::resolve(
            &crate::settings::get_default_settings(), None,
        );
        output.check_active_window = false;
        assert!(super::llm_live_insert_is_protected(&output, false), "nothing to protect");
        output.check_active_window = true;
        assert_eq!(super::llm_live_insert_is_protected(&output, false), !cfg!(target_os = "windows"));
        assert!(super::llm_live_insert_is_protected(&output, true));
    }
}

struct LiveSink<'a>(&'a mut LlmLiveInsert, &'a AppSettings);

impl llm_dispatch::Sink for LiveSink<'_> {
    fn push(&mut self, text: &str) -> bool { self.0.deliver(text) }
    fn committed(&self) -> bool { self.0.has_emitted_text() }
    fn discard_uncommitted(&mut self) {
        self.0.processor = crate::llm_live_output::LlmLiveOutputProcessor::from_settings(self.1);
    }
}

fn routed_metadata(route: &llm_dispatch::Route, reasoning: Option<String>) -> crate::managers::history::PostProcessHistoryMetadata {
    let mut metadata = build_post_process_history_metadata(&route.provider, &route.model, reasoning);
    metadata.route = Some(route.history.clone());
    metadata
}

fn report_completion_failure(app: &AppHandle, source: &str, generation: u64,
    error: &llm_dispatch::Failure, interrupted: bool)
{
    use crate::managers::subscription_cli::catalog::CliError;
    use crate::plus_overlay_state::OverlayErrorCategory;
    let key = if interrupted {
        "errors.cli.interrupted".to_string()
    } else if error.code == CliError::ApiFailed && error.route.history.fallback_from.is_none() {
        "errors.postProcessNoticeTitle".to_string()
    } else {
        format!("errors.cli.{}", serde_json::to_value(error.code).unwrap_or_default().as_str().unwrap_or("api_failed"))
    };
    let detail = error.to_string();
    let raised = crate::notices::raise_with_id(app, source, Some(generation), "warning", "Text processing failed",
        Some(&key), Some(detail.clone()), Some("postprocessing"));
    if raised.is_some() && source == "postprocess" {
        let category = match error.code {
            CliError::RateLimited => OverlayErrorCategory::RateLimited,
            CliError::QuotaExceeded | CliError::SpendLimit => OverlayErrorCategory::Billing,
            _ => return,
        };
        crate::plus_overlay_state::show_error_overlay_with_message(app, category, detail);
    }
}

/// Post-process transcription with LLM, optionally using profile-specific settings.
///
/// If `profile` is Some, uses the profile's LLM settings:
/// - `profile.llm_post_process_enabled` determines if post-processing is enabled
/// - `profile.llm_prompt_override` overrides the global prompt (if set)
/// - `profile.llm_model_override` overrides the global model (if set and valid for current provider)
///
/// If `profile` is None (default profile), uses global settings.
/// If `force_manual` is true, the enable flag gates are bypassed.
/// If `live` is Some, the answer is streamed and inserted while it arrives.
/// `notice_source` keeps Benchmark warnings apart from dictation warnings.
async fn maybe_post_process_transcription(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    template_context: &LlmTemplateContext,
    force_manual: bool,
    live: Option<&mut LlmLiveInsert>,
    recording: Option<u64>,
    notice_source: &'static str,
) -> PostProcessTranscriptionOutcome {
    let generation = crate::notices::begin_next(app, notice_source);
    let result = maybe_post_process_transcription_inner(app, settings, profile, template_context,
        force_manual, live, recording, notice_source, generation).await;
    if let PostProcessTranscriptionOutcome::Processed { metadata, .. } = &result {
        if let Some(route) = metadata.route.as_ref().filter(|r| r.fallback_from.is_some() && r.error.is_none()) {
            crate::notices::raise(app, notice_source, Some(generation), "warning", "API fallback used",
                Some("errors.cli.fallback_used"), Some(route.provider.clone()), Some("postprocessing"));
        }
        crate::notices::succeed(app, notice_source, generation);
    }
    result
}

/// Notice detail; the page translates details that are locale keys.
const POST_PROCESS_NO_TEXT: &str = "errors.postProcessNoText";

async fn maybe_post_process_transcription_inner(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    template_context: &LlmTemplateContext,
    force_manual: bool,
    live: Option<&mut LlmLiveInsert>,
    recording: Option<u64>,
    notice_source: &'static str,
    notice_generation: u64,
) -> PostProcessTranscriptionOutcome {
    if is_blank_transcription(&template_context.output) {
        debug!("Post-processing skipped because the transcription is empty");
        return PostProcessTranscriptionOutcome::Skipped;
    }

    if !force_manual {
        // Determine if post-processing is enabled based on profile or global setting.
        let is_enabled = match profile {
            Some(p) => p.llm_post_process_enabled,
            None => settings.post_process_enabled,
        };

        if !is_enabled {
            return PostProcessTranscriptionOutcome::Skipped;
        }

        if let Some((word_count, min_words)) =
            short_dictation_post_process_skip(settings, &template_context.output, force_manual)
        {
            info!(
                "Skipping LLM post-processing for short dictation ({} word(s) < {} minimum)",
                word_count, min_words
            );
            return PostProcessTranscriptionOutcome::Skipped;
        }
    }

    let provider = match settings.active_post_process_provider().cloned() {
        Some(provider) => provider,
        None => {
            debug!("Post-processing enabled but no provider is selected");
            return PostProcessTranscriptionOutcome::Skipped;
        }
    };

    // Determine model: profile override > global setting
    let global_model = settings
        .post_process_models
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();

    let model = match profile {
        Some(p) => {
            // Use profile override if set and non-empty, otherwise fall back to global
            p.llm_model_override
                .as_ref()
                .filter(|m| !m.trim().is_empty())
                .cloned()
                .unwrap_or(global_model)
        }
        None => global_model,
    };

    if model.trim().is_empty() {
        debug!(
            "Post-processing skipped because provider '{}' has no model configured",
            provider.id
        );
        return PostProcessTranscriptionOutcome::Failed {
            prompt_template: None,
            metadata: build_post_process_history_metadata(&provider, &model, None),
        };
    }

    // Determine prompt: profile override > global selected prompt
    let prompt_template = match profile {
        Some(p)
            if p.llm_prompt_override
                .as_ref()
                .map_or(false, |s| !s.trim().is_empty()) =>
        {
            // Use profile's prompt override
            p.llm_prompt_override.clone().unwrap()
        }
        _ => {
            // Use global selected prompt
            let selected_prompt_id = match &settings.post_process_selected_prompt_id {
                Some(id) => id.clone(),
                None => {
                    debug!("Post-processing skipped because no prompt is selected");
                    return PostProcessTranscriptionOutcome::Failed {
                        prompt_template: None,
                        metadata: build_post_process_history_metadata(&provider, &model, None),
                    };
                }
            };

            match settings
                .post_process_prompts
                .iter()
                .find(|prompt| prompt.id == selected_prompt_id)
            {
                Some(prompt) => prompt.prompt.clone(),
                None => {
                    debug!(
                        "Post-processing skipped because prompt '{}' was not found",
                        selected_prompt_id
                    );
                    return PostProcessTranscriptionOutcome::Failed {
                        prompt_template: None,
                        metadata: build_post_process_history_metadata(&provider, &model, None),
                    };
                }
            }
        }
    };

    if prompt_template.trim().is_empty() {
        debug!("Post-processing skipped because the selected prompt is empty");
        return PostProcessTranscriptionOutcome::Failed {
            prompt_template: None,
            metadata: build_post_process_history_metadata(&provider, &model, None),
        };
    }

    debug!(
        "Starting LLM post-processing with provider '{}' (model: {})",
        provider.id, model
    );

    let processed_prompt = apply_llm_template_vars(&prompt_template, template_context);
    debug!("Processed prompt length: {} chars", processed_prompt.len());

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            if !apple_intelligence::check_apple_intelligence_availability() {
                debug!("Apple Intelligence selected but not currently available on this device");
                return PostProcessTranscriptionOutcome::Failed {
                    prompt_template: Some(prompt_template),
                    metadata: build_post_process_history_metadata(&provider, &model, None),
                };
            }

            let llm_tracker = app.state::<Arc<LlmOperationTracker>>();
            let operation_id = llm_tracker.start_operation();
            show_thinking_overlay(app);

            let token_limit = model.trim().parse::<i32>().unwrap_or(0);
            return match apple_intelligence::process_text(&processed_prompt, token_limit) {
                Ok(result) => {
                    if llm_tracker.is_cancelled(operation_id) {
                        debug!(
                            "LLM post-processing operation {} was cancelled, discarding result",
                            operation_id
                        );
                        return PostProcessTranscriptionOutcome::Cancelled;
                    }

                    if result.trim().is_empty() {
                        debug!("Apple Intelligence returned an empty response");
                        crate::notices::raise(app, notice_source, Some(notice_generation), "warning", "Text processing failed",
                            Some("errors.postProcessNoticeTitle"), Some(POST_PROCESS_NO_TEXT.into()), Some("speech"));
                        PostProcessTranscriptionOutcome::Failed {
                            prompt_template: Some(prompt_template),
                            metadata: build_post_process_history_metadata(&provider, &model, None),
                        }
                    } else {
                        debug!(
                            "Apple Intelligence post-processing succeeded. Output length: {} chars",
                            result.len()
                        );
                        PostProcessTranscriptionOutcome::Processed {
                            text: result,
                            prompt_template,
                            metadata: build_post_process_history_metadata(&provider, &model, None),
                        }
                    }
                }
                Err(err) => {
                    if llm_tracker.is_cancelled(operation_id) {
                        debug!(
                            "LLM post-processing operation {} was cancelled, skipping error handling",
                            operation_id
                        );
                        return PostProcessTranscriptionOutcome::Cancelled;
                    }

                    error!("Apple Intelligence post-processing failed: {}", err);
                    crate::notices::raise(app, notice_source, Some(notice_generation), "warning", "Text processing failed",
                        Some("errors.postProcessNoticeTitle"), Some(err.to_string()), Some("speech"));
                    PostProcessTranscriptionOutcome::Failed {
                        prompt_template: Some(prompt_template),
                        metadata: build_post_process_history_metadata(&provider, &model, None),
                    }
                }
            };
        }

        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            debug!("Apple Intelligence provider selected on unsupported platform");
            return PostProcessTranscriptionOutcome::Failed {
                prompt_template: Some(prompt_template),
                metadata: build_post_process_history_metadata(&provider, &model, None),
            };
        }
    }

    let llm_tracker = app.state::<Arc<LlmOperationTracker>>();
    let operation_id = llm_tracker.start_operation();
    show_thinking_overlay(app);


    // Build reasoning config from settings
    let reasoning_config = crate::llm_client::ReasoningConfig::from_user_toggle(
        settings.post_process_reasoning_enabled,
        settings.post_process_reasoning_budget,
    );

    let request = CompletionRequest {
        provider, model, system: None, user: processed_prompt, reasoning: reasoning_config,
        feature: LlmFeature::PostProcessing, recording, profile: profile.map(|p| p.id.clone()),
        stream: live.is_some(), cancel: llm_tracker.token_for(operation_id),
    };
    if let Some(live) = live {
        return stream_post_process_into_live_insert(live, settings, request, llm_tracker.inner(),
            operation_id, prompt_template, notice_generation).await;
    }

    match llm_dispatch::complete(app, settings, request, &mut llm_dispatch::Collect).await {
        Ok(llm_dispatch::Answer { route, content: Some(content), truncated, effective_reasoning, .. }) => {
            if llm_tracker.is_cancelled(operation_id) {
                debug!(
                    "LLM post-processing operation {} was cancelled, discarding result",
                    operation_id
                );
                return PostProcessTranscriptionOutcome::Cancelled;
            }

            // Strip invisible Unicode characters that some LLMs (e.g., Qwen) may insert
            let content = if settings.zero_width_filter_enabled {
                content
                    .replace('\u{200B}', "") // Zero-Width Space
                    .replace('\u{200C}', "") // Zero-Width Non-Joiner
                    .replace('\u{200D}', "") // Zero-Width Joiner
                    .replace('\u{FEFF}', "") // Byte Order Mark / Zero-Width No-Break Space
            } else {
                content
            };
            if is_blank_transcription(&content) {
                warn!("LLM post-processing returned blank text; using the original transcription");
                crate::notices::raise(app, notice_source, Some(notice_generation), "warning", "Text processing failed",
                    Some("errors.postProcessNoticeTitle"), Some(POST_PROCESS_NO_TEXT.into()), Some("speech"));
                return PostProcessTranscriptionOutcome::Failed {
                    prompt_template: Some(prompt_template),
                    metadata: routed_metadata(&route, effective_reasoning),
                };
            }
            debug!(
                "LLM post-processing succeeded for provider '{}'. Output length: {} chars",
                route.provider.id,
                content.len()
            );
            let mut metadata =
                routed_metadata(&route, effective_reasoning);
            if truncated {
                // Still a successful answer; History only marks that it may be incomplete.
                metadata.status = Some(crate::managers::history::PostProcessHistoryStatus::Truncated);
            }
            PostProcessTranscriptionOutcome::Processed {
                text: content,
                prompt_template,
                metadata,
            }
        }
        Ok(llm_dispatch::Answer { route,
            content: None,
            effective_reasoning,
            ..
        }) => {
            if llm_tracker.is_cancelled(operation_id) {
                debug!(
                    "LLM post-processing operation {} was cancelled, skipping error handling",
                    operation_id
                );
                return PostProcessTranscriptionOutcome::Cancelled;
            }

            error!("LLM API response has no content");
            crate::notices::raise(app, notice_source, Some(notice_generation), "warning", "Text processing failed",
                Some("errors.postProcessNoticeTitle"), Some(POST_PROCESS_NO_TEXT.into()), Some("speech"));
            PostProcessTranscriptionOutcome::Failed {
                prompt_template: Some(prompt_template),
                metadata: routed_metadata(&route, effective_reasoning),
            }
        }
        Err(e) => {
            if e.code == crate::managers::subscription_cli::catalog::CliError::Cancelled || llm_tracker.is_cancelled(operation_id) {
                debug!(
                    "LLM post-processing operation {} was cancelled, skipping error handling",
                    operation_id
                );
                return PostProcessTranscriptionOutcome::Cancelled;
            }

            error!(
                "LLM post-processing failed for provider '{}': {}. Falling back to original transcription.",
                e.route.provider.id,
                e
            );
            report_completion_failure(app, notice_source, notice_generation, &e, false);
            PostProcessTranscriptionOutcome::Failed {
                prompt_template: Some(prompt_template),
                metadata: routed_metadata(&e.route, None),
            }
        }
    }
}

/// Streams the post-processing answer into `live`. A provider without streaming
/// answers in one piece, which is inserted the same way. When the answer breaks
/// off after text was inserted, that text stays and becomes the processed result;
/// before any text, the original transcription is used as without streaming.
#[allow(clippy::too_many_arguments)]
async fn stream_post_process_into_live_insert(
    live: &mut LlmLiveInsert,
    settings: &AppSettings,
    request: CompletionRequest,
    llm_tracker: &Arc<LlmOperationTracker>,
    operation_id: u64,
    prompt_template: String,
    notice_generation: u64,
) -> PostProcessTranscriptionOutcome {
    let app = live.app.clone();
    let result = llm_dispatch::complete(&app, settings, request, &mut LiveSink(live, settings)).await;
    let route = match &result { Ok(answer) => &answer.route, Err(error) => &error.route };
    let provider = &route.provider;
    if llm_tracker.is_cancelled(operation_id) || live.stamp.was_cancelled(&live.app)
        || result.as_ref().is_err_and(|e| e.code == crate::managers::subscription_cli::catalog::CliError::Cancelled) {
        debug!(
            "LLM post-processing operation {} was cancelled, discarding streamed result",
            operation_id
        );
        return PostProcessTranscriptionOutcome::Cancelled;
    }
    match &result {
        Ok(completion) => debug!(
            "LLM post-processing finished for provider '{}' (streamed: {}). Output length: {} chars",
            provider.id,
            completion.streamed,
            live.processor.raw_text().len()
        ),
        Err(error) => error!(
            "LLM post-processing failed for provider '{}' while streaming: {}",
            provider.id, error
        ),
    }
    if let Err(error) = &result {
        report_completion_failure(&live.app, "postprocess", notice_generation, error, live.has_emitted_text());
    } else if is_blank_transcription(live.processor.raw_text()) {
        crate::notices::raise(&live.app, "postprocess", Some(notice_generation), "warning", "Text processing failed",
            Some("errors.postProcessNoticeTitle"), Some(POST_PROCESS_NO_TEXT.into()), Some("speech"));
    }
    let effective_reasoning = result
        .as_ref()
        .ok()
        .and_then(|completion| completion.effective_reasoning.clone());
    if result.is_err() && !live.has_emitted_text() {
        // Nothing was inserted yet, so the transcription is inserted as without streaming.
        return PostProcessTranscriptionOutcome::Failed {
            prompt_template: Some(prompt_template),
            metadata: routed_metadata(route, None),
        };
    }
    // The processor holds a blank answer back, so nothing was inserted yet.
    if is_blank_transcription(live.processor.raw_text()) {
        error!("LLM API response has no text; using the original transcription");
        return PostProcessTranscriptionOutcome::Failed {
            prompt_template: Some(prompt_template),
            metadata: routed_metadata(route, effective_reasoning),
        };
    }
    // A valid answer may become empty after replacements. It is still processed;
    // falling back here would insert the original dictation instead.
    live.complete();
    let mut metadata = routed_metadata(route, effective_reasoning);
    if result.is_err() {
        warn!("Keeping the part of the LLM answer that was already inserted");
        // History marks the kept partial answer as interrupted rather than complete.
        metadata.status = Some(crate::managers::history::PostProcessHistoryStatus::Interrupted);
    } else if result.as_ref().is_ok_and(|completion| completion.truncated) {
        // Still a successful answer; History only marks that it may be incomplete.
        metadata.status = Some(crate::managers::history::PostProcessHistoryStatus::Truncated);
    }
    PostProcessTranscriptionOutcome::Processed {
        text: live.processor.raw_text().to_string(),
        prompt_template,
        metadata,
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct LlmBenchmarkTiming {
    duration_ms: u64,
    first_token_ms: Option<u64>,
    stream_requested: bool,
    streamed: bool,
}

fn build_llm_post_process_benchmark_result(
    timestamp_ms: i64,
    provider_id: String,
    provider_label: String,
    model: String,
    timing: LlmBenchmarkTiming,
    system_prompt: String,
    user_message: String,
    response_text: String,
    error: Option<String>,
) -> LlmPostProcessBenchmarkResult {
    let duration_ms = timing.duration_ms;
    let input_chars = system_prompt.chars().count() + user_message.chars().count();
    let output_chars = response_text.chars().count();
    let chars_per_second = if duration_ms > 0 {
        (output_chars as f64 * 1000.0) / duration_ms as f64
    } else {
        0.0
    };
    let success = error.is_none();

    LlmPostProcessBenchmarkResult {
        timestamp_ms,
        provider_id,
        provider_label,
        model,
        duration_ms,
        first_token_ms: timing.first_token_ms,
        stream_requested: timing.stream_requested,
        streamed: timing.streamed,
        chars_per_second,
        input_chars,
        output_chars,
        success,
        system_prompt,
        user_message,
        response_text,
        error,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn run_llm_post_process_benchmark(
    app: AppHandle,
    system_prompt: String,
    user_message: String,
) -> Result<LlmPostProcessBenchmarkResult, String> {
    let settings = get_settings(&app);
    let timestamp_ms = chrono::Utc::now().timestamp_millis();
    let provider = match settings.active_post_process_provider().cloned() {
        Some(provider) => provider,
        None => {
            return Ok(build_llm_post_process_benchmark_result(
                timestamp_ms,
                String::new(),
                "No provider".to_string(),
                String::new(),
                LlmBenchmarkTiming::default(),
                system_prompt,
                user_message,
                String::new(),
                Some("No post-processing provider selected.".to_string()),
            ));
        }
    };

    let model = settings.post_process_models.get(&provider.id).cloned().unwrap_or_default();

    if model.trim().is_empty() {
        return Ok(build_llm_post_process_benchmark_result(
            timestamp_ms,
            provider.id,
            provider.label,
            model,
            LlmBenchmarkTiming::default(),
            system_prompt,
            user_message,
            String::new(),
            Some("The selected post-processing provider has no model configured.".to_string()),
        ));
    }

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let prompt = if system_prompt.trim().is_empty() {
            user_message.clone()
        } else {
            format!("{}\n\n{}", system_prompt, user_message)
        };
        let started = Instant::now();

        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let benchmark_response = {
            if !apple_intelligence::check_apple_intelligence_availability() {
                Err("Apple Intelligence is not currently available on this device.".to_string())
            } else {
                let token_limit = model.trim().parse::<i32>().unwrap_or(0);
                apple_intelligence::process_text(&prompt, token_limit)
            }
        };

        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let benchmark_response: Result<String, String> =
            Err("Apple Intelligence is not available on this platform.".to_string());

        let timing = LlmBenchmarkTiming {
            duration_ms: started.elapsed().as_millis() as u64,
            ..Default::default()
        };
        return Ok(match benchmark_response {
            Ok(response_text) => build_llm_post_process_benchmark_result(
                timestamp_ms,
                provider.id,
                provider.label,
                model,
                timing,
                system_prompt,
                user_message,
                response_text,
                None,
            ),
            Err(error) => build_llm_post_process_benchmark_result(
                timestamp_ms,
                provider.id,
                provider.label,
                model,
                timing,
                system_prompt,
                user_message,
                String::new(),
                Some(error),
            ),
        });
    }

    let reasoning_config = crate::llm_client::ReasoningConfig::from_user_toggle(
        settings.post_process_reasoning_enabled,
        settings.post_process_reasoning_budget,
    );

    let stream_requested = settings.post_process_benchmark_stream;
    let mut timing = LlmBenchmarkTiming {
        stream_requested,
        ..Default::default()
    };
    let started = Instant::now();
    let request = CompletionRequest {
        provider, model, system: Some(system_prompt.clone()), user: user_message.clone(),
        reasoning: reasoning_config, feature: LlmFeature::PostProcessing, recording: None,
        profile: None, stream: stream_requested, cancel: llm_dispatch::admit(&app),
    };
    let result = llm_dispatch::complete(&app, &settings, request, &mut llm_dispatch::Collect).await;
    let route = match &result { Ok(answer) => &answer.route, Err(error) => &error.route };
    let provider = route.provider.clone();
    let model = route.model.clone();
    let benchmark_response = result.map(|completion| {
        timing.first_token_ms = completion.first_token_at
            .map(|at| at.saturating_duration_since(started).as_millis() as u64);
        timing.streamed = completion.streamed;
        (completion.content, completion.truncated)
    }).map_err(|error| error.to_string());
    timing.duration_ms = started.elapsed().as_millis() as u64;

    Ok(match benchmark_response {
        Ok((content, truncated)) => {
            let error = if truncated {
                Some("Incomplete benchmark result. The LLM response was truncated.".to_string())
            } else if content.is_none() {
                Some("LLM response had no content.".to_string())
            } else {
                None
            };
            let response_text = content.unwrap_or_default();
            let response_text = if settings.zero_width_filter_enabled {
                response_text
                    .replace('\u{200B}', "")
                    .replace('\u{200C}', "")
                    .replace('\u{200D}', "")
                    .replace('\u{FEFF}', "")
            } else {
                response_text
            };
            build_llm_post_process_benchmark_result(
                timestamp_ms,
                provider.id,
                provider.label,
                model,
                timing,
                system_prompt,
                user_message,
                response_text,
                error,
            )
        }
        Err(error) => build_llm_post_process_benchmark_result(
            timestamp_ms,
            provider.id,
            provider.label,
            model,
            timing,
            system_prompt,
            user_message,
            String::new(),
            Some(error),
        ),
    })
}

/// Which LLM feature will most likely run once this recording ends, if its
/// connection is worth warming up. `None` when the opt-in setting is off, the
/// action never reaches an LLM, or the LLM step is not set up to run.
fn post_process_warmup_feature(
    settings: &AppSettings,
    binding_id: &str,
    profile: Option<&TranscriptionProfile>,
    force_post_process: bool,
) -> Option<LlmFeature> {
    if !settings.post_process_connection_warmup {
        return None;
    }
    processing_feature(settings, binding_id, profile, force_post_process)
}

fn processing_feature(
    settings: &AppSettings, binding_id: &str, profile: Option<&TranscriptionProfile>, force_post_process: bool,
) -> Option<LlmFeature> {
    if binding_id == "voice_command" {
        return None;
    }
    if binding_id == "ai_replace_selection" {
        let provider = settings.active_ai_replace_provider()?;
        return (!settings.ai_replace_model(&provider.id).trim().is_empty())
            .then_some(LlmFeature::AiReplace);
    }
    let sends_transcript_to_post_processing = is_transcribe_binding_id(binding_id)
        || binding_id == "send_to_extension"
        || binding_id == "send_to_extension_with_selection"
        || binding_id == crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID;
    if !sends_transcript_to_post_processing {
        return None;
    }
    let profile_id = profile.map(|p| p.id.as_str());
    let requested = post_process_requested_for_binding(settings, profile, Some(binding_id))
        || (force_post_process && post_process_allowed_for_binding(settings, profile, Some(binding_id)));
    (requested
        && post_process_provider_and_model_are_configured(settings, profile_id)
        && active_post_process_prompt(settings, profile_id)
            .is_some_and(|prompt| !prompt.trim().is_empty()))
    .then_some(LlmFeature::PostProcessing)
}

/// Opens the LLM connection in the background while the user speaks. Never
/// delays or fails the recording; a failed warm-up only leaves a debug log.
fn maybe_warm_post_process_connection(
    recording: u64,
    settings: &AppSettings,
    binding_id: &str,
    profile: Option<&TranscriptionProfile>,
    force_post_process: bool,
) {
    use crate::managers::subscription_cli::{catalog, pool};
    let feature = if binding_id == "voice_command" && settings.voice_command_llm_fallback {
        Some(LlmFeature::VoiceCommand)
    } else {
        processing_feature(settings, binding_id, profile, force_post_process)
    };
    if let Some(feature) = feature {
        let provider = match feature {
            LlmFeature::AiReplace => settings.active_ai_replace_provider(),
            LlmFeature::VoiceCommand => settings.active_voice_command_provider(),
            LlmFeature::PostProcessing => settings.active_post_process_provider(),
        };
        if let Some(provider) = provider.filter(|p| catalog::reserved(&p.id)) {
            let Some(kind) = catalog::kind(&provider.id) else { return };
            if !catalog::allowed(settings, kind) { return; }
            let model = match feature {
                LlmFeature::AiReplace => settings.ai_replace_model(&provider.id),
                LlmFeature::VoiceCommand => settings.voice_command_model(&provider.id),
                LlmFeature::PostProcessing => profile.and_then(|p| p.llm_model_override.clone())
                    .filter(|m| !m.trim().is_empty())
                    .or_else(|| settings.post_process_models.get(&provider.id).cloned()).unwrap_or_default(),
            };
            let Ok(model) = catalog::model_id(&model) else { return };
            let deferred = kind == crate::settings::CliKind::Claude || !matches!(feature, LlmFeature::PostProcessing);
            let spec = pool::SessionSpec::text(kind, model.into(), None, deferred);
            pool::begin(pool::text_key(recording), spec, pool::StartReason {
                owner: pool::Owner::PostProcess, trigger: pool::Trigger::Dictation,
                profile: profile.map(|p| p.id.clone()),
            });
            return;
        }
    }
    let Some(feature) = post_process_warmup_feature(settings, binding_id, profile, force_post_process)
    else {
        return;
    };
    let settings = settings.clone();
    tauri::async_runtime::spawn(async move {
        // Reading the key may hit secure storage, so keep it off the async workers.
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            let config = settings.llm_config_for(feature)?;
            let provider = settings.post_process_provider(&config.provider_id).cloned()?;
            if crate::managers::subscription_cli::catalog::reserved(&provider.id) { return None; }
            Some((provider, config.api_key))
        })
        .await;
        let Ok(Some((provider, api_key))) = resolved else {
            return;
        };
        match crate::llm_client::warm_post_process_connection(&provider, api_key).await {
            Ok(outcome) => debug!("LLM connection warm-up: {:?}", outcome),
            Err(err) => debug!("LLM connection warm-up failed: {}", err),
        }
    });
}

fn resolve_history_post_process_requested(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    post_process_requested_for_binding(settings, profile, None)
}

fn post_process_requested_for_binding(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    binding_id: Option<&str>,
) -> bool {
    let enabled = profile
        .map(|p| p.llm_post_process_enabled)
        .unwrap_or(settings.post_process_enabled);

    enabled && post_process_allowed_for_binding(settings, profile, binding_id)
}

/// Screenshot dictation and the extension actions never insert live text: they
/// deliver the whole transcript at the end, so the output route does not matter.
fn post_process_allowed_for_binding(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    binding_id: Option<&str>,
) -> bool {
    binding_id.is_some_and(|id| {
        id == "send_to_extension"
            || id == "send_to_extension_with_selection"
            || id == crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID
    }) || post_process_allowed_for_output_route(settings, profile)
}

/// Whether the LLM answer of this recording will be inserted while it streams,
/// including post-processing forced for it from the command line or remote control.
fn llm_live_insert_planned(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    native_stream_direct_output: bool,
    force_post_process: bool,
) -> bool {
    !should_use_live_streaming(settings)
        && !native_stream_direct_output
        && crate::llm_live_output::live_stream_insert_enabled(settings, profile)
        && (resolve_history_post_process_requested(settings, profile)
            || (force_post_process && post_process_allowed_for_output_route(settings, profile)))
}

/// Window protection starts with the recording. An answer forced only at stop, where the
/// window had to be protected, is inserted whole at completion instead of streaming unpinned.
fn llm_live_insert_is_protected(
    output: &crate::settings::ResolvedOutputSettings,
    protection_began: bool,
) -> bool {
    protection_began
        || !((cfg!(target_os = "windows") && output.check_active_window)
            || output.early_opening_key.state() != crate::early_open::EarlyKeyState::Idle)
}

/// Settings for the automatic LLM pass of a stopped recording. The Preview LLM button runs
/// its own pass over the whole Preview text right after, so its last chunk is not processed twice.
fn automatic_post_process_settings(
    mut snapshot: Arc<AppSettings>,
    profile_id: Option<&str>,
    stopped_by_preview_llm: bool,
) -> Arc<AppSettings> {
    if !stopped_by_preview_llm {
        return snapshot;
    }
    let settings = Arc::make_mut(&mut snapshot);
    settings.post_process_enabled = false;
    if let Some(profile) = profile_id
        .and_then(|id| settings.transcription_profiles.iter_mut().find(|p| p.id == id))
    {
        profile.llm_post_process_enabled = false;
    }
    snapshot
}

fn buffers_profile_output(settings: &AppSettings, profile: Option<&TranscriptionProfile>) -> bool {
    crate::settings::ResolvedOutputSettings::resolve(settings, profile.map(|p| p.id.as_str()))
        .buffers_external_output()
}

/// Whether a cloud live model buffers recognized text until recording stops
/// instead of inserting chunks live. Preview takes precedence when enabled,
/// and local models are deliberately excluded.
fn buffers_cloud_live_output_for_route(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    should_use_live_streaming(settings)
        && !should_route_output_to_preview(settings, profile)
        && crate::settings::ResolvedOutputSettings::resolve(
            settings,
            profile.map(|p| p.id.as_str()),
        )
        .buffers_cloud_live_output()
}

/// LLM post-processing is safe only while the complete transcription is still
/// reversible. Direct realtime output has already been inserted into the target
/// application chunk by chunk, so changing only the final/history text would
/// create two different results. Preview output remains reversible and may be
/// post-processed once at finalization. Soniox/Deepgram non-live routes are also
/// final-only and therefore allow post-processing.
///
/// Local preview auto-flush is intentionally not part of this decision: it is a
/// preview transport, not direct insertion into the target application.
fn post_process_allowed_for_output_route(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    if buffers_profile_output(settings, profile)
        || buffers_cloud_live_output_for_route(settings, profile)
    {
        return true;
    }
    let output_is_held_in_preview = should_route_output_to_preview(settings, profile);

    let inserts_realtime_text_directly = match settings.transcription_provider {
        // Native live output takes precedence over Preview in the recording path.
        TranscriptionProvider::Local => native_streaming_live_output_enabled(settings),
        TranscriptionProvider::RemoteSoniox => {
            settings.soniox_live_enabled
                && SonioxRealtimeManager::is_realtime_model(&settings.soniox_model)
                && !output_is_held_in_preview
        }
        TranscriptionProvider::RemoteDeepgram => {
            settings.deepgram_live_enabled
                && DeepgramRealtimeManager::is_realtime_model(&settings.deepgram_model)
                && !output_is_held_in_preview
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            (should_use_openai_realtime_whisper_live(settings)
                || should_use_gemini_realtime_live(settings)
                || should_use_reson8_realtime_live(settings)
                || should_use_elevenlabs_realtime_live(settings))
                && !output_is_held_in_preview
        }
    };

    !inserts_realtime_text_directly
}

fn resolve_forced_post_process_requested(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    post_process_allowed_for_output_route(settings, profile)
}

pub(crate) struct ProcessedTranscription {
    pub final_text: String,
    pub llm_post_processed: bool,
    pub post_processed_text: Option<String>,
    pub post_process_prompt: Option<String>,
    pub post_process_requested: bool,
    pub post_process_metadata: Option<crate::managers::history::PostProcessHistoryMetadata>,
}

pub(crate) fn reset_toggle_state(app: &AppHandle, binding_id: &str) {
    let toggle_state_manager = app.state::<ManagedToggleState>();
    let mut states = match toggle_state_manager.lock() {
        Ok(states) => states,
        Err(poisoned) => {
            warn!(
                "Toggle state lock poisoned while resetting shortcut '{}'; recovering",
                binding_id
            );
            poisoned.into_inner()
        }
    };

    if let Some(state) = states.active_toggles.get_mut(binding_id) {
        *state = false;
    }
    states.active_presses.remove(binding_id);
}

/// Drop guard that releases Processing state and toggle ownership on every exit
/// path of an async transcription task. Cleanup is generation-checked so a late
/// task cannot reset a newer recording/processing operation.
struct FinishGuard {
    app: AppHandle,
    binding_id: String,
    operation_id: u64,
    unload_local_model: bool,
    finished: bool,
}

impl FinishGuard {
    fn new(
        app: AppHandle,
        binding_id: String,
        operation_id: u64,
        unload_local_model: bool,
    ) -> Self {
        Self {
            app,
            binding_id,
            operation_id,
            unload_local_model,
            finished: false,
        }
    }

    fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        use crate::managers::subscription_cli::pool;
        pool::release_unclaimed(pool::text_key(self.operation_id));
        crate::managers::astra_stt::release_dictation_warmup(self.operation_id);

        debug!(
            "FinishGuard: finishing shortcut '{}' operation {}",
            self.binding_id, self.operation_id
        );
        // Preserve captured output settings until every previously queued
        // chunk/final paste has run, including when a synchronous wait timed out.
        let operation_id = self.operation_id;
        if let Err(error) = crate::output_dispatch::run(move || {
            crate::clipboard::end_dictation_output_session_if_matches(operation_id);
        }) {
            warn!("Failed to queue dictation output cleanup: {}", error);
            crate::clipboard::end_dictation_output_session_if_matches(operation_id);
        }
        let app = self.app.clone();
        let binding_id = self.binding_id.clone();
        let unload_local_model = self.unload_local_model;
        session_manager::run_processing_completion(
            &self.app, &self.binding_id, operation_id,
            Box::new(move || {
                if unload_local_model {
                    app.state::<Arc<TranscriptionManager>>()
                        .maybe_unload_immediately("transcription session");
                }
                if session_manager::exit_processing_if_matches(&app, operation_id) {
                    reset_toggle_state(&app, &binding_id);
                }
            }),
        );
    }

    fn is_current(&self) -> bool {
        session_manager::is_operation_current(&self.app, self.operation_id)
    }
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        self.finish();
        // Return the freed audio buffers to the OS (no-op off Linux/glibc).
        crate::memory::trim_freed_memory();
    }
}

fn emit_ai_replace_error(app: &AppHandle, message: impl Into<String>) {
    let message = message.into();
    error!("AI Replace error: {}", message);
    let _ = app.emit("ai-replace-error", message);
}

fn show_ai_replace_error_overlay(app: &AppHandle, message: impl Into<String>) {
    let message = message.into();
    emit_ai_replace_error(app, message.clone());
    let settings = get_settings(app);
    crate::plus_overlay_state::show_categorized_ai_replace_error_overlay(
        app,
        &message,
        settings.ai_replace_provider_id.is_none(),
    );
}

fn show_recording_start_error_overlay(app: &AppHandle, error: &StartRecordingError) {
    let category = if error.is_microphone_related() {
        crate::plus_overlay_state::OverlayErrorCategory::MicrophoneUnavailable
    } else {
        crate::plus_overlay_state::OverlayErrorCategory::Unknown
    };
    error!("Recording start error: {}", error);

    crate::plus_overlay_state::show_error_overlay_with_message(app, category, error.to_string());
}

#[derive(Clone, Debug, Serialize)]
struct RecordingErrorPayload {
    error_type: &'static str,
    detail: String,
}

fn maybe_restore_ai_replace_selection(
    app: &AppHandle,
    original_text: &str,
    enabled: bool,
    reason: &str,
) {
    if !enabled || original_text.is_empty() {
        return;
    }

    let ah = app.clone();
    let restore_text = original_text.to_string();
    let reason_owned = reason.to_string();
    if let Err(err) = crate::output_dispatch::run(move || {
        if let Err(paste_err) = utils::restore_ai_replace_selection(restore_text, ah.clone()) {
            error!(
                "Failed to restore original selection after {}: {}",
                reason_owned, paste_err
            );
        }
    }) {
        error!(
            "Failed to schedule original selection restore after {}: {}",
            reason, err
        );
    }
}

// ============================================================================
// Shared Recording Helpers - Reduces duplication across action implementations
// ============================================================================

/// Starts recording with proper audio feedback handling.
/// Handles both always-on and on-demand microphone modes.
/// Returns true if recording was successfully started.
///
/// This function creates a recording session that will be stored in managed state.
/// The session's Drop ensures cleanup (cancel shortcut, mute, overlay) happens exactly once.
///
/// IMPORTANT: We hold the session state lock throughout the entire operation to prevent
/// race conditions when the user rapidly presses the shortcut key.
fn start_recording_with_feedback(app: &AppHandle, binding_id: &str) -> bool {
    let settings = settings_for_binding(app, binding_id);
    start_recording_with_feedback_with_settings(app, binding_id, settings, None, true, false, None)
}

fn start_recording_with_feedback_with_settings(
    app: &AppHandle,
    binding_id: &str,
    settings: AppSettings,
    captured_active_app: Option<&ActiveAppContext>,
    allow_active_app_lookup: bool,
    force_post_process: bool,
    shared: Option<&crate::platform_shortcuts::SharedPress>,
) -> bool {
    if crate::live_output_buffer::recover_waiting_before_recording(app) {
        return false;
    }
    // Load model in the background if using local transcription
    let tm = app.state::<Arc<TranscriptionManager>>();
    if settings.transcription_provider == TranscriptionProvider::Local {
        let model_id = &settings.selected_model;
        let model_manager = app.state::<Arc<ModelManager>>();
        let model_info = model_manager.get_model_info(model_id);
        let selected_model_loaded = tm.get_current_model().as_deref() == Some(model_id.as_str())
            && tm.is_model_loaded();
        let error = if model_id.trim().is_empty() {
            Some("No local transcription model is selected.".to_string())
        } else if selected_model_loaded {
            None
        } else {
            match &model_info {
                None => Some(format!("Model not found: {model_id}")),
                // Catalog models can be downloaded on use after recording.
                Some(model) if model.url.is_some() => None,
                Some(_) => model_manager
                    .get_model_path(model_id)
                    .err()
                    .map(|e| e.to_string()),
            }
        };
        if let Some(error) = error {
            warn!("Not starting recording: {error}");
            if model_id.trim().is_empty() {
                crate::notices::raise(app, "model", None, "error", "No model selected",
                    Some("errors.noModelSelectedTitle"), Some(error.clone()), Some("models"));
            } else {
                // This failure bypasses the model loader, which normally records the notice.
                crate::notices::raise(app, "model", None, "error", "Model load failed",
                    Some("errors.modelLoadFailedTitle"), Some(error.clone()), Some("models"));
            }
            let _ = app.emit(
                "model-state-changed",
                crate::managers::transcription::ModelStateEvent {
                    event_type: "loading_failed".to_string(),
                    model_id: Some(model_id.clone()),
                    model_name: model_info.map(|model| model.name),
                    error: Some(error),
                },
            );
            return false;
        }
    }

    // Hold the lock for the entire operation to prevent race conditions
    let state = app.state::<ManagedSessionState>();
    let mut state_guard =
        session_manager::lock_session_state(&state, "start_recording_with_feedback");
    if session_manager::recording_start_is_blocked() || shared.is_some_and(|press| !press.admissible()) {
        debug!("Recording start deferred while startup or stop/cancel cleanup is active");
        return false;
    }

    // Check if we're already recording or processing
    // During processing, we block new recordings to prevent overlapping operations
    match &*state_guard {
        session_manager::SessionState::Idle => {}
        session_manager::SessionState::Recording {
            binding_id: active_binding_id,
            ..
        } => {
            warn!(
                "Shortcut '{}' ignored because Recording is active for '{}'",
                binding_id, active_binding_id
            );
            return false;
        }
        session_manager::SessionState::Processing {
            binding_id: active_binding_id,
            ..
        } => {
            warn!(
                "Shortcut '{}' ignored because Processing is active for '{}'",
                binding_id, active_binding_id
            );
            return false;
        }
    }

    if remote_recording_retry_is_in_flight(None) {
        warn!(
            "Shortcut '{}' ignored because a remote transcription retry is in progress",
            binding_id
        );
        return false;
    }

    // Only an idle start may replace the overlay with a download explanation.
    // A repeated Start must preserve the active operation and its Cancel button.
    if settings.transcription_provider == TranscriptionProvider::Local {
        let manager = app.state::<Arc<ModelManager>>();
        let model_id = &settings.selected_model;
        if let Some(model) = manager.get_model_info(model_id).filter(|model| {
            model.is_downloading && !model.is_downloaded
                && !(tm.get_current_model().as_deref() == Some(model_id.as_str()) && tm.is_model_loaded())
        }) {
            let _ = app.emit(
                "recording-blocked-model-downloading",
                serde_json::json!({ "model_id": model_id, "model_name": model.name }),
            );
            // The error notice refreshes the tray, which locks the session itself.
            drop(state_guard);
            crate::plus_overlay_state::show_error_overlay(app, crate::plus_overlay_state::OverlayErrorCategory::ModelDownloading);
            return false;
        }

        // Check the effective language plan before claiming a session or opening audio.
        let profile = resolve_profile_for_binding(&settings, binding_id);
        let language = profile.map(|profile| profile.language.as_str()).unwrap_or(&settings.selected_language);
        if let (Some(model), Some(detector)) = (
            manager.get_model_info(&settings.selected_model), crate::catalog::LANGUAGE_DETECTOR.as_ref(),
        ) {
            if language == "auto" && !settings.spoken_languages.is_empty()
                && crate::language_detection::engine_accepts_language(&model.engine_type)
                && !should_use_native_local_streaming(app, &settings, profile, binding_id)
            {
                let languages = crate::language_detection::policy::ModelLanguages {
                    languages: &model.supported_languages,
                    detects: model.supports_language_detection,
                    streaming: false,
                };
                let plan = crate::language_detection::policy::plan(
                    language, &settings.spoken_languages, &languages,
                    settings.language_detection, &detector.labels,
                );
                if plan.detects() && manager.language_detector_path().is_none() {
                    let downloading = manager.language_detector_download_progress().is_some();
                    let _ = app.emit("recording-blocked-language-detector", serde_json::json!({ "downloading": downloading }));
                    drop(state_guard);
                    crate::plus_overlay_state::show_error_overlay(app, if downloading {
                        crate::plus_overlay_state::OverlayErrorCategory::LanguageDetectorDownloading
                    } else {
                        crate::plus_overlay_state::OverlayErrorCategory::LanguageDetectorMissing
                    });
                    return false;
                }
            }
        }
    }

    // Declare before the local session so it is released after that session's
    // cleanup, including when Cancel removes the managed session during I/O.
    let Some(_startup_guard) = session_manager::try_begin_recording_startup() else {
        return false;
    };

    if settings.transcription_provider == TranscriptionProvider::Local {
        let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());
        tm.initiate_model_load_for(&settings.selected_model);
        std::thread::spawn(move || {
            if let Err(e) = rm.preload_audio_recorder() {
                debug!("Audio recorder pre-load failed: {}", e);
            }
        });
    }

    // Install the CLI override only after this attempt owns recording startup.
    // Repeated Start and competing hotkeys must not change an active session.
    if force_post_process {
        force_post_process_for_next_transcription(binding_id);
    }

    // Claim the Recording state before any I/O so concurrent starts see it.
    // This session owns cleanup of the cancel shortcut and any applied mute.
    let session = Arc::new(session_manager::RecordingSession::new_with_resources(
        app, true, // cancel shortcut will be registered
        true, // mute may be applied (session tracks this for cleanup)
    ));

    // Capture the effective profile ID at recording start time.
    // This ensures transcription uses the profile that was active when recording started,
    // even if the user switches profiles mid-recording.
    let captured_profile_id = if (binding_id == "transcribe"
        || binding_id == NOTE_RECORD_BINDING_ID
        || binding_id == crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID)
        && settings.active_profile_id != "default"
    {
        // Main transcribe or note shortcut with an active profile - capture that profile ID
        Some(settings.active_profile_id.clone())
    } else if binding_id.starts_with("transcribe_profile_") {
            // Profile-specific shortcut - extract and capture the profile ID
            binding_id
                .strip_prefix("transcribe_")
                .map(|s| s.to_string())
        } else {
            // No profile to capture (ai_replace, send_to_extension, etc.)
            None
        };

    debug!(
        "start_recording_with_feedback: captured_profile_id={:?} for binding={}",
        captured_profile_id, binding_id
    );

    let captured_profile = captured_profile_id
        .as_ref()
        .and_then(|profile_id| settings.transcription_profile(profile_id));
    let cloud_live_buffered = buffers_cloud_live_output_for_route(&settings, captured_profile);
    let should_latch_decapitalize_for_standard_output = is_transcribe_binding_id(binding_id)
        && settings.text_replacement_decapitalize_after_edit_key_enabled
        && (!should_use_live_streaming(&settings) || cloud_live_buffered)
        && !native_streaming_live_output_enabled(&settings);
    let use_native_local_streaming =
        should_use_native_local_streaming(app, &settings, captured_profile, binding_id);
    let native_stream_direct_output =
        use_native_local_streaming && native_streaming_live_output_enabled(&settings);
    let native_stream_language = captured_profile
        .map(|profile| profile.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    let native_stream_translate = captured_profile
        .map(|profile| profile.translate_to_english)
        .unwrap_or(settings.translate_to_english);

    // Reuse the foreground snapshot captured on initial key-down. Other
    // recording actions retain the legacy lazy title-only fallback.
    capture_recording_app_context(
        app,
        binding_id,
        &settings,
        captured_profile_id.as_deref(),
        captured_active_app,
        allow_active_app_lookup,
    );

    let operation_id = session_manager::next_operation_id();
    let output_settings = if is_transcribe_binding_id(binding_id)
        && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
    {
        let preview_output = crate::managers::preview_output_mode::is_active_for_binding(binding_id)
            .then(crate::managers::preview_output_mode::output_settings).flatten();
        let mut output = preview_output.unwrap_or_else(|| crate::settings::ResolvedOutputSettings::resolve(
            &settings, captured_profile_id.as_deref(),
        ));
        // A preview snapshot may predate this recording's whitespace setting.
        output.trailing_whitespace_mode = settings.output_whitespace_trailing_mode;
        output.active_cloud_live_buffering = should_use_live_streaming(&settings)
            && !should_route_output_to_preview_for_captured_profile(
                &settings,
                captured_profile_id.as_ref(),
            )
            && output.buffer_live_output_until_stop
            && output.paste_method != crate::settings::PasteMethod::None;
        Some(output)
    } else {
        None
    };
    // Opening key pressed at recording start: only for output that really goes to the
    // target window while recording. Preview-held output presses its key at insertion.
    let early_open_armed = output_settings.as_ref().filter(|output| output.opens_at_start()
        && !crate::managers::preview_output_mode::is_active_for_binding(binding_id)
        && (native_stream_direct_output
            || !should_route_output_to_preview_for_captured_profile(&settings, captured_profile_id.as_ref()))
    ).map(|output| {
        let start_window = output.check_active_window
            .then(crate::clipboard::output_foreground_window).flatten();
        crate::early_open::arm(app, operation_id, &output.early_opening_key, crate::early_open::EarlyKeyConfig {
            key: output.recording_start_key.clone(),
            cancel_key: output.cancel_key_after_early_open.clone(),
            check_window: output.check_active_window,
            start_window,
        });
    }).is_some();
    // A streamed LLM answer is inserted while it arrives, so it gets the same window protection.
    let llm_live_insert_planned = llm_live_insert_planned(
        &settings,
        captured_profile,
        native_stream_direct_output,
        force_post_process_requested(binding_id),
    );
    let protected_live_output = output_settings.as_ref().filter(|output|
        ((cfg!(target_os = "windows") && output.check_active_window) || early_open_armed)
            && output.paste_method != crate::settings::PasteMethod::None
            && !output.buffers_live_session_output()
            && (should_use_live_streaming(&settings) || native_stream_direct_output || llm_live_insert_planned)
            && (!should_route_output_to_preview_for_captured_profile(&settings, captured_profile_id.as_ref())
                || (early_open_armed && native_stream_direct_output))
    ).cloned();
    if let Some(output) = protected_live_output {
        let target = crate::live_output_buffer::foreground_target();
        crate::live_output_buffer::begin(operation_id, binding_id, captured_profile_id.clone(), output, target);
    }
    crate::notices::begin(app, "dictation", operation_id);
    // Read the target field before an overlay or window of ours can take focus.
    if output_settings.is_some() {
        crate::smart_spacing::begin_for_operation(app, operation_id);
        let language = if native_stream_translate { "en".to_string() } else { native_stream_language.clone() };
        crate::clipboard::begin_dictation_spacing(operation_id, language);
    }
    crate::clipboard::begin_dictation_output_session(operation_id, output_settings);
    // Rendered once: the warm session and the transcription must get the same text.
    let mut captured_settings = settings.clone();
    captured_settings.recording_llm_stt_prompt = crate::settings::uses_llm_stt(&settings)
        .then(|| {
            crate::settings::resolve_llm_stt_prompt(
                &settings,
                captured_profile,
                None,
                &peek_recording_app_context(binding_id),
            )
        });
    *state_guard = session_manager::SessionState::Recording {
        session: Arc::clone(&session),
        binding_id: binding_id.to_string(),
        operation_id,
        started_at: Instant::now(),
        captured_profile_id,
        captured_settings,
    };

    // Now release the lock before doing I/O operations
    drop(state_guard);
    crate::recording_model_loading::begin_recording(app, operation_id, &settings);

    let rm = app.state::<Arc<AudioRecordingManager>>();
    let operation_stamp = OperationStamp {
        operation_id,
        audio_cancel_generation: rm.cancel_generation(),
    };
    // Notes capture audio strictly locally and only transcribe on explicit Stop,
    // so cancelling a note recording never sends audio to any remote provider.
    let use_live_streaming =
        should_use_live_streaming(&settings) && binding_id != NOTE_RECORD_BINDING_ID;
    crate::spoken_end_word::arm(
        app,
        &settings,
        binding_id,
        operation_id,
        use_live_streaming || use_native_local_streaming,
    );
    let mut gemini_stream_callback: Option<crate::audio_toolkit::StreamFrameCallback> = None;
    if use_live_streaming {
        match settings.transcription_provider {
            TranscriptionProvider::RemoteSoniox => {
                let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
                soniox_live_manager.cancel();
                rm.set_history_stream_frame_callback(Arc::new(move |frame| {
                    soniox_live_manager.push_audio_frame(frame);
                }));
            }
            TranscriptionProvider::RemoteDeepgram => {
                let deepgram_live_manager =
                    Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
                deepgram_live_manager.cancel();
                rm.set_history_stream_frame_callback(Arc::new(move |frame| {
                    deepgram_live_manager.push_audio_frame(frame);
                }));
            }
            TranscriptionProvider::RemoteOpenAiCompatible
                if should_use_openai_realtime_whisper_live(&settings) =>
            {
                let openai_realtime_whisper_manager =
                    Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
                openai_realtime_whisper_manager.cancel();
                rm.set_history_stream_frame_callback(Arc::new(move |frame| {
                    openai_realtime_whisper_manager.push_audio_frame(frame);
                }));
            }
            TranscriptionProvider::RemoteOpenAiCompatible
                if should_use_gemini_realtime_live(&settings) =>
            {
                let gemini_realtime_manager =
                    Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
                gemini_realtime_manager.prepare_session(Some(operation_id));
                gemini_stream_callback = Some(rm.capture_stream_audio_for_history(Arc::new(move |frame| {
                    gemini_realtime_manager.push_audio_frame_for_operation(Some(operation_id), frame);
                })));
            }
            TranscriptionProvider::RemoteOpenAiCompatible
                if should_use_reson8_realtime_live(&settings) =>
            {
                let reson8_realtime_manager =
                    Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
                reson8_realtime_manager.prepare_session(Some(operation_id));
                gemini_stream_callback = Some(rm.capture_stream_audio_for_history(Arc::new(move |frame| {
                    reson8_realtime_manager.push_audio_frame_for_operation(Some(operation_id), frame);
                })));
            }
            TranscriptionProvider::RemoteOpenAiCompatible
                if should_use_elevenlabs_realtime_live(&settings) =>
            {
                let elevenlabs_realtime_manager =
                    Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
                elevenlabs_realtime_manager.prepare_session(Some(operation_id));
                gemini_stream_callback = Some(rm.capture_stream_audio_for_history(Arc::new(move |frame| {
                    elevenlabs_realtime_manager.push_audio_frame_for_operation(Some(operation_id), frame);
                })));
            }
            _ => {}
        }
    }
    if use_native_local_streaming {
        tm.cancel_stream();
        let on_committed_text = native_stream_direct_output.then(|| {
            let app_handle = app.clone();
            Arc::new(move |chunk: String| {
                let chunk =
                    crate::spoken_end_word::push_native(operation_stamp.operation_id, chunk);
                if chunk.is_empty() {
                    return;
                }
                let app_for_paste = app_handle.clone();
                if let Err(error) = crate::output_dispatch::run(move || {
                    if operation_stamp.was_cancelled(&app_for_paste) {
                        debug!(
                            "Skipping queued native streaming chunk for cancelled operation {}",
                            operation_stamp.operation_id
                        );
                        return;
                    }
                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(
                        chunk, app_for_paste, operation_stamp.operation_id,
                    ) {
                        warn!("Failed to insert native streaming chunk: {}", error);
                    }
                }) {
                    warn!("Failed to queue native streaming chunk insert: {}", error);
                }
            }) as crate::managers::transcription::NativeStreamCommittedCallback
        });
        tm.start_stream(
            native_stream_language,
            native_stream_translate,
            on_committed_text,
            Some(settings.chinese_script),
            settings.spoken_languages.clone(),
            settings.language_detection,
        );
        let stream_router = tm.stream_router();
        rm.set_stream_frame_callback(Arc::new(move |frame| {
            stream_router.feed(&frame);
        }));
    }
    let is_always_on = settings.always_on_microphone;
    debug!("Microphone mode - always_on: {}", is_always_on);

    // Show the waiting state before opening/arming the capture stream. The
    // overlay switches to reactive levels only after the first real sample.
    // Taps and queued holds can start without a preroll token.
    let shared_profile = (settings.shared_shortcut_show_profile
        && crate::shortcut::is_shared_profile_binding(&settings, binding_id))
        .then(|| resolve_profile_name(resolve_profile_for_binding(&settings, binding_id)));
    show_recording_overlay(
        app,
        shared_profile,
        operation_id,
        captured_active_app,
        allow_active_app_lookup,
    );

    let mut recording_error: Option<StartRecordingError> = None;
    let mut recording_started_at: Option<Instant> = None;
    let recording_start_time = Instant::now();
    let live_upload = (is_transcribe_binding_id(binding_id)
        && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
        && !use_live_streaming)
        .then(|| {
            crate::managers::astra_stt::live_upload::begin(
                app,
                operation_id,
                &settings,
                session_manager::recording_llm_stt_prompt(app, operation_id),
            )
        })
        .flatten();
    match rm.try_start_recording_detailed(
        binding_id,
        operation_id,
        gemini_stream_callback,
        shared,
        crate::managers::stt_audio::live_bitrate_kbps(&settings),
        live_upload,
    ) {
        Ok(readiness) => {
            recording_started_at = Some(Instant::now());
            let generation = readiness.generation();
            // Only microphone capture benefits from silencing playback. Loopback
            // deliberately records system output and keeps its existing behavior.
            let mute_immediately = settings.mute_while_recording
                && settings.mute_immediately
                && readiness.is_microphone();
            if mute_immediately {
                rm.apply_mute_for_generation(generation);
            }
            rm.apply_media_pause();
            debug!(
                "Recording request accepted in {:?}; waiting for first audio samples",
                recording_start_time.elapsed()
            );

            let app_clone = app.clone();
            let rm_clone = Arc::clone(&rm);
            std::thread::spawn(move || {
                if !readiness.wait() {
                    debug!("Audio readiness wait ended without receiving samples");
                    return;
                }
                if !rm_clone.is_recording_readiness_current(generation) {
                    debug!("Audio became ready for an inactive recording");
                    return;
                }

                debug!("Audio capture is receiving samples; recording is ready");
                utils::emit_recording_ready(&app_clone, generation, operation_id);

                if !mute_immediately && rm_clone.is_recording_readiness_current(generation) {
                    play_feedback_sound_blocking(&app_clone, SoundType::Start);
                }
                if rm_clone.is_recording_readiness_current(generation) {
                    rm_clone.apply_mute_for_generation(generation);
                }
            });
        }
        Err(err) => {
            debug!("Failed to start recording: {}", err);
            recording_error = Some(err);
        }
    }

    let recording_started = recording_error.is_none();

    if recording_started {
        #[cfg(target_os = "windows")]
        MICROPHONE_PERMISSION_WARNING_SHOWN.store(false, Ordering::Relaxed);

        let mut session_still_recording = false;
        let mut tray_ticket = None;
        if let Some(started_at) = recording_started_at {
            let state = app.state::<ManagedSessionState>();
            let mut state_guard = session_manager::lock_session_state(
                &state,
                "start_recording_with_feedback confirm started_at",
            );
            if let session_manager::SessionState::Recording {
                binding_id: active_binding_id,
                operation_id: active_operation_id,
                started_at: active_started_at,
                ..
            } = &mut *state_guard
            {
                if active_binding_id.as_str() == binding_id && *active_operation_id == operation_id {
                    *active_started_at = started_at;
                    session_still_recording = true;
                    // Claim the Recording tray state while the session lock
                    // still proves the session is ours. A stop that lands
                    // right after we release the lock is then ordered after
                    // this claim and cannot be overwritten by a stale
                    // Recording icon (or a blink loop nobody would stop).
                    tray_ticket = claim_tray_state(app, TrayIconState::Recording, &settings);
                }
            }
        }

        if !session_still_recording {
            debug!(
                "Recording for '{}' started after session state changed; cancelling stale recorder",
                binding_id
            );
            rm.cancel_recording();
            if use_live_streaming || use_native_local_streaming {
                rm.clear_stream_frame_callback();
                app.state::<Arc<SonioxRealtimeManager>>().cancel();
                app.state::<Arc<DeepgramRealtimeManager>>().cancel();
                app.state::<Arc<OpenAiRealtimeWhisperManager>>().cancel();
                app.state::<Arc<GeminiRealtimeManager>>().cancel_if_matches(Some(operation_id));
                app.state::<Arc<Reson8RealtimeManager>>().cancel_if_matches(Some(operation_id));
                app.state::<Arc<ElevenLabsRealtimeManager>>().cancel_if_matches(Some(operation_id));
                if use_native_local_streaming {
                    tm.cancel_stream();
                }
            }
            let _ = take_recording_app_context(binding_id);
            utils::hide_recording_overlay(app);
            crate::early_open::finish_operation(operation_id);
            if force_post_process {
                let _ = take_force_post_process_for_binding(binding_id);
            }
            return false;
        }

        if should_latch_decapitalize_for_standard_output {
            crate::text_replacement_decapitalize::promote_pending_realtime_trigger_to_standard_output();
        }

        // Register cancel shortcut now that recording is confirmed
        session.register_cancel_shortcut();
        maybe_warm_post_process_connection(
            operation_id,
            &settings,
            binding_id,
            captured_profile,
            force_post_process || force_post_process_requested(binding_id),
        );
        crate::recording_auto_stop::start_auto_stop_timer(app, binding_id, operation_id);
        crate::recording_silence_auto_stop::start_silence_auto_stop(app, binding_id, operation_id);
        if early_open_armed {
            // Presses the opening key once the hotkey modifiers are released; stops
            // waiting as soon as this recording is cancelled or over.
            let app_for_worker = app.clone();
            crate::early_open::spawn_press_worker(operation_id, move || {
                operation_stamp.is_current(&app_for_worker) && !operation_stamp.was_cancelled(&app_for_worker)
            });
        }
        if let Some(ticket) = tray_ticket {
            commit_tray_sync(app, ticket);
        }
    } else {
        // Drop captured app context for failed recordings.
        let _ = take_recording_app_context(binding_id);

        if use_live_streaming || use_native_local_streaming {
            rm.clear_stream_frame_callback();
            app.state::<Arc<SonioxRealtimeManager>>().cancel();
            app.state::<Arc<DeepgramRealtimeManager>>().cancel();
            app.state::<Arc<OpenAiRealtimeWhisperManager>>().cancel();
            app.state::<Arc<GeminiRealtimeManager>>().cancel_if_matches(Some(operation_id));
            app.state::<Arc<Reson8RealtimeManager>>().cancel_if_matches(Some(operation_id));
            app.state::<Arc<ElevenLabsRealtimeManager>>().cancel_if_matches(Some(operation_id));
            if use_native_local_streaming {
                tm.cancel_stream();
            }
        }

        // Recording failed - clean up
        // Take the session back and let it drop (which will clean up)
        let state = app.state::<ManagedSessionState>();
        let mut state_guard =
            session_manager::lock_session_state(&state, "start_recording_with_feedback cleanup");
        if matches!(&*state_guard, session_manager::SessionState::Recording {
            operation_id: active_operation_id, ..
        } if *active_operation_id == operation_id) {
            *state_guard = session_manager::SessionState::Idle;
        }
        drop(state_guard);
        // Clean up now: dropping an unfinished session would hide the error shown below.
        session.finish();
        crate::clipboard::end_dictation_output_session_if_matches(operation_id);

        if matches!(recording_error, Some(StartRecordingError::Cancelled)) {
            utils::hide_recording_overlay(app);
        } else if let Some(err) = recording_error.as_ref() {
            show_recording_start_error_overlay(app, err);
            let detail = err.to_string();
            let error_type = if is_microphone_access_denied(&detail) {
                "microphone_permission_denied"
            } else if is_no_input_device_error(&detail) {
                "no_input_device"
            } else {
                "unknown"
            };
            let payload = RecordingErrorPayload { error_type, detail };
            #[cfg(target_os = "windows")]
            let open_main_window = error_type == "microphone_permission_denied"
                && crate::commands::audio::get_windows_microphone_permission_status()
                    .overall_access
                    == crate::commands::audio::PermissionAccess::Denied
                && !MICROPHONE_PERMISSION_WARNING_SHOWN.swap(true, Ordering::Relaxed);
            #[cfg(not(target_os = "windows"))]
            let open_main_window = false;
            if open_main_window {
                let _ = crate::webview_on_demand::request_ui(app, "recording-error", payload);
            } else {
                let _ = app.emit("recording-error", payload);
            }
        } else {
            crate::plus_overlay_state::show_mic_error_overlay(app);
        }
    }

    if !recording_started && force_post_process {
        let _ = take_force_post_process_for_binding(binding_id);
    }
    recording_started
}

// ============================================================================

/// Result of a transcription operation
pub enum TranscriptionOutcome {
    /// Transcription succeeded with the given text
    Success(String, Option<crate::language_detection::LanguageDecision>),
    /// Operation was cancelled (Remote STT only)
    Cancelled,
    /// Error occurred - for Remote STT, error is already shown in overlay
    Error {
        /// Kept for debugging and future logging; currently only shown_in_overlay is checked
        #[allow(dead_code)]
        message: String,
        shown_in_overlay: bool,
    },
}

struct StoppedTranscribeRecording {
    samples: Vec<f32>,
    recovered_flush_samples: usize,
    pre_saved_file_name: Option<String>,
    post_process_requested: bool,
    quick_tap_skipped: bool,
}

/// Dictated audio written to the recordings folder before it was transcribed.
struct SavedSpeech {
    file_name: String,
    /// Long and loud enough to keep when the dictation is cancelled.
    meaningful: bool,
}

/// Detailed result for transcription fetch + cleanup decisions.
/// Used when callers need to decide whether UI cleanup is still required.
enum TranscriptionFetchOutcome {
    Success((String, Vec<f32>)),
    Cancelled,
    ErrorOverlayShown,
    ErrorNoOverlay,
}

/// Performs transcription using either local or remote STT based on settings.
///
/// This helper consolidates the common transcription logic used across multiple actions:
/// - Provider selection (local vs remote)
/// - Custom word correction (for remote)
/// - Cancellation tracking (for remote)
/// - Error display in overlay (for remote)
///
/// Returns a TranscriptionOutcome indicating success, cancellation, or error.
/// Performs transcription with optional profile overrides.
///
/// The captured_profile_id parameter is the profile that was active when recording started.
/// This ensures transcription uses the correct profile even if the user switches profiles
/// mid-recording. If None, no profile is used (global settings apply).
// Keep the provider state machine out of callers, including retry and live preview.
pub(crate) async fn perform_transcription_for_profile(
    app: &AppHandle,
    samples: Vec<f32>,
    binding_id: Option<&str>,
    captured_profile_id: Option<String>,
    settings: &AppSettings,
) -> TranscriptionOutcome {
    Box::pin(perform_transcription_for_profile_with_retry_action(
        app,
        samples,
        binding_id,
        captured_profile_id,
        settings,
        false,
        true,
        None,
        None,
    ))
    .await
}

/// Like `perform_transcription_for_profile`, but remote errors are only returned, never
/// shown in the global overlay. Used by Benchmark, which reports errors per result.
pub(crate) async fn perform_transcription_for_profile_without_overlay(
    app: &AppHandle,
    samples: Vec<f32>,
    captured_profile_id: Option<String>,
    settings: &AppSettings,
) -> TranscriptionOutcome {
    Box::pin(perform_transcription_for_profile_with_retry_action(
        app,
        samples,
        None,
        captured_profile_id,
        settings,
        false,
        false,
        None,
        None,
    ))
    .await
}

async fn perform_transcription_for_profile_with_retry_action(
    app: &AppHandle,
    samples: Vec<f32>,
    binding_id: Option<&str>,
    captured_profile_id: Option<String>,
    settings: &AppSettings,
    include_retry_action: bool,
    show_remote_error: bool,
    audio_cancel_generation: Option<u64>,
    note_cancel: Option<&tokio_util::sync::CancellationToken>,
) -> TranscriptionOutcome {
    // Check after allocating each remote ID. Cancellation before allocation
    // cannot be seen by the provider's own operation counter.
    let note_cancelled = || note_cancel.is_some_and(|token| token.is_cancelled());
    // Use the captured profile ID from recording start, not the current active_profile_id.
    // This ensures that if the user switches profiles mid-recording, we still use
    // the profile that was active when recording started.
    let profile = if let Some(profile_id) = &captured_profile_id {
        settings.transcription_profile(profile_id)
    } else {
        None
    };

    debug!(
        "perform_transcription_for_profile: binding_id={:?}, captured_profile_id={:?}, resolved_profile={:?}",
        binding_id,
        captured_profile_id,
        profile.as_ref().map(|p| &p.name)
    );

    let preview_output_only_enabled = should_route_output_to_preview(settings, profile);

    if settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible {
        let translate_to_english =
            resolve_effective_translate_to_english(settings, profile);

        // Determine language: use profile setting if available, otherwise global setting
        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        // Log the request details
        if let Some(p) = &profile {
            log::info!(
                "Transcription using Remote STT with profile '{}' (lang={}, translate={}): base_url={}, model={}",
                p.name,
                language,
                translate_to_english,
                settings.remote_stt.base_url,
                settings.remote_stt.model_id
            );
        } else {
            log::info!(
                "Transcription using Remote STT: base_url={}, model={}, lang={}, translate={}",
                settings.remote_stt.base_url,
                settings.remote_stt.model_id,
                language,
                translate_to_english
            );
        }
        let remote_manager = app.state::<Arc<RemoteSttManager>>();
        let operation_id = remote_manager.start_operation();
        if note_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }

        // A recording carries the LLM STT prompt its warm session was prepared with.
        let prompt = settings
            .recording_llm_stt_prompt
            .clone()
            .filter(|_| crate::settings::uses_llm_stt(settings))
            .or_else(|| crate::settings::resolve_remote_stt_prompt(settings, profile));
        let gemini_config = if GeminiRealtimeManager::is_realtime_model(&settings.remote_stt.model_id)
            || crate::settings::is_gemini_llm_remote_stt(&settings.remote_stt)
        {
            None
        } else if matches!(
            settings.remote_stt.provider_preset.as_str(),
            crate::url_security::REMOTE_STT_PRESET_GOOGLE
                | crate::url_security::REMOTE_STT_PRESET_VERCEL
        ) {
            let os_locale = crate::input_source::get_language_from_input_source();
            match crate::gemini_config::resolve_effective_config(
                settings,
                profile,
                crate::gemini_config::GeminiWorkflow::Dictation,
                os_locale.as_deref(),
            ) {
                Ok(config) => Some(config),
                Err(error) => {
                    return TranscriptionOutcome::Error {
                        message: error,
                        shown_in_overlay: false,
                    }
                }
            }
        } else {
            None
        };

        let result = remote_manager
            .transcribe_with_operation(
                operation_id,
                &settings.remote_stt,
                &samples,
                prompt,
                Some(language.clone()),
                translate_to_english,
                gemini_config,
            )
            .await
            .map(|text| {
                apply_transcription_output_filters(
                    settings,
                    profile,
                    text,
                    crate::audio_toolkit::OutputLanguageEvidence::from_requested_language(
                        Some(language.as_str()),
                        translate_to_english,
                    ),
                )
            });

        // Check if operation was cancelled while we were waiting
        if remote_manager.is_cancelled(operation_id) {
            debug!(
                "Transcription operation {} was cancelled, discarding result",
                operation_id
            );
            return TranscriptionOutcome::Cancelled;
        }

        match result {
            Ok(text) => TranscriptionOutcome::Success(text, None),
            Err(err) => {
                let err_str = format!("{}", err);
                if show_remote_error {
                    handle_remote_transcription_error(app, &err_str, include_retry_action);
                }
                TranscriptionOutcome::Error {
                    message: err_str,
                    shown_in_overlay: show_remote_error,
                }
            }
        }
    } else if settings.transcription_provider == TranscriptionProvider::RemoteSoniox {
        // Determine language: use profile setting if available, otherwise global setting
        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        let api_key = crate::secure_keys::get_soniox_api_key();

        if let Some(p) = &profile {
            log::info!(
                "Transcription using Soniox with profile '{}' (lang={}): model={}",
                p.name,
                language,
                settings.soniox_model
            );
        } else {
            log::info!(
                "Transcription using Soniox: model={}, lang={}",
                settings.soniox_model,
                language
            );
        }

        let soniox_manager = app.state::<Arc<SonioxSttManager>>();
        let operation_id = soniox_manager.start_operation();
        if note_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }
        let is_soniox_realtime_model =
            SonioxRealtimeManager::is_realtime_model(&settings.soniox_model);
        let soniox_context = crate::settings::resolve_soniox_context(profile, &settings);
        let soniox_language_hints_strict = profile
            .and_then(|p| p.soniox_language_hints_strict)
            .unwrap_or(settings.soniox_language_hints_strict);
        let soniox_timeout_seconds =
            effective_soniox_timeout_seconds(settings.soniox_timeout_seconds, samples.len());
        let optimized_delivery_enabled = binding_id
            .map(|id| should_use_soniox_optimized_delivery(&settings, id, profile.map(|p| &p.id)))
            .unwrap_or(false);
        let should_stream_insert = !preview_output_only_enabled
            && settings.soniox_live_enabled
            && is_soniox_realtime_model
            && binding_id
                .map(|id| id == "transcribe" || id.starts_with("transcribe_profile_"))
                .unwrap_or(false);

        let mut soniox_output_language = crate::audio_toolkit::OutputLanguageEvidence::Multilingual;
        let result = if should_stream_insert {
            let app_handle = app.clone();
            let stream_processor =
                Arc::new(Mutex::new(StreamChunkProcessor::from_settings(&settings)));
            let stream_processor_for_callback = Arc::clone(&stream_processor);
            let soniox_manager_for_callback = Arc::clone(&soniox_manager);
            let streamed_result = soniox_manager
                .transcribe_with_streaming_callback(
                    Some(operation_id),
                    &api_key,
                    &settings.soniox_model,
                    settings.soniox_timeout_seconds,
                    &samples,
                    Some(language.as_str()),
                    soniox_context.clone(),
                    soniox_language_hints_strict,
                    move |chunk| {
                        if chunk.is_empty() {
                            return Ok(());
                        }
                        let delta = match stream_processor_for_callback.lock() {
                            Ok(mut processor) => processor.push_chunk(chunk),
                            Err(_) => {
                                return Err(anyhow::anyhow!(
                                    "Failed to lock Soniox stream processor"
                                ));
                            }
                        };
                        if delta.is_empty() {
                            return Ok(());
                        }
                        let ah_for_closure = app_handle.clone();
                        let soniox_manager_for_closure =
                            Arc::clone(&soniox_manager_for_callback);
                        crate::output_dispatch::run(move || {
                                if soniox_manager_for_closure.is_cancelled(operation_id) {
                                    debug!(
                                        "Skipping queued Soniox streaming insert for cancelled operation {}",
                                        operation_id
                                    );
                                    return;
                                }
                                let _ = crate::clipboard::paste_stream_chunk(
                                    delta,
                                    ah_for_closure.clone(),
                                );
                            })
                            .map_err(|e| {
                                anyhow::anyhow!("Failed to queue stream chunk paste: {}", e)
                            })
                    },
                )
                .await;

            match streamed_result {
                Ok(text) => match stream_processor.lock() {
                    Ok(mut processor) => {
                        let tail_delta = processor.flush();
                        drop(processor);

                        if tail_delta.is_empty() {
                            Ok(text)
                        } else {
                            let ah_for_closure = app.clone();
                            let soniox_manager_for_closure = Arc::clone(&soniox_manager);
                            match crate::output_dispatch::run(move || {
                                if soniox_manager_for_closure.is_cancelled(operation_id) {
                                    debug!(
                                        "Skipping queued Soniox stream tail for cancelled operation {}",
                                        operation_id
                                    );
                                    return;
                                }
                                let _ = crate::clipboard::paste_stream_chunk(
                                    tail_delta,
                                    ah_for_closure.clone(),
                                );
                            }) {
                                Ok(_) => Ok(text),
                                Err(err) => Err(anyhow::anyhow!(
                                    "Failed to queue stream tail paste: {}",
                                    err
                                )),
                            }
                        }
                    }
                    Err(_) => Err(anyhow::anyhow!("Failed to lock Soniox stream processor")),
                },
                Err(err) => Err(err),
            }
        } else if is_soniox_realtime_model {
            let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
            if should_use_soniox_async_file_for_realtime_fallback(samples.len()) {
                if optimized_delivery_enabled && soniox_live_manager.has_active_session() {
                    soniox_live_manager.cancel();
                }
                let duration_secs = recording_duration_secs(samples.len());
                info!(
                    "Soniox realtime fallback using async REST for long clip: duration_secs={:.1}, timeout_seconds={}",
                    duration_secs,
                    soniox_timeout_seconds
                );
                let soniox_options =
                    build_soniox_async_options_for_shortcut(&settings, language.as_str(), profile);
                soniox_manager
                    .transcribe_file_async_with_strict(
                        Some(operation_id),
                        &api_key,
                        &settings.soniox_model,
                        soniox_timeout_seconds,
                        &samples,
                        Some(language.as_str()),
                        soniox_options,
                        soniox_language_hints_strict,
                    )
                    .await
                    .map(|transcript| transcript.text)
            } else if optimized_delivery_enabled && soniox_live_manager.has_active_session() {
                let fallback_transcribe = || async {
                    soniox_manager
                        .transcribe(
                            Some(operation_id),
                            &api_key,
                            &settings.soniox_model,
                            soniox_timeout_seconds,
                            &samples,
                            Some(language.as_str()),
                            soniox_context.clone(),
                            soniox_language_hints_strict,
                        )
                        .await
                };
                let optimized_mode = "preconnect";
                let optimized_started_at = Instant::now();
                let optimized_result: anyhow::Result<String> = async {
                    soniox_live_manager.queue_recorded_audio_for_active_session(&samples)?;
                    soniox_live_manager
                        .finish_session_strict(settings.soniox_live_finalize_timeout_ms)
                        .await
                }
                .await;
                let optimized_ms = optimized_started_at.elapsed().as_millis();

                match optimized_result {
                    Ok(text) if !text.trim().is_empty() => {
                        info!(
                            "Soniox optimized delivery completed: mode={}, total_ms={}, output_len={}",
                            optimized_mode,
                            optimized_ms,
                            text.len()
                        );
                        Ok(text)
                    }
                    Ok(_) => {
                        warn!(
                            "Soniox optimized delivery returned empty text after {}ms (mode={}); falling back to post-stop PCM path",
                            optimized_ms,
                            optimized_mode
                        );
                        fallback_transcribe().await
                    }
                    Err(err) => {
                        warn!(
                            "Soniox optimized delivery failed after {}ms (mode={}); falling back to post-stop PCM path: {}",
                            optimized_ms,
                            optimized_mode,
                            err
                        );
                        soniox_live_manager.cancel();
                        fallback_transcribe().await
                    }
                }
            } else {
                soniox_manager
                    .transcribe(
                        Some(operation_id),
                        &api_key,
                        &settings.soniox_model,
                        soniox_timeout_seconds,
                        &samples,
                        Some(language.as_str()),
                        soniox_context.clone(),
                        soniox_language_hints_strict,
                    )
                    .await
            }
        } else {
            let soniox_options =
                build_soniox_async_options_for_shortcut(&settings, language.as_str(), profile);
            soniox_manager
                .transcribe_file_async_with_strict(
                    Some(operation_id),
                    &api_key,
                    &settings.soniox_model,
                    soniox_timeout_seconds,
                    &samples,
                    Some(language.as_str()),
                    soniox_options,
                    soniox_language_hints_strict,
                )
                .await
                .map(|transcript| {
                    soniox_output_language = transcript.output_language
                        .map(crate::audio_toolkit::OutputLanguageEvidence::ModelDetected)
                        .unwrap_or(crate::audio_toolkit::OutputLanguageEvidence::Multilingual);
                    transcript.text
                })
        };

        let result = result.map(|text| {
            apply_transcription_output_filters(
                settings,
                profile,
                text,
                soniox_output_language,
            )
        });

        if soniox_manager.is_cancelled(operation_id) {
            debug!(
                "Soniox transcription operation {} was cancelled, discarding result",
                operation_id
            );
            return TranscriptionOutcome::Cancelled;
        }

        match result {
            Ok(text) => TranscriptionOutcome::Success(text, None),
            Err(err) => {
                let err_str = format!("{}", err);
                if soniox_manager.is_cancelled(operation_id)
                    || err_str.to_lowercase().contains("cancelled")
                {
                    return TranscriptionOutcome::Cancelled;
                }
                if show_remote_error {
                    let _ = app.emit("remote-stt-error", err_str.clone());
                    crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                }
                TranscriptionOutcome::Error {
                    message: err_str,
                    shown_in_overlay: show_remote_error,
                }
            }
        }
    } else if settings.transcription_provider == TranscriptionProvider::RemoteDeepgram {
        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        let api_key = crate::secure_keys::get_deepgram_api_key();

        if let Some(p) = &profile {
            log::info!(
                "Transcription using Deepgram with profile '{}' (lang={}): model={}",
                p.name,
                language,
                settings.deepgram_model
            );
        } else {
            log::info!(
                "Transcription using Deepgram: model={}, lang={}",
                settings.deepgram_model,
                language
            );
        }

        let deepgram_manager = app.state::<Arc<DeepgramSttManager>>();
        let operation_id = deepgram_manager.start_operation();
        if note_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }
        let deepgram_options = DeepgramTranscriptionOptions {
            interim_results: Some(settings.deepgram_interim_results),
            smart_format: Some(settings.deepgram_smart_format),
            diarize: None,
            multichannel: None,
        };

        let result = deepgram_manager
            .transcribe(
                Some(operation_id),
                &api_key,
                &settings.deepgram_model,
                settings.deepgram_timeout_seconds,
                &samples,
                Some(language.as_str()),
                deepgram_options,
            )
            .await
            .map(|text| {
                apply_transcription_output_filters(
                    settings,
                    profile,
                    text,
                    crate::audio_toolkit::OutputLanguageEvidence::from_requested_language(
                        Some(language.as_str()),
                        false,
                    ),
                )
            });

        if deepgram_manager.is_cancelled(operation_id) {
            debug!(
                "Deepgram transcription operation {} was cancelled, discarding result",
                operation_id
            );
            return TranscriptionOutcome::Cancelled;
        }

        match result {
            Ok(text) => TranscriptionOutcome::Success(text, None),
            Err(err) => {
                let err_str = format!("{}", err);
                if deepgram_manager.is_cancelled(operation_id)
                    || err_str.to_lowercase().contains("cancelled")
                {
                    return TranscriptionOutcome::Cancelled;
                }
                if show_remote_error {
                    let _ = app.emit("remote-stt-error", err_str.clone());
                    crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                }
                TranscriptionOutcome::Error {
                    message: err_str,
                    shown_in_overlay: show_remote_error,
                }
            }
        }
    } else {
        let tm = app.state::<Arc<TranscriptionManager>>();
        let audio_manager = app.state::<Arc<AudioRecordingManager>>();
        // History retries do not own a microphone session. Only recording
        // callers should observe that session's cancellation generation.
        let cancel_generation = audio_cancel_generation
            .or_else(|| binding_id.map(|_| audio_manager.cancel_generation()));
        let is_cancelled = || note_cancelled() || cancel_generation
            .is_some_and(|generation| audio_manager.was_cancelled_since(generation));
        let check_cancelled = || {
            if is_cancelled() {
                anyhow::bail!("Transcription was cancelled");
            }
            Ok(())
        };
        if is_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }
        let download_app = app.clone();
        let model_id = settings.selected_model.clone();
        // The download owns its cleanup and may serve other workflows. Cancelling
        // dictation stops waiting without dropping or cancelling the shared download.
        let mut download = tauri::async_runtime::spawn(async move {
            crate::commands::models::ensure_local_model_downloaded_for_use(
                &download_app,
                &model_id,
            )
            .await
        });
        let download_result = loop {
            if is_cancelled() {
                return TranscriptionOutcome::Cancelled;
            }
            tokio::select! {
                result = &mut download => {
                    break result.unwrap_or_else(|error| {
                        Err(format!("Model download task failed: {error}"))
                    });
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
        };
        if is_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }
        if let Err(err) = download_result {
            debug!("Local transcription model download failed: {}", err);
            return TranscriptionOutcome::Error {
                message: err,
                shown_in_overlay: false,
            };
        }

        if let Err(err) = tm.ensure_model_loaded(&settings.selected_model) {
            if is_cancelled() {
                return TranscriptionOutcome::Cancelled;
            }
            let err_str = format!("{}", err);
            debug!("Local transcription model load failed: {}", err_str);
            return TranscriptionOutcome::Error {
                message: err_str,
                shown_in_overlay: false,
            };
        }

        if is_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }

        // Use profile overrides for local transcription if available
        // Only stopped dictation supplies both a binding and its capture generation.
        // Preview flushes, History and Benchmark also use this transcription path.
        let chunk_whisper_dictation = settings.dictation_whisper_chunking
            && audio_cancel_generation.is_some()
            && binding_id.is_some_and(is_transcribe_binding_id);
        let result = if let Some(p) = &profile {
            log::info!(
                "Transcription using Local model '{}' with profile '{}' (lang={}, translate={})",
                settings.selected_model,
                p.name,
                p.language,
                p.translate_to_english
            );
            tm.transcribe_with_overrides(
                samples,
                settings,
                Some(&p.language),
                Some(p.translate_to_english),
                // Use resolve_stt_prompt to respect stt_prompt_override_enabled flag
                crate::settings::resolve_stt_prompt(
                    Some(p),
                    &settings.transcription_prompts,
                    &settings.selected_model,
                ),
                settings.custom_words_enabled,
                Some(crate::chinese_script::resolve_chinese_script(settings, Some(p))),
                &p.spoken_languages,
                p.language_detection,
                p.language_detection_window_secs,
                chunk_whisper_dictation,
                &check_cancelled,
            )
        } else {
            log::info!(
                "Transcription using Local model: {}",
                settings.selected_model
            );
            tm.transcribe_with_overrides(
                samples,
                settings,
                Some(&settings.selected_language),
                Some(settings.translate_to_english),
                crate::settings::resolve_stt_prompt(
                    None,
                    &settings.transcription_prompts,
                    &settings.selected_model,
                ),
                settings.custom_words_enabled,
                Some(settings.chinese_script),
                &settings.spoken_languages,
                settings.language_detection,
                settings.language_detection_window_secs,
                chunk_whisper_dictation,
                &check_cancelled,
            )
        };

        // A cancelled worker may report an error (or finish successfully) while
        // a new recording is already starting. Do not treat it as a live result.
        if is_cancelled() {
            return TranscriptionOutcome::Cancelled;
        }
        match result {
            Ok((text, language)) => TranscriptionOutcome::Success(text, language),
            Err(err) => {
                let err_str = format!("{}", err);
                debug!("Local transcription error: {}", err_str);
                TranscriptionOutcome::Error {
                    message: err_str,
                    shown_in_overlay: false,
                }
            }
        }
    }
}

// ============================================================================

/// Prepares the application state for stopping a recording.
/// Handles tray icon, overlay selection, sound, and unmuting.
///
/// This function transitions from Recording to Processing state.
/// The session's finish() method handles cleanup (unregistering cancel shortcut).
/// Pass the binding_id to ensure we only stop our own recording.
///
/// Returns context captured at recording start on success, None if no active session.
///
/// IMPORTANT: The spawned async task must create a FinishGuard with the returned
/// operation_id so every completion path releases only the state it owns.
fn prepare_stop_recording_with_options(
    app: &AppHandle,
    binding_id: &str,
    show_processing_overlay: bool,
) -> Option<StopRecordingContext> {
    let audio_manager = app.state::<Arc<AudioRecordingManager>>();
    let audio_cancel_generation = audio_manager.cancel_generation();
    // Take the session and transition to Processing state
    let state = app.state::<ManagedSessionState>();
    let mut state_guard =
        session_manager::lock_session_state(&state, "prepare_stop_recording_with_options");

    let result = match &*state_guard {
        session_manager::SessionState::Recording {
            binding_id: current_binding_id,
            session,
            operation_id,
            started_at,
            captured_profile_id,
            captured_settings,
        } if current_binding_id == binding_id => {
            let session = Arc::clone(session);
            let recording_elapsed = started_at.elapsed();
            let captured = captured_profile_id.clone();
            let recording_settings = captured_settings.clone();
            let operation_id = *operation_id;
            // Transition to Processing state
            *state_guard = session_manager::SessionState::Processing {
                binding_id: binding_id.to_string(),
                operation_id,
            };
            Some((
                session,
                operation_id,
                captured,
                recording_settings,
                recording_elapsed,
            ))
        }
        session_manager::SessionState::Recording {
            binding_id: current_binding_id,
            ..
        } => {
            debug!(
                "prepare_stop_recording: Binding mismatch (expected {}, got {})",
                binding_id, current_binding_id
            );
            None
        }
        session_manager::SessionState::Processing { .. } => {
            debug!("prepare_stop_recording: Already in Processing state");
            None
        }
        session_manager::SessionState::Idle => {
            debug!(
                "prepare_stop_recording: No active session for binding {}",
                binding_id
            );
            None
        }
    };

    // Release lock before doing I/O
    drop(state_guard);
    crate::recording_model_loading::notify_session_changed(app);

    if result.is_some() {
        audio_manager.invalidate_recording_readiness();
        crate::recording_auto_stop::cancel_auto_stop_timer(app);
        crate::recording_silence_auto_stop::cancel_silence_auto_stop(app);
    }

    if let Some((
        session,
        operation_id,
        captured_profile_id,
        recording_settings,
        recording_elapsed,
    )) = result
    {
        let current_app = take_recording_app_context(binding_id);
        // Read the field again while the transcription runs: the caret may have moved.
        crate::smart_spacing::refresh_for_operation(app, operation_id);

        // Explicitly finish the session to trigger cleanup
        // This unregisters the cancel shortcut exactly once
        session.finish();

        // A realtime failure may have published feedback before requesting Stop.
        // Shared extension/voice actions must not replace it with "sending".
        let processing_generation = crate::plus_overlay_state::current_recording_overlay_generation();
        let is_gemini_live = should_use_gemini_realtime_live(&recording_settings);
        let realtime_runtime_error_shown =
            realtime_runtime_error_was_reported(app, &recording_settings, operation_id);
        if !realtime_runtime_error_shown {
            change_tray_icon(app, TrayIconState::Transcribing);
            if show_processing_overlay {
                if is_gemini_live {
                    crate::overlay::show_processing_overlay_if_generation_matches(app, processing_generation, false);
                } else if recording_settings.transcription_provider != TranscriptionProvider::Local {
                    show_sending_overlay(app);
                } else {
                    show_transcribing_overlay(app);
                }
            }
        }

        let rm = app.state::<Arc<AudioRecordingManager>>();
        rm.remove_mute();
        rm.resume_media_if_paused();

        play_feedback_sound(app, SoundType::Stop);
        Some(StopRecordingContext {
            operation_id,
            audio_cancel_generation,
            captured_profile_id,
            current_app,
            recording_settings,
            recording_elapsed,
        })
    } else {
        None
    }
}

fn prepare_stop_recording(app: &AppHandle, binding_id: &str) -> Option<StopRecordingContext> {
    prepare_stop_recording_with_options(app, binding_id, true)
}

/// Asynchronously stops recording and performs transcription.
/// Handles errors by cleaning up the UI and returning None.
///
/// The captured_profile_id is the profile that was active when recording started,
/// ensuring transcription uses the correct profile even if the user switches mid-recording.
async fn get_transcription_or_cleanup(
    app: &AppHandle,
    binding_id: &str,
    recording_operation_id: u64,
    captured_profile_id: Option<String>,
    recording_settings: AppSettings,
) -> Option<(String, Vec<f32>)> {
    match get_transcription_or_cleanup_detailed(
        app,
        binding_id,
        recording_operation_id,
        captured_profile_id,
        recording_settings,
        None,
    )
    .await
    {
        TranscriptionFetchOutcome::Success(result) => Some(result),
        TranscriptionFetchOutcome::Cancelled
        | TranscriptionFetchOutcome::ErrorOverlayShown
        | TranscriptionFetchOutcome::ErrorNoOverlay => None,
    }
}

async fn get_transcription_or_cleanup_detailed(
    app: &AppHandle,
    binding_id: &str,
    recording_operation_id: u64,
    captured_profile_id: Option<String>,
    recording_settings: AppSettings,
    saved_speech: Option<&mut Option<SavedSpeech>>,
) -> TranscriptionFetchOutcome {
    let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());
    let audio_cancel_generation = rm.cancel_generation();
    let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
    let deepgram_live_manager = Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
    let openai_realtime_whisper_manager =
        Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
    let gemini_realtime_manager = Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
    let reson8_realtime_manager = Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
    let elevenlabs_realtime_manager = Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
    let has_soniox_live_session = soniox_live_manager.has_active_session();
    let has_deepgram_live_session = deepgram_live_manager.has_active_session();
    let has_openai_realtime_whisper_session = openai_realtime_whisper_manager.has_active_session();
    let has_gemini_realtime_session = gemini_realtime_manager.has_active_session();
    let has_reson8_realtime_session = reson8_realtime_manager.has_active_session();
    let has_elevenlabs_realtime_session = elevenlabs_realtime_manager.has_active_session();
    let has_live_session = has_soniox_live_session
        || has_deepgram_live_session
        || has_openai_realtime_whisper_session
        || has_gemini_realtime_session
        || has_reson8_realtime_session
        || has_elevenlabs_realtime_session;

    let rm_for_stop = Arc::clone(&rm);
    let binding_for_stop = binding_id.to_string();
    let stop_result = match tauri::async_runtime::spawn_blocking(move || {
        rm_for_stop.stop_recording_if_matches(&binding_for_stop, recording_operation_id)
    }).await {
        Ok(result) => result,
        Err(error) => {
            Err(format!("Audio stop task failed: {error}"))
        }
    };
    if !session_manager::is_operation_current(app, recording_operation_id) {
        if let Ok(Some(samples)) = stop_result {
            maybe_save_cancelled_dictation_recording(app, binding_id, None, samples);
        }
        return TranscriptionFetchOutcome::Cancelled;
    }
    let samples = match stop_result {
        Ok(samples) => samples,
        Err(message) => {
            rm.clear_stream_frame_callback();
            soniox_live_manager.cancel();
            deepgram_live_manager.cancel();
            openai_realtime_whisper_manager.cancel();
            gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            report_audio_capture_failure(app, recording_operation_id, &message);
            return TranscriptionFetchOutcome::ErrorOverlayShown;
        }
    };
    if let Some(samples) = samples {
        if should_skip_transcription_for_quick_tap(binding_id, &recording_settings, samples.len()) {
            debug!(
                "Quick tap detected for {} ({} samples), skipping transcription/finalization",
                binding_id,
                samples.len()
            );
            if has_soniox_live_session {
                soniox_live_manager.cancel();
            }
            if has_deepgram_live_session {
                deepgram_live_manager.cancel();
            }
            if has_openai_realtime_whisper_session {
                openai_realtime_whisper_manager.cancel();
            }
            if has_gemini_realtime_session {
                gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            }
            if has_reson8_realtime_session {
                reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            }
            if has_elevenlabs_realtime_session {
                elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            }
            if (has_gemini_realtime_session
                || has_reson8_realtime_session
                || has_elevenlabs_realtime_session)
                && realtime_runtime_error_was_reported(app, &recording_settings, recording_operation_id)
            {
                return TranscriptionFetchOutcome::ErrorOverlayShown;
            }
            return TranscriptionFetchOutcome::Success((String::new(), samples));
        }

        if let Some(saved_speech) = saved_speech {
            *saved_speech = save_recording_wav_for_history(app, &samples)
                .await
                .map(|file_name| SavedSpeech {
                    file_name,
                    meaningful: crate::managers::audio::has_meaningful_cancelled_audio(&samples),
                });
        }

        if has_soniox_live_session
            && recording_settings.transcription_provider == TranscriptionProvider::RemoteSoniox
        {
            match soniox_live_manager
                .finish_session(recording_settings.soniox_live_finalize_timeout_ms)
                .await
            {
                Ok(text) => {
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    let _ = app.emit("remote-stt-error", err_str.clone());
                    crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if has_deepgram_live_session
            && recording_settings.transcription_provider == TranscriptionProvider::RemoteDeepgram
        {
            match deepgram_live_manager
                .finish_session(recording_settings.deepgram_live_finalize_timeout_ms)
                .await
            {
                Ok(text) => {
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    let _ = app.emit("remote-stt-error", err_str.clone());
                    crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if has_openai_realtime_whisper_session
            && should_use_openai_realtime_whisper_live(&recording_settings)
        {
            match openai_realtime_whisper_manager
                .finish_session(OPENAI_REALTIME_WHISPER_LIVE_FINALIZE_TIMEOUT_MS)
                .await
            {
                Ok(text) => {
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    let _ = app.emit("remote-stt-error", err_str.clone());
                    crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if has_gemini_realtime_session
            && should_use_gemini_realtime_live(&recording_settings)
        {
            let result = gemini_realtime_manager
                .finish_session_if_matches(Some(recording_operation_id), GEMINI_LIVE_FINALIZE_TIMEOUT_MS)
                .await;
            if !session_manager::is_operation_current(app, recording_operation_id) {
                return TranscriptionFetchOutcome::Cancelled;
            }
            match result {
                Ok(text) => {
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    if gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, None) {
                        if !filtered.trim().is_empty() {
                            if let Err(error) = app.state::<Arc<HistoryManager>>()
                                .save_transcription(samples, filtered, false, None, None, None, None).await
                            {
                                warn!("Could not retain partial Gemini instruction in History: {}", error);
                            }
                        }
                        return TranscriptionFetchOutcome::ErrorOverlayShown;
                    }
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    if !gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, Some(&err_str)) {
                        let _ = app.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    }
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if has_reson8_realtime_session
            && should_use_reson8_realtime_live(&recording_settings)
        {
            match reson8_realtime_manager
                .finish_session_if_matches(
                    Some(recording_operation_id),
                    RESON8_LIVE_FINALIZE_TIMEOUT_MS,
                )
                .await
            {
                Ok(text) => {
                    reson8_realtime_manager.clear_reported_runtime_error();
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    if !reson8_realtime_manager.take_reported_runtime_error(&err_str) {
                        let _ = app.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    }
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if has_elevenlabs_realtime_session
            && should_use_elevenlabs_realtime_live(&recording_settings)
        {
            match elevenlabs_realtime_manager
                .finish_session_if_matches(
                    Some(recording_operation_id),
                    ELEVENLABS_LIVE_FINALIZE_TIMEOUT_MS,
                )
                .await
            {
                Ok(text) => {
                    elevenlabs_realtime_manager.clear_reported_runtime_error();
                    let filtered = apply_profile_output_filters(
                        &recording_settings,
                        text,
                        captured_profile_id.as_deref(),
                    );
                    return TranscriptionFetchOutcome::Success((filtered, samples));
                }
                Err(err) => {
                    let err_str = format!("{}", err);
                    if !elevenlabs_realtime_manager.take_reported_runtime_error(&err_str) {
                        let _ = app.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(app, &err_str);
                    }
                    return TranscriptionFetchOutcome::ErrorOverlayShown;
                }
            }
        }

        if is_transcribe_binding_id(binding_id)
            && recording_settings.text_replacement_decapitalize_after_edit_key_enabled
        {
            crate::text_replacement_decapitalize::begin_standard_post_recording_monitor(
                recording_settings.text_replacement_decapitalize_standard_post_recording_monitor_ms,
            );
        }

        match crate::managers::astra_stt::with_dictation_recording(
            recording_operation_id,
            Box::pin(perform_transcription_for_profile_with_retry_action(
                app,
                samples.clone(),
                Some(binding_id),
                captured_profile_id,
                &recording_settings,
                false,
                true,
                Some(audio_cancel_generation),
                None,
            )),
        )
        .await
        {
            TranscriptionOutcome::Success(text, _) => {
                TranscriptionFetchOutcome::Success((text, samples))
            }
            TranscriptionOutcome::Cancelled => TranscriptionFetchOutcome::Cancelled,
            TranscriptionOutcome::Error {
                shown_in_overlay, ..
            } => {
                if !shown_in_overlay {
                    utils::hide_recording_overlay(app);
                    change_tray_icon(app, TrayIconState::Idle);
                    return TranscriptionFetchOutcome::ErrorNoOverlay;
                }
                TranscriptionFetchOutcome::ErrorOverlayShown
            }
        }
    } else {
        if has_live_session {
            soniox_live_manager.cancel();
            deepgram_live_manager.cancel();
            openai_realtime_whisper_manager.cancel();
            gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
            elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
        }
        debug!("No samples retrieved from recording stop");
        if (has_gemini_realtime_session
            || has_reson8_realtime_session
            || has_elevenlabs_realtime_session)
            && realtime_runtime_error_was_reported(app, &recording_settings, recording_operation_id)
        {
            return TranscriptionFetchOutcome::ErrorOverlayShown;
        }
        utils::hide_recording_overlay(app);
        change_tray_icon(app, TrayIconState::Idle);
        TranscriptionFetchOutcome::ErrorNoOverlay
    }
}

async fn save_recording_wav_for_history(app: &AppHandle, samples: &[f32]) -> Option<String> {
    if samples.is_empty() {
        return None;
    }

    let hm = Arc::clone(&app.state::<Arc<HistoryManager>>());
    let file_name = format!("aivorelay-{}.wav", chrono::Utc::now().timestamp_millis());
    let file_path = hm.recordings_dir().join(&file_name);
    let samples_for_wav = samples.to_vec();
    let sample_count = samples_for_wav.len();

    let wav_handle = tauri::async_runtime::spawn_blocking(move || {
        crate::audio_toolkit::save_wav_file(&file_path, &samples_for_wav)?;
        crate::audio_toolkit::verify_wav_file(&file_path, sample_count)?;
        anyhow::Ok(())
    });

    match wav_handle.await {
        Ok(Ok(())) => Some(file_name),
        Ok(Err(err)) => {
            error!("Failed to save WAV file for history: {}", err);
            None
        }
        Err(err) => {
            error!("WAV save task panicked: {}", err);
            None
        }
    }
}

fn report_audio_capture_failure(app: &AppHandle, operation_id: u64, message: &str) {
    error!("Audio capture failed for operation {}: {}", operation_id, message);
    crate::plus_overlay_state::handle_transcription_error(app, message);
}

fn save_failed_transcription_entry(
    app: &AppHandle,
    file_name: String,
    post_process_requested: bool,
) -> Option<i64> {
    let hm = Arc::clone(&app.state::<Arc<HistoryManager>>());
    match hm.save_entry_with_language(file_name, String::new(), post_process_requested, None, None, None,
        crate::managers::astra_stt::history_route().map(|astra| crate::managers::history::PostProcessHistoryMetadata {
            astra: Some(astra), ..Default::default()
        })) {
        Ok(entry) => Some(entry.id),
        Err(err) => {
            error!("Failed to save failed history entry: {}", err);
            None
        }
    }
}

/// Deletes the WAV written ahead of transcription when no history entry will use it.
fn discard_pre_saved_recording(app: &AppHandle, file_name: &str) {
    let path = app
        .state::<Arc<HistoryManager>>()
        .recordings_dir()
        .join(file_name);
    if let Err(error) = std::fs::remove_file(&path) {
        warn!("Failed to delete a cancelled recording's audio file: {}", error);
    }
}

fn maybe_save_cancelled_dictation_recording(
    app: &AppHandle,
    binding_id: &str,
    pre_saved_file_name: Option<String>,
    samples: Vec<f32>,
) {
    if !saves_cancelled_recording(binding_id)
        || !get_settings(app).save_cancelled_recordings_in_history
        || !crate::managers::audio::has_meaningful_cancelled_audio(&samples)
    {
        if let Some(file_name) = pre_saved_file_name {
            discard_pre_saved_recording(app, &file_name);
        }
        return;
    }
    if let Some(file_name) = pre_saved_file_name {
        crate::utils::spawn_save_cancelled_recording_file(app, file_name);
    } else {
        crate::utils::spawn_save_cancelled_recording(app, samples);
    }
}

async fn stop_recording_for_transcribe_action(
    app: &AppHandle,
    binding_id: &str,
    operation_id: u64,
    captured_profile_id: Option<&String>,
    recording_settings: &AppSettings,
    pending_flush: Option<PendingLocalFlush>,
) -> Result<Option<(StoppedTranscribeRecording, LocalFlushResult)>, String> {
    let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());
    let is_soniox_optimized_delivery =
        should_use_soniox_optimized_delivery(recording_settings, binding_id, captured_profile_id);
    // finish_capture_stop clears the callback before making the recorder reusable.
    let samples = rm.stop_recording_if_matches(binding_id, operation_id);
    if !session_manager::is_operation_current(app, operation_id) {
        if let Ok(Some(samples)) = samples {
            maybe_save_cancelled_dictation_recording(app, binding_id, None, samples);
        }
        return Ok(None);
    }
    let samples = match samples {
        Err(message) => return Err(message),
        Ok(Some(samples)) => samples,
        Ok(None) => {
            if is_soniox_optimized_delivery {
                rm.clear_stream_frame_callback();
                app.state::<Arc<SonioxRealtimeManager>>().cancel();
            }
            app.state::<Arc<TranscriptionManager>>().cancel_stream();
            debug!("No samples retrieved from recording stop");
            utils::hide_recording_overlay(app);
            change_tray_icon(app, TrayIconState::Idle);
            return Ok(None);
        }
    };

    let Some((samples, flush_result)) = stop_and_drain_local_preview(
        async move { Ok(Some(samples)) },
        pending_flush,
        Duration::from_secs(20),
    )
    .await?
    else {
        return Ok(None);
    };
    if !session_manager::is_operation_current(app, operation_id) {
        maybe_save_cancelled_dictation_recording(app, binding_id, None, samples);
        return Ok(None);
    }

    // The in-flight flush can retain its drained samples only after capture
    // stops. Wait for that handoff before taking recovery audio.
    let recovered_flush_audio = LOCAL_PREVIEW_AUTO_FLUSH
        .lock()
        .ok()
        .map(|mut runtime| runtime.take_recovery_audio(binding_id, operation_id))
        .unwrap_or_default();
    let recovered_flush_samples = recovered_flush_audio.len();
    let samples = prepend_local_preview_recovery(samples, recovered_flush_audio);

    if recovered_flush_samples == 0
        && should_skip_transcription_for_quick_tap(binding_id, recording_settings, samples.len())
    {
        debug!(
            "Quick tap detected for {} ({} samples), skipping transcription/finalization",
            binding_id,
            samples.len()
        );
        app.state::<Arc<TranscriptionManager>>().cancel_stream();
        return Ok(Some((
            StoppedTranscribeRecording {
                samples,
                recovered_flush_samples,
                pre_saved_file_name: None,
                post_process_requested: false,
                quick_tap_skipped: true,
            },
            flush_result,
        )));
    }

    if is_transcribe_binding_id(binding_id)
        && recording_settings.text_replacement_decapitalize_after_edit_key_enabled
        && !native_streaming_live_output_enabled(recording_settings)
    {
        crate::text_replacement_decapitalize::begin_standard_post_recording_monitor(
            recording_settings.text_replacement_decapitalize_standard_post_recording_monitor_ms,
        );
    }

    let profile = captured_profile_id
        .and_then(|profile_id| recording_settings.transcription_profile(profile_id));
    let post_process_requested =
        post_process_requested_for_binding(recording_settings, profile, Some(binding_id));
    let pre_saved_file_name = save_recording_wav_for_history(app, &samples).await;

    Ok(Some((
        StoppedTranscribeRecording {
            samples,
            recovered_flush_samples,
            pre_saved_file_name,
            post_process_requested,
            quick_tap_skipped: false,
        },
        flush_result,
    )))
}

fn prepend_local_preview_recovery(samples: Vec<f32>, recovered: Vec<f32>) -> Vec<f32> {
    if recovered.is_empty() {
        return samples;
    }
    let mut complete = Vec::with_capacity(recovered.len().saturating_add(samples.len()));
    complete.extend(recovered);
    complete.extend(samples);
    complete
}

async fn transcribe_stopped_recording_for_transcribe_action(
    app: &AppHandle,
    binding_id: &str,
    captured_profile_id: Option<String>,
    recording_settings: Arc<AppSettings>,
    current_app: String,
    stopped: StoppedTranscribeRecording,
    audio_cancel_generation: u64,
) -> Option<(String, Vec<f32>, Option<String>, bool, Option<crate::language_detection::LanguageDecision>)> {
    let samples = stopped.samples;
    let pre_saved_file_name = stopped.pre_saved_file_name;
    let post_process_requested = stopped.post_process_requested;
    let preview_output_only_enabled = should_route_output_to_preview_for_captured_profile(
        &recording_settings,
        captured_profile_id.as_ref(),
    );
    let remote_retry_enabled = recording_settings.transcription_provider
        == TranscriptionProvider::RemoteOpenAiCompatible
        && is_transcribe_binding_id(binding_id)
        && !preview_output_only_enabled;

    match Box::pin(perform_transcription_for_profile_with_retry_action(
        app,
        samples.clone(),
        Some(binding_id),
        captured_profile_id.clone(),
        &recording_settings,
        false,
        !remote_retry_enabled,
        Some(audio_cancel_generation),
        None,
    ))
    .await
    {
        TranscriptionOutcome::Success(text, language) => {
            if remote_retry_enabled {
                clear_last_remote_recording_retry();
            }
            Some((text, samples, pre_saved_file_name, post_process_requested, language))
        }
        TranscriptionOutcome::Cancelled => {
            if remote_retry_enabled {
                clear_last_remote_recording_retry();
            }
            maybe_save_cancelled_dictation_recording(app, binding_id, pre_saved_file_name, samples);
            None
        }
        TranscriptionOutcome::Error {
            message,
            shown_in_overlay,
        } => {
            let mut retry_error_shown = false;
            if remote_retry_enabled {
                if let Some(file_name) = pre_saved_file_name.clone() {
                    let failed_id =
                        save_failed_transcription_entry(app, file_name, post_process_requested);
                    if let Some(failed_history_entry_id) = failed_id {
                        let retry_id = RETRY_ID_COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
                        let request = RemoteRecordingRetryRequest {
                            retry_id,
                            samples: samples.clone(),
                            binding_id: binding_id.to_string(),
                            captured_profile_id: captured_profile_id.clone(),
                            recording_settings,
                            current_app: current_app.clone(),
                            pre_saved_file_name: pre_saved_file_name.clone(),
                            failed_history_entry_id,
                        };

                        if set_last_remote_recording_retry(request) {
                            retry_error_shown =
                                handle_remote_transcription_error_with_retry_session(
                                    app, &message, retry_id,
                                );
                        } else {
                            handle_remote_transcription_error(app, &message, false);
                            retry_error_shown = true;
                        }
                    } else {
                        handle_remote_transcription_error(app, &message, false);
                        retry_error_shown = true;
                    }
                } else {
                    handle_remote_transcription_error(app, &message, false);
                    retry_error_shown = true;
                }
            } else if let Some(file_name) = pre_saved_file_name {
                let _ = save_failed_transcription_entry(app, file_name, post_process_requested);
            }
            if !shown_in_overlay && !retry_error_shown {
                utils::hide_recording_overlay(app);
                change_tray_icon(app, TrayIconState::Idle);
            }
            None
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn retry_last_remote_transcription(app: AppHandle) -> Result<(), String> {
    let request = begin_last_remote_recording_retry(&app)?;
    let retry_id = request.retry_id;

    tauri::async_runtime::spawn(crate::managers::astra_stt::capture_history(Box::pin(async move {
        debug!(
            "Retrying failed Remote API transcription for binding '{}'",
            request.binding_id
        );
        show_sending_overlay(&app);

        let outcome = Box::pin(perform_transcription_for_profile_with_retry_action(
            &app,
            request.samples.clone(),
            Some(&request.binding_id),
            request.captured_profile_id.clone(),
            &request.recording_settings,
            false,
            false,
            None,
            None,
        ))
        .await;

        let transcription = match outcome {
            TranscriptionOutcome::Success(text, _) => text,
            TranscriptionOutcome::Cancelled => {
                clear_last_remote_recording_retry_by_id(request.retry_id);
                utils::hide_recording_overlay(&app);
                change_tray_icon(&app, TrayIconState::Idle);
                return;
            }
            TranscriptionOutcome::Error { message, .. } => {
                let retry_id = request.retry_id;
                if restore_last_remote_recording_retry(retry_id, request) {
                    handle_remote_transcription_error_with_retry_session(&app, &message, retry_id);
                }
                return;
            }
        };

        if !remote_recording_retry_is_in_flight(Some(retry_id)) {
            return;
        }

        if transcription.trim().is_empty() {
            clear_last_remote_recording_retry_by_id(request.retry_id);
            utils::hide_recording_overlay(&app);
            change_tray_icon(&app, TrayIconState::Idle);
            return;
        }

        // A retry only inserts the text; the key presses belong to the original dictation.
        let output_settings = crate::settings::ResolvedOutputSettings::resolve(
            &request.recording_settings, request.captured_profile_id.as_deref(),
        ).without_key_actions();
        let final_text = match apply_post_processing_and_history(
            &app,
            &request.binding_id,
            &request.recording_settings,
            transcription,
            request.samples,
            request.captured_profile_id,
            &request.current_app,
            request.pre_saved_file_name,
            Some(request.failed_history_entry_id),
            false,
            None,
            None,
            None,
        )
        .await
        {
            Some(text) => text,
            None => {
                clear_last_remote_recording_retry_by_id(request.retry_id);
                utils::hide_recording_overlay(&app);
                change_tray_icon(&app, TrayIconState::Idle);
                return;
            }
        };

        if !remote_recording_retry_is_in_flight(Some(retry_id)) {
            return;
        }

        before_dictation_final_output(&app, &final_text);
        let app_for_output = app.clone();
        let overlay_generation = crate::plus_overlay_state::current_recording_overlay_generation();
        if let Err(error) = crate::output_dispatch::run(move || {
            if !remote_recording_retry_is_in_flight(Some(retry_id)) {
                return;
            }
            let has_text = !final_text.trim().is_empty();
            let result = utils::paste_with_output_settings(final_text, app_for_output.clone(),
                &output_settings, || remote_recording_retry_is_in_flight(Some(retry_id)));
            report_dictation_paste_result(&app_for_output, result, has_text,
                !remote_recording_retry_is_in_flight(Some(retry_id)));
            clear_last_remote_recording_retry_by_id(retry_id);
            crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                &app_for_output,
                overlay_generation,
            );
        }) {
            warn!("Failed to queue retried transcription for insertion: {error}");
            clear_last_remote_recording_retry_by_id(retry_id);
            crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                &app,
                overlay_generation,
            );
        }
    })));

    Ok(())
}

fn resolve_profile_for_binding<'a>(
    settings: &'a AppSettings,
    binding_id: &str,
) -> Option<&'a TranscriptionProfile> {
    if (binding_id == "transcribe"
        || binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
        || binding_id == NOTE_RECORD_BINDING_ID
        || binding_id == crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID)
        && settings.active_profile_id != "default"
    {
        return settings.transcription_profile(&settings.active_profile_id);
    }

    if binding_id.starts_with("transcribe_profile_") {
        if let Some(profile_id) = binding_id.strip_prefix("transcribe_") {
            return settings.transcription_profile(profile_id);
        }
    }

    None
}

/// Resolve the effective provider/model without changing global settings.
/// Profile overrides apply only to ordinary dictation bindings. Fails when the
/// profile's model override cannot be applied: the caller must then stop
/// instead of transcribing with another provider.
fn settings_with_model_override_for_binding(
    mut settings: AppSettings,
    binding_id: &str,
) -> Result<AppSettings, String> {
    if let Some(profile) = resolve_profile_for_binding(&settings, binding_id).cloned() {
        settings.spoken_languages = profile.spoken_languages;
        settings.language_detection = profile.language_detection;
        settings.language_detection_window_secs = profile.language_detection_window_secs;
    }
    settings.chinese_script = crate::chinese_script::resolve_chinese_script(
        &settings,
        resolve_profile_for_binding(&settings, binding_id),
    );
    if !is_transcribe_binding_id(binding_id) && binding_id != crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID {
        return Ok(settings);
    }

    let override_for_profile = resolve_profile_for_binding(&settings, binding_id).and_then(|profile| {
        profile
            .stt_model_selection_override
            .clone()
            .map(|selection| (profile.name.clone(), selection))
    });
    if let Some((profile_name, selection)) = override_for_profile {
        // Applied all or nothing, so a failure never leaves a half-switched provider.
        crate::settings::apply_stt_model_selection(&mut settings, &selection).map_err(|error| {
            model_override_error_message(&profile_name, &error)
        })?;
    }
    Ok(settings)
}

fn model_override_error_message(profile_name: &str, error: &str) -> String {
    format!(
        "The speech-to-text model chosen for profile \"{}\" cannot be used: {} Dictation was not started; choose another model for the profile in Settings.",
        profile_name,
        error.trim_end_matches('.').to_string() + "."
    )
}

/// Like [`settings_with_model_override_for_binding`], but on failure returns the
/// settings without the override plus the error, so a start can be prepared
/// and then refused with a clear message.
fn settings_with_checked_model_override_for_binding(
    settings: AppSettings,
    binding_id: &str,
) -> (AppSettings, Option<String>) {
    match settings_with_model_override_for_binding(settings.clone(), binding_id) {
        Ok(settings) => (settings, None),
        Err(error) => {
            warn!("Invalid STT model override for binding '{}': {}", binding_id, error);
            (settings, Some(error))
        }
    }
}

#[derive(Clone)]
struct PreparedTranscribeStart {
    settings: AppSettings,
    active_app_context: Option<ActiveAppContext>,
    /// Set when the profile's model override is invalid: the start must abort.
    model_override_error: Option<String>,
}

fn preview_transcribe_start_from_snapshot(
    mut settings: AppSettings,
    binding_id: &str,
    profile_id: Option<String>,
    active_app_context: Option<ActiveAppContext>,
) -> PreparedTranscribeStart {
    if binding_id == "transcribe" {
        settings.active_profile_id = profile_id.as_deref().unwrap_or("default").to_string();
    }
    let (settings, model_override_error) =
        settings_with_checked_model_override_for_binding(settings, binding_id);
    PreparedTranscribeStart {
        settings,
        active_app_context,
        model_override_error,
    }
}

static PENDING_TRANSCRIBE_STARTS: Lazy<Mutex<HashMap<String, PreparedTranscribeStart>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn store_pending_transcribe_start(
    binding_id: &str,
    prepared: PreparedTranscribeStart,
) -> AppSettings {
    let settings = prepared.settings.clone();
    let mut pending = PENDING_TRANSCRIBE_STARTS.lock().unwrap_or_else(|poisoned| {
        warn!(
            "Pending transcription-start lock was poisoned while preparing '{}'; recovering",
            binding_id
        );
        poisoned.into_inner()
    });
    pending.insert(binding_id.to_string(), prepared);
    settings
}

pub(crate) fn prepare_transcribe_settings(app: &AppHandle, binding_id: &str) -> AppSettings {
    store_pending_transcribe_start(
        binding_id,
        prepared_transcribe_start_for_binding(app, binding_id),
    )
}

/// Resolves the settings a fresh hotkey start would capture without storing
/// a pending snapshot. The shortcut coordinator prepares the start itself.
pub(crate) fn resolve_transcribe_settings(app: &AppHandle, binding_id: &str) -> AppSettings {
    prepared_transcribe_start_for_binding(app, binding_id).settings
}

/// Prepares a main-transcribe snapshot without inspecting or later falling
/// back to the foreground app. AivoRelay-hosted controls cannot reliably
/// identify the previously focused target after being clicked.
pub(crate) fn prepare_manual_transcribe_settings(
    app: &AppHandle,
    binding_id: &str,
) -> AppSettings {
    let (settings, model_override_error) =
        settings_with_checked_model_override_for_binding(get_settings(app), binding_id);
    store_pending_transcribe_start(
        binding_id,
        PreparedTranscribeStart {
            settings,
            active_app_context: None,
            model_override_error,
        },
    )
}

/// Restarts an existing Preview workflow with the profile selected when that
/// workflow began. `None` represents the Default profile.
fn prepare_preview_transcribe_settings(
    app: &AppHandle,
    binding_id: &str,
) -> AppSettings {
    let (profile_id, active_app_context) =
        crate::managers::preview_output_mode::current_profile_and_active_app_context();
    let prepared = preview_transcribe_start_from_snapshot(
        get_settings(app),
        binding_id,
        profile_id,
        active_app_context,
    );
    store_pending_transcribe_start(binding_id, prepared)
}

pub(crate) fn take_pending_transcribe_settings(binding_id: &str) -> Option<AppSettings> {
    take_pending_transcribe_start(binding_id).map(|prepared| prepared.settings)
}

fn take_pending_transcribe_start(binding_id: &str) -> Option<PreparedTranscribeStart> {
    let mut pending = PENDING_TRANSCRIBE_STARTS.lock().unwrap_or_else(|poisoned| {
        warn!(
            "Pending transcription-start lock was poisoned while consuming '{}'; recovering",
            binding_id
        );
        poisoned.into_inner()
    });
    pending.remove(binding_id)
}

/// Settings for bindings started outside `TranscribeAction::start`. An invalid
/// model override is logged and not applied (the selection is atomic).
fn settings_for_binding(app: &AppHandle, binding_id: &str) -> AppSettings {
    settings_with_checked_model_override_for_binding(get_settings(app), binding_id).0
}

fn prepared_transcribe_start_for_binding(
    app: &AppHandle,
    binding_id: &str,
) -> PreparedTranscribeStart {
    prepare_binding_snapshot(app, binding_id, get_settings(app))
}

fn prepare_binding_snapshot(app: &AppHandle, binding_id: &str, mut settings: AppSettings) -> PreparedTranscribeStart {
    let should_capture_process_context = settings.automatic_app_profiles_enabled
        && (binding_id == "transcribe"
            || (!crate::webview_mode::webviews_disabled()
                && settings.recording_overlay_show_app));
    let mut active_app_context = should_capture_process_context
        .then(crate::active_app::get_frontmost_app_context);

    if binding_id == "transcribe" && settings.automatic_app_profiles_enabled {
        if let Some(profile_id) = active_app_context
            .as_ref()
            .and_then(|context| crate::active_app::apply_automatic_profile(&mut settings, context))
        {
            debug!(
                "Automatically selected transcription profile '{}' for the foreground app",
                profile_id
            );
        }
    }

    let (settings, model_override_error) =
        settings_with_checked_model_override_for_binding(settings, binding_id);

    if active_app_context.is_none()
        && prompt_templates_require_current_app(
            app,
            &settings,
            binding_id,
            resolve_profile_for_binding(&settings, binding_id).map(|profile| profile.id.as_str()),
        )
    {
        active_app_context = Some(ActiveAppContext {
            window_title: crate::active_app::get_frontmost_app_name().unwrap_or_default(),
            ..ActiveAppContext::default()
        });
    }

    PreparedTranscribeStart {
        settings,
        active_app_context,
        model_override_error,
    }
}

fn operation_allows_final_output(current: bool, idle: bool, latest: bool) -> bool {
    current || (idle && latest)
}

pub(crate) fn gemini_stream_operation_allows_delivery(
    background_finalization: bool,
    is_current: impl FnOnce() -> bool,
    was_cancelled: impl FnOnce() -> bool,
) -> bool {
    (background_finalization || is_current()) && !was_cancelled()
}

/// Decision behind `gemini_background_output_allowed`: once withheld, always withheld.
fn gemini_background_output_may_continue(
    withheld: &AtomicBool,
    session_free: impl FnOnce() -> bool,
    report_withheld: impl FnOnce(),
) -> bool {
    if !withheld.load(Ordering::Acquire) && session_free() {
        return true;
    }
    if !withheld.swap(true, Ordering::AcqRel) {
        report_withheld();
    }
    false
}

fn gemini_early_finalization_delay(
    settings: &AppSettings,
    is_gemini_live_provider: bool,
    preview_output_only_enabled: bool,
    invoked_from_realtime_error: bool,
    invoked_from_gemini_time_limit: bool,
    binding_id: &str,
) -> Option<Duration> {
    if is_gemini_live_provider
        && settings.gemini_live_early_finalization_enabled
        && !preview_output_only_enabled
        && !invoked_from_realtime_error
        && !invoked_from_gemini_time_limit
        && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
    {
        Some(Duration::from_millis(u64::from(
            settings.gemini_live_early_finalization_delay_ms.clamp(100, 5000),
        )))
    } else {
        None
    }
}

fn should_release_vercel_gemini_after_streamed_output(
    is_gemini_live_provider: bool,
    provider_preset: &str,
    preview_output_only_enabled: bool,
    invoked_from_realtime_error: bool,
    invoked_from_gemini_time_limit: bool,
    had_stream_output: bool,
) -> bool {
    can_background_vercel_gemini_finalization(
        is_gemini_live_provider,
        provider_preset,
        preview_output_only_enabled,
        invoked_from_realtime_error,
        invoked_from_gemini_time_limit,
    ) && had_stream_output
}

fn can_background_vercel_gemini_finalization(
    is_gemini_live_provider: bool,
    provider_preset: &str,
    preview_output_only_enabled: bool,
    invoked_from_realtime_error: bool,
    invoked_from_gemini_time_limit: bool,
) -> bool {
    is_gemini_live_provider
        && provider_preset == REMOTE_STT_PRESET_VERCEL
        && !preview_output_only_enabled
        && !invoked_from_realtime_error
        && !invoked_from_gemini_time_limit
}

#[cfg(test)]
#[path = "actions_warmup_tests.rs"]
mod warmup_tests;

#[cfg(test)]
mod stt_workflow_tests {
    use super::{
        preview_transcribe_start_from_snapshot, resolve_active_app_window_title,
        gemini_background_output_may_continue, gemini_stream_operation_allows_delivery,
        gemini_early_finalization_delay,
        settings_with_checked_model_override_for_binding, settings_with_model_override_for_binding,
        should_release_vercel_gemini_after_streamed_output, LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
    };
    use crate::active_app::ActiveAppContext;
    use crate::settings::{
        get_default_settings, SttModelSelection, TranscriptionProfile, TranscriptionProvider,
    };
    use std::cell::Cell;
    use std::sync::atomic::AtomicBool;

    fn profile_with_selection(selection: SttModelSelection) -> TranscriptionProfile {
        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_test",
            "name": "Test",
            "language": "auto",
            "translate_to_english": false
        }))
        .unwrap();
        profile.stt_model_selection_override = Some(selection);
        profile
    }

    #[test]
    fn recording_action_resolution_preserves_non_dictation_handlers() {
        for binding in [
            "transcribe", "send_to_extension", "send_to_extension_with_selection",
            "send_screenshot_to_extension", "ai_replace_selection",
        ] {
            let resolved = super::transcribe_action_for_binding(binding).unwrap();
            assert!(std::sync::Arc::ptr_eq(&resolved, super::ACTION_MAP.get(binding).unwrap()));
        }
        let profile = super::transcribe_action_for_binding("transcribe_profile_example").unwrap();
        assert!(std::sync::Arc::ptr_eq(&profile, super::ACTION_MAP.get("transcribe").unwrap()));
        #[cfg(target_os = "windows")]
        {
            let voice = super::transcribe_action_for_binding("voice_command").unwrap();
            assert!(std::sync::Arc::ptr_eq(&voice, super::ACTION_MAP.get("voice_command").unwrap()));
        }
    }

    #[test]
    fn detached_finalization_stays_blocked_after_a_successor_finishes() {
        assert!(super::operation_allows_final_output(true, false, true));
        assert!(super::operation_allows_final_output(false, true, true));
        assert!(!super::operation_allows_final_output(false, false, false));
        assert!(!super::operation_allows_final_output(false, true, false));
    }

    #[test]
    fn shared_model_changes_follow_inheriting_profiles_and_preserve_explicit_overrides() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::Local;
        settings.selected_model = "old-shared".to_string();
        let explicit = SttModelSelection {
            provider: TranscriptionProvider::Local, model_id: "pinned-model".to_string(),
            provider_preset: String::new(),
        };
        let overridden = profile_with_selection(explicit.clone());
        let mut inheriting = overridden.clone();
        inheriting.id = "profile_inherit".to_string();
        inheriting.stt_model_selection_override = None;
        settings.transcription_profiles = vec![inheriting, overridden];
        crate::settings::apply_stt_model_selection(&mut settings, &SttModelSelection {
            provider: TranscriptionProvider::Local, model_id: "new-shared".to_string(),
            provider_preset: String::new(),
        }).unwrap();

        settings.active_profile_id = "default".to_string();
        assert_eq!(settings_with_model_override_for_binding(settings.clone(), "transcribe").unwrap().selected_model, "new-shared");
        settings.active_profile_id = "profile_inherit".to_string();
        assert_eq!(settings_with_model_override_for_binding(settings.clone(), "transcribe").unwrap().selected_model, "new-shared");
        assert_eq!(settings_with_model_override_for_binding(settings.clone(), "transcribe_profile_inherit").unwrap().selected_model, "new-shared");
        settings.active_profile_id = "profile_test".to_string();
        assert_eq!(settings_with_model_override_for_binding(settings.clone(), "transcribe").unwrap().selected_model, "pinned-model");
        assert_eq!(settings_with_model_override_for_binding(settings.clone(), "transcribe_profile_test").unwrap().selected_model, "pinned-model");
        assert_eq!(settings.selected_model, "new-shared");
        assert_eq!(settings.transcription_profiles[1].stt_model_selection_override, Some(explicit));
    }

    /// Finding 9: an invalid profile override is an error for dictation, and
    /// the settings it returns are never half switched to another provider.
    #[test]
    fn invalid_profile_model_override_aborts_instead_of_switching_provider() {
        let mut settings = get_default_settings();
        settings.active_profile_id = "profile_test".to_string();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.remote_stt.provider_preset = "groq".to_string();
        // Custom cannot be selected while the Remote STT settings are not Custom.
        settings.transcription_profiles.push(profile_with_selection(SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            model_id: "vendor-model".to_string(),
            provider_preset: "custom".to_string(),
        }));

        let error = settings_with_model_override_for_binding(settings.clone(), "transcribe")
            .unwrap_err();
        assert!(error.contains("\"Test\""), "{error}");
        assert!(error.contains("Dictation was not started"), "{error}");
        assert!(
            settings_with_model_override_for_binding(settings.clone(), "transcribe_profile_test")
                .is_err()
        );

        let (fallback, error) =
            settings_with_checked_model_override_for_binding(settings.clone(), "transcribe");
        assert!(error.is_some());
        assert_eq!(fallback.transcription_provider, TranscriptionProvider::RemoteSoniox);
        assert_eq!(fallback.remote_stt.provider_preset, "groq");

        let prepared = preview_transcribe_start_from_snapshot(
            settings,
            "transcribe",
            Some("profile_test".to_string()),
            None,
        );
        assert!(prepared.model_override_error.is_some());
        assert_eq!(prepared.settings.transcription_provider, TranscriptionProvider::RemoteSoniox);
    }

    #[test]
    fn profile_model_override_applies_to_dictation_but_not_live_monitor() {
        let mut settings = get_default_settings();
        settings.active_profile_id = "profile_test".to_string();
        settings.transcription_profiles.push(profile_with_selection(
            SttModelSelection {
                provider: TranscriptionProvider::RemoteDeepgram,
                model_id: "nova-3".to_string(),
                provider_preset: String::new(),
            },
        ));
        let global_provider = settings.transcription_provider;

        let active =
            settings_with_model_override_for_binding(settings.clone(), "transcribe").unwrap();
        let shortcut = settings_with_model_override_for_binding(
            settings.clone(),
            "transcribe_profile_test",
        )
        .unwrap();
        let live = settings_with_model_override_for_binding(
            settings,
            LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
        )
        .unwrap();

        assert_eq!(active.transcription_provider, TranscriptionProvider::RemoteDeepgram);
        assert_eq!(shortcut.transcription_provider, TranscriptionProvider::RemoteDeepgram);
        assert_eq!(live.transcription_provider, global_provider);
    }

    #[test]
    fn astra_profile_prompt_resolves_for_automatic_explicit_and_inherited_routes() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "codex".to_string();
        settings.remote_stt.model_id = crate::url_security::ASTRA_MODEL.to_string();
        settings.astra_prompts.push(crate::settings::LLMPrompt {
            id: "global_astra".to_string(),
            name: "Global".to_string(),
            prompt: "Global Astra text".to_string(),
        });
        settings.astra_prompts.push(crate::settings::LLMPrompt {
            id: "meeting_astra".to_string(),
            name: "Meeting".to_string(),
            prompt: "Meeting Astra text".to_string(),
        });
        settings.astra_selected_prompt_id = Some("global_astra".to_string());
        settings.automatic_app_profiles_enabled = true;

        // Profile inheriting global Astra (Codex) with a saved preset override.
        let mut inherited_preset_profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_auto",
            "name": "Auto Profile",
            "language": "auto",
            "translate_to_english": false,
            "automatic_app_rules": ["exe:code.exe"],
            "astra_prompt_mode": "preset",
            "astra_prompt_id": "meeting_astra",
            "system_prompt": "Whisper only",
            "stt_prompt_override_enabled": true
        }))
        .unwrap();
        // Profile overriding model to OpenRouter Astra with custom text.
        let openrouter_custom_profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_router",
            "name": "Router Profile",
            "language": "auto",
            "translate_to_english": false,
            "stt_model_selection_override": {
                "provider": "remote_openai_compatible",
                "provider_preset": "openrouter",
                "model_id": crate::url_security::ROUTER_ASTRA_MODEL
            },
            "astra_prompt_mode": "custom",
            "astra_custom_prompt": "OpenRouter custom Astra prompt"
        }))
        .unwrap();
        // Profile overriding model to OpenAI Astra with Inherit mode.
        let openai_inherit_profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_openai",
            "name": "OpenAI Astra",
            "language": "auto",
            "translate_to_english": false,
            "stt_model_selection_override": {
                "provider": "remote_openai_compatible",
                "provider_preset": "openai",
                "model_id": crate::url_security::ASTRA_MODEL
            },
            "astra_prompt_mode": "inherit"
        }))
        .unwrap();
        settings.transcription_profiles.push(inherited_preset_profile.clone());
        settings.transcription_profiles.push(openrouter_custom_profile);
        settings.transcription_profiles.push(openai_inherit_profile);

        // Automatic profile selection via foreground app context resolves preset without mutating global settings.
        let app_context = crate::active_app::ActiveAppContext {
            window_title: "AivoRelay".to_string(),
            process_name: "Code.exe".to_string(),
            executable_path: String::new(),
        };
        let matched_id = crate::active_app::automatic_profile_id_for_context(
            &settings.transcription_profiles,
            &app_context,
        )
        .map(str::to_string);
        assert_eq!(matched_id.as_deref(), Some("profile_auto"));
        let auto_prepared = super::preview_transcribe_start_from_snapshot(
            settings.clone(),
            "transcribe",
            matched_id,
            Some(app_context),
        );
        assert!(auto_prepared.model_override_error.is_none());
        let auto_profile = auto_prepared
            .settings
            .transcription_profile(&auto_prepared.settings.active_profile_id);
        assert_eq!(
            crate::settings::resolve_remote_stt_prompt(&auto_prepared.settings, auto_profile).as_deref(),
            Some("Meeting Astra text")
        );
        // Global settings remain untouched.
        assert_eq!(settings.active_profile_id, "default");
        assert_eq!(settings.astra_selected_prompt_id.as_deref(), Some("global_astra"));

        // Explicit profile shortcut on OpenRouter Astra uses its custom text.
        let router_prepared = super::preview_transcribe_start_from_snapshot(
            settings.clone(),
            "transcribe_profile_router",
            None,
            None,
        );
        assert!(router_prepared.model_override_error.is_none());
        assert_eq!(router_prepared.settings.remote_stt.provider_preset, "openrouter");
        assert_eq!(
            crate::settings::resolve_remote_stt_prompt(
                &router_prepared.settings,
                router_prepared.settings.transcription_profile("profile_router"),
            )
            .as_deref(),
            Some("OpenRouter custom Astra prompt")
        );

        // Explicit profile shortcut on OpenAI Astra in Inherit mode uses global Astra prompt.
        let openai_prepared = super::preview_transcribe_start_from_snapshot(
            settings.clone(),
            "transcribe_profile_openai",
            None,
            None,
        );
        assert!(openai_prepared.model_override_error.is_none());
        assert_eq!(openai_prepared.settings.remote_stt.provider_preset, "openai");
        assert_eq!(
            crate::settings::resolve_remote_stt_prompt(
                &openai_prepared.settings,
                openai_prepared.settings.transcription_profile("profile_openai"),
            )
            .as_deref(),
            Some("Global Astra text")
        );

        // Deleting the referenced preset makes the automatic profile fall back safely to global.
        settings.astra_prompts.retain(|p| p.id != "meeting_astra");
        inherited_preset_profile.astra_prompt_id = Some("meeting_astra".to_string());
        assert_eq!(
            crate::settings::resolve_remote_stt_prompt(&settings, Some(&inherited_preset_profile))
                .as_deref(),
            Some("Global Astra text")
        );
    }

    #[test]
    fn early_vercel_gemini_release_requires_the_safe_streaming_case() {
        let safe = (true, "vercel", false, false, false, true);
        assert!(should_release_vercel_gemini_after_streamed_output(
            safe.0, safe.1, safe.2, safe.3, safe.4, safe.5
        ));

        for unsafe_case in [
            (false, "vercel", false, false, false, true),
            (true, "google", false, false, false, true),
            (true, "vercel", true, false, false, true),
            (true, "vercel", false, true, false, true),
            (true, "vercel", false, false, true, true),
            (true, "vercel", false, false, false, false),
        ] {
            assert!(!should_release_vercel_gemini_after_streamed_output(
                unsafe_case.0,
                unsafe_case.1,
                unsafe_case.2,
                unsafe_case.3,
                unsafe_case.4,
                unsafe_case.5,
            ));
        }
    }

    #[test]
    fn detached_gemini_delivery_skips_successor_lookup_but_honors_cancel() {
        let lookups = Cell::new(0);
        assert!(gemini_stream_operation_allows_delivery(
            true,
            || panic!("background delivery must not query the successor operation"),
            || { lookups.set(lookups.get() + 1); false },
        ));
        assert_eq!(lookups.get(), 1);
        assert!(!gemini_stream_operation_allows_delivery(true, || true, || true));
        assert!(!gemini_stream_operation_allows_delivery(
            false, || false, || panic!("stale operation must short-circuit cancellation lookup"),
        ));
    }

    #[test]
    fn background_gemini_text_stays_out_of_a_newer_session_and_is_reported_once() {
        let withheld = AtomicBool::new(false);
        let reports = Cell::new(0);
        let report = || reports.set(reports.get() + 1);
        assert!(gemini_background_output_may_continue(&withheld, || true, report));
        assert_eq!(reports.get(), 0);

        // A newer recording owns the session: nothing is typed, one notice.
        assert!(!gemini_background_output_may_continue(&withheld, || false, report));
        assert!(!gemini_background_output_may_continue(&withheld, || false, report));
        assert_eq!(reports.get(), 1);

        // Once incomplete, the rest stays out even after that recording ends.
        assert!(!gemini_background_output_may_continue(&withheld, || true, report));
        assert_eq!(reports.get(), 1);
    }

    #[test]
    fn gemini_hotkey_cutoff_respects_configured_delay_and_safety_bounds() {
        let mut settings = get_default_settings();
        settings.gemini_live_early_finalization_enabled = true;
        for (configured, expected) in [(0, 100), (99, 100), (100, 100), (500, 500), (5000, 5000), (u32::MAX, 5000)] {
            settings.gemini_live_early_finalization_delay_ms = configured;
            assert_eq!(
                gemini_early_finalization_delay(&settings, true, false, false, false, "transcribe"),
                Some(std::time::Duration::from_millis(expected)),
            );
        }
    }

    #[test]
    fn gemini_hotkey_cutoff_is_excluded_from_preview_errors_time_limit_and_live_monitor() {
        let mut settings = get_default_settings();
        settings.gemini_live_early_finalization_enabled = true;
        for (provider, preview, error, time_limit, binding) in [
            (false, false, false, false, "transcribe"),
            (true, true, false, false, "transcribe"),
            (true, false, true, false, "transcribe"),
            (true, false, false, true, "transcribe"),
            (true, false, false, false, LIVE_SOUND_TRANSCRIPTION_BINDING_ID),
        ] {
            assert!(gemini_early_finalization_delay(&settings, provider, preview, error, time_limit, binding).is_none());
        }
        settings.gemini_live_early_finalization_enabled = false;
        assert!(gemini_early_finalization_delay(&settings, true, false, false, false, "transcribe").is_none());
    }

    #[test]
    fn captured_app_title_wins_without_running_fallback_lookup() {
        let lookup_calls = Cell::new(0);
        let context = ActiveAppContext {
            window_title: "Initial editor window".to_string(),
            process_name: "Editor.exe".to_string(),
            executable_path: r"C:\Editor\Editor.exe".to_string(),
        };

        let title = resolve_active_app_window_title(Some(&context), true, || {
            lookup_calls.set(lookup_calls.get() + 1);
            Some("Later window".to_string())
        });

        assert_eq!(title, "Initial editor window");
        assert_eq!(lookup_calls.get(), 0);
    }

    #[test]
    fn disabled_app_lookup_returns_empty_without_touching_foreground_window() {
        let lookup_calls = Cell::new(0);

        let title = resolve_active_app_window_title(None, false, || {
            lookup_calls.set(lookup_calls.get() + 1);
            Some("AivoRelay".to_string())
        });

        assert!(title.is_empty());
        assert_eq!(lookup_calls.get(), 0);
    }

    #[test]
    fn legacy_lazy_app_lookup_runs_once_when_explicitly_allowed() {
        let lookup_calls = Cell::new(0);

        let title = resolve_active_app_window_title(None, true, || {
            lookup_calls.set(lookup_calls.get() + 1);
            Some("Foreground editor".to_string())
        });

        assert_eq!(title, "Foreground editor");
        assert_eq!(lookup_calls.get(), 1);
    }

    #[test]
    fn preview_restart_keeps_initial_profile_and_app_snapshot() {
        let mut settings = get_default_settings();
        settings.active_profile_id = "profile_selected_later".to_string();
        let context = ActiveAppContext {
            window_title: "Original document".to_string(),
            process_name: "Editor.exe".to_string(),
            executable_path: r"C:\Editor\Editor.exe".to_string(),
        };

        let prepared = preview_transcribe_start_from_snapshot(
            settings,
            "transcribe",
            Some("profile_initial".to_string()),
            Some(context.clone()),
        );

        assert_eq!(prepared.settings.active_profile_id, "profile_initial");
        assert_eq!(prepared.active_app_context, Some(context));
    }

    #[test]
    fn preview_restart_preserves_default_profile_snapshot() {
        let mut settings = get_default_settings();
        settings.active_profile_id = "profile_selected_later".to_string();

        let prepared =
            preview_transcribe_start_from_snapshot(settings, "transcribe", None, None);

        assert_eq!(prepared.settings.active_profile_id, "default");
        assert_eq!(prepared.active_app_context, None);
    }
}

fn is_openai_realtime_whisper_configured(settings: &AppSettings) -> bool {
    settings.remote_stt.provider_preset == REMOTE_STT_PRESET_OPENAI
        && OpenAiRealtimeWhisperManager::is_realtime_model(&settings.remote_stt.model_id)
}

fn is_openai_realtime_whisper_selected(settings: &AppSettings) -> bool {
    settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
        && is_openai_realtime_whisper_configured(settings)
}

fn should_use_openai_realtime_whisper_live(settings: &AppSettings) -> bool {
    is_openai_realtime_whisper_selected(settings)
        && !settings.openai_realtime_whisper_flatten_enabled
}

fn should_use_openai_realtime_whisper_for_live_sound(settings: &AppSettings) -> bool {
    is_openai_realtime_whisper_configured(settings)
        && !settings.openai_realtime_whisper_flatten_enabled
}

fn is_gemini_realtime_configured(settings: &AppSettings) -> bool {
    (settings.remote_stt.provider_preset == REMOTE_STT_PRESET_VERCEL
            || settings.remote_stt.provider_preset == REMOTE_STT_PRESET_GOOGLE)
        && GeminiRealtimeManager::is_realtime_model(&settings.remote_stt.model_id)
}

fn is_gemini_realtime_selected(settings: &AppSettings) -> bool {
    settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
        && is_gemini_realtime_configured(settings)
}

fn should_use_gemini_realtime_live(settings: &AppSettings) -> bool {
    is_gemini_realtime_selected(settings)
}

fn is_reson8_realtime_configured(settings: &AppSettings) -> bool {
    settings.remote_stt.provider_preset == REMOTE_STT_PRESET_RESON8
        && Reson8RealtimeManager::is_realtime_model(&settings.remote_stt.model_id)
}

fn is_reson8_realtime_selected(settings: &AppSettings) -> bool {
    settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
        && is_reson8_realtime_configured(settings)
}

fn should_use_reson8_realtime_live(settings: &AppSettings) -> bool {
    is_reson8_realtime_selected(settings)
}

const ELEVENLABS_PROVIDER_PRESET: &str = "elevenlabs";

fn is_elevenlabs_realtime_configured(settings: &AppSettings) -> bool {
    settings.remote_stt.provider_preset == ELEVENLABS_PROVIDER_PRESET
        && ElevenLabsRealtimeManager::is_realtime_model(&settings.remote_stt.model_id)
}

fn is_elevenlabs_realtime_selected(settings: &AppSettings) -> bool {
    settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
        && is_elevenlabs_realtime_configured(settings)
}

fn should_use_elevenlabs_realtime_live(settings: &AppSettings) -> bool {
    is_elevenlabs_realtime_selected(settings)
}

/// True when the live provider selected by `settings` already published a runtime error
/// for `operation_id` before requesting Stop, so stop paths must keep that feedback.
fn realtime_runtime_error_was_reported(
    app: &AppHandle,
    settings: &AppSettings,
    operation_id: u64,
) -> bool {
    (should_use_gemini_realtime_live(settings)
        && app
            .state::<Arc<GeminiRealtimeManager>>()
            .runtime_error_was_reported(Some(operation_id), None, None))
        || (should_use_reson8_realtime_live(settings)
            && app
                .state::<Arc<Reson8RealtimeManager>>()
                .runtime_error_was_reported_for_operation(operation_id))
        || (should_use_elevenlabs_realtime_live(settings)
            && app
                .state::<Arc<ElevenLabsRealtimeManager>>()
                .runtime_error_was_reported_for_operation(operation_id))
}

fn should_route_live_output_to_preview(settings: &AppSettings) -> bool {
    if !settings.soniox_live_preview_enabled {
        return false;
    }

    match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            settings.soniox_live_enabled
                && SonioxRealtimeManager::is_realtime_model(&settings.soniox_model)
        }
        TranscriptionProvider::RemoteDeepgram => {
            settings.deepgram_live_enabled
                && DeepgramRealtimeManager::is_realtime_model(&settings.deepgram_model)
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            should_use_openai_realtime_whisper_live(settings)
                || should_use_gemini_realtime_live(settings)
                || should_use_reson8_realtime_live(settings)
                || should_use_elevenlabs_realtime_live(settings)
        }
        _ => false,
    }
}

fn should_route_output_to_preview(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    if crate::webview_mode::webviews_disabled() {
        return false;
    }

    let explicit_preview_workflow = profile
        .map(|p| p.preview_output_only_enabled)
        .unwrap_or(settings.preview_output_only_enabled);

    if explicit_preview_workflow {
        return true;
    }

    // The global live preview window is not just visual: for live providers it
    // routes output through the preview workflow until stop/finalize.
    should_route_live_output_to_preview(settings)
}

fn should_route_output_to_preview_for_captured_profile(
    settings: &AppSettings,
    captured_profile_id: Option<&String>,
) -> bool {
    if crate::webview_mode::webviews_disabled() {
        return false;
    }

    let explicit_preview_workflow = captured_profile_id
        .and_then(|profile_id| settings.transcription_profile(profile_id))
        .map(|profile| profile.preview_output_only_enabled)
        .unwrap_or(settings.preview_output_only_enabled);

    if explicit_preview_workflow {
        return true;
    }

    should_route_live_output_to_preview(settings)
}

fn local_model_supports_native_streaming(app: &AppHandle, settings: &AppSettings) -> bool {
    if settings.transcription_provider != TranscriptionProvider::Local {
        return false;
    }

    app.state::<Arc<ModelManager>>()
        .get_model_info(&settings.selected_model)
        .map(|model| {
            matches!(model.engine_type, EngineType::TranscribeCpp) && model.supports_streaming
        })
        .unwrap_or(false)
}

fn native_streaming_live_output_enabled(settings: &AppSettings) -> bool {
    settings.transcription_provider == TranscriptionProvider::Local
        && !crate::managers::moonshine_streaming_shim::is_moonshine_streaming_hint(
            &settings.selected_model,
        )
        && settings
            .native_streaming_live_output_models
            .iter()
            .any(|model_id| model_id == &settings.selected_model)
}

pub(crate) fn should_use_native_local_streaming(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    binding_id: &str,
) -> bool {
    // Only dictation finalizes the stream; other actions transcribe the whole
    // recording and need the engine that a stream would hold.
    is_transcribe_binding_id(binding_id)
        && local_model_supports_native_streaming(app, settings)
        && (should_route_output_to_preview(settings, profile)
            || native_streaming_live_output_enabled(settings))
}

fn active_recording_settings_for_binding(
    app: &AppHandle,
    expected_binding_id: &str,
) -> Option<(u64, Option<String>, AppSettings)> {
    let state = app.state::<ManagedSessionState>();
    let guard = state.lock().ok()?;
    match &*guard {
        session_manager::SessionState::Recording {
            binding_id,
            operation_id,
            captured_profile_id,
            captured_settings,
            ..
        } if binding_id == expected_binding_id => {
            Some((*operation_id, captured_profile_id.clone(), captured_settings.clone()))
        }
        _ => None,
    }
}

fn should_use_local_preview_auto_flush(
    app: &AppHandle,
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    binding_id: &str,
) -> bool {
    binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
        && binding_id != NOTE_RECORD_BINDING_ID
        && settings.transcription_provider == TranscriptionProvider::Local
        && settings.local_preview_auto_flush_enabled
        && should_route_output_to_preview(settings, profile)
        && !local_model_supports_native_streaming(app, settings)
}

fn local_preview_auto_flush_interval(settings: &AppSettings) -> Duration {
    Duration::from_millis(
        settings
            .local_preview_auto_flush_interval_ms
            .clamp(1_000, 30_000),
    )
}

fn local_preview_auto_flush_overlap_samples(settings: &AppSettings) -> usize {
    let overlap_ms = u64::from(settings.local_preview_auto_flush_overlap_ms.clamp(0, 2_000));
    ((overlap_ms * 16_000) / 1_000) as usize
}

/// The recording whose last Preview fragment was cut with an overlap.
static LOCAL_PREVIEW_OVERLAPPED_OPERATION: AtomicU64 = AtomicU64::new(0);
/// Whether the newest fragment starts with audio of the one before it.
static LOCAL_PREVIEW_FLUSH_SHARES_AUDIO: AtomicBool = AtomicBool::new(false);

/// Fragments cut from one recording with an overlap repeat its last words.
fn preview_fragments_share_audio(operation_id: u64) -> bool {
    operation_id != 0
        && LOCAL_PREVIEW_OVERLAPPED_OPERATION.load(Ordering::Acquire) == operation_id
}

fn is_local_preview_auto_flush_current(binding_id: &str, generation: u64) -> bool {
    LOCAL_PREVIEW_AUTO_FLUSH
        .lock()
        .map(|runtime| {
            runtime
                .active_generations
                .get(binding_id)
                .copied()
                .map(|active| active == generation)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

fn start_local_preview_auto_flush(
    app: &AppHandle,
    binding_id: String,
    generation: u64,
    interval: Duration,
) {
    {
        let mut runtime = match LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            Ok(runtime) => runtime,
            Err(_) => return,
        };
        runtime.stop_timer(&binding_id);
        runtime.active_generations.insert(binding_id.clone(), generation);
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(interval).await;

            if !is_local_preview_auto_flush_current(&binding_id, generation) {
                return;
            }
            if session_manager::recording_operation_id(&app, &binding_id) != Some(generation) {
                if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
                    runtime.stop_timer_if_matches(&binding_id, generation);
                }
                return;
            }

            let _ = run_local_preview_flush(
                app.clone(),
                binding_id.clone(),
                generation,
                LOCAL_PREVIEW_AUTO_MIN_SAMPLES,
            )
            .await;
        }
    });
}

impl LocalPreviewAutoFlushRuntime {
    fn stop_timer(&mut self, binding_id: &str) {
        self.active_generations.remove(binding_id);
        self.sliding_lm_in_flight.remove(binding_id);
        self.sliding_lm_dirty.remove(binding_id);
        self.sliding_lm_states.remove(binding_id);
    }

    fn stop_timer_if_matches(&mut self, binding_id: &str, operation_id: u64) {
        if self.active_generations.get(binding_id) == Some(&operation_id) {
            self.stop_timer(binding_id);
        }
    }

    fn begin_flush(
        &mut self,
        binding_id: &str,
        operation_id: u64,
    ) -> Option<tokio::sync::oneshot::Sender<LocalFlushResult>> {
        if self.recovery_audio.get(binding_id).is_some_and(|(owner, _)| *owner == operation_id) {
            return None;
        }
        if self.recovery_audio.get(binding_id).is_some_and(|(owner, _)| *owner != operation_id) {
            self.recovery_audio.remove(binding_id);
        }
        if self.in_flight.get(binding_id).is_some_and(|(owner, _)| *owner == operation_id) {
            return None;
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.in_flight.insert(binding_id.to_string(), (operation_id, receiver));
        self.discarded_flushes.remove(binding_id);
        Some(sender)
    }

    /// Clear: a fragment still being transcribed must not come back afterwards.
    fn discard_flush(&mut self, binding_id: &str, operation_id: u64) {
        self.clear_recovery_audio(binding_id, operation_id);
        if self.in_flight.get(binding_id).is_some_and(|(owner, _)| *owner == operation_id) {
            self.discarded_flushes.insert(binding_id.to_string(), operation_id);
        }
    }

    fn retain_recovery_audio(&mut self, binding_id: &str, operation_id: u64, samples: Vec<f32>) {
        if samples.is_empty() || self.discarded_flushes.get(binding_id) == Some(&operation_id) {
            return;
        }
        self.recovery_audio.insert(binding_id.to_string(), (operation_id, samples));
    }

    fn take_recovery_audio(&mut self, binding_id: &str, operation_id: u64) -> Vec<f32> {
        match self.recovery_audio.remove(binding_id) {
            Some((owner, samples)) if owner == operation_id => samples,
            _ => Vec::new(),
        }
    }

    fn clear_recovery_audio(&mut self, binding_id: &str, operation_id: u64) {
        if self.recovery_audio.get(binding_id).is_some_and(|(owner, _)| *owner == operation_id) {
            self.recovery_audio.remove(binding_id);
        }
    }

    fn clear_recovery_audio_for_binding(&mut self, binding_id: &str) {
        self.recovery_audio.remove(binding_id);
    }

    fn has_recovery_audio(&self, binding_id: &str, operation_id: u64) -> bool {
        self.recovery_audio.get(binding_id).is_some_and(|(owner, samples)| {
            *owner == operation_id && !samples.is_empty()
        })
    }

    fn finish_flush(
        &mut self,
        owner: &session_manager::SessionState,
        binding_id: &str,
        operation_id: u64,
        sender: tokio::sync::oneshot::Sender<LocalFlushResult>,
        mut result: LocalFlushResult,
    ) -> Option<LocalFlushResult> {
        use session_manager::SessionState;
        if self.discarded_flushes.get(binding_id) == Some(&operation_id) {
            self.discarded_flushes.remove(binding_id);
            self.clear_recovery_audio(binding_id, operation_id);
            result = Ok(None);
        }
        // Stop owns the result even if it hasn't taken the receiver yet. After
        // timeout the receiver is gone and the worker has no publication path.
        if matches!(owner, SessionState::Processing { operation_id: current, .. }
            if *current == operation_id)
        {
            let _ = sender.send(result);
            return None;
        }
        self.take_flush(binding_id, operation_id)?;
        matches!(owner, SessionState::Recording { operation_id: current, .. }
            if *current == operation_id).then_some(result)
    }

    fn take_flush(&mut self, binding_id: &str, operation_id: u64) -> Option<PendingLocalFlush> {
        if self.in_flight.get(binding_id)?.0 != operation_id {
            return None;
        }
        self.in_flight.remove(binding_id).map(|(_, receiver)| receiver)
    }
}

async fn stop_and_drain_local_preview<T>(
    stop: impl std::future::Future<Output = Result<Option<T>, String>>,
    pending: Option<PendingLocalFlush>,
    timeout: Duration,
) -> Result<Option<(T, LocalFlushResult)>, String> {
    // Recorder flush drains its samples. Stop capture first, then commit that
    // missing prefix before transcribing the remaining tail.
    let Some(stopped) = stop.await? else {
        return Ok(None);
    };
    let result = match pending {
        None => Ok(None),
        Some(receiver) => match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Local preview flush was interrupted.".to_string()),
            Err(_) => Err("Timed out while waiting for local preview flush.".to_string()),
        },
    };
    Ok(Some((stopped, result)))
}

fn publish_local_preview_flush(
    app: &AppHandle,
    text: &str,
    shares_audio: bool,
) -> Option<(String, String)> {
    let existing = crate::managers::preview_output_mode::recording_prefix_text();
    let text = filter_local_preview_flush_text(&existing, text);
    if text.trim().is_empty() {
        return None;
    }
    let next_final = append_preview_text_with_overlap(&existing, &text, shares_audio);
    crate::managers::preview_output_mode::set_recording_prefix_text(app, next_final.clone());
    crate::overlay::emit_live_preview_update(app, &next_final, "");
    Some((next_final, text))
}

/// Clear also covers local audio recorded before it that is not in the Preview yet.
fn discard_unflushed_local_preview(app: &AppHandle) {
    let Some(binding_id) = crate::managers::preview_output_mode::get_state_payload().binding_id else {
        return;
    };
    let Some((operation_id, _, settings)) = active_recording_settings_for_binding(app, &binding_id) else {
        return;
    };
    // A native stream already holds that audio; Clear drops its text instead.
    if settings.transcription_provider != TranscriptionProvider::Local
        || app.state::<Arc<TranscriptionManager>>().is_streaming()
    {
        return;
    }
    if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
        runtime.discard_flush(&binding_id, operation_id);
    }
    if let Err(err) = app.state::<Arc<AudioRecordingManager>>()
        .flush_recording(&binding_id, operation_id, 0, 0)
        .map(|_| LOCAL_PREVIEW_OVERLAPPED_OPERATION.store(0, Ordering::Release))
    {
        warn!("Failed to drop the audio recorded before Clear: {}", err);
    }
}

async fn run_local_preview_flush(
    app: AppHandle,
    binding_id: String,
    operation_id: u64,
    min_samples: usize,
) -> Result<(), String> {
    // Admission and publication serialize with Recording -> Processing. Never hold
    // either lock while waiting for the recorder or running inference.
    let state = app.state::<ManagedSessionState>();
    let (sender, captured_profile_id, recording_settings) = {
        let owner = session_manager::lock_session_state(&state, "begin local preview flush");
        let session_manager::SessionState::Recording {
            operation_id: current, captured_profile_id, captured_settings, ..
        } = &*owner else { return Ok(()) };
        if *current != operation_id
            || captured_settings.transcription_provider != TranscriptionProvider::Local
        {
            return Ok(());
        }
        let Some(sender) = LOCAL_PREVIEW_AUTO_FLUSH.lock().ok()
            .and_then(|mut runtime| runtime.begin_flush(&binding_id, operation_id))
        else { return Ok(()) };
        (sender, captured_profile_id.clone(), captured_settings.clone())
    };

    let rm = app.state::<Arc<AudioRecordingManager>>();
    let cancel_generation = rm.cancel_generation();
    let overlap_samples = local_preview_auto_flush_overlap_samples(&recording_settings);
    let shares_audio = preview_fragments_share_audio(operation_id);
    let samples = match rm.flush_recording(
            &binding_id,
            operation_id,
            overlap_samples,
            min_samples,
        ) {
        Ok(Some(samples)) => samples,
        Ok(None) => Vec::new(),
        Err(message) => {
            let owner = session_manager::lock_session_state(&state, "finish failed local preview flush");
            let result = LOCAL_PREVIEW_AUTO_FLUSH.lock().ok().and_then(|mut runtime| {
                runtime.finish_flush(&owner, &binding_id, operation_id, sender, Err(message))
            });
            if let Some(Err(message)) = result {
                if crate::managers::preview_output_mode::is_active_for_binding(&binding_id) {
                    crate::managers::preview_output_mode::set_error(&app, Some(message));
                }
                if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
                    runtime.stop_timer_if_matches(&binding_id, operation_id);
                }
            }
            return Ok(());
        }
    };
    let result = if samples.is_empty() {
        Ok(None)
    } else {
        LOCAL_PREVIEW_FLUSH_SHARES_AUDIO.store(shares_audio, Ordering::Release);
        if overlap_samples > 0 {
            LOCAL_PREVIEW_OVERLAPPED_OPERATION.store(operation_id, Ordering::Release);
        }
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.retain_recovery_audio(&binding_id, operation_id, samples.clone());
        }
        // Observe cancellation across the recorder handoff without enabling
        // stopped-dictation Whisper chunking for this preview fragment.
        match Box::pin(perform_transcription_for_profile_with_retry_action(
            &app, samples, None, captured_profile_id.clone(), &recording_settings,
            false, false, Some(cancel_generation),
            None,
        )).await {
            TranscriptionOutcome::Success(text, _) => Ok(Some(text)),
            TranscriptionOutcome::Cancelled => Ok(None),
            TranscriptionOutcome::Error { message, .. } => Err(message),
        }
    };

    let owner = session_manager::lock_session_state(&state, "finish local preview flush");
    let Some(result) = LOCAL_PREVIEW_AUTO_FLUSH.lock().ok().and_then(|mut runtime| {
        runtime.finish_flush(&owner, &binding_id, operation_id, sender, result)
    }) else {
        return Ok(());
    };
    if !crate::managers::preview_output_mode::is_active_for_binding(&binding_id) {
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.clear_recovery_audio(&binding_id, operation_id);
        }
        return Ok(());
    }
    if matches!(result, Ok(Some(_))) {
        // Transcribed audio needs no recovery, even when it held no speech.
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.clear_recovery_audio(&binding_id, operation_id);
        }
    }
    let flush_error = result.as_ref().err().cloned();
    if flush_error.is_some() || min_samples == LOCAL_PREVIEW_MANUAL_MIN_SAMPLES {
        crate::managers::preview_output_mode::set_error(&app, flush_error.clone());
    }
    if flush_error.is_some() {
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.stop_timer_if_matches(&binding_id, operation_id);
        }
    }
    let published = match result {
        Ok(text) => text.and_then(|text| publish_local_preview_flush(
            &app, &text, shares_audio,
        )),
        Err(message) => return Err(message),
    };
    let recovery_audio_pending = LOCAL_PREVIEW_AUTO_FLUSH
        .lock()
        .ok()
        .is_some_and(|runtime| runtime.has_recovery_audio(&binding_id, operation_id));
    if recovery_audio_pending {
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.stop_timer_if_matches(&binding_id, operation_id);
        }
    }
    drop(owner);
    if let Some((next_final, text)) = published {
        maybe_schedule_sliding_lm_window(
            &app, binding_id, operation_id, recording_settings, captured_profile_id, next_final, text,
        );
    }
    Ok(())
}

fn normalized_preview_word(word: &str) -> String {
    // Keep signs, decimal separators and units. Stripping punctuation would
    // make "1.5" indistinguishable from "15" before overlap matching.
    if word.chars().any(char::is_numeric) {
        return word.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_lowercase();
    }
    word.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .map(|ch| if ch == 'ё' { 'е' } else { ch })
        .collect()
}

#[derive(Clone, Debug)]
struct PreviewWord {
    normalized: String,
    start: usize,
    end: usize,
}

fn preview_words(text: &str) -> Vec<PreviewWord> {
    let mut words = Vec::new();
    let mut word_start: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(start) = word_start.take() {
                let normalized = normalized_preview_word(&text[start..idx]);
                if !normalized.is_empty() {
                    words.push(PreviewWord {
                        normalized,
                        start,
                        end: idx,
                    });
                }
            }
        } else if word_start.is_none() {
            word_start = Some(idx);
        }
    }

    if let Some(start) = word_start {
        let normalized = normalized_preview_word(&text[start..]);
        if !normalized.is_empty() {
            words.push(PreviewWord {
                normalized,
                start,
                end: text.len(),
            });
        }
    }

    words
}

fn drop_preview_words(text: &str, words_to_drop: usize) -> &str {
    if words_to_drop == 0 {
        return text;
    }

    match preview_words(text).get(words_to_drop.saturating_sub(1)) {
        Some(word) => text[word.end..].trim_start(),
        None => "",
    }
}

pub(crate) fn preview_text_after_words<'a>(text: &'a str, seen: &str) -> &'a str {
    drop_preview_words(text, preview_words(seen).len())
}

/// The part of a complete transcription that follows text already typed by a
/// live stream. The two may differ slightly, so match by position, not wording.
fn undelivered_stream_text(complete: &str, delivered: &str) -> String {
    if let Some(rest) = complete.strip_prefix(delivered) {
        return rest.to_string();
    }
    let written_without_spaces = delivered.chars().any(|c| {
        matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF
            | 0x3040..=0x30FF | 0x3400..=0x9FFF | 0x20000..=0x3FFFF)
    });
    if written_without_spaces {
        let typed = delivered.chars().filter(|c| c.is_alphanumeric()).count();
        return complete.char_indices().filter(|(_, c)| c.is_alphanumeric()).nth(typed)
            .map_or_else(String::new, |(start, _)| complete[start..].to_string());
    }
    let rest = preview_text_after_words(complete, delivered);
    if rest.is_empty() || delivered.is_empty() || delivered.ends_with(char::is_whitespace) {
        rest.to_string()
    } else {
        format!(" {rest}")
    }
}

fn preview_word_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }

    let min_chars = a.chars().count().min(b.chars().count());
    if min_chars < 4 {
        return 0.0;
    }

    normalized_levenshtein(a, b)
}

fn fuzzy_preview_overlap_word_count(
    existing_words: &[PreviewWord],
    incoming_words: &[PreviewWord],
    shares_audio: bool,
) -> usize {
    let max_overlap = existing_words.len().min(incoming_words.len()).min(24);
    // Without shared audio, one or two equal words are most likely spoken twice.
    let min_overlap = if shares_audio { 1 } else { 3 };
    for overlap in (min_overlap..=max_overlap).rev() {
        let existing_tail = &existing_words[existing_words.len() - overlap..];
        let incoming_head = &incoming_words[..overlap];

        // Even a single changed digit can pass the average similarity test.
        if existing_tail.iter().zip(incoming_head).any(|(a, b)| {
            a.normalized != b.normalized
                && (a.normalized.chars().any(char::is_numeric)
                    || b.normalized.chars().any(char::is_numeric))
        }) {
            continue;
        }

        if existing_tail
            .iter()
            .zip(incoming_head)
            .all(|(a, b)| a.normalized == b.normalized)
        {
            return overlap;
        }

        if overlap < 3 {
            continue;
        }

        let mut total_score = 0.0;
        let mut weak_matches = 0usize;
        for (a, b) in existing_tail.iter().zip(incoming_head) {
            let score = preview_word_similarity(&a.normalized, &b.normalized);
            if score < 0.82 {
                weak_matches += 1;
            }
            total_score += score;
        }

        let average_score = total_score / overlap as f64;
        if weak_matches <= 1 && average_score >= 0.90 {
            return overlap;
        }
    }

    0
}

fn preview_text_ends_with_sentence_boundary(text: &str) -> bool {
    for ch in text.trim_end().chars().rev() {
        if is_preview_sentence_boundary_char(ch) {
            return true;
        }
        if matches!(ch, '"' | '\'' | ')' | ']' | '}' | '”' | '’') {
            continue;
        }
        return false;
    }

    false
}

fn uppercase_first_preview_letter(text: &str) -> String {
    for (idx, ch) in text.char_indices() {
        if matches!(ch, '"' | '\'' | '(' | '[' | '{' | '“' | '‘') {
            continue;
        }
        if !ch.is_alphabetic() {
            return text.to_string();
        }
        if !ch.is_lowercase() {
            return text.to_string();
        }

        let token_end = text[idx..]
            .char_indices()
            .find_map(|(offset, token_ch)| token_ch.is_whitespace().then_some(idx + offset))
            .unwrap_or(text.len());
        if text[idx + ch.len_utf8()..token_end]
            .chars()
            .any(char::is_uppercase)
        {
            return text.to_string();
        }

        let mut repaired = String::with_capacity(text.len());
        repaired.push_str(&text[..idx]);
        repaired.extend(ch.to_uppercase());
        repaired.push_str(&text[idx + ch.len_utf8()..]);
        return repaired;
    }

    text.to_string()
}

fn repair_preview_delta_capitalization(existing: &str, delta: &str) -> String {
    if preview_text_ends_with_sentence_boundary(existing) {
        uppercase_first_preview_letter(delta)
    } else {
        delta.to_string()
    }
}

fn append_preview_text_with_overlap(existing: &str, incoming: &str, shares_audio: bool) -> String {
    let incoming = incoming.trim();
    if incoming.is_empty() {
        return existing.to_string();
    }
    if existing.trim().is_empty() {
        return incoming.to_string();
    }

    let existing_words = preview_words(existing);
    let incoming_words = preview_words(incoming);
    let duplicate_words =
        fuzzy_preview_overlap_word_count(&existing_words, &incoming_words, shares_audio);

    let delta = drop_preview_words(incoming, duplicate_words).trim_start();
    if delta.is_empty() {
        return existing.to_string();
    }
    let delta = repair_preview_delta_capitalization(existing, delta);

    let mut merged = existing.trim_end().to_string();
    let needs_space = merged
        .chars()
        .last()
        .map(|ch| !ch.is_whitespace())
        .unwrap_or(false)
        && delta
            .chars()
            .next()
            .map(|ch| !ch.is_whitespace() && !matches!(ch, '.' | ',' | '!' | '?' | ';' | ':'))
            .unwrap_or(false);
    if needs_space {
        merged.push(' ');
    }
    merged.push_str(&delta);
    merged
}

struct LocalPreviewHallucinationTail {
    words: &'static [&'static str],
    require_context: bool,
}

const LOCAL_PREVIEW_HALLUCINATION_TAILS: &[LocalPreviewHallucinationTail] = &[
    LocalPreviewHallucinationTail {
        words: &["thank", "you"],
        require_context: true,
    },
    LocalPreviewHallucinationTail {
        words: &["thank", "you", "very", "much"],
        require_context: true,
    },
    LocalPreviewHallucinationTail {
        words: &["thanks", "for", "watching"],
        require_context: false,
    },
    LocalPreviewHallucinationTail {
        words: &["thank", "you", "for", "watching"],
        require_context: false,
    },
    LocalPreviewHallucinationTail {
        words: &["please", "subscribe"],
        require_context: false,
    },
    LocalPreviewHallucinationTail {
        words: &["like", "and", "subscribe"],
        require_context: false,
    },
    LocalPreviewHallucinationTail {
        words: &["dont", "forget", "to", "subscribe"],
        require_context: false,
    },
];

fn strip_local_preview_hallucination_tail_once(existing: &str, text: &str) -> Option<String> {
    let words = preview_words(text);
    for tail in LOCAL_PREVIEW_HALLUCINATION_TAILS {
        let tail_len = tail.words.len();
        if words.len() < tail_len {
            continue;
        }

        let tail_words = &words[words.len() - tail_len..];
        if tail_words
            .iter()
            .zip(tail.words)
            .any(|(word, expected)| word.normalized != *expected)
        {
            continue;
        }

        let tail_start = tail_words[0].start;
        let before_tail = text[..tail_start].trim_end();
        let has_context = !existing.trim().is_empty() || !before_tail.is_empty();
        if tail.require_context && !has_context {
            continue;
        }
        if !before_tail.is_empty() && !preview_text_ends_with_sentence_boundary(before_tail) {
            continue;
        }

        return Some(before_tail.to_string());
    }

    None
}

fn filter_local_preview_flush_text(existing: &str, incoming: &str) -> String {
    let mut filtered = incoming.trim().to_string();
    while let Some(next) = strip_local_preview_hallucination_tail_once(existing, &filtered) {
        if next == filtered {
            break;
        }
        filtered = next.trim().to_string();
    }

    filtered
}

fn apply_sliding_lm_template_vars(template: &str, context: &SlidingLmPromptContext) -> String {
    crate::settings::expand_template_vars_once(
        template,
        &[
            ("stable_context", &context.stable_context),
            ("editable_tail", &context.editable_tail),
            ("new_chunk", &context.new_chunk),
            ("current_preview", &context.current_preview),
            ("deterministic_notes", &context.deterministic_notes),
            ("language", &context.language),
            ("profile_name", &context.profile_name),
            ("current_app", &context.current_app),
        ],
        &context.custom_variables,
    )
}

fn split_preview_for_sliding_lm_window(
    text: &str,
    editable_tail_words: u16,
) -> SlidingLmWindowState {
    let words = preview_words(text);
    let editable_word_count = usize::from(editable_tail_words.clamp(20, 240));
    let editable_start_byte = if words.len() <= editable_word_count {
        0
    } else {
        words[words.len() - editable_word_count].start
    };
    let editable_start_char = text[..editable_start_byte].chars().count();

    let stable_context_full = text[..editable_start_byte].trim_end();
    let stable_context = trim_sliding_lm_stable_context(stable_context_full, 1_600);
    let editable_tail = text[editable_start_byte..].trim_start().to_string();

    SlidingLmWindowState {
        stable_context,
        editable_tail,
        current_preview: text.to_string(),
        editable_start_byte,
        editable_start_char,
    }
}

fn trim_sliding_lm_stable_context(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }

    let start = chars.len().saturating_sub(max_chars);
    chars[start..]
        .iter()
        .collect::<String>()
        .trim_start()
        .to_string()
}

fn changed_ranges_for_replacement(
    old_text: &str,
    new_text: &str,
    base_char_start: usize,
) -> Vec<crate::overlay::SonioxLivePreviewChangedRange> {
    let old_chars: Vec<char> = old_text.chars().collect();
    let new_chars: Vec<char> = new_text.chars().collect();
    if old_chars == new_chars {
        return Vec::new();
    }
    if new_chars.is_empty() {
        return vec![crate::overlay::SonioxLivePreviewChangedRange {
            start: base_char_start,
            end: base_char_start,
            deleted: true,
        }];
    }

    if old_chars.len().saturating_mul(new_chars.len()) > 1_000_000 {
        return changed_ranges_by_common_edges(&old_chars, &new_chars, base_char_start);
    }

    let n = old_chars.len();
    let m = new_chars.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old_chars[i] == new_chars[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut unchanged = vec![false; m];
    let mut deletion_marker_starts = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old_chars[i] == new_chars[j] {
            unchanged[j] = true;
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            deletion_marker_starts.push(j);
            i += 1;
        } else {
            j += 1;
        }
    }
    if i < n {
        deletion_marker_starts.push(m);
    }

    let mut ranges = Vec::new();
    let mut range_start: Option<usize> = None;
    for (idx, is_unchanged) in unchanged.iter().copied().enumerate() {
        if !is_unchanged && range_start.is_none() {
            range_start = Some(idx);
        } else if is_unchanged {
            if let Some(start) = range_start.take() {
                ranges.push(crate::overlay::SonioxLivePreviewChangedRange {
                    start: base_char_start + start,
                    end: base_char_start + idx,
                    deleted: false,
                });
            }
        }
    }
    if let Some(start) = range_start {
        ranges.push(crate::overlay::SonioxLivePreviewChangedRange {
            start: base_char_start + start,
            end: base_char_start + new_chars.len(),
            deleted: false,
        });
    }

    if ranges.is_empty() {
        deletion_marker_starts.sort_unstable();
        deletion_marker_starts.dedup();
        for start in deletion_marker_starts {
            ranges.push(crate::overlay::SonioxLivePreviewChangedRange {
                start: base_char_start + start.min(new_chars.len()),
                end: base_char_start + start.min(new_chars.len()),
                deleted: true,
            });
        }
    } else {
        deletion_marker_starts.sort_unstable();
        deletion_marker_starts.dedup();
        ranges.extend(deletion_marker_starts.into_iter().map(|start| {
            let start = base_char_start + start.min(new_chars.len());
            crate::overlay::SonioxLivePreviewChangedRange {
                start,
                end: start,
                deleted: true,
            }
        }));
    }

    ranges
}

fn changed_ranges_by_common_edges(
    old_chars: &[char],
    new_chars: &[char],
    base_char_start: usize,
) -> Vec<crate::overlay::SonioxLivePreviewChangedRange> {
    if new_chars.is_empty() {
        return Vec::new();
    }

    let prefix = common_prefix_char_count(old_chars, new_chars);
    let mut suffix = 0usize;
    while suffix + prefix < old_chars.len()
        && suffix + prefix < new_chars.len()
        && old_chars[old_chars.len() - 1 - suffix] == new_chars[new_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let start = prefix.min(new_chars.len().saturating_sub(1));
    let end = new_chars.len().saturating_sub(suffix).max(start + 1);
    vec![crate::overlay::SonioxLivePreviewChangedRange {
        start: base_char_start + start,
        end: base_char_start + end,
        deleted: false,
    }]
}

fn common_prefix_char_count(a: &[char], b: &[char]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(left, right)| left == right)
        .count()
}

fn sliding_lm_replacement(content: Option<String>, truncated: bool) -> Result<String, String> {
    // A replacement overwrites the entire editable tail, even for a partial answer.
    if truncated {
        return Err("Sliding LM response reached the output limit; keeping the original text.".to_string());
    }
    content.ok_or_else(|| "LLM response had no content.".to_string())
}

fn sanitize_sliding_lm_response(response: String, request: &SlidingLmRequest) -> Option<String> {
    let mut text = response
        .replace('\u{200B}', "")
        .replace('\u{200C}', "")
        .replace('\u{200D}', "")
        .replace('\u{FEFF}', "")
        .trim()
        .to_string();

    if text.starts_with("```") {
        let without_opening = text
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        text = without_opening
            .strip_suffix("```")
            .unwrap_or(&without_opening)
            .trim()
            .to_string();
    }

    let stable_prefix = request.stable_context.trim();
    if !stable_prefix.is_empty() {
        if let Some(stripped) = text.strip_prefix(stable_prefix) {
            text = stripped.trim_start().to_string();
        }
    }

    if text.trim().is_empty() {
        return None;
    }

    let response_chars = text.chars().count();
    let max_chars = request
        .editable_tail
        .chars()
        .count()
        .max(200)
        .saturating_mul(4)
        .saturating_add(1_000);
    if response_chars > max_chars {
        warn!(
            "Sliding LM Window response rejected: {} chars exceeds limit {}",
            response_chars, max_chars
        );
        return None;
    }

    Some(text)
}

fn update_sliding_lm_window_state(
    binding_id: &str,
    generation: u64,
    current_preview: &str,
    editable_tail_words: u16,
) -> Option<SlidingLmWindowState> {
    let state = split_preview_for_sliding_lm_window(current_preview, editable_tail_words);
    if state.editable_tail.trim().is_empty() {
        return None;
    }

    if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
        if runtime.active_generations.get(binding_id) != Some(&generation) {
            return None;
        }
        runtime
            .sliding_lm_states
            .insert(binding_id.to_string(), state.clone());
    }
    Some(state)
}

fn try_mark_sliding_lm_in_flight(binding_id: &str, generation: u64) -> bool {
    LOCAL_PREVIEW_AUTO_FLUSH
        .lock()
        .map(|mut runtime| {
            if runtime.active_generations.get(binding_id) != Some(&generation) {
                return false;
            }
            if runtime.sliding_lm_in_flight.contains(binding_id) {
                runtime.sliding_lm_dirty.insert(binding_id.to_string());
                false
            } else {
                runtime.sliding_lm_in_flight.insert(binding_id.to_string());
                runtime.sliding_lm_dirty.remove(binding_id);
                true
            }
        })
        .unwrap_or(false)
}

impl LocalPreviewAutoFlushRuntime {
    fn finish_sliding_lm_request(&mut self, binding_id: &str, generation: u64) -> bool {
        if self.active_generations.get(binding_id) != Some(&generation) {
            return false;
        }
        self.sliding_lm_in_flight.remove(binding_id);
        self.sliding_lm_dirty.remove(binding_id)
    }
}

fn build_sliding_lm_request_from_state(
    binding_id: String,
    generation: u64,
    settings: AppSettings,
    profile_id: Option<String>,
    state: SlidingLmWindowState,
    new_chunk: String,
    deterministic_notes: String,
) -> SlidingLmRequest {
    let current_app = peek_recording_app_context(&binding_id);

    SlidingLmRequest {
        binding_id,
        generation,
        settings,
        profile_id,
        stable_context: state.stable_context,
        editable_tail: state.editable_tail,
        current_preview: state.current_preview,
        editable_start_byte: state.editable_start_byte,
        editable_start_char: state.editable_start_char,
        new_chunk,
        deterministic_notes,
        current_app,
    }
}

fn maybe_schedule_sliding_lm_window(
    app: &AppHandle,
    binding_id: String,
    generation: u64,
    settings: AppSettings,
    profile_id: Option<String>,
    current_preview: String,
    new_chunk: String,
) {
    if !settings.soniox_live_preview_sliding_lm_window_enabled {
        return;
    }
    if settings
        .soniox_live_preview_sliding_lm_window_prompt
        .trim()
        .is_empty()
    {
        return;
    }

    let Some(state) = update_sliding_lm_window_state(
        &binding_id,
        generation,
        &current_preview,
        settings.soniox_live_preview_sliding_lm_window_tail_words,
    ) else {
        return;
    };

    if !try_mark_sliding_lm_in_flight(&binding_id, generation) {
        return;
    }

    let notes = "Deterministic local auto-flush appended this chunk after fuzzy overlap merging, capitalization repair, and local hallucination-tail filtering. Rewrite only the editable tail."
        .to_string();
    let request = build_sliding_lm_request_from_state(
        binding_id, generation, settings, profile_id, state, new_chunk, notes,
    );
    spawn_sliding_lm_request(app.clone(), request);
}

fn maybe_schedule_dirty_sliding_lm_window(app: AppHandle, binding_id: String, generation: u64) {
    if !is_local_preview_auto_flush_current(&binding_id, generation)
        || !is_recording_for_binding(&app, &binding_id)
    {
        return;
    }

    let Some((_, profile_id, settings)) = active_recording_settings_for_binding(&app, &binding_id)
    else {
        return;
    };
    if !settings.soniox_live_preview_sliding_lm_window_enabled {
        return;
    }

    let state = LOCAL_PREVIEW_AUTO_FLUSH
        .lock()
        .ok()
        .and_then(|runtime| runtime.sliding_lm_states.get(&binding_id).cloned());
    let Some(state) = state else {
        return;
    };
    if crate::managers::preview_output_mode::recording_prefix_text() != state.current_preview {
        return;
    }
    if !try_mark_sliding_lm_in_flight(&binding_id, generation) {
        return;
    }

    let request = build_sliding_lm_request_from_state(
        binding_id,
        generation,
        settings,
        profile_id,
        state,
        String::new(),
        "A newer deterministic local auto-flush arrived while the previous Sliding LM Window request was running. Use the latest editable tail."
            .to_string(),
    );
    spawn_sliding_lm_request(app, request);
}

fn spawn_sliding_lm_request(app: AppHandle, request: SlidingLmRequest) {
    tauri::async_runtime::spawn(async move {
        let binding_id = request.binding_id.clone();
        let generation = request.generation;
        if let Err(err) = run_sliding_lm_request(app.clone(), request).await {
            debug!("Sliding LM Window pass skipped/failed: {}", err);
        }
        let dirty = LOCAL_PREVIEW_AUTO_FLUSH.lock()
            .map(|mut runtime| runtime.finish_sliding_lm_request(&binding_id, generation))
            .unwrap_or(false);
        if dirty {
            maybe_schedule_dirty_sliding_lm_window(app, binding_id, generation);
        }
    });
}

async fn run_sliding_lm_request(app: AppHandle, request: SlidingLmRequest) -> Result<(), String> {
    // The first preview pass can claim the warm-up reserved for this recording.
    // Otherwise it waits for final processing to release the same CLI worker.
    let recording = session_manager::recording_operation_id(&app, &request.binding_id);
    if !is_local_preview_auto_flush_current(&request.binding_id, request.generation) {
        return Ok(());
    }

    let settings = &request.settings;
    let provider = settings
        .active_post_process_provider()
        .cloned()
        .ok_or_else(|| "No post-processing provider selected.".to_string())?;

    if provider.id == APPLE_INTELLIGENCE_PROVIDER_ID {
        return Err(
            "Apple Intelligence is not available for background Sliding LM Window passes."
                .to_string(),
        );
    }

    let profile = request
        .profile_id
        .as_ref()
        .filter(|id| id.as_str() != "default")
        .and_then(|profile_id| settings.transcription_profile(profile_id));
    let global_model = settings
        .post_process_models
        .get(&provider.id)
        .cloned()
        .unwrap_or_default();
    let model = profile
        .and_then(|p| {
            p.llm_model_override
                .as_ref()
                .filter(|model| !model.trim().is_empty())
        })
        .cloned()
        .unwrap_or(global_model);
    if model.trim().is_empty() {
        return Err(format!(
            "Provider '{}' has no model configured.",
            provider.id
        ));
    }

    let context = SlidingLmPromptContext {
        stable_context: request.stable_context.clone(),
        editable_tail: request.editable_tail.clone(),
        new_chunk: request.new_chunk.clone(),
        current_preview: request.current_preview.clone(),
        deterministic_notes: request.deterministic_notes.clone(),
        language: resolve_effective_language(&app, settings, profile),
        profile_name: resolve_profile_name(profile),
        current_app: request.current_app.clone(),
        custom_variables: settings.custom_prompt_variables.clone(),
    };
    let prompt = apply_sliding_lm_template_vars(
        &settings.soniox_live_preview_sliding_lm_window_prompt,
        &context,
    );


    let reasoning_config = crate::llm_client::ReasoningConfig::from_user_toggle(
        settings.post_process_reasoning_enabled,
        settings.post_process_reasoning_budget,
    );

    let completion = CompletionRequest {
        provider, model, system: None, user: prompt, reasoning: reasoning_config,
        feature: LlmFeature::PostProcessing, recording, profile: request.profile_id.clone(),
        stream: false, cancel: llm_dispatch::admit(&app),
    };
    let stale = async {
        while is_local_preview_auto_flush_current(&request.binding_id, request.generation) {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    let mut sink = llm_dispatch::Collect;
    let response = tokio::select! {
        biased;
        _ = stale => return Ok(()),
        result = llm_dispatch::complete(&app, settings, completion, &mut sink) => result,
    }.map_err(|error| error.to_string())?;
    let response = sliding_lm_replacement(response.content, response.truncated)?;

    let corrected_tail = sanitize_sliding_lm_response(response, &request)
        .ok_or_else(|| "LLM response was empty or too large.".to_string())?;
    apply_sliding_lm_result(&app, &request, corrected_tail);
    Ok(())
}

fn apply_sliding_lm_result(app: &AppHandle, request: &SlidingLmRequest, corrected_tail: String) {
    let state = app.state::<ManagedSessionState>();
    let owner = session_manager::lock_session_state(&state, "apply sliding LM result");
    if !matches!(&*owner, session_manager::SessionState::Recording { operation_id, .. }
        if *operation_id == request.generation)
        || !is_local_preview_auto_flush_current(&request.binding_id, request.generation)
    {
        return;
    }

    let current_preview = crate::managers::preview_output_mode::recording_prefix_text();
    let appended_suffix = if current_preview == request.current_preview {
        ""
    } else if let Some(suffix) = current_preview.strip_prefix(&request.current_preview) {
        suffix
    } else {
        // Clear or a manual edit invalidates this snapshot. Only an actual
        // newer flush marks it dirty, otherwise we'd resubmit it forever.
        return;
    };

    let prefix = &request.current_preview[..request.editable_start_byte];
    let final_text = format!("{}{}{}", prefix, corrected_tail, appended_suffix);
    let old_tail = &request.current_preview[request.editable_start_byte..];
    let changed_ranges =
        changed_ranges_for_replacement(old_tail, &corrected_tail, request.editable_start_char);
    if changed_ranges.is_empty() && corrected_tail == old_tail {
        return;
    }

    crate::managers::preview_output_mode::set_recording_prefix_text(app, final_text.clone());
    crate::overlay::emit_live_preview_update_with_changed_ranges(
        app,
        &final_text,
        "",
        request.editable_start_char,
        changed_ranges,
    );
    let _ = update_sliding_lm_window_state(
        &request.binding_id,
        request.generation,
        &final_text,
        request
            .settings
            .soniox_live_preview_sliding_lm_window_tail_words,
    );
}

#[cfg(test)]
mod local_preview_text_tests {
    use super::*;

    fn samples_for_secs(seconds: usize) -> usize {
        seconds * RECORDING_SAMPLE_RATE_HZ as usize
    }

    #[test]
    fn soniox_realtime_fallback_keeps_short_clips_on_websocket() {
        assert!(!should_use_soniox_async_file_for_realtime_fallback(
            samples_for_secs(19)
        ));
    }

    #[test]
    fn soniox_realtime_fallback_routes_long_clips_to_async_file_mode() {
        assert!(should_use_soniox_async_file_for_realtime_fallback(
            samples_for_secs(30)
        ));
    }

    #[test]
    fn soniox_long_audio_timeout_scales_from_duration() {
        assert_eq!(
            effective_soniox_timeout_seconds(30, samples_for_secs(19)),
            30
        );
        assert_eq!(
            effective_soniox_timeout_seconds(30, samples_for_secs(30)),
            90
        );
        assert_eq!(
            effective_soniox_timeout_seconds(30, samples_for_secs(60)),
            150
        );
        assert_eq!(
            effective_soniox_timeout_seconds(200, samples_for_secs(30)),
            200
        );
    }

    #[test]
    fn failed_stream_inserts_only_the_text_it_did_not_type() {
        for (complete, delivered, rest) in [
            ("one two three", "", "one two three"),
            ("one two three", "one two", " three"),
            ("One, two three.", "one two", " three."),
            ("One, two three.", "one two ", "three."),
            ("one two", "one two three", ""),
            ("你好，世界。再见", "你好世界", "再见"),
        ] {
            assert_eq!(undelivered_stream_text(complete, delivered), rest);
        }
    }

    #[test]
    fn soniox_timeout_replay_requires_reversible_output() {
        assert!(should_replay_soniox_live_timeout(
            "Timed out while waiting for Soniox live session completion",
            true,
            false,
            false,
        ));
        assert!(should_replay_soniox_live_timeout(
            "Soniox timeout",
            true,
            true,
            true,
        ));
        assert!(!should_replay_soniox_live_timeout(
            "Soniox timeout",
            true,
            false,
            true,
        ));
        assert!(!should_replay_soniox_live_timeout(
            "Soniox timeout",
            false,
            true,
            false,
        ));
        assert!(!should_replay_soniox_live_timeout(
            "Soniox WebSocket closed",
            true,
            true,
            false,
        ));
    }

    #[test]
    fn cancelled_soniox_replay_does_not_own_cleanup_for_replaced_or_idle_session() {
        assert!(operation_owns_session_cleanup(&processing(1), 1, false));
        assert!(!operation_owns_session_cleanup(&processing(1), 1, true));
        assert!(!operation_owns_session_cleanup(
            &session_manager::SessionState::Idle,
            1,
            false,
        ));
        assert!(!operation_owns_session_cleanup(&processing(2), 1, false));
        assert!(!operation_owns_session_cleanup(&processing(2), 1, true));
        assert!(operation_is_replaced(&processing(2), 1));
        assert!(!operation_is_replaced(&processing(1), 1));
        assert!(!operation_is_replaced(&session_manager::SessionState::Idle, 1));
    }

    #[test]
    fn filters_common_short_tail_and_repairs_cyrillic_capitalization() {
        let existing = "Это приводит к тому, что государство берет эти деньги и тратит.";
        let incoming = "это максимально неэффективно. Thank you.";

        let filtered = filter_local_preview_flush_text(existing, incoming);
        assert_eq!(filtered, "это максимально неэффективно.");
        assert_eq!(
            append_preview_text_with_overlap(existing, &filtered, true),
            "Это приводит к тому, что государство берет эти деньги и тратит. Это максимально неэффективно."
        );
    }

    #[test]
    fn fuzzy_overlap_drops_near_duplicate_boundary_text() {
        let existing = "государство берет эти деньги и тратит.";
        let incoming = "государство берёт эти деньги и тратит. Это максимально неэффективно.";

        assert_eq!(
            append_preview_text_with_overlap(existing, incoming, false),
            "государство берет эти деньги и тратит. Это максимально неэффективно."
        );
    }

    #[test]
    fn preview_overlap_keeps_changed_numbers_even_in_near_identical_phrases() {
        for shares_audio in [false, true] {
            for (old, new) in [
                ("12345", "12346"), ("1.5", "15"), ("1,5", "15"),
                ("-15", "15"), ("+15", "-15"), ("10%", "10"), ("A12345", "A12346"),
            ] {
                let existing = format!("order number {old}");
                let incoming = format!("order number {new} arrived");
                assert_eq!(
                    append_preview_text_with_overlap(&existing, &incoming, shares_audio),
                    format!("{existing} {incoming}"),
                );
            }
            assert_eq!(
                append_preview_text_with_overlap("order number 12345", "order number 12345, arrived", shares_audio),
                "order number 12345 arrived",
            );
        }
    }

    #[test]
    fn repeated_words_survive_between_fragments_that_share_no_audio() {
        assert_eq!(append_preview_text_with_overlap("five", "five two", false), "five five two");
        assert_eq!(append_preview_text_with_overlap("five", "five two", true), "five two");
    }

    #[test]
    fn keeps_standalone_thank_you_without_existing_context() {
        assert_eq!(
            filter_local_preview_flush_text("", "Thank you."),
            "Thank you."
        );
    }

    #[test]
    fn removes_watching_tail_even_without_existing_context() {
        assert_eq!(
            filter_local_preview_flush_text("", "Thanks for watching."),
            ""
        );
    }

    fn processing(operation_id: u64) -> session_manager::SessionState {
        session_manager::SessionState::Processing { binding_id: "dictate".into(), operation_id }
    }

    #[tokio::test]
    async fn shared_key_preroll_failed_in_flight_flush_is_recovered_once_and_next_capture_is_clean() {
        const FRAME_SAMPLES: usize = 480;
        let (flushed, stopped, next) =
            crate::audio_toolkit::audio::test_capture_shared_key_sequence();
        let expected_flushed = [vec![1.0; FRAME_SAMPLES], vec![2.0; FRAME_SAMPLES]].concat();
        assert_eq!(flushed, expected_flushed);

        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        runtime.retain_recovery_audio("dictate", 1, flushed);
        let pending = runtime.take_flush("dictate", 1);
        let drain = stop_and_drain_local_preview(
            async move { Ok(Some(stopped)) }, pending, Duration::from_secs(20),
        );
        tokio::pin!(drain);
        assert!(futures::poll!(&mut drain).is_pending());
        assert!(runtime.finish_flush(
            &processing(1), "dictate", 1, sender, Err("flush failed".into()),
        ).is_none());

        let (tail, flush_result) = drain.await.unwrap().unwrap();
        assert_eq!(flush_result, Err("flush failed".into()));
        let recovered = runtime.take_recovery_audio("dictate", 1);
        let expected_recovered = [
            vec![1.0; FRAME_SAMPLES], vec![2.0; FRAME_SAMPLES],
            vec![3.0; FRAME_SAMPLES], vec![4.0; FRAME_SAMPLES],
        ].concat();
        assert_eq!(prepend_local_preview_recovery(tail.clone(), recovered.clone()), expected_recovered);
        assert_eq!(runtime.take_recovery_audio("dictate", 1), Vec::<f32>::new());
        assert_eq!(prepend_local_preview_recovery(tail, recovered), expected_recovered);
        assert_eq!(next, vec![5.0; FRAME_SAMPLES]);
    }

    #[tokio::test(start_paused = true)]
    async fn local_flush_recovery_audio_arriving_after_stop_is_not_lost() {
        for expected_flush_result in [Err("transcription failed".into()), Ok(None)] {
            let runtime = std::rc::Rc::new(std::cell::RefCell::new(
                LocalPreviewAutoFlushRuntime::default(),
            ));
            let sender = runtime.borrow_mut().begin_flush("dictate", 1).unwrap();
            let pending = runtime.borrow_mut().take_flush("dictate", 1);
            let drain = stop_and_drain_local_preview(
                async { Ok(Some(vec![3.0, 4.0])) },
                pending,
                Duration::from_secs(20),
            );
            tokio::pin!(drain);
            assert!(futures::poll!(&mut drain).is_pending());

            // The flush drains a pre-roll prefix before stop, then retains it
            // after capture stops but before its error or empty result arrives.
            runtime
                .borrow_mut()
                .retain_recovery_audio("dictate", 1, vec![1.0, 2.0]);
            assert!(runtime.borrow_mut().finish_flush(
                &processing(1),
                "dictate",
                1,
                sender,
                expected_flush_result.clone(),
            ).is_none());

            let (tail, flush_result) = drain.await.unwrap().unwrap();
            assert_eq!(flush_result, expected_flush_result);
            let recovered = runtime.borrow_mut().take_recovery_audio("dictate", 1);
            assert_eq!(
                prepend_local_preview_recovery(tail, recovered),
                [1.0, 2.0, 3.0, 4.0],
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn local_flush_stop_captures_tail_before_waiting_and_keeps_prefix_once() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        runtime.active_generations.insert("dictate".into(), 1);
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        assert!(runtime.begin_flush("dictate", 1).is_none());
        runtime.stop_timer_if_matches("dictate", 1);
        let pending = runtime.take_flush("dictate", 1);
        let captured = std::cell::Cell::new(false);
        let stop = async {
            captured.set(true);
            Ok(Some("the final words."))
        };
        let drain = stop_and_drain_local_preview(stop, pending, Duration::from_secs(20));
        tokio::pin!(drain);
        assert!(futures::poll!(&mut drain).is_pending());
        assert!(captured.get());
        assert!(runtime.finish_flush(
            &processing(1), "dictate", 1, sender, Ok(Some("We saved".into())),
        ).is_none());
        let (tail, prefix) = drain.await.unwrap().unwrap();
        let prefix = prefix.unwrap().unwrap();
        assert_eq!(append_preview_text_with_overlap(&prefix, tail, true), "We saved the final words.");
        assert_eq!(append_preview_text_with_overlap(&prefix, "", true), "We saved");
        assert!(runtime.take_flush("dictate", 1).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn local_flush_error_between_stop_and_receiver_take_reaches_only_stop() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        assert!(runtime.finish_flush(
            &processing(1), "dictate", 1, sender, Err("failed".into()),
        ).is_none());
        let pending = runtime.take_flush("dictate", 1);
        let result = stop_and_drain_local_preview(
            async { Ok(Some("tail")) }, pending, Duration::from_secs(20),
        ).await;
        assert_eq!(result, Ok(Some(("tail", Err("failed".into())))));
    }

    #[tokio::test(start_paused = true)]
    async fn local_flush_timeout_drops_late_result_and_preserves_next_recording() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        let pending = runtime.take_flush("dictate", 1);
        let (tail, result) = stop_and_drain_local_preview(
            async { Ok(Some("tail")) }, pending, Duration::from_secs(20),
        ).await.unwrap().unwrap();
        assert_eq!(tail, "tail");
        assert!(result.unwrap_err().contains("Timed out"));
        assert!(sender.is_closed());
        let _next = runtime.begin_flush("dictate", 2).unwrap();
        assert!(runtime.finish_flush(
            &processing(2), "dictate", 1, sender, Ok(Some("stale".into())),
        ).is_none());
        assert!(runtime.take_flush("dictate", 2).is_some());
    }

    #[test]
    fn failed_local_flush_audio_is_retained_once_for_its_recording() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        runtime.retain_recovery_audio("dictate", 7, vec![1.0, 2.0]);

        assert!(runtime.begin_flush("dictate", 7).is_none());
        assert_eq!(runtime.take_recovery_audio("dictate", 7), [1.0, 2.0]);
        assert!(runtime.take_recovery_audio("dictate", 7).is_empty());
        assert!(runtime.take_recovery_audio("dictate", 8).is_empty());
    }

    #[test]
    fn recovered_flush_audio_precedes_the_unflushed_stop_tail() {
        assert_eq!(
            prepend_local_preview_recovery(vec![3.0, 4.0], vec![1.0, 2.0]),
            [1.0, 2.0, 3.0, 4.0],
        );
        assert_eq!(prepend_local_preview_recovery(vec![3.0], Vec::new()), [3.0]);
    }

    #[tokio::test(start_paused = true)]
    async fn local_flush_failed_stop_and_interrupted_worker_release_both_ends() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        let pending = runtime.take_flush("dictate", 1);
        assert!(stop_and_drain_local_preview(
            async { Ok(None::<()>) }, pending, Duration::from_secs(20),
        ).await.unwrap().is_none());
        assert!(sender.is_closed());

        drop(runtime.begin_flush("dictate", 2).unwrap());
        let pending = runtime.take_flush("dictate", 2);
        let (_, result) = stop_and_drain_local_preview(
            async { Ok(Some(())) }, pending, Duration::from_secs(20),
        ).await.unwrap().unwrap();
        assert!(result.unwrap_err().contains("interrupted"));
    }

    #[tokio::test]
    async fn local_preview_stop_capture_failure_is_propagated() {
        let result = stop_and_drain_local_preview(
            async { Err::<Option<()>, _>("capture failed".to_string()) },
            None,
            Duration::from_secs(20),
        )
        .await;
        assert_eq!(result, Err("capture failed".to_string()));
    }

    #[test]
    fn clear_discards_the_fragment_being_transcribed() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        runtime.discard_flush("dictate", 1);
        runtime.retain_recovery_audio("dictate", 1, vec![1.0]);
        assert!(!runtime.has_recovery_audio("dictate", 1));
        let owner = session_manager::SessionState::Processing { binding_id: "dictate".into(), operation_id: 1 };
        let mut pending = runtime.take_flush("dictate", 1).unwrap();
        assert!(runtime.finish_flush(&owner, "dictate", 1, sender, Ok(Some("old".into()))).is_none());
        assert_eq!(pending.try_recv(), Ok(Ok(None)));
        assert!(runtime.discarded_flushes.is_empty());
    }

    #[test]
    fn local_flush_cancel_and_immediate_restart_reject_stale_errors() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        let sender = runtime.begin_flush("dictate", 1).unwrap();
        runtime.active_generations.insert("dictate".into(), 2);
        let _next = runtime.begin_flush("dictate", 2).unwrap();
        runtime.stop_timer_if_matches("dictate", 1);
        assert_eq!(runtime.active_generations.get("dictate"), Some(&2));
        assert!(runtime.finish_flush(
            &session_manager::SessionState::Idle, "dictate", 1, sender, Err("old".into()),
        ).is_none());
        assert!(runtime.take_flush("dictate", 1).is_none());
        assert!(runtime.take_flush("dictate", 2).is_some());
    }

    #[test]
    fn stale_sliding_lm_completion_leaves_new_recording_and_queued_work_intact() {
        let mut runtime = LocalPreviewAutoFlushRuntime::default();
        runtime.active_generations.insert("dictate".into(), 2);
        runtime.sliding_lm_in_flight.insert("dictate".into());
        runtime.sliding_lm_dirty.insert("dictate".into());
        assert!(!runtime.finish_sliding_lm_request("dictate", 1));
        assert!(runtime.sliding_lm_in_flight.contains("dictate"));
        assert!(runtime.finish_sliding_lm_request("dictate", 2));
        assert!(!runtime.sliding_lm_in_flight.contains("dictate"));
        assert!(!runtime.finish_sliding_lm_request("dictate", 2));
    }

    #[test]
    fn sliding_lm_rejects_partial_replacements_even_with_nonempty_text() {
        let text = Some("First sentence.".to_string());
        assert!(sliding_lm_replacement(text.clone(), true).is_err());
        assert!(sliding_lm_replacement(None, false).is_err());
        assert_eq!(sliding_lm_replacement(text, false).unwrap(), "First sentence.");
    }

    #[test]
    fn sliding_lm_prompt_replaces_focused_variables() {
        let context = SlidingLmPromptContext {
            stable_context: "Stable sentence.".to_string(),
            editable_tail: "tail text".to_string(),
            new_chunk: "new chunk".to_string(),
            current_preview: "Stable sentence tail text".to_string(),
            deterministic_notes: "merged with overlap".to_string(),
            language: "en".to_string(),
            profile_name: "Default".to_string(),
            current_app: "Editor".to_string(),
            custom_variables: vec![
                crate::settings::CustomPromptVariable {
                    id: "v1".to_string(),
                    name: "style_rules".to_string(),
                    value: "Use ${new_chunk} literally".to_string(),
                    enabled: true,
                },
                crate::settings::CustomPromptVariable {
                    id: "v2".to_string(),
                    name: "off_var".to_string(),
                    value: "hidden".to_string(),
                    enabled: false,
                },
            ],
        };

        let rendered = apply_sliding_lm_template_vars(
            "${stable_context}|${editable_tail}|${new_chunk}|${current_preview}|${deterministic_notes}|${language}|${profile_name}|${current_app}|${style_rules}|[${off_var}]",
            &context,
        );

        assert_eq!(
            rendered,
            "Stable sentence.|tail text|new chunk|Stable sentence tail text|merged with overlap|en|Default|Editor|Use ${new_chunk} literally|[]"
        );
    }

    #[test]
    fn sliding_lm_template_preserves_placeholders_inside_inserted_values() {
        let context = SlidingLmPromptContext {
            stable_context: "Литерал ${language} \\ \"quoted\" $$".to_string(),
            editable_tail: String::new(),
            new_chunk: "${current_app}".to_string(),
            current_preview: String::new(),
            deterministic_notes: String::new(),
            language: "ru".to_string(),
            profile_name: "Default".to_string(),
            current_app: "Editor".to_string(),
            custom_variables: Vec::new(),
        };

        assert_eq!(
            apply_sliding_lm_template_vars(
                "${stable_context}|${new_chunk}|${unknown}|${unfinished",
                &context,
            ),
            "Литерал ${language} \\ \"quoted\" $$|${current_app}|${unknown}|${unfinished"
        );
    }

    #[test]
    fn sliding_lm_diff_highlights_inserted_and_replaced_text() {
        let ranges = changed_ranges_for_replacement("hello world", "Hello, world!", 3);

        assert!(ranges.iter().any(|range| range.start <= 3 && range.end > 3));
        assert!(ranges.iter().any(|range| range.start <= 8 && range.end > 8));
        assert!(ranges
            .iter()
            .any(|range| range.start <= 15 && range.end >= 16));
    }

    #[test]
    fn sliding_lm_diff_marks_nearby_text_for_deletion_only_change() {
        let ranges = changed_ranges_for_replacement("hello, world", "hello world", 0);

        assert_eq!(ranges.len(), 1);
        assert!(ranges[0].deleted);
        assert_eq!(ranges[0].start, 5);
        assert_eq!(ranges[0].end, 5);
    }
}

fn update_preview_text_for_output_mode(app: &AppHandle, text: &str, shares_audio: bool) {
    let next_final = append_preview_text_with_overlap(
        &crate::managers::preview_output_mode::recording_prefix_text(),
        text,
        shares_audio,
    );
    crate::managers::preview_output_mode::set_recording_prefix_text(app, next_final.clone());
    crate::overlay::emit_live_preview_update(app, &next_final, "");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewDeleteMode {
    DotOrComma,
    Dot,
    LastWord,
    LastChar,
}

fn is_preview_sentence_boundary_char(ch: char) -> bool {
    matches!(ch, '.' | '!' | '?' | '…')
}

fn is_preview_delete_boundary_char(ch: char, boundary: PreviewDeleteMode) -> bool {
    is_preview_sentence_boundary_char(ch)
        || matches!(boundary, PreviewDeleteMode::DotOrComma) && ch == ','
}

fn preview_boundary_end_indices(text: &str, boundary: PreviewDeleteMode) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut current_cluster_end: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        if is_preview_delete_boundary_char(ch, boundary) {
            current_cluster_end = Some(idx);
        } else if let Some(cluster_end) = current_cluster_end.take() {
            ends.push(cluster_end);
        }
    }

    if let Some(cluster_end) = current_cluster_end {
        ends.push(cluster_end);
    }

    ends
}

fn trim_preview_text_to_boundary(text: &str, boundary: PreviewDeleteMode) -> String {
    let trimmed = text.trim_end_matches(char::is_whitespace);
    if trimmed.is_empty() {
        return String::new();
    }

    let boundary_ends = preview_boundary_end_indices(trimmed, boundary);
    let ends_with_boundary = trimmed
        .chars()
        .last()
        .map(|ch| is_preview_delete_boundary_char(ch, boundary))
        .unwrap_or(false);

    let keep_boundary_idx = if ends_with_boundary {
        boundary_ends
            .len()
            .checked_sub(2)
            .and_then(|idx| boundary_ends.get(idx).copied())
    } else {
        boundary_ends.last().copied()
    };

    let Some(keep_boundary_idx) = keep_boundary_idx else {
        return String::new();
    };

    let boundary_char_len = trimmed[keep_boundary_idx..]
        .chars()
        .next()
        .map(|ch| ch.len_utf8())
        .unwrap_or(0);
    if boundary_char_len == 0 {
        return String::new();
    }

    let kept = &trimmed[..keep_boundary_idx + boundary_char_len];
    if kept.is_empty() {
        String::new()
    } else {
        format!("{} ", kept)
    }
}

fn trim_preview_text_last_word(text: &str) -> String {
    let trimmed = text.trim_end_matches(char::is_whitespace);
    if trimmed.is_empty() {
        return String::new();
    }

    let mut last_non_whitespace_start: Option<usize> = None;
    for (idx, ch) in trimmed.char_indices().rev() {
        if !ch.is_whitespace() {
            last_non_whitespace_start = Some(idx);
            continue;
        }
        if last_non_whitespace_start.is_some() {
            let kept = trimmed[..idx].trim_end_matches(char::is_whitespace);
            return if kept.is_empty() {
                String::new()
            } else {
                format!("{} ", kept)
            };
        }
    }

    String::new()
}

fn trim_preview_text_last_char(text: &str) -> String {
    // Trim trailing whitespace first, then drop exactly one Unicode scalar.
    let trimmed = text.trim_end_matches(char::is_whitespace);
    if trimmed.is_empty() {
        return String::new();
    }
    let mut chars = trimmed.chars();
    chars.next_back(); // drop the last char
    let kept = chars.as_str().trim_end_matches(char::is_whitespace);
    if kept.is_empty() {
        String::new()
    } else {
        format!("{} ", kept)
    }
}

fn trim_preview_text(text: &str, mode: PreviewDeleteMode) -> String {
    match mode {
        PreviewDeleteMode::DotOrComma | PreviewDeleteMode::Dot => {
            trim_preview_text_to_boundary(text, mode)
        }
        PreviewDeleteMode::LastWord => trim_preview_text_last_word(text),
        PreviewDeleteMode::LastChar => trim_preview_text_last_char(text),
    }
}

fn maybe_arm_decapitalize_after_preview_delete(
    app: &AppHandle,
    mode: PreviewDeleteMode,
    preview_is_realtime: bool,
    did_delete: bool,
) {
    if !matches!(
        mode,
        PreviewDeleteMode::LastWord | PreviewDeleteMode::LastChar
    ) || !did_delete
    {
        return;
    }

    let settings = get_settings(app);
    if !settings.text_replacement_decapitalize_after_edit_key_enabled {
        return;
    }

    crate::text_replacement_decapitalize::mark_edit_key_pressed(
        settings.text_replacement_decapitalize_timeout_ms,
        !preview_is_realtime,
    );
}

/// Text the running live session has returned so far, before any Preview edit.
fn live_session_text(app: &AppHandle) -> Option<String> {
    app.state::<Arc<SonioxRealtimeManager>>().session_text()
        .or_else(|| app.state::<Arc<DeepgramRealtimeManager>>().session_text())
        .or_else(|| app.state::<Arc<OpenAiRealtimeWhisperManager>>().session_text())
        .or_else(|| app.state::<Arc<GeminiRealtimeManager>>().session_text())
        .or_else(|| app.state::<Arc<Reson8RealtimeManager>>().session_text())
        .or_else(|| app.state::<Arc<ElevenLabsRealtimeManager>>().session_text())
        .or_else(|| app.state::<Arc<TranscriptionManager>>().stream_session_text())
}

fn replace_preview_text_for_output_mode(app: &AppHandle, text: &str) {
    crate::managers::preview_output_mode::set_recording_prefix_text(app, text.to_string());
    crate::overlay::emit_live_preview_update(app, text, "");
}

// A retained result owns no recording and must never resolve to a shortcut.
const AI_REPLACE_RESULT_PREVIEW: &str = "ai_replace_result";

fn retained_preview_busy(binding_id: &str, idle: bool) -> bool {
    binding_id == AI_REPLACE_RESULT_PREVIEW && !idle
}

fn check_retained_preview_idle(app: &AppHandle, binding_id: &str) -> Result<(), String> {
    if retained_preview_busy(binding_id, session_manager::is_idle(app)) {
        let message = "Finish the current recording or processing before using this preview.".to_string();
        crate::managers::preview_output_mode::set_error(app, Some(message.clone()));
        return Err(message);
    }
    Ok(())
}

pub(crate) fn show_retained_live_output_preview(
    app: &AppHandle,
    text: String,
    binding_id: String,
    profile_id: Option<String>,
    output_settings: crate::settings::ResolvedOutputSettings,
) {
    if text.is_empty() { return; }
    crate::overlay::begin_live_preview_session();
    crate::overlay::reset_live_preview(app);
    crate::managers::preview_output_mode::activate_session(app, binding_id, profile_id,
        None, false, String::new(), output_settings);
    crate::managers::preview_output_mode::set_recording(app, false);
    replace_preview_text_for_output_mode(app, &text);
    crate::overlay::show_live_preview_window(app);
}

fn current_preview_buffer_text() -> String {
    let state = crate::overlay::get_live_preview_state();
    format!("{}{}", state.final_text, state.interim_text)
}

fn current_preview_final_text() -> String {
    crate::overlay::get_live_preview_state().final_text
}

fn current_preview_interim_text() -> String {
    crate::overlay::get_live_preview_state().interim_text
}

fn is_timeout_error_message(err: &str) -> bool {
    let normalized = err.to_ascii_lowercase();
    normalized.contains("timed out") || normalized.contains("timeout")
}

fn should_replay_soniox_live_timeout(
    err: &str,
    is_soniox: bool,
    preview_output_only_enabled: bool,
    had_stream_output: bool,
) -> bool {
    is_soniox
        && is_timeout_error_message(err)
        && (preview_output_only_enabled || !had_stream_output)
}

/// Keeps the audio of a failed live dictation in History so it can be retried.
async fn save_failed_live_dictation(
    app: &AppHandle,
    binding_id: &str,
    samples: &[f32],
    post_process_requested: bool,
) {
    if !is_transcribe_binding_id(binding_id) {
        return;
    }
    if let Some(file_name) = save_recording_wav_for_history(app, samples).await {
        save_failed_transcription_entry(app, file_name, post_process_requested);
    }
}

fn handle_live_transcription_failure_after_stop(
    app: &AppHandle,
    binding_id: &str,
    message: String,
    shown_in_overlay: bool,
    preview_output_only_enabled: bool,
    recording_operation_id: u64,
    streaming_clipboard_timeout_ms: u64,
) {
    if !shown_in_overlay {
        let _ = app.emit("remote-stt-error", message.clone());
        crate::plus_overlay_state::handle_transcription_error(app, &message);
    }

    if preview_output_only_enabled {
        close_preview_output_mode_workflow(app, true);
    } else {
        end_streaming_paste_session_after_output_queue(
            app,
            recording_operation_id,
            streaming_clipboard_timeout_ms,
        );
    }

    if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
        crate::managers::live_sound_transcription::set_error(app, Some(message));
        crate::managers::live_sound_transcription::finish_session(app);
    }
}

fn should_suppress_preview_timeout_error(err: &str) -> bool {
    if !is_timeout_error_message(err) {
        return false;
    }

    current_preview_buffer_text().trim()
        == crate::managers::preview_output_mode::recording_prefix_text().trim()
}

fn preview_has_new_output() -> bool {
    current_preview_buffer_text().trim()
        != crate::managers::preview_output_mode::recording_prefix_text().trim()
}

fn is_short_dictation_tap(recording_elapsed: Duration, threshold_ms: u32) -> bool {
    recording_elapsed < Duration::from_millis(u64::from(threshold_ms.min(5000)))
}

fn should_cancel_live_quick_stop_without_finalize(
    recording_elapsed: Duration,
    quick_tap_threshold_ms: u32,
    preview_output_only_enabled: bool,
    had_stream_output: bool,
) -> bool {
    if !is_short_dictation_tap(recording_elapsed, quick_tap_threshold_ms) {
        return false;
    }

    if had_stream_output {
        return false;
    }

    !preview_output_only_enabled || !preview_has_new_output()
}

fn drop_preview_recording_without_finalize(
    app: &AppHandle,
    binding_id: &str,
) -> Result<(), String> {
    crate::recording_auto_stop::cancel_auto_stop_timer(app);
    crate::recording_silence_auto_stop::cancel_silence_auto_stop(app);

    let Some(session) = crate::session_manager::take_session_if_matches(app, binding_id) else {
        return Err("No active recording session to drop.".to_string());
    };

    session.finish();
    let _ = take_recording_app_context(binding_id);

    let rm = app.state::<Arc<AudioRecordingManager>>();
    rm.cancel_recording();
    rm.clear_stream_frame_callback();

    let _ = take_stream_chunk_processor(binding_id);
    let _ = take_soniox_stream_emitted(binding_id);
    let _ = take_deepgram_stream_emitted(binding_id);
    let _ = take_openai_realtime_whisper_stream_emitted(binding_id);
    let _ = take_reson8_stream_emitted(binding_id);
    let _ = take_elevenlabs_stream_emitted(binding_id);

    app.state::<Arc<SonioxRealtimeManager>>().cancel();
    app.state::<Arc<DeepgramRealtimeManager>>().cancel();
    app.state::<Arc<OpenAiRealtimeWhisperManager>>().cancel();
    app.state::<Arc<GeminiRealtimeManager>>().cancel();
    app.state::<Arc<Reson8RealtimeManager>>().cancel();
    app.state::<Arc<ElevenLabsRealtimeManager>>().cancel();

    utils::hide_recording_overlay(app);
    change_tray_icon(app, TrayIconState::Idle);
    Ok(())
}

async fn preview_delete_action(app: AppHandle, mode: PreviewDeleteMode) -> Result<(), String> {
    let state = crate::managers::preview_output_mode::get_state_payload();
    if !state.active {
        return Err("Output to Preview workflow is not active.".to_string());
    }
    if state.processing_llm {
        return Err("LLM processing is already running.".to_string());
    }

    let binding_id = state.binding_id.ok_or_else(|| {
        "No active transcription binding for Output to Preview workflow.".to_string()
    })?;

    check_retained_preview_idle(&app, &binding_id)?;
    let was_recording = is_recording_for_binding(&app, &binding_id);
    // LastChar only trims finalized text — never interrupt an active recording session.
    if was_recording && mode != PreviewDeleteMode::LastChar {
        let interim_visible = !current_preview_interim_text().trim().is_empty();
        crate::managers::preview_output_mode::set_recording(&app, false);
        crate::managers::preview_output_mode::set_error(&app, None);

        if interim_visible {
            stop_transcribe_binding_from_preview(&app, &binding_id)?;

            if !wait_for_session_idle(&app, Duration::from_secs(20)).await {
                let err = "Timed out while finalizing active recording.".to_string();
                crate::managers::preview_output_mode::set_error(&app, Some(err.clone()));
                return Err(err);
            }
        } else if let Err(err) = drop_preview_recording_without_finalize(&app, &binding_id) {
            crate::managers::preview_output_mode::set_error(&app, Some(err.clone()));
            return Err(err);
        }
    }

    let session_text = if was_recording && mode == PreviewDeleteMode::LastChar {
        live_session_text(&app)
    } else {
        None
    };
    let current_text = if session_text.is_some() {
        current_preview_final_text()
    } else {
        current_preview_buffer_text()
    };
    let next_text = trim_preview_text(&current_text, mode);
    if let Some(session_text) = session_text {
        crate::managers::preview_output_mode::edit_live_session(&app, &next_text, session_text);
        crate::overlay::emit_live_preview_update(&app, &next_text, &current_preview_interim_text());
    } else {
        replace_preview_text_for_output_mode(&app, &next_text);
    }
    maybe_arm_decapitalize_after_preview_delete(
        &app,
        mode,
        state.is_realtime,
        next_text != current_text,
    );
    crate::managers::preview_output_mode::set_error(&app, None);

    // Deleting one character never stopped the recording.
    if was_recording
        && mode != PreviewDeleteMode::LastChar
        && crate::managers::preview_output_mode::is_active_for_binding(&binding_id)
    {
        let use_push_to_talk = match start_transcribe_binding_from_preview(&app, &binding_id) {
            Ok(use_push_to_talk) => use_push_to_talk,
            Err(err) => {
                crate::managers::preview_output_mode::set_error(&app, Some(err.clone()));
                return Err(err);
            }
        };
        if !use_push_to_talk {
            let toggle_state_manager = app.state::<ManagedToggleState>();
            let mut states = match toggle_state_manager.lock() {
                Ok(states) => states,
                Err(poisoned) => {
                    warn!(
                        "Toggle state lock poisoned while resuming preview binding '{}'; recovering",
                        binding_id
                    );
                    poisoned.into_inner()
                }
            };
            states.active_toggles.insert(binding_id, true);
        }
    }

    Ok(())
}

fn before_dictation_final_output(app: &AppHandle, text: &str) {
    crate::text_output_hooks::before_final_text_output(
        app,
        crate::text_output_hooks::FinalTextOutput {
            source: crate::text_output_hooks::FinalTextOutputSource::Dictation,
            text,
        },
    );
}

/// Preview text leaves the Preview only by pasting it. `PasteMethod::None`
/// reports success without delivering anything, after which the Preview would
/// be cleared, so insertion is refused while the text is still there.
fn preview_insert_refusal(paste_method: crate::settings::PasteMethod) -> Option<&'static str> {
    (paste_method == crate::settings::PasteMethod::None).then_some(
        "Insert is unavailable because this profile's paste method is None. Copy the text from Preview or choose another paste method.",
    )
}

async fn paste_preview_buffer_to_target(
    app: &AppHandle,
    text: String,
    operation_stamp: Option<OperationStamp>,
) -> Result<bool, String> {
    if text.trim().is_empty() {
        return Ok(true);
    }
    if operation_stamp.is_some_and(|stamp| !stamp.is_current(app) || stamp.was_cancelled(app)) {
        return Ok(false);
    }
    if let Some(reason) = crate::managers::preview_output_mode::output_settings()
        .and_then(|settings| preview_insert_refusal(settings.paste_method))
    {
        crate::managers::preview_output_mode::set_error(app, Some(reason.to_string()));
        return Err(reason.to_string());
    }

    before_dictation_final_output(app, &text);

    // Avoid pasting back into the preview window itself after an action click.
    crate::overlay::hide_live_preview_window(app);
    tokio::time::sleep(Duration::from_millis(90)).await;
    if operation_stamp.is_some_and(|stamp| !stamp.is_current(app) || stamp.was_cancelled(app)) {
        return Ok(false);
    }

    let ah_for_paste = app.clone();
    let output_settings = crate::managers::preview_output_mode::output_settings()
        .ok_or_else(|| "The preview output settings are no longer available".to_string())?;
    let output_timeout_ms = output_settings.timeout_ms();
    let paste_result = run_output_task_sync_with_result(output_settings.paste_method, output_timeout_ms, move || {
        if operation_stamp.is_some_and(|stamp| stamp.was_cancelled(&ah_for_paste)) {
            return Ok(false);
        }
        let pasted = utils::paste_with_output_settings(text, ah_for_paste.clone(), &output_settings,
            || crate::managers::preview_output_mode::get_state_payload().active
                && operation_stamp.is_none_or(|stamp| !stamp.was_cancelled(&ah_for_paste)))?;
        if pasted { play_result_ready_sound(&ah_for_paste); }
        Ok(pasted)
    })
    .and_then(|result: Result<bool, String>| result);

    match paste_result {
        Ok(pasted) => {
            if !pasted && crate::managers::preview_output_mode::get_state_payload().active {
                finish_dictation_paste_result(Ok(false), true,
                    operation_stamp.is_some_and(|stamp| stamp.was_cancelled(app)),
                    |error| crate::managers::preview_output_mode::set_error(app, Some(error.to_string())));
                crate::overlay::show_live_preview_window(app);
            }
            Ok(pasted)
        }
        Err(err) => {
            warn!("Preview paste failed: {}", err);
            crate::managers::preview_output_mode::set_error(app, Some(err.clone()));
            crate::overlay::show_live_preview_window(app);
            Err(err)
        }
    }
}

async fn finalize_preview_workflow_after_stop(
    app: &AppHandle,
    text: String,
    operation_stamp: OperationStamp,
) -> Result<(), String> {
    if !operation_stamp.is_current(app) || operation_stamp.was_cancelled(app) {
        return Ok(());
    }

    // Keep the delivered version available for retry if insertion is interrupted.
    replace_preview_text_for_output_mode(app, &text);
    if !text.trim().is_empty() {
        let paste_result = paste_preview_buffer_to_target(app, text, Some(operation_stamp)).await;
        if operation_stamp.is_current(app) && !operation_stamp.was_cancelled(app) {
            stop_preview_processing_before_insert(app);
        }
        if !paste_result? {
            return Ok(());
        }
    }
    if !operation_stamp.is_current(app) || operation_stamp.was_cancelled(app) {
        return Ok(());
    }
    close_preview_output_mode_workflow(app, true);
    Ok(())
}

fn should_show_preview_processing_before_insert(
    settings: &AppSettings,
    profile_id: Option<&str>,
    transcription: &str,
    preview_output_only_enabled: bool,
    invoked_from_preview_action: bool,
) -> bool {
    if !preview_output_only_enabled || invoked_from_preview_action {
        return false;
    }

    let profile = profile_id
        .filter(|id| *id != "default")
        .and_then(|id| settings.transcription_profile(id));
    resolve_history_post_process_requested(settings, profile)
        && short_dictation_post_process_skip(
            settings,
            &text_for_post_process_length_check(settings, transcription),
            false,
        )
        .is_none()
}

fn start_preview_processing_before_insert(app: &AppHandle) {
    crate::managers::preview_output_mode::set_error(app, None);
    crate::managers::preview_output_mode::set_processing_llm(app, true);
}

fn stop_preview_processing_before_insert(app: &AppHandle) {
    crate::managers::preview_output_mode::set_processing_llm(app, false);
}

fn fail_preview_processing_before_insert(app: &AppHandle, message: String) {
    stop_preview_processing_before_insert(app);
    crate::managers::preview_output_mode::set_error(app, Some(message));
}

fn run_output_task_sync_with_result<F, T>(
    method: crate::settings::PasteMethod,
    timeout_ms: u64,
    f: F,
) -> Result<T, String>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    if !cfg!(target_os = "linux") || method != crate::settings::PasteMethod::ExternalScript {
        return crate::output_dispatch::run_sync(timeout_ms, f);
    }
    // A Linux external script that outlives the wait is stopped instead of
    // delivering late.
    let (tx, rx) = std::sync::mpsc::channel::<T>();
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    crate::output_dispatch::run_cancellable(Arc::clone(&cancelled), move || {
        let _ = tx.send(f());
    })?;

    rx.recv_timeout(Duration::from_millis(timeout_ms)).map_err(|err| {
        cancelled.store(true, Ordering::Release);
        format!("Timed out waiting for output task: {}", err)
    })
}

/// Opens the clipboard session on the output worker, ahead of the chunks queued
/// after it. Recording start can run on the main thread, which must not wait for
/// the clipboard lock while a queued paste holds it.
fn queue_streaming_paste_session_begin(app: &AppHandle, operation_id: u64) {
    let app = app.clone();
    if let Err(error) = crate::output_dispatch::run(move || {
        if let Err(error) = crate::clipboard::begin_streaming_paste_session(&app, operation_id) {
            warn!("Failed to begin streaming clipboard session: {}", error);
        }
    }) {
        warn!("Failed to queue streaming clipboard session: {}", error);
    }
}

/// Restores the clipboard after a live session failed to start, behind any
/// output queued before it.
fn queue_streaming_paste_session_end(app: &AppHandle, operation_id: u64) {
    let app = app.clone();
    if let Err(error) = crate::output_dispatch::run(move || {
        let _ = crate::clipboard::end_streaming_paste_session_if_matches(&app, operation_id);
    }) {
        warn!("Failed to queue streaming clipboard restore: {}", error);
    }
}

/// Queue clipboard restoration behind every previously queued paste and wait
/// for it to run. Even if the wait times out, the restoration
/// closure remains queued after those pastes, so it cannot race ahead of a
/// delayed Ctrl+V and make it insert the user's old clipboard contents.
fn end_streaming_paste_session_after_output_queue(
    app: &AppHandle,
    operation_id: u64,
    timeout_ms: u64,
) -> bool {
    let app_for_restore = app.clone();
    if let Err(err) = crate::output_dispatch::run_sync(timeout_ms, move || {
        if let Err(restore_err) =
            crate::clipboard::end_streaming_paste_session_if_matches(&app_for_restore, operation_id)
        {
            warn!(
                "Failed to restore clipboard after streaming paste session: {}",
                restore_err
            );
        }
    }) {
        warn!(
            "{}; clipboard restoration remains queued behind pending streaming pastes",
            err
        );
        return false;
    }
    true
}

/// A false delivery result is an insertion failure only while the operation
/// still wants to deliver nonempty text. User cancellation stays quiet.
fn finish_dictation_paste_result(
    result: Result<bool, String>,
    has_text: bool,
    cancelled: bool,
    report_failure: impl FnOnce(&str),
) -> bool {
    match result {
        Ok(true) => true,
        Ok(false) => {
            if has_text && !cancelled {
                report_failure("Text insertion was cancelled or did not complete");
            }
            false
        }
        Err(error) => {
            if has_text && !cancelled && error != crate::clipboard::OPENING_KEY_NOT_PRESSED_ERROR {
                report_failure(&error);
            }
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum PasteFailureNotice {
    Generic,
    ElevatedClipboardCopy,
    ElevationBlocked,
}

fn paste_failure_notice(error: &str) -> PasteFailureNotice {
    match error {
        crate::clipboard::ELEVATED_CLIPBOARD_FALLBACK_NOTICE => PasteFailureNotice::ElevatedClipboardCopy,
        crate::clipboard::ELEVATION_BLOCKED_ERROR => PasteFailureNotice::ElevationBlocked,
        _ => PasteFailureNotice::Generic,
    }
}

pub(crate) fn emit_paste_error(app: &AppHandle, error: &str) {
    let notice = paste_failure_notice(error);
    let _ = app.emit("paste-error", notice);
    show_native_paste_error(app, notice);
}

/// Without WebViews no page can show the paste-error toast. The unload-on-close mode
/// already raises a notice for this event, so only the dictation-only mode needs this.
fn show_native_paste_error(app: &AppHandle, notice: PasteFailureNotice) {
    if !crate::webview_mode::webviews_disabled() {
        return;
    }
    let (level, title, title_key) = match notice {
        PasteFailureNotice::ElevatedClipboardCopy => (
            "warning", "Transcript ready to paste manually", "errors.elevatedClipboardTitle",
        ),
        PasteFailureNotice::ElevationBlocked => (
            "error", "Windows blocked text insertion", "errors.elevationBlockedTitle",
        ),
        PasteFailureNotice::Generic => (
            "error", "Failed to Paste Text", "errors.pasteFailedTitle",
        ),
    };
    crate::overlay::show_native_notice_if_no_webview(app, level, title, Some(title_key));
}

/// `message` is an `errors.repaste*` locale key, or raw text for a technical error.
fn emit_repaste_error(app: &AppHandle, message: &str) {
    let _ = app.emit("repaste-error", message);
    crate::overlay::show_native_notice_if_no_webview(app, "error", message, Some(message));
}

fn is_output_dispatch_timeout(error: &str) -> bool {
    error.starts_with("Timed out waiting for output task:")
}

fn combine_dictation_paste_result(
    result: Result<bool, String>,
    prior_dispatch_error: Option<&str>,
) -> Result<bool, String> {
    match result {
        Err(error) => Err(error),
        Ok(_) => match prior_dispatch_error {
            Some(error) => Err(error.to_string()),
            None => result,
        },
    }
}

fn report_dictation_paste_result(
    app: &AppHandle,
    result: Result<bool, String>,
    has_text: bool,
    cancelled: bool,
) -> bool {
    finish_dictation_paste_result(result, has_text, cancelled, |error| {
        warn!("Failed to insert dictation text: {}", error);
        emit_paste_error(app, error);
    })
}

#[cfg(test)]
mod dictation_paste_feedback_tests {
    #[cfg(windows)]
    #[test]
    fn repaste_errors_have_short_text_for_the_native_pill() {
        for key in [
            super::REPASTE_BUSY, super::REPASTE_RETRY_RUNNING, super::REPASTE_NOTHING_TO_RETRY,
            super::REPASTE_AI_MISSING, super::REPASTE_NO_TEXT, super::REPASTE_NO_HISTORY,
            super::REPASTE_HISTORY_FAILED,
        ] {
            for locale in ["en", "de", "ru", "zh"] {
                let text = crate::notices::resolve_native_notice_text(locale, key, Some(key));
                assert!(text != key && text.chars().count() <= 40, "{locale} {key}: {text}");
            }
        }
        // Technical errors have no key and are shown as they are.
        assert_eq!(crate::notices::resolve_native_notice_text("ru", "HTTP 500: x", Some("HTTP 500: x")), "HTTP 500: x");
    }

    use super::{
        combine_dictation_paste_result, finish_dictation_paste_result, is_output_dispatch_timeout,
        paste_failure_notice, PasteFailureNotice,
    };

    #[test]
    fn elevated_clipboard_notice_is_specific_and_never_counts_as_delivery() {
        for (error, expected, wire_value) in [
            (crate::clipboard::ELEVATED_CLIPBOARD_FALLBACK_NOTICE, PasteFailureNotice::ElevatedClipboardCopy, "elevatedClipboardCopy"),
            (crate::clipboard::ELEVATION_BLOCKED_ERROR, PasteFailureNotice::ElevationBlocked, "elevationBlocked"),
            ("Clipboard is busy", PasteFailureNotice::Generic, "generic"),
        ] {
            let mut notices = Vec::new();
            assert!(!finish_dictation_paste_result(Err(error.to_string()), true, false,
                |error| notices.push(paste_failure_notice(error))));
            assert_eq!(notices, vec![expected]);
            assert_eq!(serde_json::to_value(expected).unwrap(), wire_value);
        }
    }

    #[test]
    fn cancelled_insertion_and_stream_failure_each_report_once() {
        for result in [Ok(false), Err(crate::clipboard::TARGET_WINDOW_CHANGED_ERROR.to_string())] {
            let mut messages = Vec::new();
            assert!(!finish_dictation_paste_result(result, true, false,
                |error| messages.push(error.to_string())));
            assert_eq!(messages.len(), 1);
            assert!(!messages[0].is_empty());
        }
    }

    #[test]
    fn user_cancel_and_empty_output_do_not_report_paste_errors() {
        for (has_text, cancelled) in [(true, true), (false, false), (false, true)] {
            for result in [Ok(false), Err("Clipboard failure".to_string())] {
                assert!(!finish_dictation_paste_result(result, has_text, cancelled,
                    |_| panic!("Skipped output must not show a paste error")));
            }
        }
    }

    #[test]
    fn an_opening_key_that_was_not_pressed_is_not_reported_again() {
        let result = Err(crate::clipboard::OPENING_KEY_NOT_PRESSED_ERROR.to_string());
        assert!(!finish_dictation_paste_result(result, true, false,
            |_| panic!("The failed opening key already has its own notice")));
    }

    #[test]
    fn delivered_output_does_not_report_an_error_after_focus_or_cancellation_changes() {
        for cancelled in [false, true] {
            assert!(finish_dictation_paste_result(Ok(true), true, cancelled,
                |_| panic!("Delivered text must not be reported as a failed insertion")));
        }
    }

    #[test]
    fn output_dispatch_timeout_is_distinguished_from_enqueue_failure() {
        assert!(is_output_dispatch_timeout(
            "Timed out waiting for output task: timed out waiting on channel"
        ));
        assert!(!is_output_dispatch_timeout("Output worker is unavailable"));
    }

    #[test]
    fn prior_tail_enqueue_failure_prevents_false_success_without_overriding_specific_notices() {
        // An enqueue failure surfaces once as a generic paste error even if earlier chunks succeeded.
        let mut notices = Vec::new();
        let combined = combine_dictation_paste_result(
            Ok(true),
            Some("ElevenLabs Scribe v3 Live stream tail insertion was not confirmed: Output worker is unavailable"),
        );
        assert!(!finish_dictation_paste_result(combined, true, false, |error| {
            notices.push(paste_failure_notice(error))
        }));
        assert_eq!(notices, vec![PasteFailureNotice::Generic]);

        // Specific elevated/opening-key outcomes from complete_dictation_output remain authoritative.
        for specific in [
            crate::clipboard::ELEVATED_CLIPBOARD_FALLBACK_NOTICE,
            crate::clipboard::ELEVATION_BLOCKED_ERROR,
        ] {
            let combined = combine_dictation_paste_result(
                Err(specific.to_string()),
                Some("Output worker is unavailable"),
            );
            assert_eq!(combined, Err(specific.to_string()));
        }
        let opening_key = combine_dictation_paste_result(
            Err(crate::clipboard::OPENING_KEY_NOT_PRESSED_ERROR.to_string()),
            Some("Output worker is unavailable"),
        );
        assert!(!finish_dictation_paste_result(opening_key, true, false, |_| {
            panic!("The failed opening key already has its own notice")
        }));

        // User cancellation or blank text still suppresses the paste error.
        for (has_text, cancelled) in [(true, true), (false, false)] {
            let combined =
                combine_dictation_paste_result(Ok(true), Some("Output worker is unavailable"));
            assert!(!finish_dictation_paste_result(combined, has_text, cancelled, |_| {
                panic!("Cancelled or blank output must stay quiet")
            }));
        }
    }
}

#[cfg(test)]
mod preview_insert_tests {
    use super::preview_insert_refusal;
    use crate::settings::PasteMethod;

    #[test]
    fn ai_replace_result_preview_cannot_control_a_new_recording() {
        let result = super::AI_REPLACE_RESULT_PREVIEW;
        assert!(super::transcribe_action_for_binding(result).is_none());
        assert!(super::retained_preview_busy(result, false));
        assert!(!super::retained_preview_busy(result, true));
        assert!(!super::retained_preview_busy("transcribe", false));
    }

    #[test]
    fn paste_method_none_refuses_preview_insert_instead_of_clearing_the_text() {
        assert!(preview_insert_refusal(PasteMethod::None).is_some_and(|reason| !reason.is_empty()));
        for method in [PasteMethod::CtrlV, PasteMethod::Direct, PasteMethod::ShiftInsert, PasteMethod::CtrlShiftV] {
            assert_eq!(preview_insert_refusal(method), None);
        }
    }
}

/// With the opening key pressed at recording start, final insertion waits (off the main
/// thread) until that key was pressed, e.g. while the hotkey modifiers are still held.
/// Returns at once when the feature is off.
async fn wait_for_early_opening_key(app: &AppHandle, operation_id: u64, operation_stamp: OperationStamp) {
    while crate::early_open::is_waiting(operation_id)
        && operation_stamp.is_current(app)
        && !operation_stamp.was_cancelled(app)
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Queue successful streaming clipboard finalization behind every pending
/// chunk paste. Unlike the cancellation helper above, this publishes the
/// complete transcript once to Win+V (when allowed) before restoring the
/// operation's clipboard backup.
fn finalize_streaming_paste_session_after_output_queue(
    app: &AppHandle,
    operation_id: u64,
    operation_stamp: OperationStamp,
    timeout_ms: u64,
    final_text: String,
) -> bool {
    finalize_streaming_paste_session_after_output_queue_with_dispatch_error(
        app,
        operation_id,
        operation_stamp,
        timeout_ms,
        final_text,
        None,
    )
}

fn finalize_streaming_paste_session_after_output_queue_with_dispatch_error(
    app: &AppHandle,
    operation_id: u64,
    operation_stamp: OperationStamp,
    timeout_ms: u64,
    final_text: String,
    prior_dispatch_error: Option<Arc<Mutex<Option<String>>>>,
) -> bool {
    let app_for_finalize = app.clone();
    let output_finalized = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let output_finalized_in_queue = Arc::clone(&output_finalized);
    let prior_error_in_queue = prior_dispatch_error.clone();
    let final_text_for_fallback = final_text.clone();
    let method = crate::clipboard::dictation_output_settings(operation_id)
        .map(|output| output.paste_method).unwrap_or(crate::settings::PasteMethod::CtrlV);
    if let Err(err) = run_output_task_sync_with_result(method, timeout_ms, move || {
        if operation_stamp.was_cancelled(&app_for_finalize) {
            output_finalized_in_queue.store(false, std::sync::atomic::Ordering::Release);
            if let Err(restore_err) = crate::clipboard::end_streaming_paste_session_if_matches(
                &app_for_finalize,
                operation_id,
            ) {
                warn!(
                    "Failed to restore clipboard for cancelled streaming session: {}",
                    restore_err
                );
            }
            return;
        }
        // Released in the background or after a timed-out wait: a newer recording or
        // transcription owns the session, so its window must not get this trailing space.
        if !operation_allows_final_output(
            operation_stamp.is_current(&app_for_finalize),
            session_manager::is_idle(&app_for_finalize),
            session_manager::is_latest_operation(operation_id),
        ) {
            output_finalized_in_queue.store(false, std::sync::atomic::Ordering::Release);
            crate::clipboard::drop_held_trailing_whitespace(operation_id);
            crate::live_output_buffer::cancel_unfinished(operation_id);
            if let Err(error) = crate::clipboard::end_streaming_paste_session_if_matches(
                &app_for_finalize, operation_id,
            ) {
                warn!("Failed to restore superseded streaming session: {}", error);
            }
            return;
        }
        let result = crate::clipboard::complete_dictation_output(
            &app_for_finalize,
            operation_id,
            &final_text,
            || !operation_stamp.was_cancelled(&app_for_finalize),
        );
        let prior_error = prior_error_in_queue
            .as_ref()
            .and_then(|cell| cell.lock().ok().and_then(|guard| guard.clone()));
        let result = combine_dictation_paste_result(result, prior_error.as_deref());
        let finalized = report_dictation_paste_result(
            &app_for_finalize,
            result,
            !final_text.trim().is_empty(),
            operation_stamp.was_cancelled(&app_for_finalize),
        );
        if finalized && !operation_stamp.was_cancelled(&app_for_finalize) {
            crate::notices::succeed(&app_for_finalize, "dictation", operation_id);
        }
        output_finalized_in_queue.store(finalized, std::sync::atomic::Ordering::Release);
    }) {
        if is_output_dispatch_timeout(&err) {
            warn!(
                "{}; clipboard finalization remains queued behind pending streaming pastes",
                err
            );
        } else {
            warn!("Failed to queue clipboard finalization: {}", err);
            crate::live_output_buffer::cancel_unfinished(operation_id);
            if let Err(restore_err) =
                crate::clipboard::end_streaming_paste_session_if_matches(app, operation_id)
            {
                warn!(
                    "Failed to restore clipboard after unqueued streaming finalization: {}",
                    restore_err
                );
            }
            let prior_error = prior_dispatch_error
                .as_ref()
                .and_then(|cell| cell.lock().ok().and_then(|guard| guard.clone()));
            let _ = report_dictation_paste_result(
                app,
                Err(prior_error.unwrap_or(err)),
                !final_text_for_fallback.trim().is_empty(),
                operation_stamp.was_cancelled(app),
            );
        }
        return false;
    }
    output_finalized.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn transcribe_action_for_binding(binding_id: &str) -> Option<Arc<dyn ShortcutAction>> {
    ACTION_MAP.get(binding_id).cloned().or_else(|| {
        if binding_id.starts_with("transcribe_") {
            ACTION_MAP.get("transcribe").cloned()
        } else {
            None
        }
    })
}

pub(crate) fn start_live_sound_transcription_session(app: &AppHandle) -> Result<(), String> {
    crate::webview_mode::ensure_webviews_enabled("Live Monitor")?;

    if crate::managers::live_sound_transcription::is_recording() {
        return Err("Live sound audio session is already active".to_string());
    }
    if crate::managers::live_sound_audio::is_active() {
        crate::managers::live_sound_audio::stop(app);
    }

    let auto_stop_minutes = crate::settings::get_settings(app).live_sound_auto_stop_minutes;
    let session_id = crate::managers::live_sound_transcription::activate_session(
        app,
        LIVE_SOUND_TRANSCRIPTION_BINDING_ID.to_string(),
        auto_stop_minutes,
    )?;
    if let Err(err) = crate::managers::live_sound_audio::start(app, session_id) {
        crate::managers::live_sound_transcription::finish_session(app);
        return Err(err);
    }
    Ok(())
}

pub(crate) fn is_live_sound_recording(_app: &AppHandle) -> bool {
    crate::managers::live_sound_audio::is_active()
        || crate::managers::live_sound_transcription::is_recording()
}

pub(crate) fn stop_live_sound_transcription_session(app: &AppHandle) -> Result<(), String> {
    // The independent pipeline owns the session ID used by finalization callbacks.
    crate::managers::live_sound_audio::stop(app);
    Ok(())
}

pub(crate) async fn process_live_sound_transcription_text(app: AppHandle) -> Result<(), String> {
    if is_live_sound_recording(&app) {
        return Err("Wait for live transcription finalization before LLM processing.".to_string());
    }

    let (session_id, original_text) =
        crate::managers::live_sound_transcription::begin_processing_llm(&app)?;

    let settings = get_settings(&app);
    let profile = resolve_profile_for_binding(&settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    let current_app = current_app_for_post_process_prompt(
        &settings,
        profile.map(|profile| profile.id.as_str()),
        None,
        true,
    );
    let template_context = build_llm_template_context(
        &app,
        &settings,
        profile,
        &current_app,
        &original_text,
        "",
        "",
    );

    let result =
        match maybe_post_process_transcription(&app, &settings, profile, &template_context, true, None, None, "postprocess")
            .await
        {
            PostProcessTranscriptionOutcome::Processed { text, .. } => {
                Ok(Some(text))
            }
            PostProcessTranscriptionOutcome::Skipped
            | PostProcessTranscriptionOutcome::Failed { .. } => Err(
                "LLM processing could not run. Check provider, model, and prompt settings."
                    .to_string(),
            ),
            PostProcessTranscriptionOutcome::Cancelled => Ok(None),
        };

    crate::managers::live_sound_transcription::finish_processing_llm(&app, session_id, result)
}

fn stop_transcribe_binding_from_preview(app: &AppHandle, binding_id: &str) -> Result<(), String> {
    stop_transcribe_binding_from_preview_as(app, binding_id, "preview_output_mode")
}

/// Stop label of the Preview LLM button. It runs its own LLM pass over the whole Preview
/// text, so the recording it stops skips the automatic pass on its last chunk.
const PREVIEW_LLM_STOP_SHORTCUT: &str = "preview_output_mode_llm";

fn stop_transcribe_binding_from_preview_as(
    app: &AppHandle,
    binding_id: &str,
    shortcut: &str,
) -> Result<(), String> {
    let action = transcribe_action_for_binding(binding_id).ok_or_else(|| {
        format!(
            "No transcription action is registered for binding '{}'",
            binding_id
        )
    })?;
    action.stop(app, binding_id, shortcut);
    Ok(())
}

fn start_transcribe_binding_from_preview(app: &AppHandle, binding_id: &str) -> Result<bool, String> {
    let action = transcribe_action_for_binding(binding_id).ok_or_else(|| {
        format!(
            "No transcription action is registered for binding '{}'",
            binding_id
        )
    })?;
    let settings = prepare_preview_transcribe_settings(app, binding_id);
    let use_push_to_talk = use_push_to_talk_for_transcribe_binding(&settings, binding_id);
    action.start(app, binding_id, "preview_output_mode");
    Ok(use_push_to_talk)
}

fn is_recording_for_binding(app: &AppHandle, binding_id: &str) -> bool {
    let state = app.state::<ManagedSessionState>();
    let guard = match state.lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    matches!(
        &*guard,
        session_manager::SessionState::Recording {
            binding_id: current_binding_id,
            ..
        } if current_binding_id == binding_id
    )
}

fn begin_realtime_stop_if_matches(
    app: &AppHandle,
    binding_id: &str,
    expected_operation_id: Option<u64>,
) -> Option<session_manager::OperationControlGuard> {
    let operation_id = expected_operation_id
        .or_else(|| session_manager::recording_operation_id(app, binding_id))?;
    session_manager::try_begin_operation_control(app, Some((binding_id, operation_id)))
}

pub(crate) fn stop_transcription_after_realtime_error(
    app: &AppHandle,
    binding_id: &str,
    expected_operation_id: Option<u64>,
) -> bool {
    let Some(_control) = begin_realtime_stop_if_matches(app, binding_id, expected_operation_id) else {
        return false;
    };

    let Some(action) = transcribe_action_for_binding(binding_id) else {
        warn!(
            "Could not stop failed realtime transcription: no action is registered for binding '{}'",
            binding_id
        );
        return false;
    };
    let stop_source =
        if crate::managers::preview_output_mode::is_active_for_binding(binding_id) {
            "preview_output_mode_realtime_provider_error"
        } else {
            "realtime_provider_error"
        };
    action.stop(app, binding_id, stop_source);
    true
}

pub(crate) fn stop_transcription_at_realtime_limit(
    app: &AppHandle,
    binding_id: &str,
    expected_operation_id: Option<u64>,
) -> bool {
    let Some(_control) = begin_realtime_stop_if_matches(app, binding_id, expected_operation_id) else {
        return false;
    };
    let Some(action) = transcribe_action_for_binding(binding_id) else {
        warn!(
            "Could not finalize time-limited realtime transcription: no action is registered for binding '{}'",
            binding_id
        );
        return false;
    };
    action.stop(app, binding_id, "gemini_live_time_limit");
    true
}

fn use_push_to_talk_for_transcribe_binding(settings: &AppSettings, binding_id: &str) -> bool {
    if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
        true
    } else if binding_id == "transcribe" {
        if settings.active_profile_id == "default" {
            settings.push_to_talk
        } else {
            settings
                .transcription_profile(&settings.active_profile_id)
                .map(|p| p.push_to_talk)
                .unwrap_or(settings.push_to_talk)
        }
    } else if binding_id.starts_with("transcribe_") {
        settings
            .transcription_profile_by_binding(binding_id)
            .map(|p| p.push_to_talk)
            .unwrap_or(settings.push_to_talk)
    } else {
        settings.push_to_talk
    }
}

async fn wait_for_session_idle(app: &AppHandle, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        let is_idle = {
            let state = app.state::<ManagedSessionState>();
            let idle = match state.lock() {
                Ok(guard) => matches!(&*guard, session_manager::SessionState::Idle),
                Err(_) => false,
            };
            idle
        };

        if is_idle {
            return true;
        }

        if start.elapsed() >= timeout {
            return false;
        }

        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn close_preview_output_mode_workflow(app: &AppHandle, clear_text: bool) {
    if let Some(binding_id) = crate::managers::preview_output_mode::get_state_payload().binding_id {
        if let Ok(mut runtime) = LOCAL_PREVIEW_AUTO_FLUSH.lock() {
            runtime.stop_timer(&binding_id);
            runtime.clear_recovery_audio_for_binding(&binding_id);
        }
    }
    crate::managers::preview_output_mode::deactivate_session(app);
    crate::overlay::end_live_preview_session();
    if clear_text {
        crate::overlay::reset_live_preview(app);
    }
    crate::overlay::hide_live_preview_window(app);
}

pub(crate) fn is_transcribe_binding_id(binding_id: &str) -> bool {
    binding_id == "transcribe" || binding_id.starts_with("transcribe_")
}

/// Whether "save cancelled recordings" covers recordings of this shortcut.
pub(crate) fn saves_cancelled_recording(binding_id: &str) -> bool {
    is_transcribe_binding_id(binding_id)
        || binding_id == crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID
}

pub(crate) fn live_sound_use_live_streaming(settings: &AppSettings) -> bool {
    let provider = crate::settings::resolve_live_sound_provider(settings);
    match provider {
        TranscriptionProvider::RemoteSoniox => {
            settings.soniox_live_enabled
                && SonioxRealtimeManager::is_realtime_model(&settings.soniox_model)
        }
        TranscriptionProvider::RemoteDeepgram => {
            settings.deepgram_live_enabled
                && DeepgramRealtimeManager::is_realtime_model(&settings.deepgram_model)
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            should_use_openai_realtime_whisper_for_live_sound(settings)
                || is_gemini_realtime_configured(settings)
                || is_reson8_realtime_configured(settings)
                || is_elevenlabs_realtime_configured(settings)
        }
        _ => false,
    }
}

pub(crate) fn build_reson8_options_for_live_sound(
    settings: &AppSettings,
) -> Reson8RealtimeOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    build_reson8_realtime_options(settings, profile, LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
}

fn build_reson8_realtime_options(
    settings: &AppSettings,
    profile: Option<&crate::settings::TranscriptionProfile>,
    binding_id: &str,
) -> Reson8RealtimeOptions {
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    let show_preview = binding_id != crate::managers::history_replay::HISTORY_REPLAY_BINDING
        && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID;
    let include_interim = binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
        || (show_preview
            && (settings.soniox_live_preview_enabled
                || should_route_output_to_preview(settings, profile)));
    Reson8RealtimeOptions {
        model: settings.remote_stt.model_id.clone(),
        language: Some(language),
        preset: settings.remote_stt.provider_preset.clone(),
        include_interim,
        show_preview,
    }
}

pub(crate) fn build_elevenlabs_options_for_live_sound(
    settings: &AppSettings,
) -> ElevenLabsRealtimeOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    build_elevenlabs_realtime_options(settings, profile, LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
}

fn build_elevenlabs_realtime_options(
    settings: &AppSettings,
    profile: Option<&crate::settings::TranscriptionProfile>,
    binding_id: &str,
) -> ElevenLabsRealtimeOptions {
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    let base_url = crate::url_security::validate_remote_stt_base_url(&settings.remote_stt, None)
        .unwrap_or_else(|_| crate::url_security::REMOTE_STT_ELEVENLABS_BASE_URL.to_string());
    ElevenLabsRealtimeOptions {
        base_url,
        model_id: settings.remote_stt.model_id.clone(),
        language_code: Some(language),
        diarize: binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
            && settings.live_sound_enable_speaker_diarization,
        keyterm_library: if settings.custom_words_enabled && !settings.custom_words.is_empty() {
            settings.custom_words.clone()
        } else {
            Vec::new()
        },
        show_preview: binding_id != crate::managers::history_replay::HISTORY_REPLAY_BINDING
            && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
        no_verbatim: settings.elevenlabs_stt_no_verbatim,
        zero_retention: settings.elevenlabs_stt_zero_retention,
    }
}

pub(crate) fn build_soniox_options_for_live_sound(
    settings: &AppSettings,
) -> crate::managers::soniox_realtime::SonioxRealtimeOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    build_soniox_realtime_options(
        settings,
        &language,
        profile,
        LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
    )
}

pub(crate) fn build_deepgram_options_for_live_sound(
    settings: &AppSettings,
) -> crate::managers::deepgram_realtime::DeepgramRealtimeOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    build_deepgram_realtime_options(settings, &language, LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
}

pub(crate) fn build_openai_options_for_live_sound(
    settings: &AppSettings,
) -> OpenAiRealtimeWhisperOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    let prompt = crate::settings::resolve_stt_prompt(
        profile,
        &settings.transcription_prompts,
        &settings.remote_stt.model_id,
    );
    build_openai_realtime_whisper_options(settings, &language, prompt)
}

pub(crate) fn build_gemini_options_for_live_sound(
    settings: &AppSettings,
) -> GeminiRealtimeOptions {
    let profile = resolve_profile_for_binding(settings, LIVE_SOUND_TRANSCRIPTION_BINDING_ID);
    build_gemini_realtime_options(settings, profile, crate::gemini_config::GeminiWorkflow::Live)
}

fn build_gemini_realtime_options(
    settings: &AppSettings,
    profile: Option<&crate::settings::TranscriptionProfile>,
    workflow: crate::gemini_config::GeminiWorkflow,
) -> GeminiRealtimeOptions {
    let os_locale = crate::input_source::get_language_from_input_source();
    let effective = crate::gemini_config::resolve_effective_config(
        settings,
        profile,
        workflow,
        os_locale.as_deref(),
    );
    let validation_error = effective.as_ref().err().cloned();
    let (language, custom_vocabulary, mode) = effective
        .map(|config| (config.language_code, config.custom_vocabulary, config.mode))
        .unwrap_or_else(|_| {
            (None, Vec::new(), crate::gemini_config::workflow_mode(settings, workflow))
        });
    GeminiRealtimeOptions {
        model: settings.remote_stt.model_id.clone(),
        language,
        preset: settings.remote_stt.provider_preset.clone(),
        custom_vocabulary,
        mode,
        validation_error,
    }
}

#[cfg(test)]
mod gemini_realtime_mode_tests {
    use super::{build_gemini_options_for_live_sound, build_gemini_realtime_options};
    use crate::gemini_config::GeminiWorkflow;
    use crate::settings::{get_default_settings, GeminiTranscriptionMode};

    #[test]
    fn live_dictation_uses_dictation_mode_not_live_monitor_initial_mode() {
        let mut settings = get_default_settings();
        settings.remote_stt.provider_preset = "vercel".to_string();
        settings.remote_stt.model_id = "google/gemini-3.5-transcribe-live".to_string();
        settings.gemini_live_mode = GeminiTranscriptionMode::Verbatim;
        settings.gemini_dictation_mode = Some(GeminiTranscriptionMode::Smart);

        let dictation = build_gemini_realtime_options(&settings, None, GeminiWorkflow::Dictation);
        assert_eq!(dictation.mode, GeminiTranscriptionMode::Smart);
        assert!(dictation.validation_error.is_none());
        let live_monitor = build_gemini_options_for_live_sound(&settings);
        assert_eq!(live_monitor.mode, GeminiTranscriptionMode::Verbatim);
    }
}

pub(crate) fn should_use_live_streaming(settings: &AppSettings) -> bool {
    match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            settings.soniox_live_enabled
                && SonioxRealtimeManager::is_realtime_model(&settings.soniox_model)
        }
        TranscriptionProvider::RemoteDeepgram => {
            settings.deepgram_live_enabled
                && DeepgramRealtimeManager::is_realtime_model(&settings.deepgram_model)
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            should_use_openai_realtime_whisper_live(settings)
                || should_use_gemini_realtime_live(settings)
                || should_use_reson8_realtime_live(settings)
                || should_use_elevenlabs_realtime_live(settings)
        }
        _ => false,
    }
}

/// Fails when the active profile's model override is invalid, instead of
/// transcribing with another provider.
pub(crate) fn settings_for_history_transcription(
    settings: AppSettings,
) -> Result<AppSettings, String> {
    settings_with_model_override_for_binding(settings, "transcribe")
}

pub(crate) async fn perform_history_live_transcription(
    app: &AppHandle,
    samples: &[f32],
    settings: &AppSettings,
    replay: &Arc<crate::managers::history_replay::HistoryReplay>,
) -> Result<String, String> {
    let profile = resolve_profile_for_binding(settings, "transcribe");
    let language = profile.map(|profile| profile.language.as_str())
        .unwrap_or(settings.selected_language.as_str());
    let result = match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            let api_key = crate::secure_keys::get_soniox_api_key();
            let options = build_soniox_realtime_options(settings, language, profile, "transcribe");
            app.state::<Arc<SonioxRealtimeManager>>().transcribe_history_replay(
                samples, &api_key, &settings.soniox_model, options, replay,
                settings.soniox_live_finalize_timeout_ms,
            ).await
        }
        TranscriptionProvider::RemoteDeepgram => {
            let api_key = crate::secure_keys::get_deepgram_api_key();
            let options = build_deepgram_realtime_options(settings, language, "transcribe");
            app.state::<Arc<DeepgramRealtimeManager>>().transcribe_history_replay(
                samples, &api_key, &settings.deepgram_model, options, replay,
                settings.deepgram_live_finalize_timeout_ms,
            ).await
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            let api_key = crate::managers::remote_stt::get_remote_stt_api_key(&settings.remote_stt)
                .map_err(|error| error.to_string())?;
            if should_use_gemini_realtime_live(settings) {
                let options = build_gemini_realtime_options(
                    settings,
                    profile,
                    crate::gemini_config::GeminiWorkflow::Dictation,
                );
                app.state::<Arc<GeminiRealtimeManager>>().transcribe_history_replay(
                    samples, &api_key, options, replay,
                ).await
            } else if should_use_reson8_realtime_live(settings) {
                let options = build_reson8_realtime_options(
                    settings,
                    profile,
                    crate::managers::history_replay::HISTORY_REPLAY_BINDING,
                );
                app.state::<Arc<Reson8RealtimeManager>>().transcribe_history_replay(
                    samples, &api_key, options, replay,
                ).await
            } else if should_use_elevenlabs_realtime_live(settings) {
                let options = build_elevenlabs_realtime_options(
                    settings,
                    profile,
                    crate::managers::history_replay::HISTORY_REPLAY_BINDING,
                );
                app.state::<Arc<ElevenLabsRealtimeManager>>().transcribe_history_replay(
                    samples, &api_key, options, replay,
                ).await
            } else {
                let prompt = crate::settings::resolve_stt_prompt(
                    profile, &settings.transcription_prompts, &settings.remote_stt.model_id,
                );
                let options = build_openai_realtime_whisper_options(settings, language, prompt);
                app.state::<Arc<OpenAiRealtimeWhisperManager>>().transcribe_history_replay(
                    samples, &api_key, options, replay,
                ).await
            }
        }
        _ => return Err("Live streaming is not enabled for this provider".to_string()),
    };
    result.map(|text| apply_profile_output_filters(settings, text, Some(&settings.active_profile_id)))
        .map_err(|error| error.to_string())
}

fn should_use_soniox_optimized_delivery(
    settings: &AppSettings,
    binding_id: &str,
    captured_profile_id: Option<&String>,
) -> bool {
    settings.transcription_provider == TranscriptionProvider::RemoteSoniox
        && !settings.soniox_live_enabled
        && SonioxRealtimeManager::is_realtime_model(&settings.soniox_model)
        && is_transcribe_binding_id(binding_id)
        && settings.soniox_optimize_delivery_preconnect_enabled
        && !should_route_output_to_preview_for_captured_profile(settings, captured_profile_id)
}

fn should_use_live_for_recording(app: &AppHandle, binding_id: &str) -> bool {
    let state = app.state::<ManagedSessionState>();
    let state_guard = session_manager::lock_session_state(&state, "should_use_live_for_recording");
    match &*state_guard {
        session_manager::SessionState::Recording {
            binding_id: current_binding_id,
            captured_settings,
            ..
        } if current_binding_id == binding_id => match captured_settings.transcription_provider {
            TranscriptionProvider::RemoteSoniox => {
                let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
                soniox_live_manager.has_active_session()
                    && should_use_live_streaming(captured_settings)
            }
            TranscriptionProvider::RemoteDeepgram => {
                let deepgram_live_manager =
                    Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
                deepgram_live_manager.has_active_session()
                    && should_use_live_streaming(captured_settings)
            }
            TranscriptionProvider::RemoteOpenAiCompatible => {
                let openai_realtime_whisper_manager =
                    Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
                let gemini_realtime_manager =
                    Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
                let reson8_realtime_manager =
                    Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
                let elevenlabs_realtime_manager =
                    Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
                (openai_realtime_whisper_manager.has_active_session()
                    || gemini_realtime_manager.has_active_session()
                    || reson8_realtime_manager.has_active_session()
                    || elevenlabs_realtime_manager.has_active_session())
                    && should_use_live_streaming(captured_settings)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Starts provider-specific live session for an action.
/// Audio callback is armed in start_recording_with_feedback() before rec.start(),
/// so early frames are already buffered in pending_audio before start_session().
fn setup_and_start_live(
    app: &AppHandle,
    settings: &AppSettings,
    binding_id: &str,
) -> Result<(), String> {
    let profile = resolve_profile_for_binding(settings, binding_id);
    let language = profile
        .as_ref()
        .map(|p| p.language.clone())
        .unwrap_or_else(|| settings.selected_language.clone());
    let openai_prompt = crate::settings::resolve_stt_prompt(
        profile,
        &settings.transcription_prompts,
        &settings.remote_stt.model_id,
    );

    match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            let options = build_soniox_realtime_options(settings, &language, profile, binding_id);
            let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
            let api_key = crate::secure_keys::get_soniox_api_key();
            soniox_live_manager
                .start_session(binding_id, &api_key, &settings.soniox_model, options, None)
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        TranscriptionProvider::RemoteDeepgram => {
            let options = build_deepgram_realtime_options(settings, &language, binding_id);
            let deepgram_live_manager = Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
            let api_key = crate::secure_keys::get_deepgram_api_key();
            deepgram_live_manager
                .start_session(
                    binding_id,
                    &api_key,
                    &settings.deepgram_model,
                    options,
                    None,
                )
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        TranscriptionProvider::RemoteOpenAiCompatible
            if should_use_openai_realtime_whisper_live(settings) =>
        {
            let options = build_openai_realtime_whisper_options(settings, &language, openai_prompt);
            let openai_realtime_whisper_manager =
                Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
            let api_key = crate::managers::remote_stt::get_remote_stt_api_key(&settings.remote_stt)
                .map_err(|e| format!("{}", e))?;
            openai_realtime_whisper_manager
                .start_session(binding_id, &api_key, options, None)
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        TranscriptionProvider::RemoteOpenAiCompatible
            if should_use_gemini_realtime_live(settings) =>
        {
            let options = build_gemini_realtime_options(
                settings,
                profile,
                crate::gemini_config::GeminiWorkflow::Dictation,
            );
            let gemini_realtime_manager =
                Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
            let api_key = crate::managers::remote_stt::get_remote_stt_api_key(&settings.remote_stt)
                .map_err(|e| format!("{}", e))?;
            gemini_realtime_manager
                .start_session(
                    binding_id,
                    session_manager::recording_operation_id(app, binding_id),
                    &api_key,
                    options,
                    None,
                )
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        TranscriptionProvider::RemoteOpenAiCompatible
            if should_use_reson8_realtime_live(settings) =>
        {
            let options = build_reson8_realtime_options(settings, profile, binding_id);
            let reson8_realtime_manager =
                Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
            let api_key = crate::managers::remote_stt::get_remote_stt_api_key(&settings.remote_stt)
                .map_err(|e| format!("{}", e))?;
            reson8_realtime_manager
                .start_session(
                    binding_id,
                    session_manager::recording_operation_id(app, binding_id),
                    &api_key,
                    options,
                    None,
                )
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        TranscriptionProvider::RemoteOpenAiCompatible
            if should_use_elevenlabs_realtime_live(settings) =>
        {
            let options = build_elevenlabs_realtime_options(settings, profile, binding_id);
            let elevenlabs_realtime_manager =
                Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
            let api_key = crate::managers::remote_stt::get_remote_stt_api_key(&settings.remote_stt)
                .map_err(|e| format!("{}", e))?;
            elevenlabs_realtime_manager
                .start_session(
                    binding_id,
                    session_manager::recording_operation_id(app, binding_id),
                    &api_key,
                    options,
                    None,
                )
                .map_err(|e| {
                    app.state::<Arc<AudioRecordingManager>>()
                        .clear_stream_frame_callback();
                    format!("{}", e)
                })
        }
        _ => Err("Live streaming is not enabled for this provider".to_string()),
    }
}

fn resolve_soniox_hint_from_language(language: &str) -> Option<String> {
    let resolution =
        crate::language_resolver::resolve_requested_language_for_soniox(Some(language));

    match resolution.status {
        crate::language_resolver::SonioxLanguageResolutionStatus::Supported => {
            if let Some(normalized) = &resolution.normalized {
                debug!(
                    "Soniox language resolved: '{}' -> '{}'",
                    resolution.original.as_deref().unwrap_or(""),
                    normalized
                );
            }
        }
        crate::language_resolver::SonioxLanguageResolutionStatus::AutoOrEmpty => {
            debug!("Soniox language set to auto-detect (no language hint)");
        }
        crate::language_resolver::SonioxLanguageResolutionStatus::OsInputUnavailable => {
            warn!(
                "Soniox language fallback: OS input language could not be resolved, using auto-detect"
            );
        }
        crate::language_resolver::SonioxLanguageResolutionStatus::Unsupported => {
            warn!(
                "Soniox language fallback: unsupported language '{}' (normalized='{}'), using auto-detect",
                resolution.original.as_deref().unwrap_or(""),
                resolution.normalized.as_deref().unwrap_or("")
            );
        }
    }

    resolution.hint
}

fn build_soniox_realtime_options(
    settings: &AppSettings,
    language: &str,
    profile: Option<&TranscriptionProfile>,
    binding_id: &str,
) -> SonioxRealtimeOptions {
    let mut language_hints = if settings.soniox_use_profile_language_hint_only {
        Vec::new()
    } else {
        let normalized_hints = crate::language_resolver::normalize_soniox_hint_list(
            settings.soniox_language_hints.clone(),
        );
        if !normalized_hints.rejected.is_empty() {
            warn!(
                "Ignoring unsupported Soniox language hints: {}",
                normalized_hints.rejected.join(", ")
            );
        }
        normalized_hints.normalized
    };

    if settings.soniox_use_profile_language_hint_only || language_hints.is_empty() {
        if let Some(profile_hint) = resolve_soniox_hint_from_language(language) {
            language_hints.push(profile_hint);
        }
    }

    SonioxRealtimeOptions {
        language_hints,
        language_hints_strict: profile
            .and_then(|p| p.soniox_language_hints_strict)
            .unwrap_or(settings.soniox_language_hints_strict),
        enable_speaker_diarization: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings.live_sound_enable_speaker_diarization
        } else {
            false
        },
        enable_language_identification: settings.soniox_enable_language_identification,
        enable_endpoint_detection: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings
                .live_sound_soniox_endpoint_detection
                .unwrap_or(settings.soniox_enable_endpoint_detection)
        } else {
            settings.soniox_enable_endpoint_detection
        },
        max_endpoint_delay_ms: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings
                .live_sound_soniox_max_endpoint_delay_ms
                .unwrap_or(settings.soniox_max_endpoint_delay_ms)
        } else {
            settings.soniox_max_endpoint_delay_ms
        },
        endpoint_sensitivity: settings.soniox_endpoint_sensitivity,
        keepalive_interval_seconds: settings.soniox_keepalive_interval_seconds,
        context: crate::settings::resolve_soniox_context(profile, settings),
        show_preview: true,
    }
}

fn resolve_soniox_language_hints_for_settings(
    settings: &AppSettings,
    language: &str,
) -> Vec<String> {
    let mut language_hints = if settings.soniox_use_profile_language_hint_only {
        Vec::new()
    } else {
        let normalized_hints = crate::language_resolver::normalize_soniox_hint_list(
            settings.soniox_language_hints.clone(),
        );
        if !normalized_hints.rejected.is_empty() {
            warn!(
                "Ignoring unsupported Soniox language hints: {}",
                normalized_hints.rejected.join(", ")
            );
        }
        normalized_hints.normalized
    };

    if settings.soniox_use_profile_language_hint_only || language_hints.is_empty() {
        if let Some(profile_hint) = resolve_soniox_hint_from_language(language) {
            language_hints.push(profile_hint);
        }
    }

    language_hints
}

fn build_soniox_async_options_for_shortcut(
    settings: &AppSettings,
    language: &str,
    profile: Option<&TranscriptionProfile>,
) -> SonioxAsyncTranscriptionOptions {
    let language_hints = resolve_soniox_language_hints_for_settings(settings, language);
    SonioxAsyncTranscriptionOptions {
        language_hints: if language_hints.is_empty() {
            None
        } else {
            Some(language_hints)
        },
        context: crate::settings::resolve_soniox_context(profile, settings),
        enable_speaker_diarization: Some(false),
        enable_language_identification: Some(settings.soniox_enable_language_identification),
    }
}

fn build_deepgram_realtime_options(
    settings: &AppSettings,
    language: &str,
    binding_id: &str,
) -> DeepgramRealtimeOptions {
    DeepgramRealtimeOptions {
        language: Some(language.to_string()),
        smart_format: settings.deepgram_smart_format,
        interim_results: settings.deepgram_interim_results,
        diarize: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings.live_sound_enable_speaker_diarization
        } else {
            false
        },
        endpointing_enabled: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings
                .live_sound_deepgram_endpointing_enabled
                .unwrap_or(settings.deepgram_endpointing_enabled)
        } else {
            settings.deepgram_endpointing_enabled
        },
        endpointing_ms: if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            settings
                .live_sound_deepgram_endpointing_ms
                .unwrap_or(settings.deepgram_endpointing_ms)
        } else {
            settings.deepgram_endpointing_ms
        },
        keepalive_interval_seconds: settings.deepgram_keepalive_interval_seconds,
    }
}

fn build_openai_realtime_whisper_options(
    settings: &AppSettings,
    language: &str,
    prompt: Option<String>,
) -> OpenAiRealtimeWhisperOptions {
    OpenAiRealtimeWhisperOptions {
        model: settings.remote_stt.model_id.clone(),
        language: Some(language.to_string()),
        prompt,
        keywords: parse_openai_realtime_keywords(&settings.openai_realtime_whisper_keywords),
        delay: settings.openai_realtime_whisper_delay,
    }
}

pub(crate) fn parse_openai_realtime_keywords(value: &str) -> Option<Vec<String>> {
    let keywords = value
        .lines()
        .map(str::trim)
        .filter(|keyword| !keyword.is_empty())
        .filter(|keyword| {
            !keyword
                .chars()
                .any(|character| matches!(character, '<' | '>' | '\r' | '\n'))
        })
        .map(str::to_owned)
        .collect::<Vec<_>>();

    (!keywords.is_empty()).then_some(keywords)
}
fn apply_transcription_output_filters(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    text: String,
    output_language: crate::audio_toolkit::OutputLanguageEvidence,
) -> String {
    let text = crate::chinese_script::convert_with_profile_evidence(
        &text, settings, profile, &output_language, &[],
    );
    let corrected = if settings.custom_words_enabled && !settings.custom_words.is_empty() {
        apply_custom_words(
            &text,
            &settings.custom_words,
            settings.word_correction_threshold,
            settings.custom_words_ngram_enabled,
        )
    } else {
        text
    };

    crate::audio_toolkit::clean_transcription_output(
        &corrected,
        &output_language,
        &[],
        &settings.custom_filler_words,
        settings.filler_word_filter_enabled,
    )
}

fn apply_profile_output_filters(
    settings: &AppSettings,
    text: String,
    profile_id: Option<&str>,
) -> String {
    let profile = profile_id.and_then(|profile_id| settings.transcription_profile(profile_id));
    let language = profile
        .as_ref()
        .map(|profile| profile.language.as_str())
        .unwrap_or(settings.selected_language.as_str());
    let translate_to_english = resolve_effective_translate_to_english(settings, profile);
    let output_language = if settings.transcription_provider == TranscriptionProvider::RemoteSoniox
    {
        // Soniox accepts language hints but may still return multilingual text,
        // so a selected hint is not strong output-language evidence.
        crate::audio_toolkit::OutputLanguageEvidence::Multilingual
    } else {
        crate::audio_toolkit::OutputLanguageEvidence::from_requested_language(
            Some(language),
            translate_to_english,
        )
    };
    apply_transcription_output_filters(settings, profile, text, output_language)
}

fn should_run_transcription_post_process(post_process_requested: bool, text: &str) -> bool {
    post_process_requested && !text.trim().is_empty()
}

fn is_unspaced_script_char(ch: char) -> bool {
    matches!(
        ch as u32,
        // CJK Unified Ideographs & Extensions, Compatibility Ideographs
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2EBEF
            | 0x30000..=0x323AF
            // Hiragana, Katakana, Katakana Phonetic Extensions, Bopomofo, Halfwidth Katakana
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3100..=0x312F
            | 0x31A0..=0x31BF
            | 0xFF66..=0xFF9D
            // Thai, Lao, Myanmar, Khmer (unspaced Southeast Asian scripts)
            | 0x0E01..=0x0E3A
            | 0x0E40..=0x0E4E
            | 0x0E81..=0x0ECE
            | 0x1000..=0x103F
            | 0x1780..=0x17DD
    )
}

/// Counts words for the short-dictation LLM post-processing skip threshold.
///
/// - Space-delimited scripts (Latin, Cyrillic, Korean, etc.) count each
///   whitespace-separated token containing at least one alphanumeric character
///   so standalone punctuation is ignored while contractions and hyphenated
///   words count as one word.
/// - Scripts written without word spaces (CJK ideographs/kana, Thai, Lao,
///   Myanmar, Khmer) count each alphanumeric character as a word unit so
///   unspaced sentences are not collapsed into a single word.
pub(crate) fn count_post_process_words(text: &str) -> usize {
    let mut count = 0usize;
    let mut in_spaced_word = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            in_spaced_word = false;
        } else if ch.is_alphanumeric() && is_unspaced_script_char(ch) {
            in_spaced_word = false;
            count += 1;
        } else if ch.is_alphanumeric() {
            if !in_spaced_word {
                count += 1;
                in_spaced_word = true;
            }
        }
    }

    count
}

/// Returns `Some((word_count, min_words))` when automatic dictation LLM
/// post-processing should be skipped because the text has fewer words than the
/// configured threshold. Explicit/manual LLM runs (`force_manual == true`) are
/// never skipped.
fn short_dictation_post_process_skip(
    settings: &AppSettings,
    text: &str,
    force_manual: bool,
) -> Option<(usize, u32)> {
    if force_manual || !settings.post_process_skip_short_enabled {
        return None;
    }
    let min_words = crate::settings::clamp_post_process_skip_short_min_words(
        settings.post_process_skip_short_min_words,
    );
    let word_count = count_post_process_words(text);
    (word_count < min_words as usize).then_some((word_count, min_words))
}

fn text_for_post_process_length_check<'a>(
    settings: &AppSettings,
    transcription: &'a str,
) -> std::borrow::Cow<'a, str> {
    if settings.text_replacements_before_llm
        && settings.text_replacements_enabled
        && !settings.text_replacements.is_empty()
    {
        std::borrow::Cow::Owned(apply_configured_text_replacements(settings, transcription))
    } else {
        std::borrow::Cow::Borrowed(transcription)
    }
}

#[cfg(test)]
mod transcription_post_process_tests {
    use super::{
        buffers_cloud_live_output_for_route, build_elevenlabs_options_for_live_sound,
        build_elevenlabs_realtime_options, build_reson8_options_for_live_sound,
        build_reson8_realtime_options, empty_transcription_error_category,
        finish_transcription_output, is_blank_transcription, live_sound_use_live_streaming,
        parse_openai_realtime_keywords, post_process_allowed_for_binding,
        post_process_allowed_for_output_route,
        resolve_profile_for_binding, settings_with_model_override_for_binding,
        should_cancel_live_quick_stop_without_finalize, should_run_transcription_post_process,
        should_use_elevenlabs_realtime_live, should_use_live_streaming,
        take_stream_chunk_processor,
        CloudLiveOutputRoute,
    };
    use crate::plus_overlay_state::OverlayErrorCategory;
    use crate::settings::{
        get_default_settings, PasteMethod, TextReplacement, TranscriptionProfile, TranscriptionProvider,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn history_text_includes_text_replacements_after_the_llm() {
        let mut settings = get_default_settings();
        settings.text_replacements_enabled = true;
        settings.text_replacements_before_llm = false;
        settings.text_replacements = vec![TextReplacement {
            id: "tr_test".into(),
            from: "teh".into(),
            to: "the".into(),
            enabled: true,
            case_sensitive: true,
            is_regex: false,
        }];
        let history = |raw: &str, after_llm: &str, llm: bool| {
            finish_transcription_output(&settings, raw, after_llm.into(), llm, None, llm, None, None, true)
                .post_processed_text
        };
        // Replacements alone count as processing; the raw transcript stays separate.
        assert_eq!(history("teh cat", "teh cat", false).as_deref(), Some("the cat"));
        assert_eq!(history("teh cat sat", "teh cat", true).as_deref(), Some("the cat"));
        // An LLM pass that changed nothing is still recorded.
        assert_eq!(history("a cat", "a cat", true).as_deref(), Some("a cat"));
        assert_eq!(history("a cat", "a cat", false), None);

        // Replacements before the LLM are already in its input.
        settings.text_replacements_before_llm = true;
        let before =
            finish_transcription_output(&settings, "teh cat", "the cat".into(), false, None, false, None, None, true);
        assert_eq!(before.post_processed_text.as_deref(), Some("the cat"));
    }

    #[test]
    fn failed_llm_keeps_its_details_when_replacements_changed_the_text() {
        let mut settings = get_default_settings();
        settings.text_replacements_enabled = true;
        settings.text_replacements_before_llm = false;
        settings.text_replacements = vec![TextReplacement {
            id: "tr_test".into(),
            from: "teh".into(),
            to: "the".into(),
            enabled: true,
            case_sensitive: true,
            is_regex: false,
        }];
        let metadata = crate::managers::history::PostProcessHistoryMetadata {
            provider: Some("OpenRouter".into()),
            status: Some(crate::managers::history::PostProcessHistoryStatus::Failed),
            ..Default::default()
        };
        let output = finish_transcription_output(
            &settings, "teh cat", "teh cat".into(), false, Some("prompt".into()), true,
            Some(metadata.clone()), None, true,
        );
        assert_eq!(output.post_processed_text.as_deref(), Some("the cat"));
        assert!(!output.llm_post_processed);
        assert_eq!(output.post_process_prompt.as_deref(), Some("prompt"));
        assert_eq!(output.post_process_metadata, Some(metadata));
    }

    fn streamed_output(from: &str, to: &str, pieces: &[&str]) -> super::ProcessedTranscription {
        let mut settings = get_default_settings();
        settings.text_replacements_enabled = true;
        settings.text_replacements_before_llm = false;
        settings.output_whitespace_leading_mode = crate::settings::OutputWhitespaceMode::Preserve;
        settings.output_whitespace_trailing_mode = crate::settings::OutputWhitespaceMode::Preserve;
        settings.text_replacements = vec![TextReplacement {
            id: "tr_stream".into(),
            from: from.into(),
            to: to.into(),
            enabled: true,
            case_sensitive: true,
            is_regex: false,
        }];
        let mut processor = crate::llm_live_output::LlmLiveOutputProcessor::from_settings(&settings);
        for piece in pieces {
            processor.push(piece);
        }
        processor.finish();
        finish_transcription_output(
            &settings, "original dictation", processor.replaced_text().to_string(), true,
            Some("prompt".into()), true, None, Some(&processor), true,
        )
    }

    #[test]
    fn streamed_history_does_not_reapply_replacements() {
        let output = streamed_output("a", "aa", &["a"]);
        assert_eq!(output.final_text, "aa");
        assert_eq!(output.post_processed_text.as_deref(), Some("aa"));
        assert_eq!(output.post_process_prompt.as_deref(), Some("prompt"));
        assert!(output.post_process_requested);
    }

    #[test]
    fn streamed_history_keeps_the_same_result_when_a_replacement_spans_inserted_text() {
        let output = streamed_output(
            "one two three four five", "X", &["one ", "two ", "three ", "four ", "five"],
        );
        assert_eq!(output.final_text, "one two three four five");
        assert_eq!(output.post_processed_text.as_deref(), Some(output.final_text.as_str()));
    }

    #[test]
    fn streamed_history_keeps_an_answer_removed_by_replacements_empty() {
        let output = streamed_output("SKIP", "", &["SK", "IP"]);
        assert!(output.final_text.is_empty());
        assert_eq!(output.post_processed_text.as_deref(), Some(""));
    }

    #[test]
    fn empty_dictation_feedback_respects_short_press_boundary_and_reason() {
        for early in [false, true] {
            assert!(empty_transcription_error_category(Duration::from_millis(499), 500, early).is_none());
            assert!(empty_transcription_error_category(Duration::from_millis(999), 1000, early).is_none());
        }
        assert!(matches!(
            empty_transcription_error_category(Duration::from_millis(500), 500, false),
            Some(OverlayErrorCategory::NoText)
        ));
        assert!(matches!(
            empty_transcription_error_category(Duration::from_millis(500), 500, true),
            Some(OverlayErrorCategory::GeminiEarlyFinalizationNoText)
        ));
        assert!(empty_transcription_error_category(Duration::ZERO, 0, false).is_some());
    }

    #[test]
    fn configurable_live_quick_stop_preserves_existing_output() {
        assert!(should_cancel_live_quick_stop_without_finalize(Duration::from_millis(750), 1000, false, false));
        assert!(!should_cancel_live_quick_stop_without_finalize(Duration::from_millis(750), 500, false, false));
        assert!(!should_cancel_live_quick_stop_without_finalize(Duration::from_millis(100), 1000, false, true));
        assert!(!should_cancel_live_quick_stop_without_finalize(Duration::ZERO, 0, false, false));
    }

    #[test]
    fn ai_replace_validates_the_filtered_text_before_applying_it() {
        use super::checked_ai_replacement;
        assert!(checked_ai_replacement(" \u{200B}\u{200C}\u{200D}\u{FEFF}\n".into(), true).is_err());
        assert!(checked_ai_replacement("\n".into(), false).is_err());
        assert_eq!(checked_ai_replacement(" a\u{200B}b ".into(), true).unwrap(), " ab ");
        assert_eq!(checked_ai_replacement("a\u{200D}b".into(), false).unwrap(), "a\u{200D}b");
    }

    #[test]
    fn blank_transcription_is_detected() {
        assert!(is_blank_transcription(""));
        assert!(is_blank_transcription("   "));
        assert!(is_blank_transcription("\t\n  \r\n"));
    }

    #[test]
    fn non_blank_transcription_is_kept() {
        assert!(!is_blank_transcription("hello"));
        assert!(!is_blank_transcription("  hello  "));
    }

    #[test]
    fn skips_post_process_for_empty_transcription() {
        assert!(!should_run_transcription_post_process(true, ""));
    }

    #[test]
    fn skips_post_process_for_whitespace_transcription() {
        assert!(!should_run_transcription_post_process(true, " \n\t "));
    }

    #[test]
    fn allows_post_process_for_non_empty_transcription() {
        assert!(should_run_transcription_post_process(true, "hello"));
    }

    #[test]
    fn skips_post_process_when_feature_is_disabled() {
        assert!(!should_run_transcription_post_process(false, "hello"));
    }

    #[test]
    fn counts_post_process_words_across_scripts_and_punctuation() {
        use super::count_post_process_words;

        assert_eq!(count_post_process_words(""), 0);
        assert_eq!(count_post_process_words("   \t\n\u{00A0}\u{3000} "), 0);
        assert_eq!(count_post_process_words("... — ! ?"), 0);
        assert_eq!(count_post_process_words("hello"), 1);
        assert_eq!(count_post_process_words("don't stop well-known 3.14"), 4);
        assert_eq!(count_post_process_words("hello — world ! ..."), 2);
        assert_eq!(count_post_process_words("Привет, мир! Как дела?"), 4);
        // Korean uses spaces between words.
        assert_eq!(count_post_process_words("안녕하세요 반갑습니다"), 2);
        // CJK ideographs and Japanese kana have no spaces; punctuation is ignored.
        assert_eq!(count_post_process_words("今天天气非常好。"), 7);
        assert_eq!(count_post_process_words("我在GitHub上提交了一个PR"), 10);
        assert_eq!(count_post_process_words("こんにちは、世界！"), 7);
        // Thai has no spaces either, so every letter and vowel sign counts.
        assert_eq!(count_post_process_words("สวัสดีครับ"), 10);
    }

    #[test]
    fn short_dictation_skip_threshold_respects_boundaries_and_manual_override() {
        use super::{
            short_dictation_post_process_skip, should_show_preview_processing_before_insert,
            text_for_post_process_length_check,
        };

        let mut settings = get_default_settings();
        settings.post_process_enabled = true;
        settings.post_process_skip_short_min_words = 15;

        let fourteen = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
        let fifteen = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen";

        // Disabled by default: never skips.
        assert_eq!(short_dictation_post_process_skip(&settings, fourteen, false), None);

        settings.post_process_skip_short_enabled = true;
        assert_eq!(
            short_dictation_post_process_skip(&settings, fourteen, false),
            Some((14, 15))
        );
        assert_eq!(short_dictation_post_process_skip(&settings, fifteen, false), None);

        // Explicit/manual runs bypass the threshold.
        assert_eq!(short_dictation_post_process_skip(&settings, fourteen, true), None);

        // Out-of-range thresholds in hand-edited settings are clamped to 1..=500.
        settings.post_process_skip_short_min_words = 0;
        assert_eq!(short_dictation_post_process_skip(&settings, "", false), Some((0, 1)));
        assert_eq!(short_dictation_post_process_skip(&settings, "hello", false), None);
        settings.post_process_skip_short_min_words = 9999;
        assert_eq!(
            short_dictation_post_process_skip(&settings, fifteen, false),
            Some((15, 500))
        );

        // Preview LLM-processing indicator also respects the skip threshold.
        settings.post_process_skip_short_min_words = 15;
        assert!(!should_show_preview_processing_before_insert(
            &settings, None, fourteen, true, false
        ));
        assert!(should_show_preview_processing_before_insert(
            &settings, None, fifteen, true, false
        ));

        // Pre-LLM text replacements are reflected in the length check.
        settings.text_replacements_enabled = true;
        settings.text_replacements_before_llm = true;
        settings.post_process_skip_short_min_words = 3;
        settings.text_replacements = vec![TextReplacement {
            id: "expand".into(),
            from: "brb".into(),
            to: "be right back soon".into(),
            enabled: true,
            case_sensitive: false,
            is_regex: false,
        }];
        let effective = text_for_post_process_length_check(&settings, "brb");
        assert_eq!(effective.as_ref(), "be right back soon");
        assert_eq!(short_dictation_post_process_skip(&settings, &effective, false), None);
    }

    #[test]
    fn skipped_short_dictation_produces_clean_non_failed_history() {
        let mut settings = get_default_settings();
        settings.post_process_enabled = true;
        settings.post_process_skip_short_enabled = true;
        settings.post_process_skip_short_min_words = 15;

        // Without text replacements: raw text only, not marked as post_process_requested.
        let clean = finish_transcription_output(
            &settings,
            "hello world",
            "hello world".into(),
            false,
            None,
            false,
            None,
            None,
            false,
        );
        assert_eq!(clean.final_text, "hello world");
        assert!(!clean.llm_post_processed);
        assert!(!clean.post_process_requested);
        assert_eq!(clean.post_processed_text, None);
        assert_eq!(clean.post_process_prompt, None);
        assert_eq!(clean.post_process_metadata, None);

        // With post-LLM text replacements: replacements still apply cleanly.
        settings.text_replacements_enabled = true;
        settings.text_replacements_before_llm = false;
        settings.text_replacements = vec![TextReplacement {
            id: "tr_short".into(),
            from: "teh".into(),
            to: "the".into(),
            enabled: true,
            case_sensitive: true,
            is_regex: false,
        }];
        let replaced = finish_transcription_output(
            &settings,
            "teh cat",
            "teh cat".into(),
            false,
            None,
            false,
            None,
            None,
            false,
        );
        assert_eq!(replaced.final_text, "the cat");
        assert!(!replaced.llm_post_processed);
        assert!(!replaced.post_process_requested);
        assert_eq!(replaced.post_processed_text.as_deref(), Some("the cat"));
        assert_eq!(replaced.post_process_metadata, None);
    }

    #[test]
    fn allows_post_process_for_soniox_non_live_routes() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.soniox_model = "stt-rt-v6".to_string();
        settings.soniox_live_enabled = false;

        assert!(post_process_allowed_for_output_route(&settings, None));

        settings.soniox_live_enabled = true;
        settings.soniox_model = "stt-async-v4".to_string();
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn allows_post_process_for_soniox_live_preview_only() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.soniox_model = "stt-rt-v6".to_string();
        settings.soniox_live_enabled = true;
        settings.preview_output_only_enabled = false;
        settings.soniox_live_preview_enabled = false;

        assert!(!post_process_allowed_for_output_route(&settings, None));

        settings.preview_output_only_enabled = true;
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn automatic_post_process_follows_output_route_for_soniox_and_deepgram() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.soniox_model = "stt-rt-v6".to_string();
        settings.deepgram_model = "nova-3".to_string();
        settings.preview_output_only_enabled = false;
        settings.soniox_live_preview_enabled = false;

        for provider in [
            TranscriptionProvider::RemoteSoniox,
            TranscriptionProvider::RemoteDeepgram,
        ] {
            settings.transcription_provider = provider;
            settings.soniox_live_enabled = true;
            settings.deepgram_live_enabled = true;

            // Realtime text goes straight into the target: nothing may replace it.
            settings.preview_output_only_enabled = false;
            assert!(!post_process_allowed_for_output_route(&settings, None));
            for id in ["send_to_extension", "send_to_extension_with_selection", crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID] {
                assert!(post_process_allowed_for_binding(&settings, None, Some(id)));
            }
            assert!(!post_process_allowed_for_binding(&settings, None, Some("transcribe")));

            // Held in Preview: still reversible.
            settings.preview_output_only_enabled = true;
            assert!(post_process_allowed_for_output_route(&settings, None));

            // Live off: final-only transcription.
            settings.preview_output_only_enabled = false;
            settings.soniox_live_enabled = false;
            settings.deepgram_live_enabled = false;
            assert!(post_process_allowed_for_output_route(&settings, None));
        }

        // Non-realtime model with live switched on is a final-only route too.
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.soniox_live_enabled = true;
        settings.soniox_model = "stt-async-v4".to_string();
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn skips_post_process_for_native_direct_live_output() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::Local;
        settings.selected_model = "streaming-model".to_string();
        settings.native_streaming_live_output_models = vec![settings.selected_model.clone()];

        assert!(!post_process_allowed_for_output_route(&settings, None));

        settings.native_streaming_live_output_models.clear();
        settings.preview_output_only_enabled = true;
        settings.local_preview_auto_flush_enabled = true;
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn allows_post_process_for_deepgram_live_preview_only() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteDeepgram;
        settings.deepgram_model = "nova-3".to_string();
        settings.deepgram_live_enabled = true;
        settings.preview_output_only_enabled = false;
        settings.soniox_live_preview_enabled = false;

        assert!(!post_process_allowed_for_output_route(&settings, None));

        settings.soniox_live_preview_enabled = true;
        assert!(post_process_allowed_for_output_route(&settings, None));

        settings.soniox_live_preview_enabled = false;
        settings.deepgram_live_enabled = false;
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn allows_post_process_for_openai_realtime_preview_only() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "openai".to_string();
        settings.remote_stt.model_id = "gpt-live-transcribe".to_string();
        settings.openai_realtime_whisper_flatten_enabled = false;
        settings.preview_output_only_enabled = false;
        settings.soniox_live_preview_enabled = false;

        assert!(!post_process_allowed_for_output_route(&settings, None));

        settings.preview_output_only_enabled = true;
        assert!(post_process_allowed_for_output_route(&settings, None));
    }

    #[test]
    fn buffered_key_actions_allow_post_process_for_live_providers() {
        for (provider, preset, model) in [
            (TranscriptionProvider::Local, "", ""),
            (TranscriptionProvider::RemoteSoniox, "", ""),
            (TranscriptionProvider::RemoteDeepgram, "", ""),
            (TranscriptionProvider::RemoteOpenAiCompatible, "openai", "gpt-live-transcribe"),
            (TranscriptionProvider::RemoteOpenAiCompatible, "google", "gemini-3.5-transcribe-live"),
            (TranscriptionProvider::RemoteOpenAiCompatible, "reson8", "rumble-2"),
            (TranscriptionProvider::RemoteOpenAiCompatible, "elevenlabs", "scribe_v3_live"),
        ] {
            let mut settings = get_default_settings();
            settings.transcription_provider = provider;
            settings.selected_model = "streaming-model".into();
            settings.native_streaming_live_output_models = vec![settings.selected_model.clone()];
            settings.soniox_model = "stt-rt-v6".into();
            settings.soniox_live_enabled = true;
            settings.deepgram_model = "nova-3".into();
            settings.deepgram_live_enabled = true;
            settings.remote_stt.provider_preset = preset.into();
            settings.remote_stt.model_id = model.into();
            settings.openai_realtime_whisper_flatten_enabled = false;
            settings.preview_output_only_enabled = false;
            settings.soniox_live_preview_enabled = false;
            settings.paste_method = PasteMethod::CtrlV;
            settings.auto_submit = false;
            settings.transcription_output_defaults.before_insert_key = None;
            assert!(!post_process_allowed_for_output_route(&settings, None));

            settings.auto_submit = true;
            assert!(post_process_allowed_for_output_route(&settings, None));
            settings.auto_submit = false;
            settings.transcription_output_defaults.before_insert_key = Some("enter".into());
            assert!(post_process_allowed_for_output_route(&settings, None));
            settings.paste_method = PasteMethod::None;
            assert!(!post_process_allowed_for_output_route(&settings, None));
        }
    }

    #[test]
    fn profile_output_overrides_control_post_process_buffering() {
        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "editor", "name": "Editor", "language": "auto", "translate_to_english": false,
            "output_settings": { "auto_submit": false, "before_insert_key": "" }
        })).unwrap();
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.soniox_model = "stt-rt-v6".into();
        settings.soniox_live_enabled = true;
        settings.preview_output_only_enabled = false;
        settings.soniox_live_preview_enabled = false;
        settings.auto_submit = true;
        settings.transcription_output_defaults.before_insert_key = Some("enter".into());
        settings.transcription_profiles.push(profile.clone());
        assert!(!post_process_allowed_for_output_route(&settings, Some(&profile)));
        assert!(post_process_allowed_for_output_route(&settings, None));

        // Unset fields use the program defaults (no keys), not the Default profile's keys.
        profile.output_settings.auto_submit = None;
        profile.output_settings.before_insert_key = None;
        settings.transcription_profiles[0] = profile.clone();
        assert!(!post_process_allowed_for_output_route(&settings, Some(&profile)));
        profile.output_settings.auto_submit = Some(true);
        settings.transcription_profiles[0] = profile.clone();
        assert!(post_process_allowed_for_output_route(&settings, Some(&profile)));
    }

    #[test]
    fn cloud_live_buffer_until_stop_applies_to_all_cloud_live_models_only() {
        for (provider, preset, model, is_cloud_live) in [
            (TranscriptionProvider::Local, "", "", false),
            (TranscriptionProvider::RemoteSoniox, "", "", true),
            (TranscriptionProvider::RemoteDeepgram, "", "", true),
            (TranscriptionProvider::RemoteOpenAiCompatible, "openai", "gpt-live-transcribe", true),
            (TranscriptionProvider::RemoteOpenAiCompatible, "google", "gemini-3.5-transcribe-live", true),
            (TranscriptionProvider::RemoteOpenAiCompatible, "reson8", "rumble-2", true),
            (TranscriptionProvider::RemoteOpenAiCompatible, "elevenlabs", "scribe_v3_live", true),
        ] {
            let mut settings = get_default_settings();
            settings.transcription_provider = provider;
            settings.selected_model = "streaming-model".into();
            settings.native_streaming_live_output_models = vec![settings.selected_model.clone()];
            settings.soniox_model = "stt-rt-v6".into();
            settings.soniox_live_enabled = true;
            settings.deepgram_model = "nova-3".into();
            settings.deepgram_live_enabled = true;
            settings.remote_stt.provider_preset = preset.into();
            settings.remote_stt.model_id = model.into();
            settings.openai_realtime_whisper_flatten_enabled = false;
            settings.preview_output_only_enabled = false;
            settings.soniox_live_preview_enabled = false;
            settings.paste_method = PasteMethod::CtrlV;
            settings.auto_submit = false;
            settings.transcription_output_defaults.before_insert_key = None;
            settings.transcription_output_defaults.buffer_live_output_until_stop = Some(true);

            assert_eq!(buffers_cloud_live_output_for_route(&settings, None), is_cloud_live);
            assert_eq!(post_process_allowed_for_output_route(&settings, None), is_cloud_live);

            // Preview always takes precedence over buffered cloud-live insertion.
            settings.preview_output_only_enabled = true;
            assert!(!buffers_cloud_live_output_for_route(&settings, None));

            // PasteMethod::None inserts nothing, so buffering does not activate.
            settings.preview_output_only_enabled = false;
            settings.paste_method = PasteMethod::None;
            assert!(!buffers_cloud_live_output_for_route(&settings, None));
            assert!(!post_process_allowed_for_output_route(&settings, None));
        }
    }

    #[test]
    fn cloud_live_output_route_adapter_isolates_preview_buffered_and_direct_modes() {
        let settings = get_default_settings();
        let binding = "test_cloud_live_output_route";
        let _ = take_stream_chunk_processor(binding);

        let preview = CloudLiveOutputRoute::resolve(true, true, binding, &settings);
        assert!(preview.chunk_callback(|_| Arc::new(|_| {})).is_none());
        assert!(preview.chunk_callback_factory::<(), _>(|_| Arc::new(|_| Arc::new(|_| {}))).is_none());
        assert!(take_stream_chunk_processor(binding).is_none());

        let buffered = CloudLiveOutputRoute::resolve(false, true, binding, &settings);
        let direct_called = Arc::new(AtomicBool::new(false));
        let direct_called_clone = Arc::clone(&direct_called);
        let sink = buffered.chunk_callback(move |_| {
            direct_called_clone.store(true, Ordering::Release);
            Arc::new(|_| {})
        });
        assert!(sink.is_some());
        sink.unwrap()("chunk".into());
        let factory = buffered.chunk_callback_factory::<(), _>(move |_| {
            Arc::new(|_| Arc::new(|_| {}))
        });
        assert!(factory.is_some());
        factory.unwrap()(Arc::new(()))("chunk".into());
        assert!(!direct_called.load(Ordering::Acquire));
        assert!(take_stream_chunk_processor(binding).is_none());

        let direct = CloudLiveOutputRoute::resolve(false, false, binding, &settings);
        let direct_called_clone = Arc::clone(&direct_called);
        let cb = direct.chunk_callback(move |_| {
            direct_called_clone.store(true, Ordering::Release);
            Arc::new(|_| {})
        });
        assert!(cb.is_some());
        assert!(direct_called.load(Ordering::Acquire));
        assert!(take_stream_chunk_processor(binding).is_some());
    }

    #[test]
    fn filters_openai_realtime_keywords_by_line_and_rejects_invalid_characters() {
        assert_eq!(
            parse_openai_realtime_keywords(
                " AivoRelay\n\nDeepgram\n<invalid>\nAC-42\nbad\rcarriage ",
            ),
            Some(vec![
                "AivoRelay".to_string(),
                "Deepgram".to_string(),
                "AC-42".to_string(),
            ])
        );
        assert_eq!(parse_openai_realtime_keywords(" \n<invalid>\n"), None);
    }

    #[test]
    fn elevenlabs_routing_distinguishes_completed_only_from_live_and_scopes_by_provider_and_preset() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();

        assert!(should_use_elevenlabs_realtime_live(&settings));
        assert!(should_use_live_streaming(&settings));
        assert!(!post_process_allowed_for_output_route(&settings, None));

        // Explicit completed-dictation / file model must stay non-live.
        settings.remote_stt.model_id = "scribe_v3".to_string();
        assert!(!should_use_elevenlabs_realtime_live(&settings));
        assert!(!should_use_live_streaming(&settings));
        assert!(post_process_allowed_for_output_route(&settings, None));

        // Other presets with the same model ID must never trigger ElevenLabs live routing.
        settings.remote_stt.provider_preset = "openai".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        assert!(!should_use_elevenlabs_realtime_live(&settings));
        assert!(!should_use_live_streaming(&settings));

        // Non-RemoteOpenAiCompatible top-level providers must ignore remote_stt ElevenLabs values.
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        assert!(!should_use_elevenlabs_realtime_live(&settings));
    }

    #[test]
    fn elevenlabs_profile_override_switches_effective_live_routing_and_options() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3".to_string();
        settings.selected_language = "en".to_string();
        settings.custom_words_enabled = true;
        settings.custom_words = vec!["AivoRelay".to_string(), "Scribe".to_string()];

        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_el_live",
            "name": "ElevenLabs Live",
            "language": "fr",
            "translate_to_english": false,
            "stt_model_selection_override": {
                "provider": "remote_openai_compatible",
                "provider_preset": "elevenlabs",
                "model_id": "scribe_v3_live"
            }
        }))
        .unwrap();
        settings.transcription_profiles.push(profile.clone());

        let effective_live = settings_with_model_override_for_binding(
            settings.clone(),
            "transcribe_profile_el_live",
        )
        .unwrap();
        assert!(should_use_elevenlabs_realtime_live(&effective_live));
        assert!(should_use_live_streaming(&effective_live));
        assert_eq!(
            effective_live.remote_stt.base_url,
            "https://api.elevenlabs.io/v1"
        );

        let effective_profile = resolve_profile_for_binding(&effective_live, "transcribe_profile_el_live");
        let dictation_opts = build_elevenlabs_realtime_options(
            &effective_live,
            effective_profile,
            "transcribe_profile_el_live",
        );
        assert_eq!(dictation_opts.language_code.as_deref(), Some("fr"));
        assert!(!dictation_opts.diarize);
        assert!(dictation_opts.show_preview);
        assert_eq!(
            dictation_opts.keyterm_library,
            vec!["AivoRelay".to_string(), "Scribe".to_string()]
        );

        // Switching the profile override back to completed-only scribe_v3 disables live routing.
        profile.stt_model_selection_override = Some(crate::settings::SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            provider_preset: "elevenlabs".to_string(),
            model_id: "scribe_v3".to_string(),
        });
        settings.transcription_profiles[0] = profile;
        let effective_file =
            settings_with_model_override_for_binding(settings, "transcribe_profile_el_live").unwrap();
        assert!(!should_use_elevenlabs_realtime_live(&effective_file));
        assert!(!should_use_live_streaming(&effective_file));
    }

    #[test]
    fn build_elevenlabs_options_scopes_diarize_preview_and_keyterms() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        settings.remote_stt.base_url = "https://api.elevenlabs.io/v1".to_string();
        settings.selected_language = "es".to_string();
        settings.custom_words_enabled = false;
        settings.custom_words = vec!["IgnoredTerm".to_string()];
        settings.live_sound_enable_speaker_diarization = true;

        let dictation = build_elevenlabs_realtime_options(&settings, None, "transcribe");
        assert_eq!(dictation.language_code.as_deref(), Some("es"));
        assert!(!dictation.diarize);
        assert!(dictation.show_preview);
        assert!(dictation.keyterm_library.is_empty());

        let replay = build_elevenlabs_realtime_options(
            &settings,
            None,
            crate::managers::history_replay::HISTORY_REPLAY_BINDING,
        );
        assert!(!replay.diarize);
        assert!(!replay.show_preview);

        let live_monitor = build_elevenlabs_options_for_live_sound(&settings);
        assert!(live_monitor.diarize);
        assert!(!live_monitor.show_preview);
    }

    #[test]
    fn build_reson8_options_scopes_interim_and_preview() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset =
            crate::url_security::REMOTE_STT_PRESET_RESON8.to_string();
        settings.remote_stt.model_id =
            crate::url_security::REMOTE_STT_RESON8_DEFAULT_MODEL.to_string();
        settings.selected_language = "en".to_string();
        settings.soniox_live_preview_enabled = false;
        settings.preview_output_only_enabled = false;

        let direct = build_reson8_realtime_options(&settings, None, "transcribe");
        assert!(direct.show_preview);
        assert!(!direct.include_interim);

        let mut live_preview_settings = settings.clone();
        live_preview_settings.soniox_live_preview_enabled = true;
        let live_preview = build_reson8_realtime_options(&live_preview_settings, None, "transcribe");
        assert!(live_preview.show_preview);
        assert!(live_preview.include_interim);

        let preview_profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "profile_reson8_preview",
            "name": "Reson8 Preview",
            "language": "en",
            "translate_to_english": false,
            "preview_output_only_enabled": true
        }))
        .unwrap();
        let profile_preview =
            build_reson8_realtime_options(&settings, Some(&preview_profile), "transcribe");
        assert!(profile_preview.show_preview);
        assert!(profile_preview.include_interim);

        let replay = build_reson8_realtime_options(
            &live_preview_settings,
            Some(&preview_profile),
            crate::managers::history_replay::HISTORY_REPLAY_BINDING,
        );
        assert!(!replay.show_preview);
        assert!(!replay.include_interim);

        let live_monitor = build_reson8_options_for_live_sound(&settings);
        assert!(!live_monitor.show_preview);
        assert!(live_monitor.include_interim);
    }

    #[test]
    fn build_elevenlabs_options_normalizes_stale_base_url_to_canonical_endpoint() {
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        settings.remote_stt.base_url = "https://stale-proxy.example.com/v1".to_string();

        let dictation = build_elevenlabs_realtime_options(&settings, None, "transcribe");
        assert_eq!(
            dictation.base_url,
            crate::url_security::REMOTE_STT_ELEVENLABS_BASE_URL
        );

        let live_monitor = build_elevenlabs_options_for_live_sound(&settings);
        assert_eq!(
            live_monitor.base_url,
            crate::url_security::REMOTE_STT_ELEVENLABS_BASE_URL
        );

        // Even with an invalid/non-preset base_url, fallback yields canonical ElevenLabs endpoint.
        settings.remote_stt.provider_preset = "custom".to_string();
        settings.remote_stt.base_url = "http://not-allowed.example.com/v1".to_string();
        let fallback = build_elevenlabs_realtime_options(&settings, None, "transcribe");
        assert_eq!(
            fallback.base_url,
            crate::url_security::REMOTE_STT_ELEVENLABS_BASE_URL
        );
    }

    #[test]
    fn live_sound_use_live_streaming_enables_scribe_v3_live_and_rejects_scribe_v3() {
        let mut settings = get_default_settings();
        settings.live_sound_transcription_provider =
            crate::settings::LiveSoundTranscriptionProvider::from_transcription_provider(
                TranscriptionProvider::RemoteOpenAiCompatible,
            )
            .unwrap();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        settings.remote_stt.provider_preset = "elevenlabs".to_string();
        settings.remote_stt.model_id = "scribe_v3_live".to_string();
        assert!(live_sound_use_live_streaming(&settings));

        settings.remote_stt.model_id = "scribe_v3".to_string();
        assert!(!live_sound_use_live_streaming(&settings));
    }
}

pub(crate) async fn process_transcription_output(
    app: &AppHandle,
    settings: &AppSettings,
    transcription: &str,
    profile_id: Option<&str>,
    current_app: &str,
    force_post_process: bool,
) -> Option<ProcessedTranscription> {
    process_transcription_output_with_live_insert(
        app,
        settings,
        transcription,
        profile_id,
        current_app,
        force_post_process,
        None,
        false,
        None,
        None,
    )
    .await
}

/// Same pipeline as `process_transcription_output`, but without touching dictation state:
/// it neither consumes a pending Decapitalize-After-Edit nor records the text as
/// `${short_prev_transcript}` context. Used by Benchmark so runs stay independent; the
/// short-dictation skip is off so a short sample still measures the LLM.
pub(crate) async fn process_transcription_output_isolated(
    app: &AppHandle,
    settings: &AppSettings,
    transcription: &str,
    profile_id: Option<&str>,
    current_app: &str,
) -> Option<ProcessedTranscription> {
    let settings = AppSettings {
        post_process_skip_short_enabled: false,
        ..settings.clone()
    };
    process_transcription_output_with_live_insert(
        app,
        &settings,
        transcription,
        profile_id,
        current_app,
        false,
        None,
        true,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn process_transcription_output_with_live_insert(
    app: &AppHandle,
    settings: &AppSettings,
    transcription: &str,
    profile_id: Option<&str>,
    current_app: &str,
    force_post_process: bool,
    mut live: Option<&mut LlmLiveInsert>,
    isolated: bool,
    recording: Option<u64>,
    binding_id: Option<&str>,
) -> Option<ProcessedTranscription> {
    let mut final_text = transcription.to_string();
    let mut llm_processed = false;
    let mut post_process_prompt: Option<String> = None;
    let mut post_process_metadata: Option<crate::managers::history::PostProcessHistoryMetadata> = None;

    // Look up the profile if a custom profile is being used
    let profile = profile_id
        .filter(|id| *id != "default")
        .and_then(|id| settings.transcription_profile(id));
    let mut post_process_requested = if force_post_process {
        post_process_allowed_for_binding(settings, profile, binding_id)
    } else {
        post_process_requested_for_binding(settings, profile, binding_id)
    };

    // Apply text replacements BEFORE LLM if configured
    if settings.text_replacements_before_llm {
        final_text = apply_configured_text_replacements(settings, &final_text);
    }

    if should_run_transcription_post_process(post_process_requested, &final_text) {
        if let Some((word_count, min_words)) =
            short_dictation_post_process_skip(settings, &final_text, force_post_process)
        {
            info!(
                "Skipping LLM post-processing for short dictation ({} word(s) < {} minimum)",
                word_count, min_words
            );
            if let Some(operation_id) = recording {
                crate::managers::subscription_cli::pool::release_unclaimed(
                    crate::managers::subscription_cli::pool::text_key(operation_id),
                );
            }
            // Clear requested flag so History does not classify the intentional skip
            // as a failed LLM call.
            post_process_requested = false;
        }
    }

    if should_run_transcription_post_process(post_process_requested, &final_text) {
        let template_context =
            build_llm_template_context(app, settings, profile, current_app, &final_text, "", "");

        match maybe_post_process_transcription(
            app,
            settings,
            profile,
            &template_context,
            force_post_process,
            live.as_deref_mut(),
            recording,
            if isolated { "benchmark_postprocess" } else { "postprocess" },
        )
        .await
        {
            PostProcessTranscriptionOutcome::Skipped => {}
            PostProcessTranscriptionOutcome::Cancelled => {
                return None;
            }
            PostProcessTranscriptionOutcome::Failed {
                prompt_template,
                mut metadata,
            } => {
                metadata.status = Some(crate::managers::history::PostProcessHistoryStatus::Failed);
                post_process_prompt = prompt_template;
                post_process_metadata = Some(metadata);
            }
            PostProcessTranscriptionOutcome::Processed {
                text,
                prompt_template,
                metadata,
            } => {
                final_text = text;
                llm_processed = true;
                post_process_prompt = Some(prompt_template);
                post_process_metadata = Some(metadata);
            }
        }
    }

    let processed = finish_transcription_output(
        settings,
        transcription,
        final_text,
        llm_processed,
        post_process_prompt,
        post_process_requested,
        post_process_metadata,
        live.as_deref().filter(|live| live.completed).map(|live| &live.processor),
        !isolated,
    );

    // Keep recent transcript context per app for prompt variable ${short_prev_transcript}.
    // Use raw transcription (before post-processing) to avoid compounding LLM output.
    if !isolated {
        update_short_prev_transcript(settings, current_app, transcription);
    }

    Some(processed)
}

fn apply_configured_text_replacements(settings: &AppSettings, text: &str) -> String {
    if settings.text_replacements_enabled && !settings.text_replacements.is_empty() {
        let original_len = text.len();
        let result = crate::settings::apply_text_replacements(text, &settings.text_replacements);
        if result.len() != original_len {
            debug!(
                "Text replacements applied: {} chars -> {} chars",
                original_len,
                result.len()
            );
        }
        result
    } else {
        text.to_string()
    }
}

/// Output steps after the LLM. History keeps the text after text replacements, so it
/// shows what the user got; the raw transcript stays available separately.
#[allow(clippy::too_many_arguments)]
fn finish_transcription_output(
    settings: &AppSettings,
    transcription: &str,
    mut final_text: String,
    llm_processed: bool,
    post_process_prompt: Option<String>,
    post_process_requested: bool,
    post_process_metadata: Option<crate::managers::history::PostProcessHistoryMetadata>,
    streamed_output: Option<&crate::llm_live_output::LlmLiveOutputProcessor>,
    consume_decapitalize: bool,
) -> ProcessedTranscription {
    // The stream already owns replacements, leading whitespace and decapitalize.
    // History and the final clipboard reuse it, including intentionally empty output.
    if let Some(streamed_output) = streamed_output {
        return ProcessedTranscription {
            final_text: streamed_output.final_text(settings),
            llm_post_processed: llm_processed,
            post_processed_text: Some(streamed_output.replaced_text().to_string()),
            post_process_prompt,
            post_process_requested,
            post_process_metadata,
        };
    }
    // Apply text replacements AFTER LLM if NOT configured for before
    if !settings.text_replacements_before_llm {
        final_text = apply_configured_text_replacements(settings, &final_text);
    }
    let post_processed_text =
        (llm_processed || final_text != transcription).then(|| final_text.clone());
    // A failed LLM attempt keeps its prompt and metadata even when text replacements
    // changed the text; the history status tells the UI the LLM output was not used.

    // If the user recently edited text manually (for example with Backspace),
    // lower the first alphabetic uppercase character in the next matching output.
    if consume_decapitalize {
        final_text = crate::text_replacement_decapitalize::maybe_decapitalize_next_chunk_standard(
            &final_text,
        );
    }

    final_text = apply_output_whitespace_policy_for_settings(&final_text, settings);

    ProcessedTranscription {
        final_text,
        llm_post_processed: llm_processed,
        post_processed_text,
        post_process_prompt,
        post_process_requested,
        post_process_metadata,
    }
}

/// Applies Chinese conversion, LLM post-processing and saves to history.
///
/// `profile_id` is the ID of the active transcription profile (e.g., "default" or "profile_1234").
/// If a custom profile is used, its LLM settings will be applied for post-processing.
///
/// Text replacement order is controlled by `text_replacements_before_llm`:
/// - When true:  STT → Text Replacement → LLM → Output
/// - When false: STT → LLM → Text Replacement → Output (default)
async fn apply_post_processing_and_history(
    app: &AppHandle,
    binding_id: &str,
    settings: &AppSettings,
    transcription: String,
    samples: Vec<f32>,
    profile_id: Option<String>,
    current_app: &str,
    pre_saved_file_name: Option<String>,
    failed_history_entry_id: Option<i64>,
    force_post_process: bool,
    operation_stamp: Option<OperationStamp>,
    live: Option<&mut LlmLiveInsert>,
    language_decision: Option<crate::language_detection::LanguageDecision>,
) -> Option<String> {
    let processed = process_transcription_output_with_live_insert(
        app,
        settings,
        &transcription,
        profile_id.as_deref(),
        current_app,
        force_post_process,
        live,
        false,
        operation_stamp.map(|stamp| stamp.operation_id),
        Some(binding_id),
    )
    .await;
    // A caller that saved the audio beforehand also handles its cancellation.
    let save_if_cancelled = operation_stamp.is_some() && pre_saved_file_name.is_none();
    let Some(mut processed) = processed else {
        if save_if_cancelled {
            maybe_save_cancelled_dictation_recording(app, binding_id, None, samples);
        }
        return None;
    };

    if let Some(stamp) = operation_stamp {
        if !stamp.is_current(app) || stamp.was_cancelled(app) {
            debug!(
                "Discarding processed output for stale operation {} before history/output side effects",
                stamp.operation_id
            );
            if save_if_cancelled {
                maybe_save_cancelled_dictation_recording(app, binding_id, None, samples);
            }
            return None;
        }
    }

    if let Some(stamp) = operation_stamp {
        crate::notices::succeed(app, "dictation", stamp.operation_id);
    }
    if let Some(astra) = crate::managers::astra_stt::history_route() {
        processed.post_process_metadata.get_or_insert_with(Default::default).astra = Some(astra);
    }
    let hm = Arc::clone(&app.state::<Arc<HistoryManager>>());
    let history_app = app.clone();
    let binding_id = binding_id.to_string();
    tauri::async_runtime::spawn(async move {
        if let Some(stamp) = operation_stamp {
            if stamp.was_cancelled(&history_app) {
                debug!(
                    "Skipping queued history write for cancelled operation {}",
                    stamp.operation_id
                );
                maybe_save_cancelled_dictation_recording(
                    &history_app,
                    &binding_id,
                    pre_saved_file_name,
                    samples,
                );
                return;
            }
        }
        let save_result = if let Some(id) = failed_history_entry_id {
            hm.update_transcription(
                id,
                transcription,
                processed.post_process_requested,
                processed.post_processed_text.clone(),
                processed.post_process_prompt.clone(),
                language_decision,
                processed.post_process_metadata.clone(),
            )
        } else if let Some(file_name) = pre_saved_file_name {
            hm.save_entry_with_language(
                file_name,
                transcription,
                processed.post_process_requested,
                processed.post_processed_text.clone(),
                processed.post_process_prompt.clone(),
                language_decision,
                processed.post_process_metadata.clone(),
            )
        } else {
            hm.save_transcription(
                samples,
                transcription,
                processed.post_process_requested,
                processed.post_processed_text.clone(),
                processed.post_process_prompt.clone(),
                language_decision,
                processed.post_process_metadata.clone(),
            )
            .await
        };

        if let Err(e) = save_result {
            error!("Failed to save transcription to history: {}", e);
        }
    });

    Some(processed.final_text)
}

// ============================================================================

fn build_extension_message(
    app: &AppHandle,
    settings: &AppSettings,
    instruction: &str,
    selection: &str,
    current_app: &str,
) -> String {
    let instruction_trimmed = instruction.trim();
    let selection_trimmed = selection.trim();

    if instruction_trimmed.is_empty() {
        if settings.send_to_extension_with_selection_allow_no_voice {
            let system_prompt = settings
                .send_to_extension_with_selection_no_voice_system_prompt
                .trim();
            if system_prompt.is_empty() {
                return selection_trimmed.to_string();
            } else {
                return format!("SYSTEM:\n{}\n\n{}", system_prompt, selection_trimmed);
            }
        } else {
            return String::new();
        }
    }

    if selection_trimmed.is_empty() {
        return instruction_trimmed.to_string();
    }

    let user_template = settings.send_to_extension_with_selection_user_prompt.trim();
    let user_message = if user_template.is_empty() {
        format!(
            "INSTRUCTION:\n{}\n\nTEXT:\n{}",
            instruction_trimmed, selection
        )
    } else {
        let template_context = build_llm_template_context(
            app,
            settings,
            None,
            current_app,
            selection_trimmed,
            instruction_trimmed,
            selection_trimmed,
        );
        apply_llm_template_vars(user_template, &template_context)
    };

    let system_prompt = settings
        .send_to_extension_with_selection_system_prompt
        .trim();
    if system_prompt.is_empty() {
        user_message
    } else {
        format!("SYSTEM:\n{}\n\n{}", system_prompt, user_message)
    }
}

fn checked_ai_replacement(mut content: String, filter_zero_width: bool) -> Result<String, String> {
    if filter_zero_width {
        content.retain(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'));
    }
    if content.trim().is_empty() {
        return Err("LLM API response is empty".to_string());
    }
    Ok(content)
}

async fn ai_replace_with_llm(
    app: &AppHandle,
    settings: &AppSettings,
    selected_text: &str,
    instruction: &str,
    current_app: &str,
    operation_id: u64,
    recording: u64,
) -> Result<String, String> {
    let provider = settings
        .active_ai_replace_provider()
        .cloned()
        .ok_or_else(|| "No LLM provider configured".to_string())?;

    let model = settings.ai_replace_model(&provider.id);

    if model.trim().is_empty() {
        return Err(format!(
            "No model configured for provider '{}'",
            provider.label
        ));
    }

    let selected_text_trimmed = selected_text.trim();
    let selected_text_len = selected_text.chars().count();
    let max_chars = settings.ai_replace_max_chars.max(1);
    if !selected_text_trimmed.is_empty() && selected_text_len > max_chars {
        return Err(format!(
            "Selected text is too long for AI Replace ({} chars, limit is {}).",
            selected_text_len, max_chars
        ));
    }

    let (system_prompt, user_template) =
        if instruction.trim().is_empty() && settings.ai_replace_allow_quick_tap {
            (
                settings.ai_replace_quick_tap_system_prompt.clone(),
                settings.ai_replace_quick_tap_user_prompt.clone(),
            )
        } else if selected_text_trimmed.is_empty() && settings.ai_replace_allow_no_selection {
            (
                settings.ai_replace_no_selection_system_prompt.clone(),
                settings.ai_replace_no_selection_user_prompt.clone(),
            )
        } else {
            (
                settings.ai_replace_system_prompt.clone(),
                settings.ai_replace_user_prompt.clone(),
            )
        };
    if user_template.trim().is_empty() {
        return Err("AI replace prompt template is empty".to_string());
    }

    let active_profile = if settings.active_profile_id == "default" {
        None
    } else {
        settings.transcription_profile(&settings.active_profile_id)
    };

    let template_context = build_llm_template_context(
        app,
        settings,
        active_profile,
        current_app,
        selected_text,
        instruction,
        selected_text,
    );

    let user_prompt = apply_llm_template_vars(&user_template, &template_context);
    let system_prompt = apply_llm_template_vars(&system_prompt, &template_context);

    debug!(
        "AI replace LLM request using provider '{}' (model: {})",
        provider.id, model
    );


    // Build reasoning config from settings
    let reasoning_config = crate::llm_client::ReasoningConfig::from_user_toggle(
        settings.ai_replace_reasoning_enabled,
        settings.ai_replace_reasoning_budget,
    );

    let request = CompletionRequest {
        provider, model, system: Some(system_prompt), user: user_prompt, reasoning: reasoning_config,
        feature: LlmFeature::AiReplace, recording: Some(recording), profile: Some(settings.active_profile_id.clone()),
        stream: false, cancel: app.state::<Arc<LlmOperationTracker>>().token_for(operation_id),
    };
    match llm_dispatch::complete(app, settings, request, &mut llm_dispatch::Collect).await {
        Ok(answer) if answer.truncated => Err("AI Replace stopped because the LLM response was truncated.".to_string()),
        Ok(llm_dispatch::Answer { content: Some(content), .. }) => {
            let content = checked_ai_replacement(content, settings.zero_width_filter_enabled)?;
            debug!("AI replace LLM response length: {} chars", content.len());
            Ok(content)
        }
        Ok(_) => Err("LLM API response has no content".to_string()),
        Err(e) => Err(format!("LLM request failed: {}", e)),
    }
}

pub(crate) fn start_shared_hold(app: &AppHandle, binding_id: &str, shortcut_str: &str, press: &crate::platform_shortcuts::SharedPress) {
    TranscribeAction.start_with_press(app, binding_id, shortcut_str, Some(press));
}

impl TranscribeAction {
    fn start_with_press(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str, shared: Option<&crate::platform_shortcuts::SharedPress>) {
        if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
            && crate::webview_mode::webviews_disabled()
        {
            warn!("Live Monitor is unavailable in no-WebView mode");
            reset_toggle_state(app, binding_id);
            return;
        }

        let start_time = Instant::now();
        debug!("TranscribeAction::start called for binding: {}", binding_id);

        let from_cli = shortcut_str == "CLI" || shortcut_str == "CLI_POST_PROCESS";
        let prepared = if let Some(press) = shared {
            // This start must not consume a Preview/manual snapshot for the same binding.
            let settings = get_settings(app);
            if !press.accepts(binding_id, &settings) { return; }
            prepare_binding_snapshot(app, binding_id, settings)
        } else if from_cli {
            // CLI cannot reliably identify the user's target application.
            // Capture the manually selected profile without sharing pending
            // hotkey snapshots with a concurrent shortcut press.
            let (settings, model_override_error) =
                settings_with_checked_model_override_for_binding(get_settings(app), binding_id);
            PreparedTranscribeStart {
                settings,
                active_app_context: None,
                model_override_error,
            }
        } else {
            take_pending_transcribe_start(binding_id)
                .unwrap_or_else(|| prepared_transcribe_start_for_binding(app, binding_id))
        };
        if let Some(message) = prepared.model_override_error {
            // Never fall back to another provider or vendor with this audio.
            error!("Dictation not started for binding '{}': {}", binding_id, message);
            crate::plus_overlay_state::show_error_overlay_with_message(
                app,
                crate::plus_overlay_state::OverlayErrorCategory::Unknown,
                message.clone(),
            );
            emit_remote_stt_error(app, &message, false);
            reset_toggle_state(app, binding_id);
            return;
        }
        let mut settings = prepared.settings;
        let active_app_context = prepared.active_app_context;
        if binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            let profile = resolve_profile_for_binding(&settings, binding_id);
            let output = if crate::managers::preview_output_mode::is_active_for_binding(binding_id) {
                crate::managers::preview_output_mode::output_settings()
            } else { None }.unwrap_or_else(|| crate::settings::ResolvedOutputSettings::resolve(
                &settings, profile.map(|profile| profile.id.as_str()),
            ));
            output.apply_to_recording(&mut settings);
        }
        let use_live_streaming = should_use_live_streaming(&settings);
        let profile = resolve_profile_for_binding(&settings, binding_id);
        let optimized_delivery_profile_id = profile.map(|p| p.id.clone());
        let use_soniox_optimized_delivery = should_use_soniox_optimized_delivery(
            &settings,
            binding_id,
            optimized_delivery_profile_id.as_ref(),
        );
        let native_streaming_live_output = native_streaming_live_output_enabled(&settings)
            && local_model_supports_native_streaming(app, &settings);
        let preview_output_only_enabled = (binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
            || should_route_output_to_preview(&settings, profile))
            && !native_streaming_live_output;
        let use_native_local_streaming =
            should_use_native_local_streaming(app, &settings, profile, binding_id);
        let use_local_preview_streaming =
            should_use_local_preview_auto_flush(app, &settings, profile, binding_id);

        if !start_recording_with_feedback_with_settings(
            app,
            binding_id,
            settings.clone(),
            active_app_context.as_ref(),
            false,
            shortcut_str == "CLI_POST_PROCESS",
            shared,
        ) {
            // Recording failed to start (e.g., system busy) - reset toggle state
            // so next press will try to start again instead of calling stop
            if !from_cli || !session_manager::has_current_operation_for_binding(app, binding_id) {
                reset_toggle_state(app, binding_id);
            }
            return;
        }
        let Some(recording_operation_id) = session_manager::recording_operation_id(app, binding_id)
        else {
            warn!(
                "Recording operation disappeared immediately after start for '{}'",
                binding_id
            );
            crate::utils::cancel_current_operation(app);
            return;
        };
        let operation_stamp = OperationStamp {
            operation_id: recording_operation_id,
            audio_cancel_generation: app
                .state::<Arc<AudioRecordingManager>>()
                .cancel_generation(),
        };

        // Prepare the Codex app-server and thread while the user speaks.
        let llm_stt_prompt = (binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
            && !use_live_streaming)
            .then(|| session_manager::recording_llm_stt_prompt(app, recording_operation_id))
            .flatten();
        if let Some(prompt) = llm_stt_prompt {
            // Prepares Antigravity for Gemini Neon/Helium; no-op for other routes.
            crate::managers::gemini_llm_stt::begin_dictation_warmup(
                recording_operation_id,
                &settings.remote_stt,
                &prompt,
            );
            crate::managers::astra_stt::begin_dictation_warmup(
                recording_operation_id,
                profile.map(|p| p.id.clone()),
                &settings,
                prompt,
            );
        }

        if native_streaming_live_output {
            queue_streaming_paste_session_begin(app, recording_operation_id);
        }

        if preview_output_only_enabled && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            let was_active_for_binding =
                crate::managers::preview_output_mode::is_active_for_binding(binding_id);
            let mut recording_prefix = crate::overlay::get_live_preview_state().final_text;
            if !was_active_for_binding {
                crate::overlay::begin_live_preview_session();
                crate::overlay::reset_live_preview(app);
                recording_prefix.clear();
            }
            crate::managers::preview_output_mode::activate_session(
                app,
                binding_id.to_string(),
                profile.map(|p| p.id.clone()),
                active_app_context.clone(),
                use_live_streaming || use_native_local_streaming || use_local_preview_streaming,
                recording_prefix,
                crate::settings::ResolvedOutputSettings::resolve(&settings, profile.map(|p| p.id.as_str())),
            );
            crate::overlay::show_live_preview_window(app);
            if use_local_preview_streaming {
                start_local_preview_auto_flush(
                    app,
                    binding_id.to_string(),
                    recording_operation_id,
                    local_preview_auto_flush_interval(&settings),
                );
            }
        }

        if use_soniox_optimized_delivery && !use_live_streaming {
            let language = profile
                .as_ref()
                .map(|p| p.language.clone())
                .unwrap_or_else(|| settings.selected_language.clone());
            let binding_id = binding_id.to_string();
            let app_handle = app.clone();
            let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
            let api_key = crate::secure_keys::get_soniox_api_key();

            soniox_live_manager.cancel();
            let mut options =
                build_soniox_realtime_options(&settings, &language, profile, &binding_id);
            options.show_preview = false;

            if let Err(err) = soniox_live_manager.start_session(
                &binding_id,
                &api_key,
                &settings.soniox_model,
                options,
                None,
            ) {
                warn!(
                    "Soniox optimized delivery session failed to start for '{}'; falling back to post-stop PCM path: {}",
                    binding_id, err
                );
                app_handle
                    .state::<Arc<AudioRecordingManager>>()
                    .clear_stream_frame_callback();
                soniox_live_manager.cancel();
            }
        }

        if use_live_streaming {
            if !preview_output_only_enabled {
                queue_streaming_paste_session_begin(app, recording_operation_id);
            }

            let language = profile
                .as_ref()
                .map(|p| p.language.clone())
                .unwrap_or_else(|| settings.selected_language.clone());
            let binding_id = binding_id.to_string();
            let app_handle = app.clone();
            let _ = take_stream_chunk_processor(&binding_id);
            let _ = take_soniox_stream_emitted(&binding_id);
            let _ = take_deepgram_stream_emitted(&binding_id);
            let _ = take_openai_realtime_whisper_stream_emitted(&binding_id);
            let _ = take_reson8_stream_emitted(&binding_id);
            let _ = take_elevenlabs_stream_emitted(&binding_id);
            let buffered_live_output =
                crate::clipboard::dictation_output_is_buffered(recording_operation_id);
            let live_output_route = CloudLiveOutputRoute::resolve(
                preview_output_only_enabled,
                buffered_live_output,
                &binding_id,
                &settings,
            );
            if let CloudLiveOutputRoute::DirectLive(processor) = &live_output_route {
                set_soniox_stream_emitted(&binding_id, false);
                if let Some(gate) = crate::spoken_end_word::gate(recording_operation_id) {
                    if let Ok(mut processor) = processor.lock() {
                        processor.set_end_word_gate(recording_operation_id, gate);
                    }
                }
            }

            match settings.transcription_provider {
                TranscriptionProvider::RemoteSoniox => {
                    let soniox_live_manager =
                        Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
                    let api_key = crate::secure_keys::get_soniox_api_key();

                    let chunk_callback = live_output_route.chunk_callback(|stream_processor| {
                        let binding_id_for_cb = binding_id.clone();
                        Arc::new({
                            let ah_for_cb = app_handle.clone();
                            move |chunk: String| {
                                if chunk.is_empty() {
                                    return;
                                }
                                let delta = match stream_processor.lock() {
                                    Ok(mut processor) => processor.push_chunk(&chunk),
                                    Err(_) => {
                                        warn!("Failed to lock Soniox stream processor");
                                        String::new()
                                    }
                                };
                                if delta.is_empty() {
                                    return;
                                }
                                mark_soniox_stream_emitted(&binding_id_for_cb);
                                let ah_for_clip = ah_for_cb.clone();
                                let _ = crate::output_dispatch::run(move || {
                                    if operation_stamp.was_cancelled(&ah_for_clip) {
                                        debug!(
                                            "Skipping queued Soniox chunk for cancelled operation {}",
                                            operation_stamp.operation_id
                                        );
                                        return;
                                    }
                                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_recording(
                                        delta,
                                        ah_for_clip.clone(),
                                        operation_stamp.operation_id,
                                    ) {
                                        warn!("Failed to insert Soniox stream chunk: {}", error);
                                    }
                                });
                            }
                        }) as FinalChunkCallback
                    });

                    let start_result = soniox_live_manager.start_session(
                        &binding_id,
                        &api_key,
                        &settings.soniox_model,
                        build_soniox_realtime_options(&settings, &language, profile, &binding_id),
                        chunk_callback,
                    );

                    if let Err(err) = start_result {
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_soniox_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!("Soniox live session started for binding '{}'", binding_id);
                    }
                }
                TranscriptionProvider::RemoteDeepgram => {
                    let deepgram_live_manager =
                        Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
                    let api_key = crate::secure_keys::get_deepgram_api_key();

                    set_deepgram_stream_emitted(&binding_id, false);
                    let chunk_callback = live_output_route.chunk_callback(|stream_processor| {
                        Arc::new({
                            let ah_for_cb = app_handle.clone();
                            let binding_id_for_cb = binding_id.clone();
                            move |chunk: String| {
                                if chunk.is_empty() {
                                    return;
                                }
                                let delta = match stream_processor.lock() {
                                    Ok(mut processor) => processor.push_chunk(&chunk),
                                    Err(_) => {
                                        warn!("Failed to lock Deepgram stream processor");
                                        String::new()
                                    }
                                };
                                if delta.is_empty() {
                                    return;
                                }
                                mark_deepgram_stream_emitted(&binding_id_for_cb);
                                let ah_for_clip = ah_for_cb.clone();
                                let _ = crate::output_dispatch::run(move || {
                                    if operation_stamp.was_cancelled(&ah_for_clip) {
                                        debug!(
                                            "Skipping queued Deepgram chunk for cancelled operation {}",
                                            operation_stamp.operation_id
                                        );
                                        return;
                                    }
                                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_recording(
                                        delta,
                                        ah_for_clip.clone(),
                                        operation_stamp.operation_id,
                                    ) {
                                        warn!("Failed to insert Deepgram stream chunk: {}", error);
                                    }
                                });
                            }
                        }) as DeepgramFinalChunkCallback
                    });

                    let start_result = deepgram_live_manager.start_session(
                        &binding_id,
                        &api_key,
                        &settings.deepgram_model,
                        build_deepgram_realtime_options(&settings, &language, &binding_id),
                        chunk_callback,
                    );

                    if let Err(err) = start_result {
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_deepgram_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!("Deepgram live session started for binding '{}'", binding_id);
                    }
                }
                TranscriptionProvider::RemoteOpenAiCompatible
                    if should_use_openai_realtime_whisper_live(&settings) =>
                {
                    let openai_realtime_whisper_manager =
                        Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
                    let api_key = match crate::managers::remote_stt::get_remote_stt_api_key(
                        &settings.remote_stt,
                    ) {
                        Ok(api_key) => api_key,
                        Err(err) => {
                            let _ = take_stream_chunk_processor(&binding_id);
                            let _ = take_openai_realtime_whisper_stream_emitted(&binding_id);
                            let err_str = format!("{}", err);
                            if !preview_output_only_enabled {
                                queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                            }
                            app_handle
                                .state::<Arc<AudioRecordingManager>>()
                                .clear_stream_frame_callback();
                            if preview_output_only_enabled {
                                crate::managers::preview_output_mode::deactivate_session(
                                    &app_handle,
                                );
                                crate::overlay::end_soniox_live_preview_session();
                                crate::overlay::hide_soniox_live_preview_window(&app_handle);
                                crate::overlay::reset_soniox_live_preview(&app_handle);
                            }
                            crate::utils::cancel_current_operation(&app_handle);
                            let _ = app_handle.emit("remote-stt-error", err_str.clone());
                            crate::plus_overlay_state::handle_transcription_error(
                                &app_handle,
                                &err_str,
                            );
                            return;
                        }
                    };

                    set_openai_realtime_whisper_stream_emitted(&binding_id, false);
                    let chunk_callback = live_output_route.chunk_callback(|stream_processor| {
                        Arc::new({
                            let ah_for_cb = app_handle.clone();
                            let binding_id_for_cb = binding_id.clone();
                            move |chunk: String| {
                                if chunk.is_empty() {
                                    return;
                                }
                                let delta = match stream_processor.lock() {
                                    Ok(mut processor) => processor.push_chunk(&chunk),
                                    Err(_) => {
                                        warn!("Failed to lock OpenAI Realtime Whisper stream processor");
                                        String::new()
                                    }
                                };
                                if delta.is_empty() {
                                    return;
                                }
                                mark_openai_realtime_whisper_stream_emitted(&binding_id_for_cb);
                                let ah_for_clip = ah_for_cb.clone();
                                let _ = crate::output_dispatch::run(move || {
                                    if operation_stamp.was_cancelled(&ah_for_clip) {
                                        debug!(
                                            "Skipping queued OpenAI realtime chunk for cancelled operation {}",
                                            operation_stamp.operation_id
                                        );
                                        return;
                                    }
                                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_recording(
                                        delta,
                                        ah_for_clip.clone(),
                                        operation_stamp.operation_id,
                                    ) {
                                        warn!("Failed to insert OpenAI realtime stream chunk: {}", error);
                                    }
                                });
                            }
                        }) as OpenAiRealtimeWhisperFinalChunkCallback
                    });

                    let prompt = crate::settings::resolve_stt_prompt(
                        profile,
                        &settings.transcription_prompts,
                        &settings.remote_stt.model_id,
                    );
                    let start_result = openai_realtime_whisper_manager.start_session(
                        &binding_id,
                        &api_key,
                        build_openai_realtime_whisper_options(&settings, &language, prompt),
                        chunk_callback,
                    );

                    if let Err(err) = start_result {
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_openai_realtime_whisper_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!(
                            "OpenAI Realtime Whisper live session started for binding '{}'",
                            binding_id
                        );
                    }
                }
                TranscriptionProvider::RemoteOpenAiCompatible
                    if should_use_gemini_realtime_live(&settings) =>
                {
                    let gemini_realtime_manager =
                        Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
                    let api_key = match crate::managers::remote_stt::get_remote_stt_api_key(
                        &settings.remote_stt,
                    ) {
                        Ok(api_key) => api_key,
                        Err(err) => {
                            let _ = take_stream_chunk_processor(&binding_id);
                            let _ = take_openai_realtime_whisper_stream_emitted(&binding_id);
                            let err_str = format!("{}", err);
                            if !preview_output_only_enabled {
                                queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                            }
                            app_handle
                                .state::<Arc<AudioRecordingManager>>()
                                .clear_stream_frame_callback();
                            if preview_output_only_enabled {
                                crate::managers::preview_output_mode::deactivate_session(
                                    &app_handle,
                                );
                                crate::overlay::end_soniox_live_preview_session();
                                crate::overlay::hide_soniox_live_preview_window(&app_handle);
                                crate::overlay::reset_soniox_live_preview(&app_handle);
                            }
                            crate::utils::cancel_current_operation(&app_handle);
                            let _ = app_handle.emit("remote-stt-error", err_str.clone());
                            crate::plus_overlay_state::handle_transcription_error(
                                &app_handle,
                                &err_str,
                            );
                            return;
                        }
                    };

                    set_openai_realtime_whisper_stream_emitted(&binding_id, false);
                    let gemini_stream_insert_timeout_ms =
                        settings.paste_delay_ms.saturating_add(1500);
                    let chunk_callback = live_output_route.chunk_callback_factory(|stream_processor| {
                        let ah_for_factory = app_handle.clone();
                        let binding_id_for_factory = binding_id.clone();
                        Arc::new(move |window: Arc<crate::managers::gemini_output_window::GeminiOutputWindow>| {
                            let output_window = window;
                            let stream_processor = Arc::clone(&stream_processor);
                            let ah_for_cb = ah_for_factory.clone();
                            let binding_id_for_cb = binding_id_for_factory.clone();
                            Arc::new(move |chunk: String| {
                                let chunk = output_window.accept_chunk(chunk);
                                if chunk.is_empty() {
                                    return;
                                }
                                let processor_for_paste = Arc::clone(&stream_processor);
                                let ah_for_clip = ah_for_cb.clone();
                                let binding_id_for_paste = binding_id_for_cb.clone();
                                let output_window_for_paste = output_window.clone();
                                if let Err(error) = crate::output_dispatch::run_sync(
                                    gemini_stream_insert_timeout_ms,
                                    move || {
                                        if !output_window_for_paste.allows_delivery() {
                                            debug!("Skipping Gemini chunk from a replaced transport or past its deadline (operation={})", operation_stamp.operation_id);
                                            return;
                                        }
                                        let background_finalization =
                                            gemini_background_finalization_can_deliver(
                                                operation_stamp.operation_id,
                                            );
                                        if !gemini_stream_operation_allows_delivery(
                                            background_finalization,
                                            || operation_stamp.is_current(&ah_for_clip),
                                            || operation_stamp.was_cancelled(&ah_for_clip),
                                        ) {
                                            debug!(
                                                "Skipping queued Gemini 3.5 Transcribe Live chunk for stale or cancelled operation {}",
                                                operation_stamp.operation_id
                                            );
                                            return;
                                        }
                                        if background_finalization
                                            && !gemini_background_output_allowed(&ah_for_clip, operation_stamp)
                                        {
                                            return;
                                        }
                                        let delta = match processor_for_paste.lock() {
                                            Ok(mut processor) => processor.push_chunk(&chunk),
                                            Err(_) => {
                                                warn!("Failed to lock Gemini live stream processor");
                                                return;
                                            }
                                        };
                                        if delta.is_empty() { return; }
                                        let delta_ending = delta.chars().last();
                                        match crate::clipboard::paste_stream_chunk_for_operation(
                                            delta,
                                            ah_for_clip.clone(),
                                            operation_stamp.operation_id,
                                        ) {
                                            Ok(()) => {
                                                if let Ok(mut processor) = processor_for_paste.lock() {
                                                    processor.record_output_ending(delta_ending);
                                                }
                                                if !background_finalization {
                                                    mark_openai_realtime_whisper_stream_emitted(
                                                        &binding_id_for_paste,
                                                    );
                                                }
                                                confirm_gemini_background_delivery(
                                                    &ah_for_clip,
                                                    operation_stamp.operation_id,
                                                );
                                            }
                                            Err(error) => {
                                                let message = format!(
                                                    "Failed to insert Gemini 3.5 Transcribe Live stream chunk: {}",
                                                    error
                                                );
                                                warn!("{}", message);
                                            }
                                        }
                                    },
                                ) {
                                    let message = format!(
                                        "Gemini 3.5 Transcribe Live stream insertion was not confirmed: {}",
                                        error
                                    );
                                    warn!("{}", message);
                                }
                            }) as OpenAiRealtimeWhisperFinalChunkCallback
                        }) as crate::managers::gemini_realtime::FinalChunkCallbackFactory
                    });

                    let start_result = gemini_realtime_manager.start_session_with_chunk_factory(
                        &binding_id,
                        Some(recording_operation_id),
                        &api_key,
                        build_gemini_realtime_options(
                            &settings,
                            profile,
                            crate::gemini_config::GeminiWorkflow::Dictation,
                        ),
                        chunk_callback,
                    );

                    if let Err(err) = start_result {
                        if !operation_stamp.is_current(&app_handle)
                            || operation_stamp.was_cancelled(&app_handle)
                        {
                            debug!("Ignoring Gemini startup for stale operation {}", recording_operation_id);
                            return;
                        }
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_openai_realtime_whisper_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!(
                            "Gemini 3.5 Transcribe Live session started for binding '{}'",
                            binding_id
                        );
                    }
                }
                TranscriptionProvider::RemoteOpenAiCompatible
                    if should_use_reson8_realtime_live(&settings) =>
                {
                    let reson8_realtime_manager =
                        Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
                    let api_key = match crate::managers::remote_stt::get_remote_stt_api_key(
                        &settings.remote_stt,
                    ) {
                        Ok(api_key) => api_key,
                        Err(err) => {
                            let _ = take_stream_chunk_processor(&binding_id);
                            let _ = take_reson8_stream_emitted(&binding_id);
                            let err_str = format!("{}", err);
                            if !preview_output_only_enabled {
                                queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                            }
                            app_handle
                                .state::<Arc<AudioRecordingManager>>()
                                .clear_stream_frame_callback();
                            if preview_output_only_enabled {
                                crate::managers::preview_output_mode::deactivate_session(
                                    &app_handle,
                                );
                                crate::overlay::end_soniox_live_preview_session();
                                crate::overlay::hide_soniox_live_preview_window(&app_handle);
                                crate::overlay::reset_soniox_live_preview(&app_handle);
                            }
                            crate::utils::cancel_current_operation(&app_handle);
                            let _ = app_handle.emit("remote-stt-error", err_str.clone());
                            crate::plus_overlay_state::handle_transcription_error(
                                &app_handle,
                                &err_str,
                            );
                            return;
                        }
                    };

                    set_reson8_stream_emitted(&binding_id, false);
                    let reson8_stream_insert_timeout_ms =
                        settings.paste_delay_ms.saturating_add(1500);
                    let chunk_callback = live_output_route.chunk_callback(|stream_processor| {
                        Arc::new({
                            let ah_for_cb = app_handle.clone();
                            let binding_id_for_cb = binding_id.clone();
                            move |chunk: String| {
                                if chunk.is_empty() {
                                    return;
                                }
                                let delta = match stream_processor.lock() {
                                    Ok(mut processor) => processor.push_chunk(&chunk),
                                    Err(_) => {
                                        warn!("Failed to lock Reson8 live stream processor");
                                        return;
                                    }
                                };
                                if delta.is_empty() {
                                    return;
                                }
                                let delta_ending = delta.chars().last();
                                let processor_for_paste = Arc::clone(&stream_processor);
                                let ah_for_clip = ah_for_cb.clone();
                                let binding_id_for_paste = binding_id_for_cb.clone();
                                if let Err(error) = crate::output_dispatch::run_sync(
                                    reson8_stream_insert_timeout_ms,
                                    move || {
                                        if !operation_stamp.is_current(&ah_for_clip)
                                            || operation_stamp.was_cancelled(&ah_for_clip)
                                        {
                                            debug!(
                                                "Skipping queued Reson8 live chunk for stale or cancelled operation {}",
                                                operation_stamp.operation_id
                                            );
                                            return;
                                        }
                                        match crate::clipboard::paste_stream_chunk_for_operation(
                                            delta,
                                            ah_for_clip.clone(),
                                            operation_stamp.operation_id,
                                        ) {
                                            Ok(()) => {
                                                if let Ok(mut processor) =
                                                    processor_for_paste.lock()
                                                {
                                                    processor.record_output_ending(delta_ending);
                                                }
                                                mark_reson8_stream_emitted(&binding_id_for_paste);
                                            }
                                            Err(error) => {
                                                let message = format!(
                                                    "Failed to insert Reson8 live stream chunk: {}",
                                                    error
                                                );
                                                warn!("{}", message);
                                            }
                                        }
                                    },
                                ) {
                                    let message = format!(
                                        "Reson8 live stream insertion was not confirmed: {}",
                                        error
                                    );
                                    warn!("{}", message);
                                }
                            }
                        }) as Reson8FinalChunkCallback
                    });

                    let start_result = reson8_realtime_manager.start_session(
                        &binding_id,
                        Some(recording_operation_id),
                        &api_key,
                        build_reson8_realtime_options(&settings, profile, &binding_id),
                        chunk_callback,
                    );

                    if let Err(err) = start_result {
                        if !operation_stamp.is_current(&app_handle)
                            || operation_stamp.was_cancelled(&app_handle)
                        {
                            debug!(
                                "Ignoring Reson8 startup failure for stale operation {}",
                                recording_operation_id
                            );
                            return;
                        }
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_reson8_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!(
                            "Reson8 live session started for binding '{}'",
                            binding_id
                        );
                    }
                }
                TranscriptionProvider::RemoteOpenAiCompatible
                    if should_use_elevenlabs_realtime_live(&settings) =>
                {
                    let elevenlabs_realtime_manager =
                        Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
                    let api_key = match crate::managers::remote_stt::get_remote_stt_api_key(
                        &settings.remote_stt,
                    ) {
                        Ok(api_key) => api_key,
                        Err(err) => {
                            let _ = take_stream_chunk_processor(&binding_id);
                            let _ = take_elevenlabs_stream_emitted(&binding_id);
                            let err_str = format!("{}", err);
                            if !preview_output_only_enabled {
                                queue_streaming_paste_session_end(
                                    &app_handle,
                                    recording_operation_id,
                                );
                            }
                            app_handle
                                .state::<Arc<AudioRecordingManager>>()
                                .clear_stream_frame_callback();
                            if preview_output_only_enabled {
                                crate::managers::preview_output_mode::deactivate_session(
                                    &app_handle,
                                );
                                crate::overlay::end_soniox_live_preview_session();
                                crate::overlay::hide_soniox_live_preview_window(&app_handle);
                                crate::overlay::reset_soniox_live_preview(&app_handle);
                            }
                            crate::utils::cancel_current_operation(&app_handle);
                            let _ = app_handle.emit("remote-stt-error", err_str.clone());
                            crate::plus_overlay_state::handle_transcription_error(
                                &app_handle,
                                &err_str,
                            );
                            return;
                        }
                    };

                    set_elevenlabs_stream_emitted(&binding_id, false);
                    let elevenlabs_stream_insert_timeout_ms =
                        settings.paste_delay_ms.saturating_add(1500);
                    let chunk_callback = live_output_route.chunk_callback_factory(|stream_processor| {
                        let ah_for_cb = app_handle.clone();
                        let binding_id_for_cb = binding_id.clone();
                        Arc::new(move |lease: Arc<crate::managers::elevenlabs_realtime::SessionLease>| {
                            let stream_processor = Arc::clone(&stream_processor);
                            let ah_for_cb = ah_for_cb.clone();
                            let binding_id_for_cb = binding_id_for_cb.clone();
                            Arc::new(move |chunk: String| {
                                if chunk.is_empty() { return; }
                                let processor_for_paste = Arc::clone(&stream_processor);
                                let lease = Arc::clone(&lease);
                                let ah_for_clip = ah_for_cb.clone();
                                let binding_id_for_paste = binding_id_for_cb.clone();
                                if let Err(error) = crate::output_dispatch::run_sync(
                                    elevenlabs_stream_insert_timeout_ms,
                                    move || {
                                        if !lease.allows_delivery()
                                            || !operation_stamp.is_current(&ah_for_clip)
                                            || operation_stamp.was_cancelled(&ah_for_clip)
                                        {
                                            debug!("Skipping queued ElevenLabs live chunk for obsolete transport or operation {}", operation_stamp.operation_id);
                                            return;
                                        }
                                        // Stateful replacements/Decapitalize belong to accepted output,
                                        // never an old callback that was queued before Cancel or Clear.
                                        let delta = match processor_for_paste.lock() {
                                            Ok(mut processor) => processor.push_chunk(&chunk),
                                            Err(_) => {
                                                warn!("Failed to lock ElevenLabs live stream processor");
                                                return;
                                            }
                                        };
                                        if delta.is_empty() { return; }
                                        let delta_ending = delta.chars().last();
                                        match crate::clipboard::paste_stream_chunk_for_operation(
                                            delta, ah_for_clip.clone(), operation_stamp.operation_id,
                                        ) {
                                            Ok(()) => {
                                                if let Ok(mut processor) = processor_for_paste.lock() {
                                                    processor.record_output_ending(delta_ending);
                                                }
                                                mark_elevenlabs_stream_emitted(&binding_id_for_paste);
                                            }
                                            Err(error) => warn!("Failed to insert ElevenLabs Scribe v3 Live stream chunk: {}", error),
                                        }
                                    },
                                ) {
                                    warn!("ElevenLabs Scribe v3 Live stream insertion was not confirmed: {}", error);
                                }
                            }) as ElevenLabsFinalChunkCallback
                        }) as crate::managers::elevenlabs_realtime::FinalChunkCallbackFactory
                    });

                    let start_result = elevenlabs_realtime_manager.start_session_with_chunk_factory(
                        &binding_id, Some(recording_operation_id), &api_key,
                        build_elevenlabs_realtime_options(&settings, profile, &binding_id),
                        chunk_callback, None,
                    );

                    if let Err(err) = start_result {
                        if !operation_stamp.is_current(&app_handle)
                            || operation_stamp.was_cancelled(&app_handle)
                        {
                            debug!(
                                "Ignoring ElevenLabs startup failure for stale operation {}",
                                recording_operation_id
                            );
                            return;
                        }
                        let _ = take_stream_chunk_processor(&binding_id);
                        let _ = take_elevenlabs_stream_emitted(&binding_id);
                        let err_str = format!("{}", err);
                        if !preview_output_only_enabled {
                            queue_streaming_paste_session_end(&app_handle, recording_operation_id);
                        }
                        app_handle
                            .state::<Arc<AudioRecordingManager>>()
                            .clear_stream_frame_callback();
                        if preview_output_only_enabled {
                            crate::managers::preview_output_mode::deactivate_session(&app_handle);
                            crate::overlay::end_soniox_live_preview_session();
                            crate::overlay::hide_soniox_live_preview_window(&app_handle);
                            crate::overlay::reset_soniox_live_preview(&app_handle);
                        }
                        crate::utils::cancel_current_operation(&app_handle);
                        let _ = app_handle.emit("remote-stt-error", err_str.clone());
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle,
                            &err_str,
                        );
                    } else {
                        debug!(
                            "ElevenLabs Scribe v3 Live session started for binding '{}'",
                            binding_id
                        );
                    }
                }
                _ => {}
            }
        }

        debug!(
            "TranscribeAction::start completed in {:?}",
            start_time.elapsed()
        );
    }
}

impl ShortcutAction for TranscribeAction {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        self.start_with_press(app, binding_id, shortcut_str, None);
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        let soniox_live_manager = Arc::clone(&app.state::<Arc<SonioxRealtimeManager>>());
        let deepgram_live_manager = Arc::clone(&app.state::<Arc<DeepgramRealtimeManager>>());
        let openai_realtime_whisper_manager =
            Arc::clone(&app.state::<Arc<OpenAiRealtimeWhisperManager>>());
        let gemini_realtime_manager = Arc::clone(&app.state::<Arc<GeminiRealtimeManager>>());
        let reson8_realtime_manager = Arc::clone(&app.state::<Arc<Reson8RealtimeManager>>());
        let elevenlabs_realtime_manager =
            Arc::clone(&app.state::<Arc<ElevenLabsRealtimeManager>>());
        let use_live_streaming = should_use_live_for_recording(app, binding_id);
        let invoked_from_preview_action = shortcut_str.contains("preview_output_mode")
            || binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID;
        let invoked_from_preview_llm = shortcut_str == PREVIEW_LLM_STOP_SHORTCUT;
        let invoked_from_realtime_error = shortcut_str.contains("realtime_provider_error");
        let invoked_from_gemini_time_limit = shortcut_str == "gemini_live_time_limit";

        if use_live_streaming {
            let stop_context = match prepare_stop_recording_with_options(app, binding_id, false) {
                Some(context) => context,
                // The caller that won Recording -> Processing owns all output
                // bookkeeping. A duplicate Stop must never clear its buffers.
                None => return,
            };
            crate::live_output_buffer::stop(stop_context.operation_id);
            let stop_foreground_target = crate::live_output_buffer::foreground_target();
            let operation_stamp = stop_context.operation_stamp();
            let recording_settings = Arc::new(stop_context.recording_settings);
            let buffered_output = crate::clipboard::dictation_output_is_buffered(stop_context.operation_id);
            let protected_live_output = crate::live_output_buffer::enabled(stop_context.operation_id);
            // An opening key pressed at recording start needs the normal finish (after-insertion
            // key, no cancel key). Buffered output always takes that finish, so only direct live
            // output turns instant stop and Gemini early/background finalization off.
            let early_opening_key = crate::early_open::cell_for_operation(stop_context.operation_id).is_some();
            let fast_stop_blocked_by_opening_key = early_opening_key && !buffered_output;
            let streaming_clipboard_timeout_ms = crate::settings::ResolvedOutputSettings::resolve(
                &recording_settings, stop_context.captured_profile_id.as_deref(),
            ).timeout_ms();
            let preview_output_only_enabled = should_route_output_to_preview_for_captured_profile(
                &recording_settings,
                stop_context.captured_profile_id.as_ref(),
            );
            if preview_output_only_enabled {
                crate::managers::preview_output_mode::set_recording(app, false);
                if !invoked_from_realtime_error
                    && !realtime_runtime_error_was_reported(app, &recording_settings, stop_context.operation_id)
                {
                    crate::managers::preview_output_mode::set_error(app, None);
                }
            }
            let is_deepgram_live_provider =
                recording_settings.transcription_provider == TranscriptionProvider::RemoteDeepgram;
            let is_openai_realtime_whisper_live_provider =
                should_use_openai_realtime_whisper_live(&recording_settings);
            let is_gemini_live_provider =
                should_use_gemini_realtime_live(&recording_settings);
            let is_reson8_live_provider =
                should_use_reson8_realtime_live(&recording_settings);
            let is_elevenlabs_live_provider =
                should_use_elevenlabs_realtime_live(&recording_settings);
            let live_instant_stop = !fast_stop_blocked_by_opening_key
                && if is_deepgram_live_provider {
                recording_settings.deepgram_live_instant_stop
            } else if is_openai_realtime_whisper_live_provider
                || is_gemini_live_provider
                || is_reson8_live_provider
                || is_elevenlabs_live_provider
            {
                false
            } else {
                recording_settings.soniox_live_instant_stop
            };
            let live_finalize_timeout_ms = if is_deepgram_live_provider {
                recording_settings.deepgram_live_finalize_timeout_ms
            } else if is_openai_realtime_whisper_live_provider {
                OPENAI_REALTIME_WHISPER_LIVE_FINALIZE_TIMEOUT_MS
            } else if is_gemini_live_provider {
                GEMINI_LIVE_FINALIZE_TIMEOUT_MS
            } else if is_reson8_live_provider {
                RESON8_LIVE_FINALIZE_TIMEOUT_MS
            } else if is_elevenlabs_live_provider {
                ELEVENLABS_LIVE_FINALIZE_TIMEOUT_MS
            } else {
                recording_settings.soniox_live_finalize_timeout_ms
            };
            let recording_operation_id = stop_context.operation_id;
            let processing_generation = crate::plus_overlay_state::current_recording_overlay_generation();
            let gemini_runtime_error_shown = is_gemini_live_provider
                && gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, None);
            let early_gemini_deadline = gemini_early_finalization_delay(
                &recording_settings,
                is_gemini_live_provider && !protected_live_output && !fast_stop_blocked_by_opening_key,
                preview_output_only_enabled,
                invoked_from_realtime_error || gemini_runtime_error_shown,
                invoked_from_gemini_time_limit,
                &binding_id,
            ).and_then(|delay| {
                gemini_realtime_manager.output_window(recording_operation_id).map(|window| {
                    let deadline = Instant::now() + delay;
                    window.finish_at(deadline);
                    info!("Gemini early finalization armed (operation={}, delay_ms={})", recording_operation_id, delay.as_millis());
                    deadline
                })
            });
            // Live mode already streamed text while recording.
            // On stop, show explicit finalizing state unless instant-stop is enabled.
            let realtime_runtime_error_shown = gemini_runtime_error_shown
                || ((is_reson8_live_provider || is_elevenlabs_live_provider)
                    && realtime_runtime_error_was_reported(app, &recording_settings, recording_operation_id));
            if !invoked_from_realtime_error && !realtime_runtime_error_shown {
                // Buffered output is still processed and inserted after an instant stop.
                if live_instant_stop && !preview_output_only_enabled && !buffered_output {
                    utils::hide_recording_overlay(app);
                } else if is_gemini_live_provider {
                    crate::overlay::show_processing_overlay_if_generation_matches(app, processing_generation, true);
                } else {
                    show_finalizing_overlay(app);
                }
            }
            let stop_overlay_generation = crate::plus_overlay_state::current_recording_overlay_generation();
            let pending_gemini_background_finalization =
                if !buffered_output && !protected_live_output && !early_opening_key && early_gemini_deadline.is_none() && can_background_vercel_gemini_finalization(
                    is_gemini_live_provider,
                    &recording_settings.remote_stt.provider_preset,
                    preview_output_only_enabled,
                    invoked_from_realtime_error || gemini_runtime_error_shown,
                    invoked_from_gemini_time_limit,
                ) {
                    Some(register_gemini_background_finalization(
                        binding_id,
                        recording_operation_id,
                        crate::plus_overlay_state::current_recording_overlay_generation(),
                    ))
                } else {
                    None
                };
            let profile_id_for_postprocess = stop_context.captured_profile_id.clone();
            let current_app = stop_context.current_app.clone();

            let ah = app.clone();
            let binding_id = binding_id.to_string();
            let force_post_process = take_force_post_process_for_binding(&binding_id);
            let preview_output_only_enabled = preview_output_only_enabled;
            let invoked_from_preview_action = invoked_from_preview_action;
            let invoked_from_preview_llm = invoked_from_preview_llm;
            let invoked_from_gemini_time_limit = invoked_from_gemini_time_limit;
            tauri::async_runtime::spawn(async move {
                let _gemini_background_finalization_guard =
                    is_gemini_live_provider.then(|| GeminiBackgroundFinalizationGuard {
                        operation_id: recording_operation_id,
                    });
                let mut finish_guard = FinishGuard::new(
                    ah.clone(),
                    binding_id.clone(),
                    recording_operation_id,
                    recording_settings.transcription_provider == TranscriptionProvider::Local,
                );
                let rm = Arc::clone(&ah.state::<Arc<AudioRecordingManager>>());
                let (mut stream_processor, had_soniox_stream_output,
                    mut had_deepgram_stream_output, mut had_openai_realtime_whisper_stream_output,
                    mut had_reson8_stream_output, mut had_elevenlabs_stream_output) = {
                    // Claim only in-memory bookkeeping under this lock. Audio
                    // I/O and callback cleanup use capture ownership below.
                    let state = ah.state::<ManagedSessionState>();
                    let guard = session_manager::lock_session_state(&state, "claim live stop output");
                    if !matches!(&*guard,
                        session_manager::SessionState::Processing { operation_id, .. }
                            if *operation_id == recording_operation_id)
                        || operation_stamp.was_cancelled(&ah)
                    {
                        return;
                    }
                    let stream_processor = take_stream_chunk_processor(&binding_id);
                    let had_soniox_stream_output =
                        if is_deepgram_live_provider
                            || is_openai_realtime_whisper_live_provider
                            || is_gemini_live_provider
                            || is_reson8_live_provider
                            || is_elevenlabs_live_provider
                        {
                            false
                        } else {
                            take_soniox_stream_emitted(&binding_id)
                        };
                    let had_deepgram_stream_output = is_deepgram_live_provider
                        && take_deepgram_stream_emitted(&binding_id);
                    let had_openai_realtime_whisper_stream_output =
                        (is_openai_realtime_whisper_live_provider || is_gemini_live_provider)
                            && take_openai_realtime_whisper_stream_emitted(&binding_id);
                    let had_reson8_stream_output = is_reson8_live_provider
                        && take_reson8_stream_emitted(&binding_id);
                    let had_elevenlabs_stream_output = is_elevenlabs_live_provider
                        && take_elevenlabs_stream_emitted(&binding_id);
                    (stream_processor, had_soniox_stream_output,
                        had_deepgram_stream_output, had_openai_realtime_whisper_stream_output,
                        had_reson8_stream_output, had_elevenlabs_stream_output)
                };
                // No global lock crosses the device wait. The audio manager
                // atomically claims the capture by operation ID before stopping.
                let rm_for_stop = Arc::clone(&rm);
                let binding_for_stop = binding_id.clone();
                let stop_result = match tauri::async_runtime::spawn_blocking(move || {
                    rm_for_stop.stop_recording_if_matches(&binding_for_stop, recording_operation_id)
                }).await {
                    Ok(result) => result,
                    Err(error) => {
                        Err(format!("Audio stop task failed: {error}"))
                    }
                };
                // Cancel can release Processing and admit a new capture during
                // the device wait. Never finish a replacement provider session.
                if !operation_stamp.is_current(&ah) || operation_stamp.was_cancelled(&ah) {
                    if is_gemini_live_provider {
                        gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_reson8_live_provider {
                        reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_elevenlabs_live_provider {
                        elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    }
                    if let Ok(Some(samples)) = stop_result {
                        maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    }
                    return;
                }
                let samples = match stop_result {
                    Ok(Some(samples)) => samples,
                    Err(message) => {
                        rm.clear_stream_frame_callback();
                        soniox_live_manager.cancel();
                        deepgram_live_manager.cancel();
                        openai_realtime_whisper_manager.cancel();
                        gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                        reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                        elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                        report_audio_capture_failure(&ah, recording_operation_id, &message);
                        finish_guard.finish();
                        return;
                    }
                    Ok(None) => {
                        if live_instant_stop {
                            if is_deepgram_live_provider {
                                deepgram_live_manager.cancel();
                            } else if is_openai_realtime_whisper_live_provider {
                                openai_realtime_whisper_manager.cancel();
                            } else if is_gemini_live_provider {
                                gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                            } else if is_reson8_live_provider {
                                reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                            } else if is_elevenlabs_live_provider {
                                elevenlabs_realtime_manager
                                    .cancel_if_matches(Some(recording_operation_id));
                            } else {
                                soniox_live_manager.cancel();
                            }
                        } else {
                            let result = if is_deepgram_live_provider {
                                deepgram_live_manager
                                    .finish_session(live_finalize_timeout_ms)
                                    .await
                            } else if is_openai_realtime_whisper_live_provider {
                                openai_realtime_whisper_manager
                                    .finish_session(live_finalize_timeout_ms)
                                    .await
                            } else if is_gemini_live_provider {
                                gemini_realtime_manager
                                    .finish_session_if_matches(Some(recording_operation_id), live_finalize_timeout_ms)
                                    .await
                            } else if is_reson8_live_provider {
                                reson8_realtime_manager
                                    .finish_session_if_matches(Some(recording_operation_id), live_finalize_timeout_ms)
                                    .await
                            } else if is_elevenlabs_live_provider {
                                elevenlabs_realtime_manager
                                    .finish_session_if_matches(
                                        Some(recording_operation_id),
                                        live_finalize_timeout_ms,
                                    )
                                    .await
                            } else {
                                soniox_live_manager
                                    .finish_session(live_finalize_timeout_ms)
                                    .await
                            };
                            if is_gemini_live_provider && operation_stamp.is_current(&ah) && !operation_stamp.was_cancelled(&ah) {
                                if let Err(error) = result {
                                    let error = error.to_string();
                                    if !gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, Some(&error)) {
                                        handle_remote_transcription_error(&ah, &error, false);
                                    }
                                }
                            }
                        }
                        if !operation_stamp.is_current(&ah) || operation_stamp.was_cancelled(&ah) {
                            return;
                        }
                        if !preview_output_only_enabled {
                            end_streaming_paste_session_after_output_queue(
                                &ah,
                                recording_operation_id,
                                streaming_clipboard_timeout_ms,
                            );
                        } else if !invoked_from_preview_action {
                            close_preview_output_mode_workflow(&ah, true);
                        }
                        if !is_gemini_live_provider || !gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, None) {
                            crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(&ah, stop_overlay_generation);
                        }
                        change_tray_icon(&ah, TrayIconState::Idle);
                        if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                            crate::managers::live_sound_transcription::finish_session(&ah);
                        }
                        finish_guard.finish();
                        return;
                    }
                };
                let had_stream_output = if is_deepgram_live_provider {
                    had_deepgram_stream_output
                } else if is_openai_realtime_whisper_live_provider || is_gemini_live_provider {
                    had_openai_realtime_whisper_stream_output
                } else if is_reson8_live_provider {
                    had_reson8_stream_output
                } else if is_elevenlabs_live_provider {
                    had_elevenlabs_stream_output
                } else {
                    had_soniox_stream_output
                };
                let release_vercel_gemini_after_streamed_output =
                    !buffered_output && !protected_live_output && !early_opening_key && should_release_vercel_gemini_after_streamed_output(
                        is_gemini_live_provider,
                        &recording_settings.remote_stt.provider_preset,
                        preview_output_only_enabled,
                        invoked_from_realtime_error,
                        invoked_from_gemini_time_limit,
                        had_stream_output,
                    );
                // Buffered output never marks streamed chunks; finalized provider text counts the same.
                let had_buffered_final_text = buffered_output
                    && !preview_output_only_enabled
                    && if is_deepgram_live_provider {
                        deepgram_live_manager.has_final_text()
                    } else {
                        !is_openai_realtime_whisper_live_provider
                            && !is_gemini_live_provider
                            && !is_reson8_live_provider
                            && !is_elevenlabs_live_provider
                            && soniox_live_manager.has_final_text()
                    };
                if should_cancel_live_quick_stop_without_finalize(
                    stop_context.recording_elapsed,
                    recording_settings.dictation_quick_tap_threshold_ms,
                    preview_output_only_enabled,
                    had_stream_output || had_buffered_final_text,
                ) {
                    debug!(
                        "Quick live stop detected for {} after {:?}; cancelling without finalization",
                        binding_id,
                        stop_context.recording_elapsed
                    );
                    if is_deepgram_live_provider {
                        deepgram_live_manager.cancel();
                    } else if is_openai_realtime_whisper_live_provider {
                        openai_realtime_whisper_manager.cancel();
                    } else if is_gemini_live_provider {
                        gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_reson8_live_provider {
                        reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_elevenlabs_live_provider {
                        elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else {
                        soniox_live_manager.cancel();
                    }
                    if !preview_output_only_enabled {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    } else if !invoked_from_preview_action {
                        let text_to_insert =
                            crate::managers::preview_output_mode::recording_prefix_text();
                        if let Err(err) = finalize_preview_workflow_after_stop(
                            &ah,
                            text_to_insert,
                            operation_stamp,
                        )
                        .await
                        {
                            crate::managers::preview_output_mode::set_error(&ah, Some(err));
                        }
                    }
                    if !invoked_from_realtime_error && !realtime_runtime_error_was_reported(&ah, &recording_settings, recording_operation_id) {
                        crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(&ah, stop_overlay_generation);
                    }
                    change_tray_icon(&ah, TrayIconState::Idle);
                    if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                        crate::managers::live_sound_transcription::finish_session(&ah);
                    }
                    finish_guard.finish();
                    return;
                }

                if buffered_output
                    && !preview_output_only_enabled
                    && is_transcribe_binding_id(&binding_id)
                    && recording_settings.text_replacement_decapitalize_after_edit_key_enabled
                {
                    crate::text_replacement_decapitalize::begin_standard_post_recording_monitor(
                        recording_settings.text_replacement_decapitalize_standard_post_recording_monitor_ms,
                    );
                }

                // Vercel has already delivered the user-visible transcript. Detach
                // the transport before releasing Processing so a new start cannot
                // cancel the old socket while it closes in the background.
                let mut detached_gemini_finalization =
                    pending_gemini_background_finalization
                        .as_ref()
                        .map(|_| gemini_realtime_manager.begin_finish_session_if_matches(Some(recording_operation_id)));
                if let Some(pending) = pending_gemini_background_finalization.as_ref() {
                    mark_gemini_finalizing_session_detached(
                        &ah,
                        Arc::clone(pending),
                        streaming_clipboard_timeout_ms,
                    );
                }

                if release_vercel_gemini_after_streamed_output {
                    let ah_for_overlay = ah.clone();
                    if let Err(error) = crate::output_dispatch::run_sync(
                        recording_settings.paste_delay_ms.saturating_add(1500),
                        move || {
                            confirm_gemini_background_delivery(
                                &ah_for_overlay,
                                recording_operation_id,
                            );
                        },
                    ) {
                        warn!(
                            "Failed to release delivered Vercel Gemini finalization from the foreground: {}",
                            error
                        );
                    }
                }

                if live_instant_stop && !preview_output_only_enabled && !buffered_output {
                    if is_deepgram_live_provider {
                        deepgram_live_manager.cancel();
                    } else if is_openai_realtime_whisper_live_provider {
                        openai_realtime_whisper_manager.cancel();
                    } else if is_gemini_live_provider {
                        gemini_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_reson8_live_provider {
                        reson8_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else if is_elevenlabs_live_provider {
                        elevenlabs_realtime_manager.cancel_if_matches(Some(recording_operation_id));
                    } else {
                        soniox_live_manager.cancel();
                    }
                    // Finalized text held back as a possible end word is still kept.
                    let held = stream_processor
                        .as_ref()
                        .and_then(|processor| processor.lock().ok())
                        .map(|mut processor| processor.take_end_word_hold())
                        .unwrap_or_default();
                    insert_end_word_remainder(&ah, held, operation_stamp);
                    if !preview_output_only_enabled {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    }

                    let ah_clone = ah.clone();
                    let overlay_generation =
                        crate::plus_overlay_state::current_recording_overlay_generation();
                    crate::output_dispatch::run(move || {
                        crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                            &ah_clone,
                            overlay_generation,
                        );
                    })
                    .ok();

                    if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                        crate::managers::live_sound_transcription::finish_session(&ah);
                    }
                    finish_guard.finish();
                    return;
                }

                let mut gemini_early_window = None;
                let transcription_result = if live_instant_stop && buffered_output && !preview_output_only_enabled {
                    // Same as direct instant stop: keep what is finalized, drop the pending tail.
                    Ok(if is_deepgram_live_provider {
                        deepgram_live_manager.cancel_and_take_text()
                    } else {
                        soniox_live_manager.cancel_and_take_text()
                    })
                } else if is_deepgram_live_provider {
                    deepgram_live_manager
                        .finish_session(live_finalize_timeout_ms)
                        .await
                } else if is_openai_realtime_whisper_live_provider {
                    openai_realtime_whisper_manager
                        .finish_session(live_finalize_timeout_ms)
                        .await
                } else if is_gemini_live_provider {
                    if let Some(deadline) = early_gemini_deadline {
                        gemini_early_window = gemini_realtime_manager.output_window(recording_operation_id);
                        gemini_realtime_manager
                            .begin_finish_session_if_matches(Some(recording_operation_id))
                            .finish_early(deadline).await
                    } else if let Some(finalization) = detached_gemini_finalization.take() {
                        finalization.finish(live_finalize_timeout_ms).await
                    } else {
                        gemini_realtime_manager
                            .finish_session_if_matches(Some(recording_operation_id), live_finalize_timeout_ms)
                            .await
                    }
                } else if is_reson8_live_provider {
                    reson8_realtime_manager
                        .finish_session_if_matches(Some(recording_operation_id), live_finalize_timeout_ms)
                        .await
                } else if is_elevenlabs_live_provider && preview_output_only_enabled {
                    elevenlabs_realtime_manager
                        .finish_session_if_matches(
                            Some(recording_operation_id),
                            live_finalize_timeout_ms,
                        )
                        .await
                } else if is_elevenlabs_live_provider {
                    elevenlabs_realtime_manager
                        .finish_session_if_matches_keeping_committed(
                            Some(recording_operation_id),
                            live_finalize_timeout_ms,
                        )
                        .await
                } else if preview_output_only_enabled {
                    // Preview output is still reversible, so
                    // let complete-recording replay repair a Soniox timeout.
                    soniox_live_manager
                        .finish_session_strict(live_finalize_timeout_ms)
                        .await
                } else {
                    soniox_live_manager
                        .finish_session(live_finalize_timeout_ms)
                        .await
                };
                let mut end_word_only = false;
                let transcription_result = transcription_result.map(|text| {
                    match crate::spoken_end_word::strip_final(recording_operation_id, &text) {
                        Some(stripped) => {
                            end_word_only = stripped.trim().is_empty();
                            stripped
                        }
                        None => text,
                    }
                });
                // Buffered output takes the early-finalized text through the standard insertion below.
                if early_gemini_deadline.is_some() && !buffered_output {
                    if !finish_guard.is_current() || operation_stamp.was_cancelled(&ah) {
                        maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                        return;
                    }
                    let text = match transcription_result {
                        Ok(text) => text,
                        Err(error) => {
                            let error = error.to_string();
                            if !gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, Some(&error)) {
                                handle_remote_transcription_error(&ah, &error, false);
                            }
                            end_streaming_paste_session_after_output_queue(&ah, recording_operation_id, streaming_clipboard_timeout_ms);
                            save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                            finish_guard.finish();
                            return;
                        }
                    };
                    let app_for_output = ah.clone();
                    let had_gemini_output = had_openai_realtime_whisper_stream_output
                        || take_openai_realtime_whisper_stream_emitted(&binding_id);
                    let overlay_generation = stop_overlay_generation;
                    let processor_for_output = stream_processor.take();
                    let binding_for_output = binding_id.clone();
                    let append_final_space =
                        recording_settings.gemini_live_early_finalization_append_space;
                    // Words cut off at the deadline never reached the stream processor.
                    let undelivered_tail = gemini_early_window
                        .as_ref()
                        .map(|window| window.take_undelivered_tail())
                        .unwrap_or_default();
                    let output_result = crate::output_dispatch::run_sync(
                        recording_settings.paste_delay_ms.saturating_add(1500), move || {
                            if !operation_stamp.is_current(&app_for_output) || operation_stamp.was_cancelled(&app_for_output) {
                                return;
                            }
                            let tail = processor_for_output.and_then(|processor| {
                                let tail = processor.lock().ok().map(|mut processor| {
                                    let mut tail = processor.push_chunk(&undelivered_tail);
                                    tail.push_str(&if append_final_space {
                                        processor.flush_with_trailing_space()
                                    } else {
                                        processor.flush_without_standalone_whitespace()
                                    });
                                    // The final separator follows the whole tail, as it did before cut-off words joined it.
                                    if append_final_space && tail.chars().last().is_some_and(|ch| !ch.is_whitespace()) {
                                        tail.push(' ');
                                    }
                                    tail
                                });
                                tail
                            }).unwrap_or_default();
                            change_tray_icon(&app_for_output, TrayIconState::Idle);
                            info!("Gemini early final output (operation={}, chars={}, whitespace_only={})", recording_operation_id, tail.chars().count(), !tail.is_empty() && tail.trim().is_empty());
                            if !tail.is_empty() {
                                if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(
                                    tail, app_for_output.clone(), recording_operation_id,
                                ) {
                                    // The output session retains this delivery failure;
                                    // its finalizer emits the single paste notification.
                                    warn!("Failed to insert Gemini early-finalization tail: {}", error);
                                }
                            }
                            let _ = take_openai_realtime_whisper_stream_emitted(&binding_for_output);
                            if !app_for_output.state::<Arc<GeminiRealtimeManager>>()
                                .runtime_error_was_reported(Some(recording_operation_id), None, None)
                            {
                                crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(&app_for_output, overlay_generation);
                            }
                        },
                    );
                    let output_dispatched = output_result.is_ok();
                    if let Err(error) = output_result {
                        warn!("Gemini early final output dispatch failed: {}", error);
                    }
                    let mut empty_error_shown = false;
                    if is_blank_transcription(&text) {
                        end_streaming_paste_session_after_output_queue(
                            &ah, recording_operation_id, streaming_clipboard_timeout_ms,
                        );
                        if !had_gemini_output && !end_word_only && !gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, None) {
                            empty_error_shown = report_empty_transcription(
                                &ah, operation_stamp, stop_context.recording_elapsed,
                                recording_settings.dictation_quick_tap_threshold_ms, true,
                            );
                        }
                    } else {
                        wait_for_early_opening_key(&ah, recording_operation_id, operation_stamp).await;
                        let output_finalized = finalize_streaming_paste_session_after_output_queue(
                            &ah, recording_operation_id, operation_stamp, streaming_clipboard_timeout_ms, text.clone(),
                        );
                        if output_dispatched && output_finalized {
                            play_result_ready_sound(&ah);
                        }
                    }
                    finish_guard.finish();
                    // History may finish later, but this branch never inserts text again.
                    if empty_error_shown {
                        save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                    } else if !is_blank_transcription(&text) {
                        before_dictation_final_output(&ah, &text);
                        let text = apply_profile_output_filters(&recording_settings, text, profile_id_for_postprocess.as_deref());
                        let _ = apply_post_processing_and_history(
                            &ah, &binding_id, &recording_settings, text, samples, profile_id_for_postprocess,
                            &current_app, None, None, force_post_process, None, None, None,
                        ).await;
                    }
                    return;
                }
                let gemini_finalization_is_background = pending_gemini_background_finalization
                    .as_ref()
                    .is_some_and(|pending| {
                        pending.foreground_released.load(Ordering::Acquire)
                    });
                if is_gemini_live_provider
                    && (operation_stamp.was_cancelled(&ah)
                        || (!gemini_finalization_is_background && !operation_stamp.is_current(&ah)))
                {
                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    return;
                }
                if is_reson8_live_provider
                    && (operation_stamp.was_cancelled(&ah) || !operation_stamp.is_current(&ah))
                {
                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    return;
                }
                if is_elevenlabs_live_provider
                    && (operation_stamp.was_cancelled(&ah) || !operation_stamp.is_current(&ah))
                {
                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    return;
                }
                if gemini_finalization_is_background {
                    if let Some(processor) = stream_processor.as_ref() {
                        let processor = Arc::clone(processor);
                        let ah_for_tail = ah.clone();
                        if let Err(error) = crate::output_dispatch::run_sync(
                            recording_settings.paste_delay_ms.saturating_add(1500),
                            move || {
                                if !gemini_background_finalization_can_deliver(recording_operation_id)
                                    || !gemini_background_output_allowed(&ah_for_tail, operation_stamp)
                                {
                                    return;
                                }
                                // Flush also runs the stateful text pipeline. A stale tail
                                // must not consume a newer recording's edit-key trigger.
                                let tail_delta = match processor.lock() {
                                    Ok(mut processor) => processor.flush(),
                                    Err(_) => {
                                        warn!("Failed to lock Gemini live stream processor");
                                        String::new()
                                    }
                                };
                                if !tail_delta.is_empty() {
                                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(
                                        tail_delta, ah_for_tail, recording_operation_id,
                                    ) {
                                        warn!("Failed to insert Gemini background stream tail: {}", error);
                                    }
                                }
                            },
                        ) {
                            warn!("Failed to queue Gemini background stream tail: {}", error);
                        }
                    }

                    if let Some(pending) = pending_gemini_background_finalization.as_ref() {
                        let ah_for_overlay = ah.clone();
                        let overlay_generation = pending.overlay_generation;
                        if let Err(error) = crate::output_dispatch::run(move || {
                            if !ah_for_overlay.state::<Arc<GeminiRealtimeManager>>()
                                .runtime_error_was_reported(Some(recording_operation_id), None, None)
                            {
                                crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                                    &ah_for_overlay, overlay_generation,
                                );
                            }
                        }) {
                            warn!(
                                "Failed to hide completed Gemini finalization overlay: {}",
                                error
                            );
                        }
                    }

                    match transcription_result {
                        Ok(text) => {
                            // Live chunks already inserted this text, as in the early-finalization branch.
                            if !is_blank_transcription(&text) {
                                // Same final output step: held trailing whitespace and a failed-insertion notice.
                                let output_finalized = finalize_streaming_paste_session_after_output_queue(
                                    &ah, recording_operation_id, operation_stamp, streaming_clipboard_timeout_ms, text.clone(),
                                );
                                // A newer recording may already be running; keep the cue out of it,
                                // and out of a dictation whose late text it kept out.
                                let output_withheld = pending_gemini_background_finalization
                                    .as_ref()
                                    .is_some_and(|pending| pending.output_withheld.load(Ordering::Acquire));
                                if output_finalized && !output_withheld && session_manager::is_idle(&ah)
                                    && session_manager::is_latest_operation(recording_operation_id)
                                {
                                    play_result_ready_sound(&ah);
                                }
                                before_dictation_final_output(&ah, &text);
                            }
                            let text = apply_profile_output_filters(
                                &recording_settings,
                                text,
                                profile_id_for_postprocess.as_deref(),
                            );
                            if !text.is_empty() {
                                let _ = apply_post_processing_and_history(
                                    &ah,
                                    &binding_id,
                                    &recording_settings,
                                    text,
                                    samples,
                                    profile_id_for_postprocess,
                                    &current_app,
                                    None,
                                    None,
                                    force_post_process,
                                    None,
                                    None,
                                    None,
                                )
                                .await;
                            }
                        }
                        Err(error) => {
                            warn!(
                                "Background Gemini finalization ended after delivered output: {}",
                                error
                            );
                        }
                    }
                    finish_guard.finish();
                    return;
                }
                if !finish_guard.is_current() {
                    debug!(
                        "Discarding finalized live output for stale operation {}",
                        recording_operation_id
                    );
                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    finish_guard.finish();
                    return;
                }
                let mut recovered_from_soniox_replay = false;
                let transcription = match transcription_result {
                    Ok(text) => {
                        if is_reson8_live_provider {
                            reson8_realtime_manager.clear_reported_runtime_error();
                        } else if is_elevenlabs_live_provider {
                            elevenlabs_realtime_manager.clear_reported_runtime_error();
                        }
                        apply_profile_output_filters(
                            &recording_settings,
                            text,
                            profile_id_for_postprocess.as_deref(),
                        )
                    }
                    Err(err) => {
                        let err_str = format!("{}", err);
                        let runtime_error_already_reported = (is_gemini_live_provider
                            && gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, Some(&err_str)))
                            || (is_reson8_live_provider
                                && reson8_realtime_manager.take_reported_runtime_error(&err_str))
                            || (is_elevenlabs_live_provider
                                && elevenlabs_realtime_manager
                                    .take_reported_runtime_error(&err_str));
                        let can_replay_soniox = should_replay_soniox_live_timeout(
                            &err_str,
                            !is_deepgram_live_provider
                                && !is_openai_realtime_whisper_live_provider
                                && !is_gemini_live_provider
                                && !is_reson8_live_provider
                                && !is_elevenlabs_live_provider,
                            preview_output_only_enabled,
                            had_soniox_stream_output && !buffered_output,
                        );

                        if can_replay_soniox {
                            warn!(
                                "Soniox live finalization timed out without irreversible stream output; replaying the complete recording once"
                            );
                            // Do not flush a partial safety-buffer tail after the replay;
                            // the replay result represents the complete recording.
                            stream_processor = None;
                            let mut replay_settings = Box::new((*recording_settings).clone());
                            replay_settings.soniox_live_enabled = false;
                            replay_settings.soniox_optimize_delivery_preconnect_enabled = false;

                            match Box::pin(perform_transcription_for_profile_with_retry_action(
                                &ah,
                                samples.clone(),
                                Some(&binding_id),
                                profile_id_for_postprocess.clone(),
                                &replay_settings,
                                false,
                                false,
                                Some(operation_stamp.audio_cancel_generation),
                                None,
                            ))
                            .await
                            {
                                TranscriptionOutcome::Success(text, _) => {
                                    recovered_from_soniox_replay = true;
                                    crate::spoken_end_word::strip_final(recording_operation_id, &text)
                                        .map(|stripped| {
                                            end_word_only = stripped.trim().is_empty();
                                            stripped
                                        })
                                        .unwrap_or(text)
                                }
                                TranscriptionOutcome::Cancelled => {
                                    if operation_stamp.owns_session_cleanup(&ah) {
                                        if !preview_output_only_enabled {
                                            end_streaming_paste_session_after_output_queue(
                                                &ah,
                                                recording_operation_id,
                                                streaming_clipboard_timeout_ms,
                                            );
                                        } else if !invoked_from_preview_action {
                                            close_preview_output_mode_workflow(&ah, true);
                                        }
                                        if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                                            crate::managers::live_sound_transcription::finish_session(
                                                &ah,
                                            );
                                        }
                                    }
                                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                                    finish_guard.finish();
                                    return;
                                }
                                TranscriptionOutcome::Error {
                                    message,
                                    shown_in_overlay,
                                } => {
                                    if !operation_stamp.owns_session_cleanup(&ah) {
                                        maybe_save_cancelled_dictation_recording(
                                            &ah,
                                            &binding_id,
                                            None,
                                            samples,
                                        );
                                        finish_guard.finish();
                                        return;
                                    }
                                    handle_live_transcription_failure_after_stop(
                                        &ah,
                                        &binding_id,
                                        message,
                                        shown_in_overlay,
                                        preview_output_only_enabled,
                                        recording_operation_id,
                                        streaming_clipboard_timeout_ms,
                                    );
                                    save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                                    finish_guard.finish();
                                    return;
                                }
                            }
                        } else {
                            let suppress_timeout = preview_output_only_enabled
                                && should_suppress_preview_timeout_error(&err_str);
                            if suppress_timeout {
                                utils::hide_recording_overlay(&ah);
                                change_tray_icon(&ah, TrayIconState::Idle);
                                if !invoked_from_preview_action {
                                    let text_to_insert = current_preview_buffer_text();
                                    let text_to_insert = crate::spoken_end_word::strip_final(
                                        recording_operation_id,
                                        &text_to_insert,
                                    )
                                    .unwrap_or(text_to_insert);
                                    if let Err(err) = finalize_preview_workflow_after_stop(
                                        &ah,
                                        text_to_insert,
                                        operation_stamp,
                                    )
                                    .await
                                    {
                                        crate::managers::preview_output_mode::set_error(
                                            &ah,
                                            Some(err),
                                        );
                                    }
                                }
                                if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                                    crate::managers::live_sound_transcription::finish_session(&ah);
                                }
                                // Suppress the empty preview alert, but keep the timed-out audio for retry.
                                if operation_stamp.was_cancelled(&ah) {
                                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                                } else {
                                    save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                                }
                                finish_guard.finish();
                                return;
                            }
                            handle_live_transcription_failure_after_stop(
                                &ah,
                                &binding_id,
                                err_str,
                                runtime_error_already_reported,
                                preview_output_only_enabled,
                                recording_operation_id,
                                streaming_clipboard_timeout_ms,
                            );
                            save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                            finish_guard.finish();
                            return;
                        }
                    }
                };

                if !finish_guard.is_current() {
                    debug!(
                        "Discarding finalized or replayed live output for stale operation {}",
                        recording_operation_id
                    );
                    maybe_save_cancelled_dictation_recording(&ah, &binding_id, None, samples);
                    finish_guard.finish();
                    return;
                }

                if is_deepgram_live_provider {
                    // Deepgram can emit the first finalized chunk only during finish_session().
                    // Re-check after finalization so we do not also run the full-text fallback.
                    had_deepgram_stream_output |= take_deepgram_stream_emitted(&binding_id);
                }
                if is_openai_realtime_whisper_live_provider || is_gemini_live_provider {
                    had_openai_realtime_whisper_stream_output |=
                        take_openai_realtime_whisper_stream_emitted(&binding_id);
                }
                if is_reson8_live_provider {
                    had_reson8_stream_output |= take_reson8_stream_emitted(&binding_id);
                }
                if is_elevenlabs_live_provider {
                    had_elevenlabs_stream_output |= take_elevenlabs_stream_emitted(&binding_id);
                }
                let live_tail_dispatch_error: Option<Arc<Mutex<Option<String>>>> =
                    ((is_gemini_live_provider || is_elevenlabs_live_provider)
                        && !preview_output_only_enabled
                        && !buffered_output)
                        .then(|| Arc::new(Mutex::new(None)));

                if let Some(processor) = stream_processor.as_ref() {
                    // Both providers process accepted chunks on the output worker.
                    // Flush behind queued chunks, after checking cancellation.
                    let queued_tail = is_gemini_live_provider || is_elevenlabs_live_provider;
                    let queued_tail_processor = queued_tail.then(|| Arc::clone(processor));
                    let tail_delta = if queued_tail {
                        String::new()
                    } else {
                        match processor.lock() {
                            Ok(mut processor) => processor.flush(),
                            Err(_) => {
                                warn!("Failed to lock stream chunk processor");
                                String::new()
                            }
                        }
                    };
                    if queued_tail || !tail_delta.is_empty() {
                        if is_deepgram_live_provider {
                            had_deepgram_stream_output = true;
                        } else if is_openai_realtime_whisper_live_provider {
                            had_openai_realtime_whisper_stream_output = true;
                        }
                        let ah_for_clip = ah.clone();
                        let binding_id_for_tail = binding_id.clone();
                        let tail_error_for_clip = live_tail_dispatch_error.clone();
                        let queue_result = if is_gemini_live_provider
                            || is_reson8_live_provider
                            || is_elevenlabs_live_provider
                        {
                            crate::output_dispatch::run_sync(
                                recording_settings.paste_delay_ms.saturating_add(1500),
                                move || {
                                    if !operation_stamp.is_current(&ah_for_clip)
                                        || operation_stamp.was_cancelled(&ah_for_clip)
                                    {
                                        debug!(
                                            "Skipping queued live stream tail for stale or cancelled operation {}",
                                            operation_stamp.operation_id
                                        );
                                        return;
                                    }
                                    let tail_delta = match queued_tail_processor {
                                        Some(processor) => match processor.lock() {
                                            Ok(mut processor) => processor.flush(),
                                            Err(_) => {
                                                warn!("Failed to lock live stream tail processor");
                                                String::new()
                                            }
                                        },
                                        None => tail_delta,
                                    };
                                    if tail_delta.is_empty() { return; }
                                    match crate::clipboard::paste_stream_chunk_for_operation(
                                        tail_delta,
                                        ah_for_clip.clone(),
                                        operation_stamp.operation_id,
                                    ) {
                                        Ok(()) => {
                                            if is_reson8_live_provider {
                                                mark_reson8_stream_emitted(&binding_id_for_tail);
                                            } else if is_elevenlabs_live_provider {
                                                mark_elevenlabs_stream_emitted(
                                                    &binding_id_for_tail,
                                                );
                                            } else {
                                                mark_openai_realtime_whisper_stream_emitted(
                                                    &binding_id_for_tail,
                                                );
                                                confirm_gemini_background_delivery(
                                                    &ah_for_clip,
                                                    operation_stamp.operation_id,
                                                );
                                            }
                                        }
                                        Err(error) => {
                                            let provider_label = if is_reson8_live_provider {
                                                "Reson8 Rumble-2"
                                            } else if is_elevenlabs_live_provider {
                                                "ElevenLabs Scribe v3 Live"
                                            } else {
                                                "Gemini 3.5 Transcribe Live"
                                            };
                                            let message = format!(
                                                "Failed to insert {} stream tail: {}",
                                                provider_label,
                                                error
                                            );
                                            warn!("{}", message);
                                            if is_gemini_live_provider || is_elevenlabs_live_provider {
                                                if crate::clipboard::dictation_output_settings(
                                                    operation_stamp.operation_id,
                                                )
                                                .is_none()
                                                {
                                                    if let Some(cell) = tail_error_for_clip.as_ref()
                                                    {
                                                        if let Ok(mut guard) = cell.lock() {
                                                            guard.get_or_insert(error);
                                                        }
                                                    }
                                                }
                                            } else {
                                                handle_remote_transcription_error(
                                                    &ah_for_clip,
                                                    &message,
                                                    false,
                                                );
                                            }
                                        }
                                    }
                                },
                            )
                        } else {
                            crate::output_dispatch::run(move || {
                                if operation_stamp.was_cancelled(&ah_for_clip) {
                                    debug!(
                                        "Skipping queued live stream tail for cancelled operation {}",
                                        operation_stamp.operation_id
                                    );
                                    return;
                                }
                                if let Err(error) = crate::clipboard::paste_stream_chunk_for_recording(
                                    tail_delta,
                                    ah_for_clip.clone(),
                                    operation_stamp.operation_id,
                                ) {
                                    warn!("Failed to insert live stream tail: {}", error);
                                }
                            })
                            .map_err(|error| {
                                format!("Failed to queue output task: {}", error)
                            })
                        };
                        if let Err(err) = queue_result {
                            if is_gemini_live_provider
                                || is_reson8_live_provider
                                || is_elevenlabs_live_provider
                            {
                                let provider_label = if is_reson8_live_provider {
                                    "Reson8 Rumble-2"
                                } else if is_elevenlabs_live_provider {
                                    "ElevenLabs Scribe v3 Live"
                                } else {
                                    "Gemini 3.5 Transcribe Live"
                                };
                                let message = format!(
                                    "{} stream tail insertion was not confirmed: {}",
                                    provider_label,
                                    err
                                );
                                warn!("{}", message);
                                if is_gemini_live_provider || is_elevenlabs_live_provider {
                                    if !is_output_dispatch_timeout(&err) {
                                        if let Some(cell) = live_tail_dispatch_error.as_ref()
                                        {
                                            if let Ok(mut guard) = cell.lock() {
                                                guard.get_or_insert(message);
                                            }
                                        }
                                    }
                                } else {
                                    handle_remote_transcription_error(&ah, &message, false);
                                }
                            } else {
                                warn!("Failed to queue Soniox stream tail paste: {}", err);
                            }
                        }
                    }
                }

                let transcription = if preview_output_only_enabled {
                    crate::managers::preview_output_mode::edited_session_text(transcription)
                } else {
                    transcription
                };
                if is_blank_transcription(&transcription) {
                    let had_live_output = had_soniox_stream_output
                        || had_deepgram_stream_output
                        || had_openai_realtime_whisper_stream_output
                        || had_reson8_stream_output
                        || had_elevenlabs_stream_output
                        || (preview_output_only_enabled && preview_has_new_output());
                    if !preview_output_only_enabled {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    } else if !invoked_from_preview_action {
                        let text_to_insert =
                            crate::managers::preview_output_mode::recording_prefix_text();
                        if let Err(err) = finalize_preview_workflow_after_stop(
                            &ah,
                            text_to_insert,
                            operation_stamp,
                        )
                        .await
                        {
                            crate::managers::preview_output_mode::set_error(&ah, Some(err));
                        }
                    }
                    let gemini_runtime_error_shown = is_gemini_live_provider
                        && gemini_realtime_manager.runtime_error_was_reported(Some(recording_operation_id), None, None);
                    let empty_error_shown = !invoked_from_realtime_error
                        && !gemini_runtime_error_shown && !had_live_output && !end_word_only
                        && report_empty_transcription(
                            &ah, operation_stamp, stop_context.recording_elapsed,
                            recording_settings.dictation_quick_tap_threshold_ms, false,
                        );
                    if !invoked_from_realtime_error && !gemini_runtime_error_shown && !empty_error_shown {
                        utils::hide_recording_overlay(&ah);
                    }
                    change_tray_icon(&ah, TrayIconState::Idle);
                    if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                        crate::managers::live_sound_transcription::finish_session(&ah);
                    }
                    if empty_error_shown {
                        save_failed_live_dictation(&ah, &binding_id, &samples, force_post_process).await;
                    }
                    finish_guard.finish();
                    return;
                }

                let transcription_before_post_process = transcription.clone();
                let preview_processing_before_insert = should_show_preview_processing_before_insert(
                    &recording_settings,
                    profile_id_for_postprocess.as_deref(),
                    &transcription,
                    preview_output_only_enabled,
                    invoked_from_preview_action,
                );
                if preview_processing_before_insert {
                    start_preview_processing_before_insert(&ah);
                }

                let preview_shares_audio = preview_fragments_share_audio(recording_operation_id);
                let post_process_settings = automatic_post_process_settings(
                    recording_settings,
                    profile_id_for_postprocess.as_deref(),
                    invoked_from_preview_llm,
                );
                // When cloud live speech was buffered until stop (without key/script
                // buffering), LLM post-processing can stream its answer after stop just
                // like a non-live recording. Window protection captures the window active
                // at stop, since the user was free to switch apps during recording.
                let profile_for_llm = profile_id_for_postprocess
                    .as_deref()
                    .filter(|id| *id != "default")
                    .and_then(|id| post_process_settings.transcription_profile(id));
                let llm_post_process_will_run = if force_post_process && !invoked_from_preview_llm {
                    resolve_forced_post_process_requested(&post_process_settings, profile_for_llm)
                } else {
                    resolve_history_post_process_requested(&post_process_settings, profile_for_llm)
                        && short_dictation_post_process_skip(
                            &post_process_settings,
                            &text_for_post_process_length_check(
                                &post_process_settings,
                                &transcription,
                            ),
                            false,
                        )
                        .is_none()
                };
                let mut llm_live_insert = crate::clipboard::dictation_output_settings(recording_operation_id)
                    .filter(|output| {
                        output.active_cloud_live_buffering
                            && !output.buffers_external_output()
                            && !preview_output_only_enabled
                            && !invoked_from_preview_action
                            && !preview_processing_before_insert
                            && output.paste_method != crate::settings::PasteMethod::None
                            && llm_post_process_will_run
                            && crate::llm_live_output::live_stream_insert_enabled(
                                &post_process_settings,
                                profile_for_llm,
                            )
                    })
                    .and_then(|output| {
                        if !finish_guard.is_current() || operation_stamp.was_cancelled(&ah) {
                            return None;
                        }
                        if cfg!(target_os = "windows")
                            && output.check_active_window
                            && output.early_opening_key.state() == crate::early_open::EarlyKeyState::Idle
                        {
                            if crate::live_output_buffer::target_belongs_to_current_process(stop_foreground_target) {
                                return None;
                            }
                            if !crate::live_output_buffer::begin_if_vacant(
                                recording_operation_id,
                                &binding_id,
                                profile_id_for_postprocess.clone(),
                                output.clone(),
                                stop_foreground_target,
                            ) {
                                return None;
                            }
                            if !finish_guard.is_current() || operation_stamp.was_cancelled(&ah) {
                                crate::live_output_buffer::cancel_unfinished(recording_operation_id);
                                return None;
                            }
                        }
                        llm_live_insert_is_protected(
                            &output,
                            crate::live_output_buffer::enabled(recording_operation_id),
                        )
                        .then(|| LlmLiveInsert::new(&ah, operation_stamp, &post_process_settings))
                    });
                let final_text = match apply_post_processing_and_history(
                    &ah,
                    &binding_id,
                    &post_process_settings,
                    transcription,
                    samples,
                    profile_id_for_postprocess,
                    &current_app,
                    None,
                    None,
                    force_post_process && !invoked_from_preview_llm,
                    Some(operation_stamp),
                    llm_live_insert.as_mut(),
                    None,
                )
                .await
                {
                    Some(text) => text,
                    None => {
                        if !preview_output_only_enabled {
                            end_streaming_paste_session_after_output_queue(
                                &ah,
                                recording_operation_id,
                                streaming_clipboard_timeout_ms,
                            );
                        } else if operation_stamp.is_replaced(&ah) {
                            debug!("Leaving the preview to the recording that replaced this one");
                        } else if preview_processing_before_insert {
                            fail_preview_processing_before_insert(
                                &ah,
                                "Processing before insert was cancelled.".to_string(),
                            );
                        } else if !invoked_from_preview_action {
                            close_preview_output_mode_workflow(&ah, true);
                        }
                        if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID
                            && !operation_stamp.is_replaced(&ah)
                        {
                            crate::managers::live_sound_transcription::finish_session(&ah);
                        }
                        finish_guard.finish();
                        return;
                    }
                };

                if !finish_guard.is_current() {
                    debug!(
                        "Discarding processed live output for stale operation {}",
                        recording_operation_id
                    );
                    finish_guard.finish();
                    return;
                }

                let llm_live_final_text = llm_live_insert
                    .as_ref()
                    .filter(|live| live.completed)
                    .map(|live| live.processor.final_text(&post_process_settings));
                let ah_clone = ah.clone();
                let final_text_for_ui = final_text.clone();
                let final_text_for_insert =
                    if preview_output_only_enabled && !invoked_from_preview_action {
                        Some(append_preview_text_with_overlap(
                            &crate::managers::preview_output_mode::recording_prefix_text(),
                            &final_text,
                            preview_shares_audio,
                        ))
                    } else {
                        None
                    };
                if !preview_output_only_enabled {
                    before_dictation_final_output(
                        &ah,
                        llm_live_final_text.as_deref().unwrap_or(&final_text),
                    );
                }
                let output_timeout_ms = post_process_settings.paste_delay_ms.saturating_add(1500);
                let overlay_generation = if is_gemini_live_provider && !llm_post_process_will_run {
                    stop_overlay_generation
                } else {
                    crate::plus_overlay_state::current_recording_overlay_generation()
                };
                let binding_id_for_final_output = binding_id.clone();
                let tail_error_for_final_output = live_tail_dispatch_error.clone();
                if let Err(err) = crate::output_dispatch::run_sync(output_timeout_ms, move || {
                    if operation_stamp.was_cancelled(&ah_clone)
                        || ((is_gemini_live_provider
                            || is_reson8_live_provider
                            || is_elevenlabs_live_provider)
                            && !operation_stamp.is_current(&ah_clone))
                    {
                        debug!(
                            "Skipping queued live output for stale or cancelled operation {}",
                            operation_stamp.operation_id
                        );
                        return;
                    }
                    if !preview_output_only_enabled && !buffered_output {
                        if is_deepgram_live_provider
                            || is_openai_realtime_whisper_live_provider
                            || is_gemini_live_provider
                            || is_reson8_live_provider
                            || is_elevenlabs_live_provider
                        {
                            // Some live providers may return all stable text only at finalization;
                            // if no stream chunks were actually inserted, paste the final text now.
                            //
                            // Use stream-session paste (no immediate restore) to match Soniox
                            // behavior and avoid restoring clipboard before target app consumes paste.
                            let had_provider_stream_output = if is_deepgram_live_provider {
                                had_deepgram_stream_output
                            } else if is_gemini_live_provider {
                                // A timed-out Gemini chunk closure remains ahead of this fallback
                                // in the output queue. Re-read delivery here so a late but
                                // successful chunk is not followed by a duplicate full transcript.
                                had_openai_realtime_whisper_stream_output
                                    || take_openai_realtime_whisper_stream_emitted(
                                        &binding_id_for_final_output,
                                    )
                            } else if is_reson8_live_provider {
                                had_reson8_stream_output
                                    || take_reson8_stream_emitted(&binding_id_for_final_output)
                            } else if is_elevenlabs_live_provider {
                                had_elevenlabs_stream_output
                                    || take_elevenlabs_stream_emitted(&binding_id_for_final_output)
                            } else {
                                had_openai_realtime_whisper_stream_output
                            };
                            if !had_provider_stream_output {
                                let fallback_result =
                                    if is_gemini_live_provider
                                        || is_reson8_live_provider
                                        || is_elevenlabs_live_provider
                                    {
                                        crate::clipboard::paste_stream_chunk_for_operation(
                                            final_text_for_ui.clone(),
                                            ah_clone.clone(),
                                            operation_stamp.operation_id,
                                        )
                                    } else {
                                        crate::clipboard::paste_stream_chunk_for_recording(
                                            final_text_for_ui.clone(),
                                            ah_clone.clone(),
                                            operation_stamp.operation_id,
                                        )
                                    };
                                if is_gemini_live_provider
                                    || is_reson8_live_provider
                                    || is_elevenlabs_live_provider
                                {
                                    if let Err(error) = fallback_result {
                                        let provider_label = if is_reson8_live_provider {
                                            "Reson8 Rumble-2"
                                        } else if is_elevenlabs_live_provider {
                                            "ElevenLabs Scribe v3 Live"
                                        } else {
                                            "Gemini 3.5 Transcribe Live"
                                        };
                                        let message = format!(
                                            "Failed to insert finalized {} text: {}",
                                            provider_label,
                                            error
                                        );
                                        warn!("{}", message);
                                        if (is_gemini_live_provider || is_elevenlabs_live_provider)
                                            && crate::clipboard::dictation_output_settings(
                                                operation_stamp.operation_id,
                                            )
                                            .is_none()
                                        {
                                            if let Some(cell) =
                                                tail_error_for_final_output.as_ref()
                                            {
                                                if let Ok(mut guard) = cell.lock() {
                                                    guard.get_or_insert(error);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if recovered_from_soniox_replay {
                            // No stable live chunks reached the target, so the one-shot
                            // replay owns the complete output. Soniox live mode otherwise
                            // inserted text incrementally; its trailing whitespace is
                            // resolved by the session finalizer.
                            if let Err(error) = crate::clipboard::paste_stream_chunk_for_recording(
                                final_text_for_ui.clone(),
                                ah_clone.clone(),
                                operation_stamp.operation_id,
                            ) {
                                warn!("Failed to insert recovered Soniox replay text: {}", error);
                            }
                        }
                    }

                    if !invoked_from_realtime_error
                        && !(is_gemini_live_provider && ah_clone.state::<Arc<GeminiRealtimeManager>>()
                            .runtime_error_was_reported(Some(recording_operation_id), None, None))
                    {
                        crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                            &ah_clone,
                            overlay_generation,
                        );
                    }
                }) {
                    warn!("{}", err);
                    if (is_gemini_live_provider || is_elevenlabs_live_provider) && !is_output_dispatch_timeout(&err) {
                        if let Some(cell) = live_tail_dispatch_error.as_ref() {
                            if let Ok(mut guard) = cell.lock() {
                                guard.get_or_insert(err);
                            }
                        }
                    }
                }

                if !finish_guard.is_current() {
                    finish_guard.finish();
                    return;
                }

                if preview_output_only_enabled {
                    if let Some(text_to_insert) = final_text_for_insert {
                        if let Err(err) = finalize_preview_workflow_after_stop(
                            &ah,
                            text_to_insert,
                            operation_stamp,
                        )
                        .await
                        {
                            if preview_processing_before_insert {
                                stop_preview_processing_before_insert(&ah);
                            }
                            crate::managers::preview_output_mode::set_error(&ah, Some(err));
                        }
                    } else if invoked_from_preview_action {
                        update_preview_text_for_output_mode(&ah, &final_text, preview_shares_audio);
                        play_result_ready_sound(&ah);
                    }
                }

                if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                    if recovered_from_soniox_replay
                        || final_text.trim() != transcription_before_post_process.trim()
                    {
                        crate::managers::live_sound_transcription::replace_final_text(
                            &ah,
                            final_text.clone(),
                        );
                    }
                    crate::managers::live_sound_transcription::finish_session(&ah);
                }

                if !preview_output_only_enabled {
                    wait_for_early_opening_key(&ah, recording_operation_id, operation_stamp).await;
                    let output_finalized =
                        finalize_streaming_paste_session_after_output_queue_with_dispatch_error(
                            &ah,
                            recording_operation_id,
                            operation_stamp,
                            streaming_clipboard_timeout_ms,
                            llm_live_final_text.unwrap_or_else(|| final_text.clone()),
                            live_tail_dispatch_error,
                        );
                    if output_finalized {
                        play_result_ready_sound(&ah);
                    }
                }

                // Take the completion and report a failure before processing ends:
                // a queued start may then open a new Gemini session, and the error
                // must withdraw that start rather than land on its recording.
                let time_limit_completion = if invoked_from_gemini_time_limit
                    && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
                {
                    gemini_realtime_manager.take_time_limit_completion()
                } else {
                    None
                };
                if let Some(crate::managers::gemini_realtime::GeminiTimeLimitCompletion::Failed(error)) =
                    &time_limit_completion
                {
                    crate::plus_overlay_state::handle_transcription_error(&ah, error);
                }
                finish_guard.finish();
                // The completion notice is shown only once the session is idle.
                match time_limit_completion {
                    Some(crate::managers::gemini_realtime::GeminiTimeLimitCompletion::Complete) => {
                        crate::overlay::show_gemini_live_completion_overlay(&ah, false);
                    }
                    Some(crate::managers::gemini_realtime::GeminiTimeLimitCompletion::Partial) => {
                        crate::overlay::show_gemini_live_completion_overlay(&ah, true);
                    }
                    _ => {}
                }
            });
            return;
        }

        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return, // No active session - nothing to do
        };
        crate::live_output_buffer::stop(stop_context.operation_id);
        let captured_profile_id = stop_context.captured_profile_id.clone();
        let current_app = stop_context.current_app.clone();
        let operation_stamp = stop_context.operation_stamp();
        let recording_settings = Arc::new(stop_context.recording_settings);
        let recording_operation_id = stop_context.operation_id;
        let mut output_settings = crate::settings::ResolvedOutputSettings::resolve(
            &recording_settings, captured_profile_id.as_deref(),
        );
        // Opening key pressed at recording start: share that recording's state.
        if let Some(early_key) = crate::early_open::cell_for_operation(recording_operation_id) {
            output_settings.early_opening_key = early_key;
        }
        let streaming_clipboard_timeout_ms = output_settings.timeout_ms();
        let native_streaming_live_output =
            native_streaming_live_output_enabled(&recording_settings)
                && local_model_supports_native_streaming(app, &recording_settings);
        let preview_output_only_enabled = should_route_output_to_preview_for_captured_profile(
            &recording_settings,
            captured_profile_id.as_ref(),
        ) && !native_streaming_live_output;
        if preview_output_only_enabled {
            crate::managers::preview_output_mode::set_recording(app, false);
            crate::managers::preview_output_mode::set_error(app, None);
        }

        let ah = app.clone();
        let binding_id = binding_id.to_string();
        let force_post_process = take_force_post_process_for_binding(&binding_id);
        let preview_output_only_enabled = preview_output_only_enabled;
        let invoked_from_preview_action = invoked_from_preview_action;
        let invoked_from_preview_llm = invoked_from_preview_llm;

        tauri::async_runtime::spawn(crate::managers::astra_stt::capture_history(Box::pin(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );
            let is_soniox_streaming_insert = recording_settings.transcription_provider
                == TranscriptionProvider::RemoteSoniox
                && recording_settings.soniox_live_enabled
                && SonioxRealtimeManager::is_realtime_model(&recording_settings.soniox_model);
            let is_native_streaming_insert = native_streaming_live_output;
            let uses_streaming_insert = is_soniox_streaming_insert || is_native_streaming_insert;
            let is_soniox_optimized_delivery = should_use_soniox_optimized_delivery(
                &recording_settings,
                &binding_id,
                captured_profile_id.as_ref(),
            );
            let pending_flush = if preview_output_only_enabled
                && recording_settings.transcription_provider == TranscriptionProvider::Local
            {
                LOCAL_PREVIEW_AUTO_FLUSH.lock().ok().and_then(|mut runtime| {
                    runtime.stop_timer_if_matches(&binding_id, recording_operation_id);
                    runtime.take_flush(&binding_id, recording_operation_id)
                })
            } else {
                None
            };
            if is_soniox_streaming_insert && !preview_output_only_enabled {
                queue_streaming_paste_session_begin(&ah, recording_operation_id);
            }
            let profile_id_for_postprocess = captured_profile_id.clone();
            clear_last_remote_recording_retry();
            let stopped = stop_recording_for_transcribe_action(
                &ah,
                &binding_id,
                recording_operation_id,
                captured_profile_id.as_ref(),
                &recording_settings,
                pending_flush,
            )
            .await;
            let (mut stopped, flush_result) = match stopped {
                Ok(Some(result)) => result,
                Ok(None) if !finish_guard.is_current() => return,
                Ok(None) => {
                    if is_soniox_optimized_delivery {
                        ah.state::<Arc<SonioxRealtimeManager>>().cancel();
                    }
                    if uses_streaming_insert && !preview_output_only_enabled {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    } else if preview_output_only_enabled && !invoked_from_preview_action {
                        close_preview_output_mode_workflow(&ah, true);
                    }
                    finish_guard.finish();
                    return;
                }
                Err(message) if !finish_guard.is_current() => {
                    debug!("Ignoring a stop failure of a stale recording: {}", message);
                    return;
                }
                Err(message) => {
                    ah.state::<Arc<SonioxRealtimeManager>>().cancel();
                    ah.state::<Arc<DeepgramRealtimeManager>>().cancel();
                    ah.state::<Arc<OpenAiRealtimeWhisperManager>>().cancel();
                    ah.state::<Arc<GeminiRealtimeManager>>()
                        .cancel_if_matches(Some(recording_operation_id));
                    ah.state::<Arc<Reson8RealtimeManager>>()
                        .cancel_if_matches(Some(recording_operation_id));
                    ah.state::<Arc<ElevenLabsRealtimeManager>>()
                        .cancel_if_matches(Some(recording_operation_id));
                    ah.state::<Arc<TranscriptionManager>>().cancel_stream();
                    if uses_streaming_insert && !preview_output_only_enabled {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    }
                    if preview_output_only_enabled && !invoked_from_preview_action {
                        close_preview_output_mode_workflow(&ah, true);
                    }
                    report_audio_capture_failure(&ah, recording_operation_id, &message);
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                maybe_save_cancelled_dictation_recording(
                    &ah,
                    &binding_id,
                    stopped.pre_saved_file_name,
                    stopped.samples,
                );
                return;
            }
            let mut committed_flush_audio = false;
            if !matches!(flush_result, Ok(None)) {
                let state = ah.state::<ManagedSessionState>();
                let owner = session_manager::lock_session_state(&state, "drain local preview flush");
                if !matches!(&*owner, session_manager::SessionState::Processing { operation_id, .. }
                    if *operation_id == recording_operation_id)
                {
                    drop(owner);
                    maybe_save_cancelled_dictation_recording(
                        &ah,
                        &binding_id,
                        stopped.pre_saved_file_name,
                        stopped.samples,
                    );
                    return;
                }
                match flush_result {
                    Ok(Some(text)) => {
                        committed_flush_audio = publish_local_preview_flush(
                            &ah, &text, LOCAL_PREVIEW_FLUSH_SHARES_AUDIO.load(Ordering::Acquire),
                        ).is_some();
                    }
                    Err(message) => {
                        crate::managers::preview_output_mode::set_error(&ah, Some(message));
                    }
                    Ok(None) => {}
                }
            }
            if committed_flush_audio && stopped.recovered_flush_samples > 0 {
                let recovered_samples = stopped.recovered_flush_samples.min(stopped.samples.len());
                stopped.samples.drain(..recovered_samples);
            }

            // A flush may have consumed the entire utterance. Its committed text
            // equals the preview prefix, so preview_has_new_output() misses it.
            let has_local_preview_prefix = preview_output_only_enabled
                && recording_settings.transcription_provider == TranscriptionProvider::Local
                && !crate::managers::preview_output_mode::recording_prefix_text().trim().is_empty();
            let native_stream_text = if recording_settings.transcription_provider
                == TranscriptionProvider::Local
                && (preview_output_only_enabled || is_native_streaming_insert)
                && !stopped.quick_tap_skipped
            {
                let tm = Arc::clone(&ah.state::<Arc<TranscriptionManager>>());
                if tm.is_streaming() || tm.stream_router().is_open() {
                    match tm.finalize_stream() {
                        Ok(Some(text)) if !text.trim().is_empty() => Some(text),
                        Ok(_) => None,
                        Err(err) => {
                            let message =
                                format!("Native local streaming finalization failed: {}", err);
                            insert_end_word_remainder(
                                &ah,
                                crate::spoken_end_word::flush_native(recording_operation_id),
                                operation_stamp,
                            );
                            warn!("{}; transcribing the complete recording", message);
                            None
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            // The complete recording is transcribed instead; insert what the stream did not.
            let insert_native_fallback = is_native_streaming_insert
                && !preview_output_only_enabled
                && native_stream_text.is_none();

            // The terminal delta has been delivered; insert what the end-word gate still holds.
            insert_end_word_remainder(
                &ah,
                crate::spoken_end_word::flush_native(recording_operation_id),
                operation_stamp,
            );

            let mut local_inference_time = None;
            let (transcription, samples, pre_saved_file_name, post_process_requested, language_decision) =
                if stopped.quick_tap_skipped {
                    (
                        String::new(),
                        stopped.samples,
                        stopped.pre_saved_file_name,
                        stopped.post_process_requested,
                        None,
                    )
                } else if let Some(text) = native_stream_text {
                    (
                        text,
                        stopped.samples,
                        stopped.pre_saved_file_name,
                        stopped.post_process_requested,
                        None,
                    )
                } else {
                    let inference_started = Instant::now();
                    let result = crate::managers::astra_stt::with_dictation_recording(
                        recording_operation_id,
                        Box::pin(transcribe_stopped_recording_for_transcribe_action(
                            &ah,
                            &binding_id,
                            captured_profile_id,
                            Arc::clone(&recording_settings),
                            current_app.clone(),
                            stopped,
                            operation_stamp.audio_cancel_generation,
                        )),
                    )
                    .await;
                    if recording_settings.transcription_provider == TranscriptionProvider::Local {
                        local_inference_time = Some(inference_started.elapsed());
                    }
                    match result {
                        Some(res) => res,
                        None if !finish_guard.is_current() => return,
                        None => {
                            if is_soniox_optimized_delivery {
                                ah.state::<Arc<SonioxRealtimeManager>>().cancel();
                            }
                            if uses_streaming_insert && !preview_output_only_enabled {
                                end_streaming_paste_session_after_output_queue(
                                    &ah,
                                    recording_operation_id,
                                    streaming_clipboard_timeout_ms,
                                );
                            } else if preview_output_only_enabled
                                && !invoked_from_preview_action
                                && !has_local_preview_prefix
                            {
                                close_preview_output_mode_workflow(&ah, true);
                            }
                            finish_guard.finish();
                            return;
                        }
                    }
                };

            if !finish_guard.is_current() {
                debug!(
                    "Discarding transcription result for stale operation {}",
                    recording_operation_id
                );
                maybe_save_cancelled_dictation_recording(
                    &ah,
                    &binding_id,
                    pre_saved_file_name,
                    samples,
                );
                finish_guard.finish();
                return;
            }

            let mut end_word_only = false;
            let transcription = match crate::spoken_end_word::strip_final(
                recording_operation_id,
                &transcription,
            ) {
                Some(stripped) => {
                    end_word_only = stripped.trim().is_empty();
                    stripped
                }
                None => transcription,
            };
            let transcription = if preview_output_only_enabled {
                crate::managers::preview_output_mode::edited_session_text(transcription)
            } else {
                transcription
            };

            if is_blank_transcription(&transcription) {
                let had_preview_output = has_local_preview_prefix
                    || (preview_output_only_enabled && preview_has_new_output());
                if is_soniox_optimized_delivery {
                    ah.state::<Arc<SonioxRealtimeManager>>().cancel();
                }
                if uses_streaming_insert && !preview_output_only_enabled {
                    end_streaming_paste_session_after_output_queue(
                        &ah,
                        recording_operation_id,
                        streaming_clipboard_timeout_ms,
                    );
                } else if preview_output_only_enabled && !invoked_from_preview_action {
                    let text_to_insert =
                        crate::managers::preview_output_mode::recording_prefix_text();
                    if let Err(err) =
                        finalize_preview_workflow_after_stop(&ah, text_to_insert, operation_stamp)
                            .await
                    {
                        crate::managers::preview_output_mode::set_error(&ah, Some(err));
                    }
                }
                if let Some(file_name) = pre_saved_file_name {
                    if end_word_only && !had_preview_output {
                        discard_pre_saved_recording(&ah, &file_name);
                    } else {
                        save_failed_transcription_entry(&ah, file_name, post_process_requested);
                    }
                }
                let empty_error_shown = !had_preview_output && !end_word_only && report_empty_transcription(
                    &ah, operation_stamp, stop_context.recording_elapsed,
                    recording_settings.dictation_quick_tap_threshold_ms, false,
                );
                if !empty_error_shown {
                    utils::hide_recording_overlay(&ah);
                }
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }

            if is_transcribe_binding_id(&binding_id) && !operation_stamp.was_cancelled(&ah) {
                if let Some(wait) = local_inference_time {
                    let timestamp_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default().as_millis() as u64;
                    let _ = ah.emit("local-dictation-timing", serde_json::json!({
                        "operationId": recording_operation_id,
                        "timestampMs": timestamp_ms,
                        "audioSeconds": stop_context.recording_elapsed.as_secs_f64(),
                        "waitSeconds": wait.as_secs_f64(),
                    }));
                }
            }

            let preview_processing_before_insert = should_show_preview_processing_before_insert(
                &recording_settings,
                profile_id_for_postprocess.as_deref(),
                &transcription,
                preview_output_only_enabled,
                invoked_from_preview_action,
            );
            if preview_processing_before_insert {
                start_preview_processing_before_insert(&ah);
            }

            // Smart Spacing follows the detected language; translated text stays English.
            let translated = profile_id_for_postprocess
                .as_deref()
                .and_then(|id| recording_settings.transcription_profile(id))
                .map_or(recording_settings.translate_to_english, |profile| profile.translate_to_english);
            if let Some(language) = language_decision.as_ref()
                .and_then(|decision| decision.language.clone())
                .filter(|_| !translated)
            {
                crate::clipboard::set_dictation_spacing_language(recording_operation_id, language);
            }

            let preview_shares_audio = preview_fragments_share_audio(recording_operation_id);
            let post_process_settings = automatic_post_process_settings(
                recording_settings,
                profile_id_for_postprocess.as_deref(),
                invoked_from_preview_llm,
            );
            let profile_for_llm = profile_id_for_postprocess
                .as_deref()
                .filter(|id| *id != "default")
                .and_then(|id| post_process_settings.transcription_profile(id));
            let llm_post_process_will_run = if force_post_process && !invoked_from_preview_llm {
                resolve_forced_post_process_requested(&post_process_settings, profile_for_llm)
            } else {
                resolve_history_post_process_requested(&post_process_settings, profile_for_llm)
                    && short_dictation_post_process_skip(
                        &post_process_settings,
                        &text_for_post_process_length_check(
                            &post_process_settings,
                            &transcription,
                        ),
                        false,
                    )
                    .is_none()
            };
            // The LLM answer is inserted while it streams only where the text goes straight
            // to the target window; held, buffered and streamed transcriptions keep their path.
            let mut llm_live_insert = (!uses_streaming_insert
                && !preview_output_only_enabled
                && !invoked_from_preview_action
                && !preview_processing_before_insert
                && output_settings.paste_method != crate::settings::PasteMethod::None
                && !output_settings.buffers_external_output()
                && llm_post_process_will_run
                && llm_live_insert_is_protected(
                    &output_settings,
                    crate::live_output_buffer::enabled(recording_operation_id),
                )
                && crate::llm_live_output::live_stream_insert_enabled(
                    &post_process_settings,
                    profile_for_llm,
                ))
            .then(|| LlmLiveInsert::new(&ah, operation_stamp, &post_process_settings));
            let pre_saved_for_cancel = pre_saved_file_name.clone();
            let has_meaningful_audio_for_cancel =
                crate::managers::audio::has_meaningful_cancelled_audio(&samples);
            let final_text = match apply_post_processing_and_history(
                &ah,
                &binding_id,
                &post_process_settings,
                transcription,
                samples,
                profile_id_for_postprocess,
                &current_app,
                pre_saved_file_name,
                None,
                force_post_process && !invoked_from_preview_llm,
                Some(operation_stamp),
                llm_live_insert.as_mut(),
                language_decision,
            )
            .await
            {
                Some(text) => text,
                None => {
                    if let Some(file_name) = pre_saved_for_cancel {
                        if has_meaningful_audio_for_cancel
                            && is_transcribe_binding_id(&binding_id)
                            && get_settings(&ah).save_cancelled_recordings_in_history
                        {
                            crate::utils::spawn_save_cancelled_recording_file(&ah, file_name);
                        } else {
                            discard_pre_saved_recording(&ah, &file_name);
                        }
                    }
                    let llm_clipboard_session =
                        llm_live_insert.as_ref().is_some_and(|live| live.clipboard_session);
                    if (uses_streaming_insert && !preview_output_only_enabled) || llm_clipboard_session {
                        end_streaming_paste_session_after_output_queue(
                            &ah,
                            recording_operation_id,
                            streaming_clipboard_timeout_ms,
                        );
                    } else if operation_stamp.is_replaced(&ah) {
                        debug!("Leaving the preview to the recording that replaced this one");
                    } else if preview_processing_before_insert {
                        fail_preview_processing_before_insert(
                            &ah,
                            "Processing before insert was cancelled.".to_string(),
                        );
                    } else if preview_output_only_enabled && !invoked_from_preview_action {
                        close_preview_output_mode_workflow(&ah, true);
                    }
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                debug!(
                    "Discarding processed output for stale operation {}",
                    recording_operation_id
                );
                finish_guard.finish();
                return;
            }

            // The streamed LLM answer is already inserted; the session finalizer completes it.
            let llm_live_final_text = llm_live_insert
                .as_ref()
                .filter(|live| live.completed)
                .map(|live| live.processor.final_text(&post_process_settings));
            let llm_live_inserted = llm_live_final_text.is_some();

            wait_for_early_opening_key(&ah, recording_operation_id, operation_stamp).await;
            let ah_clone = ah.clone();
            let final_text_for_ui = final_text.clone();
            let final_text_for_insert =
                if preview_output_only_enabled && !invoked_from_preview_action {
                    Some(append_preview_text_with_overlap(
                        &crate::managers::preview_output_mode::recording_prefix_text(),
                        &final_text,
                        preview_shares_audio,
                    ))
                } else {
                    None
                };
            if !preview_output_only_enabled {
                before_dictation_final_output(&ah, llm_live_final_text.as_deref().unwrap_or(&final_text));
            }
            let overlay_generation =
                crate::plus_overlay_state::current_recording_overlay_generation();
            let output_method = output_settings.paste_method;
            let final_output = move || {
                if operation_stamp.was_cancelled(&ah_clone) {
                    debug!(
                        "Skipping queued dictation output for cancelled operation {}",
                        operation_stamp.operation_id
                    );
                    return;
                }
                // Streaming paths already inserted only committed text incrementally;
                // the operation-scoped session finalizer owns trailing whitespace and
                // the clipboard.
                if !uses_streaming_insert && !preview_output_only_enabled && !llm_live_inserted {
                    let result = utils::paste_dictation_output(final_text_for_ui.clone(), ah_clone.clone(),
                        &output_settings, || !operation_stamp.was_cancelled(&ah_clone), recording_operation_id);
                    if report_dictation_paste_result(&ah_clone, result,
                        !final_text_for_ui.trim().is_empty(), operation_stamp.was_cancelled(&ah_clone)) {
                        play_result_ready_sound(&ah_clone);
                    }
                }
                crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                    &ah_clone,
                    overlay_generation,
                );
            };
            if cfg!(target_os = "linux") && output_method == crate::settings::PasteMethod::ExternalScript {
                // Keep ownership (and Cancel) until the script finishes, without
                // blocking GTK or allowing another recording to overtake delivery.
                if let Err(error) = run_output_task_sync_with_result(
                    output_method, streaming_clipboard_timeout_ms, final_output,
                ) {
                    warn!("Failed to finish external script output: {error}");
                }
            } else {
                crate::output_dispatch::run(final_output).ok();
            }

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            if preview_output_only_enabled {
                if let Some(text_to_insert) = final_text_for_insert {
                    if let Err(err) =
                        finalize_preview_workflow_after_stop(&ah, text_to_insert, operation_stamp)
                            .await
                    {
                        if preview_processing_before_insert {
                            stop_preview_processing_before_insert(&ah);
                        }
                        crate::managers::preview_output_mode::set_error(&ah, Some(err));
                    }
                } else if invoked_from_preview_action {
                    update_preview_text_for_output_mode(&ah, &final_text, preview_shares_audio);
                    play_result_ready_sound(&ah);
                }
            }

            if insert_native_fallback {
                let app_for_paste = ah.clone();
                let delivered = ah.state::<Arc<TranscriptionManager>>().stream_delivered_text();
                let text = undelivered_stream_text(&final_text, &delivered);
                if let Err(error) = crate::output_dispatch::run(move || {
                    if text.is_empty() || operation_stamp.was_cancelled(&app_for_paste) {
                        return;
                    }
                    if let Err(error) = crate::clipboard::paste_stream_chunk_for_operation(
                        text, app_for_paste, recording_operation_id,
                    ) {
                        warn!("Failed to insert the complete transcription: {}", error);
                    }
                }) {
                    warn!("Failed to queue the complete transcription insert: {}", error);
                }
            }

            if (uses_streaming_insert && !preview_output_only_enabled) || llm_live_inserted {
                let output_finalized = finalize_streaming_paste_session_after_output_queue(
                    &ah,
                    recording_operation_id,
                    operation_stamp,
                    streaming_clipboard_timeout_ms,
                    llm_live_final_text.unwrap_or_else(|| final_text.clone()),
                );
                if output_finalized {
                    play_result_ready_sound(&ah);
                }
            }

            finish_guard.finish();
        })));
    }
}

impl ShortcutAction for SendToExtensionAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let start_time = Instant::now();
        debug!(
            "SendToExtensionAction::start called for binding: {}",
            binding_id
        );

        // Check if extension is online before starting
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        if !cm.is_online() {
            debug!("Extension is offline, showing error overlay");
            crate::plus_overlay_state::show_error_overlay(
                app,
                crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
            );
            reset_toggle_state(app, binding_id);
            return;
        }

        let settings = get_settings(app);
        let use_soniox_live = should_use_live_streaming(&settings);

        if !start_recording_with_feedback(app, binding_id) {
            reset_toggle_state(app, binding_id);
            return;
        }

        if use_soniox_live {
            if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
                crate::utils::cancel_current_operation(app);
                let _ = app.emit("remote-stt-error", err.clone());
                crate::plus_overlay_state::handle_transcription_error(app, &err);
                return;
            }
        }

        debug!(
            "SendToExtensionAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return, // No active session - nothing to do
        };
        let operation_stamp = stop_context.operation_stamp();
        let StopRecordingContext {
            operation_id: recording_operation_id,
            current_app,
            recording_settings,
            ..
        } = stop_context;

        let ah = app.clone();
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        let binding_id = binding_id.to_string();

        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            let (transcription, samples) = match get_transcription_or_cleanup(
                &ah,
                &binding_id,
                recording_operation_id,
                None,
                recording_settings.clone(),
            )
            .await
            {
                Some(res) => res,
                None => {
                    finish_guard.finish();
                    return;
                }
            };

            if transcription.is_empty() {
                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }

            // Use default profile (None) for extension actions
            let final_text = match apply_post_processing_and_history(
                &ah,
                &binding_id,
                &recording_settings,
                transcription,
                samples,
                None,
                &current_app,
                None,
                None,
                false,
                Some(operation_stamp),
                None,
                None,
            )
            .await
            {
                Some(text) => text,
                None => {
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            if !cm.is_online() {
                // The extension left while the user was speaking; the text is in History.
                change_tray_icon(&ah, TrayIconState::Idle);
                crate::plus_overlay_state::show_error_overlay(
                    &ah,
                    crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
                );
                finish_guard.finish();
                return;
            }

            match cm.queue_message(&final_text) {
                Ok(id) => debug!("Connector message queued with id: {}", id),
                Err(e) => error!("Failed to queue connector message: {}", e),
            }

            let ah_clone = ah.clone();
            let overlay_generation =
                crate::plus_overlay_state::current_recording_overlay_generation();
            crate::output_dispatch::run(move || {
                crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                    &ah_clone,
                    overlay_generation,
                );
            })
            .ok();

            finish_guard.finish();
        });
    }
}

impl ShortcutAction for SendToExtensionWithSelectionAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let start_time = Instant::now();
        debug!(
            "SendToExtensionWithSelectionAction::start called for binding: {}",
            binding_id
        );

        // Check if extension is online before starting
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        if !cm.is_online() {
            debug!("Extension is offline, showing error overlay");
            crate::plus_overlay_state::show_error_overlay(
                app,
                crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
            );
            reset_toggle_state(app, binding_id);
            return;
        }

        let settings = get_settings(app);
        let use_soniox_live = should_use_live_streaming(&settings);

        if !start_recording_with_feedback(app, binding_id) {
            reset_toggle_state(app, binding_id);
            return;
        }

        if use_soniox_live {
            if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
                crate::utils::cancel_current_operation(app);
                let _ = app.emit("remote-stt-error", err.clone());
                crate::plus_overlay_state::handle_transcription_error(app, &err);
                return;
            }
        }

        debug!(
            "SendToExtensionWithSelectionAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return, // No active session - nothing to do
        };
        let operation_stamp = stop_context.operation_stamp();
        let StopRecordingContext {
            operation_id: recording_operation_id,
            current_app,
            recording_settings,
            ..
        } = stop_context;

        let ah = app.clone();
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        let binding_id = binding_id.to_string();

        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            let (transcription, samples) = match get_transcription_or_cleanup(
                &ah,
                &binding_id,
                recording_operation_id,
                None,
                recording_settings.clone(),
            )
            .await
            {
                Some(res) => res,
                None => {
                    finish_guard.finish();
                    return;
                }
            };

            let final_transcription = if transcription.trim().is_empty() {
                if !recording_settings.send_to_extension_with_selection_allow_no_voice {
                    utils::hide_recording_overlay(&ah);
                    change_tray_icon(&ah, TrayIconState::Idle);
                    finish_guard.finish();
                    return;
                }
                let quick_tap_threshold_samples = quick_tap_threshold_samples(
                    recording_settings.send_to_extension_with_selection_quick_tap_threshold_ms,
                );
                if samples.len() >= quick_tap_threshold_samples {
                    debug!(
                        "Ignoring no-voice SendToExtensionWithSelection ({} samples >= quick tap threshold {})",
                        samples.len(),
                        quick_tap_threshold_samples
                    );
                    utils::hide_recording_overlay(&ah);
                    change_tray_icon(&ah, TrayIconState::Idle);
                    finish_guard.finish();
                    return;
                }
                String::new()
            } else {
                // Use default profile (None) for extension actions
                match apply_post_processing_and_history(
                    &ah,
                    &binding_id,
                    &recording_settings,
                    transcription,
                    samples,
                    None,
                    &current_app,
                    None,
                    None,
                    false,
                    Some(operation_stamp),
                    None,
                    None,
                )
                .await
                {
                    Some(text) => text,
                    None => {
                        finish_guard.finish();
                        return;
                    }
                }
            };

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            if !cm.is_online() {
                // The extension left while the user was speaking; the text is in History.
                change_tray_icon(&ah, TrayIconState::Idle);
                crate::plus_overlay_state::show_error_overlay(
                    &ah,
                    crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
                );
                finish_guard.finish();
                return;
            }

            let selected_text = utils::capture_selection_text_copy(&ah).unwrap_or_default();
            let message = build_extension_message(
                &ah,
                &recording_settings,
                &final_transcription,
                &selected_text,
                &current_app,
            );

            if !message.trim().is_empty() {
                let _ = cm.queue_message(&message);
            }

            let ah_clone = ah.clone();
            let overlay_generation =
                crate::plus_overlay_state::current_recording_overlay_generation();
            crate::output_dispatch::run(move || {
                crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                    &ah_clone,
                    overlay_generation,
                );
            })
            .ok();

            finish_guard.finish();
        });
    }
}

#[derive(Clone, Serialize)]
struct LocalizedErrorPayload {
    key: Option<&'static str>,
    value: Option<String>,
    message: String,
}

fn emit_screenshot_error(app: &AppHandle, message: impl Into<String>) {
    emit_screenshot_error_localized(app, None, None, message);
}

fn emit_screenshot_error_localized(
    app: &AppHandle,
    key: Option<&'static str>,
    value: Option<String>,
    message: impl Into<String>,
) {
    let message = message.into();
    error!("Screenshot action error: {}", message);
    let _ = app.emit(
        "screenshot-error",
        LocalizedErrorPayload {
            key,
            value,
            message,
        },
    );
}

/// Expands Windows-style environment variables like %USERPROFILE% in a path string.
/// On non-Windows platforms, returns the path unchanged.
#[cfg(target_os = "windows")]
fn expand_env_vars(path: &str) -> String {
    let mut result = String::with_capacity(path.len());
    let mut rest = path;
    // One pass: inserted values are never rescanned, and an unknown %NAME% or
    // a lone % stays literal without stopping later expansions.
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let known = after.find('%').and_then(|end| {
            let name = &after[..end];
            if name.is_empty() {
                return None;
            }
            std::env::var(name).ok().map(|value| (value, end))
        });
        if let Some((value, end)) = known {
            result.push_str(&value);
            rest = &after[end + 1..];
        } else {
            result.push('%');
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

#[cfg(not(target_os = "windows"))]
fn expand_env_vars(path: &str) -> String {
    // On Unix, could expand $VAR or ${VAR} if needed, but for now just return as-is
    path.to_string()
}

#[cfg(all(test, target_os = "windows"))]
mod expand_env_vars_tests {
    use super::expand_env_vars;

    #[test]
    fn unknown_variable_or_lone_percent_does_not_stop_expansion() {
        let home = std::env::var("USERPROFILE").unwrap();
        assert_eq!(
            expand_env_vars(r"%AIVORELAY_UNSET_VAR%\%USERPROFILE%\Pictures"),
            format!(r"%AIVORELAY_UNSET_VAR%\{home}\Pictures")
        );
        assert_eq!(
            expand_env_vars(r"D:\100%\%USERPROFILE%"),
            format!(r"D:\100%\{home}")
        );
        assert_eq!(expand_env_vars("%%"), "%%");
    }
}

/// Collects all image files in a folder into a HashSet for quick existence checks.
fn collect_existing_images(folder: &std::path::Path, recursive: bool) -> HashSet<PathBuf> {
    let mut images = HashSet::new();

    fn scan(dir: &std::path::Path, recursive: bool, images: &mut HashSet<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && recursive {
                    scan(&path, recursive, images);
                    continue;
                }
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase());
                if matches!(
                    ext.as_deref(),
                    Some("png")
                        | Some("jpg")
                        | Some("jpeg")
                        | Some("gif")
                        | Some("webp")
                        | Some("bmp")
                ) {
                    images.insert(path);
                }
            }
        }
    }
    scan(folder, recursive, &mut images);
    images
}

/// Finds the newest image in a folder, optionally recursive.
fn find_newest_image(folder: &std::path::Path, recursive: bool) -> Option<PathBuf> {
    let mut newest: Option<(PathBuf, std::time::SystemTime)> = None;

    fn scan(
        dir: &std::path::Path,
        recursive: bool,
        newest: &mut Option<(PathBuf, std::time::SystemTime)>,
    ) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() && recursive {
                    scan(&path, recursive, newest);
                    continue;
                }
                if !path.is_file() {
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase());
                if matches!(
                    ext.as_deref(),
                    Some("png")
                        | Some("jpg")
                        | Some("jpeg")
                        | Some("gif")
                        | Some("webp")
                        | Some("bmp")
                ) {
                    if let Ok(metadata) = path.metadata() {
                        if let Ok(modified) = metadata.modified() {
                            if newest.is_none() || modified > newest.as_ref().unwrap().1 {
                                *newest = Some((path, modified));
                            }
                        }
                    }
                }
            }
        }
    }
    scan(folder, recursive, &mut newest);
    newest.map(|(p, _)| p)
}

/// Watches for a NEW image file (created after start_time and not in existing_files).
async fn watch_for_new_image(
    folder: PathBuf,
    timeout_secs: u64,
    recursive: bool,
    existing_files: HashSet<PathBuf>,
    start_time: std::time::SystemTime,
    allow_fallback_to_old: bool,
) -> Result<PathBuf, String> {
    use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
    use std::sync::mpsc;
    use std::time::Duration;

    debug!(
        "watch_for_new_image: folder={}, timeout={}s, existing_files_count={}, recursive={}",
        folder.display(),
        timeout_secs,
        existing_files.len(),
        recursive
    );

    let (tx, rx) = mpsc::channel();

    // Create watcher
    let mut watcher = RecommendedWatcher::new(
        move |res: Result<notify::Event, notify::Error>| {
            if let Ok(event) = res {
                // Only interested in create/modify events
                if matches!(
                    event.kind,
                    notify::EventKind::Create(_) | notify::EventKind::Modify(_)
                ) {
                    for path in event.paths {
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.to_lowercase());
                        let is_image = matches!(
                            ext.as_deref(),
                            Some("png")
                                | Some("jpg")
                                | Some("jpeg")
                                | Some("gif")
                                | Some("webp")
                                | Some("bmp")
                        );
                        if is_image && path.is_file() {
                            let _ = tx.send(path);
                        }
                    }
                }
            }
        },
        Config::default(),
    )
    .map_err(|e| format!("Failed to create file watcher: {}", e))?;

    // Start watching - use recursive mode if enabled
    let watch_mode = if recursive {
        RecursiveMode::Recursive
    } else {
        RecursiveMode::NonRecursive
    };
    watcher
        .watch(&folder, watch_mode)
        .map_err(|e| format!("Failed to watch folder: {}", e))?;

    // Wait for new file or timeout
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);

    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            // Timeout - check for recent files if fallback is allowed (e.g. strict mode disabled)
            if allow_fallback_to_old {
                if let Some(recent) = find_newest_image(&folder, recursive) {
                    return Ok(recent);
                }
            }
            return Err("Screenshot timeout: no new image detected".to_string());
        }

        // Helper check for "is this a new file"
        let is_new_file = |path: &PathBuf| -> bool {
            let is_known_old = existing_files.contains(path);
            let is_fresh = if let Ok(meta) = path.metadata() {
                if let Ok(modified) = meta.modified() {
                    modified > start_time
                } else {
                    false
                }
            } else {
                false
            };
            // It's new if it wasn't there before, OR it was there but modified recently (overwrite)
            !is_known_old || is_fresh
        };

        match rx.recv_timeout(remaining.min(Duration::from_millis(500))) {
            Ok(path) => {
                debug!("watch_for_new_image: watcher event for {:?}", path);
                // Give the file system a moment to finish writing
                tokio::time::sleep(Duration::from_millis(100)).await;
                let is_new = is_new_file(&path);
                debug!(
                    "watch_for_new_image: path exists={}, is_new={}",
                    path.exists(),
                    is_new
                );
                if path.exists() && is_new {
                    return Ok(path);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Polling fallback: check if any file in folder is new
                // This covers cases where watcher might miss an event
                if let Some(path) = find_newest_image(&folder, recursive) {
                    let is_new = is_new_file(&path);
                    debug!(
                        "watch_for_new_image: polling found {:?}, is_new={}",
                        path, is_new
                    );
                    if is_new {
                        return Ok(path);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("File watcher disconnected".to_string());
            }
        }
    }
}

impl ShortcutAction for SendScreenshotToExtensionAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let start_time = Instant::now();
        debug!(
            "SendScreenshotToExtensionAction::start called for binding: {}",
            binding_id
        );

        if !cfg!(target_os = "windows") {
            emit_screenshot_error(
                app,
                "Screenshot capture for Browser Connector is only supported on Windows.",
            );
            reset_toggle_state(app, binding_id);
            return;
        }

        let settings = get_settings(app);
        if settings.screenshot_capture_method == crate::settings::ScreenshotCaptureMethod::Native
            && crate::webview_mode::webviews_disabled()
        {
            emit_screenshot_error_localized(
                app,
                Some("errors.screenshot.nativeRegionUnavailable"),
                None,
                "Native Region Capture is unavailable in no-WebView mode.",
            );
            reset_toggle_state(app, binding_id);
            return;
        }

        // Check if extension is online before starting
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        if !cm.is_online() {
            debug!("Extension is offline, showing error overlay");
            crate::plus_overlay_state::show_error_overlay(
                app,
                crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
            );
            reset_toggle_state(app, binding_id);
            return;
        }

        let use_soniox_live = should_use_live_streaming(&settings);

        if !start_recording_with_feedback(app, binding_id) {
            reset_toggle_state(app, binding_id);
            return;
        }

        if use_soniox_live {
            if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
                crate::utils::cancel_current_operation(app);
                let _ = app.emit("remote-stt-error", err.clone());
                crate::plus_overlay_state::handle_transcription_error(app, &err);
                return;
            }
        }

        debug!(
            "SendScreenshotToExtensionAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        if !cm.is_online() {
            // The extension went offline while the user was speaking.
            crate::utils::cancel_current_operation(app);
            let _ = take_recording_app_context(binding_id);
            crate::plus_overlay_state::show_error_overlay(
                app,
                crate::plus_overlay_state::OverlayErrorCategory::ExtensionOffline,
            );
            return;
        }

        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return, // No active session - nothing to do
        };
        let recording_operation_id = stop_context.operation_id;
        let recording_settings = stop_context.recording_settings;

        let ah = app.clone();
        let cm = Arc::clone(&app.state::<Arc<ConnectorManager>>());
        let binding_id = binding_id.to_string();

        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            let (voice_text, samples) = match get_transcription_or_cleanup(
                &ah,
                &binding_id,
                recording_operation_id,
                None,
                recording_settings.clone(),
            )
            .await
            {
                Some(res) => res,
                None => {
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            let final_voice_text = if voice_text.trim().is_empty() {
                if !recording_settings.screenshot_allow_no_voice {
                    emit_screenshot_error_localized(
                        &ah,
                        Some("errors.screenshot.noVoiceInstruction"),
                        None,
                        "No voice instruction captured. Enable Allow Quick Tap to send screenshot without voice.",
                    );
                    utils::hide_recording_overlay(&ah);
                    change_tray_icon(&ah, TrayIconState::Idle);
                    finish_guard.finish();
                    return;
                }

                let quick_tap_threshold_samples = quick_tap_threshold_samples(
                    recording_settings.screenshot_quick_tap_threshold_ms.clamp(
                        crate::settings::SCREENSHOT_QUICK_TAP_MIN_MS,
                        crate::settings::SCREENSHOT_QUICK_TAP_MAX_MS,
                    ),
                );
                if samples.len() >= quick_tap_threshold_samples {
                    debug!(
                        "Ignoring no-voice screenshot send ({} samples >= quick tap threshold {})",
                        samples.len(),
                        quick_tap_threshold_samples
                    );
                    emit_screenshot_error_localized(
                        &ah,
                        Some("errors.screenshot.quickTapThresholdExceeded"),
                        None,
                        "Quick Tap threshold exceeded. Speak an instruction or tap faster.",
                    );
                    utils::hide_recording_overlay(&ah);
                    change_tray_icon(&ah, TrayIconState::Idle);
                    finish_guard.finish();
                    return;
                }

                recording_settings
                    .screenshot_no_voice_default_prompt
                    .clone()
            } else {
                voice_text
            };

            // Hide overlay immediately after transcription (avoid capturing it in screenshots)
            utils::hide_recording_overlay_immediately(&ah);
            change_tray_icon(&ah, TrayIconState::Idle);

            if recording_settings.screenshot_capture_method
                == crate::settings::ScreenshotCaptureMethod::Native
            {
                // Native region capture (Windows only)
                #[cfg(target_os = "windows")]
                {
                    use crate::region_capture::{open_region_picker, RegionCaptureResult};

                    let capture_result =
                        open_region_picker(&ah, recording_settings.native_region_capture_mode)
                            .await;
                    if !finish_guard.is_current() {
                        finish_guard.finish();
                        return;
                    }
                    match capture_result {
                        RegionCaptureResult::Selected { region, image_data } => {
                            debug!("Screenshot captured for region: {:?}", region);
                            // Send screenshot bytes directly to connector
                            let _ = cm.queue_bundle_message_bytes(
                                &final_voice_text,
                                image_data,
                                "image/png",
                            );
                        }
                        RegionCaptureResult::Cancelled => {
                            debug!("Screenshot capture cancelled by user");
                            // Just return, no error - user intentionally cancelled
                        }
                        RegionCaptureResult::Error(e) => {
                            emit_screenshot_error(&ah, &e);
                        }
                        // Only the annotate overlay produces this.
                        RegionCaptureResult::Annotated { .. } => {}
                    }
                }

                #[cfg(not(target_os = "windows"))]
                {
                    emit_screenshot_error(
                        &ah,
                        "Native screenshot capture is only supported on Windows.",
                    );
                }
                finish_guard.finish();
                return;
            }

            // Validate screenshot folder before launching capture tool
            let screenshot_folder =
                PathBuf::from(expand_env_vars(&recording_settings.screenshot_folder));
            if !screenshot_folder.exists() {
                let folder = screenshot_folder.display().to_string();
                let message = format!("Screenshot folder not found: {}", folder);
                emit_screenshot_error_localized(
                    &ah,
                    Some("errors.screenshot.folderNotFound"),
                    Some(folder),
                    message,
                );
                finish_guard.finish();
                return;
            }
            if !screenshot_folder.is_dir() {
                let folder = screenshot_folder.display().to_string();
                let message = format!("Screenshot path is not a folder: {}", folder);
                emit_screenshot_error_localized(
                    &ah,
                    Some("errors.screenshot.pathNotFolder"),
                    Some(folder),
                    message,
                );
                finish_guard.finish();
                return;
            }

            // Snapshot existing files to prevent picking up old ones
            let existing_files = collect_existing_images(
                &screenshot_folder,
                recording_settings.screenshot_include_subfolders,
            );
            let start_time = std::time::SystemTime::now();

            // Launch screenshot tool
            let capture_command = recording_settings.screenshot_capture_command.clone();
            if !capture_command.trim().is_empty() {
                #[cfg(target_os = "windows")]
                let _ = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-Command", &capture_command])
                    .spawn();
            }

            // Wait for screenshot
            let timeout = recording_settings.screenshot_timeout_seconds.clamp(
                crate::settings::SCREENSHOT_TIMEOUT_MIN_SECONDS,
                crate::settings::SCREENSHOT_TIMEOUT_MAX_SECONDS,
            ) as u64;
            let screenshot_result = watch_for_new_image(
                screenshot_folder,
                timeout,
                recording_settings.screenshot_include_subfolders,
                existing_files,
                start_time,
                !recording_settings.screenshot_require_recent, // Fallback if requirement is disabled
            )
            .await;
            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }
            match screenshot_result {
                Ok(path) => {
                    let _ = cm.queue_bundle_message(&final_voice_text, &path);
                }
                Err(e) => {
                    emit_screenshot_error(&ah, &e);
                }
            }

            finish_guard.finish();
        });
    }
}

impl ShortcutAction for AiReplaceSelectionAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let target = utils::output_foreground_window();
        let start_time = Instant::now();
        debug!(
            "AiReplaceSelectionAction::start called for binding: {}",
            binding_id
        );

        if !cfg!(target_os = "windows") {
            emit_ai_replace_error(app, "AI Replace Selection is only supported on Windows.");
            reset_toggle_state(app, binding_id);
            return;
        }

        let mut settings = settings_for_binding(app, binding_id);
        settings.ai_replace_target_window = target;
        let use_soniox_live = should_use_live_streaming(&settings);

        if !start_recording_with_feedback_with_settings(app, binding_id, settings.clone(), None, true, false, None) {
            reset_toggle_state(app, binding_id);
            return;
        }

        if use_soniox_live {
            if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
                crate::utils::cancel_current_operation(app);
                let _ = app.emit("remote-stt-error", err.clone());
                crate::plus_overlay_state::handle_transcription_error(app, &err);
                return;
            }
        }

        debug!(
            "AiReplaceSelectionAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return,
        };
        let StopRecordingContext {
            operation_id: recording_operation_id,
            current_app,
            recording_settings,
            ..
        } = stop_context;

        let ah = app.clone();
        let binding_id = binding_id.to_string();

        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            // Register LLM operation tracking before selection capture so cancel
            // cannot be missed between destructive cut and LLM request start.
            let llm_tracker = Arc::clone(&ah.state::<Arc<LlmOperationTracker>>());
            let operation_id = llm_tracker.start_operation();

            let (transcription, _) = match get_transcription_or_cleanup_detailed(
                &ah,
                &binding_id,
                recording_operation_id,
                None,
                recording_settings.clone(),
                None,
            )
            .await
            {
                TranscriptionFetchOutcome::Success(res) => res,
                TranscriptionFetchOutcome::Cancelled
                | TranscriptionFetchOutcome::ErrorOverlayShown => {
                    finish_guard.finish();
                    return;
                }
                TranscriptionFetchOutcome::ErrorNoOverlay => {
                    utils::hide_recording_overlay(&ah);
                    change_tray_icon(&ah, TrayIconState::Idle);
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            if transcription.trim().is_empty() {
                if !recording_settings.ai_replace_allow_quick_tap {
                    show_ai_replace_error_overlay(&ah, "No instruction captured.");
                    finish_guard.finish();
                    return;
                }
                // proceeding with empty transcription
            }

            if llm_tracker.is_cancelled(operation_id) {
                debug!(
                    "LLM operation {} was cancelled before selection capture",
                    operation_id
                );
                // cancel_current_operation already handled overlay/session cleanup.
                return;
            }

            let target = if recording_settings.ai_replace_protect_target {
                let Some(window) = recording_settings.ai_replace_target_window else {
                    show_ai_replace_error_overlay(&ah, "Could not identify the original window.");
                    finish_guard.finish();
                    return;
                };
                Some(window)
            } else {
                None
            };
            let method = get_settings(&ah).paste_method;
            let mode = match target {
                Some(window) if method != crate::settings::PasteMethod::None =>
                    utils::AiReplaceMode::Protected { window },
                _ => utils::AiReplaceMode::new(method, recording_settings.ai_replace_restore_on_error),
            };
            let restore_on_error = mode.restore_on_error();
            let selected_text = match mode.capture(&ah, recording_settings.ai_replace_allow_no_selection, target) {
                Ok(text) => text,
                Err(_) => {
                    show_ai_replace_error_overlay(&ah, "Could not capture selection.");
                    finish_guard.finish();
                    return;
                }
            };

            if llm_tracker.is_cancelled(operation_id) {
                debug!(
                    "LLM operation {} was cancelled after selection capture",
                    operation_id
                );
                maybe_restore_ai_replace_selection(
                    &ah,
                    &selected_text,
                    restore_on_error,
                    "LLM cancellation",
                );
                // cancel_current_operation already handled overlay/session cleanup.
                return;
            }

            show_thinking_overlay(&ah);

            let hm = Arc::clone(&ah.state::<Arc<HistoryManager>>());
            let instruction_for_history = transcription.clone();
            let selection_for_history = selected_text.clone();

            match ai_replace_with_llm(
                &ah,
                &recording_settings,
                &selected_text,
                &transcription,
                &current_app,
                operation_id,
                recording_operation_id,
            )
            .await
            {
                Ok(output) => {
                    // Check if operation was cancelled while we were waiting
                    if llm_tracker.is_cancelled(operation_id) || !finish_guard.is_current() {
                        debug!(
                            "LLM operation {} was cancelled, discarding result",
                            operation_id
                        );
                        maybe_restore_ai_replace_selection(
                            &ah,
                            &selected_text,
                            restore_on_error,
                            "LLM cancellation",
                        );
                        // Overlay already hidden by cancel_current_operation
                        // exit_processing already called by cancel
                        return;
                    }

                    // Save to history with AI response
                    let hm_clone = Arc::clone(&hm);
                    let instruction_clone = instruction_for_history.clone();
                    let selection_clone = selection_for_history.clone();
                    let output_for_history = output.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = hm_clone
                            .save_ai_replace_entry(
                                instruction_clone,
                                selection_clone,
                                Some(output_for_history),
                            )
                            .await
                        {
                            error!("Failed to save AI Replace entry to history: {}", e);
                        }
                    });

                    let ah_clone = ah.clone();
                    let restore_text = selected_text.clone();
                    let llm_tracker_for_apply = Arc::clone(&llm_tracker);
                    let operation_id_for_apply = operation_id;
                    let overlay_generation =
                        crate::plus_overlay_state::current_recording_overlay_generation();
                    crate::output_dispatch::run(move || {
                        if llm_tracker_for_apply.is_cancelled(operation_id_for_apply) {
                            debug!(
                                "LLM operation {} was cancelled before applying output",
                                operation_id_for_apply
                            );
                            if restore_on_error && !restore_text.is_empty() {
                                if let Err(restore_err) =
                                    utils::restore_ai_replace_selection(restore_text.clone(), ah_clone.clone())
                                {
                                    error!(
                                        "Failed to restore original selection after cancellation: {}",
                                        restore_err
                                    );
                                }
                            }
                            return;
                        }

                        let cancelled = || llm_tracker_for_apply.is_cancelled(operation_id_for_apply);
                        let applied = mode.apply(output.clone(), &restore_text, ah_clone.clone(), cancelled);
                        if let Err(e) = applied {
                            error!("Failed to apply AI Replace output: {}", e);
                            if restore_on_error && !restore_text.is_empty() {
                                if let Err(restore_err) =
                                    utils::restore_ai_replace_selection(restore_text.clone(), ah_clone.clone())
                                {
                                    error!(
                                        "Failed to restore original selection after paste error: {}",
                                        restore_err
                                    );
                                }
                            }
                            show_ai_replace_error_overlay(
                                &ah_clone,
                                "AI replace failed while applying result.",
                            );
                            return;
                        }
                        if matches!(applied, Ok(false)) && !cancelled() {
                            if crate::webview_mode::webviews_disabled()
                                || crate::managers::preview_output_mode::is_active()
                                || crate::overlay::is_soniox_live_preview_session_active()
                            {
                                show_ai_replace_error_overlay(&ah_clone, "Target changed. Check AI Replace history for the result.");
                                return;
                            }
                            let settings = crate::settings::ResolvedOutputSettings::resolve(&get_settings(&ah_clone), None);
                            show_retained_live_output_preview(&ah_clone, output, AI_REPLACE_RESULT_PREVIEW.into(),
                                None, settings.without_key_actions());
                        }
                        crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                            &ah_clone,
                            overlay_generation,
                        );
                    })
                    .ok();
                }
                Err(err_message) => {
                    // Check if cancelled - if so, skip error reporting
                    if llm_tracker.is_cancelled(operation_id) {
                        debug!(
                            "LLM operation {} was cancelled, skipping error handling",
                            operation_id
                        );
                        maybe_restore_ai_replace_selection(
                            &ah,
                            &selected_text,
                            restore_on_error,
                            "LLM cancellation",
                        );
                        // exit_processing already called by cancel
                        return;
                    }

                    // Save to history with no AI response (indicates failure)
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = hm
                            .save_ai_replace_entry(
                                instruction_for_history,
                                selection_for_history,
                                None, // Response never received
                            )
                            .await
                        {
                            error!("Failed to save AI Replace entry to history: {}", e);
                        }
                    });

                    maybe_restore_ai_replace_selection(
                        &ah,
                        &selected_text,
                        restore_on_error,
                        "AI Replace error",
                    );

                    show_ai_replace_error_overlay(&ah, err_message);
                }
            }

            finish_guard.finish();
        });
    }
}

// Cancel Action
struct CancelAction;

impl ShortcutAction for CancelAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        utils::cancel_current_operation(app);
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Nothing to do on stop for cancel
    }

    fn is_instant(&self) -> bool {
        true
    }
}

// Test Action
struct TestAction;

impl ShortcutAction for TestAction {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        log::info!(
            "Shortcut ID '{}': Started - {} (App: {})", // Changed "Pressed" to "Started" for consistency
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        log::info!(
            "Shortcut ID '{}': Stopped - {} (App: {})", // Changed "Released" to "Stopped" for consistency
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }
}

// Repaste Last Action
impl ShortcutAction for RepastLastAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        debug!("RepastLastAction::start called");

        let ah = app.clone();

        tauri::async_runtime::spawn(async move {
            if has_last_remote_recording_retry() {
                debug!("Repaste action rerouted to pending Remote API transcription retry");
                if let Err(err) = retry_last_remote_transcription(ah.clone()).await {
                    error!(
                        "Failed to retry Remote API transcription from repaste action: {}",
                        err
                    );
                    emit_repaste_error(&ah, &err);
                }
                return;
            }

            let hm = Arc::clone(&ah.state::<Arc<HistoryManager>>());

            match hm.get_latest_repastable_entry() {
                Ok(Some(entry)) => {
                    // Determine what text to paste based on action type
                    let text_to_paste = match entry.action_type.as_str() {
                        "ai_replace" => {
                            // For AI Replace, use the AI response if available
                            match entry.ai_response {
                                Some(response) => response,
                                None => {
                                    // AI response never received
                                    emit_repaste_error(&ah, REPASTE_AI_MISSING);
                                    return;
                                }
                            }
                        }
                        _ => {
                            // For regular transcription, prefer post-processed text, fall back to transcription
                            entry
                                .post_processed_text
                                .unwrap_or(entry.transcription_text)
                        }
                    };

                    if text_to_paste.trim().is_empty() {
                        emit_repaste_error(&ah, REPASTE_NO_TEXT);
                        return;
                    }

                    // Give the foreground app a moment to observe released
                    // modifiers before we synthesize the paste shortcut.
                    tokio::time::sleep(Duration::from_millis(REPASTE_LAST_PRE_PASTE_DELAY_MS))
                        .await;

                    let ah_clone = ah.clone();
                    // Repaste only inserts the text, without the profile's key presses.
                    let output = crate::settings::ResolvedOutputSettings::resolve(
                        &get_settings(&ah), None,
                    ).without_key_actions();
                    crate::output_dispatch::run(move || {
                        let result = utils::paste_with_output_settings(text_to_paste, ah_clone.clone(), &output, || true);
                        report_dictation_paste_result(&ah_clone, result, true, false);
                    })
                    .ok();
                }
                Ok(None) => {
                    emit_repaste_error(&ah, REPASTE_NO_HISTORY);
                }
                Err(e) => {
                    error!("Failed to get latest history entry: {}", e);
                    emit_repaste_error(&ah, REPASTE_HISTORY_FAILED);
                }
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Repaste is instant, nothing to do on stop
    }

    fn is_instant(&self) -> bool {
        true
    }

    fn instant_fire_on_release(&self) -> bool {
        true
    }
}

impl ShortcutAction for ReadClipboardAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        let activation_started_at = Instant::now();
        let source_label = crate::active_app::get_frontmost_app_name();
        let queue_epoch = crate::commands::tts::listen_queue_request_epoch(app);
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let text = app_handle.clipboard().read_text().unwrap_or_default();
            if text.trim().is_empty() {
                let message = "The clipboard does not contain readable text.".to_string();
                log::warn!("{message}");
                crate::commands::tts::report_tts_input_error(&app_handle, message);
                return;
            }

            if let Err(error) = crate::commands::tts::start_or_enqueue_tts_text_at(
                app_handle.clone(),
                text,
                source_label,
                activation_started_at,
                queue_epoch,
            )
            .await
            {
                log::error!("Failed to read clipboard with Text-to-Speech: {error}");
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}

    fn is_instant(&self) -> bool {
        true
    }
}

impl ShortcutAction for ReadSelectionTtsAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        let activation_started_at = Instant::now();
        let source_label = crate::active_app::get_frontmost_app_name();
        let queue_epoch = crate::commands::tts::listen_queue_request_epoch(app);
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let selected_text = match crate::clipboard::capture_selection_text_copy(&app_handle) {
                Ok(text) if !text.trim().is_empty() => text,
                Ok(_) => {
                    let message = "No readable text is selected.".to_string();
                    log::warn!("{message}");
                    crate::commands::tts::report_tts_input_error(&app_handle, message);
                    return;
                }
                Err(error) => {
                    log::error!("Failed to copy selected text for Text-to-Speech: {error}");
                    crate::commands::tts::report_tts_input_error(&app_handle, error);
                    return;
                }
            };

            if let Err(error) = crate::commands::tts::start_or_enqueue_tts_text_at(
                app_handle.clone(),
                selected_text,
                source_label,
                activation_started_at,
                queue_epoch,
            )
            .await
            {
                log::error!("Failed to read selected text with Text-to-Speech: {error}");
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}

    fn is_instant(&self) -> bool {
        true
    }

    fn instant_fire_on_release(&self) -> bool {
        true
    }
}

impl ShortcutAction for ReadSelectionDirectTtsAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        let activation_started_at = Instant::now();
        let source_label = crate::active_app::get_frontmost_app_name();
        let queue_epoch = crate::commands::tts::listen_queue_request_epoch(app);
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let selected_text = match crate::selection::read_selected_text_without_copying() {
                Ok(text) if !text.trim().is_empty() => text,
                Ok(_) => {
                    let message =
                        "No readable text is exposed as selected by the focused application."
                            .to_string();
                    log::warn!("{message}");
                    crate::commands::tts::report_tts_input_error(&app_handle, message);
                    return;
                }
                Err(error) => {
                    log::error!(
                        "Failed to read selected text without copying for Text-to-Speech: {error}"
                    );
                    crate::commands::tts::report_tts_input_error(&app_handle, error);
                    return;
                }
            };

            if let Err(error) = crate::commands::tts::start_or_enqueue_tts_text_at(
                app_handle.clone(),
                selected_text,
                source_label,
                activation_started_at,
                queue_epoch,
            )
            .await
            {
                log::error!("Failed to read selected text with Text-to-Speech: {error}");
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}

    fn is_instant(&self) -> bool {
        true
    }

    fn instant_fire_on_release(&self) -> bool {
        true
    }
}

impl ShortcutAction for SendSelectedTextAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let Some(preset_id) = binding_id
            .strip_prefix(crate::settings::SEND_SELECTED_TEXT_BINDING_PREFIX)
            .filter(|preset_id| !preset_id.is_empty())
        else {
            warn!("Invalid Send Selected Text binding ID: {binding_id}");
            return;
        };
        let app = app.clone();
        let preset_id = preset_id.to_string();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = crate::send_selected_text::run_preset(app, preset_id, None).await {
                warn!("Send Selected Text shortcut failed: {error}");
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}

    fn is_instant(&self) -> bool {
        true
    }

    fn instant_fire_on_release(&self) -> bool {
        true
    }
}

impl ShortcutAction for TtsPlayHistoryFallbackAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        if let Err(error) = crate::commands::tts::play_pause_or_replay_latest_history(app) {
            log::warn!("TTS Play history fallback was unavailable: {error}");
            crate::commands::tts::report_tts_error(app, error);
        }
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}

    fn is_instant(&self) -> bool {
        true
    }
}

// ============================================================================
// Cycle Transcription Profile Action
// ============================================================================

impl ShortcutAction for CycleProfileAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        debug!("CycleProfileAction::start called");

        // Prevent profile switching during active recording or processing
        // to avoid overlay conflicts and user confusion
        {
            let state = app.state::<ManagedSessionState>();
            let state_guard =
                session_manager::lock_session_state(&state, "CycleProfileAction::start");

            if !matches!(*state_guard, session_manager::SessionState::Idle) {
                debug!("CycleProfileAction: System busy (recording or processing), ignoring");
                return;
            }
        }

        // Call the cycle function directly (it handles overlay and events)
        match crate::shortcut::cycle_to_next_profile(app.clone()) {
            Ok(next_id) => {
                debug!("Cycled to profile: {}", next_id);
            }
            Err(e) => {
                warn!("Failed to cycle profile: {}", e);
            }
        }
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Cycling is instant, nothing to do on stop
    }

    fn is_instant(&self) -> bool {
        true
    }
}

impl ShortcutAction for PreviewDeleteLastWordShortcutAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        if crate::webview_mode::webviews_disabled() {
            warn!("Preview editing shortcuts are unavailable in no-WebView mode");
            return;
        }

        let ah = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = preview_delete_last_word_action(ah).await {
                warn!("Preview delete-last-word shortcut failed: {}", err);
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Instant action: nothing to do on key release.
    }

    fn is_instant(&self) -> bool {
        true
    }
}

#[cfg(target_os = "windows")]
impl ShortcutAction for SpawnVoiceButtonAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        let ah = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) =
                crate::commands::voice_activation_button::spawn_voice_activation_button_window(ah)
                    .await
            {
                warn!("Failed to spawn voice activation button window: {}", e);
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Instant action: nothing to do on key release.
    }

    fn is_instant(&self) -> bool {
        true
    }
}

// ============================================================================
// Voice Command Action (Windows only)
// ============================================================================

#[cfg(target_os = "windows")]
struct VoiceCommandAction;

#[derive(Clone)]
struct RemoteRecordingRetryRequest {
    retry_id: u64,
    samples: Vec<f32>,
    binding_id: String,
    captured_profile_id: Option<String>,
    recording_settings: Arc<AppSettings>,
    current_app: String,
    pre_saved_file_name: Option<String>,
    failed_history_entry_id: i64,
}

#[derive(Clone)]
enum RemoteRecordingRetryState {
    Ready(RemoteRecordingRetryRequest),
    InFlight(u64),
}

static LAST_REMOTE_RECORDING_RETRY: Lazy<Mutex<Option<RemoteRecordingRetryState>>> =
    Lazy::new(|| Mutex::new(None));

use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
static RETRY_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteSttRetryActionEvent {
    command: &'static str,
    label: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteSttErrorEvent {
    message: String,
    retry_action: Option<RemoteSttRetryActionEvent>,
}

/// Event payload for showing the command confirmation overlay
#[derive(Clone, serde::Serialize, specta::Type)]
pub struct CommandConfirmPayload {
    /// The PowerShell script/command to execute
    pub command: String,
    /// What the user said (for context)
    pub spoken_text: String,
    /// Whether this came from LLM (true) or predefined match (false)
    pub from_llm: bool,
    // ==================== Execution Options ====================
    /// Silent execution (hidden window, non-interactive)
    pub silent: bool,
    /// Skip profile loading (-NoProfile flag)
    pub no_profile: bool,
    /// Use PowerShell 7 (pwsh) instead of Windows PowerShell 5.1
    pub use_pwsh: bool,
    /// Execution policy (None = system default)
    pub execution_policy: Option<String>,
    /// Working directory (None = current directory)
    pub working_directory: Option<String>,
    // ==================== Auto-run Options ====================
    /// Whether to auto-run after countdown (only for predefined commands)
    pub auto_run: bool,
    /// Countdown seconds before auto-run
    pub auto_run_seconds: u32,
}

/// Configuration for the hybrid fuzzy matching algorithm
#[derive(Debug, Clone)]
pub struct FuzzyMatchConfig {
    /// Whether to use Levenshtein distance for character-level matching
    pub use_levenshtein: bool,
    /// Per-word Levenshtein threshold (0.0-1.0, lower = more tolerant of typos)
    pub levenshtein_threshold: f64,
    /// Whether to use phonetic (Soundex) matching
    pub use_phonetic: bool,
    /// Phonetic match boost multiplier (0.0-1.0)
    pub phonetic_boost: f64,
    /// Word similarity threshold - minimum score for a word pair to be considered matching
    pub word_similarity_threshold: f64,
    /// Minimum share of the trigger phrase's words that must be spoken (0.0 = any fragment)
    pub min_phrase_completeness: f64,
}

impl Default for FuzzyMatchConfig {
    fn default() -> Self {
        Self {
            use_levenshtein: true,
            levenshtein_threshold: 0.3,
            use_phonetic: true,
            phonetic_boost: 0.5,
            word_similarity_threshold: 0.7,
            min_phrase_completeness: 0.75,
        }
    }
}

impl FuzzyMatchConfig {
    /// Create config from AppSettings
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            use_levenshtein: settings.voice_command_use_levenshtein,
            levenshtein_threshold: settings.voice_command_levenshtein_threshold,
            use_phonetic: settings.voice_command_use_phonetic,
            phonetic_boost: settings.voice_command_phonetic_boost,
            word_similarity_threshold: settings.voice_command_word_similarity_threshold,
            min_phrase_completeness: settings.voice_command_min_phrase_completeness,
        }
    }
}

fn supports_voice_command_soundex(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|character| character.is_ascii_alphabetic())
}

/// Computes word-level similarity using hybrid algorithm:
/// - Levenshtein distance for typo tolerance
/// - Soundex phonetic matching for pronunciation similarity
/// Returns a value between 0.0 and 1.0.
fn compute_word_similarity(word_a: &str, word_b: &str, config: &FuzzyMatchConfig) -> f64 {
    // Exact match
    if word_a == word_b {
        return 1.0;
    }

    let mut score: f64 = 0.0;

    // Levenshtein (character-level edit distance)
    if config.use_levenshtein {
        let lev_score = normalized_levenshtein(word_a, word_b);
        // Only accept if above threshold (1.0 - threshold gives minimum required similarity)
        if lev_score >= (1.0 - config.levenshtein_threshold) {
            score = score.max(lev_score);
        }
    }

    // This Soundex implementation is designed for English words. Restricting
    // it to ASCII letters prevents unsupported scripts from collapsing to the
    // same first-letter code while leaving exact and edit-distance matching intact.
    if config.use_phonetic
        && supports_voice_command_soundex(word_a)
        && supports_voice_command_soundex(word_b)
        && soundex(word_a, word_b)
    {
        // Phonetic match - boost the score
        let phonetic_score = config.word_similarity_threshold
            + config.phonetic_boost * (1.0 - config.word_similarity_threshold);
        score = score.max(phonetic_score.min(1.0));
    }

    score
}

/// Computes a similarity score between two strings using a hybrid word-matching approach.
/// For each word in the transcription, finds the best matching word in the trigger phrase.
/// Returns a value between 0.0 and 1.0.
fn compute_similarity(a: &str, b: &str, config: &FuzzyMatchConfig) -> f64 {
    let a_lower = a.to_lowercase();
    let b_lower = b.to_lowercase();

    // Exact match
    if a_lower == b_lower {
        return 1.0;
    }

    let a_words: Vec<&str> = a_lower.split_whitespace().collect();
    let b_words: Vec<&str> = b_lower.split_whitespace().collect();

    if a_words.is_empty() || b_words.is_empty() {
        return 0.0;
    }

    // For each word in 'a', find the best matching word in 'b'
    let mut total_score: f64 = 0.0;
    let mut matched_count = 0;

    for a_word in &a_words {
        let mut best_match_score: f64 = 0.0;

        for b_word in &b_words {
            let word_score = compute_word_similarity(a_word, b_word, config);
            if word_score >= config.word_similarity_threshold {
                best_match_score = best_match_score.max(word_score);
            }
        }

        if best_match_score >= config.word_similarity_threshold {
            total_score += best_match_score;
            matched_count += 1;
        }
    }

    // Score is based on:
    // 1. How many words from 'a' matched something in 'b' (coverage)
    // 2. How well they matched (quality)
    // 3. Length ratio to penalize very different lengths
    let coverage = matched_count as f64 / a_words.len() as f64;
    let quality = if matched_count > 0 {
        total_score / matched_count as f64
    } else {
        0.0
    };

    // Length penalty - favor similar length phrases
    let len_ratio =
        (a_words.len().min(b_words.len()) as f64) / (a_words.len().max(b_words.len()) as f64);

    // Final score combines coverage, quality, and length similarity
    // Coverage is most important (70%), quality matters (20%), length is a tiebreaker (10%)
    coverage * 0.7 + quality * coverage * 0.2 + len_ratio * 0.1
}

/// Share of the trigger phrase's words that were spoken (0.0-1.0).
/// Each spoken word counts for at most one trigger word, so repeating a word
/// does not stand in for the missing ones.
fn compute_phrase_completeness(
    transcription: &str,
    trigger_phrase: &str,
    config: &FuzzyMatchConfig,
) -> f64 {
    // Finds a spoken word for the trigger word, moving earlier pairs if needed.
    fn assign(
        trigger_index: usize,
        candidates: &[Vec<usize>],
        visited: &mut [bool],
        assigned_trigger: &mut [Option<usize>],
    ) -> bool {
        for &spoken_index in &candidates[trigger_index] {
            if visited[spoken_index] {
                continue;
            }
            visited[spoken_index] = true;
            let is_available = match assigned_trigger[spoken_index] {
                None => true,
                Some(other) => assign(other, candidates, visited, assigned_trigger),
            };
            if is_available {
                assigned_trigger[spoken_index] = Some(trigger_index);
                return true;
            }
        }
        false
    }

    let spoken = transcription.to_lowercase();
    let trigger = trigger_phrase.to_lowercase();
    if spoken == trigger {
        return 1.0;
    }

    let spoken_words: Vec<&str> = spoken.split_whitespace().collect();
    // Standalone punctuation ("lock - computer") is never spoken.
    let trigger_words: Vec<&str> = trigger
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .collect();
    if trigger_words.is_empty() {
        return 1.0;
    }

    let candidates: Vec<Vec<usize>> = trigger_words
        .iter()
        .map(|trigger_word| {
            (0..spoken_words.len())
                .filter(|&index| {
                    compute_word_similarity(spoken_words[index], trigger_word, config)
                        >= config.word_similarity_threshold
                })
                .collect()
        })
        .collect();

    let mut assigned_trigger = vec![None; spoken_words.len()];
    let matched_count = (0..trigger_words.len())
        .filter(|&index| {
            let mut visited = vec![false; spoken_words.len()];
            assign(index, &candidates, &mut visited, &mut assigned_trigger)
        })
        .count();

    matched_count as f64 / trigger_words.len() as f64
}

/// Format ExecutionPolicy for frontend display.
fn format_execution_policy(policy: crate::settings::ExecutionPolicy) -> Option<String> {
    use crate::settings::ExecutionPolicy;
    match policy {
        ExecutionPolicy::Default => None,
        ExecutionPolicy::Bypass => Some("bypass".to_string()),
        ExecutionPolicy::Unrestricted => Some("unrestricted".to_string()),
        ExecutionPolicy::RemoteSigned => Some("remote_signed".to_string()),
    }
}

/// Finds the best matching predefined command for the given transcription.
/// Returns (command, similarity_score) if a match above threshold is found.
/// A fragment that fits several different trigger phrases equally well matches none.
pub fn find_matching_command(
    transcription: &str,
    commands: &[crate::settings::VoiceCommand],
    default_threshold: f64,
    config: &FuzzyMatchConfig,
) -> Option<(crate::settings::VoiceCommand, f64)> {
    let mut best_match: Option<(&crate::settings::VoiceCommand, f64, f64)> = None;
    let mut is_ambiguous = false;

    for cmd in commands.iter().filter(|c| c.enabled) {
        let threshold = if cmd.similarity_threshold > 0.0 {
            cmd.similarity_threshold
        } else {
            default_threshold
        };

        let score = compute_similarity(transcription, &cmd.trigger_phrase, config);

        if score < threshold {
            continue;
        }

        let completeness = compute_phrase_completeness(transcription, &cmd.trigger_phrase, config);
        if completeness < config.min_phrase_completeness {
            continue;
        }

        match best_match {
            Some((best_cmd, best_score, best_completeness))
                if (score, completeness) <= (best_score, best_completeness) =>
            {
                // Complete phrases keep the list order on a tie.
                if (score, completeness) == (best_score, best_completeness)
                    && completeness < 1.0
                    && cmd.trigger_phrase.to_lowercase() != best_cmd.trigger_phrase.to_lowercase()
                {
                    is_ambiguous = true;
                }
            }
            _ => {
                best_match = Some((cmd, score, completeness));
                is_ambiguous = false;
            }
        }
    }

    if is_ambiguous {
        debug!("Voice command fragment fits several commands equally well, ignoring it");
        return None;
    }

    best_match.map(|(cmd, score, _)| (cmd.clone(), score))
}

#[cfg(test)]
mod voice_command_matching_regression_tests {
    use super::*;

    fn command(trigger_phrase: &str) -> crate::settings::VoiceCommand {
        crate::settings::VoiceCommand {
            id: "test-command".to_string(),
            name: "Test command".to_string(),
            trigger_phrase: trigger_phrase.to_string(),
            script: "Write-Output test".to_string(),
            similarity_threshold: 0.0,
            enabled: true,
            silent: true,
            no_profile: false,
            use_pwsh: false,
            execution_policy: None,
            working_directory: None,
        }
    }

    #[test]
    fn cyrillic_words_with_same_first_letter_do_not_get_a_soundex_match() {
        let commands = vec![command("почта")];

        assert!(find_matching_command("погода", &commands, 0.75, &FuzzyMatchConfig::default())
            .is_none());
    }

    #[test]
    fn cyrillic_exact_and_levenshtein_matches_are_preserved() {
        let commands = vec![command("почта")];
        let config = FuzzyMatchConfig::default();

        assert_eq!(
            find_matching_command("ПОЧТА", &commands, 0.75, &config)
                .unwrap()
                .1,
            1.0
        );
        assert!(find_matching_command("почту", &commands, 0.75, &config).is_some());
    }

    #[test]
    fn ascii_soundex_match_is_preserved() {
        let commands = vec![command("robert")];

        assert!(find_matching_command("rupert", &commands, 0.75, &FuzzyMatchConfig::default())
            .is_some());
    }

    #[test]
    fn digits_and_mixed_alphabets_do_not_receive_a_phonetic_boost() {
        let config = FuzzyMatchConfig {
            use_levenshtein: false,
            ..FuzzyMatchConfig::default()
        };

        assert_eq!(compute_word_similarity("r2d2", "road", &config), 0.0);
        assert_eq!(
            compute_word_similarity("mailпочта", "maleпогода", &config),
            0.0
        );
    }

    #[test]
    fn disabling_phonetics_disables_ascii_soundex_matches() {
        let commands = vec![command("robert")];
        let config = FuzzyMatchConfig {
            use_phonetic: false,
            ..FuzzyMatchConfig::default()
        };

        assert!(find_matching_command("rupert", &commands, 0.75, &config).is_none());
    }

    fn matched_trigger(
        transcription: &str,
        triggers: &[&str],
        min_phrase_completeness: f64,
    ) -> Option<String> {
        let commands: Vec<_> = triggers.iter().map(|trigger| command(trigger)).collect();
        let config = FuzzyMatchConfig {
            min_phrase_completeness,
            ..FuzzyMatchConfig::default()
        };
        find_matching_command(transcription, &commands, 0.75, &config)
            .map(|(matched, _)| matched.trigger_phrase)
    }

    #[test]
    fn default_completeness_rejects_fragments_and_repeated_words() {
        for spoken in ["open", "browser", "open open"] {
            assert_eq!(matched_trigger(spoken, &["open browser"], 0.75), None);
        }
        for spoken in ["open browser", "Open browser.", "open browsr"] {
            assert!(matched_trigger(spoken, &["open browser"], 0.75).is_some());
        }
    }

    #[test]
    fn default_completeness_keeps_extra_words_and_ignores_trigger_punctuation() {
        assert!(matched_trigger("open my work mail now", &["open my work mail"], 0.75).is_some());
        assert!(matched_trigger("lock computer", &["lock - computer"], 0.75).is_some());
    }

    #[test]
    fn completeness_finds_the_best_word_assignment() {
        let config = FuzzyMatchConfig {
            use_phonetic: false,
            ..FuzzyMatchConfig::default()
        };

        // "light" fits both trigger words, so "lights" must move to "lightsxy".
        assert_eq!(
            compute_phrase_completeness("light lightsxy", "lights light", &config),
            1.0
        );
    }

    #[test]
    fn fragments_match_when_allowed_unless_commands_tie() {
        assert!(matched_trigger("open", &["open browser"], 0.0).is_some());
        assert_eq!(
            matched_trigger("open", &["open browser", "open mail"], 0.0),
            None
        );
        assert_eq!(
            matched_trigger("open mail", &["open browser", "open mail"], 0.0),
            Some("open mail".to_string())
        );
        // Duplicate triggers keep using the first entry.
        assert!(matched_trigger("open", &["open mail", "Open mail"], 0.0).is_some());
    }
}

#[cfg(target_os = "windows")]
fn resolve_voice_command_llm_request_settings(
    settings: &AppSettings,
) -> Result<(
    crate::settings::PostProcessProvider,
    crate::settings::LlmConfig,
), String> {
    let llm_config = settings.resolve_llm_config(LlmFeature::VoiceCommand, |provider| {
        Some(crate::settings::LlmConfig {
            provider_id: provider.id.clone(), api_key: String::new(),
            model: settings.voice_command_model(&provider.id), base_url: provider.base_url.clone(),
        })
    }).ok_or_else(|| "No LLM provider configured for Voice Commands".to_string())?;
    let provider = settings
        .post_process_provider(&llm_config.provider_id)
        .cloned()
        .ok_or_else(|| "No LLM provider configured for Voice Commands".to_string())?;

    Ok((provider, llm_config))
}

#[cfg(all(test, target_os = "windows"))]
mod voice_command_llm_settings_regression_tests {
    use super::*;

    #[test]
    fn execution_settings_match_the_shared_voice_command_resolver() {
        let mut settings = crate::settings::get_default_settings();
        let provider_id = settings.post_process_providers[0].id.clone();
        settings.post_process_provider_id = provider_id.clone();
        settings.voice_command_provider_id = None;
        settings
            .post_process_models
            .insert(provider_id.clone(), "inherited-model".to_string());
        settings
            .voice_command_models
            .insert(provider_id, "hidden-separate-model".to_string());

        let shared = settings.resolve_llm_config(LlmFeature::VoiceCommand, |p| Some(crate::settings::LlmConfig {
            provider_id: p.id.clone(), api_key: String::new(), model: settings.voice_command_model(&p.id),
            base_url: p.base_url.clone(),
        })).unwrap();
        let (provider, execution) = resolve_voice_command_llm_request_settings(&settings).unwrap();

        assert_eq!(provider.id, shared.provider_id);
        assert_eq!(execution.provider_id, shared.provider_id);
        assert_eq!(execution.model, shared.model);
        assert_eq!(execution.api_key, shared.api_key);
        assert_eq!(execution.base_url, shared.base_url);
        assert_eq!(execution.model, "inherited-model");
    }
}

/// Generates a PowerShell command using LLM based on user's spoken request
#[cfg(target_os = "windows")]
async fn generate_command_with_llm_with_settings(
    app: &AppHandle,
    settings: &AppSettings,
    spoken_text: &str,
    current_app: &str,
    recording: Option<u64>,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<String, String> {
    // The dispatcher resolves the feature key only after route selection.
    let (provider, llm_config) = resolve_voice_command_llm_request_settings(settings)?;
    let model = llm_config.model;

    if model.trim().is_empty() {
        return Err(format!(
            "No model configured for provider '{}'",
            provider.label
        ));
    }

    let template_context = build_llm_template_context(
        app,
        settings,
        None,
        current_app,
        spoken_text,
        spoken_text,
        "",
    );
    let system_prompt =
        apply_llm_template_vars(&settings.voice_command_system_prompt, &template_context);
    let user_prompt = spoken_text.to_string();

    // Build reasoning config from settings
    let reasoning_config = crate::llm_client::ReasoningConfig::from_user_toggle(
        settings.voice_command_reasoning_enabled,
        settings.voice_command_reasoning_budget,
    );

    let request = CompletionRequest {
        provider, model, system: Some(system_prompt), user: user_prompt, reasoning: reasoning_config,
        feature: LlmFeature::VoiceCommand, recording, profile: Some(settings.active_profile_id.clone()),
        stream: false, cancel,
    };
    match llm_dispatch::complete(app, settings, request, &mut llm_dispatch::Collect).await {
        Ok(answer) if answer.truncated => Err("The LLM response was truncated. The command may be incomplete.".to_string()),
        Ok(llm_dispatch::Answer { content: Some(content), .. }) => {
            let trimmed = content.trim();
            if trimmed == "UNSAFE_REQUEST" {
                Err("Request was deemed unsafe by the LLM".to_string())
            } else {
                Ok(trimmed.to_string())
            }
        }
        Ok(_) => Err("LLM returned empty response".to_string()),
        Err(e) => Err(format!("LLM request failed: {}", e)),
    }
}

#[cfg(target_os = "windows")]
pub async fn generate_command_with_llm(
    app: &AppHandle,
    spoken_text: &str,
) -> Result<String, String> {
    let settings = get_settings(app);
    let current_app = if settings.voice_command_system_prompt.contains("${current_app}")
        || (settings.llm_context_prev_transcript_enabled
            && settings
                .voice_command_system_prompt
                .contains("${short_prev_transcript}"))
    {
        crate::active_app::get_frontmost_app_name().unwrap_or_default()
    } else {
        String::new()
    };
    generate_command_with_llm_with_settings(app, &settings, spoken_text, &current_app, None, llm_dispatch::admit(app)).await
}

fn emit_voice_command_error(app: &AppHandle, message: impl Into<String>) {
    emit_voice_command_error_localized(app, None, None, message);
}

fn emit_voice_command_error_localized(
    app: &AppHandle,
    key: Option<&'static str>,
    value: Option<String>,
    message: impl Into<String>,
) {
    let message = message.into();
    warn!("Voice Command error: {}", message);
    let _ = app.emit(
        "voice-command-error",
        LocalizedErrorPayload {
            key,
            value,
            message,
        },
    );
}

#[cfg(target_os = "windows")]
impl ShortcutAction for VoiceCommandAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        if let Err(error) = crate::webview_mode::ensure_webviews_enabled("Voice Commands") {
            emit_voice_command_error(app, error);
            reset_toggle_state(app, binding_id);
            return;
        }

        let start_time = Instant::now();
        debug!(
            "VoiceCommandAction::start called for binding: {}",
            binding_id
        );

        let settings = get_settings(app);
        let use_soniox_live = should_use_live_streaming(&settings);

        if !start_recording_with_feedback(app, binding_id) {
            reset_toggle_state(app, binding_id);
            return;
        }

        if use_soniox_live {
            if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
                crate::utils::cancel_current_operation(app);
                let _ = app.emit("remote-stt-error", err.clone());
                crate::plus_overlay_state::handle_transcription_error(app, &err);
                return;
            }
        }

        debug!(
            "VoiceCommandAction::start completed in {:?}",
            start_time.elapsed()
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let stop_context = match prepare_stop_recording(app, binding_id) {
            Some(context) => context,
            None => return,
        };
        let recording_operation_id = stop_context.operation_id;
        let current_app = stop_context.current_app;
        let recording_settings = stop_context.recording_settings;

        let ah = app.clone();
        let binding_id = binding_id.to_string();

        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                recording_operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            let (transcription, _) = match get_transcription_or_cleanup(
                &ah,
                &binding_id,
                recording_operation_id,
                None,
                recording_settings.clone(),
            )
            .await
            {
                Some(res) => res,
                None => {
                    finish_guard.finish();
                    return;
                }
            };

            if !finish_guard.is_current() {
                finish_guard.finish();
                return;
            }

            if transcription.trim().is_empty() {
                emit_voice_command_error_localized(
                    &ah,
                    Some("errors.voiceCommand.noCommand"),
                    None,
                    "No command detected",
                );
                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }

            let fuzzy_config = FuzzyMatchConfig::from_settings(&recording_settings);

            // Step 1: Try to match against predefined commands
            if let Some((matched_cmd, score)) = find_matching_command(
                &transcription,
                &recording_settings.voice_commands,
                recording_settings.voice_command_default_threshold,
                &fuzzy_config,
            ) {
                debug!(
                    "Voice command matched predefined command '{}' (score: {:.2})",
                    matched_cmd.name, score
                );

                // Resolve execution options for this command
                let resolved = matched_cmd
                    .resolve_execution_options(&recording_settings.voice_command_defaults);

                // Show confirmation overlay
                crate::overlay::show_command_confirm_overlay(
                    &ah,
                    CommandConfirmPayload {
                        command: matched_cmd.script.clone(),
                        spoken_text: transcription.clone(),
                        from_llm: false,
                        silent: resolved.silent,
                        no_profile: resolved.no_profile,
                        use_pwsh: resolved.use_pwsh,
                        execution_policy: format_execution_policy(resolved.execution_policy),
                        working_directory: resolved.working_directory,
                        auto_run: recording_settings.voice_command_auto_run,
                        auto_run_seconds: recording_settings.voice_command_auto_run_seconds,
                    },
                );

                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }

            // Step 2: No predefined match - try LLM fallback if enabled
            if recording_settings.voice_command_llm_fallback {
                debug!(
                    "No predefined match, using LLM fallback (text_chars={})",
                    transcription.chars().count()
                );

                show_thinking_overlay(&ah);

                let tracker = ah.state::<Arc<LlmOperationTracker>>();
                let id = tracker.start_operation();
                let generated_command = generate_command_with_llm_with_settings(
                    &ah,
                    &recording_settings,
                    &transcription,
                    &current_app,
                    Some(recording_operation_id), tracker.token_for(id),
                )
                .await;
                if tracker.is_cancelled(id) || !finish_guard.is_current() {
                    finish_guard.finish();
                    return;
                }
                match generated_command {
                    Ok(suggested_command) => {
                        debug!(
                            "LLM suggested a command (script_chars={})",
                            suggested_command.chars().count()
                        );

                        // LLM fallback uses global defaults
                        let resolved = recording_settings
                            .voice_command_defaults
                            .to_resolved_options();

                        // Show confirmation overlay
                        crate::overlay::show_command_confirm_overlay(
                            &ah,
                            CommandConfirmPayload {
                                command: suggested_command,
                                spoken_text: transcription,
                                from_llm: true,
                                silent: resolved.silent,
                                no_profile: resolved.no_profile,
                                use_pwsh: resolved.use_pwsh,
                                execution_policy: format_execution_policy(
                                    resolved.execution_policy,
                                ),
                                working_directory: resolved.working_directory,
                                auto_run: false, // Never auto-run LLM-generated commands
                                auto_run_seconds: 0,
                            },
                        );
                    }
                    Err(e) => {
                        let message = format!("Failed to generate command: {}", e);
                        emit_voice_command_error_localized(
                            &ah,
                            Some("errors.voiceCommand.generateFailed"),
                            Some(e.to_string()),
                            message,
                        );
                    }
                }
            } else {
                let message = format!("No matching command found for: '{}'", transcription);
                emit_voice_command_error_localized(
                    &ah,
                    Some("errors.voiceCommand.noMatchingCommand"),
                    Some(transcription),
                    message,
                );
            }

            utils::hide_recording_overlay(&ah);
            change_tray_icon(&ah, TrayIconState::Idle);
            finish_guard.finish();
        });
    }
}

pub fn cancel_preview_llm_processing_if_active(app: &AppHandle) -> bool {
    let state = crate::managers::preview_output_mode::get_state_payload();
    if !state.active || !state.processing_llm {
        return false;
    }

    let llm_tracker = app.state::<Arc<LlmOperationTracker>>();
    llm_tracker.cancel();
    crate::managers::preview_output_mode::set_error(app, None);
    true
}

#[tauri::command]
#[specta::specta]
pub fn preview_close_action(app: AppHandle) -> Result<(), String> {
    if crate::managers::preview_output_mode::is_active() {
        let state = crate::managers::preview_output_mode::get_state_payload();
        let unrelated_session = state.binding_id.as_deref()
            .is_some_and(|id| retained_preview_busy(id, session_manager::is_idle(&app)));
        if (state.processing_llm && !unrelated_session)
            || state
                .binding_id
                .as_deref()
                .map(|binding_id| {
                    session_manager::has_current_operation_for_binding(&app, binding_id)
                })
                .unwrap_or(false)
        {
            utils::cancel_current_operation(&app);
        }

        close_preview_output_mode_workflow(&app, true);
        return Ok(());
    }

    crate::overlay::hide_live_preview_window(&app);
    Ok(())
}

static LAST_PREVIEW_CLEAR: Lazy<Mutex<Instant>> =
    Lazy::new(|| Mutex::new(Instant::now() - Duration::from_secs(10)));

#[tauri::command]
#[specta::specta]
pub fn preview_clear_action(app: AppHandle) -> Result<(), String> {
    if let Some(id) = crate::managers::preview_output_mode::get_state_payload().binding_id {
        check_retained_preview_idle(&app, &id)?;
    }
    {
        if let Ok(mut last_clear) = LAST_PREVIEW_CLEAR.lock() {
            if last_clear.elapsed() < Duration::from_millis(500) {
                return Ok(());
            }
            *last_clear = Instant::now();
        }
    }

    discard_unflushed_local_preview(&app);
    // A native stream keeps running after Clear and keeps returning its whole text.
    let native_session_text = app.state::<Arc<TranscriptionManager>>()
        .stream_session_text()
        .map(|committed| committed + &current_preview_interim_text());
    let reset_preview = || {
        crate::overlay::reset_live_preview(&app);
        if crate::managers::preview_output_mode::is_active() {
            crate::managers::preview_output_mode::set_recording_prefix_text(&app, String::new());
            if let Some(seen) = &native_session_text {
                crate::managers::preview_output_mode::edit_live_session(&app, "", seen.clone());
            }
            crate::managers::preview_output_mode::set_error(&app, None);
        }
    };
    let elevenlabs = app.state::<Arc<ElevenLabsRealtimeManager>>();
    let elevenlabs_active = elevenlabs.has_active_session();
    let reson8 = app.state::<Arc<Reson8RealtimeManager>>();
    let reson8_active = reson8.has_active_session();
    if let Err(e) = elevenlabs.restart_session(|| {
        if elevenlabs_active { reset_preview(); }
    }) {
        warn!("Failed to restart ElevenLabs Scribe v3 Live session: {}", e);
    }
    if let Err(e) = reson8.restart_session(|| {
        if !elevenlabs_active && reson8_active { reset_preview(); }
    }) {
        warn!("Failed to restart Reson8 Rumble-2 session: {}", e);
    }
    if let Err(e) = app.state::<Arc<GeminiRealtimeManager>>().restart_session(|| {
        if !elevenlabs_active && !reson8_active { reset_preview(); }
    }) {
        warn!("Failed to restart Gemini 3.5 Transcribe Live session: {}", e);
    }
    if let Err(e) = app.state::<Arc<SonioxRealtimeManager>>().restart_session() {
        warn!("Failed to restart Soniox Realtime Session: {}", e);
    }
    if let Err(e) = app
        .state::<Arc<DeepgramRealtimeManager>>()
        .restart_session()
    {
        warn!("Failed to restart Deepgram Realtime Session: {}", e);
    }
    if let Err(e) = app
        .state::<Arc<OpenAiRealtimeWhisperManager>>()
        .restart_session()
    {
        warn!("Failed to restart OpenAI Realtime Whisper Session: {}", e);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn preview_insert_action(app: AppHandle) -> Result<(), String> {
    let state = crate::managers::preview_output_mode::get_state_payload();
    if !state.active {
        return Err("Output to Preview workflow is not active.".to_string());
    }

    let binding_id = state.binding_id.ok_or_else(|| {
        "No active transcription binding for Output to Preview workflow.".to_string()
    })?;

    check_retained_preview_idle(&app, &binding_id)?;
    if is_recording_for_binding(&app, &binding_id) {
        crate::managers::preview_output_mode::set_recording(&app, false);
        stop_transcribe_binding_from_preview(&app, &binding_id)?;
    }

    if !wait_for_session_idle(&app, Duration::from_secs(20)).await {
        return Err("Timed out while finalizing active recording.".to_string());
    }

    let full_text = current_preview_buffer_text();
    if !paste_preview_buffer_to_target(&app, full_text, None).await? {
        return Err("Preview insertion was interrupted before delivery completed".into());
    }

    close_preview_output_mode_workflow(&app, true);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn preview_llm_process_action(app: AppHandle) -> Result<(), String> {
    let state = crate::managers::preview_output_mode::get_state_payload();
    if !state.active {
        return Err("Output to Preview workflow is not active.".to_string());
    }
    if state.processing_llm {
        return Err("LLM processing is already running.".to_string());
    }

    let binding_id = state.binding_id.ok_or_else(|| {
        "No active transcription binding for Output to Preview workflow.".to_string()
    })?;

    check_retained_preview_idle(&app, &binding_id)?;
    let was_recording = is_recording_for_binding(&app, &binding_id);
    crate::managers::preview_output_mode::set_processing_llm(&app, true);
    crate::managers::preview_output_mode::set_error(&app, None);

    let mut final_result: Result<(), String> = Ok(());
    let mut llm_cancelled = false;

    if was_recording {
        crate::managers::preview_output_mode::set_recording(&app, false);
        if let Err(err) =
            stop_transcribe_binding_from_preview_as(&app, &binding_id, PREVIEW_LLM_STOP_SHORTCUT)
        {
            final_result = Err(err);
        }
    }

    if final_result.is_ok() && !wait_for_session_idle(&app, Duration::from_secs(20)).await {
        final_result = Err("Timed out while preparing text for LLM processing.".to_string());
    }

    let original_text = current_preview_final_text();
    if final_result.is_ok() && original_text.trim().is_empty() {
        final_result = Err("Preview text is empty.".to_string());
    }

    if final_result.is_ok() {
        let settings = get_settings(&app);
        let (profile_id, active_app_context) =
            crate::managers::preview_output_mode::current_profile_and_active_app_context();
        let profile = profile_id
            .as_ref()
            .and_then(|profile_id| settings.transcription_profile(profile_id));
        let current_app = current_app_for_post_process_prompt(
            &settings,
            profile.map(|profile| profile.id.as_str()),
            active_app_context.as_ref(),
            false,
        );
        let template_context = build_llm_template_context(
            &app,
            &settings,
            profile,
            &current_app,
            &original_text,
            "",
            "",
        );

        final_result = match maybe_post_process_transcription(
            &app,
            &settings,
            profile,
            &template_context,
            true,
            None,
            None,
            "postprocess",
        )
        .await
        {
            PostProcessTranscriptionOutcome::Processed { text, .. } => {
                // A dictation started meanwhile may have taken over the Preview.
                if crate::managers::preview_output_mode::is_active_for_binding(&binding_id) {
                    replace_preview_text_for_output_mode(&app, &text);
                }
                Ok(())
            }
            PostProcessTranscriptionOutcome::Skipped
            | PostProcessTranscriptionOutcome::Failed { .. } => Err(
                "LLM processing could not run. Check provider, model, and prompt settings."
                    .to_string(),
            ),
            PostProcessTranscriptionOutcome::Cancelled => {
                llm_cancelled = true;
                Ok(())
            }
        };
    }

    let should_resume_recording =
        was_recording && crate::managers::preview_output_mode::is_active_for_binding(&binding_id);
    let mut resumed_recording = false;

    if should_resume_recording {
        match start_transcribe_binding_from_preview(&app, &binding_id) {
            Ok(use_push_to_talk) => {
                resumed_recording = true;
                if !use_push_to_talk {
                    let toggle_state_manager = app.state::<ManagedToggleState>();
                    let mut states = match toggle_state_manager.lock() {
                        Ok(states) => states,
                        Err(poisoned) => {
                            warn!(
                                "Toggle state lock poisoned while resuming preview binding '{}'; recovering",
                                binding_id
                            );
                            poisoned.into_inner()
                        }
                    };
                    states.active_toggles.insert(binding_id.clone(), true);
                }
            }
            Err(start_err) => {
                final_result = match final_result {
                    Ok(()) => Err(start_err),
                    Err(previous_error) => {
                        Err(format!("{}; resume failed: {}", previous_error, start_err))
                    }
                };
            }
        }
    }

    if !resumed_recording && !retained_preview_busy(&binding_id, session_manager::is_idle(&app)) {
        utils::hide_recording_overlay(&app);
    }

    crate::managers::preview_output_mode::set_processing_llm(&app, false);

    match final_result {
        Ok(()) => {
            if llm_cancelled {
                debug!("Preview LLM processing cancelled by user");
            }
            crate::managers::preview_output_mode::set_error(&app, None);
            Ok(())
        }
        Err(err) => {
            crate::managers::preview_output_mode::set_error(&app, Some(err.clone()));
            Err(err)
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn preview_flush_action(app: AppHandle) -> Result<(), String> {
    let state = crate::managers::preview_output_mode::get_state_payload();
    if !state.active {
        return Err("Output to Preview workflow is not active.".to_string());
    }

    let binding_id = state.binding_id.ok_or_else(|| {
        "No active transcription binding for Output to Preview workflow.".to_string()
    })?;

    if let Some((operation_id, _, settings)) = active_recording_settings_for_binding(&app, &binding_id) {
        // A native stream already shows its text in the Preview, so nothing waits for a flush.
        if app.state::<Arc<TranscriptionManager>>().is_streaming() {
            crate::managers::preview_output_mode::set_error(&app, None);
            return Ok(());
        }
        if settings.transcription_provider == TranscriptionProvider::Local
            && settings.local_preview_auto_flush_enabled
        {
            return run_local_preview_flush(
                app, binding_id, operation_id, LOCAL_PREVIEW_MANUAL_MIN_SAMPLES,
            ).await;
        }

        crate::managers::preview_output_mode::set_recording(&app, false);
        stop_transcribe_binding_from_preview(&app, &binding_id)?;

        if !wait_for_session_idle(&app, Duration::from_secs(20)).await {
            return Err("Timed out while finalizing active recording.".to_string());
        }

        // Resume recording for the next chunk
        let use_push_to_talk = start_transcribe_binding_from_preview(&app, &binding_id)?;
        if !use_push_to_talk {
            let toggle_state_manager = app.state::<ManagedToggleState>();
            let mut states = match toggle_state_manager.lock() {
                Ok(states) => states,
                Err(poisoned) => {
                    warn!(
                        "Toggle state lock poisoned while resuming preview binding '{}'; recovering",
                        binding_id
                    );
                    poisoned.into_inner()
                }
            };
            states.active_toggles.insert(binding_id, true);
        }
    }

    crate::managers::preview_output_mode::set_error(&app, None);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn preview_delete_until_dot_or_comma_action(app: AppHandle) -> Result<(), String> {
    preview_delete_action(app, PreviewDeleteMode::DotOrComma).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_delete_until_dot_action(app: AppHandle) -> Result<(), String> {
    preview_delete_action(app, PreviewDeleteMode::Dot).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_delete_last_word_action(app: AppHandle) -> Result<(), String> {
    preview_delete_action(app, PreviewDeleteMode::LastWord).await
}

#[tauri::command]
#[specta::specta]
pub async fn preview_delete_last_char_action(app: AppHandle) -> Result<(), String> {
    // Single-character deletion: only operates on finalized text,
    // does not drop the live tail when recording is active.
    preview_delete_action(app, PreviewDeleteMode::LastChar).await
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct NoteSttStatus {
    pub ready: bool,
    pub provider_label: String,
    pub model_label: String,
    pub issue: Option<String>,
}

pub(crate) fn is_note_recording(app: &AppHandle) -> bool {
    session_manager::recording_operation_id(app, NOTE_RECORD_BINDING_ID).is_some()
}

pub(crate) fn is_note_transcribing(app: &AppHandle) -> bool {
    let state = app.state::<ManagedSessionState>();
    let guard = session_manager::lock_session_state(&state, "is_note_transcribing");
    matches!(
        &*guard,
        session_manager::SessionState::Processing { binding_id, .. }
            if binding_id == NOTE_RECORD_BINDING_ID
    )
}

pub(crate) fn get_note_stt_status(app: &AppHandle) -> NoteSttStatus {
    let raw_settings = get_settings(app);
    let settings = match settings_for_history_transcription(raw_settings) {
        Ok(resolved) => resolved,
        Err(error) => {
            return NoteSttStatus {
                ready: false,
                provider_label: "STT".to_string(),
                model_label: String::new(),
                issue: Some(error),
            };
        }
    };
    describe_note_stt_status(app, &settings)
}

fn describe_note_stt_status(app: &AppHandle, settings: &AppSettings) -> NoteSttStatus {
    match settings.transcription_provider {
        TranscriptionProvider::Local => {
            let model_manager = app.state::<Arc<ModelManager>>();
            let tm = app.state::<Arc<TranscriptionManager>>();
            let model_id = settings.selected_model.trim();
            if model_id.is_empty() {
                return NoteSttStatus {
                    ready: false,
                    provider_label: "Local".to_string(),
                    model_label: String::new(),
                    issue: Some(
                        "No speech-to-text model is selected. Open Models to choose one."
                            .to_string(),
                    ),
                };
            }
            let model_info = model_manager.get_model_info(model_id);
            let loaded = tm.get_current_model().as_deref() == Some(model_id) && tm.is_model_loaded();
            let model_label = model_info
                .as_ref()
                .map(|m| m.name.clone())
                .unwrap_or_else(|| model_id.to_string());
            let issue = match model_info {
                None => Some(format!(
                    "Selected model '{model_id}' is not available. Open Models to choose another."
                )),
                Some(ref info) if info.is_downloaded || loaded => None,
                Some(ref info) if info.is_downloading => Some(format!(
                    "Model '{}' is still downloading. Wait for the download to finish.",
                    info.name
                )),
                Some(ref info) => Some(format!(
                    "Model '{}' is not downloaded yet. Open Models to download it.",
                    info.name
                )),
            };
            NoteSttStatus {
                ready: issue.is_none(),
                provider_label: "Local".to_string(),
                model_label,
                issue,
            }
        }
        TranscriptionProvider::RemoteSoniox => {
            let ready = crate::secure_keys::has_soniox_api_key();
            NoteSttStatus {
                ready,
                provider_label: "Soniox".to_string(),
                model_label: settings.soniox_model.clone(),
                issue: (!ready).then(|| {
                    "Soniox API key is not configured. Open Models to configure it.".to_string()
                }),
            }
        }
        TranscriptionProvider::RemoteDeepgram => {
            let ready = crate::secure_keys::has_deepgram_api_key();
            NoteSttStatus {
                ready,
                provider_label: "Deepgram".to_string(),
                model_label: settings.deepgram_model.clone(),
                issue: (!ready).then(|| {
                    "Deepgram API key is not configured. Open Models to configure it.".to_string()
                }),
            }
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            let provider_label = match settings.remote_stt.provider_preset.as_str() {
                "groq" => "Groq",
                "openai" => "OpenAI",
                "vercel" => "Vercel",
                "google" => "Google",
                "vertex" => "Vertex AI",
                crate::url_security::REMOTE_STT_PRESET_RESON8 => "Reson8",
                "elevenlabs" => "ElevenLabs",
                "codex" => "Codex",
                "antigravity" => "Antigravity",
                "custom" => "Custom STT",
                _ => "Remote STT",
            }
            .to_string();
            let model_label = settings.remote_stt.model_id.clone();
            let is_custom = settings.remote_stt.provider_preset == "custom";
            let issue = if is_custom
                && (settings.remote_stt.base_url.trim().is_empty()
                    || settings.remote_stt.model_id.trim().is_empty())
            {
                Some("Custom STT endpoint or model is not configured. Open Models to configure it.".to_string())
            } else if !is_custom
                && !crate::managers::remote_stt_keys::has_remote_stt_api_key(&settings.remote_stt)
            {
                Some(if settings.remote_stt.provider_preset == "antigravity" {
                    "Antigravity CLI (agy) was not found. Open Models to configure it.".to_string()
                } else {
                    format!("{provider_label} API key is not configured. Open Models to configure it.")
                })
            } else {
                None
            };
            NoteSttStatus {
                ready: issue.is_none(),
                provider_label,
                model_label,
                issue,
            }
        }
    }
}

pub(crate) fn start_note_recording(app: &AppHandle) -> Result<(), String> {
    if !crate::settings::notes_enabled(&get_settings(app)) {
        return Err("Notes are turned off. Enable them in Debug → Experimental features.".to_string());
    }
    let notes_manager = app.state::<Arc<crate::managers::notes::NotesManager>>();

    if crate::managers::live_sound_transcription::is_recording() {
        let msg = "Finish the current Live Monitor session first.".to_string();
        notes_manager.finish_with_error(None, msg.clone());
        return Err(msg);
    }

    if !session_manager::is_idle(app) || session_manager::recording_start_is_blocked() {
        let msg = if is_note_recording(app) {
            "Note recording is already active.".to_string()
        } else if is_note_transcribing(app) {
            "Wait for the current note transcription to finish.".to_string()
        } else {
            "Finish the current dictation first.".to_string()
        };
        notes_manager.finish_with_error(None, msg.clone());
        return Err(msg);
    }

    let settings = match settings_for_history_transcription(get_settings(app)) {
        Ok(resolved) => resolved,
        Err(error) => {
            notes_manager.finish_with_error(None, error.clone());
            return Err(error);
        }
    };

    let status = describe_note_stt_status(app, &settings);
    if let Some(issue) = status.issue {
        notes_manager.finish_with_error(None, issue.clone());
        return Err(issue);
    }

    if !start_recording_with_feedback_with_settings(
        app,
        NOTE_RECORD_BINDING_ID,
        settings,
        None,
        false,
        false,
        None,
    ) {
        let msg = "Could not start recording. Check your microphone and try again.".to_string();
        notes_manager.finish_with_error(None, msg.clone());
        return Err(msg);
    }

    let Some(operation_id) = session_manager::recording_operation_id(app, NOTE_RECORD_BINDING_ID)
    else {
        let msg = "Note recording session ended before capture started.".to_string();
        notes_manager.finish_with_error(None, msg.clone());
        return Err(msg);
    };

    notes_manager.begin_listening(operation_id);
    crate::tray::refresh_tray_menu(app, None);
    Ok(())
}

pub(crate) fn stop_and_transcribe_note_recording(app: &AppHandle) -> Result<(), String> {
    let stop_context = prepare_stop_recording(app, NOTE_RECORD_BINDING_ID)
        .ok_or_else(|| "No active note recording to stop.".to_string())?;

    let StopRecordingContext {
        operation_id,
        captured_profile_id,
        recording_settings,
        ..
    } = stop_context;

    let notes_manager = Arc::clone(&app.state::<Arc<crate::managers::notes::NotesManager>>());
    let cancel_token = tokio_util::sync::CancellationToken::new();
    notes_manager.mark_stopping(operation_id, cancel_token.clone());
    crate::tray::refresh_tray_menu(app, None);

    let ah = app.clone();
    let rm = Arc::clone(&app.state::<Arc<AudioRecordingManager>>());

    tauri::async_runtime::spawn(async move {
        let mut finish_guard = FinishGuard::new(
            ah.clone(),
            NOTE_RECORD_BINDING_ID.to_string(),
            operation_id,
            recording_settings.transcription_provider == TranscriptionProvider::Local,
        );

        let rm_for_stop = Arc::clone(&rm);
        let stop_result = match tauri::async_runtime::spawn_blocking(move || {
            rm_for_stop.stop_recording_if_matches(NOTE_RECORD_BINDING_ID, operation_id)
        })
        .await
        {
            Ok(result) => result,
            Err(error) => {
                Err(format!("Audio stop task failed: {error}"))
            }
        };

        if !finish_guard.is_current() {
            finish_guard.finish();
            return;
        }

        let samples = match stop_result {
            Ok(Some(samples)) => samples,
            Ok(None) => {
                notes_manager.finish_with_error(
                    Some(operation_id),
                    "No audio captured. Check your microphone and try again.".to_string(),
                );
                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }
            Err(message) => {
                notes_manager.finish_with_error(Some(operation_id), message);
                utils::hide_recording_overlay(&ah);
                change_tray_icon(&ah, TrayIconState::Idle);
                finish_guard.finish();
                return;
            }
        };

        let peak = samples.iter().fold(0.0_f32, |acc, &s| acc.max(s.abs()));
        if samples.len() < 160 || peak <= 0.0 {
            notes_manager.finish_with_error(
                Some(operation_id),
                "No sound recorded. Check your microphone and try again.".to_string(),
            );
            utils::hide_recording_overlay(&ah);
            change_tray_icon(&ah, TrayIconState::Idle);
            finish_guard.finish();
            return;
        }

        if !finish_guard.is_current() || !notes_manager.mark_transcribing(operation_id) {
            finish_guard.finish();
            return;
        }

        let transcription_result: Result<String, Option<String>> =
            if should_use_live_streaming(&recording_settings) {
                let replay = crate::managers::history_replay::HistoryReplay::for_note(
                    cancel_token.clone(),
                    samples.len(),
                );
                tokio::select! {
                    biased;
                    _ = replay.cancelled() => Err(None),
                    result = perform_history_live_transcription(
                        &ah,
                        &samples,
                        &recording_settings,
                        &replay,
                    ) => match result {
                        Ok(text) => Ok(text),
                        Err(err) if replay.is_cancelled()
                            || err == crate::managers::history_replay::HISTORY_REPLAY_CANCELLED => Err(None),
                        Err(err) => Err(Some(err)),
                    }
                }
            } else {
                match Box::pin(perform_transcription_for_profile_with_retry_action(
                    &ah,
                    samples,
                    None,
                    captured_profile_id,
                    &recording_settings,
                    false,
                    false,
                    None,
                    Some(&cancel_token),
                ))
                .await
                {
                    TranscriptionOutcome::Success(text, _) => Ok(text),
                    TranscriptionOutcome::Cancelled => Err(None),
                    TranscriptionOutcome::Error { message, .. } => Err(Some(message)),
                }
            };

        if !finish_guard.is_current() {
            finish_guard.finish();
            return;
        }

        match transcription_result {
            Ok(text) => {
                notes_manager.finish_with_transcription(operation_id, &text);
            }
            Err(Some(message)) => {
                notes_manager.finish_with_error(Some(operation_id), message);
            }
            Err(None) => {
                notes_manager.cancel_operation(Some(operation_id));
            }
        }

        utils::hide_recording_overlay(&ah);
        change_tray_icon(&ah, TrayIconState::Idle);
        finish_guard.finish();
    });

    Ok(())
}

pub(crate) fn toggle_note_recording(app: &AppHandle) -> Result<(), String> {
    if is_note_recording(app) {
        stop_and_transcribe_note_recording(app)
    } else {
        start_note_recording(app)
    }
}

pub(crate) fn cancel_note_recording(app: &AppHandle) -> Result<(), String> {
    let owns_session = is_note_recording(app) || is_note_transcribing(app);
    if owns_session {
        crate::utils::cancel_current_operation(app);
    } else if let Some(notes_manager) = app.try_state::<Arc<crate::managers::notes::NotesManager>>()
    {
        notes_manager.cancel_active();
    }
    crate::tray::refresh_tray_menu(app, None);
    Ok(())
}

impl ShortcutAction for RecordNoteAction {
    fn is_instant(&self) -> bool {
        true
    }

    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        if let Err(err) = toggle_note_recording(app) {
            warn!("RecordNoteAction shortcut toggle failed: {}", err);
        }
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {}
}

// Draw on Screen while Talking: dictation plus an annotated screenshot.

/// The annotated-screenshot dictation whose image has not been delivered yet.
struct AnnotateScreenshotSession {
    operation_id: u64,
    target_window: Option<usize>,
    /// Taken by `stop`. Closed without a value when the overlay is cancelled.
    image: Option<tokio::sync::oneshot::Receiver<Vec<u8>>>,
}

static ANNOTATE_SCREENSHOT_SESSION: std::sync::Mutex<Option<AnnotateScreenshotSession>> =
    std::sync::Mutex::new(None);

fn lock_annotate_screenshot_session(
) -> std::sync::MutexGuard<'static, Option<AnnotateScreenshotSession>> {
    ANNOTATE_SCREENSHOT_SESSION
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// Forgets the session of `operation_id`; false if it was already cancelled or delivered.
fn end_annotate_screenshot_session(operation_id: u64) -> bool {
    let mut session = lock_annotate_screenshot_session();
    if session.as_ref().is_some_and(|s| s.operation_id == operation_id) {
        *session = None;
        return true;
    }
    false
}

/// Global cancel: drops the pending image and closes the annotate overlay.
pub(crate) fn cancel_active_annotate_screenshot(app: &AppHandle) {
    let cancelled = lock_annotate_screenshot_session().take();
    #[cfg(target_os = "windows")]
    if let Some(session) = cancelled {
        crate::region_capture::cancel_annotate_overlay(app, session.operation_id);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, cancelled);
}

/// Ends a session that can no longer deliver, closing its overlay.
fn abort_annotate_screenshot(app: &AppHandle, operation_id: u64) {
    if end_annotate_screenshot_session(operation_id) {
        #[cfg(target_os = "windows")]
        crate::region_capture::cancel_annotate_overlay(app, operation_id);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

#[cfg(target_os = "windows")]
fn start_annotate_screenshot(app: &AppHandle, binding_id: &str) {
    if crate::webview_mode::webviews_disabled() {
        emit_screenshot_error_localized(
            app,
            Some("errors.screenshot.drawingUnavailable"),
            None,
            "Drawing on a screenshot is unavailable in no-WebView mode.",
        );
        reset_toggle_state(app, binding_id);
        return;
    }

    // Both are taken before the recording overlay can appear.
    let target_window = crate::clipboard::output_foreground_window();
    let snapshot = match crate::region_capture::capture_frozen_screen_snapshot(target_window) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            emit_screenshot_error(app, error);
            reset_toggle_state(app, binding_id);
            return;
        }
    };

    let settings = settings_for_binding(app, binding_id);
    if !start_recording_with_feedback(app, binding_id) {
        reset_toggle_state(app, binding_id);
        return;
    }
    if should_use_live_streaming(&settings) {
        if let Err(err) = setup_and_start_live(app, &settings, binding_id) {
            crate::utils::cancel_current_operation(app);
            let _ = app.emit("remote-stt-error", err.clone());
            crate::plus_overlay_state::handle_transcription_error(app, &err);
            return;
        }
    }
    let Some(operation_id) = session_manager::recording_operation_id(app, binding_id) else {
        return;
    };

    let (image_tx, image_rx) = tokio::sync::oneshot::channel();
    *lock_annotate_screenshot_session() = Some(AnnotateScreenshotSession {
        operation_id,
        target_window,
        image: Some(image_rx),
    });
    // A cancel that came before the session was stored could not see it.
    if !session_manager::is_operation_current(app, operation_id) {
        end_annotate_screenshot_session(operation_id);
        return;
    }

    let app = app.clone();
    let binding_id = binding_id.to_string();
    tauri::async_runtime::spawn(async move {
        use crate::region_capture::RegionCaptureResult;

        let is_pending = || {
            lock_annotate_screenshot_session()
                .as_ref()
                .is_some_and(|s| s.operation_id == operation_id)
        };
        let opened = crate::region_capture::open_annotate_overlay(
            &app,
            target_window,
            snapshot,
            operation_id,
            is_pending,
        )
        .await;
        // Cancelled while the overlay was being prepared.
        if !is_pending() {
            crate::region_capture::cancel_annotate_overlay(&app, operation_id);
            return;
        }
        let result = match opened {
            Ok(receiver) => receiver.await.unwrap_or(RegionCaptureResult::Cancelled),
            Err(error) => RegionCaptureResult::Error(error),
        };
        match result {
            RegionCaptureResult::Annotated { image_data } => {
                let _ = image_tx.send(image_data);
                // Done in the overlay also ends a recording that is still running.
                // The control claim keeps a simultaneous hotkey stop out.
                if let Some(_control) = session_manager::try_begin_operation_control(
                    &app,
                    Some((&binding_id, operation_id)),
                ) {
                    AnnotateScreenshotAction.stop(&app, &binding_id, "");
                    reset_toggle_state(&app, &binding_id);
                }
            }
            other => {
                if !end_annotate_screenshot_session(operation_id) {
                    return;
                }
                if let RegionCaptureResult::Error(error) = other {
                    emit_screenshot_error(&app, error);
                }
                // Cancelling the overlay discards the dictation too.
                if session_manager::is_operation_current(&app, operation_id) {
                    crate::utils::cancel_current_operation(&app);
                }
            }
        }
    });
}

/// Keeps or deletes the audio of a cancelled annotated-screenshot dictation.
fn finish_cancelled_speech(app: &AppHandle, saved: Option<SavedSpeech>) {
    let Some(saved) = saved else { return };
    if saved.meaningful && get_settings(app).save_cancelled_recordings_in_history {
        crate::utils::spawn_save_cancelled_recording_file(app, saved.file_name);
    } else {
        discard_pre_saved_recording(app, &saved.file_name);
    }
}

struct AnnotateScreenshotAction;

impl ShortcutAction for AnnotateScreenshotAction {
    fn start(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        #[cfg(target_os = "windows")]
        start_annotate_screenshot(app, binding_id);

        #[cfg(not(target_os = "windows"))]
        {
            emit_screenshot_error(app, "Drawing on a screenshot is only supported on Windows.");
            reset_toggle_state(app, binding_id);
        }
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, _shortcut_str: &str) {
        let Some(stop_context) = prepare_stop_recording(app, binding_id) else {
            return;
        };
        let operation_stamp = stop_context.operation_stamp();
        let StopRecordingContext {
            operation_id,
            captured_profile_id,
            current_app,
            recording_settings,
            ..
        } = stop_context;
        let pending = lock_annotate_screenshot_session()
            .as_mut()
            .filter(|s| s.operation_id == operation_id)
            .and_then(|s| s.image.take().map(|image| (s.target_window, image)));

        let ah = app.clone();
        let binding_id = binding_id.to_string();
        tauri::async_runtime::spawn(async move {
            let mut finish_guard = FinishGuard::new(
                ah.clone(),
                binding_id.clone(),
                operation_id,
                recording_settings.transcription_provider == TranscriptionProvider::Local,
            );

            // Speech is transcribed while the user may still be drawing.
            let mut error_overlay_shown = false;
            let mut saved_speech = None;
            let mut outcome = get_transcription_or_cleanup_detailed(
                &ah,
                &binding_id,
                operation_id,
                captured_profile_id.clone(),
                recording_settings.clone(),
                Some(&mut saved_speech),
            )
            .await;
            if !finish_guard.is_current() || operation_stamp.was_cancelled(&ah) {
                outcome = TranscriptionFetchOutcome::Cancelled;
            }
            let text = match outcome {
                TranscriptionFetchOutcome::Success((transcription, samples))
                    if !transcription.trim().is_empty() =>
                {
                    let processed = apply_post_processing_and_history(
                        &ah,
                        &binding_id,
                        &recording_settings,
                        transcription,
                        samples,
                        captured_profile_id.clone(),
                        &current_app,
                        saved_speech.as_ref().map(|saved| saved.file_name.clone()),
                        None,
                        false,
                        Some(operation_stamp),
                        None,
                        None,
                    )
                    .await;
                    if processed.is_none() {
                        finish_cancelled_speech(&ah, saved_speech);
                        abort_annotate_screenshot(&ah, operation_id);
                        finish_guard.finish();
                        return;
                    }
                    processed
                }
                TranscriptionFetchOutcome::Cancelled => {
                    finish_cancelled_speech(&ah, saved_speech);
                    abort_annotate_screenshot(&ah, operation_id);
                    finish_guard.finish();
                    return;
                }
                // No speech: the drawing is still delivered.
                TranscriptionFetchOutcome::Success(_) => {
                    if let Some(saved) = saved_speech {
                        discard_pre_saved_recording(&ah, &saved.file_name);
                    }
                    None
                }
                // The drawing is still delivered, and the speech can be retried from History.
                failed => {
                    error_overlay_shown =
                        matches!(failed, TranscriptionFetchOutcome::ErrorOverlayShown);
                    if let Some(saved) = saved_speech {
                        save_failed_transcription_entry(&ah, saved.file_name, false);
                    }
                    None
                }
            };

            let Some((target_window, image)) = pending else {
                finish_guard.finish();
                return;
            };
            if !error_overlay_shown {
                let generation = crate::plus_overlay_state::current_recording_overlay_generation();
                let overlay_app = ah.clone();
                let _ = crate::output_dispatch::run(move || {
                    crate::plus_overlay_state::hide_recording_overlay_if_generation_matches(
                        &overlay_app,
                        generation,
                    );
                });
                change_tray_icon(&ah, TrayIconState::Idle);
            }

            let Ok(image_data) = image.await else {
                finish_guard.finish();
                return;
            };
            if !finish_guard.is_current() || !end_annotate_screenshot_session(operation_id) {
                finish_guard.finish();
                return;
            }

            let output_settings = crate::settings::ResolvedOutputSettings::resolve(
                &recording_settings,
                captured_profile_id.as_deref(),
            );
            let delay_ms = recording_settings.annotate_screenshot_paste_delay_ms;
            let paste_app = ah.clone();
            if let Err(error) = crate::output_dispatch::run(move || {
                if operation_stamp.was_cancelled(&paste_app) {
                    return;
                }
                if let Err(error) = crate::clipboard::paste_annotated_screenshot_and_text(
                    &paste_app,
                    &image_data,
                    text.as_deref(),
                    &output_settings,
                    delay_ms,
                    target_window,
                    || !operation_stamp.was_cancelled(&paste_app),
                ) {
                    emit_screenshot_error(&paste_app, error);
                }
            }) {
                emit_screenshot_error(&ah, error);
            }
            finish_guard.finish();
        });
    }
}

// Static Action Map
pub static ACTION_MAP: Lazy<HashMap<String, Arc<dyn ShortcutAction>>> = Lazy::new(|| {
    let mut map = HashMap::new();
    map.insert(
        "transcribe".to_string(),
        Arc::new(TranscribeAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        NOTE_RECORD_BINDING_ID.to_string(),
        Arc::new(RecordNoteAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "send_to_extension".to_string(),
        Arc::new(SendToExtensionAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "send_to_extension_with_selection".to_string(),
        Arc::new(SendToExtensionWithSelectionAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "ai_replace_selection".to_string(),
        Arc::new(AiReplaceSelectionAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "send_screenshot_to_extension".to_string(),
        Arc::new(SendScreenshotToExtensionAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        crate::settings::ANNOTATE_SCREENSHOT_BINDING_ID.to_string(),
        Arc::new(AnnotateScreenshotAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "cancel".to_string(),
        Arc::new(CancelAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "repaste_last".to_string(),
        Arc::new(RepastLastAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "read_clipboard".to_string(),
        Arc::new(ReadClipboardAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "read_selection_tts".to_string(),
        Arc::new(ReadSelectionTtsAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "read_selection_direct_tts".to_string(),
        Arc::new(ReadSelectionDirectTtsAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "send_selected_text".to_string(),
        Arc::new(SendSelectedTextAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        crate::settings::TTS_PLAY_HISTORY_FALLBACK_BINDING_ID.to_string(),
        Arc::new(TtsPlayHistoryFallbackAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "test".to_string(),
        Arc::new(TestAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "cycle_profile".to_string(),
        Arc::new(CycleProfileAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        crate::settings::PREVIEW_DELETE_LAST_WORD_BINDING_ID.to_string(),
        Arc::new(PreviewDeleteLastWordShortcutAction) as Arc<dyn ShortcutAction>,
    );
    #[cfg(target_os = "windows")]
    map.insert(
        "spawn_button".to_string(),
        Arc::new(SpawnVoiceButtonAction) as Arc<dyn ShortcutAction>,
    );
    #[cfg(target_os = "windows")]
    map.insert(
        "voice_command".to_string(),
        Arc::new(VoiceCommandAction) as Arc<dyn ShortcutAction>,
    );
    map
});
