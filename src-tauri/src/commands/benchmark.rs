//! STT Benchmark commands: capture raw 16 kHz microphone clips on disk and run
//! repeated transcription comparisons across profiles, providers, microphone
//! input boost levels, microphone noise cancellation, and VAD sensitivity levels
//! using the same transcription + post-processing pipeline as dictation/history.

use crate::actions::{
    perform_history_live_transcription, perform_transcription_for_profile_without_overlay,
    process_transcription_output_isolated, settings_for_history_transcription, should_use_live_streaming,
    TranscriptionOutcome,
};
use crate::audio_toolkit::audio::{dpdfnet4, NoiseSuppressor};
use crate::audio_toolkit::constants::WHISPER_SAMPLE_RATE;
use crate::audio_toolkit::vad::{VadFrame, VoiceActivityDetector};
use crate::audio_toolkit::{
    list_input_devices, read_wav_samples, save_wav_file, AudioCaptureSource, AudioRecorder,
};
use crate::language_detection::LanguageDetectionMode;
use crate::managers::audio::create_smoothed_detector;
use crate::managers::history_replay::{HistoryReplayGuard, HISTORY_REPLAY_CANCELLED};
use crate::portable::app_data_dir;
use crate::session_manager::{ManagedSessionState, SessionState};
use crate::settings::{
    apply_stt_model_selection, get_settings, normalize_soniox_terms, resolve_stt_prompt,
    sanitize_microphone_input_boost_db, AppSettings, GeminiTranscriptionMode,
    MicrophoneNoiseCancellationMethod, SttModelSelection, TranscriptionProvider, VadBackend,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fmt::Write as _;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

const RNNOISE_FRAME_SAMPLES: usize = (WHISPER_SAMPLE_RATE as usize * 30) / 1000;
const MIN_CLIP_SAMPLES: usize = (WHISPER_SAMPLE_RATE as usize) / 10; // 100 ms
const READY_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
const BENCHMARK_CANCELLED_MESSAGE: &str = "Benchmark run cancelled";
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(100);
const BENCHMARK_DIR_NAME: &str = "benchmark";
const BENCHMARK_STATE_FILE: &str = "state.json";

struct ActiveBenchmarkRecording {
    recorder: AudioRecorder,
    device_name: String,
    started_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedBenchmarkState {
    #[serde(default = "default_next_clip_number")]
    next_clip_number: u32,
    #[serde(default)]
    clips: Vec<BenchmarkClipInfo>,
    #[serde(default)]
    results: Vec<BenchmarkRunResult>,
}

fn default_next_clip_number() -> u32 {
    1
}

static ACTIVE_RECORDING: LazyLock<Mutex<Option<ActiveBenchmarkRecording>>> =
    LazyLock::new(|| Mutex::new(None));
static STATE_CACHE: LazyLock<Mutex<Option<PersistedBenchmarkState>>> =
    LazyLock::new(|| Mutex::new(None));
static IS_RUNNING: AtomicBool = AtomicBool::new(false);
static RUN_PROGRESS: Mutex<Option<BenchmarkRunProgress>> = Mutex::new(None);
/// Reserved while `benchmark_start_recording` opens the microphone, so a second
/// start call is rejected before it can open another device.
static RECORDING_STARTING: AtomicBool = AtomicBool::new(false);
static CANCEL_REQUESTED: AtomicBool = AtomicBool::new(false);
static ACTIVE_REPLAY_ID: AtomicI64 = AtomicI64::new(0);
static NEXT_REPLAY_ID: AtomicI64 = AtomicI64::new(-1000);
static NEXT_SEQ_ID: AtomicU64 = AtomicU64::new(1);

struct BenchmarkRunGuard;

impl BenchmarkRunGuard {
    fn acquire() -> Result<Self, String> {
        if IS_RUNNING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("A benchmark run is already in progress.".to_string());
        }
        CANCEL_REQUESTED.store(false, Ordering::SeqCst);
        ACTIVE_REPLAY_ID.store(0, Ordering::SeqCst);
        Ok(Self)
    }
}

impl Drop for BenchmarkRunGuard {
    fn drop(&mut self) {
        ACTIVE_REPLAY_ID.store(0, Ordering::SeqCst);
        *RUN_PROGRESS.lock().unwrap_or_else(|err| err.into_inner()) = None;
        IS_RUNNING.store(false, Ordering::SeqCst);
    }
}

struct RecordingStartGuard;

impl RecordingStartGuard {
    fn acquire() -> Result<Self, String> {
        if RECORDING_STARTING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err("Benchmark recording is already starting.".to_string());
        }
        Ok(Self)
    }
}

impl Drop for RecordingStartGuard {
    fn drop(&mut self) {
        RECORDING_STARTING.store(false, Ordering::SeqCst);
    }
}

