//! File transcription commands - transcribe audio files to text
//!
//! Supports common audio formats: wav, mp3, m4a, ogg, oga, opus, flac, webm,
//! and the audio track of mp4, mkv, mov, m4v video files
//! Uses the same transcription infrastructure as live recording.

use crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID;
use crate::audio_toolkit::audio::container::{self, ContainerAudioInput};
use crate::audio_toolkit::audio::media_guard::{check_media_file, Depth, DAMAGED_MEDIA_MESSAGE};
use crate::audio_toolkit::{
    apply_custom_words, clean_transcription_output, detect_output_language, OutputLanguageEvidence,
};
use crate::file_transcription_diarization::{
    create_diarized_transcript_session, normalize_raw_diarized_words,
    normalize_raw_speaker_blocks, reapply_diarized_transcript, render_diarized_subtitle_segments,
    render_diarized_transcript, DiarizedSubtitleSegment, DiarizedTranscriptBlock,
    DiarizedTranscriptProvider, FileTranscriptionSpeakerNameInput,
    FileTranscriptionSpeakerSession, RawDiarizedTranscriptWord, RawSpeakerBlock,
};
use crate::managers::deepgram_stt::{DeepgramSttManager, DeepgramTranscriptionOptions};
use crate::managers::ogg_opus::{encode_ogg_opus, OggOpusSpec};
use crate::managers::remote_stt::{RemoteFileTranscription, RemoteSttManager};
use crate::managers::soniox_stt::{SonioxAsyncTranscriptionOptions, SonioxSttManager};
use crate::managers::transcription::{
    FileTranscriptionCancelGuard, FileTranscriptionChunkTraceEntry,
    FileTranscriptionOverrideLoadDecision, TranscriptionManager,
};
use crate::session_manager::{ManagedSessionState, SessionState};
use crate::settings::{
    apply_output_whitespace_policy_for_settings, apply_stt_model_selection, get_settings,
    resolve_live_sound_provider, stt_model_selection_key, stt_model_selection_supports_file,
    write_settings_checked, AppSettings, FileTranscriptionChunkingMode,
    FileTranscriptionModelConfig, SttModelSelection, TranscriptionProfile,
    TranscriptionProvider,
};
use crate::subtitle::{
    get_format_extension, segments_to_srt, segments_to_vtt, timed_tokens_to_subtitle_segments,
    OutputFormat, SubtitleSegment,
};
use log::{debug, error, info};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// Result of a file transcription operation
#[derive(Serialize, Type)]
pub struct FileTranscriptionResult {
    /// The transcribed text (or formatted SRT/VTT content)
    pub text: String,
    /// Path where the file was saved (if save_to_file was true)
    pub saved_file_path: Option<String>,
    /// Why the requested file could not be saved; `text` is still complete
    pub save_error: Option<String>,
    /// The segments with timestamps (only populated for SRT/VTT formats)
    pub segments: Option<Vec<SubtitleSegment>>,
    /// Optional informational message for UI display
    pub info_message: Option<String>,
    /// Optional smart-chunking trace for UI/debug display
    pub chunking_trace: Option<Vec<FileTranscriptionChunkTraceEntry>>,
    /// Temporary diarized speaker session for renaming/re-apply
    pub speaker_session: Option<FileTranscriptionSpeakerSession>,
}

#[derive(Serialize, Deserialize, Type, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SonioxFileTranscriptionOptions {
    pub language_hints: Option<Vec<String>>,
    pub enable_speaker_diarization: Option<bool>,
    pub enable_language_identification: Option<bool>,
}

#[derive(Serialize, Deserialize, Type, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeepgramFileTranscriptionOptions {
    pub diarize: Option<bool>,
    pub multichannel: Option<bool>,
}

#[derive(Serialize, Type, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct FileTranscriptionRecordingState {
    pub is_recording: bool,
    pub recording_uses_local_model: bool,
    pub file_transcription_uses_local_model: bool,
    pub blocks_file_transcription: bool,
}

pub(crate) fn apply_file_transcription_selection(
    settings: &mut AppSettings,
) -> Result<(), String> {
    let Some(selection) = settings.file_transcription_model_selection.clone() else {
        return Ok(());
    };
    apply_stt_model_selection(settings, &selection)
}

fn global_stt_selection(settings: &AppSettings) -> SttModelSelection {
    let (model_id, provider_preset) = match settings.transcription_provider {
        TranscriptionProvider::Local => (settings.selected_model.clone(), String::new()),
        TranscriptionProvider::RemoteSoniox => (settings.soniox_model.clone(), String::new()),
        TranscriptionProvider::RemoteDeepgram => (settings.deepgram_model.clone(), String::new()),
        TranscriptionProvider::RemoteOpenAiCompatible => (
            settings.remote_stt.model_id.clone(),
            settings.remote_stt.provider_preset.clone(),
        ),
    };
    SttModelSelection {
        provider: settings.transcription_provider,
        model_id,
        provider_preset,
    }
}

fn default_file_profile_snapshot(
    settings: &AppSettings,
    selection: &SttModelSelection,
) -> TranscriptionProfile {
    let prompt = settings
        .transcription_prompts
        .get(selection.model_id.trim())
        .cloned()
        .unwrap_or_default();
    TranscriptionProfile {
        id: "file_transcription".to_string(),
        name: "Transcribe File".to_string(),
        language: settings.selected_language.clone(),
        spoken_languages: settings.spoken_languages.clone(),
        language_detection: settings.language_detection,
        language_detection_window_secs: settings.language_detection_window_secs,
        chinese_script: Some(crate::chinese_script::resolve_chinese_script(settings, None)),
        translate_to_english: settings.translate_to_english,
        description: String::new(),
        automatic_app_rules: Vec::new(),
        system_prompt: prompt.clone(),
        stt_prompt_override_enabled: !prompt.trim().is_empty(),
        astra_prompt_mode: crate::settings::AstraPromptMode::Inherit,
        astra_prompt_id: None,
        astra_custom_prompt: String::new(),
        gemini_neon_prompt: Default::default(),
        gemini_helium_prompt: Default::default(),
        stt_model_selection_override: Some(selection.clone()),
        include_in_cycle: false,
        push_to_talk: false,
        auto_shortcut_activation: false,
        preview_output_only_enabled: false,
        output_settings: crate::settings::ProfileOutputSettings::default(),
        soniox_language_hints_strict: Some(settings.soniox_language_hints_strict),
        gemini_language_code_override: Some(settings.gemini_language_code.clone()),
        gemini_custom_vocabulary_override: Some(settings.gemini_custom_vocabulary.clone()),
        llm_post_process_enabled: settings.post_process_enabled,
        llm_prompt_override: None,
        llm_model_override: None,
        llm_live_stream_insert: false,
        soniox_context_general_json: settings.soniox_context_general_json.clone(),
        soniox_context_text: settings.soniox_context_text.clone(),
        soniox_context_terms: settings.soniox_context_terms.clone(),
    }
}

fn initial_file_profile_snapshot(
    settings: &AppSettings,
    selection: &SttModelSelection,
) -> TranscriptionProfile {
    if settings.active_profile_id != "default" {
        if let Some(profile) = settings.transcription_profile(&settings.active_profile_id) {
            let mut snapshot = profile.clone();
            snapshot.chinese_script = Some(crate::chinese_script::resolve_chinese_script(settings, Some(profile)));
            snapshot.id = "file_transcription".to_string();
            snapshot.name = "Transcribe File".to_string();
            snapshot.automatic_app_rules.clear();
            snapshot.stt_model_selection_override = Some(selection.clone());
            return snapshot;
        }
    }
    default_file_profile_snapshot(settings, selection)
}

fn capture_file_model_config(
    settings: &AppSettings,
    profile_snapshot: Option<TranscriptionProfile>,
) -> FileTranscriptionModelConfig {
    FileTranscriptionModelConfig {
        profile_snapshot,
        chunking_mode: settings.file_transcription_chunking_mode,
        chunking_max_minutes: settings.file_transcription_chunking_max_minutes,
        soniox_language_hints: settings
            .file_soniox_language_hints
            .clone()
            .unwrap_or_else(|| settings.soniox_language_hints.clone()),
        soniox_enable_speaker_diarization: settings
            .file_soniox_enable_speaker_diarization
            .unwrap_or(settings.soniox_enable_speaker_diarization),
        soniox_enable_language_identification: settings
            .file_soniox_enable_language_identification
            .unwrap_or(settings.soniox_enable_language_identification),
        deepgram_diarize: settings
            .file_deepgram_diarize
            .unwrap_or(settings.deepgram_diarize),
        deepgram_multichannel: settings.file_deepgram_multichannel.unwrap_or(false),
        gemini_mode: settings.gemini_file_mode,
        gemini_diarization: settings.gemini_file_diarization,
    }
}

fn file_selections_structurally_compatible(
    current: &SttModelSelection,
    next: &SttModelSelection,
) -> bool {
    if current.provider != next.provider {
        return false;
    }
    if current.provider != TranscriptionProvider::RemoteOpenAiCompatible {
        return true;
    }

    let current_is_gemini = current.model_id.contains("gemini-3.5-transcribe");
    let next_is_gemini = next.model_id.contains("gemini-3.5-transcribe");
    current_is_gemini == next_is_gemini
}

fn seed_file_model_config(
    settings: &AppSettings,
    selection: &SttModelSelection,
) -> FileTranscriptionModelConfig {
    let mut config = if settings
        .file_transcription_model_selection
        .as_ref()
        .is_some_and(|current| file_selections_structurally_compatible(current, selection))
    {
        let mut profile_snapshot = settings
            .file_transcription_model_selection
            .as_ref()
            .and_then(|current| {
                settings
                    .file_transcription_model_configs
                    .get(&stt_model_selection_key(current))
                    .or_else(|| {
                        settings
                            .file_transcription_model_configs
                            .get(&legacy_file_model_config_key(current))
                    })
            })
            .and_then(|config| config.profile_snapshot.clone())
            .unwrap_or_else(|| initial_file_profile_snapshot(settings, selection));
        profile_snapshot.stt_model_selection_override = Some(selection.clone());
        capture_file_model_config(settings, Some(profile_snapshot))
    } else {
        let profile_snapshot = Some(initial_file_profile_snapshot(settings, selection));
        FileTranscriptionModelConfig {
            profile_snapshot,
            chunking_mode: FileTranscriptionChunkingMode::default(),
            chunking_max_minutes: 0.5,
            soniox_language_hints: settings.soniox_language_hints.clone(),
            soniox_enable_speaker_diarization: settings.soniox_enable_speaker_diarization,
            soniox_enable_language_identification: settings
                .soniox_enable_language_identification,
            deepgram_diarize: settings.deepgram_diarize,
            deepgram_multichannel: false,
            gemini_mode: crate::settings::GeminiTranscriptionMode::Smart,
            gemini_diarization: false,
        }
    };
    if selection.provider == TranscriptionProvider::RemoteOpenAiCompatible
        && (selection.provider_preset != crate::url_security::REMOTE_STT_PRESET_GOOGLE
            || crate::url_security::is_gemini_llm_stt(
                &selection.provider_preset,
                &selection.model_id,
            ))
    {
        config.gemini_diarization = false;
    }
    config
}

fn apply_file_model_config(settings: &mut AppSettings, config: &FileTranscriptionModelConfig) {
    settings.file_transcription_chunking_mode = config.chunking_mode;
    settings.file_transcription_chunking_max_minutes = config.chunking_max_minutes;
    settings.file_soniox_language_hints = Some(config.soniox_language_hints.clone());
    settings.file_soniox_enable_speaker_diarization =
        Some(config.soniox_enable_speaker_diarization);
    settings.file_soniox_enable_language_identification =
        Some(config.soniox_enable_language_identification);
    settings.file_deepgram_diarize = Some(config.deepgram_diarize);
    settings.file_deepgram_multichannel = Some(config.deepgram_multichannel);
    settings.gemini_file_mode = config.gemini_mode;
    settings.gemini_file_diarization = config.gemini_diarization;
}

fn legacy_file_model_config_key(selection: &SttModelSelection) -> String {
    format!(
        "{:?}|{}|{}",
        selection.provider,
        selection.provider_preset.trim(),
        selection.model_id.trim()
    )
}

fn load_file_model_config(
    settings: &mut AppSettings,
    selection: &SttModelSelection,
) -> Option<FileTranscriptionModelConfig> {
    let key = stt_model_selection_key(selection);
    if let Some(config) = settings.file_transcription_model_configs.get(&key) {
        return Some(config.clone());
    }

    let legacy_key = legacy_file_model_config_key(selection);
    let config = settings.file_transcription_model_configs.remove(&legacy_key)?;
    settings
        .file_transcription_model_configs
        .insert(key, config.clone());
    Some(config)
}

pub(crate) fn sync_active_file_model_config(settings: &mut AppSettings) {
    let Some(selection) = settings.file_transcription_model_selection.clone() else {
        return;
    };
    let key = stt_model_selection_key(&selection);
    let profile_snapshot = settings
        .file_transcription_model_configs
        .get(&key)
        .and_then(|config| config.profile_snapshot.clone())
        .or_else(|| Some(initial_file_profile_snapshot(settings, &selection)));
    let config = capture_file_model_config(settings, profile_snapshot);
    settings.file_transcription_model_configs.insert(key, config);
}

fn compatible_initial_file_selection(settings: &AppSettings) -> SttModelSelection {
    let profile_selection = settings
        .transcription_profile(&settings.active_profile_id)
        .and_then(|profile| profile.stt_model_selection_override.clone())
        .filter(stt_model_selection_supports_file);
    if let Some(selection) = profile_selection {
        return selection;
    }

    let global = global_stt_selection(settings);
    if stt_model_selection_supports_file(&global) {
        return global;
    }

    if !settings.selected_model.trim().is_empty() {
        return SttModelSelection {
            provider: TranscriptionProvider::Local,
            model_id: settings.selected_model.clone(),
            provider_preset: String::new(),
        };
    }

    SttModelSelection {
        provider: TranscriptionProvider::RemoteSoniox,
        model_id: SONIOX_LATEST_ASYNC_MODEL.to_string(),
        provider_preset: String::new(),
    }
}