/// True while a benchmark recording is starting or active.
fn benchmark_recording_busy() -> Result<bool, String> {
    if RECORDING_STARTING.load(Ordering::SeqCst) {
        return Ok(true);
    }
    Ok(ACTIVE_RECORDING
        .lock()
        .map_err(|_| "Benchmark recorder lock poisoned".to_string())?
        .is_some())
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkClipInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_text: Option<String>,
    pub duration_seconds: f64,
    pub sample_count: u32,
    pub device_name: String,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkStateSnapshot {
    pub clips: Vec<BenchmarkClipInfo>,
    pub results: Vec<BenchmarkRunResult>,
    pub is_running: bool,
    pub progress: Option<BenchmarkRunProgress>,
    /// Start time of the active benchmark recording, so a reloaded window can
    /// show Stop again instead of losing the running recording.
    pub recording_started_at_ms: Option<i64>,
    /// True while a benchmark recording is opening the microphone.
    pub recording_starting: bool,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkRunRequest {
    pub clip_id: String,
    pub profile_id: Option<String>,
    pub model_selection_override: Option<SttModelSelection>,
    pub boost_db_override: Option<f32>,
    pub noise_cancellation_override: Option<bool>,
    pub noise_cancellation_method_override: Option<BenchmarkNoiseCancellation>,
    pub filter_silence_override: Option<bool>,
    pub vad_threshold_override: Option<f32>,
    pub vad_backend_override: Option<VadBackend>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum BenchmarkNoiseCancellation {
    Off,
    Rnnoise,
    DpdfNet4,
}

impl BenchmarkNoiseCancellation {
    fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Rnnoise => "RNNoise",
            Self::DpdfNet4 => "DPDFNet-4",
        }
    }

    fn microphone_method(self) -> Option<MicrophoneNoiseCancellationMethod> {
        match self {
            Self::Off => None,
            Self::Rnnoise => Some(MicrophoneNoiseCancellationMethod::Rnnoise),
            Self::DpdfNet4 => Some(MicrophoneNoiseCancellationMethod::DpdfNet4),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkRunResult {
    pub id: String,
    #[serde(default)]
    pub clip_id: String,
    #[serde(default)]
    pub clip_name: String,
    pub timestamp_ms: i64,
    pub label: String,
    pub profile_name: String,
    pub provider_label: String,
    pub model_label: String,
    pub is_live: bool,
    pub text: String,
    #[serde(default)]
    pub raw_text: Option<String>,
    #[serde(default)]
    pub llm_post_processed: bool,
    pub error: Option<String>,
    pub duration_ms: u64,
    pub clip_duration_seconds: f64,
    pub processed_duration_seconds: f64,
    pub settings_text: String,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkRunProgress {
    current: usize,
    total: usize,
    step_label: String,
}

#[derive(Clone, Serialize, Type)]
#[serde(tag = "type", content = "data", rename_all = "camelCase")]
pub enum BenchmarkRunEvent {
    Progress(BenchmarkRunProgress),
    Result(BenchmarkRunResult),
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn benchmark_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app_data_dir(app)
        .map_err(|err| format!("Failed to resolve app data directory: {err}"))?
        .join(BENCHMARK_DIR_NAME);
    fs::create_dir_all(&dir)
        .map_err(|err| format!("Failed to create benchmark directory: {err}"))?;
    Ok(dir)
}

fn is_safe_clip_id(clip_id: &str) -> bool {
    !clip_id.is_empty()
        && clip_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn clip_wav_path(dir: &Path, clip_id: &str) -> Result<PathBuf, String> {
    if !is_safe_clip_id(clip_id) {
        return Err("Invalid benchmark clip ID.".to_string());
    }
    Ok(dir.join(format!("{clip_id}.wav")))
}

fn load_state_from_disk(dir: &Path) -> Result<PersistedBenchmarkState, String> {
    let path = dir.join(BENCHMARK_STATE_FILE);
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PersistedBenchmarkState {
                next_clip_number: 1,
                ..Default::default()
            });
        }
        Err(err) => return Err(format!("Could not read the benchmark library: {err}")),
    };
    let mut state: PersistedBenchmarkState = match serde_json::from_str(&raw) {
        Ok(state) => state,
        Err(err) if err.is_syntax() || err.is_eof() => {
            // Keep the existing fresh-start behavior for broken JSON, but never
            // let the next save overwrite the only copy of the old library.
            use std::io::Write as _;
            let backup = dir.join(format!("state-{}.corrupt.json", now_unix_ms()));
            fs::File::create_new(&backup)
                .and_then(|mut file| {
                    file.write_all(raw.as_bytes())?;
                    file.sync_all()
                })
                .map_err(|error| format!("Could not preserve the damaged benchmark library: {error}"))?;
            log::warn!("Failed to parse benchmark state: {err}. Preserved at {}", backup.display());
            return Ok(PersistedBenchmarkState {
                next_clip_number: 1,
                ..Default::default()
            });
        }
        Err(err) => return Err(format!("Could not decode the benchmark library: {err}")),
    };
    // Drop clips whose WAV file was deleted externally on disk.
    state.clips.retain(|clip| {
        clip_wav_path(dir, &clip.id)
            .map(|wav| wav.is_file())
            .unwrap_or(false)
    });
    if state.next_clip_number == 0 {
        state.next_clip_number = (state.clips.len() as u32).saturating_add(1);
    }
    Ok(state)
}

fn save_state_to_disk(dir: &Path, state: &PersistedBenchmarkState) -> Result<(), String> {
    let serialized = serde_json::to_string_pretty(state)
        .map_err(|err| format!("Failed to serialize benchmark state: {err}"))?;
    let state_path = dir.join(BENCHMARK_STATE_FILE);
    let tmp_path = dir.join(format!("{BENCHMARK_STATE_FILE}.tmp"));
    fs::write(&tmp_path, serialized)
        .map_err(|err| format!("Failed to write benchmark state temp file: {err}"))?;
    // `fs::rename` replaces an existing target on every platform (Windows uses
    // MOVEFILE_REPLACE_EXISTING). Never delete the previous state first: if the
    // replace fails, the last good state.json must survive.
    fs::rename(&tmp_path, &state_path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!("Failed to save benchmark state: {err}")
    })
}

fn with_state_mut<T>(
    app: &AppHandle,
    persist: bool,
    f: impl FnOnce(&Path, &mut PersistedBenchmarkState) -> Result<T, String>,
) -> Result<T, String> {
    let dir = benchmark_dir(app)?;
    let mut guard = STATE_CACHE
        .lock()
        .map_err(|_| "Benchmark state lock poisoned".to_string())?;
    if guard.is_none() {
        *guard = Some(load_state_from_disk(&dir)?);
    }
    let state = guard.as_mut().expect("benchmark state initialized");
    if !persist {
        return f(&dir, state);
    }
    // Mutate a copy and publish it only after it is on disk, so a failed save
    // does not leave an unsaved change in the cache for a later save to persist.
    let mut next = state.clone();
    let result = f(&dir, &mut next)?;
    save_state_to_disk(&dir, &next)?;
    *state = next;
    Ok(result)
}

fn resolve_input_device(selected_name: Option<&str>) -> (Option<cpal::Device>, String) {
    let requested = selected_name
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("default"));

    if let Some(name) = requested {
        if let Ok(devices) = list_input_devices() {
            if let Some(found) = devices.into_iter().find(|d| d.name == name) {
                return (Some(found.device), found.name);
            }
        }
    }

    (None, "Default".to_string())
}

fn apply_input_boost(samples: &[f32], boost_db: f32) -> Vec<f32> {
    let sanitized = sanitize_microphone_input_boost_db(boost_db);
    if sanitized <= 0.0 {
        return samples.to_vec();
    }
    let gain = 10f32.powf(sanitized / 20.0);
    samples
        .iter()
        .map(|sample| (*sample * gain).clamp(-1.0, 1.0))
        .collect()
}

fn apply_rnnoise(samples: &[f32]) -> Result<Vec<f32>, String> {
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let mut suppressor = NoiseSuppressor::new_16khz()?;
    let mut output = Vec::with_capacity(samples.len());
    let mut padded = [0.0f32; RNNOISE_FRAME_SAMPLES];

    for chunk in samples.chunks(RNNOISE_FRAME_SAMPLES) {
        if chunk.len() == RNNOISE_FRAME_SAMPLES {
            output.extend_from_slice(&suppressor.process_16khz_frame(chunk));
        } else {
            padded.fill(0.0);
            padded[..chunk.len()].copy_from_slice(chunk);
            let processed = suppressor.process_16khz_frame(&padded);
            output.extend_from_slice(&processed[..chunk.len()]);
        }
    }

    Ok(output)
}

fn apply_noise_cancellation(
    samples: Vec<f32>,
    method: BenchmarkNoiseCancellation,
    dpdfnet4_model_path: &Path,
) -> Result<Vec<f32>, String> {
    match method {
        BenchmarkNoiseCancellation::Off => Ok(samples),
        BenchmarkNoiseCancellation::Rnnoise => apply_rnnoise(&samples),
        BenchmarkNoiseCancellation::DpdfNet4 => {
            let mut denoiser = dpdfnet4::DpdfNet4::load(dpdfnet4_model_path)?;
            let mut output = denoiser.process(&samples)?;
            output.extend(denoiser.finish()?);
            if output.len() != samples.len() {
                return Err(format!(
                    "Expected {} samples after denoising, received {}.",
                    samples.len(),
                    output.len()
                ));
            }
            Ok(output)
        }
    }
}

fn apply_vad_filter(
    app: &AppHandle,
    samples: &[f32],
    settings: &AppSettings,
    backend: VadBackend,
) -> Result<Vec<f32>, String> {
    if samples.is_empty() {
        return Ok(Vec::new());
    }
    let mut detector = create_smoothed_detector(app, settings, backend)
        .map_err(|err| format!("Failed to initialize VAD: {err}"))?;
    let frame_samples = detector.frame_samples();
    let mut filtered = Vec::with_capacity(samples.len());
    let mut padded = vec![0.0f32; frame_samples];

    for chunk in samples.chunks(frame_samples) {
        let frame_slice: &[f32] = if chunk.len() == frame_samples {
            chunk
        } else {
            padded.fill(0.0);
            padded[..chunk.len()].copy_from_slice(chunk);
            &padded
        };
        match detector
            .push_frame(frame_slice)
            .unwrap_or(VadFrame::Speech(frame_slice))
        {
            VadFrame::Speech(speech) => filtered.extend_from_slice(speech),
            VadFrame::Noise => {}
        }
    }

    Ok(filtered)
}

fn provider_and_model_labels(settings: &AppSettings) -> (String, String) {
    match settings.transcription_provider {
        TranscriptionProvider::Local => ("Local".to_string(), settings.selected_model.clone()),
        TranscriptionProvider::RemoteSoniox => {
            ("Soniox".to_string(), settings.soniox_model.clone())
        }
        TranscriptionProvider::RemoteDeepgram => {
            ("Deepgram".to_string(), settings.deepgram_model.clone())
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            let preset = settings.remote_stt.provider_preset.trim();
            let provider = match preset {
                "openai" => "OpenAI",
                "groq" => "Groq",
                "google" => "Google",
                "vertex" => "Vertex AI",
                "vercel" => "Vercel",
                "reson8" => "Reson8",
                "elevenlabs" => "ElevenLabs",
                "custom" | "" => "Custom OpenAI-Compatible",
                other => other,
            };
            (provider.to_string(), settings.remote_stt.model_id.clone())
        }
    }
}

fn vad_backend_label(backend: VadBackend) -> &'static str {
    match backend {
        VadBackend::Silero => "Silero",
        VadBackend::Earshot => "Earshot",
    }
}

fn gemini_mode_label(mode: GeminiTranscriptionMode) -> &'static str {
    match mode {
        GeminiTranscriptionMode::Smart => "Smart",
        GeminiTranscriptionMode::Verbatim => "Verbatim",
    }
}

struct SettingsSnapshotArgs<'a> {
    settings: &'a AppSettings,
    clip_name: &'a str,
    run_label: &'a str,
    profile_name: &'a str,
    profile_id: &'a str,
    provider_label: &'a str,
    model_label: &'a str,
    is_live: bool,
    language: &'a str,
    translate_to_english: bool,
    device_name: &'a str,
    clip_duration_seconds: f64,
    processed_duration_seconds: f64,
    duration_ms: u64,
    boost_db: f32,
    noise_cancellation: BenchmarkNoiseCancellation,
    denoise_duration: Duration,
    filter_silence_enabled: bool,
    vad_backend: VadBackend,
    vad_threshold: f32,
    stt_prompt: Option<&'a str>,
    llm_post_processed: bool,
    llm_post_process_requested: bool,
}

fn format_settings_snapshot(args: &SettingsSnapshotArgs<'_>) -> String {
    let settings = args.settings;
    let profile = (args.profile_id != "default")
        .then(|| settings.transcription_profile(args.profile_id))
        .flatten();

    let mut out = String::new();
    let _ = writeln!(out, "Clip: {}", args.clip_name);
    let _ = writeln!(out, "Run: {}", args.run_label);
    let _ = writeln!(out, "Profile: {} ({})", args.profile_name, args.profile_id);
    let _ = writeln!(out, "Provider: {}", args.provider_label);
    let _ = writeln!(
        out,
        "Model: {}",
        if args.model_label.is_empty() {
            "(none)"
        } else {
            args.model_label
        }
    );
    let _ = writeln!(
        out,
        "Mode: {}",
        if args.is_live {
            "Live streaming"
        } else {
            "Batch"
        }
    );
    let _ = writeln!(out, "Language: {}", args.language);

    if !settings.spoken_languages.is_empty() {
        let mode_label = match settings.language_detection {
            LanguageDetectionMode::WhenNeeded => "when needed",
            LanguageDetectionMode::Always => "always",
        };
        let _ = writeln!(
            out,
            "Spoken languages: {} (detection: {})",
            settings.spoken_languages.join(", "),
            mode_label
        );
    }

    let _ = writeln!(
        out,
        "Translate to English: {}",
        if args.translate_to_english {
            "On"
        } else {
            "Off"
        }
    );
    let _ = writeln!(out, "Microphone: {}", args.device_name);
    if args.is_live || !args.filter_silence_enabled {
        let _ = writeln!(out, "Clip duration: {:.2} s", args.clip_duration_seconds);
    } else {
        let _ = writeln!(
            out,
            "Clip duration: {:.2} s (after Filter Silence: {:.2} s)",
            args.clip_duration_seconds, args.processed_duration_seconds
        );
    }
    let _ = writeln!(
        out,
        "Processing time: {:.2} s",
        args.duration_ms as f64 / 1000.0
    );
    if args.boost_db <= 0.0 {
        let _ = writeln!(out, "Microphone Input Boost: Off (0 dB)");
    } else {
        let _ = writeln!(out, "Microphone Input Boost: +{:.0} dB", args.boost_db);
    }
    let _ = writeln!(
        out,
        "Noise Cancellation: {}",
        args.noise_cancellation.label()
    );
    if args.noise_cancellation != BenchmarkNoiseCancellation::Off {
        let _ = writeln!(
            out,
            "Noise cancellation time: {:.2} ms",
            args.denoise_duration.as_secs_f64() * 1000.0
        );
    }
    if args.is_live {
        let _ = writeln!(out, "Filter Silence (VAD): Bypassed in live mode");
    } else if args.filter_silence_enabled {
        let _ = writeln!(
            out,
            "Filter Silence (VAD): On ({}, sensitivity {:.1})",
            vad_backend_label(args.vad_backend),
            args.vad_threshold
        );
    } else {
        let _ = writeln!(out, "Filter Silence (VAD): Off");
    }

    if settings.custom_words_enabled {
        let _ = writeln!(
            out,
            "Custom Words: On ({} words)",
            settings.custom_words.len()
        );
    } else {
        let _ = writeln!(out, "Custom Words: Off");
    }

    // Provider-specific relevant settings (never any secrets/API keys).
    match settings.transcription_provider {
        TranscriptionProvider::RemoteSoniox => {
            let strict = profile
                .and_then(|p| p.soniox_language_hints_strict)
                .unwrap_or(settings.soniox_language_hints_strict);
            if !settings.soniox_language_hints.is_empty() {
                let _ = writeln!(
                    out,
                    "Soniox language hints: {} (strict: {})",
                    settings.soniox_language_hints.join(", "),
                    if strict { "On" } else { "Off" }
                );
            }
            let terms = profile
                .map(|p| normalize_soniox_terms(&p.soniox_context_terms))
                .unwrap_or_else(|| normalize_soniox_terms(&settings.soniox_context_terms));
            if !terms.is_empty() {
                let _ = writeln!(out, "Soniox context terms: {}", terms.len());
            }
        }
        TranscriptionProvider::RemoteDeepgram => {
            let _ = writeln!(
                out,
                "Deepgram: smart_format={}, interim_results={}",
                if settings.deepgram_smart_format {
                    "On"
                } else {
                    "Off"
                },
                if settings.deepgram_interim_results {
                    "On"
                } else {
                    "Off"
                }
            );
        }
        TranscriptionProvider::RemoteOpenAiCompatible => {
            let preset = settings.remote_stt.provider_preset.trim();
            if (preset == "google" || preset == "vercel")
                && !crate::settings::is_gemini_llm_remote_stt(&settings.remote_stt)
            {
                // Live Benchmark runs replay through the dictation workflow too.
                let mode = crate::gemini_config::workflow_mode(
                    settings,
                    crate::gemini_config::GeminiWorkflow::Dictation,
                );
                let lang = profile
                    .and_then(|p| p.gemini_language_code_override.as_deref())
                    .unwrap_or(settings.gemini_language_code.as_str())
                    .trim();
                let vocab = profile
                    .and_then(|p| p.gemini_custom_vocabulary_override.as_ref())
                    .unwrap_or(&settings.gemini_custom_vocabulary);
                let _ = writeln!(
                    out,
                    "Gemini: mode={}, language={}, vocabulary={} terms",
                    gemini_mode_label(mode),
                    if lang.is_empty() { "auto" } else { lang },
                    vocab.len()
                );
            } else if preset == "openai"
                && crate::managers::openai_realtime_whisper::OpenAiRealtimeWhisperManager::is_realtime_model(
                    &settings.remote_stt.model_id,
                )
            {
                let _ = writeln!(
                    out,
                    "OpenAI Realtime: delay={}, flatten={}",
                    settings.openai_realtime_whisper_delay.as_str(),
                    if settings.openai_realtime_whisper_flatten_enabled {
                        "On"
                    } else {
                        "Off"
                    }
                );
            }
        }
        TranscriptionProvider::Local => {}
    }

    // LLM Post-Processing status from the common pipeline
    let llm_enabled_for_profile = profile
        .map(|p| p.llm_post_process_enabled)
        .unwrap_or(settings.post_process_enabled);
    if args.llm_post_processed || args.llm_post_process_requested || llm_enabled_for_profile {
        let provider_name = settings
            .active_post_process_provider()
            .map(|p| p.label.as_str())
            .unwrap_or(settings.post_process_provider_id.as_str());
        let llm_model = profile
            .and_then(|p| p.llm_model_override.as_deref())
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .or_else(|| {
                settings
                    .post_process_models
                    .get(&settings.post_process_provider_id)
                    .map(String::as_str)
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
            })
            .unwrap_or("(default)");
        let status = if args.llm_post_processed {
            "Applied"
        } else if args.llm_post_process_requested {
            "Enabled (unchanged/skipped)"
        } else {
            "Enabled"
        };
        let _ = writeln!(
            out,
            "LLM Post-Processing: {} ({} · {})",
            status, provider_name, llm_model
        );
    } else {
        let _ = writeln!(out, "LLM Post-Processing: Off");
    }

    let prompt_display = args
        .stt_prompt
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or("(none)");
    let _ = write!(out, "STT Prompt: {}", prompt_display);
    out
}

async fn wait_for_benchmark_cancel() {
    while !CANCEL_REQUESTED.load(Ordering::SeqCst) {
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

/// Post-processing shows the shared "thinking" overlay, which Benchmark has no
/// dictation flow to hide. Hide it on every exit unless dictation now owns it.
struct ThinkingOverlayGuard<'a>(&'a AppHandle);

impl Drop for ThinkingOverlayGuard<'_> {
    fn drop(&mut self) {
        if ensure_dictation_idle(self.0).is_ok() {
            crate::overlay::hide_recording_overlay(self.0);
        }
    }
}