fn initialize_file_transcription_model_state(settings: &mut AppSettings) -> Result<(), String> {
    if settings.gemini_dictation_mode.is_none() {
        settings.gemini_dictation_mode = Some(settings.gemini_file_mode);
    }
    if settings.file_transcription_model_selection.is_none() {
        settings.file_transcription_model_selection =
            Some(compatible_initial_file_selection(settings));
    }

    let selection = settings
        .file_transcription_model_selection
        .clone()
        .ok_or_else(|| "No compatible Transcribe File model is available.".to_string())?;
    if !stt_model_selection_supports_file(&selection) {
        settings.file_transcription_model_selection =
            Some(compatible_initial_file_selection(settings));
    }
    let selection = settings.file_transcription_model_selection.clone().unwrap();
    let key = stt_model_selection_key(&selection);
    let config = load_file_model_config(settings, &selection)
        .unwrap_or_else(|| seed_file_model_config(settings, &selection));
    apply_file_model_config(settings, &config);
    settings.file_transcription_model_configs.insert(key, config);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn initialize_file_transcription_model_settings(app: AppHandle) -> Result<(), String> {
    let mut settings = get_settings(&app);
    initialize_file_transcription_model_state(&mut settings)?;
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_transcription_model_selection(
    app: AppHandle,
    selection: SttModelSelection,
) -> Result<(), String> {
    if !stt_model_selection_supports_file(&selection) {
        return Err("This STT model is not compatible with Transcribe File.".to_string());
    }
    let mut settings = get_settings(&app);
    let mut candidate = settings.clone();
    apply_stt_model_selection(&mut candidate, &selection)?;

    sync_active_file_model_config(&mut settings);
    let key = stt_model_selection_key(&selection);
    let config = load_file_model_config(&mut settings, &selection)
        .unwrap_or_else(|| seed_file_model_config(&settings, &selection));
    apply_file_model_config(&mut settings, &config);
    settings.file_transcription_model_selection = Some(selection);
    settings.file_transcription_model_configs.insert(key, config);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_soniox_speaker_diarization_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_soniox_enable_speaker_diarization = Some(enabled);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_soniox_language_hints_setting(
    app: AppHandle,
    language_hints: Vec<String>,
) -> Result<(), String> {
    let normalized_hints = crate::language_resolver::normalize_soniox_hint_list(language_hints);
    if !normalized_hints.rejected.is_empty() {
        log::warn!(
            "Ignoring unsupported Soniox file language hints from settings update: {}",
            normalized_hints.rejected.join(", ")
        );
    }
    if normalized_hints.normalized.len()
        > crate::managers::soniox_stt::SONIOX_LANGUAGE_HINTS_MAX_COUNT
    {
        return Err(format!(
            "Soniox accepts at most {} language hints.",
            crate::managers::soniox_stt::SONIOX_LANGUAGE_HINTS_MAX_COUNT
        ));
    }
    let mut settings = get_settings(&app);
    settings.file_soniox_language_hints = Some(normalized_hints.normalized);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_soniox_language_identification_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_soniox_enable_language_identification = Some(enabled);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_deepgram_diarization_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_deepgram_diarize = Some(enabled);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_deepgram_multichannel_setting(
    app: AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_deepgram_multichannel = Some(enabled);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_gemini_language_setting(
    app: AppHandle,
    language_code: String,
) -> Result<(), String> {
    let language_code = crate::gemini_config::validate_language_selection(&language_code)?;
    let mut settings = get_settings(&app);
    let selection = settings
        .file_transcription_model_selection
        .clone()
        .ok_or_else(|| "Transcribe File has no selected model.".to_string())?;
    let key = stt_model_selection_key(&selection);
    let mut config = settings
        .file_transcription_model_configs
        .get(&key)
        .cloned()
        .unwrap_or_else(|| seed_file_model_config(&settings, &selection));
    let profile = config
        .profile_snapshot
        .get_or_insert_with(|| initial_file_profile_snapshot(&settings, &selection));
    profile.gemini_language_code_override = Some(language_code);
    settings.file_transcription_model_configs.insert(key, config);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_gemini_vocabulary_setting(
    app: AppHandle,
    terms: Vec<String>,
) -> Result<(), String> {
    let terms = crate::gemini_config::validate_vocabulary(&terms)?;
    let mut settings = get_settings(&app);
    let selection = settings
        .file_transcription_model_selection
        .clone()
        .ok_or_else(|| "Transcribe File has no selected model.".to_string())?;
    let key = stt_model_selection_key(&selection);
    let mut config = settings
        .file_transcription_model_configs
        .get(&key)
        .cloned()
        .unwrap_or_else(|| seed_file_model_config(&settings, &selection));
    let profile = config
        .profile_snapshot
        .get_or_insert_with(|| initial_file_profile_snapshot(&settings, &selection));
    profile.gemini_custom_vocabulary_override = Some(terms);
    settings.file_transcription_model_configs.insert(key, config);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_transcription_chunking_mode_setting(
    app: AppHandle,
    mode: FileTranscriptionChunkingMode,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_transcription_chunking_mode = mode;
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn change_file_transcription_chunking_max_minutes_setting(
    app: AppHandle,
    minutes: f32,
) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.file_transcription_chunking_max_minutes = minutes.clamp(0.25, 10.0);
    sync_active_file_model_config(&mut settings);
    write_settings_checked(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn reapply_transcription_speaker_names(
    artifact_path: String,
    speaker_names: Vec<FileTranscriptionSpeakerNameInput>,
) -> Result<String, String> {
    reapply_diarized_transcript(&artifact_path, &speaker_names)
}

#[tauri::command]
#[specta::specta]
pub fn get_file_transcription_recording_state(
    app: AppHandle,
    model_override: Option<String>,
) -> FileTranscriptionRecordingState {
    let mut settings = get_settings(&app);
    let _ = apply_file_transcription_selection(&mut settings);
    let file_transcription_uses_local_model =
        file_transcription_uses_local_model(&settings, model_override.as_deref());
    let recording_uses_local_model = active_recording_uses_local_model(&app);
    let is_recording = app
        .state::<Arc<crate::managers::audio::AudioRecordingManager>>()
        .is_recording();

    FileTranscriptionRecordingState {
        is_recording,
        recording_uses_local_model,
        file_transcription_uses_local_model,
        blocks_file_transcription: file_transcription_uses_local_model
            && active_session_blocks_local_file_transcription(&app),
    }
}

/// Supported audio file extensions
pub(super) const SUPPORTED_EXTENSIONS: &[&str] = &["wav", "mp3", "m4a", "ogg", "oga", "opus", "flac", "webm", "mp4", "mkv", "mov", "m4v"];
const SONIOX_LATEST_ASYNC_MODEL: &str = "stt-async-v6";
const FILE_TRANSCRIPTION_CANCELLED_MESSAGE: &str = "File transcription was cancelled";
const FILE_TRANSCRIPTION_MODEL_LOAD_POLL_INTERVAL: Duration = Duration::from_millis(50);

// File conversion owns its provider clients and cancellation lane. Cancelling
// it must never mutate the microphone session or its provider operations.
static ACTIVE_FILE_OPERATION: Mutex<Option<Arc<FileOperation>>> = Mutex::new(None);

/// Keep file conversion admission closed while an idle local model is removed.
/// This runs only on the cleanup blocking worker, never across an await.
pub(super) fn with_file_transcription_idle<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let active = ACTIVE_FILE_OPERATION.lock().map_err(|error| error.to_string())?;
    if active.is_some() {
        return Err("Wait for file transcription to finish before cleaning up STT models".into());
    }
    let result = run();
    drop(active);
    result
}

struct FileOperation {
    cancelled: AtomicBool,
    remote: Option<(RemoteSttManager, u64)>,
    soniox: Option<(SonioxSttManager, u64)>,
    deepgram: Option<(DeepgramSttManager, u64)>,
    local: Option<Arc<TranscriptionManager>>,
}

impl FileOperation {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn ensure_active(&self) -> Result<(), String> {
        if self.is_cancelled() {
            return Err(FILE_TRANSCRIPTION_CANCELLED_MESSAGE.to_string());
        }
        Ok(())
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some((manager, _)) = &self.remote {
            manager.cancel();
        }
        if let Some((manager, _)) = &self.soniox {
            manager.cancel();
        }
        if let Some((manager, _)) = &self.deepgram {
            manager.cancel();
        }
        if let Some(manager) = &self.local {
            manager.cancel_file_transcription();
        }
    }
}

struct FileOperationGuard {
    operation: Arc<FileOperation>,
    local_guard: Option<FileTranscriptionCancelGuard>,
}

impl Drop for FileOperationGuard {
    fn drop(&mut self) {
        let mut active = ACTIVE_FILE_OPERATION.lock().unwrap();
        // Reset the local flag before allowing another file operation to start.
        drop(self.local_guard.take());
        if active.as_ref().is_some_and(|current| Arc::ptr_eq(current, &self.operation)) {
            *active = None;
        }
    }
}

/// Longest time a cancelled override load may keep other file operations out.
const OVERRIDE_LOADER_RELEASE_LIMIT: Duration = Duration::from_secs(300);

/// Holds `guard` until the override loader is done, without making the
/// cancelled caller wait. The loader owns the sender for as long as it changes
/// the model, so its disconnect marks the end even after a panic.
fn release_after_override_loader<G, T>(guard: G, loader: mpsc::Receiver<T>, limit: Duration)
where
    G: Send + 'static,
    T: Send + 'static,
{
    let deadline = Instant::now() + limit;
    // If the thread cannot start, the closure is dropped and releases the guard.
    let spawned = std::thread::Builder::new()
        .name("file-override-release".to_string())
        .spawn(move || {
            let _guard = guard;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                match loader.recv_timeout(remaining) {
                    Ok(_) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        log::warn!("Cancelled override model load is still running; releasing file transcription");
                        break;
                    }
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("Failed to wait for the cancelled override model load: {error}");
    }
}

#[tauri::command]
#[specta::specta]
pub fn cancel_file_transcription() {
    if let Some(operation) = ACTIVE_FILE_OPERATION.lock().unwrap().as_ref() {
        operation.cancel();
    }
}

fn file_transcription_uses_local_model(
    settings: &AppSettings,
    model_override: Option<&str>,
) -> bool {
    model_override.is_some() || settings.transcription_provider == TranscriptionProvider::Local
}

fn active_recording_uses_local_model(app: &AppHandle) -> bool {
    let state = app.state::<ManagedSessionState>();
    let Ok(state_guard) = state.lock() else {
        return false;
    };

    match &*state_guard {
        crate::session_manager::SessionState::Recording {
            binding_id,
            captured_settings,
            ..
        } => {
            let provider = if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                resolve_live_sound_provider(captured_settings)
            } else {
                captured_settings.transcription_provider
            };
            provider == TranscriptionProvider::Local
        }
        _ => false,
    }
}

fn session_blocks_local_file_transcription(state: &SessionState) -> bool {
    match state {
        SessionState::Recording {
            binding_id,
            captured_settings,
            ..
        } => {
            let provider = if binding_id == LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
                resolve_live_sound_provider(captured_settings)
            } else {
                captured_settings.transcription_provider
            };
            provider == TranscriptionProvider::Local
        }
        // Processing does not retain the captured provider. Conservatively
        // protect the single local engine until the operation returns to Idle.
        SessionState::Processing { .. } => true,
        SessionState::Idle => false,
    }
}

fn active_session_blocks_local_file_transcription(app: &AppHandle) -> bool {
    let state = app.state::<ManagedSessionState>();
    let Ok(state_guard) = state.lock() else {
        return true;
    };
    session_blocks_local_file_transcription(&state_guard)
}

fn ensure_file_transcription_not_cancelled(app: &AppHandle) -> Result<(), String> {
    let tm = app.state::<Arc<TranscriptionManager>>();
    if tm.is_file_transcription_cancel_requested() {
        return Err(FILE_TRANSCRIPTION_CANCELLED_MESSAGE.to_string());
    }
    Ok(())
}

/// Transcribe an audio file to text
///
/// # Arguments
/// * `file_path` - Path to the audio file
/// * `profile_id` - Retained for command compatibility; file settings use their saved snapshot
/// * `save_to_file` - If true, saves the transcription to a file in Documents folder
/// * `output_format` - Output format: "text" (default), "srt", or "vtt"
/// * `custom_words_enabled_override` - Optional override for applying custom words
/// * `soniox_options_override` - Optional Soniox async options for language hints and recognition flags
///
/// # Returns
/// FileTranscriptionResult with the transcribed text and optional saved file path
#[tauri::command]
#[specta::specta]
pub async fn transcribe_audio_file(
    app: AppHandle,
    file_path: String,
    _profile_id: Option<String>,
    save_to_file: bool,
    output_format: Option<OutputFormat>,
    model_override: Option<String>,
    custom_words_enabled_override: Option<bool>,
    soniox_options_override: Option<SonioxFileTranscriptionOptions>,
    deepgram_options_override: Option<DeepgramFileTranscriptionOptions>,
) -> Result<FileTranscriptionResult, String> {
    let mut generation = None;
    let result = transcribe_audio_file_inner(app.clone(), file_path, _profile_id, save_to_file,
        output_format, model_override, custom_words_enabled_override, soniox_options_override,
        deepgram_options_override, &mut generation).await;
    match &result {
        Ok(FileTranscriptionResult { save_error: Some(error), .. }) => {
            crate::notices::raise(&app, "file", generation, "error", "Transcript file could not be saved",
                Some("errors.fileTranscriptionSaveFailedTitle"), Some(error.clone()), Some("transcribe"));
        }
        Ok(_) => { if let Some(generation) = generation { crate::notices::succeed(&app, "file", generation); } },
        Err(error) if !error.to_ascii_lowercase().contains("cancel")
            && !error.contains("still running or stopping")
            && !error.contains("unavailable while another transcription") => {
            crate::notices::raise(&app, "file", generation, "error", "File transcription failed",
                Some("errors.fileTranscriptionFailedTitle"), Some(error.clone()), Some("transcribe"));
        }
        Err(_) => {}
    }
    result
}

async fn transcribe_audio_file_inner(
    app: AppHandle,
    file_path: String,
    _profile_id: Option<String>,
    save_to_file: bool,
    output_format: Option<OutputFormat>,
    mut model_override: Option<String>,
    custom_words_enabled_override: Option<bool>,
    soniox_options_override: Option<SonioxFileTranscriptionOptions>,
    deepgram_options_override: Option<DeepgramFileTranscriptionOptions>,
    notice_generation: &mut Option<u64>,
) -> Result<FileTranscriptionResult, String> {
    let path = PathBuf::from(&file_path);
    let format = output_format.unwrap_or_default();

    // Validate file exists
    if !path.exists() {
        return Err(format!("File not found: {}", file_path));
    }

    // Validate extension
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
        return Err(format!(
            "Unsupported file format: .{}. Supported formats: {}",
            extension,
            SUPPORTED_EXTENSIONS.join(", ")
        ));
    }

    info!(
        "Transcribing audio file: {} (format: {:?})",
        file_path, format
    );
    let transcription_started_at = Instant::now();

    // File settings are independent after their initial profile snapshot.
    let mut settings = get_settings(&app);
    apply_file_transcription_selection(&mut settings)?;
    if model_override.is_none() && settings.transcription_provider == TranscriptionProvider::Local {
        model_override = Some(settings.selected_model.clone());
    }
    let file_profile_snapshot = settings
        .file_transcription_model_selection
        .as_ref()
        .and_then(|selection| {
            settings
                .file_transcription_model_configs
                .get(&stt_model_selection_key(selection))
        })
        .and_then(|config| config.profile_snapshot.clone());
    let profile = file_profile_snapshot.as_ref();
    settings.chinese_script = crate::chinese_script::resolve_chinese_script(&settings, profile);
    let apply_custom_words_enabled =
        custom_words_enabled_override.unwrap_or(settings.custom_words_enabled);
    let should_apply_custom_words = apply_custom_words_enabled && !settings.custom_words.is_empty();
    let mut info_message: Option<String> = None;
    let mut speaker_session: Option<FileTranscriptionSpeakerSession> = None;

    // Perform transcription - get segments for subtitle formats
    let needs_segments = matches!(format, OutputFormat::Srt | OutputFormat::Vtt);

    // If model_override is provided, we must use the local manager path with that model.
    // Otherwise, check if we should use remote.
    let use_remote = model_override.is_none()
        && settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible;
    let use_soniox = model_override.is_none()
        && settings.transcription_provider == TranscriptionProvider::RemoteSoniox;
    let use_deepgram = model_override.is_none()
        && settings.transcription_provider == TranscriptionProvider::RemoteDeepgram;
    let use_local = file_transcription_uses_local_model(&settings, model_override.as_deref());
    let is_gemini = use_remote
        && matches!(
            settings.remote_stt.provider_preset.as_str(),
            crate::url_security::REMOTE_STT_PRESET_GOOGLE
                | crate::url_security::REMOTE_STT_PRESET_VERCEL
        )
        && !crate::settings::is_gemini_llm_remote_stt(&settings.remote_stt);
    if use_remote
        && needs_segments
        && !crate::managers::remote_stt::supports_subtitle_timestamps(&settings.remote_stt.model_id)
    {
        return Err(format!(
            "Model '{}' does not provide segment timestamps. Select Text output or a model that returns timestamps.",
            settings.remote_stt.model_id
        ));
    }
    if use_local && active_session_blocks_local_file_transcription(&app) {
        // The batch queue matches this exact text (LOCAL_ENGINE_BUSY_MESSAGE).
        return Err(
            "Local file transcription is unavailable while another transcription is recording or processing."
                .to_string(),
        );
    }
    let file_operation_guard = {
        let mut active = ACTIVE_FILE_OPERATION.lock().unwrap();
        if active.is_some() {
            // The batch queue matches this exact text (FILE_TRANSCRIPTION_BUSY_MESSAGE).
            return Err("Another file transcription is still running or stopping.".to_string());
        }
        let remote = if use_remote {
            let manager = RemoteSttManager::new(&app).map_err(|e| e.to_string())?;
            let id = manager.start_operation();
            Some((manager, id))
        } else { None };
        let soniox = if use_soniox {
            let manager = SonioxSttManager::new(&app).map_err(|e| e.to_string())?;
            let id = manager.start_operation();
            Some((manager, id))
        } else { None };
        let deepgram = if use_deepgram {
            let manager = DeepgramSttManager::new(&app).map_err(|e| e.to_string())?;
            let id = manager.start_operation();
            Some((manager, id))
        } else { None };
        let local = use_local.then(|| Arc::clone(app.state::<Arc<TranscriptionManager>>().inner()));
        let local_guard = local.as_ref().map(|manager| manager.begin_file_transcription_operation());
        let operation = Arc::new(FileOperation {
            cancelled: AtomicBool::new(false), remote, soniox, deepgram, local,
        });
        *active = Some(Arc::clone(&operation));
        FileOperationGuard { operation, local_guard }
    };
    *notice_generation = Some(crate::notices::begin_next(&app, "file"));
    let file_operation = &file_operation_guard.operation;
    if use_local {
        let local_model_id = model_override
            .as_deref()
            .unwrap_or(settings.selected_model.as_str())
            .to_string();
        file_operation.ensure_active()?;
        let download_app = app.clone();
        // Downloads are shared with dictation and other files. Cancel this
        // conversion's wait without dropping the download worker or its guard.
        let mut download = tauri::async_runtime::spawn(async move {
            crate::commands::models::ensure_local_model_downloaded_for_use(
                &download_app,
                &local_model_id,
            )
            .await
        });
        loop {
            file_operation.ensure_active()?;
            tokio::select! {
                result = &mut download => {
                    file_operation.ensure_active()?;
                    result.map_err(|error| format!("Model download task failed: {error}"))??;
                    break;
                }
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }
    let gemini_config = if is_gemini {
        let os_locale = crate::input_source::get_language_from_input_source();
        let config = crate::gemini_config::resolve_effective_config(
            &settings,
            profile,
            crate::gemini_config::GeminiWorkflow::File {
                word_timestamps: needs_segments,
            },
            os_locale.as_deref(),
        )?;
        let source_duration = probe_audio_duration_off_thread(&path).await?;
        crate::gemini_config::validate_duration(source_duration, &config)?;
        if config.route == crate::gemini_config::GeminiRoute::GoogleDirect {
            crate::managers::remote_stt::validate_google_gemini_inline_request_duration(
                source_duration,
                settings.llm_stt_audio_compression,
                &config,
            )?;
        }
        Some(config)
    } else {
        None
    };
    if use_remote && crate::settings::is_astra_remote_stt(&settings.remote_stt) {
        // Astra rejects long audio only after a full decode; fail early when the length is cheaply known.
        let limit = crate::managers::astra_stt::MAX_AUDIO_SECS as f64;
        if probe_audio_duration_off_thread(&path).await.is_ok_and(|duration| duration > limit) {
            return Err(format!(
                "Astra accepts recordings up to {}. This file is longer; split it or use another model.",
                crate::managers::astra_stt::MAX_AUDIO_LABEL
            ));
        }
    }
    if use_remote && crate::settings::is_gemini_llm_remote_stt(&settings.remote_stt) {
        let limit = crate::managers::gemini_llm_stt::MAX_AUDIO_SECS as f64;
        if probe_audio_duration_off_thread(&path).await.is_ok_and(|duration| duration > limit) {
            return Err(format!(
                "Gemini Neon/Helium accept recordings up to {}. This file is longer; split it or use another model.",
                crate::managers::gemini_llm_stt::MAX_AUDIO_LABEL
            ));
        }
    }
    file_operation.ensure_active()?;
    let samples = if use_deepgram {
        Vec::new()
    } else {
        if use_local {
            ensure_file_transcription_not_cancelled(&app)?;
        }
        let decoded = {
            let (path, operation) = (path.clone(), Arc::clone(file_operation));
            run_media_task(move || decode_audio_file(&path, &|| operation.is_cancelled())).await
        };
        file_operation.ensure_active()?;
        if use_local {
            ensure_file_transcription_not_cancelled(&app)?;
        }
        let samples = decoded.map_err(|e| {
            error!("Failed to decode audio file: {}", e);
            format!("Failed to decode audio file: {}", e)
        })?;

        if samples.is_empty() {
            return Err("Audio file contains no audio data".to_string());
        }

        debug!("Decoded {} samples from audio file", samples.len());
        samples
    };
    let deepgram_audio_bytes = if use_deepgram {
        let multichannel = deepgram_options_override
            .as_ref()
            .and_then(|options| options.multichannel)
            .unwrap_or(settings.file_deepgram_multichannel.unwrap_or(false));
        let (path, extension) = (path.clone(), extension.clone());
        let operation = Arc::clone(file_operation);
        let bytes = run_media_task(move || {
            if upload_needs_audio_extraction(&path, &extension) {
                encode_container_audio_for_upload(&path, multichannel, &|| operation.is_cancelled())
                    .map_err(|e| format!("Failed to extract audio: {}", e))
            } else {
                std::fs::read(&path).map_err(|e| {
                    error!("Failed to read audio file for Deepgram: {}", e);
                    format!("Failed to read audio file: {}", e)
                })
            }
        })
        .await;
        file_operation.ensure_active()?;
        Some(bytes?)
    } else {
        None
    };

    let mut local_execution_meta = None;
    file_operation.ensure_active()?;
    let (transcription_text, segments) = if use_remote {
        // Remote STT; timestamp-capable models can also return subtitle segments.
        let (remote_manager, operation_id) = file_operation.remote.as_ref().expect("remote file operation");
        let operation_id = *operation_id;

        let translate_to_english =
            crate::managers::remote_stt::resolve_effective_translate_to_english(
                &settings,
                profile,
            );

        // Determine language: use profile setting if available, otherwise global setting
        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        let prompt = crate::settings::resolve_remote_stt_prompt_with_custom_words(
            &settings,
            profile,
            Some(apply_custom_words_enabled),
        );

        if let Some(config) = gemini_config.as_ref() {
            crate::gemini_config::validate_duration(samples.len() as f64 / 16_000.0, config)?;
        }

        let transcript = remote_manager
            .transcribe_file_with_operation_and_custom_words(
                operation_id,
                &settings.remote_stt,
                &samples,
                prompt,
                Some(language.clone()),
                translate_to_english,
                needs_segments,
                gemini_config.clone(),
                Some(apply_custom_words_enabled),
            )
            .await
            .map_err(|e| format!("Remote transcription failed: {}", e))?;

        if is_gemini && needs_segments {
            require_complete_gemini_timestamps(&transcript)?;
        }
        if gemini_config
            .as_ref()
            .is_some_and(|config| config.diarization)
        {
            require_complete_gemini_diarization(&transcript)?;
        }

        let output_language = OutputLanguageEvidence::from_requested_language(
            Some(language.as_str()),
            translate_to_english,
        );
        let output_language =
            resolved_output_language_for_text(&settings, &transcript.text, output_language);
        let (corrected, diarized_segments, new_speaker_session) = if gemini_config
            .as_ref()
            .is_some_and(|config| config.diarization)
        {
            if matches!(format, OutputFormat::Text) {
                if let Some((rendered_text, session)) = build_diarized_text_output(
                    DiarizedTranscriptProvider::Gemini,
                    transcript.speaker_blocks.clone(),
                    &format,
                    save_to_file,
                    &settings,
                    should_apply_custom_words,
                    &output_language,
                )? {
                    (rendered_text, None, session)
                } else {
                    (
                        apply_transcription_post_processing(
                            transcript.text,
                            &settings,
                            should_apply_custom_words,
                            &output_language,
                        ),
                        None,
                        None,
                    )
                }
            } else {
                let raw_words = transcript
                    .annotated_words
                    .iter()
                    .map(|word| RawDiarizedTranscriptWord {
                        speaker_key: word.speaker.clone(),
                        default_name: word.speaker.clone(),
                        text: word.text.clone(),
                        start: word.start,
                        end: word.end,
                    })
                    .collect();
                if let Some((rendered_text, subtitle_segments, session)) =
                    build_gemini_diarized_output(
                        raw_words,
                        &format,
                        save_to_file,
                        &settings,
                        should_apply_custom_words,
                        &output_language,
                    )?
                {
                    (rendered_text, subtitle_segments, session)
                } else {
                    (
                        apply_transcription_post_processing(
                            transcript.text,
                            &settings,
                            should_apply_custom_words,
                            &output_language,
                        ),
                        None,
                        None,
                    )
                }
            }
        } else {
            (
                apply_transcription_post_processing(
                    transcript.text,
                    &settings,
                    should_apply_custom_words,
                    &output_language,
                ),
                None,
                None,
            )
        };
        speaker_session = new_speaker_session;

        let segs = if needs_segments {
            if let Some(diarized_segments) = diarized_segments {
                Some(diarized_segments)
            } else {
                let remote_provider_label = if settings.remote_stt.provider_preset
                    == crate::url_security::REMOTE_STT_PRESET_ELEVENLABS
                {
                    "ElevenLabs"
                } else {
                    "the selected remote model"
                };
                Some(post_process_remote_segments(
                    require_remote_segments(
                        transcript.segments,
                        &corrected,
                        remote_provider_label,
                    )?,
                    &settings,
                    should_apply_custom_words,
                    &output_language,
                ))
            }
        } else {
            None
        };

        (corrected, segs)
    } else if use_soniox {
        // Soniox remote STT - currently doesn't support segments
        let (soniox_manager, operation_id) = file_operation.soniox.as_ref().expect("Soniox file operation");
        let operation_id = *operation_id;
        let selected_soniox_model = settings.soniox_model.trim();
        let selected_model_for_message = if selected_soniox_model.is_empty() {
            "(empty)"
        } else {
            selected_soniox_model
        };

        if selected_soniox_model != SONIOX_LATEST_ASYNC_MODEL {
            info_message = Some(format!(
                "Soniox API detected. We are auto switching for the following model: {}. Selected model was '{}'. Reason: Transcribe File uses Soniox async endpoint (/v1/transcriptions), and latest-only mode enforces the latest async model.",
                SONIOX_LATEST_ASYNC_MODEL, selected_model_for_message
            ));
        }

        // Determine language: use profile setting if available, otherwise global setting
        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        let soniox_options_override = soniox_options_override.unwrap_or_default();
        let language_hints =
            normalize_soniox_language_hints(soniox_options_override.language_hints.clone())
                .or_else(|| {
                    normalize_soniox_language_hints(Some(
                        settings
                            .file_soniox_language_hints
                            .clone()
                            .unwrap_or_else(|| settings.soniox_language_hints.clone()),
                    ))
                });
        let enable_speaker_diarization = soniox_options_override
            .enable_speaker_diarization
            .unwrap_or_else(|| {
                settings
                    .file_soniox_enable_speaker_diarization
                    .unwrap_or(settings.soniox_enable_speaker_diarization)
            });
        let enable_language_identification = soniox_options_override
            .enable_language_identification
            .unwrap_or_else(|| {
                settings
                    .file_soniox_enable_language_identification
                    .unwrap_or(settings.soniox_enable_language_identification)
            });
        let language_hints_strict = profile
            .and_then(|p| p.soniox_language_hints_strict)
            .unwrap_or(settings.soniox_language_hints_strict);
        let soniox_options = SonioxAsyncTranscriptionOptions {
            language_hints,
            context: crate::settings::resolve_soniox_context(profile, &settings),
            enable_speaker_diarization: Some(enable_speaker_diarization),
            enable_language_identification: Some(enable_language_identification),
        };

        let api_key = crate::secure_keys::get_soniox_api_key();

        let transcript = soniox_manager
            .transcribe_file_async_with_strict(
                Some(operation_id),
                &api_key,
                SONIOX_LATEST_ASYNC_MODEL,
                settings.soniox_timeout_seconds,
                &samples,
                Some(language.as_str()),
                soniox_options,
                language_hints_strict,
            )
            .await
            .map_err(|e| format!("Soniox transcription failed: {}", e))?;

        if soniox_manager.is_cancelled(operation_id) {
            return Err("Soniox transcription was cancelled".to_string());
        }

        let timed_segments = if needs_segments {
            timed_tokens_to_subtitle_segments(&transcript.timed_tokens)
        } else {
            Vec::new()
        };
        // Soniox requests can produce multiple languages. Only homogeneous
        // per-token provider language metadata proves a single output language.
        let output_language = transcript.output_language.as_ref()
            .map(|language| OutputLanguageEvidence::ModelDetected(language.clone()))
            .unwrap_or(OutputLanguageEvidence::Multilingual);
        let output_language =
            resolved_output_language_for_text(&settings, &transcript.text, output_language);

        let (corrected, new_speaker_session) = if let Some((rendered_text, session)) =
            build_diarized_text_output(
                DiarizedTranscriptProvider::Soniox,
                transcript.speaker_blocks,
                &format,
                save_to_file,
                &settings,
                should_apply_custom_words,
                &output_language,
            )? {
            (rendered_text, session)
        } else {
            (
                apply_transcription_post_processing(
                    transcript.text,
                    &settings,
                    should_apply_custom_words,
                    &output_language,
                ),
                None,
            )
        };
        speaker_session = new_speaker_session;

        let segs = if needs_segments {
            Some(post_process_remote_segments(
                require_remote_segments(timed_segments, &corrected, "Soniox")?,
                &settings,
                should_apply_custom_words,
                &output_language,
            ))
        } else {
            None
        };

        (corrected, segs)
    } else if use_deepgram {
        let (deepgram_manager, operation_id) = file_operation.deepgram.as_ref().expect("Deepgram file operation");
        let operation_id = *operation_id;

        let language = profile
            .as_ref()
            .map(|p| p.language.clone())
            .unwrap_or_else(|| settings.selected_language.clone());

        let api_key = crate::secure_keys::get_deepgram_api_key();

        let deepgram_options = DeepgramTranscriptionOptions {
            interim_results: Some(settings.deepgram_interim_results),
            smart_format: Some(settings.deepgram_smart_format),
            diarize: Some(
                deepgram_options_override
                    .as_ref()
                    .and_then(|options| options.diarize)
                    .unwrap_or_else(|| {
                        settings
                            .file_deepgram_diarize
                            .unwrap_or(settings.deepgram_diarize)
                    }),
            ),
            multichannel: Some(
                deepgram_options_override
                    .as_ref()
                    .and_then(|options| options.multichannel)
                    .unwrap_or(settings.file_deepgram_multichannel.unwrap_or(false)),
            ),
        };
        let audio_bytes = deepgram_audio_bytes
            .as_deref()
            .ok_or_else(|| "Deepgram audio payload is missing".to_string())?;

        let transcript = deepgram_manager
            .transcribe_prerecorded_bytes(
                Some(operation_id),
                &api_key,
                &settings.deepgram_model,
                settings.deepgram_timeout_seconds,
                audio_bytes,
                Some(language.as_str()),
                deepgram_options,
            )
            .await
            .map_err(|e| format!("Deepgram transcription failed: {}", e))?;

        if deepgram_manager.is_cancelled(operation_id) {
            return Err("Deepgram transcription was cancelled".to_string());
        }

        let timed_segments = if needs_segments {
            timed_tokens_to_subtitle_segments(&transcript.timed_tokens)
        } else {
            Vec::new()
        };
        let output_language =
            OutputLanguageEvidence::from_requested_language(Some(language.as_str()), false);
        let output_language =
            resolved_output_language_for_text(&settings, &transcript.text, output_language);

        let (corrected, new_speaker_session) = if let Some((rendered_text, session)) =
            build_diarized_text_output(
                DiarizedTranscriptProvider::Deepgram,
                transcript.speaker_blocks,
                &format,
                save_to_file,
                &settings,
                should_apply_custom_words,
                &output_language,
            )? {
            (rendered_text, session)
        } else {
            (
                apply_transcription_post_processing(
                    transcript.text,
                    &settings,
                    should_apply_custom_words,
                    &output_language,
                ),
                None,
            )
        };
        speaker_session = new_speaker_session;

        let segs = if needs_segments {
            Some(post_process_remote_segments(
                require_remote_segments(timed_segments, &corrected, "Deepgram")?,
                &settings,
                should_apply_custom_words,
                &output_language,
            ))
        } else {
            None
        };

        (corrected, segs)
    } else {
        // Local transcription with segment support
        let tm = app.state::<Arc<TranscriptionManager>>();
        let loaded_model_before_override = tm.get_current_model();
        let override_changed_loaded_model = model_override
            .as_ref()
            .is_some_and(|model_id| loaded_model_before_override.as_deref() != Some(model_id));
        let mut loaded_override = None;

        // If override is provided, load that model first
        if let Some(model_id) = &model_override {
            info!("Using override model: {}", model_id);
            // First check if it's already the current one
            if override_changed_loaded_model {
                let (load_result_rx, load_decision_tx) = tm
                    .initiate_file_transcription_override_model_load(model_id.clone());
                let load_result = loop {
                    if tm.is_file_transcription_cancel_requested() {
                        let _ =
                            load_decision_tx.send(FileTranscriptionOverrideLoadDecision::Restore);
                        release_after_override_loader(
                            file_operation_guard,
                            load_result_rx,
                            OVERRIDE_LOADER_RELEASE_LIMIT,
                        );
                        return Err(FILE_TRANSCRIPTION_CANCELLED_MESSAGE.to_string());
                    }

                    match load_result_rx.recv_timeout(FILE_TRANSCRIPTION_MODEL_LOAD_POLL_INTERVAL) {
                        Ok(result) => break result,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            break Err("Override model loader stopped before reporting a result"
                                .to_string());
                        }
                    }
                };

                loaded_override = Some(load_result?);
                if tm.is_file_transcription_cancel_requested() {
                    let _ = load_decision_tx.send(FileTranscriptionOverrideLoadDecision::Restore);
                    release_after_override_loader(
                        file_operation_guard,
                        load_result_rx,
                        OVERRIDE_LOADER_RELEASE_LIMIT,
                    );
                    return Err(FILE_TRANSCRIPTION_CANCELLED_MESSAGE.to_string());
                }
                load_decision_tx
                    .send(FileTranscriptionOverrideLoadDecision::Keep)
                    .map_err(|_| {
                        "Override model loader stopped before accepting the loaded model"
                            .to_string()
                    })?;
            }
        } else {
            // Ensure default model is loaded before transcription
            tm.initiate_model_load();
        }

        let transcription_model_id = model_override
            .as_deref()
            .unwrap_or(&settings.selected_model);
        let (spoken_languages, detection_mode, detection_window_secs) = profile.as_ref()
            .map(|p| (p.spoken_languages.as_slice(), p.language_detection, p.language_detection_window_secs))
            .unwrap_or((&settings.spoken_languages, settings.language_detection, settings.language_detection_window_secs));
        let result = if needs_segments {
            if let Some(p) = &profile {
                tm.transcribe_file_with_segments(
                    samples,
                    Some(&p.language),
                    Some(p.translate_to_english),
                    crate::settings::resolve_stt_prompt(
                        Some(p),
                        &settings.transcription_prompts,
                        transcription_model_id,
                    ),
                    apply_custom_words_enabled,
                    Some(settings.chinese_script),
                    spoken_languages,
                    detection_mode,
                    detection_window_secs,
                )
                .map_err(|e| format!("Local transcription failed: {}", e))
            } else {
                tm.transcribe_file_with_segments(
                    samples,
                    None,
                    None,
                    None,
                    apply_custom_words_enabled,
                    Some(settings.chinese_script),
                    spoken_languages,
                    detection_mode,
                    detection_window_secs,
                )
                .map_err(|e| format!("Local transcription failed: {}", e))
            }
        } else {
            let text_result = if let Some(p) = &profile {
                tm.transcribe_file_text(
                    samples,
                    Some(&p.language),
                    Some(p.translate_to_english),
                    crate::settings::resolve_stt_prompt(
                        Some(p),
                        &settings.transcription_prompts,
                        transcription_model_id,
                    ),
                    apply_custom_words_enabled,
                    Some(settings.chinese_script),
                    spoken_languages,
                    detection_mode,
                    detection_window_secs,
                )
                .map_err(|e| format!("Local transcription failed: {}", e))
            } else {
                tm.transcribe_file_text(samples, None, None, None, apply_custom_words_enabled, Some(settings.chinese_script), spoken_languages, detection_mode, detection_window_secs)
                    .map_err(|e| format!("Local transcription failed: {}", e))
            };
            text_result.map(|(text, meta)| (text, None, meta))
        };

        if let Some(loaded_override) = loaded_override {
            // The transcript is already finished; a failed restore must not lose it.
            if let Err(error) = tm.finish_file_transcription_model_override(loaded_override) {
                log::warn!("{error}");
                if result.is_ok() {
                    append_info_message(&mut info_message, error);
                }
            }
        }

        let (text, segs, meta) = result?;
        local_execution_meta = Some(meta);
        (text, segs)
    };

    if let Some(meta) = local_execution_meta
        .as_ref()
        .filter(|meta| meta.used_vad_chunking)
    {
        append_info_message(
            &mut info_message,
            format!(
                "Smart chunking used for local file transcription: {} chunks (max {:.2} min per chunk).",
                meta.chunk_count,
                settings.file_transcription_chunking_max_minutes.max(0.25)
            ),
        );
    }

    // Format the output based on requested format
    let output_text = match format {
        OutputFormat::Text => {
            apply_output_whitespace_policy_for_settings(&transcription_text, &settings)
        }
        OutputFormat::Srt => {
            let segs = segments.as_ref().ok_or_else(|| {
                "Transcription completed without timestamps required for SRT output.".to_string()
            })?;
            if segs.is_empty() {
                return Err(
                    "Transcription completed without valid timestamps required for SRT output. No empty subtitle file was created."
                        .to_string(),
                );
            }
            segments_to_srt(segs)
        }
        OutputFormat::Vtt => {
            let segs = segments.as_ref().ok_or_else(|| {
                "Transcription completed without timestamps required for VTT output.".to_string()
            })?;
            if segs.is_empty() {
                return Err(
                    "Transcription completed without valid timestamps required for VTT output. No empty subtitle file was created."
                        .to_string(),
                );
            }
            segments_to_vtt(segs)
        }
    };

    info!(
        "Transcription completed: {} characters (format: {:?}) in {}",
        output_text.len(),
        format,
        format_elapsed(transcription_started_at.elapsed())
    );

    append_info_message(
        &mut info_message,
        format!(
            "Benchmark: file transcription completed in {}.",
            format_elapsed(transcription_started_at.elapsed())
        ),
    );

    // Save to file if requested
    file_operation.ensure_active()?;
    let (saved_file_path, save_error) = if save_to_file {
        save_outcome(get_output_file_path(&path, format).and_then(|preferred_output_path| {
            save_transcription_without_overwrite(&preferred_output_path, output_text.as_bytes())
        }))
    } else {
        (None, None)
    };
    let chunking_trace = local_execution_meta
        .as_ref()
        .and_then(|meta| (!meta.chunking_trace.is_empty()).then(|| meta.chunking_trace.clone()));

    Ok(FileTranscriptionResult {
        text: output_text,
        saved_file_path,
        save_error,
        segments,
        info_message,
        chunking_trace,
        speaker_session,
    })
}

fn append_info_message(info_message: &mut Option<String>, next_message: String) {
    match info_message {
        Some(existing) if !existing.is_empty() => {
            existing.push_str("\n");
            existing.push_str(&next_message);
        }
        _ => {
            *info_message = Some(next_message);
        }
    }
}

fn format_elapsed(elapsed: std::time::Duration) -> String {
    let total_ms = elapsed.as_millis();
    if total_ms < 1_000 {
        return format!("{} ms", total_ms);
    }

    let seconds = elapsed.as_secs_f64();
    format!("{seconds:.2} s")
}

fn apply_transcription_post_processing(
    text: String,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> String {
    let text = crate::chinese_script::convert_with_evidence(&text, settings, output_language, &[]);
    let corrected = if should_apply_custom_words {
        apply_custom_words(
            &text,
            &settings.custom_words,
            settings.word_correction_threshold,
            settings.custom_words_ngram_enabled,
        )
    } else {
        text
    };

    clean_transcription_output(
        &corrected,
        output_language,
        &[],
        &settings.custom_filler_words,
        settings.filler_word_filter_enabled,
    )
}

fn resolved_output_language_for_text(
    settings: &AppSettings,
    text: &str,
    evidence: OutputLanguageEvidence,
) -> OutputLanguageEvidence {
    if evidence == OutputLanguageEvidence::Unknown
        && (settings.chinese_script != crate::settings::ChineseScript::AsTranscribed
            || (settings.filler_word_filter_enabled && settings.custom_filler_words.is_none()))
    {
        if let Some(language) = detect_output_language(text, &[]) {
            return OutputLanguageEvidence::TextDetected(language);
        }
    }
    evidence
}

fn apply_transcription_post_processing_to_blocks(
    blocks: Vec<DiarizedTranscriptBlock>,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> Vec<DiarizedTranscriptBlock> {
    let mut processed_blocks: Vec<DiarizedTranscriptBlock> = Vec::new();

    for block in blocks {
        let text = apply_transcription_post_processing(
            block.text,
            settings,
            should_apply_custom_words,
            output_language,
        );
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(last_block) = processed_blocks.last_mut() {
            if last_block.speaker_id == block.speaker_id {
                if !last_block.text.is_empty() {
                    last_block.text.push(' ');
                }
                last_block.text.push_str(trimmed);
                continue;
            }
        }

        processed_blocks.push(DiarizedTranscriptBlock {
            speaker_id: block.speaker_id,
            default_name: block.default_name,
            text: trimmed.to_string(),
        });
    }

    processed_blocks
}

fn apply_transcription_post_processing_to_diarized_segments(
    segments: Vec<DiarizedSubtitleSegment>,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> Vec<DiarizedSubtitleSegment> {
    segments
        .into_iter()
        .filter_map(|mut segment| {
            segment.text = apply_transcription_post_processing(
                segment.text,
                settings,
                should_apply_custom_words,
                output_language,
            );
            (!segment.text.trim().is_empty()).then_some(segment)
        })
        .collect()
}

fn build_gemini_diarized_output(
    raw_words: Vec<RawDiarizedTranscriptWord>,
    format: &OutputFormat,
    save_to_file: bool,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> Result<
    Option<(
        String,
        Option<Vec<SubtitleSegment>>,
        Option<FileTranscriptionSpeakerSession>,
    )>,
    String,
> {
    let (normalized_blocks, subtitle_segments) = normalize_raw_diarized_words(raw_words);
    if normalized_blocks.is_empty() {
        return Ok(None);
    }

    let combined_text = normalized_blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let output_language =
        resolved_output_language_for_text(settings, &combined_text, output_language.clone());
    let processed_blocks = apply_transcription_post_processing_to_blocks(
        normalized_blocks,
        settings,
        should_apply_custom_words,
        &output_language,
    );
    let processed_subtitle_segments = apply_transcription_post_processing_to_diarized_segments(
        subtitle_segments,
        settings,
        should_apply_custom_words,
        &output_language,
    );
    if processed_blocks.is_empty() {
        return Ok(None);
    }

    let labelled_segments = matches!(format, OutputFormat::Srt | OutputFormat::Vtt)
        .then(|| render_diarized_subtitle_segments(&processed_subtitle_segments, &[]));
    let rendered_text = match format {
        OutputFormat::Text => render_diarized_transcript(&processed_blocks, &[]),
        OutputFormat::Srt => segments_to_srt(labelled_segments.as_deref().unwrap_or_default()),
        OutputFormat::Vtt => segments_to_vtt(labelled_segments.as_deref().unwrap_or_default()),
    };
    let session = if save_to_file {
        None
    } else {
        create_diarized_transcript_session(
            DiarizedTranscriptProvider::Gemini,
            processed_blocks,
            *format,
            processed_subtitle_segments,
        )?
        .map(|(session, _)| session)
    };

    Ok(Some((rendered_text, labelled_segments, session)))
}

fn build_diarized_text_output(
    provider: DiarizedTranscriptProvider,
    raw_blocks: Vec<RawSpeakerBlock>,
    format: &OutputFormat,
    save_to_file: bool,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> Result<Option<(String, Option<FileTranscriptionSpeakerSession>)>, String> {
    if !matches!(format, OutputFormat::Text) {
        return Ok(None);
    }

    let normalized_blocks = normalize_raw_speaker_blocks(raw_blocks);
    if normalized_blocks.is_empty() {
        return Ok(None);
    }

    let combined_text = normalized_blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let output_language =
        resolved_output_language_for_text(settings, &combined_text, output_language.clone());

    let processed_blocks = apply_transcription_post_processing_to_blocks(
        normalized_blocks,
        settings,
        should_apply_custom_words,
        &output_language,
    );
    if processed_blocks.is_empty() {
        return Ok(None);
    }

    let rendered_text = render_diarized_transcript(&processed_blocks, &[]);
    let session = if save_to_file {
        None
    } else {
        create_diarized_transcript_session(
            provider,
            processed_blocks,
            OutputFormat::Text,
            Vec::new(),
        )?
        .map(|(session, _)| session)
    };

    Ok(Some((rendered_text, session)))
}

fn require_remote_segments(
    segments: Vec<SubtitleSegment>,
    transcript_text: &str,
    provider: &str,
) -> Result<Vec<SubtitleSegment>, String> {
    if !transcript_text.trim().is_empty() && segments.is_empty() {
        return Err(format!(
            "{provider} returned transcript text without timestamps. Select Text output instead of SRT/VTT."
        ));
    }
    Ok(segments)
}

fn normalized_coverage_text(text: &str) -> String {
    let normalized = text
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if normalized.is_empty() {
        text.split_whitespace().collect::<String>()
    } else {
        normalized
    }
}

fn transcript_coverage_matches(transcript_text: &str, annotated_text: &str) -> bool {
    normalized_coverage_text(transcript_text) == normalized_coverage_text(annotated_text)
}

fn require_complete_gemini_timestamps(
    transcript: &RemoteFileTranscription,
) -> Result<(), String> {
    if transcript.text.trim().is_empty() {
        return Err(
            "Gemini returned no transcript text for subtitle output. Select Text output or try the transcription again."
                .to_string(),
        );
    }
    let timed_text = transcript
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if transcript.segments.is_empty()
        || !transcript_coverage_matches(&transcript.text, &timed_text)
    {
        return Err(
            "Gemini returned incomplete or invalid word timestamps. No SRT/VTT file was created; select Text output or try the transcription again."
                .to_string(),
        );
    }
    Ok(())
}

fn require_complete_gemini_diarization(
    transcript: &RemoteFileTranscription,
) -> Result<(), String> {
    if transcript.text.trim().is_empty() {
        return Err("Gemini returned no transcript text for speaker diarization.".to_string());
    }
    let diarized_text = transcript
        .speaker_blocks
        .iter()
        .map(|block| block.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if transcript.speaker_blocks.is_empty()
        || !transcript_coverage_matches(&transcript.text, &diarized_text)
    {
        return Err(
            "Gemini returned incomplete speaker annotations. The full transcript was preserved by rejecting the partial diarized result; disable diarization or try again."
                .to_string(),
        );
    }
    Ok(())
}

fn post_process_remote_segments(
    segments: Vec<SubtitleSegment>,
    settings: &AppSettings,
    should_apply_custom_words: bool,
    output_language: &OutputLanguageEvidence,
) -> Vec<SubtitleSegment> {
    segments
        .into_iter()
        .filter_map(|mut segment| {
            segment.text = crate::chinese_script::convert_with_evidence(
                &segment.text, settings, output_language, &[],
            );
            if should_apply_custom_words {
                segment.text = apply_custom_words(
                    &segment.text,
                    &settings.custom_words,
                    settings.word_correction_threshold,
                    settings.custom_words_ngram_enabled,
                );
            }
            segment.text = clean_transcription_output(
                &segment.text,
                output_language,
                &[],
                &settings.custom_filler_words,
                settings.filler_word_filter_enabled,
            );
            (!segment.text.trim().is_empty()).then_some(segment)
        })
        .collect()
}

fn normalize_soniox_language_hints(hints: Option<Vec<String>>) -> Option<Vec<String>> {
    let hints = hints?;
    let normalized_hints = crate::language_resolver::normalize_soniox_hint_list(hints);
    if !normalized_hints.rejected.is_empty() {
        log::warn!(
            "Ignoring unsupported Soniox file language hints: {}",
            normalized_hints.rejected.join(", ")
        );
    }

    if normalized_hints.normalized.is_empty() {
        None
    } else {
        Some(normalized_hints.normalized)
    }
}

/// Runs blocking media work off the async threads. A decoder that panics on a
/// damaged file becomes an error.
async fn run_media_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(task).await.unwrap_or_else(|error| {
        error!("Media task failed: {error}");
        Err(DAMAGED_MEDIA_MESSAGE.to_string())
    })
}

async fn probe_audio_duration_off_thread(path: &Path) -> Result<f64, String> {
    let path = path.to_path_buf();
    run_media_task(move || probe_audio_duration(&path)).await
}

/// Ends the input with an error soon after the user cancels.
fn until_cancelled<'a>(
    input: impl Iterator<Item = Result<f32, String>> + 'a,
    is_cancelled: &'a dyn Fn() -> bool,
) -> impl Iterator<Item = Result<f32, String>> + 'a {
    let mut count = 0_u32;
    input.map(move |sample| {
        count = count.wrapping_add(1);
        if count % 65_536 == 0 && is_cancelled() {
            return Err(FILE_TRANSCRIPTION_CANCELLED_MESSAGE.to_string());
        }
        sample
    })
}

/// Length of an audio file in seconds, without decoding all of it.
fn probe_audio_duration(path: &PathBuf) -> Result<f64, String> {
    use rodio::Source;
    use std::fs::File;
    use std::io::BufReader;

    if container::is_container_extension(&lowercase_extension(path)) {
        let probed = container::probe_container_audio(path)?;
        if let Some(sample_rate) = probed.sample_rate {
            validate_audio_sample_rate(sample_rate)?;
        }
        return probed.duration.ok_or_else(|| {
            "The audio duration could not be determined safely before decoding. Convert the file to WAV and try again.".to_string()
        });
    }

    if let Some(source) = crate::audio_toolkit::audio::opus::OpusInput::open(path)? {
        return source.duration.ok_or_else(|| {
            "The Opus audio duration could not be determined safely before decoding. Convert the file to WAV and try again.".to_string()
        });
    }

    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_lowercase())
        .unwrap_or_default();

    if extension == "wav" {
        let reader = hound::WavReader::open(path)
            .map_err(|error| format!("Failed to inspect WAV file: {error}"))?;
        let sample_rate = reader.spec().sample_rate;
        validate_audio_sample_rate(sample_rate)?;
        return Ok(reader.duration() as f64 / sample_rate as f64);
    }

    check_media_file(path, Depth::Headers)?;
    let file = File::open(path).map_err(|error| format!("Failed to open file: {error}"))?;
    let byte_len = file
        .metadata()
        .map_err(|error| format!("Failed to read file metadata: {error}"))?
        .len();
    let reader = BufReader::new(file);
    let mut decoder_builder = rodio::Decoder::builder()
        .with_data(reader)
        .with_byte_len(byte_len)
        .with_seekable(true);
    if !extension.is_empty() {
        decoder_builder = decoder_builder.with_hint(&extension);
    }
    if let Some(mime_type) = audio_mime_type_for_extension(&extension) {
        decoder_builder = decoder_builder.with_mime_type(mime_type);
    }
    let source = decoder_builder
        .build()
        .map_err(|error| format!("Failed to inspect audio file: {error}"))?;
    validate_audio_sample_rate(source.sample_rate())?;
    source.total_duration().map(|duration| duration.as_secs_f64()).ok_or_else(|| {
        "The audio duration could not be determined safely before decoding. Convert the file to WAV and try again."
            .to_string()
    })
}

/// Retain a completed file transcript and a private audio copy in History.
#[tauri::command]
#[specta::specta]
pub async fn save_file_transcription_to_history(
    app: AppHandle,
    file_path: String,
    text: String,
) -> Result<(), String> {
    let path = PathBuf::from(file_path);
    let extension = path.extension().and_then(|value| value.to_str())
        .unwrap_or_default().to_lowercase();
    if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
        return Err("Unsupported file format".to_string());
    }
    let title = path.file_name().and_then(|value| value.to_str())
        .unwrap_or("Imported audio").to_string();
    let history = Arc::clone(&app.state::<Arc<crate::managers::history::HistoryManager>>());
    tauri::async_runtime::spawn_blocking(move || {
        let samples = decode_audio_for_history(&path)?;
        history.save_imported_transcription(&samples, &title, &text)
            .map(|_| ())
            .map_err(|error| format!("Could not save to History: {error}"))
    }).await.map_err(|error| format!("History import failed: {error}"))?
}

/// Decode incrementally so a History copy never holds the full high-rate,
/// multi-channel input alongside its 16 kHz mono output.
fn decode_audio_for_history(path: &PathBuf) -> Result<Vec<f32>, String> {
    use rodio::Source;
    use std::fs::File;
    use std::io::BufReader;

    if container::is_container_extension(&lowercase_extension(path)) {
        return decode_container_audio(path, &|| false);
    }

    if let Some(source) = crate::audio_toolkit::audio::opus::OpusInput::open(path)? {
        let channels = source.channels;
        return resample_history_input(source, crate::audio_toolkit::audio::opus::SAMPLE_RATE, channels);
    }

    let extension = path.extension().and_then(|value| value.to_str())
        .unwrap_or_default().to_lowercase();
    if extension == "wav" {
        let reader = hound::WavReader::open(path)
            .map_err(|error| format!("Failed to open WAV file: {error}"))?;
        let spec = reader.spec();
        return match spec.sample_format {
            hound::SampleFormat::Int => {
                if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                    return Err("Unsupported WAV sample width".to_string());
                }
                let max = (1_i64 << (spec.bits_per_sample - 1)) as f32;
                resample_history_input(reader.into_samples::<i32>().map(move |sample| {
                    sample.map(|value| value as f32 / max).map_err(|error| error.to_string())
                }), spec.sample_rate, spec.channels as usize)
            }
            hound::SampleFormat::Float => resample_history_input(
                reader.into_samples::<f32>().map(|sample| sample.map_err(|error| error.to_string())),
                spec.sample_rate, spec.channels as usize,
            ),
        };
    }

    check_media_file(path, Depth::Headers)?;
    let file = File::open(path).map_err(|error| format!("Failed to open file: {error}"))?;
    let byte_len = file.metadata().map_err(|error| format!("Failed to read file metadata: {error}"))?.len();
    let mut builder = rodio::Decoder::builder().with_data(BufReader::new(file))
        .with_byte_len(byte_len).with_seekable(true);
    if !extension.is_empty() { builder = builder.with_hint(&extension); }
    if let Some(mime) = audio_mime_type_for_extension(&extension) { builder = builder.with_mime_type(mime); }
    let source = builder.build().map_err(|error| format!("Failed to decode audio: {error}"))?;
    let sample_rate = source.sample_rate();
    let channels = source.channels() as usize;
    resample_history_input(source.map(Ok), sample_rate, channels)
}

fn resample_history_input(
    input: impl Iterator<Item = Result<f32, String>>,
    sample_rate: u32,
    channels: usize,
) -> Result<Vec<f32>, String> {
    use rubato::{FftFixedIn, Resampler};
    validate_audio_sample_rate(sample_rate)?;
    if channels == 0 { return Err("Audio has no channels".to_string()); }
    const TARGET_RATE: usize = 16_000;
    const CHUNK_SIZE: usize = 1024;
    let mut resampler = if sample_rate as usize == TARGET_RATE {
        None
    } else {
        Some(FftFixedIn::<f32>::new(sample_rate as usize, TARGET_RATE, CHUNK_SIZE, 1, 1)
            .map_err(|error| format!("Failed to create resampler: {error}"))?)
    };
    let mut output = Vec::new();
    let mut chunk = Vec::with_capacity(CHUNK_SIZE);
    let mut channel_sum = 0.0;
    let mut channel_count = 0;
    let mut input_frames = 0usize;
    for sample in input {
        channel_sum += sample.map_err(|error| format!("Failed to decode audio: {error}"))?;
        channel_count += 1;
        if channel_count != channels { continue; }
        chunk.push(channel_sum / channels as f32);
        input_frames += 1;
        channel_sum = 0.0;
        channel_count = 0;
        if chunk.len() == CHUNK_SIZE {
            if let Some(resampler) = resampler.as_mut() {
                let frames = resampler.process(&[&chunk], None)
                    .map_err(|error| format!("Failed to resample audio: {error}"))?;
                output.extend_from_slice(&frames[0]);
            } else {
                output.extend_from_slice(&chunk);
            }
            chunk.clear();
        }
    }
    if channel_count != 0 { return Err("Audio has an incomplete channel frame".to_string()); }
    if let Some(resampler) = resampler.as_mut() {
        if !chunk.is_empty() {
            chunk.resize(CHUNK_SIZE, 0.0);
            let frames = resampler.process(&[&chunk], None)
                .map_err(|error| format!("Failed to resample audio: {error}"))?;
            output.extend_from_slice(&frames[0]);
        }
        let delay = resampler.output_delay();
        let expected = ((input_frames as u64 * TARGET_RATE as u64).div_ceil(sample_rate as u64)) as usize;
        let target = expected.saturating_add(delay);
        let max_rounds = sample_rate as usize / CHUNK_SIZE + 4;
        for _ in 0..max_rounds {
            if output.len() >= target { break; }
            let frames = resampler.process_partial::<Vec<f32>>(None, None)
                .map_err(|error| format!("Failed to flush resampled audio: {error}"))?;
            output.extend_from_slice(&frames[0]);
        }
        if output.len() < target { return Err("Incomplete resampled audio".to_string()); }
        output.drain(..delay);
        output.truncate(expected);
    } else {
        output.extend_from_slice(&chunk);
    }
    Ok(output)
}

fn decode_audio_file(
    path: &PathBuf,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<f32>, String> {
    use rodio::Source;
    use std::fs::File;
    use std::io::BufReader; // Import trait for sample_rate() and channels()

    if container::is_container_extension(&lowercase_extension(path)) {
        return decode_container_audio(path, is_cancelled);
    }

    if let Some(source) = crate::audio_toolkit::audio::opus::OpusInput::open(path)? {
        let channels = source.channels;
        return resample_history_input(
            until_cancelled(source, is_cancelled),
            crate::audio_toolkit::audio::opus::SAMPLE_RATE,
            channels,
        );
    }

    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    // For WAV files, use hound for direct reading
    if extension == "wav" {
        return decode_wav_file(path, is_cancelled);
    }

    // For other formats, use rodio's Symphonia-backed decoder. MP4/M4A files
    // often keep the metadata atom after the media data, so the decoder needs
    // a seekable source with a known byte length.
    check_media_file(path, Depth::Headers)?;
    let file = File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
    let byte_len = file
        .metadata()
        .map_err(|e| format!("Failed to read file metadata: {}", e))?
        .len();
    let reader = BufReader::new(file);

    let mut decoder_builder = rodio::Decoder::builder()
        .with_data(reader)
        .with_byte_len(byte_len)
        .with_seekable(true);
    if !extension.is_empty() {
        decoder_builder = decoder_builder.with_hint(&extension);
    }
    if let Some(mime_type) = audio_mime_type_for_extension(&extension) {
        decoder_builder = decoder_builder.with_mime_type(mime_type);
    }

    let source = decoder_builder
        .build()
        .map_err(|e| format!("Failed to decode audio: {}", e))?;

    // Get source sample rate and channels
    let sample_rate = source.sample_rate();
    validate_audio_sample_rate(sample_rate)?;
    let channels = source.channels() as usize;

    debug!("Audio file: {} Hz, {} channels", sample_rate, channels);

    // Collect all samples as f32 (rodio decoder outputs f32)
    let samples = until_cancelled(source.map(Ok), is_cancelled).collect::<Result<Vec<f32>, _>>()?;

    // Convert to mono if stereo
    let mono_samples: Vec<f32> = if channels > 1 {
        samples
            .chunks(channels)
            .map(|chunk| chunk.iter().sum::<f32>() / channels as f32)
            .collect()
    } else {
        samples
    };

    // Resample to 16kHz if necessary
    let target_sample_rate = 16000;
    let resampled = if sample_rate != target_sample_rate {
        resample_audio(&mono_samples, sample_rate, target_sample_rate)?
    } else {
        mono_samples
    };

    Ok(resampled)
}

fn lowercase_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

/// The first audio track of a media container as 16 kHz mono.
fn decode_container_audio(
    path: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<f32>, String> {
    let input = ContainerAudioInput::open(path)?;
    let (sample_rate, channels) = (input.sample_rate(), input.channels());
    resample_history_input(until_cancelled(input, is_cancelled), sample_rate, channels)
}

/// Video is never uploaded to a cloud provider; only its audio track is.
fn upload_needs_audio_extraction(path: &Path, extension: &str) -> bool {
    container::is_video_extension(extension)
        || (extension == "webm"
            && container::probe_container_audio(path)
                .is_ok_and(|probed| probed.has_non_audio_tracks))
}

/// A compact upload made from a container's audio track: Ogg Opus, or a 16 kHz
/// WAV that keeps the channels when each one is to be transcribed separately.
fn encode_container_audio_for_upload(
    path: &Path,
    multichannel: bool,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let channels = ContainerAudioInput::open(path)?.channels();
    if !multichannel || channels < 2 {
        let samples = decode_container_audio(path, is_cancelled)?;
        if samples.is_empty() {
            return Err("Audio file contains no audio data".to_string());
        }
        let spec = OggOpusSpec {
            sample_rate: 16_000,
            bitrate_kbps: 64,
            complexity: Some(5),
            total_samples: samples.len(),
        };
        let mut bytes = Vec::new();
        let mut source = samples.iter();
        encode_ogg_opus(&spec, &mut bytes, |block| {
            for (target, sample) in block.iter_mut().zip(source.by_ref()) {
                *target = (sample * i16::MAX as f32) as i16;
            }
            Ok(())
        })
        .map_err(|error| error.to_string())?;
        return Ok(bytes);
    }

    // One decoding pass per channel, so that the full-rate audio is never held in memory.
    let mut tracks = Vec::with_capacity(channels);
    for channel in 0..channels {
        let input = ContainerAudioInput::open(path)?;
        let sample_rate = input.sample_rate();
        let samples = until_cancelled(input, is_cancelled).enumerate().filter_map(move |(index, sample)| match sample {
            Ok(value) => (index % channels == channel).then_some(Ok(value)),
            Err(error) => Some(Err(error)),
        });
        tracks.push(resample_history_input(samples, sample_rate, 1)?);
    }
    let frames = tracks.iter().map(Vec::len).min().unwrap_or_default();
    if frames == 0 {
        return Err("Audio file contains no audio data".to_string());
    }
    let spec = hound::WavSpec {
        channels: u16::try_from(channels).map_err(|_| "Too many audio channels".to_string())?,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).map_err(|error| error.to_string())?;
    for frame in 0..frames {
        for track in &tracks {
            writer
                .write_sample((track[frame] * i16::MAX as f32) as i16)
                .map_err(|error| error.to_string())?;
        }
    }
    writer.finalize().map_err(|error| error.to_string())?;
    Ok(bytes.into_inner())
}

fn audio_mime_type_for_extension(extension: &str) -> Option<&'static str> {
    match extension {
        "m4a" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "flac" => Some("audio/flac"),
        "webm" => Some("audio/webm"),
        _ => None,
    }
}

/// Decode a WAV file directly using hound
fn decode_wav_file(path: &PathBuf, is_cancelled: &dyn Fn() -> bool) -> Result<Vec<f32>, String> {
    let reader =
        hound::WavReader::open(path).map_err(|e| format!("Failed to open WAV file: {}", e))?;

    let spec = reader.spec();
    let sample_rate = spec.sample_rate;
    validate_audio_sample_rate(sample_rate)?;
    let channels = spec.channels as usize;

    debug!(
        "WAV file: {} Hz, {} channels, {} bits",
        sample_rate, channels, spec.bits_per_sample
    );

    // Read samples based on format
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            if spec.bits_per_sample == 0 || spec.bits_per_sample > 32 {
                return Err("Unsupported WAV sample width".to_string());
            }
            // Use i64 for the shift to avoid overflow with 32-bit samples
            let max_val = (1_i64 << (spec.bits_per_sample - 1)) as f32;
            let samples = reader
                .into_samples::<i32>()
                .enumerate()
                .map(|(sample_index, sample)| {
                    sample.map(|value| value as f32 / max_val).map_err(|error| {
                        format!("Failed to decode WAV sample {sample_index}: {error}")
                    })
                });
            until_cancelled(samples, is_cancelled).collect::<Result<Vec<_>, String>>()?
        }
        hound::SampleFormat::Float => {
            let samples = reader
                .into_samples::<f32>()
                .enumerate()
                .map(|(sample_index, sample)| {
                    sample
                        .map_err(|error| format!("Failed to decode WAV sample {sample_index}: {error}"))
                });
            until_cancelled(samples, is_cancelled).collect::<Result<Vec<_>, String>>()?
        }
    };

    // Convert to mono if stereo
    let mono_samples: Vec<f32> = if channels > 1 {
        samples
            .chunks(channels)
            .map(|chunk| chunk.iter().sum::<f32>() / channels as f32)
            .collect()
    } else {
        samples
    };

    // Resample to 16kHz if necessary
    let target_sample_rate = 16000;
    let resampled = if sample_rate != target_sample_rate {
        resample_audio(&mono_samples, sample_rate, target_sample_rate)?
    } else {
        mono_samples
    };

    Ok(resampled)
}

const MIN_SUPPORTED_AUDIO_SAMPLE_RATE: u32 = 1_000;
const MAX_SUPPORTED_AUDIO_SAMPLE_RATE: u32 = 384_000;

fn validate_audio_sample_rate(sample_rate: u32) -> Result<(), String> {
    if (MIN_SUPPORTED_AUDIO_SAMPLE_RATE..=MAX_SUPPORTED_AUDIO_SAMPLE_RATE).contains(&sample_rate) {
        Ok(())
    } else {
        Err(format!(
            "Unsupported audio sample rate {sample_rate} Hz; expected {MIN_SUPPORTED_AUDIO_SAMPLE_RATE}–{MAX_SUPPORTED_AUDIO_SAMPLE_RATE} Hz"
        ))
    }
}

/// Resample audio from one sample rate to another
fn resample_audio(samples: &[f32], from_rate: u32, to_rate: u32) -> Result<Vec<f32>, String> {
    use rubato::{FftFixedIn, Resampler};

    // Use a reasonable chunk size
    let chunk_size = 1024.min(samples.len());
    if chunk_size == 0 {
        return Ok(Vec::new());
    }

    let mut resampler = FftFixedIn::<f32>::new(
        from_rate as usize,
        to_rate as usize,
        chunk_size,
        1, // sub_chunks
        1, // channels
    )
    .map_err(|e| format!("Failed to create resampler: {}", e))?;

    let mut output = Vec::new();

    // Process in chunks
    for chunk in samples.chunks(chunk_size) {
        // Pad last chunk if needed
        let mut input_chunk = chunk.to_vec();
        if input_chunk.len() < chunk_size {
            input_chunk.resize(chunk_size, 0.0);
        }

        let result = resampler
            .process(&[input_chunk], None)
            .map_err(|e| format!("Failed to resample audio: {}", e))?;

        if let Some(out_chunk) = result.first() {
            output.extend_from_slice(out_chunk);
        }
    }

    // FftFixedIn buffers input internally when its FFT block does not align
    // with our caller-side chunks, and its filter delays the signal by
    // `output_delay()` samples. Keep feeding zero blocks until every real
    // input frame (plus that delay) has been emitted, then trim the delay
    // and the padding.
    let delay = resampler.output_delay();
    let expected = ((samples.len() as u64 * to_rate as u64).div_ceil(from_rate as u64)) as usize;
    let target = expected.saturating_add(delay);
    // A zero-input call may emit nothing until a whole FFT block is buffered,
    // so bound the rounds by the input needed plus one FFT block (at most
    // one second of input).
    let needed_input = (target as u64 * from_rate as u64).div_ceil(to_rate as u64) as usize;
    let max_rounds = needed_input / chunk_size + from_rate as usize / chunk_size + 4;
    for _ in 0..max_rounds {
        if output.len() >= target {
            break;
        }
        let tail = resampler
            .process_partial::<Vec<f32>>(None, None)
            .map_err(|e| format!("Failed to flush resampled audio: {e}"))?;
        if let Some(out_chunk) = tail.first() {
            output.extend_from_slice(out_chunk);
        }
    }

    // Drop the filter's leading delay and any padding past the real signal.
    output.drain(..delay.min(output.len()));
    output.truncate(expected);

    Ok(output)
}

/// Get the output file path for saving transcription
/// Saves to Documents folder with same name as audio file but appropriate extension
fn get_output_file_path(audio_path: &PathBuf, format: OutputFormat) -> Result<PathBuf, String> {
    // Get Documents folder
    let documents_dir =
        dirs::document_dir().ok_or_else(|| "Could not find Documents folder".to_string())?;

    // Create output filename from audio filename
    let stem = audio_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("transcription");

    let ext = get_format_extension(format);
    let output_path = documents_dir.join(format!("{}.{}", stem, ext));

    Ok(output_path)
}

/// Split a save attempt into `(saved_file_path, save_error)`. The transcript is
/// already finished (and possibly paid for), so a failed save must not discard it.
fn save_outcome(saved: Result<PathBuf, String>) -> (Option<String>, Option<String>) {
    match saved {
        Ok(output_path) => {
            info!("Saved transcription to: {}", output_path.display());
            (Some(output_path.to_string_lossy().to_string()), None)
        }
        Err(error) => {
            error!("Transcription completed but was not saved: {error}");
            (None, Some(error))
        }
    }
}

fn save_transcription_without_overwrite(
    preferred_path: &Path,
    contents: &[u8],
) -> Result<PathBuf, String> {
    let parent = preferred_path
        .parent()
        .ok_or_else(|| "Transcription output path has no parent directory".to_string())?;
    let stem = preferred_path
        .file_stem()
        .ok_or_else(|| "Transcription output path has no file name".to_string())?;
    let extension = preferred_path.extension();

    for index in 1..=10_000 {
        let candidate = if index == 1 {
            preferred_path.to_path_buf()
        } else {
            let mut file_name = stem.to_os_string();
            file_name.push(format!("-{index}"));
            if let Some(extension) = extension {
                file_name.push(".");
                file_name.push(extension);
            }
            parent.join(file_name)
        };

        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "Failed to create transcription file {}: {error}",
                    candidate.display()
                ));
            }
        };

        if let Err(error) = file.write_all(contents).and_then(|_| file.flush()) {
            drop(file);
            let _ = std::fs::remove_file(&candidate);
            return Err(format!(
                "Failed to save transcription to {}: {error}",
                candidate.display()
            ));
        }

        return Ok(candidate);
    }

    Err(format!(
        "Could not allocate a collision-safe transcription name for {}",
        preferred_path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        apply_file_model_config, compatible_initial_file_selection, load_file_model_config,
        apply_transcription_post_processing, apply_transcription_post_processing_to_diarized_segments,
        initial_file_profile_snapshot, initialize_file_transcription_model_state, legacy_file_model_config_key,
        normalize_soniox_language_hints, require_remote_segments, resample_audio, save_outcome, save_transcription_without_overwrite,
        seed_file_model_config, session_blocks_local_file_transcription,
        sync_active_file_model_config, validate_audio_sample_rate,
        decode_audio_file, encode_container_audio_for_upload, upload_needs_audio_extraction,
        SUPPORTED_EXTENSIONS,
    };
    use crate::audio_toolkit::OutputLanguageEvidence;
    use crate::file_transcription_diarization::DiarizedSubtitleSegment;
    use crate::session_manager::SessionState;
    use crate::settings::{
        get_default_settings, stt_model_selection_supports_file, GeminiTranscriptionMode,
        SttModelSelection, TranscriptionProfile, TranscriptionProvider,
    };
    use crate::subtitle::SubtitleSegment;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn video_files_are_decoded_and_only_their_audio_is_uploaded() {
        for extension in ["mp4", "mkv", "mov", "m4v"] {
            assert!(SUPPORTED_EXTENSIONS.contains(&extension));
            assert!(upload_needs_audio_extraction(std::path::Path::new("clip"), extension));
        }
        assert!(!upload_needs_audio_extraction(std::path::Path::new("clip.mp3"), "mp3"));

        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aivorelay-video-{unique}.mp4"));
        let video = crate::audio_toolkit::audio::container::test_helpers::build_synthetic_mp4(
            Some(&[1_000_i16; 1_600]),
        );
        fs::write(&path, video).unwrap();
        let samples = decode_audio_file(&path, &|| false).unwrap();
        let upload = encode_container_audio_for_upload(&path, false, &|| false).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(samples.len(), 1_600);
        assert!(upload.starts_with(b"OggS"));
    }

    #[test]
    fn cancelling_ends_a_long_decode_and_a_decoder_panic_is_an_error() {
        let endless = std::iter::repeat_with(|| Ok(0.0));
        let input = super::until_cancelled(endless, &|| true);
        assert!(super::resample_history_input(input, 48_000, 2).is_err());

        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let result = runtime.block_on(super::run_media_task::<()>(|| panic!("bad file")));
        assert_eq!(result.unwrap_err(), super::DAMAGED_MEDIA_MESSAGE);
    }

    #[test]
    fn cancelled_override_load_holds_the_guard_until_the_loader_ends_or_times_out() {
        use super::{mpsc, release_after_override_loader, Duration};

        struct Guard(mpsc::Sender<()>);
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let wait = Duration::from_secs(10);

        // A reported result is not the end: the loader still restores the model.
        let (released_tx, released_rx) = mpsc::channel();
        let (loader_tx, loader_rx) = mpsc::sync_channel(1);
        release_after_override_loader(Guard(released_tx), loader_rx, wait);
        loader_tx.send(()).unwrap();
        assert!(released_rx.recv_timeout(Duration::from_millis(200)).is_err());
        drop(loader_tx);
        released_rx.recv_timeout(wait).unwrap();

        // A loader that never ends cannot hold the guard forever.
        let (released_tx, released_rx) = mpsc::channel();
        let (_stuck_tx, stuck_rx) = mpsc::sync_channel::<()>(1);
        release_after_override_loader(Guard(released_tx), stuck_rx, Duration::from_millis(50));
        released_rx.recv_timeout(wait).unwrap();
    }

    #[test]
    fn wav_decoding_stops_on_cancel_and_rejects_an_impossible_sample_width() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("aivorelay-wav-{unique}.wav"));
        for sample_format in [hound::SampleFormat::Int, hound::SampleFormat::Float] {
            let bits_per_sample = if sample_format == hound::SampleFormat::Int { 16 } else { 32 };
            let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample, sample_format };
            let mut writer = hound::WavWriter::create(&path, spec).unwrap();
            for _ in 0..70_000 {
                if sample_format == hound::SampleFormat::Int {
                    writer.write_sample(0_i16).unwrap();
                } else {
                    writer.write_sample(0.0_f32).unwrap();
                }
            }
            writer.finalize().unwrap();
            let decoded = decode_audio_file(&path, &|| false);
            let cancelled = decode_audio_file(&path, &|| true);
            let _ = fs::remove_file(&path);
            assert_eq!(decoded.unwrap().len(), 70_000);
            assert_eq!(cancelled.unwrap_err(), super::FILE_TRANSCRIPTION_CANCELLED_MESSAGE);
        }

        // WAVE_FORMAT_EXTENSIBLE may claim any number of valid bits.
        let mut wav = b"RIFF\x40\0\0\0WAVEfmt \x28\0\0\0\xfe\xff\x01\0".to_vec();
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend(64_000_u32.to_le_bytes());
        for field in [4_u16, 32, 22, 1_000] {
            wav.extend(field.to_le_bytes());
        }
        wav.extend(0_u32.to_le_bytes());
        wav.extend(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data\x04\0\0\0\0\0\0\0");
        fs::write(&path, wav).unwrap();
        let decoded = decode_audio_file(&path, &|| false);
        let _ = fs::remove_file(&path);
        assert_eq!(decoded.unwrap_err(), "Unsupported WAV sample width");
    }

    #[test]
    fn audio_sample_rate_validation_rejects_resource_exhaustion_inputs() {
        assert!(validate_audio_sample_rate(u32::MAX).is_err());
        assert!(validate_audio_sample_rate(0).is_err());
    }

    #[test]
    fn audio_sample_rate_validation_accepts_normal_audio_rates() {
        for sample_rate in [8_000, 16_000, 44_100, 48_000, 192_000, 384_000] {
            assert!(validate_audio_sample_rate(sample_rate).is_ok());
        }
    }

    #[test]
    fn history_import_downmixes_and_resamples_in_chunks() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let mono: Vec<f32> = (0..4_396).map(|index| (index as f32 / 37.0).sin() * 0.5).collect();
            let stereo = mono.iter().flat_map(|sample| [Ok(*sample), Ok(*sample)]);
            let actual = super::resample_history_input(stereo, rate, 2).unwrap();
            let expected = if rate == 16_000 { mono } else { resample_audio(&mono, rate, 16_000).unwrap() };
            assert_eq!(actual.len(), expected.len(), "rate {rate}");
            assert!(actual.iter().zip(expected).all(|(a, b)| (*a - b).abs() < 0.00001), "rate {rate}");
        }
        assert!(super::resample_history_input([Ok(1.0)].into_iter(), 16_000, 2).is_err());
        assert!(super::resample_history_input([Err("bad sample".to_string())].into_iter(), 16_000, 1).is_err());
    }

    #[test]
    fn resampling_preserves_an_unaligned_tail_burst_and_exact_duration() {
        for from_rate in [8_000_u32, 44_100, 48_000] {
            for input_len in [4_096_usize, 4_396] {
                let mut input = vec![0.0; input_len];
                input[input_len - 200..].fill(0.5);
                let output = resample_audio(&input, from_rate, 16_000).unwrap();
                let expected = (input_len as u64 * 16_000).div_ceil(u64::from(from_rate));
                assert_eq!(output.len() as u64, expected, "rate={from_rate}, len={input_len}");
                let tail_peak = output[output.len().saturating_sub(400)..]
                    .iter().map(|sample| sample.abs()).fold(0.0_f32, f32::max);
                assert!(tail_peak > 0.3, "tail lost: rate={from_rate}, len={input_len}, peak={tail_peak}");
            }
        }
    }

    #[test]
    fn resampling_flushes_the_final_buffered_frames() {
        let input = vec![0.0; 512_000];
        let output = resample_audio(&input, 44_100, 16_000).unwrap();
        let duration_preserving_minimum = input.len() * 16_000 / 44_100;

        assert!(output.len() >= duration_preserving_minimum);
    }

    #[test]
    fn saved_transcription_does_not_overwrite_an_existing_file() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "aivorelay-transcription-collision-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        let preferred = directory.join("meeting.txt");
        fs::write(&preferred, "existing transcript").unwrap();

        let saved = save_transcription_without_overwrite(&preferred, b"new transcript").unwrap();

        assert_eq!(saved, directory.join("meeting-2.txt"));
        assert_eq!(
            fs::read_to_string(&preferred).unwrap(),
            "existing transcript"
        );
        assert_eq!(fs::read_to_string(saved).unwrap(), "new transcript");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_save_is_reported_without_a_saved_path() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let missing = std::env::temp_dir().join(format!("aivorelay-missing-{}-{unique}", std::process::id()));

        let (path, error) =
            save_outcome(save_transcription_without_overwrite(&missing.join("meeting.txt"), b"text"));

        assert_eq!(path, None);
        assert!(error.unwrap().contains("Failed to create transcription file"));
        assert!(!missing.exists());
    }

    #[test]
    fn processing_session_blocks_local_file_transcription() {
        let processing = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 7,
        };

        assert!(session_blocks_local_file_transcription(&processing));
        assert!(!session_blocks_local_file_transcription(
            &SessionState::Idle
        ));
    }

    #[test]
    fn remote_subtitle_export_rejects_text_without_timestamps() {
        let error = require_remote_segments(Vec::new(), "Recognized speech", "Provider")
            .expect_err("non-empty text without timing must not produce synthetic subtitles");
        assert!(error.contains("without timestamps"));

        assert!(require_remote_segments(
            vec![SubtitleSegment {
                start: 0.2,
                end: 1.0,
                text: "Recognized speech".to_string(),
            }],
            "Recognized speech",
            "Provider",
        )
        .is_ok());
    }

    fn remote_selection(preset: &str, model_id: &str) -> SttModelSelection {
        SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            model_id: model_id.to_string(),
            provider_preset: preset.to_string(),
        }
    }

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
    fn file_profile_snapshot_freezes_inherited_chinese_script() {
        use crate::settings::ChineseScript;
        let mut settings = get_default_settings();
        settings.selected_language = "auto".into();
        settings.chinese_script = ChineseScript::Traditional;
        let selection = remote_selection("google", "gemini-3.5-transcribe");
        let mut profile = profile_with_selection(selection.clone());
        profile.language = "zh".into();
        profile.chinese_script = None;
        settings.active_profile_id = profile.id.clone();
        settings.transcription_profiles.push(profile);
        let snapshot = initial_file_profile_snapshot(&settings, &selection);
        assert_eq!(snapshot.chinese_script, Some(ChineseScript::Traditional));
        settings.chinese_script = ChineseScript::Simplified;
        settings.transcription_profiles[0].chinese_script = Some(ChineseScript::AsTranscribed);
        assert_eq!(crate::chinese_script::resolve_chinese_script(&settings, Some(&snapshot)), ChineseScript::Traditional);
        assert_eq!(snapshot.language, "zh");
        assert_eq!(snapshot.id, "file_transcription");
        assert_eq!(snapshot.stt_model_selection_override, Some(selection));
    }

    #[test]
    fn file_profile_snapshot_preserves_explicit_and_legacy_script_choices() {
        use crate::settings::ChineseScript;
        let mut settings = get_default_settings();
        settings.selected_language = "auto".into();
        settings.chinese_script = ChineseScript::Traditional;
        let selection = remote_selection("google", "gemini-3.5-transcribe");
        let mut profile = profile_with_selection(selection.clone());
        settings.active_profile_id = profile.id.clone();
        profile.language = "zh-Hans".into();
        settings.transcription_profiles.push(profile);
        assert_eq!(initial_file_profile_snapshot(&settings, &selection).chinese_script, Some(ChineseScript::Simplified));
        settings.transcription_profiles[0].chinese_script = Some(ChineseScript::AsTranscribed);
        assert_eq!(initial_file_profile_snapshot(&settings, &selection).chinese_script, Some(ChineseScript::AsTranscribed));
        settings.active_profile_id = "default".into();
        let snapshot = initial_file_profile_snapshot(&settings, &selection);
        settings.chinese_script = ChineseScript::Simplified;
        assert_eq!(snapshot.chinese_script, Some(ChineseScript::Traditional));
        settings.selected_language = "zh-Hant".into();
        assert_eq!(initial_file_profile_snapshot(&settings, &selection).chinese_script, Some(ChineseScript::Traditional));
    }

    #[test]
    fn file_post_processing_converts_known_chinese_but_preserves_other_output() {
        use crate::settings::ChineseScript;
        let mut settings = get_default_settings();
        settings.selected_language = "auto".into();
        settings.chinese_script = ChineseScript::Traditional;
        settings.filler_word_filter_enabled = false;
        let text = "学习汉语";
        assert_eq!(apply_transcription_post_processing(text.into(), &settings, false, &OutputLanguageEvidence::ModelDetected("zh".into())), "學習漢語");
        for evidence in [
            OutputLanguageEvidence::ModelDetected("ja".into()),
            OutputLanguageEvidence::Multilingual,
            OutputLanguageEvidence::TranslatedToEnglish,
            OutputLanguageEvidence::Unknown,
        ] {
            assert_eq!(apply_transcription_post_processing(text.into(), &settings, false, &evidence), text);
        }
    }

    #[test]
    fn file_diarized_script_conversion_preserves_speakers_and_timestamps() {
        let mut settings = get_default_settings();
        settings.selected_language = "auto".into();
        settings.chinese_script = crate::settings::ChineseScript::Traditional;
        settings.filler_word_filter_enabled = false;
        let segments = vec![DiarizedSubtitleSegment {
            speaker_id: Some(3), default_name: Some("Speaker 3".into()),
            start: 1.25, end: 2.75, text: "学习汉语".into(),
        }];
        let output = apply_transcription_post_processing_to_diarized_segments(
            segments.clone(), &settings, false, &OutputLanguageEvidence::ModelDetected("zh".into()),
        );
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].text, "學習漢語");
        assert_eq!(output[0].speaker_id, Some(3));
        assert_eq!(output[0].default_name.as_deref(), Some("Speaker 3"));
        assert_eq!(output[0].start, 1.25);
        assert_eq!(output[0].end, 2.75);
        let multilingual = apply_transcription_post_processing_to_diarized_segments(
            segments.clone(), &settings, false, &OutputLanguageEvidence::Multilingual,
        );
        assert_eq!(multilingual.len(), 1);
        assert_eq!(multilingual[0].text, segments[0].text);
        assert_eq!(multilingual[0].speaker_id, segments[0].speaker_id);
        assert_eq!(multilingual[0].default_name, segments[0].default_name);
        assert_eq!(multilingual[0].start, segments[0].start);
        assert_eq!(multilingual[0].end, segments[0].end);
    }

    #[test]
    fn initial_file_model_uses_only_compatible_profile_overrides() {
        let mut settings = get_default_settings();
        settings.active_profile_id = "profile_test".to_string();
        settings.transcription_profiles.push(profile_with_selection(remote_selection(
            "vercel",
            "google/gemini-3.5-transcribe-live",
        )));

        let fallback = compatible_initial_file_selection(&settings);
        assert_ne!(
            fallback.model_id,
            "google/gemini-3.5-transcribe-live"
        );

        let compatible = remote_selection("google", "gemini-3.5-transcribe");
        settings.transcription_profiles[0].stt_model_selection_override =
            Some(compatible.clone());
        assert_eq!(compatible_initial_file_selection(&settings), compatible);
    }

    #[test]
    fn switching_back_to_a_file_model_restores_its_saved_settings() {
        let mut settings = get_default_settings();
        let google = remote_selection("google", "gemini-3.5-transcribe");
        let soniox = SttModelSelection {
            provider: TranscriptionProvider::RemoteSoniox,
            model_id: "stt-async-v6".to_string(),
            provider_preset: String::new(),
        };

        settings.file_transcription_model_selection = Some(google.clone());
        settings.gemini_file_mode = GeminiTranscriptionMode::Verbatim;
        settings.gemini_file_diarization = true;
        sync_active_file_model_config(&mut settings);

        let soniox_config = seed_file_model_config(&settings, &soniox);
        apply_file_model_config(&mut settings, &soniox_config);
        settings.file_transcription_model_selection = Some(soniox);

        let restored = load_file_model_config(&mut settings, &google).unwrap();
        apply_file_model_config(&mut settings, &restored);
        assert_eq!(settings.gemini_file_mode, GeminiTranscriptionMode::Verbatim);
        assert!(settings.gemini_file_diarization);
    }

    #[test]
    fn seeding_vercel_gemini_drops_google_only_diarization() {
        let mut settings = get_default_settings();
        settings.file_transcription_model_selection = Some(remote_selection(
            "google",
            "gemini-3.5-transcribe",
        ));
        settings.gemini_file_mode = GeminiTranscriptionMode::Verbatim;
        settings.gemini_file_diarization = true;
        sync_active_file_model_config(&mut settings);

        let config = seed_file_model_config(
            &settings,
            &remote_selection("vercel", "google/gemini-3.5-transcribe"),
        );
        assert_eq!(config.gemini_mode, GeminiTranscriptionMode::Verbatim);
        assert!(!config.gemini_diarization);
    }

    #[test]
    fn reopening_file_settings_preserves_its_independent_model_selection() {
        let mut settings = get_default_settings();
        let file_selection = SttModelSelection {
            provider: TranscriptionProvider::RemoteSoniox,
            model_id: "stt-async-v6".to_string(),
            provider_preset: String::new(),
        };
        settings.file_transcription_model_selection = Some(file_selection.clone());
        settings.active_profile_id = "profile_test".to_string();
        settings.transcription_profiles.push(profile_with_selection(
            remote_selection("google", "gemini-3.5-transcribe"),
        ));

        initialize_file_transcription_model_state(&mut settings).unwrap();

        assert_eq!(settings.file_transcription_model_selection, Some(file_selection));
    }

    #[test]
    fn reopening_file_settings_replaces_an_incompatible_saved_selection() {
        let mut settings = get_default_settings();
        let incompatible = remote_selection("vercel", "google/gemini-3.5-transcribe-live");
        settings.file_transcription_model_selection = Some(incompatible.clone());

        initialize_file_transcription_model_state(&mut settings).unwrap();

        let restored = settings.file_transcription_model_selection.unwrap();
        assert_ne!(restored, incompatible);
        assert!(stt_model_selection_supports_file(&restored));
    }

    #[test]
    fn incompatible_model_seed_does_not_copy_file_only_settings() {
        let mut settings = get_default_settings();
        settings.file_transcription_model_selection = Some(remote_selection(
            "google",
            "gemini-3.5-transcribe",
        ));
        settings.file_transcription_chunking_mode =
            crate::settings::FileTranscriptionChunkingMode::Custom;
        settings.file_transcription_chunking_max_minutes = 8.0;
        settings.gemini_file_mode = GeminiTranscriptionMode::Verbatim;
        settings.gemini_file_diarization = true;
        sync_active_file_model_config(&mut settings);

        let soniox = SttModelSelection {
            provider: TranscriptionProvider::RemoteSoniox,
            model_id: "stt-async-v6".to_string(),
            provider_preset: String::new(),
        };
        let config = seed_file_model_config(&settings, &soniox);

        assert_eq!(
            config.chunking_mode,
            crate::settings::FileTranscriptionChunkingMode::Auto
        );
        assert_eq!(config.chunking_max_minutes, 0.5);
        assert_eq!(config.gemini_mode, GeminiTranscriptionMode::Smart);
        assert!(!config.gemini_diarization);
    }

    #[test]
    fn legacy_file_model_config_key_migrates_without_losing_settings() {
        let mut settings = get_default_settings();
        let selection = remote_selection("google", "gemini-3.5-transcribe");
        let mut config = seed_file_model_config(&settings, &selection);
        config.gemini_mode = GeminiTranscriptionMode::Verbatim;
        config.gemini_diarization = true;
        let legacy_key = legacy_file_model_config_key(&selection);
        let canonical_key = crate::settings::stt_model_selection_key(&selection);
        settings
            .file_transcription_model_configs
            .insert(legacy_key.clone(), config);

        let migrated = load_file_model_config(&mut settings, &selection).unwrap();

        assert_eq!(migrated.gemini_mode, GeminiTranscriptionMode::Verbatim);
        assert!(migrated.gemini_diarization);
        assert!(!settings.file_transcription_model_configs.contains_key(&legacy_key));
        assert!(settings
            .file_transcription_model_configs
            .contains_key(&canonical_key));
    }

    #[test]
    fn switching_back_restores_file_model_language_and_vocabulary() {
        let mut settings = get_default_settings();
        let google = remote_selection("google", "gemini-3.5-transcribe");
        settings.file_transcription_model_selection = Some(google.clone());
        sync_active_file_model_config(&mut settings);
        let google_key = crate::settings::stt_model_selection_key(&google);
        let profile = settings
            .file_transcription_model_configs
            .get_mut(&google_key)
            .and_then(|config| config.profile_snapshot.as_mut())
            .unwrap();
        profile.gemini_language_code_override = Some("ru-RU".to_string());
        profile.gemini_custom_vocabulary_override =
            Some(vec!["AIVORelay".to_string(), "Gemini".to_string()]);

        let soniox = SttModelSelection {
            provider: TranscriptionProvider::RemoteSoniox,
            model_id: "stt-async-v6".to_string(),
            provider_preset: String::new(),
        };
        let soniox_config = seed_file_model_config(&settings, &soniox);
        apply_file_model_config(&mut settings, &soniox_config);
        settings.file_transcription_model_selection = Some(soniox);

        let restored = load_file_model_config(&mut settings, &google).unwrap();
        let profile = restored.profile_snapshot.unwrap();
        assert_eq!(
            profile.gemini_language_code_override.as_deref(),
            Some("ru-RU")
        );
        assert_eq!(
            profile.gemini_custom_vocabulary_override,
            Some(vec!["AIVORelay".to_string(), "Gemini".to_string()])
        );
    }

    #[test]
    fn elevenlabs_selection_supports_file_transcription_and_subtitle_segments() {
        let mut settings = get_default_settings();
        let elevenlabs = remote_selection("elevenlabs", "scribe_v3_live");
        assert!(stt_model_selection_supports_file(&elevenlabs));

        settings.active_profile_id = "profile_test".to_string();
        settings
            .transcription_profiles
            .push(profile_with_selection(elevenlabs.clone()));
        assert_eq!(compatible_initial_file_selection(&settings), elevenlabs);

        let err = require_remote_segments(Vec::new(), "Hello world", "ElevenLabs").unwrap_err();
        assert_eq!(
            err,
            "ElevenLabs returned transcript text without timestamps. Select Text output instead of SRT/VTT."
        );
    }

    #[test]
    fn normalize_soniox_language_hints_filters_unsupported_and_deduplicates() {
        let normalized = normalize_soniox_language_hints(Some(vec![
            " En_US ".to_string(),
            "zh-Hant".to_string(),
            "auto".to_string(),
            "os_input".to_string(),
            "xx".to_string(),
            "eng".to_string(),
            "en".to_string(),
            "   ".to_string(),
        ]));
        assert_eq!(normalized, Some(vec!["en".to_string(), "zh".to_string()]));
        assert_eq!(
            normalize_soniox_language_hints(Some(vec!["auto".to_string(), "invalid".to_string()])),
            None
        );
        assert_eq!(normalize_soniox_language_hints(None), None);
    }
}