fn ensure_dictation_idle(app: &AppHandle) -> Result<(), String> {
    let session_state = app.state::<ManagedSessionState>();
    let guard = session_state
        .lock()
        .map_err(|_| "Failed to inspect session state".to_string())?;
    if !matches!(*guard, SessionState::Idle) {
        return Err(
            "Finish the active dictation recording or transcription before recording a benchmark clip."
                .to_string(),
        );
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn benchmark_start_recording(app: AppHandle) -> Result<(), String> {
    ensure_dictation_idle(&app)?;
    // Detect an unreadable index before capturing audio we cannot register.
    with_state_mut(&app, false, |_, _| Ok(()))?;
    // Reserve first, then check the run flag: `benchmark_run_single` does the
    // mirror order, so a concurrent start and run cannot both proceed.
    let _start_guard = RecordingStartGuard::acquire()?;
    if IS_RUNNING.load(Ordering::SeqCst) {
        return Err("Cannot record while a benchmark run is in progress.".to_string());
    }
    {
        let guard = ACTIVE_RECORDING
            .lock()
            .map_err(|_| "Benchmark recorder lock poisoned".to_string())?;
        if guard.is_some() {
            return Err("Benchmark recording is already active.".to_string());
        }
    }

    let settings = get_settings(&app);
    let selected_microphone = settings.selected_microphone.clone();
    let selected_channel = settings.selected_channel;
    #[cfg(target_os = "macos")]
    let airpods_mode = settings.airpods_mode;

    let started = tauri::async_runtime::spawn_blocking(
        move || -> Result<ActiveBenchmarkRecording, String> {
            let (device, device_name) = resolve_input_device(selected_microphone.as_deref());
            let mut recorder = AudioRecorder::new()
                .map_err(|err| format!("Failed to create benchmark recorder: {err}"))?
                .with_selected_channel(selected_channel)
                .with_microphone_input_boost_db(0.0)
                .with_microphone_noise_cancellation_enabled(false);
            #[cfg(target_os = "macos")]
            recorder.set_airpods_mode(airpods_mode);

            recorder
                .open_with_source(device, AudioCaptureSource::Microphone)
                .map_err(|err| format!("Failed to open microphone: {err}"))?;
            let ready_rx = recorder.start().map_err(|err| {
                let _ = recorder.close();
                format!("Failed to start benchmark recording: {err}")
            })?;
            let _ = ready_rx.recv_timeout(READY_WAIT_TIMEOUT);

            Ok(ActiveBenchmarkRecording {
                recorder,
                device_name,
                started_at_ms: now_unix_ms(),
            })
        },
    )
    .await
    .map_err(|err| format!("Benchmark recorder task failed: {err}"))??;

    let mut guard = ACTIVE_RECORDING
        .lock()
        .map_err(|_| "Benchmark recorder lock poisoned".to_string())?;
    if guard.is_some() {
        let mut extra = started.recorder;
        let _ = extra.stop();
        let _ = extra.close();
        return Err("Benchmark recording is already active.".to_string());
    }
    *guard = Some(started);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn benchmark_stop_recording(app: AppHandle) -> Result<BenchmarkClipInfo, String> {
    let active = {
        let mut guard = ACTIVE_RECORDING
            .lock()
            .map_err(|_| "Benchmark recorder lock poisoned".to_string())?;
        guard
            .take()
            .ok_or_else(|| "No active benchmark recording.".to_string())?
    };

    let (samples, device_name) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(Vec<f32>, String), String> {
            let mut recorder = active.recorder;
            let report = recorder
                .stop_with_report()
                .map_err(|err| format!("Failed to stop benchmark recording: {err}"))?;
            let _ = recorder.close();
            Ok((report.samples, active.device_name))
        },
    )
    .await
    .map_err(|err| format!("Benchmark stop task failed: {err}"))??;

    if samples.len() < MIN_CLIP_SAMPLES {
        return Err(
            "Recorded clip is too short or empty. Speak a bit longer and check your microphone."
                .to_string(),
        );
    }

    let now_ms = now_unix_ms();
    let seq = NEXT_SEQ_ID.fetch_add(1, Ordering::Relaxed);
    let clip_id = format!("clip-{now_ms}-{seq}");
    let duration_seconds = samples.len() as f64 / WHISPER_SAMPLE_RATE as f64;
    let sample_count = samples.len().min(u32::MAX as usize) as u32;

    let dir = benchmark_dir(&app)?;
    let wav_path = clip_wav_path(&dir, &clip_id)?;
    let wav_write_path = wav_path.clone();
    tauri::async_runtime::spawn_blocking(move || save_wav_file(&wav_write_path, &samples))
        .await
        .map_err(|err| format!("Failed to save benchmark clip WAV: {err}"))?
        .map_err(|err| format!("Failed to write benchmark clip WAV: {err}"))?;

    let saved = with_state_mut(&app, true, |_dir, state| {
        let number = state.next_clip_number.max(1);
        state.next_clip_number = number.saturating_add(1);
        let clip = BenchmarkClipInfo {
            id: clip_id,
            name: format!("Clip #{number}"),
            reference_text: None,
            duration_seconds,
            sample_count,
            device_name,
            recorded_at_ms: now_ms,
        };
        state.clips.insert(0, clip.clone());
        Ok(clip)
    });
    if saved.is_err() {
        let _ = fs::remove_file(&wav_path);
    }
    saved
}

/// Label shown as the clip's "device" for audio copied from History; also how
/// runs recognize History clips. History recordings already went through the
/// dictation-time boost and denoising (and VAD, except for live dictation).
const HISTORY_CLIP_DEVICE_LABEL: &str = "History recording (already processed at capture)";

/// Boost, noise cancellation and Filter Silence for a run. History clips were
/// already boosted and denoised at capture, so those steps require an explicit
/// override. Filter Silence follows the settings because live dictation saves
/// its History audio before silence filtering.
fn resolve_clip_preprocessing(
    request: &BenchmarkRunRequest,
    settings: &AppSettings,
    clip_device_name: &str,
) -> (f32, BenchmarkNoiseCancellation, bool) {
    let is_history_clip = clip_device_name == HISTORY_CLIP_DEVICE_LABEL;
    let boost_db = sanitize_microphone_input_boost_db(
        request.boost_db_override.unwrap_or_else(|| {
            if is_history_clip {
                return 0.0;
            }
            let device_for_lookup = if clip_device_name == "Default" {
                None
            } else {
                Some(clip_device_name)
            };
            settings.microphone_input_boost_db_for_device(device_for_lookup)
        }),
    );
    let noise_cancellation = request
        .noise_cancellation_method_override
        .unwrap_or_else(|| match request.noise_cancellation_override {
            // Older callers used `true` to explicitly request RNNoise.
            Some(true) => BenchmarkNoiseCancellation::Rnnoise,
            Some(false) => BenchmarkNoiseCancellation::Off,
            None if is_history_clip || !settings.microphone_noise_cancellation_enabled => {
                BenchmarkNoiseCancellation::Off
            }
            None => match settings.microphone_noise_cancellation_method {
                MicrophoneNoiseCancellationMethod::Rnnoise => BenchmarkNoiseCancellation::Rnnoise,
                MicrophoneNoiseCancellationMethod::DpdfNet4 => BenchmarkNoiseCancellation::DpdfNet4,
            },
        });
    let filter_silence = request
        .filter_silence_override
        .unwrap_or(settings.filter_silence);
    (boost_db, noise_cancellation, filter_silence)
}

/// Copies a 16 kHz mono WAV into the benchmark dir as an independent clip and
/// persists `state.json`. The source file is never referenced afterwards, so
/// History retention or deletion cannot break the clip.
fn import_wav_into_benchmark_dir(
    src_wav: &Path,
    dir: &Path,
    state: &mut PersistedBenchmarkState,
    device_label: String,
    name_suffix: Option<&str>,
) -> Result<BenchmarkClipInfo, String> {
    let spec = hound::WavReader::open(src_wav)
        .map_err(|err| format!("Failed to open recording: {err}"))?
        .spec();
    if spec.channels != 1 || spec.sample_rate != WHISPER_SAMPLE_RATE {
        return Err(format!(
            "Unsupported recording format ({} Hz, {} channels); expected 16 kHz mono.",
            spec.sample_rate, spec.channels
        ));
    }
    let samples =
        read_wav_samples(src_wav).map_err(|err| format!("Failed to read recording: {err}"))?;
    if samples.len() < MIN_CLIP_SAMPLES {
        return Err("Recording is too short or empty to benchmark.".to_string());
    }

    let now_ms = now_unix_ms();
    let seq = NEXT_SEQ_ID.fetch_add(1, Ordering::Relaxed);
    let clip_id = format!("clip-{now_ms}-{seq}");
    let wav_path = clip_wav_path(dir, &clip_id)?;
    save_wav_file(&wav_path, &samples)
        .map_err(|err| format!("Failed to write benchmark clip WAV: {err}"))?;

    let number = state.next_clip_number.max(1);
    let clip = BenchmarkClipInfo {
        id: clip_id,
        name: match name_suffix {
            Some(suffix) => format!("Clip #{number} · {suffix}"),
            None => format!("Clip #{number}"),
        },
        reference_text: None,
        duration_seconds: samples.len() as f64 / WHISPER_SAMPLE_RATE as f64,
        sample_count: samples.len().min(u32::MAX as usize) as u32,
        device_name: device_label,
        recorded_at_ms: now_ms,
    };
    let previous_next = state.next_clip_number;
    state.next_clip_number = number.saturating_add(1);
    state.clips.insert(0, clip.clone());
    if let Err(err) = save_state_to_disk(dir, state) {
        state.clips.remove(0);
        state.next_clip_number = previous_next;
        let _ = fs::remove_file(&wav_path);
        return Err(err);
    }
    Ok(clip)
}

#[tauri::command]
#[specta::specta]
pub async fn benchmark_import_history_entry(
    app: AppHandle,
    history_manager: tauri::State<'_, std::sync::Arc<crate::managers::history::HistoryManager>>,
    history_id: i64,
) -> Result<BenchmarkClipInfo, String> {
    if benchmark_recording_busy()? {
        return Err("Stop the active benchmark recording first.".to_string());
    }

    let entry = history_manager
        .get_entry_by_id(history_id)
        .await
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "History entry not found.".to_string())?;
    if !matches!(
        entry.action_type.as_str(),
        "transcribe" | crate::managers::history::ACTION_TYPE_CANCELLED_RECORDING
    ) || entry.file_name.trim().is_empty()
    {
        return Err("This history entry has no recording to benchmark.".to_string());
    }
    let src_path = history_manager
        .get_audio_file_path(&entry.file_name)
        .map_err(|err| err.to_string())?;

    tauri::async_runtime::spawn_blocking(move || {
        with_state_mut(&app, false, |dir, state| {
            import_wav_into_benchmark_dir(
                &src_path,
                dir,
                state,
                HISTORY_CLIP_DEVICE_LABEL.to_string(),
                Some("History"),
            )
        })
    })
    .await
    .map_err(|err| format!("Benchmark import task failed: {err}"))?
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_get_state(app: AppHandle) -> Result<BenchmarkStateSnapshot, String> {
    let recording_started_at_ms = ACTIVE_RECORDING
        .lock()
        .map_err(|_| "Benchmark recorder lock poisoned".to_string())?
        .as_ref()
        .map(|active| active.started_at_ms);
    let recording_starting =
        recording_started_at_ms.is_none() && RECORDING_STARTING.load(Ordering::SeqCst);
    with_state_mut(&app, false, |_dir, state| {
        Ok(BenchmarkStateSnapshot {
            clips: state.clips.clone(),
            results: state.results.clone(),
            is_running: IS_RUNNING.load(Ordering::SeqCst),
            progress: RUN_PROGRESS.lock().unwrap_or_else(|err| err.into_inner()).clone(),
            recording_started_at_ms,
            recording_starting,
        })
    })
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_get_clip_wav(app: AppHandle, clip_id: String) -> Result<Vec<u8>, String> {
    let dir = benchmark_dir(&app)?;
    let wav_path = clip_wav_path(&dir, &clip_id)?;
    fs::read(&wav_path).map_err(|err| format!("Failed to read benchmark clip WAV: {err}"))
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_update_clip(
    app: AppHandle,
    clip_id: String,
    name: Option<String>,
    reference_text: Option<String>,
) -> Result<BenchmarkClipInfo, String> {
    let name = name.as_deref().map(str::trim);
    if name == Some("") {
        return Err("Benchmark clip name cannot be empty.".to_string());
    }

    with_state_mut(&app, true, |_dir, state| {
        let clip = state
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| "Selected benchmark clip was not found.".to_string())?;
        if let Some(name) = name {
            clip.name = name.to_owned();
        }
        if let Some(reference_text) = reference_text.as_deref().map(str::trim) {
            clip.reference_text = (!reference_text.is_empty()).then(|| reference_text.to_owned());
        }
        Ok(clip.clone())
    })
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_delete_clip(app: AppHandle, clip_id: String) -> Result<(), String> {
    let removed = with_state_mut(&app, true, |_dir, state| {
        // Checked under the state lock: a run marks itself running before it
        // reads the clip, so a run either sees the clip or sees it gone.
        if IS_RUNNING.load(Ordering::SeqCst) {
            return Err("Cannot delete a clip while a benchmark run is in progress.".to_string());
        }
        let before = state.clips.len();
        state.clips.retain(|clip| clip.id != clip_id);
        // Keep existing benchmark results intact so the user can delete them manually.
        Ok(state.clips.len() != before)
    })?;
    // Delete the WAV only after state.json no longer lists the clip.
    if removed {
        if let Ok(wav_path) = clip_wav_path(&benchmark_dir(&app)?, &clip_id) {
            let _ = fs::remove_file(wav_path);
        }
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_delete_result(app: AppHandle, result_id: String) -> Result<(), String> {
    with_state_mut(&app, true, |_dir, state| {
        state.results.retain(|item| item.id != result_id);
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_clear_results(app: AppHandle, clip_id: Option<String>) -> Result<(), String> {
    with_state_mut(&app, true, |_dir, state| {
        match clip_id.as_deref() {
            Some(target_clip_id) => state
                .results
                .retain(|item| item.clip_id != target_clip_id),
            None => state.results.clear(),
        }
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub fn benchmark_cancel_run() {
    CANCEL_REQUESTED.store(true, Ordering::SeqCst);
    let replay_id = ACTIVE_REPLAY_ID.load(Ordering::SeqCst);
    if replay_id != 0 {
        crate::managers::history_replay::cancel(replay_id);
    }
}

#[tauri::command]
#[specta::specta]
pub async fn benchmark_run_single(
    app: AppHandle,
    request: BenchmarkRunRequest,
) -> Result<BenchmarkRunResult, String> {
    let _run_guard = BenchmarkRunGuard::acquire()?;
    if benchmark_recording_busy()? {
        return Err("Stop recording before running a benchmark.".to_string());
    }
    let settings = get_settings(&app);
    run_benchmark_step(&app, request, settings).await
}

#[tauri::command]
#[specta::specta]
pub async fn benchmark_run_batch(
    app: AppHandle,
    requests: Vec<BenchmarkRunRequest>,
    on_event: Channel<BenchmarkRunEvent>,
) -> Result<(), String> {
    let _run_guard = BenchmarkRunGuard::acquire()?;
    if benchmark_recording_busy()? {
        return Err("Stop recording before running a benchmark.".to_string());
    }

    // A sweep must keep the profile and model from its start, even while the
    // user navigates to other settings and changes the active profile or model.
    let settings = get_settings(&app);
    run_benchmark_batch_steps(requests, on_event, settings, |request, settings| {
        run_benchmark_step(&app, request, settings)
    })
    .await
}

async fn run_benchmark_batch_steps<F>(
    requests: Vec<BenchmarkRunRequest>,
    on_event: Channel<BenchmarkRunEvent>,
    settings: AppSettings,
    mut run_step: impl FnMut(BenchmarkRunRequest, AppSettings) -> F,
) -> Result<(), String>
where
    F: Future<Output = Result<BenchmarkRunResult, String>>,
{
    let total = requests.len();
    for (index, request) in requests.into_iter().enumerate() {
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
        }
        let progress = BenchmarkRunProgress {
            current: index + 1,
            total,
            step_label: request.label.clone().unwrap_or_default(),
        };
        *RUN_PROGRESS.lock().unwrap_or_else(|err| err.into_inner()) = Some(progress.clone());
        let _ = on_event.send(BenchmarkRunEvent::Progress(progress));
        let result = run_step(request, settings.clone()).await?;
        let _ = on_event.send(BenchmarkRunEvent::Result(result));
    }
    Ok(())
}

async fn run_benchmark_step(
    app: &AppHandle,
    request: BenchmarkRunRequest,
    mut effective_settings: AppSettings,
) -> Result<BenchmarkRunResult, String> {
    let (clip_info, wav_path) = with_state_mut(app, false, |dir, state| {
        let info = state
            .clips
            .iter()
            .find(|c| c.id == request.clip_id)
            .cloned()
            .ok_or_else(|| "Selected benchmark clip was not found.".to_string())?;
        let wav = clip_wav_path(dir, &info.id)?;
        Ok((info, wav))
    })?;

    let raw_samples = tauri::async_runtime::spawn_blocking(move || read_wav_samples(&wav_path))
        .await
        .map_err(|err| format!("Failed to load benchmark clip task: {err}"))?
        .map_err(|err| format!("Failed to load benchmark clip WAV: {err}"))?;

    if raw_samples.is_empty() {
        return Err("Selected benchmark clip contains no audio samples.".to_string());
    }

    if let Some(profile_id) = request
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if profile_id != "default" && effective_settings.transcription_profile(profile_id).is_none()
        {
            return Err(format!(
                "Transcription profile '{}' was not found.",
                profile_id
            ));
        }
        effective_settings.active_profile_id = profile_id.to_string();
    }

    let mut effective_settings = settings_for_history_transcription(effective_settings)?;
    if let Some(selection) = request.model_selection_override.as_ref() {
        apply_stt_model_selection(&mut effective_settings, selection)?;
    }

    let (effective_boost_db, effective_noise_cancellation, effective_filter_silence) =
        resolve_clip_preprocessing(&request, &effective_settings, &clip_info.device_name);
    let effective_vad_backend = request
        .vad_backend_override
        .unwrap_or(effective_settings.vad_backend);
    let effective_vad_threshold = request
        .vad_threshold_override
        .unwrap_or(effective_settings.vad_threshold)
        .clamp(0.1, 0.9);

    let microphone_method = effective_noise_cancellation.microphone_method();
    effective_settings.microphone_noise_cancellation_enabled = microphone_method.is_some();
    if let Some(method) = microphone_method {
        effective_settings.microphone_noise_cancellation_method = method;
    }
    effective_settings.filter_silence = effective_filter_silence;
    effective_settings.vad_backend = effective_vad_backend;
    effective_settings.vad_threshold = effective_vad_threshold;

    let is_live = should_use_live_streaming(&effective_settings);
    let profile_id = effective_settings.active_profile_id.clone();
    let profile_name = if profile_id == "default" {
        "Default".to_string()
    } else {
        effective_settings
            .transcription_profile(&profile_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| profile_id.clone())
    };
    let (provider_label, model_label) = provider_and_model_labels(&effective_settings);
    let language = effective_settings
        .transcription_profile(&profile_id)
        .map(|p| p.language.clone())
        .unwrap_or_else(|| effective_settings.selected_language.clone());
    let translate_to_english = effective_settings
        .transcription_profile(&profile_id)
        .map(|p| p.translate_to_english)
        .unwrap_or(effective_settings.translate_to_english);
    let stt_prompt = if effective_settings.transcription_provider
        == TranscriptionProvider::RemoteOpenAiCompatible
    {
        crate::settings::resolve_remote_stt_prompt(
            &effective_settings,
            effective_settings.transcription_profile(&profile_id),
        )
    } else {
        resolve_stt_prompt(
            effective_settings.transcription_profile(&profile_id),
            &effective_settings.transcription_prompts,
            &model_label,
        )
    };

    let run_label = request
        .label
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{} · {}", provider_label, model_label));

    let dpdfnet4_model_path = dpdfnet4::model_path(app);
    if effective_noise_cancellation == BenchmarkNoiseCancellation::DpdfNet4 {
        let model_ready = tokio::select! {
            result = dpdfnet4::ensure_model(&dpdfnet4_model_path) => result,
            _ = wait_for_benchmark_cancel() => {
                return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
            }
        };
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
        }
        model_ready.map_err(|err| format!("Could not prepare DPDFNet-4 for Benchmark: {err}"))?;
    }

    let preprocess_app = app.clone();
    let preprocess_settings = effective_settings.clone();
    let (processed_samples, denoise_duration) =
        tauri::async_runtime::spawn_blocking(move || -> Result<(Vec<f32>, Duration), String> {
            let boosted = apply_input_boost(&raw_samples, effective_boost_db);
            let started_at = Instant::now();
            let denoised =
                apply_noise_cancellation(boosted, effective_noise_cancellation, &dpdfnet4_model_path)
                    .map_err(|err| {
                        format!(
                            "Benchmark {} noise cancellation failed: {err}",
                            effective_noise_cancellation.label()
                        )
                    })?;
            let denoise_duration = started_at.elapsed();
            let processed = if !is_live && effective_filter_silence {
                apply_vad_filter(
                    &preprocess_app,
                    &denoised,
                    &preprocess_settings,
                    effective_vad_backend,
                )?
            } else {
                denoised
            };
            Ok((processed, denoise_duration))
        })
        .await
        .map_err(|err| format!("Audio preprocessing failed: {err}"))??;

    if CANCEL_REQUESTED.load(Ordering::SeqCst) {
        return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
    }

    let processed_duration_seconds = processed_samples.len() as f64 / WHISPER_SAMPLE_RATE as f64;
    let started_at = Instant::now();

    let (stt_text, error) = if processed_samples.is_empty() {
        (String::new(), None)
    } else if is_live {
        let replay_id = NEXT_REPLAY_ID.fetch_sub(1, Ordering::SeqCst);
        let guard = HistoryReplayGuard::start(app, replay_id, processed_samples.len())
            .map_err(|err| err.to_string())?;
        ACTIVE_REPLAY_ID.store(replay_id, Ordering::SeqCst);
        if CANCEL_REQUESTED.load(Ordering::SeqCst) {
            crate::managers::history_replay::cancel(replay_id);
        }
        let outcome = tokio::select! {
            biased;
            _ = guard.replay.cancelled() => Err(HISTORY_REPLAY_CANCELLED.to_string()),
            result = perform_history_live_transcription(
                app,
                &processed_samples,
                &effective_settings,
                &guard.replay,
            ) => result,
        };
        match outcome {
            Ok(text) => (text, None),
            Err(err)
                if err == HISTORY_REPLAY_CANCELLED || CANCEL_REQUESTED.load(Ordering::SeqCst) =>
            {
                return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
            }
            Err(err) => (String::new(), Some(err)),
        }
    } else {
        // Run in its own task: on Cancel the benchmark stops waiting, while the
        // request (or blocking local inference) finishes in the background with
        // its provider cleanup intact. The shared STT managers are not cancelled,
        // so dictation and History re-transcription are unaffected.
        let task_app = app.clone();
        let task_settings = effective_settings.clone();
        let task_profile_id = profile_id.clone();
        let transcription = tauri::async_runtime::spawn(async move {
            perform_transcription_for_profile_without_overlay(
                &task_app,
                processed_samples,
                Some(task_profile_id),
                &task_settings,
            )
            .await
        });
        let outcome = tokio::select! {
            outcome = transcription => outcome
                .map_err(|err| format!("Benchmark transcription task failed: {err}"))?,
            _ = wait_for_benchmark_cancel() => {
                return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
            }
        };
        benchmark_batch_transcript(outcome, CANCEL_REQUESTED.load(Ordering::SeqCst))?
    };

    if CANCEL_REQUESTED.load(Ordering::SeqCst) {
        return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
    }

    // Run through the exact same common post-processing pipeline (text replacements + profile LLM)
    // as normal dictation and History re-transcription.
    let (final_text, raw_text, llm_post_processed, llm_post_process_requested) =
        if error.is_none() && !stt_text.trim().is_empty() {
            // Post-processing has no provider-side state to clean up, so a
            // pending LLM request is simply dropped on Cancel.
            let _overlay_guard = ThinkingOverlayGuard(app);
            let processed = tokio::select! {
                processed = process_transcription_output_isolated(
                    app,
                    &effective_settings,
                    &stt_text,
                    Some(profile_id.as_str()),
                    "Benchmark",
                ) => processed,
                _ = wait_for_benchmark_cancel() => None,
            }
            .ok_or_else(|| BENCHMARK_CANCELLED_MESSAGE.to_string())?;

            if CANCEL_REQUESTED.load(Ordering::SeqCst) {
                return Err(BENCHMARK_CANCELLED_MESSAGE.to_string());
            }

            // `post_processed_text` is also set when only Text Replacements changed the
            // text, and `post_process_prompt` may be kept on failed attempts for history details.
            let llm_applied = processed.llm_post_processed;
            let raw_opt = if llm_applied || processed.final_text != stt_text {
                Some(stt_text)
            } else {
                None
            };
            (
                processed.final_text,
                raw_opt,
                llm_applied,
                processed.post_process_requested,
            )
        } else {
            (stt_text, None, false, false)
        };

    let duration_ms = started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let settings_text = format_settings_snapshot(&SettingsSnapshotArgs {
        settings: &effective_settings,
        clip_name: &clip_info.name,
        run_label: &run_label,
        profile_name: &profile_name,
        profile_id: &profile_id,
        provider_label: &provider_label,
        model_label: &model_label,
        is_live,
        language: &language,
        translate_to_english,
        device_name: &clip_info.device_name,
        clip_duration_seconds: clip_info.duration_seconds,
        processed_duration_seconds,
        duration_ms,
        boost_db: effective_boost_db,
        noise_cancellation: effective_noise_cancellation,
        denoise_duration,
        filter_silence_enabled: effective_filter_silence,
        vad_backend: effective_vad_backend,
        vad_threshold: effective_vad_threshold,
        stt_prompt: stt_prompt.as_deref(),
        llm_post_processed,
        llm_post_process_requested,
    });

    let now_ms = now_unix_ms();
    let result_seq = NEXT_SEQ_ID.fetch_add(1, Ordering::Relaxed);
    let result = BenchmarkRunResult {
        id: format!("bench-{now_ms}-{result_seq}"),
        clip_id: clip_info.id,
        clip_name: clip_info.name,
        timestamp_ms: now_ms,
        label: run_label,
        profile_name,
        provider_label,
        model_label,
        is_live,
        text: final_text,
        raw_text,
        llm_post_processed,
        error,
        duration_ms,
        clip_duration_seconds: clip_info.duration_seconds,
        processed_duration_seconds,
        settings_text,
    };

    with_state_mut(app, true, |_dir, state| {
        state.results.insert(0, result.clone());
        Ok(())
    })?;

    Ok(result)
}

fn benchmark_batch_transcript(
    outcome: TranscriptionOutcome,
    cancel_requested: bool,
) -> Result<(String, Option<String>), String> {
    match outcome {
        TranscriptionOutcome::Success(text, _) => Ok((text, None)),
        TranscriptionOutcome::Cancelled if cancel_requested => Err(BENCHMARK_CANCELLED_MESSAGE.to_string()),
        TranscriptionOutcome::Cancelled => Ok((
            String::new(),
            Some("Transcription was cancelled outside Benchmark.".to_string()),
        )),
        TranscriptionOutcome::Error { message, .. } => Ok((String::new(), Some(message))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_toolkit::constants::MAX_MICROPHONE_INPUT_BOOST_DB;
    use crate::settings::{get_default_settings, OpenAiRealtimeWhisperDelay};

    fn preprocessing_request(
        boost_db_override: Option<f32>,
        noise_cancellation_override: Option<bool>,
        filter_silence_override: Option<bool>,
    ) -> BenchmarkRunRequest {
        BenchmarkRunRequest {
            clip_id: "clip".to_string(),
            profile_id: None,
            model_selection_override: None,
            boost_db_override,
            noise_cancellation_override,
            noise_cancellation_method_override: None,
            filter_silence_override,
            vad_threshold_override: None,
            vad_backend_override: None,
            label: None,
        }
    }

    #[test]
    fn history_clips_skip_capture_boost_and_denoising_unless_overridden() {
        let mut settings = get_default_settings();
        settings.microphone_input_boost_db = 6.0;
        settings.microphone_noise_cancellation_enabled = true;
        settings.microphone_noise_cancellation_method = MicrophoneNoiseCancellationMethod::DpdfNet4;
        settings.filter_silence = true;

        assert_eq!(
            resolve_clip_preprocessing(
                &preprocessing_request(None, None, None),
                &settings,
                HISTORY_CLIP_DEVICE_LABEL,
            ),
            (0.0, BenchmarkNoiseCancellation::Off, true)
        );
        assert_eq!(
            resolve_clip_preprocessing(
                &preprocessing_request(Some(3.0), Some(true), Some(false)),
                &settings,
                HISTORY_CLIP_DEVICE_LABEL,
            ),
            (3.0, BenchmarkNoiseCancellation::Rnnoise, false)
        );
        let (boost_db, noise_cancellation, filter_silence) = resolve_clip_preprocessing(
            &preprocessing_request(None, None, None),
            &settings,
            "USB Mic",
        );
        assert!(boost_db > 0.0);
        assert_eq!(noise_cancellation, BenchmarkNoiseCancellation::DpdfNet4);
        assert!(filter_silence);

        let mut explicit = preprocessing_request(None, Some(false), None);
        explicit.noise_cancellation_method_override = Some(BenchmarkNoiseCancellation::DpdfNet4);
        assert_eq!(
            resolve_clip_preprocessing(&explicit, &settings, HISTORY_CLIP_DEVICE_LABEL),
            (0.0, BenchmarkNoiseCancellation::DpdfNet4, true)
        );

        explicit.noise_cancellation_method_override = Some(BenchmarkNoiseCancellation::Off);
        assert_eq!(
            resolve_clip_preprocessing(&explicit, &settings, "USB Mic").1,
            BenchmarkNoiseCancellation::Off
        );

        settings.microphone_noise_cancellation_enabled = false;
        assert_eq!(
            resolve_clip_preprocessing(
                &preprocessing_request(None, None, None),
                &settings,
                "USB Mic",
            )
            .1,
            BenchmarkNoiseCancellation::Off
        );
    }

    #[test]
    #[ignore = "requires a synthetic-noise fixture and the real DPDFNet-4 model"]
    fn benchmark_denoise_fixture() -> anyhow::Result<()> {
        let env_path = |key| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("Set {key} before running this test"))
        };
        let input_path = env_path("AIVORELAY_BENCHMARK_INPUT_WAV")?;
        let model_path = env_path("AIVORELAY_BENCHMARK_DPDFNET4_MODEL")?;
        let output_dir = env_path("AIVORELAY_BENCHMARK_OUTPUT_DIR")?;
        let spec = hound::WavReader::open(&input_path)?.spec();
        anyhow::ensure!(
            spec.channels == 1
                && spec.sample_rate == WHISPER_SAMPLE_RATE
                && spec.bits_per_sample == 16
                && spec.sample_format == hound::SampleFormat::Int,
            "Expected a 16 kHz mono 16-bit PCM WAV"
        );
        let input = read_wav_samples(&input_path)?;
        anyhow::ensure!(input.len() >= MIN_CLIP_SAMPLES, "Input WAV is too short");
        fs::create_dir_all(&output_dir)?;

        for (method, filename) in [
            (BenchmarkNoiseCancellation::Off, "off.wav"),
            (BenchmarkNoiseCancellation::Rnnoise, "rnnoise.wav"),
            (BenchmarkNoiseCancellation::DpdfNet4, "dpdfnet4.wav"),
        ] {
            let samples = input.clone();
            let started_at = Instant::now();
            let output = apply_noise_cancellation(samples, method, &model_path)
                .map_err(|err| anyhow::anyhow!("{} failed: {err}", method.label()))?;
            let elapsed = started_at.elapsed();
            assert_eq!(output.len(), input.len(), "{}", method.label());
            assert!(
                output.iter().all(|sample| sample.is_finite()),
                "{} produced a non-finite sample",
                method.label()
            );
            if method == BenchmarkNoiseCancellation::Off {
                assert_eq!(output, input);
            } else {
                assert_ne!(
                    output,
                    input,
                    "{} did not modify the noisy fixture",
                    method.label()
                );
            }
            save_wav_file(output_dir.join(filename), &output)?;
            println!(
                "{}: {} samples, {:.2} ms, {}",
                method.label(),
                output.len(),
                elapsed.as_secs_f64() * 1000.0,
                filename,
            );
        }
        Ok(())
    }

    static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(1);

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(prefix: &str) -> Self {
            let unique = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "aivorelay-{prefix}-{}-{}-{unique}",
                std::process::id(),
                now_unix_ms()
            ));
            fs::create_dir_all(&dir).expect("create isolated benchmark temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample_clip(id: &str, name: &str) -> BenchmarkClipInfo {
        BenchmarkClipInfo {
            id: id.to_string(),
            name: name.to_string(),
            reference_text: None,
            duration_seconds: 1.5,
            sample_count: 24_000,
            device_name: "Test Mic".to_string(),
            recorded_at_ms: 1_700_000_000_000,
        }
    }

    fn sample_result(id: &str, clip_id: &str, clip_name: &str) -> BenchmarkRunResult {
        BenchmarkRunResult {
            id: id.to_string(),
            clip_id: clip_id.to_string(),
            clip_name: clip_name.to_string(),
            timestamp_ms: 1_700_000_001_000,
            label: "Current".to_string(),
            profile_name: "Default".to_string(),
            provider_label: "Local".to_string(),
            model_label: "whisper-large-v3-turbo".to_string(),
            is_live: false,
            text: "Hello world".to_string(),
            raw_text: None,
            llm_post_processed: false,
            error: None,
            duration_ms: 350,
            clip_duration_seconds: 1.5,
            processed_duration_seconds: 1.5,
            settings_text: "Clip: Clip #1".to_string(),
        }
    }

    #[tokio::test]
    async fn batch_streams_ordered_results_and_stops_before_the_next_step_on_cancel() {
        let guard = BenchmarkRunGuard::acquire().unwrap();
        let mut settings = get_default_settings();
        settings.selected_model = "starting-model".to_string();
        let requests = ["first", "second", "third"]
            .into_iter()
            .map(|label| BenchmarkRunRequest {
                clip_id: "test-clip".to_string(),
                profile_id: None,
                model_selection_override: None,
                boost_db_override: None,
                noise_cancellation_override: None,
                noise_cancellation_method_override: None,
                filter_silence_override: None,
                vad_threshold_override: None,
                vad_backend_override: None,
                label: Some(label.to_string()),
            })
            .collect();
        let (send_event, mut events) = tokio::sync::mpsc::unbounded_channel();
        let on_event = Channel::new(move |body| {
            send_event
                .send(body.deserialize::<serde_json::Value>().unwrap())
                .unwrap();
            Ok(())
        });

        let outcome = run_benchmark_batch_steps(
            requests,
            on_event,
            settings,
            |request, mut settings| async move {
                assert!(BenchmarkRunGuard::acquire().is_err());
                assert_eq!(settings.selected_model, "starting-model");
                let label = request.label.unwrap();
                let mut result = sample_result(&label, &request.clip_id, "Test clip");
                result.model_label = std::mem::take(&mut settings.selected_model);
                if label == "second" {
                    benchmark_cancel_run();
                }
                Ok(result)
            },
        )
        .await;

        assert_eq!(outcome.unwrap_err(), BENCHMARK_CANCELLED_MESSAGE);
        for (current, label) in [(1, "first"), (2, "second")] {
            assert_eq!(
                events.try_recv().unwrap(),
                serde_json::json!({"type": "progress", "data": {
                    "current": current, "total": 3, "stepLabel": label,
                }}),
            );
            let result = events.try_recv().unwrap();
            assert_eq!(result["type"], "result");
            assert_eq!(result["data"]["id"], label);
            assert_eq!(result["data"]["modelLabel"], "starting-model");
        }
        assert!(events.try_recv().is_err());
        assert_eq!(RUN_PROGRESS.lock().unwrap().as_ref().unwrap().current, 2);
        drop(guard);
        assert!(RUN_PROGRESS.lock().unwrap().is_none());
        let _next_run = BenchmarkRunGuard::acquire().unwrap();
        assert!(!CANCEL_REQUESTED.load(Ordering::SeqCst));
    }

    #[test]
    fn a_shared_provider_cancel_is_a_step_error_unless_the_user_cancelled_the_benchmark() {
        let (text, error) = benchmark_batch_transcript(TranscriptionOutcome::Cancelled, false).unwrap();
        assert!(text.is_empty());
        assert_eq!(error.as_deref(), Some("Transcription was cancelled outside Benchmark."));
        assert_eq!(
            benchmark_batch_transcript(TranscriptionOutcome::Cancelled, true).unwrap_err(),
            BENCHMARK_CANCELLED_MESSAGE,
        );
    }

    #[test]
    fn boost_zero_leaves_samples_unchanged_and_clamps_high_values() {
        let input = vec![0.1, -0.25, 0.5];
        assert_eq!(apply_input_boost(&input, 0.0), input);

        let boosted = apply_input_boost(&[0.5, -0.5], 100.0);
        let expected_gain = 10f32.powf(MAX_MICROPHONE_INPUT_BOOST_DB / 20.0);
        assert_eq!(boosted[0], (0.5 * expected_gain).clamp(-1.0, 1.0));
        assert_eq!(boosted[1], (-0.5 * expected_gain).clamp(-1.0, 1.0));
    }

    #[test]
    fn rnnoise_preserves_sample_count_including_partial_tail() {
        let samples = vec![0.05f32; RNNOISE_FRAME_SAMPLES + 123];
        let output = apply_rnnoise(&samples).expect("RNNoise should succeed");
        assert_eq!(output.len(), samples.len());
    }

    #[test]
    fn settings_snapshot_formats_clear_plain_text_without_secrets() {
        let mut settings = get_default_settings();
        settings.custom_words_enabled = true;
        settings.custom_words = vec!["AivoRelay".to_string()];
        settings.post_process_enabled = true;

        let text = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &settings,
            clip_name: "Clip #1",
            run_label: "Boost +6 dB",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "Local",
            model_label: "whisper-large-v3-turbo",
            is_live: false,
            language: "ru",
            translate_to_english: false,
            device_name: "USB Mic",
            clip_duration_seconds: 4.5,
            processed_duration_seconds: 3.9,
            duration_ms: 820,
            boost_db: 6.0,
            noise_cancellation: BenchmarkNoiseCancellation::DpdfNet4,
            denoise_duration: Duration::from_micros(1234),
            filter_silence_enabled: true,
            vad_backend: VadBackend::Silero,
            vad_threshold: 0.5,
            stt_prompt: None,
            llm_post_processed: true,
            llm_post_process_requested: true,
        });
        assert!(text.contains("Clip: Clip #1"));
        assert!(text.contains("Run: Boost +6 dB"));
        assert!(text.contains("Microphone Input Boost: +6 dB"));
        assert!(text.contains("Noise Cancellation: DPDFNet-4"));
        assert!(text.contains("Noise cancellation time: 1.23 ms"));
        assert!(text.contains("Filter Silence (VAD): On (Silero, sensitivity 0.5)"));
        assert!(text.contains("Clip duration: 4.50 s (after Filter Silence: 3.90 s)"));
        assert!(text.contains("Custom Words: On (1 words)"));
        assert!(text.contains("LLM Post-Processing: Applied"));
    }

    #[test]
    fn clip_id_validation_rejects_path_traversal() {
        assert!(is_safe_clip_id("clip-1700000-1"));
        assert!(!is_safe_clip_id("../secret"));
        assert!(!is_safe_clip_id("clip/sub"));
        assert!(!is_safe_clip_id(""));
    }

    #[test]
    fn state_persistence_roundtrip_and_drops_missing_wav_clips() {
        let temp_dir = TempTestDir::new("bench-roundtrip");
        let keep_wav = clip_wav_path(temp_dir.path(), "clip-keep").expect("valid clip id");
        save_wav_file(&keep_wav, &[0.0f32; 320]).expect("write wav for existing clip");

        let state = PersistedBenchmarkState {
            next_clip_number: 7,
            clips: vec![
                sample_clip("clip-keep", "Clip #5"),
                sample_clip("clip-missing", "Clip #6"),
            ],
            results: vec![
                sample_result("res-1", "clip-keep", "Clip #5"),
                sample_result("res-2", "clip-missing", "Clip #6"),
            ],
        };
        save_state_to_disk(temp_dir.path(), &state).expect("persist benchmark state");

        let reloaded = load_state_from_disk(temp_dir.path()).unwrap();
        assert_eq!(reloaded.next_clip_number, 7);
        assert_eq!(reloaded.clips.len(), 1);
        assert_eq!(reloaded.clips[0].id, "clip-keep");
        assert_eq!(reloaded.results.len(), 2);
        assert_eq!(reloaded.results[0].id, "res-1");
        assert_eq!(reloaded.results[1].id, "res-2");
        assert_eq!(reloaded.results[1].clip_id, "clip-missing");
    }

    #[test]
    fn unreadable_index_cannot_be_mistaken_for_a_new_library() {
        let dir = TempTestDir::new("bench-read-retry");
        let path = dir.path().join(BENCHMARK_STATE_FILE);
        assert_eq!(load_state_from_disk(dir.path()).unwrap().next_clip_number, 1);

        fs::create_dir(&path).unwrap();
        assert!(load_state_from_disk(dir.path()).is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, r#"{"clips":"unexpected"}"#).unwrap();
        assert!(load_state_from_disk(dir.path()).is_err());

        let mut original = PersistedBenchmarkState::default();
        original.results.push(sample_result("kept", "clip", "Original"));
        save_state_to_disk(dir.path(), &original).unwrap();
        assert_eq!(load_state_from_disk(dir.path()).unwrap().results[0].id, "kept");
    }

    #[test]
    fn corrupt_state_json_starts_fresh_only_after_preserving_the_original() {
        let dir = TempTestDir::new("bench-corrupt");
        fs::write(dir.path().join(BENCHMARK_STATE_FILE), "{not-valid-json").unwrap();
        let fresh = load_state_from_disk(dir.path()).unwrap();
        assert!(fresh.clips.is_empty() && fresh.results.is_empty());
        assert_eq!(fresh.next_clip_number, 1);
        save_state_to_disk(dir.path(), &fresh).unwrap();
        let backup = fs::read_dir(dir.path()).unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().ends_with(".corrupt.json")).unwrap();
        assert_eq!(fs::read_to_string(backup).unwrap(), "{not-valid-json");
    }

    #[test]
    fn import_wav_creates_independent_clip_and_survives_source_removal() {
        let source_dir = TempTestDir::new("bench-import-src");
        let bench_dir = TempTestDir::new("bench-import-dst");
        let src_wav = source_dir.path().join("aivorelay-1.wav");
        save_wav_file(&src_wav, &vec![0.25f32; 8_000]).expect("write source wav");

        let mut state = PersistedBenchmarkState {
            next_clip_number: 3,
            clips: vec![sample_clip("clip-old", "Clip #2")],
            results: Vec::new(),
        };
        let clip = import_wav_into_benchmark_dir(
            &src_wav,
            bench_dir.path(),
            &mut state,
            "History".to_string(),
            Some("History"),
        )
        .expect("import history wav");

        assert_eq!(clip.name, "Clip #3 · History");
        assert_eq!(clip.sample_count, 8_000);
        assert!((clip.duration_seconds - 0.5).abs() < 1e-9);
        assert_eq!(state.next_clip_number, 4);
        assert_eq!(state.clips[0].id, clip.id);

        fs::remove_file(&src_wav).expect("remove source wav");
        let copy = clip_wav_path(bench_dir.path(), &clip.id).expect("valid clip id");
        assert_eq!(read_wav_samples(&copy).expect("read copy").len(), 8_000);
        let reloaded = load_state_from_disk(bench_dir.path()).unwrap();
        assert_eq!(reloaded.next_clip_number, 4);
        assert_eq!(reloaded.clips.len(), 1, "only clips with a WAV on disk survive reload");
        assert_eq!(reloaded.clips[0].id, clip.id);
    }

    #[test]
    fn import_wav_rejects_missing_or_too_short_audio() {
        let source_dir = TempTestDir::new("bench-import-bad-src");
        let bench_dir = TempTestDir::new("bench-import-bad-dst");
        let short_wav = source_dir.path().join("short.wav");
        save_wav_file(&short_wav, &[0.1f32; 100]).expect("write short wav");

        let mut state = PersistedBenchmarkState {
            next_clip_number: 5,
            clips: vec![sample_clip("clip-old", "Clip #4")],
            results: Vec::new(),
        };
        let missing_wav = source_dir.path().join("missing.wav");
        for src in [short_wav.as_path(), missing_wav.as_path()] {
            let result = import_wav_into_benchmark_dir(
                src,
                bench_dir.path(),
                &mut state,
                "History".to_string(),
                None,
            );
            assert!(result.is_err());
        }
        assert_eq!(state.next_clip_number, 5);
        assert_eq!(state.clips.len(), 1);
        assert!(!bench_dir.path().join(BENCHMARK_STATE_FILE).exists());
    }

    #[test]
    fn settings_snapshot_covers_provider_details_and_llm_states() {
        let fake_api_key = "sk-benchmark-fake-secret-99999";
        let fake_connector_password = "benchmark-fake-connector-password-77777";

        let make_base_settings = || {
            let mut settings = get_default_settings();
            let provider_id = settings.post_process_provider_id.clone();
            settings
                .post_process_api_keys
                .insert(provider_id, fake_api_key.to_string());
            settings
                .post_process_api_keys
                .insert("openai".to_string(), fake_api_key.to_string());
            settings.connector_password = fake_connector_password.into();
            settings
        };

        let assert_no_secrets = |snapshot: &str| {
            assert!(!snapshot.contains(fake_api_key));
            assert!(!snapshot.contains(fake_connector_password));
        };

        // 1. Soniox (live mode, language_hints, strict, normalized context_terms, bypassed VAD, LLM Off)
        let mut soniox_settings = make_base_settings();
        soniox_settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        soniox_settings.soniox_language_hints = vec!["en".to_string(), "uk".to_string()];
        soniox_settings.soniox_language_hints_strict = true;
        soniox_settings.soniox_context_terms = vec![
            " AivoRelay ".to_string(),
            "".to_string(),
            "   ".to_string(),
            "AivoRelay".to_string(),
            "Soniox".to_string(),
        ];
        soniox_settings.post_process_enabled = false;
        let soniox_snapshot = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &soniox_settings,
            clip_name: "Clip #1",
            run_label: "Soniox Live",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "Soniox",
            model_label: "stt-rt-v6",
            is_live: true,
            language: "auto",
            translate_to_english: false,
            device_name: "Default",
            clip_duration_seconds: 3.0,
            processed_duration_seconds: 3.0,
            duration_ms: 400,
            boost_db: 0.0,
            noise_cancellation: BenchmarkNoiseCancellation::Off,
            denoise_duration: Duration::ZERO,
            filter_silence_enabled: true,
            vad_backend: VadBackend::Silero,
            vad_threshold: 0.5,
            stt_prompt: None,
            llm_post_processed: false,
            llm_post_process_requested: false,
        });
        assert!(soniox_snapshot.contains("Mode: Live streaming"));
        assert!(soniox_snapshot.contains("Filter Silence (VAD): Bypassed in live mode"));
        assert!(soniox_snapshot.contains("Soniox language hints: en, uk (strict: On)"));
        assert!(soniox_snapshot.contains("Soniox context terms: 2"));
        assert!(soniox_snapshot.contains("LLM Post-Processing: Off"));
        assert_no_secrets(&soniox_snapshot);

        // 2. Deepgram (smart_format, interim_results, LLM Enabled unchanged/skipped)
        let mut deepgram_settings = make_base_settings();
        deepgram_settings.transcription_provider = TranscriptionProvider::RemoteDeepgram;
        deepgram_settings.deepgram_smart_format = true;
        deepgram_settings.deepgram_interim_results = false;
        deepgram_settings.post_process_enabled = true;
        let deepgram_snapshot = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &deepgram_settings,
            clip_name: "Clip #2",
            run_label: "Deepgram Batch",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "Deepgram",
            model_label: "nova-3",
            is_live: false,
            language: "en",
            translate_to_english: false,
            device_name: "USB Mic",
            clip_duration_seconds: 2.5,
            processed_duration_seconds: 2.5,
            duration_ms: 310,
            boost_db: 0.0,
            noise_cancellation: BenchmarkNoiseCancellation::Off,
            denoise_duration: Duration::ZERO,
            filter_silence_enabled: false,
            vad_backend: VadBackend::Silero,
            vad_threshold: 0.5,
            stt_prompt: None,
            llm_post_processed: false,
            llm_post_process_requested: true,
        });
        assert!(deepgram_snapshot.contains("Deepgram: smart_format=On, interim_results=Off"));
        assert!(deepgram_snapshot.contains("LLM Post-Processing: Enabled (unchanged/skipped)"));
        assert_no_secrets(&deepgram_snapshot);

        // 3. Google Gemini (batch)
        let mut google_gemini_settings = make_base_settings();
        google_gemini_settings.transcription_provider =
            TranscriptionProvider::RemoteOpenAiCompatible;
        google_gemini_settings.remote_stt.provider_preset = "google".to_string();
        google_gemini_settings.remote_stt.model_id = "gemini-3.5-transcribe".to_string();
        google_gemini_settings.gemini_dictation_mode = Some(GeminiTranscriptionMode::Verbatim);
        google_gemini_settings.gemini_file_mode = GeminiTranscriptionMode::Smart;
        google_gemini_settings.gemini_language_code = "en-US".to_string();
        google_gemini_settings.gemini_custom_vocabulary =
            vec!["AivoRelay".to_string(), "Tauri".to_string()];
        google_gemini_settings.post_process_enabled = true;
        let google_gemini_snapshot = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &google_gemini_settings,
            clip_name: "Clip #3",
            run_label: "Google Gemini Batch",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "Google",
            model_label: "gemini-3.5-transcribe",
            is_live: false,
            language: "en",
            translate_to_english: false,
            device_name: "USB Mic",
            clip_duration_seconds: 4.0,
            processed_duration_seconds: 3.6,
            duration_ms: 620,
            boost_db: 3.0,
            noise_cancellation: BenchmarkNoiseCancellation::Rnnoise,
            denoise_duration: Duration::ZERO,
            filter_silence_enabled: true,
            vad_backend: VadBackend::Earshot,
            vad_threshold: 0.4,
            stt_prompt: Some("Technical dictation"),
            llm_post_processed: true,
            llm_post_process_requested: true,
        });
        assert!(google_gemini_snapshot.contains("Mode: Batch"));
        assert!(
            google_gemini_snapshot
                .contains("Gemini: mode=Verbatim, language=en-US, vocabulary=2 terms")
        );
        assert!(google_gemini_snapshot.contains("LLM Post-Processing: Applied"));
        assert_no_secrets(&google_gemini_snapshot);

        // 4. Vercel Gemini (live)
        let mut vercel_gemini_settings = make_base_settings();
        vercel_gemini_settings.transcription_provider =
            TranscriptionProvider::RemoteOpenAiCompatible;
        vercel_gemini_settings.remote_stt.provider_preset = "vercel".to_string();
        vercel_gemini_settings.remote_stt.model_id =
            "google/gemini-3.5-transcribe-live".to_string();
        // Live runs use the dictation mode, not the Live Monitor mode.
        vercel_gemini_settings.gemini_live_mode = GeminiTranscriptionMode::Verbatim;
        vercel_gemini_settings.gemini_dictation_mode = Some(GeminiTranscriptionMode::Smart);
        vercel_gemini_settings.gemini_language_code = String::new();
        vercel_gemini_settings.gemini_custom_vocabulary = vec!["Handy".to_string()];
        vercel_gemini_settings.post_process_enabled = true;
        let vercel_gemini_snapshot = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &vercel_gemini_settings,
            clip_name: "Clip #4",
            run_label: "Vercel Gemini Live",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "Vercel",
            model_label: "google/gemini-3.5-transcribe-live",
            is_live: true,
            language: "auto",
            translate_to_english: false,
            device_name: "USB Mic",
            clip_duration_seconds: 5.0,
            processed_duration_seconds: 5.0,
            duration_ms: 910,
            boost_db: 0.0,
            noise_cancellation: BenchmarkNoiseCancellation::Off,
            denoise_duration: Duration::ZERO,
            filter_silence_enabled: true,
            vad_backend: VadBackend::Silero,
            vad_threshold: 0.5,
            stt_prompt: None,
            llm_post_processed: true,
            llm_post_process_requested: true,
        });
        assert!(vercel_gemini_snapshot.contains("Mode: Live streaming"));
        assert!(vercel_gemini_snapshot.contains("Filter Silence (VAD): Bypassed in live mode"));
        assert!(
            vercel_gemini_snapshot
                .contains("Gemini: mode=Smart, language=auto, vocabulary=1 terms")
        );
        assert!(vercel_gemini_snapshot.contains("LLM Post-Processing: Applied"));
        assert_no_secrets(&vercel_gemini_snapshot);

        // 5. OpenAI Realtime (delay, flatten)
        let mut openai_realtime_settings = make_base_settings();
        openai_realtime_settings.transcription_provider =
            TranscriptionProvider::RemoteOpenAiCompatible;
        openai_realtime_settings.remote_stt.provider_preset = "openai".to_string();
        openai_realtime_settings.remote_stt.model_id = "gpt-realtime-whisper".to_string();
        openai_realtime_settings.openai_realtime_whisper_delay = OpenAiRealtimeWhisperDelay::High;
        openai_realtime_settings.openai_realtime_whisper_flatten_enabled = true;
        openai_realtime_settings.post_process_enabled = false;
        let openai_realtime_snapshot = format_settings_snapshot(&SettingsSnapshotArgs {
            settings: &openai_realtime_settings,
            clip_name: "Clip #5",
            run_label: "OpenAI Realtime",
            profile_name: "Default",
            profile_id: "default",
            provider_label: "OpenAI",
            model_label: "gpt-realtime-whisper",
            is_live: false,
            language: "en",
            translate_to_english: false,
            device_name: "USB Mic",
            clip_duration_seconds: 3.5,
            processed_duration_seconds: 3.5,
            duration_ms: 500,
            boost_db: 0.0,
            noise_cancellation: BenchmarkNoiseCancellation::Off,
            denoise_duration: Duration::ZERO,
            filter_silence_enabled: false,
            vad_backend: VadBackend::Silero,
            vad_threshold: 0.5,
            stt_prompt: None,
            llm_post_processed: false,
            llm_post_process_requested: false,
        });
        assert!(openai_realtime_snapshot.contains("OpenAI Realtime: delay=high, flatten=On"));
        assert!(openai_realtime_snapshot.contains("LLM Post-Processing: Off"));
        assert_no_secrets(&openai_realtime_snapshot);
    }
}
