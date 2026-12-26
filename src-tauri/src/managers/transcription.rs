use crate::audio_toolkit::{
    apply_custom_words, clean_transcription_output, OutputLanguageEvidence,
};
use crate::managers::audio::AudioRecordingManager;
use crate::managers::model::{self, EngineType, ModelManager, NativeStreamingLatencyKind};
use crate::managers::moonshine_streaming_shim::{self, CommittedTextSink};
use crate::managers::native_streaming_latency;
use crate::settings::{
    get_settings, AppSettings, ChineseScript, FileTranscriptionChunkingMode, ModelUnloadTimeout,
    NativeStreamingLatencyPreset, OrtAcceleratorSetting, WhisperAcceleratorSetting,
    WHISPER_CHUNK_MAX_SECS_RANGE, WHISPER_CHUNK_MIN_SECS_RANGE,
};
use anyhow::Result;
use log::{debug, error, info, warn};
use serde::Serialize;
use specta::Type;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock, TryLockError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};
use transcribe_cpp::{
    Backend, RunExtension, RunOptions, StreamOptions, Task,
    TimestampKind, WhisperRunOptions,
};
use crate::engine_supervisor::{DeviceInfo, DeviceSelector, EngineSupervisor, RemoteModel as Model, RemoteSession as Session};
#[cfg(test)]
use crate::engine_supervisor::RemoteModelOptions as ModelOptions;
use transcribe_rs::{
    onnx::{
        canary::CanaryModel,
        cohere::CohereModel,
        gigaam::GigaAMModel,
        moonshine::{MoonshineModel, MoonshineVariant, StreamingModel},
        parakeet::{ParakeetModel, ParakeetParams, TimestampGranularity},
        sense_voice::{SenseVoiceModel, SenseVoiceParams},
        Quantization,
    },
    vad::{SileroVad as ChunkingSileroVad, SmoothedVad as ChunkingSmoothedVad, Vad},
    SpeechModel, TranscribeOptions, TranscriptionResult,
};

#[derive(Clone, Debug, Serialize)]
pub struct ModelStateEvent {
    pub event_type: String,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub error: Option<String>,
}

enum LoadedEngine {
    TranscribeCpp(Session),
    Parakeet(ParakeetModel),
    Moonshine(MoonshineModel),
    MoonshineStreaming(StreamingModel),
    SenseVoice(SenseVoiceModel),
    GigaAM(GigaAMModel),
    Canary(CanaryModel),
    Cohere(CohereModel),
}

/// Longer than the supervisor's own 30 s limit for a hung GPU, so that it
/// notices the hang itself and recovers from it.
const STREAM_FINALIZE_REPLY_TIMEOUT: Duration = Duration::from_secs(35);
/// How long a stream stopped by that timeout gets to return the engine.
const STREAM_STOP_TIMEOUT: Duration = Duration::from_secs(2);
const STREAM_PERF_LOG_INTERVAL: Duration = Duration::from_secs(5);
static NATIVE_ENGINE_SUPERVISOR: OnceLock<EngineSupervisor> = OnceLock::new();

/// Creating the supervisor does not initialize native backends or spawn a worker.
pub fn native_engine_supervisor() -> &'static EngineSupervisor {
    NATIVE_ENGINE_SUPERVISOR.get_or_init(|| EngineSupervisor::new(!transcribe_gpu_disabled_for_host()))
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic".to_string()
    }
}
// transcribe.cpp's generic policy counts identical hypotheses on every 30 ms
// audio feed. Voxtral decodes roughly once per second, so its default agreement
// of three feeds commits a tentative tail in about 60 ms—too brief to render.
const VOXTRAL_REALTIME_STABLE_PREFIX_AGREEMENT_N: u32 = 32;

enum StreamCmd {
    Feed(Vec<f32>),
    Finalize(mpsc::Sender<Option<FinalizedStreamText>>),
    Cancel,
}

struct FinalizedStreamText {
    text: String,
    output_language: OutputLanguageEvidence,
    supported_languages: Vec<String>,
    chinese_script: ChineseScript,
}

/// Receives only newly committed native-stream text. Tentative text never
/// crosses this boundary, so callers can safely insert the chunks elsewhere.
pub type NativeStreamCommittedCallback = Arc<dyn Fn(String) + Send + Sync>;

fn native_stream_committed_delta(previous: &mut String, current: &str) -> Option<String> {
    let Some(delta) = current.strip_prefix(previous.as_str()) else {
        warn!(
            "Native stream committed text changed non-monotonically; refusing to rewrite already inserted text"
        );
        return None;
    };

    if delta.is_empty() {
        return None;
    }

    previous.push_str(delta);
    Some(delta.to_string())
}

pub struct StreamRouter {
    tx: Mutex<Option<mpsc::Sender<StreamCmd>>>,
    open: AtomicBool,
}

impl StreamRouter {
    fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            open: AtomicBool::new(false),
        }
    }

    fn open(&self) -> mpsc::Receiver<StreamCmd> {
        let (tx, rx) = mpsc::channel::<StreamCmd>();
        *self.tx.lock().unwrap() = Some(tx);
        self.open.store(true, Ordering::Relaxed);
        rx
    }

    fn take(&self) -> Option<mpsc::Sender<StreamCmd>> {
        self.open.store(false, Ordering::Relaxed);
        self.tx.lock().unwrap().take()
    }

    fn clear(&self) {
        self.open.store(false, Ordering::Relaxed);
        *self.tx.lock().unwrap() = None;
    }

    pub fn feed(&self, frame: &[f32]) {
        if !self.open.load(Ordering::Relaxed) {
            return;
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(StreamCmd::Feed(frame.to_vec()));
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }
}

/// Which native stream worker is current. A cancelled worker may still be
/// finishing an engine call; the next one starts anyway and waits its turn.
#[derive(Clone)]
struct StreamWorkers {
    next_id: Arc<AtomicU64>,
    /// The latest worker, 0 if it has exited.
    active: Arc<AtomicU64>,
    /// The worker using the engine, 0 if none.
    engine_lease: Arc<AtomicU64>,
    /// Workers up to this id are cancelled and must not deliver more text.
    cancelled: Arc<AtomicU64>,
    streaming: Arc<AtomicBool>,
}

impl StreamWorkers {
    fn new() -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(1)),
            active: Arc::new(AtomicU64::new(0)),
            engine_lease: Arc::new(AtomicU64::new(0)),
            cancelled: Arc::new(AtomicU64::new(0)),
            streaming: Arc::new(AtomicBool::new(false)),
        }
    }

    fn is_running(&self) -> bool {
        self.active.load(Ordering::Acquire) != 0
    }

    /// Claim the stream for a new worker, unless one that isn't cancelled has it.
    fn claim(&self) -> Option<StreamWorkerGuard> {
        let active = self.active.load(Ordering::Acquire);
        if active != 0 && !self.is_cancelled(active) {
            return None;
        }
        let worker_id = self.next_id.fetch_add(1, Ordering::AcqRel);
        self.active
            .compare_exchange(active, worker_id, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        self.streaming.store(false, Ordering::Release);
        Some(StreamWorkerGuard { worker_id, workers: self.clone() })
    }

    fn cancel_active(&self) {
        self.cancelled.fetch_max(self.active.load(Ordering::Acquire), Ordering::AcqRel);
        self.streaming.store(false, Ordering::Release);
    }

    fn is_cancelled(&self, worker_id: u64) -> bool {
        worker_id <= self.cancelled.load(Ordering::Acquire)
    }
}

struct StreamWorkerGuard {
    worker_id: u64,
    workers: StreamWorkers,
}

impl StreamWorkerGuard {
    fn is_cancelled(&self) -> bool {
        self.workers.is_cancelled(self.worker_id)
    }

    fn is_active(&self) -> bool {
        self.workers.active.load(Ordering::Acquire) == self.worker_id
    }

    /// Wait for a cancelled worker to return the engine. False if this worker
    /// is cancelled meanwhile.
    fn wait_for_engine(&self) -> bool {
        while !self.is_cancelled() {
            if self.workers.engine_lease
                .compare_exchange(0, self.worker_id, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn release_engine(&self) {
        let _ = self.workers.engine_lease.compare_exchange(
            self.worker_id, 0, Ordering::AcqRel, Ordering::Acquire,
        );
    }
}

impl Drop for StreamWorkerGuard {
    fn drop(&mut self) {
        self.release_engine();
        if self.is_active() {
            self.workers.streaming.store(false, Ordering::Release);
        }
        let _ = self.workers.active.compare_exchange(
            self.worker_id, 0, Ordering::AcqRel, Ordering::Acquire,
        );
    }
}

fn transcribe_cpp_transcription_with_prompt(
    session: &mut Session,
    audio: &[f32],
    effective_language: &str,
    translate_to_english: bool,
    initial_prompt: Option<String>,
) -> Result<TranscriptionResult> {
    let mut options = transcribe_cpp_run_options(
        session,
        effective_language,
        translate_to_english,
        TimestampKind::Segment,
    );

    // transcribe.cpp exposes family extensions through a tagged union. Only
    // Whisper-family models accept the Whisper extension; other GGUF models
    // can advertise similarly named features but reject this extension.
    if session.model().arch() == "whisper" {
        options.family = initial_prompt.map(|prompt| {
            RunExtension::Whisper(WhisperRunOptions {
                initial_prompt: Some(prompt),
                ..Default::default()
            })
        });
    }

    session
        .run(audio, &options)
        .map(|result| {
            let segments = result.segments;
            TranscriptionResult {
                text: result.text,
                segments: (!segments.is_empty()).then(|| {
                    segments
                        .into_iter()
                        .map(|segment| transcribe_rs::TranscriptionSegment {
                            start: segment.t0_ms as f32 / 1000.0,
                            end: segment.t1_ms as f32 / 1000.0,
                            text: segment.text,
                        })
                        .collect()
                }),
            }
        })
        .map_err(|error| anyhow::anyhow!("transcribe.cpp transcription failed: {}", error))
}

fn transcribe_cpp_run_options(
    session: &Session,
    effective_language: &str,
    translate_to_english: bool,
    timestamps: TimestampKind,
) -> RunOptions {
    let model = session.model();
    let caps = model.capabilities();
    let run_plan = transcribe_cpp_run_plan(
        translate_to_english,
        effective_language,
        &caps.languages,
        caps.supports_translate,
    );

    RunOptions {
        task: run_plan.task,
        language: run_plan.language,
        target_language: run_plan.target_language,
        timestamps: transcribe_cpp_supported_timestamp_kind(timestamps, caps.max_timestamp_kind),
        ..Default::default()
    }
}

fn native_stream_options(
    model: &Model,
    model_id: &str,
    architecture: &str,
    latency_kind: Option<NativeStreamingLatencyKind>,
    latency_preset: NativeStreamingLatencyPreset,
    show_interim_longer: bool,
    committed_text_sink: CommittedTextSink,
) -> StreamOptions {
    let mut options = if architecture == "voxtral_realtime" && show_interim_longer {
        StreamOptions {
            stable_prefix_agreement_n: VOXTRAL_REALTIME_STABLE_PREFIX_AGREEMENT_N,
            ..Default::default()
        }
    } else {
        StreamOptions::default()
    };
    options.family =
        native_streaming_latency::stream_extension(model, model_id, latency_kind, latency_preset);

    moonshine_streaming_shim::configure_stream_options(architecture, committed_text_sink, options)
}

struct TranscribeCppRunPlan {
    task: Task,
    language: Option<String>,
    target_language: Option<String>,
}

fn transcribe_cpp_run_plan(
    translate_to_english: bool,
    effective_language: &str,
    model_languages: &[String],
    model_supports_translate: bool,
) -> TranscribeCppRunPlan {
    let language = normalize_transcribe_cpp_language(effective_language)
        .and_then(|language| transcribe_cpp_supported_language(language, model_languages));
    let (task, target_language) = cpp_translation_task(
        translate_to_english,
        model_supports_translate,
        language.as_deref(),
    );

    TranscribeCppRunPlan {
        task,
        language,
        target_language,
    }
}

fn normalize_transcribe_cpp_language(language: &str) -> Option<String> {
    match language {
        "auto" | "os_input" => None,
        "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
        other => Some(other.to_string()),
    }
}

fn transcribe_cpp_supported_language(
    language: String,
    model_languages: &[String],
) -> Option<String> {
    if model_languages.is_empty() {
        return Some(language);
    }
    if model_languages
        .iter()
        .any(|supported| supported == &language)
    {
        return Some(language);
    }
    model_languages
        .iter()
        .find(|supported| supported.split(['-', '_']).next() == Some(language.as_str()))
        .cloned()
}

fn cpp_translation_task(
    translate_to_english: bool,
    model_supports_translate: bool,
    source_language: Option<&str>,
) -> (Task, Option<String>) {
    let translate_to_english =
        translate_to_english && model_supports_translate && source_language != Some("en");
    if translate_to_english {
        (Task::Translate, Some("en".to_string()))
    } else {
        (Task::Transcribe, None)
    }
}

fn transcribe_cpp_supported_timestamp_kind(
    requested: TimestampKind,
    model_max: TimestampKind,
) -> TimestampKind {
    match requested {
        TimestampKind::None => TimestampKind::None,
        TimestampKind::Auto => TimestampKind::Auto,
        _ if model_max == TimestampKind::None => TimestampKind::None,
        _ if timestamp_kind_rank(requested) <= timestamp_kind_rank(model_max) => requested,
        _ => model_max,
    }
}

fn timestamp_kind_rank(kind: TimestampKind) -> u8 {
    match kind {
        TimestampKind::None => 0,
        TimestampKind::Segment => 1,
        TimestampKind::Word => 2,
        TimestampKind::Token => 3,
        TimestampKind::Auto => 4,
    }
}

fn effective_language_for_model(
    model_manager: &ModelManager,
    model_id: &str,
    selected_language: &str,
) -> String {
    let selected_language = resolve_os_input_language(
        selected_language,
        crate::input_source::get_language_from_input_source(),
    );
    match model_manager.get_model_info(model_id) {
        Some(info) => model::effective_language(
            &selected_language,
            &info.supported_languages,
            info.supports_language_detection,
        ),
        None => selected_language,
    }
}

fn resolve_output_language_evidence(
    requested_language: &str,
    applied_language_hint: Option<&str>,
    supported_languages: &[String],
    translated_to_english: bool,
) -> OutputLanguageEvidence {
    if translated_to_english {
        return OutputLanguageEvidence::TranslatedToEnglish;
    }

    if let Some(language) = applied_language_hint.filter(|language| {
        !language.is_empty()
            && !language.eq_ignore_ascii_case("auto")
            && !language.eq_ignore_ascii_case("os_input")
    }) {
        if !requested_language.eq_ignore_ascii_case("auto")
            && !requested_language.eq_ignore_ascii_case("os_input")
            && crate::managers::model::canonical_language_code(requested_language)
                == crate::managers::model::canonical_language_code(language)
        {
            return OutputLanguageEvidence::UserSelected(language.to_string());
        }
        return OutputLanguageEvidence::ModelConstrained(language.to_string());
    }

    if let [language] = supported_languages {
        return OutputLanguageEvidence::ModelConstrained(language.clone());
    }

    OutputLanguageEvidence::Unknown
}

fn with_model_detected_language(
    evidence: OutputLanguageEvidence,
    detected_language: Option<String>,
) -> OutputLanguageEvidence {
    match (evidence, detected_language) {
        (OutputLanguageEvidence::Unknown, Some(language))
            if !language.is_empty() && !language.eq_ignore_ascii_case("auto") =>
        {
            OutputLanguageEvidence::ModelDetected(language)
        }
        (evidence, _) => evidence,
    }
}

fn with_text_detected_language(
    evidence: OutputLanguageEvidence,
    text: &str,
    supported_languages: &[String],
    settings: &AppSettings,
) -> OutputLanguageEvidence {
    if evidence == OutputLanguageEvidence::Unknown
        && (settings.chinese_script != ChineseScript::AsTranscribed
            || (settings.filler_word_filter_enabled && settings.custom_filler_words.is_none()))
    {
        if let Some(language) =
            crate::audio_toolkit::detect_output_language(text, supported_languages)
        {
            return OutputLanguageEvidence::TextDetected(language);
        }
    }
    evidence
}

fn local_output_language_context(
    model_info: Option<&crate::managers::model::ModelInfo>,
    requested_language: &str,
    effective_language: &str,
    translate_to_english: bool,
) -> (OutputLanguageEvidence, Vec<String>) {
    let supported_languages = model_info
        .map(|info| info.supported_languages.clone())
        .unwrap_or_default();

    let (applied_language, output_was_translated) = match model_info.map(|info| &info.engine_type) {
        Some(EngineType::TranscribeCpp | EngineType::Whisper) => {
            let supports_translate = model_info
                .map(|info| info.supports_translation)
                .unwrap_or(false);
            let plan = transcribe_cpp_run_plan(
                translate_to_english,
                effective_language,
                &supported_languages,
                supports_translate,
            );
            (plan.language, plan.target_language.as_deref() == Some("en"))
        }
        Some(EngineType::SenseVoice) => {
            let applied = match requested_language {
                "zh" | "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                "en" | "ja" | "ko" | "yue" => Some(requested_language.to_string()),
                _ => None,
            };
            (applied, false)
        }
        Some(EngineType::Canary) => (
            (!requested_language.eq_ignore_ascii_case("auto"))
                .then(|| requested_language.to_string()),
            translate_to_english,
        ),
        Some(EngineType::Cohere) => {
            let applied = match requested_language {
                "auto" => None,
                "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                other => Some(other.to_string()),
            };
            (applied, false)
        }
        _ => (None, false),
    };

    (
        resolve_output_language_evidence(
            requested_language,
            applied_language.as_deref(),
            &supported_languages,
            output_was_translated,
        ),
        supported_languages,
    )
}

fn resolve_os_input_language(selected_language: &str, os_input_language: Option<String>) -> String {
    if selected_language.trim().eq_ignore_ascii_case("os_input") {
        os_input_language
            .filter(|language| !language.trim().is_empty())
            .unwrap_or_else(|| "auto".to_string())
    } else {
        selected_language.to_string()
    }
}

pub struct LoadingGuard {
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
}

/// Transcriptions that run or wait for the engine; the model must stay loaded for them.
#[derive(Clone, Default)]
struct ModelUsers(Arc<AtomicUsize>);

struct ModelUserGuard(ModelUsers);

impl ModelUsers {
    fn enter(&self) -> ModelUserGuard {
        self.0.fetch_add(1, Ordering::AcqRel);
        ModelUserGuard(self.clone())
    }

    fn any(&self) -> bool {
        self.0.load(Ordering::Acquire) != 0
    }
}

impl Drop for ModelUserGuard {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for LoadingGuard {
    fn drop(&mut self) {
        let mut is_loading = match self.is_loading.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *is_loading = false;
        self.loading_condvar.notify_all();
    }
}

#[derive(Clone, Default)]
struct AtomicFlag(Arc<AtomicBool>);

impl AtomicFlag {
    fn raise(&self) -> AtomicFlagGuard {
        self.0.store(true, Ordering::SeqCst);
        AtomicFlagGuard(self.0.clone())
    }

    fn is_raised(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

struct AtomicFlagGuard(Arc<AtomicBool>);

impl Drop for AtomicFlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct FileTranscriptionCancelGuard {
    cancel_requested: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileTranscriptionOverrideLoadDecision {
    Keep,
    Restore,
}

pub struct FileTranscriptionModelOverride {
    loading_generation: u64,
    previous_model_id: Option<String>,
}

impl Drop for FileTranscriptionCancelGuard {
    fn drop(&mut self) {
        self.cancel_requested.store(false, Ordering::Relaxed);
    }
}

fn build_whisper_initial_prompt(
    base_prompt: Option<String>,
    custom_words: &[String],
    include_custom_words: bool,
) -> Option<String> {
    let custom_words_prompt = if include_custom_words && !custom_words.is_empty() {
        Some(custom_words.join(", "))
    } else {
        None
    };

    match (base_prompt, custom_words_prompt) {
        (Some(prompt), Some(words)) => Some(format!("{}\n{}", prompt, words)),
        (Some(prompt), None) => Some(prompt),
        (None, Some(words)) => Some(words),
        (None, None) => None,
    }
}

const FILE_TRANSCRIPTION_SAMPLE_RATE: f32 = 16_000.0;
const FILE_TRANSCRIPTION_MODEL_LOAD_POLL_INTERVAL: Duration = Duration::from_millis(50);
const FILE_TRANSCRIPTION_CHUNK_PADDING_SECS: f32 = 0.25;
const FILE_TRANSCRIPTION_MIN_CHUNK_SECS: f32 = 1.0;
const FILE_TRANSCRIPTION_SMART_SPLIT_SEARCH_SECS: f32 = 5.0;
const FILE_TRANSCRIPTION_VAD_PREFILL_FRAMES: usize = 15;
const FILE_TRANSCRIPTION_VAD_HANGOVER_FRAMES: usize = 15;
const FILE_TRANSCRIPTION_VAD_ONSET_FRAMES: usize = 2;
const FILE_TRANSCRIPTION_COHERE_MAX_CHUNK_SECS: f32 = 15.0;
const WHISPER_WINDOW_SECS: f32 = 30.0;
const WHISPER_CHUNK_PAUSE_SECS: f32 = 2.0;
const WHISPER_CHUNK_QUIET_WINDOW_SECS: f32 = 0.3;
const WHISPER_CHUNK_VAD_HANGOVER_FRAMES: usize = 5;
// -48 dBFS: a chunk whose loudest sample is below this is not sent to Whisper.
const WHISPER_CHUNK_SILENCE_PEAK: f32 = 0.003_981_07;

#[derive(Debug)]
struct ChunkingVadError(String);

impl std::fmt::Display for ChunkingVadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ChunkingVadError {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct WhisperChunkLimits {
    min_secs: f32,
    max_secs: f32,
}

impl WhisperChunkLimits {
    fn from_settings(settings: &AppSettings) -> Self {
        let max = settings.whisper_chunk_max_secs.clamp(
            *WHISPER_CHUNK_MAX_SECS_RANGE.start(),
            *WHISPER_CHUNK_MAX_SECS_RANGE.end(),
        );
        let min = settings
            .whisper_chunk_min_secs
            .clamp(
                *WHISPER_CHUNK_MIN_SECS_RANGE.start(),
                *WHISPER_CHUNK_MIN_SECS_RANGE.end(),
            )
            .min(max - 1);
        Self {
            min_secs: min as f32,
            max_secs: max as f32,
        }
    }

    fn max_samples(&self) -> usize {
        (self.max_secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize
    }
}

fn should_chunk_whisper_dictation(
    enabled: bool,
    arch: &str,
    sample_count: usize,
    limits: WhisperChunkLimits,
) -> bool {
    enabled && arch == "whisper" && sample_count > limits.max_samples()
}

fn should_chunk_whisper_file(
    settings: &AppSettings,
    sample_count: usize,
    limits: WhisperChunkLimits,
) -> bool {
    !matches!(
        settings.file_transcription_chunking_mode,
        FileTranscriptionChunkingMode::Off
    ) && sample_count > limits.max_samples()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlannedWhisperChunk {
    start: usize,
    end: usize,
    reason: &'static str,
}

/// Plans contiguous Whisper chunks over `audio`. `speech` holds one VAD flag
/// per full `frame_size` frame (missing flags count as speech). Cuts land on
/// frame boundaries, every chunk is between `min` and `max` seconds, and no
/// tail shorter than `min` is left unless the whole recording is shorter. A
/// remainder that cannot be cut into two parts of at least `min` stays one
/// chunk while it fits the Whisper window.
fn plan_whisper_chunks(
    audio: &[f32],
    speech: &[bool],
    frame_size: usize,
    limits: WhisperChunkLimits,
) -> Vec<PlannedWhisperChunk> {
    let to_frames = |secs: f32| secs * FILE_TRANSCRIPTION_SAMPLE_RATE / frame_size as f32;
    let total = audio.len();
    let total_frames = total / frame_size;
    let min_f = (to_frames(limits.min_secs).ceil() as usize).max(1);
    let max_f = (to_frames(limits.max_secs).floor() as usize).max(min_f + 1);
    let window_f = to_frames(WHISPER_WINDOW_SECS - 2.0 * FILE_TRANSCRIPTION_CHUNK_PADDING_SECS)
        .floor() as usize;
    let pause_f = (to_frames(WHISPER_CHUNK_PAUSE_SECS).ceil() as usize).max(1);
    let quiet_f = (to_frames(WHISPER_CHUNK_QUIET_WINDOW_SECS).round() as usize).max(1);
    let relaxed_slack_f = to_frames(2.0) as usize;

    let mut energy_prefix = Vec::with_capacity(total_frames + 1);
    energy_prefix.push(0.0f64);
    for frame in audio.chunks_exact(frame_size) {
        let sum: f64 = frame.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        energy_prefix.push(energy_prefix.last().copied().unwrap_or(0.0) + sum);
    }
    let is_pause = |frame: usize| !speech.get(frame).copied().unwrap_or(true);
    let max_samples = limits.max_samples();
    let min_samples = min_f * frame_size;
    // A cut is allowed when the rest can still be split into chunks that all
    // lie between `min` and `max`.
    let tail_fits = |cut_f: usize| {
        let rest = total - cut_f * frame_size;
        rest > 0 && rest >= rest.div_ceil(max_samples) * min_samples
    };

    // Cut boundary (in frames) within `lo..=hi`: the first pause of at least
    // `pause_f` frames, otherwise the quietest 300 ms window. Only boundaries
    // accepted by `allowed` are used.
    let choose_cut = |chunk_start: usize,
                      lo: usize,
                      hi: usize,
                      allowed: &dyn Fn(usize) -> bool|
     -> Option<(usize, &'static str)> {
        let mut frame = chunk_start;
        while frame < hi.min(total_frames) {
            if !is_pause(frame) {
                frame += 1;
                continue;
            }
            let run_start = frame;
            while frame < total_frames && is_pause(frame) {
                frame += 1;
            }
            let run_end = frame;
            if run_end - run_start < pause_f {
                continue;
            }
            let (from, to) = (run_start.max(lo), run_end.min(hi));
            let middle = (run_start + run_end) / 2;
            if let Some(cut) = (from..=to)
                .filter(|&cut| allowed(cut))
                .min_by_key(|&cut| cut.abs_diff(middle))
            {
                return Some((cut, "silence_boundary"));
            }
        }
        let mut best: Option<(usize, f64)> = None;
        for cut in (lo..=hi).filter(|&cut| allowed(cut)) {
            let window_start = cut.saturating_sub(quiet_f / 2);
            let window_end = (window_start + quiet_f).min(total_frames);
            let energy = energy_prefix[window_end] - energy_prefix[window_start];
            if best.map_or(true, |(_, best_energy)| energy <= best_energy) {
                best = Some((cut, energy));
            }
        }
        best.map(|(cut, _)| (cut, "quiet_point_near_limit"))
    };

    let mut chunks = Vec::new();
    let mut start_f = 0usize;
    loop {
        let start = start_f * frame_size;
        let remaining = total - start;
        let finish = |chunks: &mut Vec<PlannedWhisperChunk>| {
            chunks.push(PlannedWhisperChunk {
                start,
                end: total,
                reason: "end_of_file",
            });
        };
        if remaining <= max_samples {
            finish(&mut chunks);
            break;
        }
        let remaining_f = remaining / frame_size;
        let (lo, hi) = (start_f + min_f, start_f + max_f.min(remaining_f));
        let cut = if (lo..=hi).any(|cut| tail_fits(cut)) {
            choose_cut(start_f, lo, hi, &tail_fits)
        } else if remaining_f <= window_f {
            // Two parts of at least `min` are impossible: keep one chunk.
            finish(&mut chunks);
            break;
        } else {
            // No cut keeps every part between `min` and `max`: split into equal
            // parts that still fit the Whisper window.
            let parts = remaining_f.div_ceil(window_f);
            let target = remaining_f / parts;
            let relaxed_lo = target
                .saturating_sub(relaxed_slack_f)
                .max(remaining_f - (parts - 1) * window_f)
                .max(1);
            // Never cut after the equal share, so later parts are not squeezed.
            let relaxed_hi = target.min(window_f).max(relaxed_lo);
            choose_cut(start_f, start_f + relaxed_lo, start_f + relaxed_hi, &|_| true)
        };
        let (cut_f, reason) = cut.unwrap_or((hi, "quiet_point_near_limit"));
        chunks.push(PlannedWhisperChunk {
            start,
            end: cut_f * frame_size,
            reason,
        });
        start_f = cut_f;
    }
    chunks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileTranscriptionChunkProfile {
    Default,
    Cohere,
}

#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileTranscriptionChunkTraceEntry {
    pub chunk_index: usize,
    pub start_secs: f32,
    pub end_secs: f32,
    pub duration_secs: f32,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct FileTranscriptionExecutionMeta {
    pub used_vad_chunking: bool,
    pub chunk_count: usize,
    pub chunking_trace: Vec<FileTranscriptionChunkTraceEntry>,
}

type ChunkedTranscription = (
    TranscriptionResult,
    usize,
    Vec<FileTranscriptionChunkTraceEntry>,
);

fn rms_energy(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|sample| sample * sample).sum::<f32>() / frame.len() as f32).sqrt()
}

fn merge_separator_for_language(language: &str) -> &'static str {
    let base = language
        .split(['-', '_'])
        .next()
        .unwrap_or(language)
        .trim()
        .to_lowercase();

    match base.as_str() {
        "zh" | "ja" | "yue" => "",
        _ => " ",
    }
}

fn merge_transcription_results(
    results: Vec<TranscriptionResult>,
    separator: &str,
) -> TranscriptionResult {
    let mut texts = Vec::new();
    let mut segments = Vec::new();
    let mut saw_segments = false;

    for result in results {
        let trimmed = result.text.trim();
        if !trimmed.is_empty() {
            texts.push(trimmed.to_string());
        }

        if let Some(chunk_segments) = result.segments {
            saw_segments = true;
            segments.extend(
                chunk_segments
                    .into_iter()
                    .filter(|segment| !segment.text.trim().is_empty()),
            );
        }
    }

    let mut text = String::new();
    let mut previous_uses_unspaced_cjk = false;
    for chunk_text in texts {
        let uses_unspaced_cjk = contains_unspaced_cjk_script(&chunk_text);
        if !text.is_empty() && !(previous_uses_unspaced_cjk && uses_unspaced_cjk) {
            text.push_str(separator);
        }
        text.push_str(&chunk_text);
        previous_uses_unspaced_cjk = uses_unspaced_cjk;
    }

    TranscriptionResult {
        text,
        segments: if saw_segments { Some(segments) } else { None },
    }
}

fn contains_unspaced_cjk_script(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            character,
            '\u{3040}'..='\u{30ff}'
                | '\u{31f0}'..='\u{31ff}'
                | '\u{3400}'..='\u{4dbf}'
                | '\u{4e00}'..='\u{9fff}'
                | '\u{f900}'..='\u{faff}'
                | '\u{ff66}'..='\u{ff9d}'
                | '\u{20000}'..='\u{2fa1f}'
        )
    })
}

fn padded_chunk_audio(samples: &[f32]) -> Vec<f32> {
    let padding = (FILE_TRANSCRIPTION_CHUNK_PADDING_SECS * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;
    let minimum = (FILE_TRANSCRIPTION_MIN_CHUNK_SECS * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;
    let total = minimum.max(samples.len() + 2 * padding);
    let mut padded = vec![0.0; total];
    padded[padding..padding + samples.len()].copy_from_slice(samples);
    padded
}

fn append_vad_prefill(
    buffer: &mut Vec<f32>,
    vad: &mut dyn Vad,
    frame_start: usize,
    earliest_sample: usize,
) -> usize {
    let prefill = vad.drain_prefill();
    let keep = prefill
        .len()
        .min(frame_start.saturating_sub(earliest_sample));
    buffer.extend_from_slice(&prefill[prefill.len() - keep..]);
    frame_start - keep
}

fn chunk_sample_ranges(total_samples: usize, max_chunk_secs: f32) -> Vec<(usize, usize)> {
    let max_chunk_samples = ((max_chunk_secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize).max(1);
    let mut ranges = Vec::new();
    let mut start = 0usize;

    while start < total_samples {
        let end = (start + max_chunk_samples).min(total_samples);
        ranges.push((start, end));
        start = end;
    }

    ranges
}

fn configured_file_transcription_max_chunk_secs(settings: &AppSettings) -> f32 {
    (settings.file_transcription_chunking_max_minutes.max(0.25) * 60.0).max(15.0)
}

fn effective_file_transcription_max_chunk_secs(
    settings: &AppSettings,
    profile: FileTranscriptionChunkProfile,
) -> f32 {
    let configured = configured_file_transcription_max_chunk_secs(settings);
    match profile {
        FileTranscriptionChunkProfile::Default => configured,
        FileTranscriptionChunkProfile::Cohere => {
            configured.min(FILE_TRANSCRIPTION_COHERE_MAX_CHUNK_SECS)
        }
    }
}

fn push_chunk_trace(
    trace: &mut Vec<FileTranscriptionChunkTraceEntry>,
    start_secs: f32,
    sample_count: usize,
    reason: &str,
) {
    let duration_secs = sample_count as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
    trace.push(FileTranscriptionChunkTraceEntry {
        chunk_index: trace.len() + 1,
        start_secs,
        end_secs: start_secs + duration_secs,
        duration_secs,
        reason: reason.to_string(),
    });
}

#[derive(Clone)]
pub struct TranscriptionManager {
    model_users: ModelUsers,
    engine: Arc<Mutex<Option<LoadedEngine>>>,
    language_detector: Arc<crate::language_detection::LanguageDetector>,
    model_manager: Arc<ModelManager>,
    app_handle: AppHandle,
    current_model_id: Arc<Mutex<Option<String>>>,
    last_activity: Arc<AtomicU64>,
    operation_generation: Arc<AtomicU64>,
    /// The loaded model still uses settings that have changed since.
    reload_requested: Arc<AtomicBool>,
    stream_router: Arc<StreamRouter>,
    stream_workers: StreamWorkers,
    stream_committed_text: Arc<Mutex<String>>,
    stream_delivered_text: Arc<Mutex<String>>,
    file_transcription_cancel_requested: Arc<AtomicBool>,
    /// True while a file transcription holds the engine, so cancelling a
    /// dictation leaves the file alone and the other way round.
    file_transcription_in_engine: AtomicFlag,
    shutdown_signal: Arc<AtomicBool>,
    watcher_handle: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
    is_loading: Arc<Mutex<bool>>,
    loading_condvar: Arc<Condvar>,
    loading_generation: Arc<AtomicU64>,
}

impl TranscriptionManager {
    fn language_for_audio(
        &self,
        model_id: &str,
        selected: &str,
        settings: &AppSettings,
        audio: &[f32],
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<crate::language_detection::LanguageDecision> {
        check_cancelled()?;
        let previous = || {
            let language = effective_language_for_model(&self.model_manager, model_id, selected);
            crate::language_detection::LanguageDecision {
                language: (language != "auto").then_some(language),
                source: if selected == "auto" {
                    crate::language_detection::LanguageSource::Model
                } else {
                    crate::language_detection::LanguageSource::Selected
                },
            }
        };
        // An empty preference list preserves the existing behavior for saved settings.
        if selected != "auto" || settings.spoken_languages.is_empty() {
            return Ok(previous());
        }
        let Some(model) = self.model_manager.get_model_info(model_id) else { return Ok(previous()); };
        if !crate::language_detection::engine_accepts_language(&model.engine_type) {
            return Ok(crate::language_detection::LanguageDecision {
                language: None, source: crate::language_detection::LanguageSource::Model,
            });
        }
        let Some(detector) = crate::catalog::LANGUAGE_DETECTOR.as_ref() else { return Ok(previous()); };
        let languages = crate::language_detection::policy::ModelLanguages {
            languages: &model.supported_languages,
            detects: model.supports_language_detection,
            // This helper is used only by completed-audio transcription, not native streams.
            streaming: false,
        };
        let plan = crate::language_detection::policy::plan(
            selected, &settings.spoken_languages, &languages,
            settings.language_detection, &detector.labels,
        );
        let detector_path = self.model_manager.language_detector_path();
        let speech = if plan.detects() && detector_path.is_some() {
            let result = crate::managers::audio::create_smoothed_detector(
                &self.app_handle, settings, settings.vad_backend,
            ).and_then(|mut vad| {
                crate::language_detection::speech::speech_head(&mut vad, audio, settings.language_detection_window_secs.clamp(2, 30) as usize * 16_000, &check_cancelled)
            });
            check_cancelled()?;
            match result {
                Ok(speech) => Some(speech),
                Err(error) => {
                    warn!("Language detection speech extraction failed: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        check_cancelled()?;
        let decision = plan.decide(speech.as_deref(), |speech, allowed| {
            let path = detector_path.as_ref().ok_or(crate::language_detection::IdentifyError::Missing)?;
            self.language_detector.identify(path, speech, allowed)
                .map_err(crate::language_detection::IdentifyError::Failed)
        });
        check_cancelled()?;
        Ok(decision)
    }

    pub fn new(app_handle: &AppHandle, model_manager: Arc<ModelManager>) -> Result<Self> {
        let manager = Self {
            engine: Arc::new(Mutex::new(None)),
            language_detector: Arc::new(crate::language_detection::LanguageDetector::default()),
            model_manager,
            app_handle: app_handle.clone(),
            current_model_id: Arc::new(Mutex::new(None)),
            last_activity: Arc::new(AtomicU64::new(Self::now_ms())),
            operation_generation: Arc::new(AtomicU64::new(0)),
            reload_requested: Arc::new(AtomicBool::new(false)),
            model_users: ModelUsers::default(),
            stream_router: Arc::new(StreamRouter::new()),
            stream_workers: StreamWorkers::new(),
            stream_committed_text: Arc::new(Mutex::new(String::new())),
            stream_delivered_text: Arc::new(Mutex::new(String::new())),
            file_transcription_cancel_requested: Arc::new(AtomicBool::new(false)),
            file_transcription_in_engine: AtomicFlag::default(),
            shutdown_signal: Arc::new(AtomicBool::new(false)),
            watcher_handle: Arc::new(Mutex::new(None)),
            is_loading: Arc::new(Mutex::new(false)),
            loading_condvar: Arc::new(Condvar::new()),
            loading_generation: Arc::new(AtomicU64::new(0)),
        };

        // Start the idle watcher
        {
            let app_handle_cloned = app_handle.clone();
            let manager_cloned = manager.clone();
            let shutdown_signal = manager.shutdown_signal.clone();
            let handle = thread::spawn(move || {
                debug!("Idle watcher thread started");
                while !shutdown_signal.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_secs(10)); // Check every 10 seconds

                    // Check shutdown signal again after sleep
                    if shutdown_signal.load(Ordering::Relaxed) {
                        break;
                    }

                    let settings = get_settings(&app_handle_cloned);
                    let timeout = settings.model_unload_timeout;

                    // Immediate unloading is handled after transcription completes.
                    // The idle watcher should never unload the model mid-recording.
                    if timeout == ModelUnloadTimeout::Immediately {
                        continue;
                    }

                    let is_recording = app_handle_cloned
                        .try_state::<Arc<AudioRecordingManager>>()
                        .map_or(false, |manager| manager.is_recording());
                    if is_recording || manager_cloned.model_users.any() {
                        manager_cloned.touch_activity();
                        continue;
                    }

                    if let Some(limit_seconds) = timeout.to_seconds() {
                        let last = manager_cloned.last_activity.load(Ordering::Relaxed);
                        let now_ms = Self::now_ms();
                        let idle_ms = now_ms.saturating_sub(last);
                        let limit_ms = limit_seconds * 1000;

                        if idle_ms > limit_ms {
                            // idle -> unload
                            if manager_cloned.is_model_loaded() {
                                let unload_start = std::time::Instant::now();
                                info!(
                                    "Model idle for {}s (limit: {}s), unloading",
                                    idle_ms / 1000,
                                    limit_seconds
                                );

                                match manager_cloned.unload_model() {
                                    Ok(()) => {
                                        let unload_duration = unload_start.elapsed();
                                        info!(
                                            "Model unloaded due to inactivity (took {}ms)",
                                            unload_duration.as_millis()
                                        );
                                    }
                                    Err(e) => {
                                        error!("Failed to unload idle model: {}", e);
                                    }
                                }
                            }
                        }
                    }
                }
                debug!("Idle watcher thread shutting down gracefully");
            });
            *manager.watcher_handle.lock().unwrap() = Some(handle);
        }

        Ok(manager)
    }

    /// Lock the engine mutex, recovering from poison if a previous transcription panicked.
    fn lock_engine(&self) -> MutexGuard<'_, Option<LoadedEngine>> {
        self.engine.lock().unwrap_or_else(|poisoned| {
            warn!("Engine mutex was poisoned by a previous panic, recovering");
            poisoned.into_inner()
        })
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn begin_operation(&self) {
        // Serialize the claim with a pending background unload's final check.
        let _loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
        self.operation_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn touch_activity(&self) {
        self.last_activity.store(Self::now_ms(), Ordering::Relaxed);
    }

    pub fn stream_router(&self) -> Arc<StreamRouter> {
        Arc::clone(&self.stream_router)
    }

    /// Committed text of the running native stream.
    pub fn stream_session_text(&self) -> Option<String> {
        self.is_streaming().then(|| {
            self.stream_committed_text.lock().unwrap_or_else(|e| e.into_inner()).clone()
        })
    }

    /// Text the last native stream already sent to the target window.
    pub fn stream_delivered_text(&self) -> String {
        self.stream_delivered_text.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn is_streaming(&self) -> bool {
        self.stream_router.is_open() || self.stream_workers.streaming.load(Ordering::Acquire)
    }

    pub fn start_stream(
        &self,
        selected_language: String,
        translate_to_english: bool,
        on_committed_text: Option<NativeStreamCommittedCallback>,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: Vec<String>,
        detection_mode: crate::language_detection::LanguageDetectionMode,
    ) {
        self.stream_committed_text.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.stream_delivered_text.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if self.stream_router.is_open() {
            warn!("start_stream called while a stream is already open");
            return;
        }
        let Some(worker) = self.stream_workers.claim() else {
            warn!("start_stream called while a stream worker is already active");
            return;
        };
        self.begin_operation();

        let rx = self.stream_router.open();
        let manager = self.clone();
        let end_word = crate::spoken_end_word::observer(None);
        thread::spawn(move || {
            manager.run_stream_worker(
                rx,
                worker,
                selected_language,
                translate_to_english,
                on_committed_text,
                chinese_script_override,
                spoken_languages,
                detection_mode,
                end_word,
            )
        });
    }

    fn run_stream_worker(
        &self,
        rx: mpsc::Receiver<StreamCmd>,
        worker: StreamWorkerGuard,
        selected_language: String,
        translate_to_english: bool,
        on_committed_text: Option<NativeStreamCommittedCallback>,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: Vec<String>,
        detection_mode: crate::language_detection::LanguageDetectionMode,
        end_word: Option<crate::spoken_end_word::Observer>,
    ) {
        if !worker.wait_for_engine() {
            return;
        }

        {
            let mut is_loading = self.is_loading.lock().unwrap();
            while *is_loading {
                is_loading = self.loading_condvar.wait(is_loading).unwrap();
            }
        }

        if worker.is_cancelled() {
            return;
        }

        let model_id = self.get_current_model().unwrap_or_default();
        let loading_generation = self.loading_generation.load(Ordering::Acquire);
        let effective_language = if selected_language == "auto" && !spoken_languages.is_empty() {
            match (self.model_manager.get_model_info(&model_id), crate::catalog::LANGUAGE_DETECTOR.as_ref()) {
                (Some(model), Some(detector)) => {
                    let languages = crate::language_detection::policy::ModelLanguages {
                        languages: &model.supported_languages,
                        detects: model.supports_language_detection,
                        streaming: true,
                    };
                    match crate::language_detection::policy::plan(
                        &selected_language, &spoken_languages, &languages, detection_mode, &detector.labels,
                    ) {
                        crate::language_detection::policy::Plan::Fixed { language, .. } => language,
                        crate::language_detection::policy::Plan::Native => "auto".to_string(),
                        crate::language_detection::policy::Plan::Detect { languages, fallback, .. } => match fallback {
                            crate::language_detection::policy::DetectFallback::Native => "auto".to_string(),
                            crate::language_detection::policy::DetectFallback::FirstLanguage => languages.first().cloned().unwrap_or_else(|| "auto".to_string()),
                        },
                    }
                }
                _ => effective_language_for_model(&self.model_manager, &model_id, &selected_language),
            }
        } else {
            effective_language_for_model(&self.model_manager, &model_id, &selected_language)
        };
        let taken_engine = {
            let loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
            let mut engine = self.lock_engine();
            if !*loading && self.loading_generation.load(Ordering::Acquire) == loading_generation
                && self.current_model_id.lock().unwrap().as_deref() == Some(model_id.as_str()) {
                engine.take()
            } else { None }
        };
        let mut engine = match taken_engine {
            Some(engine) => engine,
            None => {
                info!(
                    "Native stream: model '{}' was unavailable before stream start; falling back to batch",
                    model_id
                );
                worker.release_engine();
                if worker.is_active() {
                    self.stream_router.clear();
                }
                drain_until_finalize(rx);
                return;
            }
        };

        let supports_streaming = match &engine {
            LoadedEngine::TranscribeCpp(session) => {
                let caps = session.model().capabilities();
                info!(
                    "Native stream: model '{}' supports_streaming={} supports_translate={} languages={:?}",
                    model_id,
                    caps.supports_streaming,
                    caps.supports_translate,
                    caps.languages,
                );
                caps.supports_streaming
            }
            _ => {
                info!(
                    "Native stream: model '{}' is not a transcribe.cpp model; falling back to batch",
                    model_id
                );
                false
            }
        };

        if !supports_streaming {
            self.return_engine(engine, &model_id, loading_generation);
            if worker.is_active() {
                self.stream_router.clear();
            }
            drain_until_finalize(rx);
            return;
        }

        let mut finalize_reply: Option<mpsc::Sender<Option<FinalizedStreamText>>> = None;
        let mut finalize_result: Option<Option<FinalizedStreamText>> = None;
        let stream_started = 'stream: {
            let session = match &mut engine {
                LoadedEngine::TranscribeCpp(session) => session,
                _ => break 'stream false,
            };
            let model = session.model();
            let backend = model.backend();
            let architecture = model.arch();
            let variant = model.variant();
            let run_options = transcribe_cpp_run_options(
                session,
                &effective_language,
                translate_to_english,
                TimestampKind::None,
            );
            let supported_languages = model.capabilities().languages;
            let initial_output_language = resolve_output_language_evidence(
                &selected_language,
                run_options.language.as_deref(),
                &supported_languages,
                run_options.target_language.as_deref() == Some("en"),
            );
            let committed_text_sink = if on_committed_text.is_some() {
                CommittedTextSink::IrreversibleAppendOnly
            } else {
                CommittedTextSink::ReplaceablePreview
            };
            let mut stream_settings = get_settings(&self.app_handle);
            if let Some(script) = chinese_script_override { stream_settings.chinese_script = script; }
            let latency_kind = self
                .model_manager
                .get_model_info(&model_id)
                .and_then(|info| info.native_streaming_latency_kind);
            let latency_preset = stream_settings
                .native_streaming_latency_presets
                .get(&model_id)
                .copied()
                .unwrap_or_default();
            let stream_options = native_stream_options(
                &model,
                &model_id,
                &architecture,
                latency_kind,
                latency_preset,
                stream_settings.native_streaming_show_interim_longer,
                committed_text_sink,
            );
            let latency_extension_active = stream_options.family.is_some();
            let mut stream = match session.stream(&run_options, &stream_options) {
                Ok(stream) => stream,
                Err(error) => {
                    error!("Failed to begin native transcribe.cpp stream: {}", error);
                    break 'stream false;
                }
            };

            if worker.is_cancelled() {
                stream.reset();
                break 'stream true;
            }
            self.stream_workers.streaming.store(true, Ordering::Release);
            self.touch_activity();
            info!(
                "Native transcribe.cpp stream started for model '{}' arch='{}' variant='{}' on backend '{}' with commit_policy={:?} sink={:?} latency_preset={:?} latency_extension_active={}",
                model_id,
                architecture,
                variant,
                backend,
                stream_options.commit_policy,
                committed_text_sink,
                latency_preset,
                latency_extension_active,
            );

            let mut perf = StreamPerf::new();
            let mut delivered_committed_text = String::new();
            // Freeze confident language before any irreversible script-converted output.
            let mut stream_output_language = initial_output_language.clone();
            while let Ok(cmd) = rx.recv() {
                if worker.is_cancelled() {
                    stream.reset();
                    break;
                }
                match cmd {
                    StreamCmd::Feed(pcm) => {
                        self.touch_activity();
                        perf.record_feed(pcm.len());
                        let feed_start = Instant::now();
                        let fed = stream.feed(&pcm);
                        if worker.is_cancelled() {
                            stream.reset();
                            break;
                        }
                        match fed {
                            Ok(update) => {
                                perf.record_compute(feed_start.elapsed());
                                perf.record_update(
                                    update.revision,
                                    update.input_received_ms,
                                    update.audio_committed_ms,
                                    update.buffered_ms,
                                );
                                if update.committed_changed || update.tentative_changed {
                                    let text = stream.text();
                                    debug!(
                                        "Native stream text update model='{}' arch='{}' revision={} result_changed={} committed_changed={} tentative_changed={} full_chars={} committed_chars={} tentative_chars={}",
                                        model_id,
                                        architecture,
                                        update.revision,
                                        update.result_changed,
                                        update.committed_changed,
                                        update.tentative_changed,
                                        text.full.chars().count(),
                                        text.committed.chars().count(),
                                        text.tentative.chars().count(),
                                    );
                                    perf.record_emit();
                                    if stream_output_language == OutputLanguageEvidence::Unknown
                                        && text.full.chars().count() >= 6
                                    {
                                        stream_output_language = with_model_detected_language(
                                            OutputLanguageEvidence::Unknown, stream.snapshot().language,
                                        );
                                        stream_output_language = with_text_detected_language(
                                            stream_output_language, &text.full, &supported_languages, &stream_settings,
                                        );
                                    }
                                    let committed = crate::chinese_script::convert_with_evidence(
                                        &text.committed, &stream_settings, &stream_output_language, &supported_languages,
                                    );
                                    let full = crate::chinese_script::convert_with_evidence(
                                        &text.full, &stream_settings, &stream_output_language, &supported_languages,
                                    );
                                    let tentative = full.strip_prefix(&committed).map(str::to_string)
                                        .unwrap_or_else(|| crate::chinese_script::convert_with_evidence(
                                            &text.tentative, &stream_settings, &stream_output_language, &supported_languages,
                                        ));
                                    let can_commit = stream_settings.chinese_script == ChineseScript::AsTranscribed
                                        || stream_output_language != OutputLanguageEvidence::Unknown;
                                    if update.committed_changed && can_commit {
                                        if let (Some(callback), Some(delta)) = (
                                            on_committed_text.as_ref(),
                                            native_stream_committed_delta(
                                                &mut delivered_committed_text,
                                                &committed,
                                            ),
                                        ) {
                                            self.stream_delivered_text.lock().unwrap_or_else(|e| e.into_inner()).push_str(&delta);
                                            callback(delta);
                                        }
                                    }
                                    if let Some(end_word) = &end_word {
                                        end_word.observe_text(&full);
                                    }
                                    *self.stream_committed_text.lock().unwrap_or_else(|e| e.into_inner()) = committed.clone();
                                    let (preview_final, preview_tail) =
                                        crate::managers::preview_output_mode::preview_text_for_session(&committed, &tentative);
                                    crate::overlay::emit_live_preview_update(
                                        &self.app_handle,
                                        &preview_final,
                                        &preview_tail,
                                    );
                                }
                                perf.maybe_log();
                            }
                            Err(error) => {
                                perf.record_compute(feed_start.elapsed());
                                warn!("Native stream feed failed: {}", error);
                            }
                        }
                    }
                    StreamCmd::Finalize(reply) => {
                        let finalize_start = Instant::now();
                        let finalized = stream.finalize();
                        if worker.is_cancelled() {
                            // The recording is transcribed again or discarded.
                            // Reply only once the engine is back.
                            finalize_reply = Some(reply);
                            finalize_result = Some(None);
                            break;
                        }
                        let result = match finalized {
                            Ok(update) => {
                                perf.record_compute(finalize_start.elapsed());
                                perf.record_update(
                                    update.revision,
                                    update.input_received_ms,
                                    update.audio_committed_ms,
                                    update.buffered_ms,
                                );
                                let text = stream.text();
                                debug!(
                                    "Native stream final text model='{}' arch='{}' revision={} full_chars={} committed_chars={} tentative_chars={}",
                                    model_id,
                                    architecture,
                                    update.revision,
                                    text.full.chars().count(),
                                    text.committed.chars().count(),
                                    text.tentative.chars().count(),
                                );
                                let final_text = text.full.clone();
                                let output_language = with_text_detected_language(
                                    with_model_detected_language(stream_output_language.clone(), stream.snapshot().language),
                                    &final_text, &supported_languages, &stream_settings,
                                );
                                let converted_final = crate::chinese_script::convert_with_evidence(
                                    &final_text, &stream_settings, &output_language, &supported_languages,
                                );
                                if let (Some(callback), Some(delta)) = (
                                    on_committed_text.as_ref(),
                                    native_stream_committed_delta(
                                        &mut delivered_committed_text,
                                        // Terminal delivery must use the model's authoritative
                                        // final hypothesis, not the append-only display snapshot.
                                        &converted_final,
                                    ),
                                ) {
                                    self.stream_delivered_text.lock().unwrap_or_else(|e| e.into_inner()).push_str(&delta);
                                    callback(delta);
                                }
                                crate::overlay::emit_live_preview_update(
                                    &self.app_handle,
                                    &crate::managers::preview_output_mode::preview_text_for_session(&converted_final, "").0,
                                    "",
                                );
                                Some(FinalizedStreamText {
                                    text: final_text,
                                    output_language,
                                    supported_languages: supported_languages.clone(),
                                    chinese_script: stream_settings.chinese_script,
                                })
                            }
                            Err(error) => {
                                perf.record_compute(finalize_start.elapsed());
                                error!(
                                    "Native stream finalize failed; falling back to batch: {}",
                                    error
                                );
                                None
                            }
                        };
                        perf.log_finalized(
                            result.as_ref().map(|result| result.text.len()).unwrap_or(0),
                        );
                        finalize_reply = Some(reply);
                        finalize_result = Some(result);
                        break;
                    }
                    StreamCmd::Cancel => {
                        stream.reset();
                        break;
                    }
                }
            }

            true
        };

        if !stream_started {
            self.return_engine(engine, &model_id, loading_generation);
            drain_until_finalize(rx);
            return;
        }

        self.return_engine(engine, &model_id, loading_generation);
        if let (Some(reply), Some(result)) = (finalize_reply, finalize_result) {
            let _ = reply.send(result);
        }
    }

    fn return_engine(&self, engine: LoadedEngine, expected_model_id: &str, generation: u64) {
        // Match and restore while holding the same locks as unload. A late
        // engine may neither resurrect an unloaded model nor displace a reload.
        let loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
        let mut slot = self.lock_engine();
        let still_current = !*loading && self.loading_generation.load(Ordering::Acquire) == generation
            && self.current_model_id.lock().unwrap().as_deref() == Some(expected_model_id);
        if still_current && slot.is_none() {
            *slot = Some(engine);
        } else {
            info!("Model changed/unloaded during transcription; dropping stale engine '{}'", expected_model_id);
        }
    }

    pub fn finalize_stream(&self) -> Result<Option<String>> {
        let Some(tx) = self.stream_router.take() else {
            return Ok(None);
        };

        let (reply_tx, reply_rx) = mpsc::channel();
        if tx.send(StreamCmd::Finalize(reply_tx)).is_err() {
            return Ok(None);
        }

        let finalized = match reply_rx.recv_timeout(STREAM_FINALIZE_REPLY_TIMEOUT) {
            Ok(Some(result)) => result,
            Ok(None) => return Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Free the engine for the batch run that follows, and keep a
                // late result from inserting the same text twice.
                self.stream_workers.cancel_active();
                self.cancel_dictation_engine_work();
                match reply_rx.recv_timeout(STREAM_STOP_TIMEOUT) {
                    // It finished just before the cancel.
                    Ok(Some(result)) => result,
                    _ => anyhow::bail!(
                        "Timed out waiting {:?} for native stream finalization",
                        STREAM_FINALIZE_REPLY_TIMEOUT
                    ),
                }
            }
        };

        let mut settings = get_settings(&self.app_handle);
        settings.chinese_script = finalized.chinese_script;
        let final_text = post_process_stream_text(
            finalized.text,
            &settings,
            &finalized.output_language,
            &finalized.supported_languages,
        );
        self.maybe_unload_immediately("streaming transcription");
        Ok(Some(final_text))
    }

    pub fn cancel_stream(&self) {
        // Before the engine: its worker must not go on to the next queued frame.
        self.stream_workers.cancel_active();
        if self.stream_router.is_open() || self.stream_workers.is_running() {
            self.cancel_dictation_engine_work();
        }
        if let Some(tx) = self.stream_router.take() {
            let _ = tx.send(StreamCmd::Cancel);
        }
    }

    pub fn cancel_file_transcription(&self) {
        // Request first: a file that takes the engine after the check below
        // sees the request before it starts.
        self.file_transcription_cancel_requested
            .store(true, Ordering::SeqCst);
        if self.file_transcription_in_engine.is_raised() {
            native_engine_supervisor().cancel();
        }
    }

    /// Stop the engine's work unless it belongs to a file transcription.
    fn cancel_dictation_engine_work(&self) {
        if !self.file_transcription_in_engine.is_raised() {
            native_engine_supervisor().cancel();
        }
    }

    pub fn begin_file_transcription_operation(&self) -> FileTranscriptionCancelGuard {
        self.file_transcription_cancel_requested
            .store(false, Ordering::Relaxed);
        FileTranscriptionCancelGuard {
            cancel_requested: self.file_transcription_cancel_requested.clone(),
        }
    }

    fn ensure_file_transcription_not_cancelled(&self) -> Result<()> {
        if self.is_file_transcription_cancel_requested() {
            anyhow::bail!("File transcription was cancelled");
        }
        Ok(())
    }

    pub fn is_file_transcription_cancel_requested(&self) -> bool {
        self.file_transcription_cancel_requested
            .load(Ordering::SeqCst)
    }

    fn run_cancelable_file_transcription<T, F>(&self, run: F) -> Result<T>
    where
        F: FnOnce() -> Result<T>,
    {
        self.ensure_file_transcription_not_cancelled()?;
        let result = run()?;
        self.ensure_file_transcription_not_cancelled()?;
        Ok(result)
    }

    fn try_engine(&self) -> Option<MutexGuard<'_, Option<LoadedEngine>>> {
        // Transcription holds the engine for its whole run; never wait for it here.
        match self.engine.try_lock() {
            Ok(engine) => Some(engine),
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        }
    }

    pub fn is_model_loaded(&self) -> bool {
        let Some(engine) = self.try_engine() else { return true };
        match engine.as_ref() {
            Some(LoadedEngine::TranscribeCpp(session)) => session.is_loaded(),
            other => other.is_some(),
        }
    }

    fn is_model_loaded_for(&self, model_id: &str) -> bool {
        self.get_current_model().as_deref() == Some(model_id)
            && self.is_model_loaded()
            && !self.reload_due()
    }

    /// A newer transcription can supersede `request_reload_when_idle`, so the next
    /// one reloads the model instead. A busy engine keeps its model.
    fn reload_due(&self) -> bool {
        self.reload_requested.load(Ordering::Acquire)
            && !matches!(self.engine.try_lock(), Err(TryLockError::WouldBlock))
    }

    pub fn try_start_loading(&self) -> Option<LoadingGuard> {
        let mut is_loading = self.is_loading.lock().unwrap();
        if *is_loading {
            return None;
        }
        *is_loading = true;
        self.loading_generation.fetch_add(1, Ordering::Relaxed);
        Some(LoadingGuard {
            is_loading: self.is_loading.clone(),
            loading_condvar: self.loading_condvar.clone(),
        })
    }

    /// Cancel native dictation work immediately without waiting for the engine lease.
    pub fn cancel_transcription(&self) {
        self.cancel_dictation_engine_work();
        self.cancel_stream();
    }

    /// Request unload on a background thread, keeping the UI event loop responsive.
    pub fn request_unload(self: &Arc<Self>) {
        self.unload_in_background(true);
    }

    /// Reload the model with changed settings, letting a running transcription finish first.
    /// A model that is still loading stays, because its caller waits for it; the next use reloads it.
    pub fn request_reload_when_idle(self: &Arc<Self>) {
        self.reload_requested.store(true, Ordering::Release);
        let loading = !matches!(self.is_loading.try_lock(), Ok(loading) if !*loading);
        if !loading && self.is_model_loaded() {
            self.unload_in_background(false);
        }
    }

    fn unload_in_background(self: &Arc<Self>, cancel_running: bool) {
        let generation = self.loading_generation.load(Ordering::Acquire);
        let stream_generation = self.stream_workers.next_id.load(Ordering::Acquire);
        let operation_generation = self.operation_generation.load(Ordering::Acquire);
        if cancel_running {
            // An explicit unload stops a file transcription too.
            native_engine_supervisor().cancel();
            self.cancel_stream();
        }
        let manager = Arc::clone(self);
        thread::spawn(move || {
            if !cancel_running {
                // Wait before taking the loading mutex, which other callers need meanwhile.
                drop(manager.lock_engine());
            }
            // A newer load supersedes this request. Hold the loading mutex while
            // clearing the engine so a new load cannot start between the check
            // and the unload; wait for the originally requested load to finish.
            let mut loading = manager.is_loading.lock().unwrap_or_else(|e| e.into_inner());
            while *loading {
                loading = manager.loading_condvar.wait(loading).unwrap_or_else(|e| e.into_inner());
            }
            if manager.loading_generation.load(Ordering::Acquire) != generation
                || manager.stream_workers.next_id.load(Ordering::Acquire) != stream_generation
                || manager.operation_generation.load(Ordering::Acquire) != operation_generation {
                return;
            }
            {
                let mut engine = manager.lock_engine();
                *engine = None;
                *manager.current_model_id.lock().unwrap() = None;
            }
            manager.language_detector.unload();
            let _ = manager.app_handle.emit(
                "model-state-changed",
                ModelStateEvent { event_type: "unloaded".to_string(), model_id: None, model_name: None, error: None },
            );
        });
    }

    /// The caller must retain its `try_start_loading()` guard through deletion
    /// and rollback. That claim serializes this operation with model switches.
    pub(crate) fn unload_model_for_deletion(&self, model_id: &str) -> Result<bool> {
        let loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
        if !*loading {
            anyhow::bail!("Model deletion requires an active loading claim");
        }
        if self.current_model_id.lock().unwrap().as_deref() != Some(model_id) {
            return Ok(false);
        }
        // Cancel before taking the engine mutex: file/override inference keeps
        // that mutex, while plain batch inference temporarily borrows the slot.
        native_engine_supervisor().cancel();
        let mut engine = self.lock_engine();
        let mut current = self.current_model_id.lock().unwrap();
        self.loading_generation.fetch_add(1, Ordering::AcqRel);
        *engine = None;
        *current = None;
        // A borrowed session may still be returning from the cancelled call.
        // Reap its child before callers remove the model file from disk.
        native_engine_supervisor().unload().wait();
        drop(current);
        drop(engine);
        self.language_detector.unload();
        let _ = self.app_handle.emit("model-state-changed", ModelStateEvent {
            event_type: "unloaded".to_string(), model_id: None, model_name: None, error: None,
        });
        drop(loading);
        Ok(true)
    }

    pub fn unload_model(&self) -> Result<()> {
        let unload_start = std::time::Instant::now();
        debug!("Starting to unload model");
        self.language_detector.unload();

        {
            let mut engine = self.lock_engine();
            *engine = None;
        }
        {
            let mut current_model = self.current_model_id.lock().unwrap();
            *current_model = None;
        }

        // Emit unloaded event
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "unloaded".to_string(),
                model_id: None,
                model_name: None,
                error: None,
            },
        );

        let unload_duration = unload_start.elapsed();
        debug!(
            "Model unloaded manually (took {}ms)",
            unload_duration.as_millis()
        );
        Ok(())
    }

    /// Unloads the model immediately if the setting is enabled and the model is loaded
    pub fn maybe_unload_immediately(&self, context: &str) {
        let settings = get_settings(&self.app_handle);
        if settings.model_unload_timeout != ModelUnloadTimeout::Immediately {
            return;
        }
        // Whoever still uses or waits for the model unloads it when done.
        if self.model_users.any() {
            return;
        }

        let mut engine = match self.engine.try_lock() {
            Ok(engine) => engine,
            Err(TryLockError::WouldBlock) => {
                warn!(
                    "Skipping immediate model unload after {} because the transcription engine is busy",
                    context
                );
                return;
            }
            Err(TryLockError::Poisoned(poisoned)) => {
                warn!("Engine mutex was poisoned during immediate unload, recovering");
                poisoned.into_inner()
            }
        };

        self.language_detector.unload();
        if engine.is_none() {
            return;
        }

        info!("Immediately unloading model after {}", context);
        *engine = None;
        drop(engine);

        {
            let mut current_model = self.current_model_id.lock().unwrap();
            *current_model = None;
        }

        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "unloaded".to_string(),
                model_id: None,
                model_name: None,
                error: None,
            },
        );
    }

    pub fn load_model(&self, model_id: &str) -> Result<()> {
        self.load_model_inner(model_id, None)
    }

    /// Load a model, optionally overriding the transcribe.cpp compute device for this load only.
    pub fn load_model_with_device(
        &self,
        model_id: &str,
        device_index: Option<usize>,
    ) -> Result<()> {
        self.load_model_inner(model_id, device_index)
    }

    fn load_model_inner(&self, model_id: &str, device_index: Option<usize>) -> Result<()> {
        crate::commands::models::cancel_pending_model_deletion_for_use(&self.app_handle, model_id)
            .map_err(anyhow::Error::msg)?;
        self.load_model_inner_after_deletion_check(model_id, device_index)
    }

    /// Only the deletion worker retaining its loading claim may restore its own model.
    pub(crate) fn restore_model_after_failed_deletion(&self, model_id: &str) -> Result<()> {
        self.load_model_inner_after_deletion_check(model_id, None)
    }

    fn load_model_inner_after_deletion_check(&self, model_id: &str, device_index: Option<usize>) -> Result<()> {
        let generation = crate::notices::begin_next(&self.app_handle, "model");
        let result = self.load_model_with_notice(model_id, device_index);
        match &result {
            Ok(()) => crate::notices::succeed(&self.app_handle, "model", generation),
            Err(error) => crate::notices::raise(&self.app_handle, "model", Some(generation), "error", "Model load failed",
                Some("errors.modelLoadFailedTitle"), Some(format!("{}: {}", model_id, error)), Some("models")),
        }
        result
    }

    fn load_model_with_notice(&self, model_id: &str, device_index: Option<usize>) -> Result<()> {
        let load_start = std::time::Instant::now();
        debug!("Starting to load model: {}", model_id);
        self.reload_requested.store(false, Ordering::Release);

        // Emit loading started event
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "loading_started".to_string(),
                model_id: Some(model_id.to_string()),
                model_name: None,
                error: None,
            },
        );

        let model_info = match self.model_manager.get_model_info(model_id) {
            Some(model_info) => model_info,
            None => {
                let error_msg = format!("Model not found: {}", model_id);
                let _ = self.app_handle.emit(
                    "model-state-changed",
                    ModelStateEvent {
                        event_type: "loading_failed".to_string(),
                        model_id: Some(model_id.to_string()),
                        model_name: None,
                        error: Some(error_msg.clone()),
                    },
                );
                return Err(anyhow::anyhow!(error_msg));
            }
        };

        let emit_loading_failed = |error_msg: &str| {
            let _ = self.app_handle.emit(
                "model-state-changed",
                ModelStateEvent {
                    event_type: "loading_failed".to_string(),
                    model_id: Some(model_id.to_string()),
                    model_name: Some(model_info.name.clone()),
                    error: Some(error_msg.to_string()),
                },
            );
        };

        if !model_info.is_downloaded {
            let error_msg = "Model not downloaded";
            emit_loading_failed(error_msg);
            return Err(anyhow::anyhow!(error_msg));
        }

        let model_path = self
            .model_manager
            .get_model_path(model_id)
            .inspect_err(|error| emit_loading_failed(&error.to_string()))?;

        if matches!(
            &model_info.engine_type,
            EngineType::TranscribeCpp | EngineType::Whisper
        ) {
            ensure_transcribe_backend_initialized().inspect_err(|err| {
                emit_loading_failed(&format!(
                    "Failed to initialize transcribe.cpp before loading {model_id}: {err}"
                ));
            })?;
        }

        // Create appropriate engine based on model type

        let loaded_engine = match model_info.engine_type {
            EngineType::TranscribeCpp | EngineType::Whisper => {
                let settings = get_settings(&self.app_handle);
                let backend = if device_index.is_some() { Backend::Auto } else {
                    select_transcribe_cpp_backend(settings.whisper_accelerator)
                };
                let device = match device_index {
                    Some(index) => DeviceSelector::Index(index),
                    None if settings.whisper_accelerator == WhisperAcceleratorSetting::Gpu
                        && !transcribe_gpu_disabled_for_host() => settings.whisper_gpu_device.clone()
                        .map(DeviceSelector::Key).unwrap_or(DeviceSelector::Auto),
                    None => DeviceSelector::Auto,
                };
                let requested_device = format!("{:?}", device);
                let model = Model::load(&model_path, backend, device).map_err(|e| {
                    let error_msg = format!("Failed to load transcribe.cpp model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                let bound_backend = model.backend();
                let session = model.session()?;
                let caps = session.model().capabilities();
                self.model_manager.set_runtime_capabilities(
                    model_id,
                    caps.supports_streaming,
                    caps.supports_translate,
                    caps.supports_language_detect,
                    caps.languages.clone(),
                );
                let bound_device = model.bound_device();
                let bound_device_uuid = model.bound_device_uuid().unwrap_or("none");
                info!(
                    "Loaded transcribe.cpp model '{}' (requested backend {:?}, requested device '{}', bound backend '{}', bound device '{}' (uuid {}), supports_streaming={}, supports_translate={}, supports_language_detect={})",
                    model_id,
                    backend,
                    requested_device,
                    bound_backend,
                    bound_device,
                    bound_device_uuid,
                    caps.supports_streaming,
                    caps.supports_translate,
                    caps.supports_language_detect
                );
                LoadedEngine::TranscribeCpp(session)
            }
            EngineType::Parakeet => {
                let engine =
                    ParakeetModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                        let error_msg =
                            format!("Failed to load parakeet model {}: {}", model_id, e);
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::Parakeet(engine)
            }
            EngineType::Moonshine => {
                let engine = MoonshineModel::load(
                    &model_path,
                    MoonshineVariant::Base,
                    &Quantization::default(),
                )
                .map_err(|e| {
                    let error_msg = format!("Failed to load moonshine model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Moonshine(engine)
            }
            EngineType::MoonshineStreaming => {
                let engine = StreamingModel::load(&model_path, 0, &Quantization::default())
                    .map_err(|e| {
                        let error_msg = format!(
                            "Failed to load moonshine streaming model {}: {}",
                            model_id, e
                        );
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::MoonshineStreaming(engine)
            }
            EngineType::SenseVoice => {
                let engine =
                    SenseVoiceModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                        let error_msg =
                            format!("Failed to load SenseVoice model {}: {}", model_id, e);
                        emit_loading_failed(&error_msg);
                        anyhow::anyhow!(error_msg)
                    })?;
                LoadedEngine::SenseVoice(engine)
            }
            EngineType::GigaAM => {
                let engine = GigaAMModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load gigaam model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::GigaAM(engine)
            }
            EngineType::Canary => {
                let engine = CanaryModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load canary model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Canary(engine)
            }
            EngineType::Cohere => {
                let engine = CohereModel::load(&model_path, &Quantization::Int8).map_err(|e| {
                    let error_msg = format!("Failed to load cohere model {}: {}", model_id, e);
                    emit_loading_failed(&error_msg);
                    anyhow::anyhow!(error_msg)
                })?;
                LoadedEngine::Cohere(engine)
            }
        };

        // Update the current engine and model ID
        {
            let mut engine = self.lock_engine();
            *engine = Some(loaded_engine);
        }
        {
            let mut current_model = self.current_model_id.lock().unwrap();
            *current_model = Some(model_id.to_string());
        }

        self.touch_activity();

        // Emit loading completed event
        let _ = self.app_handle.emit(
            "model-state-changed",
            ModelStateEvent {
                event_type: "loading_completed".to_string(),
                model_id: Some(model_id.to_string()),
                model_name: Some(model_info.name.clone()),
                error: None,
            },
        );

        let load_duration = load_start.elapsed();
        debug!(
            "Successfully loaded transcription model: {} (took {}ms)",
            model_id,
            load_duration.as_millis()
        );
        Ok(())
    }

    pub fn ensure_model_loaded(&self, model_id: &str) -> Result<()> {
        let model_id = model_id.trim();
        if model_id.is_empty() {
            return Err(anyhow::anyhow!("No local transcription model is selected."));
        }

        crate::commands::models::cancel_pending_model_deletion_for_use(&self.app_handle, model_id)
            .map_err(anyhow::Error::msg)?;

        loop {
            {
                let mut is_loading = self.is_loading.lock().unwrap();
                while *is_loading {
                    is_loading = self.loading_condvar.wait(is_loading).unwrap();
                }
            }

            if self.is_model_loaded_for(model_id) {
                return Ok(());
            }

            let Some(_loading_guard) = self.try_start_loading() else {
                continue;
            };

            info!(
                "Loading local transcription model before transcription: {}",
                model_id
            );
            return self.load_model(model_id);
        }
    }

    /// Kicks off the model loading in a background thread if it's not already loaded
    pub fn initiate_model_load(&self) {
        let settings = get_settings(&self.app_handle);
        self.initiate_model_load_for(&settings.selected_model);
    }

    /// Kicks off loading for an explicitly resolved model. Recording bindings use this so
    /// profile-scoped model overrides are prepared instead of the global default model.
    pub fn initiate_model_load_for(&self, model_id: &str) {
        let model_id = model_id.trim().to_string();

        if model_id.is_empty() {
            error!("Failed to load model: no local transcription model is selected");
            return;
        }

        if let Err(error) = crate::commands::models::cancel_pending_model_deletion_for_use(
            &self.app_handle, &model_id,
        ) {
            error!("Failed to load model: {}", error);
            return;
        }

        if self.is_model_loaded_for(&model_id) {
            return;
        }

        let Some(loading_guard) = self.try_start_loading() else {
            return;
        };
        let self_clone = self.clone();
        thread::spawn(move || {
            let _loading_guard = loading_guard;
            if let Err(e) = self_clone.load_model(&model_id) {
                error!("Failed to load model: {}", e);
            }
        });
    }

    /// Loads a temporary file-transcription override without forcing the command thread to
    /// remain blocked inside a native model loader. The caller must send `Keep` after a
    /// successful load to use the override for transcription. Sending `Restore`, dropping the
    /// decision channel, or dropping the result receiver restores the previously loaded model.
    pub fn initiate_file_transcription_override_model_load(
        &self,
        model_id: String,
    ) -> (
        mpsc::Receiver<std::result::Result<FileTranscriptionModelOverride, String>>,
        mpsc::SyncSender<FileTranscriptionOverrideLoadDecision>,
    ) {
        let manager = self.clone();
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        let (decision_tx, decision_rx) = mpsc::sync_channel(1);

        thread::spawn(move || {
            manager.run_file_transcription_override_model_load(
                &model_id,
                result_tx,
                decision_rx,
            );
        });

        (result_rx, decision_tx)
    }

    fn run_file_transcription_override_model_load(
        &self,
        model_id: &str,
        result_tx: mpsc::SyncSender<std::result::Result<FileTranscriptionModelOverride, String>>,
        decision_rx: mpsc::Receiver<FileTranscriptionOverrideLoadDecision>,
    ) {
        let mut keep_requested = false;
        let loading_guard = loop {
            match decision_rx.try_recv() {
                Ok(FileTranscriptionOverrideLoadDecision::Restore)
                | Err(mpsc::TryRecvError::Disconnected) => return,
                Ok(FileTranscriptionOverrideLoadDecision::Keep) => {
                    keep_requested = true;
                    warn!(
                        "File-transcription override model was accepted before loading completed"
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }

            {
                let mut is_loading = self.is_loading.lock().unwrap();
                if *is_loading {
                    let (next_guard, _) = self
                        .loading_condvar
                        .wait_timeout(is_loading, FILE_TRANSCRIPTION_MODEL_LOAD_POLL_INTERVAL)
                        .unwrap();
                    is_loading = next_guard;
                }
                if *is_loading {
                    continue;
                }
            }

            if let Some(loading_guard) = self.try_start_loading() {
                break loading_guard;
            }
        };

        match decision_rx.try_recv() {
            Ok(FileTranscriptionOverrideLoadDecision::Restore)
            | Err(mpsc::TryRecvError::Disconnected) => return,
            Ok(FileTranscriptionOverrideLoadDecision::Keep) => {
                keep_requested = true;
                warn!("File-transcription override model was accepted before loading started");
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }

        // Capture restoration state only after claiming the loading lane: a
        // selection may have changed while this loader was waiting for it.
        let previous_model_id = self.get_current_model();
        let loading_generation = self.loading_generation.load(Ordering::Relaxed);
        let load_result = self
            .load_model(model_id)
            .map_err(|error| format!("Failed to load override model: {error}"));

        if let Err(load_error) = load_result {
            let error = match self
                .restore_file_transcription_override_model(previous_model_id.as_deref())
            {
                Ok(()) => load_error,
                Err(restore_error) => format!("{load_error}; {restore_error}"),
            };
            let _ = result_tx.send(Err(error));
            return;
        }

        let model_override = FileTranscriptionModelOverride {
            loading_generation,
            previous_model_id: previous_model_id.clone(),
        };
        if result_tx.send(Ok(model_override)).is_err()
            || (!keep_requested
                && decision_rx.recv() != Ok(FileTranscriptionOverrideLoadDecision::Keep))
        {
            if let Err(error) =
                self.restore_file_transcription_override_model(previous_model_id.as_deref())
            {
                error!(
                    "Failed to restore local model after cancelling override load: {}",
                    error
                );
            }
        }

        drop(loading_guard);
    }

    pub fn finish_file_transcription_model_override(
        &self,
        model_override: FileTranscriptionModelOverride,
    ) -> std::result::Result<(), String> {
        {
            let mut is_loading = self.is_loading.lock().unwrap();
            loop {
                // Every newer loading claim (including a model selection that
                // does not load an engine) supersedes this temporary override.
                if self.loading_generation.load(Ordering::Relaxed)
                    != model_override.loading_generation
                {
                    return Ok(());
                }
                // A dictation waiting behind the file relies on this same model;
                // one that needs another model would have claimed a newer load.
                if self.model_users.any() {
                    return Ok(());
                }
                if !*is_loading {
                    *is_loading = true;
                    break;
                }
                // Keep can be accepted just before the loader drops its guard.
                is_loading = self.loading_condvar.wait(is_loading).unwrap();
            }
        }
        let _loading_guard = LoadingGuard {
            is_loading: self.is_loading.clone(),
            loading_condvar: self.loading_condvar.clone(),
        };
        // Ownership was checked and claimed under the same mutex used by model
        // selection, so a newer selection cannot slip between check and restore.
        self.restore_file_transcription_override_model(model_override.previous_model_id.as_deref())
    }

    fn restore_file_transcription_override_model(
        &self,
        previous_model_id: Option<&str>,
    ) -> std::result::Result<(), String> {
        match previous_model_id {
            Some(previous_model_id) if self.is_model_loaded_for(previous_model_id) => Ok(()),
            Some(previous_model_id) => self.load_model(previous_model_id).map_err(|error| {
                format!(
                    "Failed to restore previously loaded model '{}': {}",
                    previous_model_id, error
                )
            }),
            None => self
                .unload_model()
                .map_err(|error| format!("Failed to unload temporary override model: {error}")),
        }
    }

    pub fn get_current_model(&self) -> Option<String> {
        // An empty slot may be borrowed by a stream. Only discard the id
        // when a session is still here but its worker model is gone.
        if let Some(engine) = self.try_engine() {
            if let Some(LoadedEngine::TranscribeCpp(session)) = engine.as_ref() {
                if !session.is_loaded() {
                    return None;
                }
            }
        }
        let current_model = self.current_model_id.lock().unwrap();
        current_model.clone()
    }

    pub fn transcribe(&self, audio: Vec<f32>, apply_custom_words_enabled: bool) -> Result<String> {
        #[cfg(debug_assertions)]
        if std::env::var("HANDY_FORCE_TRANSCRIPTION_FAILURE").is_ok() {
            return Err(anyhow::anyhow!(
                "Simulated transcription failure (HANDY_FORCE_TRANSCRIPTION_FAILURE)"
            ));
        }

        // Update last activity timestamp
        let model_user = self.model_users.enter();
        self.begin_operation();
        self.touch_activity();

        let st = std::time::Instant::now();

        debug!("Audio vector length: {}", audio.len());

        if audio.is_empty() {
            debug!("Empty audio vector");
            drop(model_user);
            self.maybe_unload_immediately("empty audio");
            return Ok(String::new());
        }

        // Check if model is loaded, if not try to load it
        {
            // If the model is loading, wait for it to complete.
            let mut is_loading = self.is_loading.lock().unwrap();
            while *is_loading {
                is_loading = self.loading_condvar.wait(is_loading).unwrap();
            }

            let engine_guard = self.lock_engine();
            if engine_guard.is_none() {
                return Err(anyhow::anyhow!("Model is not loaded for transcription."));
            }
        }

        // Get current settings for configuration
        let settings = get_settings(&self.app_handle);
        let active_model = self
            .get_current_model()
            .unwrap_or_else(|| settings.selected_model.clone());
        let effective_language = self.language_for_audio(
            &active_model, &settings.selected_language, &settings, &audio, || Ok(()),
        )?.intent().to_string();
        let recognition_language = if settings.selected_language == "auto" && !settings.spoken_languages.is_empty() {
            &effective_language
        } else {
            &settings.selected_language
        };
        let model_info = self.model_manager.get_model_info(&active_model);
        let (output_language, supported_languages) = local_output_language_context(
            model_info.as_ref(),
            recognition_language,
            &effective_language,
            settings.translate_to_english,
        );

        // Perform transcription with the appropriate engine.
        // We use catch_unwind to prevent engine panics from poisoning the mutex,
        // which would make the app hang indefinitely on subsequent operations.
        let result = {
            let loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
            let mut engine_guard = self.lock_engine();
            let loading_generation = self.loading_generation.load(Ordering::Acquire);
            if *loading || self.current_model_id.lock().unwrap().as_deref() != Some(active_model.as_str()) {
                anyhow::bail!("Model changed before transcription began");
            }

            // Take the engine out so we own it during transcription.
            // If the engine panics, we simply don't put it back (effectively unloading it)
            // instead of poisoning the mutex.
            let mut engine = match engine_guard.take() {
                Some(e) => e,
                None => {
                    return Err(anyhow::anyhow!(
                        "Model failed to load after auto-load attempt. Please check your model settings."
                    ));
                }
            };

            // Release the lock before transcribing — no mutex held during the engine call
            drop(engine_guard);
            drop(loading);

            let transcribe_result = catch_unwind(AssertUnwindSafe(
                || -> Result<transcribe_rs::TranscriptionResult> {
                    match &mut engine {
                        LoadedEngine::TranscribeCpp(session) => {
                            let initial_prompt = {
                                let current_model_id = self.current_model_id.lock().unwrap();
                                current_model_id
                                    .as_ref()
                                    .and_then(|id| settings.transcription_prompts.get(id))
                                    .filter(|prompt| !prompt.trim().is_empty())
                                    .cloned()
                            };
                            transcribe_cpp_transcription_with_prompt(
                                session,
                                &audio,
                                &effective_language,
                                settings.translate_to_english,
                                build_whisper_initial_prompt(
                                    initial_prompt,
                                    &settings.custom_words,
                                    apply_custom_words_enabled,
                                ),
                            )
                        }
                        LoadedEngine::Parakeet(parakeet_engine) => {
                            let params = ParakeetParams {
                                timestamp_granularity: Some(TimestampGranularity::Segment),
                                ..Default::default()
                            };
                            parakeet_engine
                                .transcribe_with(&audio, &params)
                                .map_err(|e| {
                                    anyhow::anyhow!("Parakeet transcription failed: {}", e)
                                })
                        }
                        LoadedEngine::Moonshine(moonshine_engine) => moonshine_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| anyhow::anyhow!("Moonshine transcription failed: {}", e)),
                        LoadedEngine::MoonshineStreaming(streaming_engine) => streaming_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| {
                                anyhow::anyhow!("Moonshine streaming transcription failed: {}", e)
                            }),
                        LoadedEngine::SenseVoice(sense_voice_engine) => {
                            let language = match recognition_language.as_str() {
                                "zh" | "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                                "en" => Some("en".to_string()),
                                "ja" => Some("ja".to_string()),
                                "ko" => Some("ko".to_string()),
                                "yue" => Some("yue".to_string()),
                                _ => None,
                            };
                            let params = SenseVoiceParams {
                                language,
                                use_itn: Some(true),
                            };
                            sense_voice_engine
                                .transcribe_with(&audio, &params)
                                .map_err(|e| {
                                    anyhow::anyhow!("SenseVoice transcription failed: {}", e)
                                })
                        }
                        LoadedEngine::GigaAM(gigaam_engine) => gigaam_engine
                            .transcribe(&audio, &TranscribeOptions::default())
                            .map_err(|e| anyhow::anyhow!("GigaAM transcription failed: {}", e)),
                        LoadedEngine::Canary(canary_engine) => {
                            let language = if recognition_language.as_str() == "auto" {
                                None
                            } else {
                                Some(recognition_language.to_string())
                            };
                            let options = TranscribeOptions {
                                language,
                                translate: settings.translate_to_english,
                                ..Default::default()
                            };
                            canary_engine
                                .transcribe(&audio, &options)
                                .map_err(|e| anyhow::anyhow!("Canary transcription failed: {}", e))
                        }
                        LoadedEngine::Cohere(cohere_engine) => {
                            let language = if recognition_language.as_str() == "auto" {
                                None
                            } else if recognition_language.as_str() == "zh-Hans"
                                || recognition_language.as_str() == "zh-Hant"
                            {
                                Some("zh".to_string())
                            } else {
                                Some(recognition_language.to_string())
                            };
                            let options = TranscribeOptions {
                                language,
                                ..Default::default()
                            };
                            cohere_engine
                                .transcribe(&audio, &options)
                                .map_err(|e| anyhow::anyhow!("Cohere transcription failed: {}", e))
                        }
                    }
                },
            ));

            match transcribe_result {
                Ok(inner_result) => {
                    // Success or normal error — put the engine back
                    self.return_engine(engine, &active_model, loading_generation);
                    inner_result?
                }
                Err(panic_payload) => {
                    // Engine panicked — do NOT put it back (it's in an unknown state).
                    // The engine is dropped here, effectively unloading it.
                    let panic_msg = panic_payload_message(panic_payload.as_ref());
                    error!(
                        "Transcription engine panicked: {}. Model has been unloaded.",
                        panic_msg
                    );

                    // A panic from a superseded engine must not clear a newer model.
                    let cleared = {
                        let loading = self.is_loading.lock().unwrap_or_else(|e| e.into_inner());
                        let slot = self.lock_engine();
                        let mut current = self.current_model_id.lock().unwrap_or_else(|e| e.into_inner());
                        if !*loading && slot.is_none()
                            && self.loading_generation.load(Ordering::Acquire) == loading_generation
                            && current.as_deref() == Some(active_model.as_str()) {
                            *current = None;
                            true
                        } else { false }
                    };

                    if cleared { let _ = self.app_handle.emit(
                        "model-state-changed",
                        ModelStateEvent {
                            event_type: "unloaded".to_string(),
                            model_id: None,
                            model_name: None,
                            error: Some(format!("Engine panicked: {}", panic_msg)),
                        },
                    ); }

                    return Err(anyhow::anyhow!(
                        "Transcription engine panicked: {}. The model has been unloaded and will reload on next attempt.",
                        panic_msg
                    ));
                }
            }
        };

        let filtered_result = post_process_transcription_text(
            result.text,
            &settings,
            apply_custom_words_enabled,
            &output_language,
            &supported_languages,
        );

        let et = std::time::Instant::now();
        let translation_note = if settings.translate_to_english {
            " (translated)"
        } else {
            ""
        };
        info!(
            "Transcription completed in {}ms{}",
            (et - st).as_millis(),
            translation_note
        );

        let final_result = filtered_result;

        if final_result.is_empty() {
            info!("Transcription result is empty");
        } else {
            info!(
                "Transcription result: {}",
                crate::utils::redact_text(&final_result, settings.log_transcription_text)
            );
        }

        drop(model_user);
        self.maybe_unload_immediately("transcription");

        Ok(final_result)
    }

    /// Transcribe audio with optional language/translation/prompt overrides.
    /// Used by transcription profiles to override global settings.
    pub fn transcribe_with_overrides(
        &self,
        audio: Vec<f32>,
        captured_settings: &AppSettings,
        language_override: Option<&str>,
        translate_override: Option<bool>,
        prompt_override: Option<String>,
        apply_custom_words_enabled: bool,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: &[String],
        detection_mode: crate::language_detection::LanguageDetectionMode,
        detection_window_secs: u32,
        chunk_whisper_dictation: bool,
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<(String, Option<crate::language_detection::LanguageDecision>)> {
        check_cancelled()?;
        // Update last activity timestamp
        let model_user = self.model_users.enter();
        self.begin_operation();
        self.touch_activity();

        let st = std::time::Instant::now();

        debug!("Audio vector length: {} (with overrides)", audio.len());

        if audio.len() == 0 {
            debug!("Empty audio vector");
            return Ok((String::new(), None));
        }

        // Check if model is loaded
        {
            let mut is_loading = self.is_loading.lock().unwrap();
            while *is_loading {
                is_loading = self.loading_condvar.wait(is_loading).unwrap();
            }

            let engine_guard = self.engine.lock().unwrap();
            if engine_guard.is_none() {
                return Err(anyhow::anyhow!("Model is not loaded for transcription."));
            }
        }

        let mut settings = captured_settings.clone();
        if let Some(script) = chinese_script_override { settings.chinese_script = script; }
        settings.spoken_languages = spoken_languages.to_vec();
        settings.language_detection = detection_mode;
        settings.language_detection_window_secs = detection_window_secs;

        // Apply overrides
        let selected_language = language_override
            .map(|s| s.to_string())
            .unwrap_or_else(|| settings.selected_language.clone());
        let translate_to_english = translate_override.unwrap_or(settings.translate_to_english);
        let active_model = settings.selected_model.trim();
        let language_decision = self.language_for_audio(
            active_model, &selected_language, &settings, &audio, &check_cancelled,
        )?;
        let effective_language = language_decision.intent().to_string();
        let recognition_language = if selected_language == "auto" && !settings.spoken_languages.is_empty() {
            &effective_language
        } else {
            &selected_language
        };
        let model_info = self.model_manager.get_model_info(active_model);
        let (output_language, supported_languages) = local_output_language_context(
            model_info.as_ref(),
            recognition_language,
            &effective_language,
            translate_to_english,
        );

        let mut language_applied = false;
        let result = {
            let loading = self.is_loading.lock().unwrap_or_else(|err| err.into_inner());
            let mut engine_guard = self.lock_engine();
            if *loading || self.current_model_id.lock().unwrap().as_deref() != Some(active_model) {
                anyhow::bail!("Model changed before transcription began");
            }
            drop(loading);
            check_cancelled()?;
            let engine = engine_guard.as_mut().ok_or_else(|| {
                anyhow::anyhow!("Model failed to load. Please check your model settings.")
            })?;

            match engine {
                LoadedEngine::TranscribeCpp(session) => {
                    language_applied = transcribe_cpp_run_options(
                        session, &effective_language, translate_to_english, TimestampKind::Segment,
                    ).language.is_some();
                    let initial_prompt = prompt_override
                        .filter(|prompt| !prompt.trim().is_empty())
                        .or_else(|| {
                            let current_model_id = self.current_model_id.lock().unwrap();
                            current_model_id
                                .as_ref()
                                .and_then(|id| settings.transcription_prompts.get(id))
                                .filter(|prompt| !prompt.trim().is_empty())
                                .cloned()
                        });
                    self.transcribe_cpp_dictation(
                        session,
                        &audio,
                        &settings,
                        &effective_language,
                        translate_to_english,
                        build_whisper_initial_prompt(
                            initial_prompt,
                            &settings.custom_words,
                            apply_custom_words_enabled,
                        ),
                        chunk_whisper_dictation,
                        &check_cancelled,
                    )?
                }
                LoadedEngine::Parakeet(parakeet_engine) => {
                    let params = ParakeetParams {
                        timestamp_granularity: Some(TimestampGranularity::Segment),
                        ..Default::default()
                    };

                    parakeet_engine
                        .transcribe_with(&audio, &params)
                        .map_err(|e| anyhow::anyhow!("Parakeet transcription failed: {}", e))?
                }
                LoadedEngine::Moonshine(moonshine_engine) => moonshine_engine
                    .transcribe(&audio, &TranscribeOptions::default())
                    .map_err(|e| anyhow::anyhow!("Moonshine transcription failed: {}", e))?,
                LoadedEngine::MoonshineStreaming(streaming_engine) => streaming_engine
                    .transcribe(&audio, &TranscribeOptions::default())
                    .map_err(|e| {
                        anyhow::anyhow!("Moonshine streaming transcription failed: {}", e)
                    })?,
                LoadedEngine::SenseVoice(sense_voice_engine) => {
                    let language = match recognition_language.as_str() {
                        "zh" | "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                        "en" => Some("en".to_string()),
                        "ja" => Some("ja".to_string()),
                        "ko" => Some("ko".to_string()),
                        "yue" => Some("yue".to_string()),
                        _ => None,
                    };
                    language_applied = language.is_some();
                    let params = SenseVoiceParams {
                        language,
                        use_itn: Some(true),
                    };
                    sense_voice_engine
                        .transcribe_with(&audio, &params)
                        .map_err(|e| anyhow::anyhow!("SenseVoice transcription failed: {}", e))?
                }
                LoadedEngine::GigaAM(gigaam_engine) => gigaam_engine
                    .transcribe(&audio, &TranscribeOptions::default())
                    .map_err(|e| anyhow::anyhow!("GigaAM transcription failed: {}", e))?,
                LoadedEngine::Canary(canary_engine) => {
                    let language = if recognition_language.as_str() == "auto" {
                        None
                    } else {
                        Some(recognition_language.to_string())
                    };
                    language_applied = language.is_some();
                    let options = TranscribeOptions {
                        language,
                        translate: translate_to_english,
                        ..Default::default()
                    };
                    canary_engine
                        .transcribe(&audio, &options)
                        .map_err(|e| anyhow::anyhow!("Canary transcription failed: {}", e))?
                }
                LoadedEngine::Cohere(cohere_engine) => {
                    let language = if recognition_language.as_str() == "auto" {
                        None
                    } else if recognition_language.as_str() == "zh-Hans" || recognition_language.as_str() == "zh-Hant" {
                        Some("zh".to_string())
                    } else {
                        Some(recognition_language.to_string())
                    };
                    language_applied = language.is_some();
                    let options = TranscribeOptions {
                        language,
                        ..Default::default()
                    };
                    cohere_engine
                        .transcribe(&audio, &options)
                        .map_err(|e| anyhow::anyhow!("Cohere transcription failed: {}", e))?
                }
            }
        };

        let filtered_result = post_process_transcription_text(
            result.text,
            &settings,
            apply_custom_words_enabled,
            &output_language,
            &supported_languages,
        );

        let et = std::time::Instant::now();
        let translation_note = if translate_to_english {
            " (translated)"
        } else {
            ""
        };
        info!(
            "Transcription with overrides (lang={}) completed in {}ms{}",
            selected_language,
            (et - st).as_millis(),
            translation_note
        );

        let final_result = filtered_result;

        drop(model_user);
        if settings.model_unload_timeout == ModelUnloadTimeout::Immediately && !self.model_users.any() {
            info!("Immediately unloading model after transcription");
            if let Err(e) = self.unload_model() {
                error!("Failed to immediately unload model: {}", e);
            }
        }

        let recorded_language = language_applied.then_some(language_decision);
        Ok((final_result, recorded_language))
    }

    fn transcribe_cpp_dictation(
        &self,
        session: &mut Session,
        audio: &[f32],
        settings: &AppSettings,
        effective_language: &str,
        translate_to_english: bool,
        initial_prompt: Option<String>,
        chunk_whisper_dictation: bool,
        check_cancelled: &dyn Fn() -> Result<()>,
    ) -> Result<TranscriptionResult> {
        let limits = WhisperChunkLimits::from_settings(settings);
        let chunk = should_chunk_whisper_dictation(
            chunk_whisper_dictation,
            &session.model().arch(),
            audio.len(),
            limits,
        );
        let mut recognize = |samples: &[f32]| {
            transcribe_cpp_transcription_with_prompt(
                session,
                samples,
                effective_language,
                translate_to_english,
                initial_prompt.clone(),
            )
        };
        if chunk {
            let separator = if translate_to_english {
                " "
            } else {
                merge_separator_for_language(effective_language)
            };
            match self.transcribe_with_whisper_chunking(
                audio,
                settings,
                separator,
                limits,
                check_cancelled,
                |samples, _| recognize(&padded_chunk_audio(&samples)),
            ) {
                Ok((result, _, _)) => return Ok(result),
                Err(error) if error.is::<ChunkingVadError>() => {
                    check_cancelled()?;
                    warn!("Dictation VAD failed; transcribing the complete recording: {error}");
                }
                Err(error) => return Err(error),
            }
        }
        check_cancelled()?;
        recognize(audio)
    }

    pub fn transcribe_file_text(
        &self,
        audio: Vec<f32>,
        language_override: Option<&str>,
        translate_override: Option<bool>,
        prompt_override: Option<String>,
        apply_custom_words_enabled: bool,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: &[String],
        detection_mode: crate::language_detection::LanguageDetectionMode,
        detection_window_secs: u32,
    ) -> Result<(String, FileTranscriptionExecutionMeta)> {
        let outcome = self.run_file_transcription(
            audio,
            language_override,
            translate_override,
            prompt_override,
            apply_custom_words_enabled,
            chinese_script_override,
            spoken_languages,
            detection_mode,
            detection_window_secs,
        );
        // Also after a failed or cancelled file.
        self.maybe_unload_immediately("file transcription");
        let (
            result,
            meta,
            selected_language,
            settings,
            translate_to_english,
            output_language,
            supported_languages,
        ) = outcome?;

        let filtered_result = post_process_transcription_text(
            result.text,
            &settings,
            apply_custom_words_enabled,
            &output_language,
            &supported_languages,
        );

        let translation_note = if translate_to_english {
            " (translated)"
        } else {
            ""
        };
        info!(
            "File transcription text path (lang={}) completed{}",
            selected_language, translation_note
        );

        Ok((filtered_result, meta))
    }

    pub fn transcribe_file_with_segments(
        &self,
        audio: Vec<f32>,
        language_override: Option<&str>,
        translate_override: Option<bool>,
        prompt_override: Option<String>,
        apply_custom_words_enabled: bool,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: &[String],
        detection_mode: crate::language_detection::LanguageDetectionMode,
        detection_window_secs: u32,
    ) -> Result<(
        String,
        Option<Vec<crate::subtitle::SubtitleSegment>>,
        FileTranscriptionExecutionMeta,
    )> {
        let outcome = self.run_file_transcription(
            audio,
            language_override,
            translate_override,
            prompt_override,
            apply_custom_words_enabled,
            chinese_script_override,
            spoken_languages,
            detection_mode,
            detection_window_secs,
        );
        // Also after a failed or cancelled file.
        self.maybe_unload_immediately("file transcription");
        let (
            result,
            meta,
            selected_language,
            settings,
            translate_to_english,
            output_language,
            supported_languages,
        ) = outcome?;

        let output_language = with_text_detected_language(
            output_language,
            &result.text,
            &supported_languages,
            &settings,
        );
        let TranscriptionResult {
            text: raw,
            segments,
        } = result;
        let segments = segments.map(|segs| {
            segs.into_iter()
                .map(|seg| {
                    let text = post_process_transcription_text(
                        seg.text,
                        &settings,
                        apply_custom_words_enabled,
                        &output_language,
                        &supported_languages,
                    );
                    crate::subtitle::SubtitleSegment {
                        start: seg.start,
                        end: seg.end,
                        text,
                    }
                })
                .collect::<Vec<_>>()
        });

        let filtered_result = post_process_transcription_text(
            raw,
            &settings,
            apply_custom_words_enabled,
            &output_language,
            &supported_languages,
        );

        let translation_note = if translate_to_english {
            " (translated)"
        } else {
            ""
        };
        info!(
            "File transcription with segments (lang={}) completed{}",
            selected_language, translation_note
        );

        Ok((filtered_result, segments, meta))
    }

    fn run_file_transcription(
        &self,
        audio: Vec<f32>,
        language_override: Option<&str>,
        translate_override: Option<bool>,
        prompt_override: Option<String>,
        apply_custom_words_enabled: bool,
        chinese_script_override: Option<ChineseScript>,
        spoken_languages: &[String],
        detection_mode: crate::language_detection::LanguageDetectionMode,
        detection_window_secs: u32,
    ) -> Result<(
        TranscriptionResult,
        FileTranscriptionExecutionMeta,
        String,
        AppSettings,
        bool,
        OutputLanguageEvidence,
        Vec<String>,
    )> {
        let _model_user = self.model_users.enter();
        self.begin_operation();
        self.touch_activity();

        if audio.is_empty() {
            return Ok((
                TranscriptionResult {
                    text: String::new(),
                    segments: None,
                },
                FileTranscriptionExecutionMeta::default(),
                String::new(),
                get_settings(&self.app_handle),
                false,
                OutputLanguageEvidence::Unknown,
                Vec::new(),
            ));
        }

        self.ensure_file_transcription_not_cancelled()?;

        {
            let mut is_loading = self.is_loading.lock().unwrap();
            while *is_loading {
                self.ensure_file_transcription_not_cancelled()?;
                let (next_guard, _) = self
                    .loading_condvar
                    .wait_timeout(is_loading, FILE_TRANSCRIPTION_MODEL_LOAD_POLL_INTERVAL)
                    .unwrap();
                is_loading = next_guard;
            }
            self.ensure_file_transcription_not_cancelled()?;

            let engine_guard = self.engine.lock().unwrap();
            if engine_guard.is_none() {
                return Err(anyhow::anyhow!("Model is not loaded for transcription."));
            }
        }

        let mut settings = get_settings(&self.app_handle);
        if let Some(script) = chinese_script_override { settings.chinese_script = script; }
        settings.spoken_languages = spoken_languages.to_vec();
        settings.language_detection = detection_mode;
        settings.language_detection_window_secs = detection_window_secs;
        let selected_language = language_override
            .map(|value| value.to_string())
            .unwrap_or_else(|| settings.selected_language.clone());
        let translate_to_english = translate_override.unwrap_or(settings.translate_to_english);
        let active_model = self
            .get_current_model()
            .unwrap_or_else(|| settings.selected_model.clone());
        let effective_language = self.language_for_audio(
            &active_model, &selected_language, &settings, &audio,
            || self.ensure_file_transcription_not_cancelled(),
        )?.intent().to_string();
        let recognition_language = if selected_language == "auto" && !settings.spoken_languages.is_empty() {
            &effective_language
        } else {
            &selected_language
        };
        let model_info = self.model_manager.get_model_info(&active_model);
        let (output_language, supported_languages) = local_output_language_context(
            model_info.as_ref(),
            recognition_language,
            &effective_language,
            translate_to_english,
        );
        let merge_separator = if translate_to_english {
            " "
        } else {
            merge_separator_for_language(&effective_language)
        };

        let (result, meta) = {
            let mut engine_guard = self.engine.lock().unwrap();
            let _in_engine = self.file_transcription_in_engine.raise();
            let engine = engine_guard.as_mut().ok_or_else(|| {
                anyhow::anyhow!("Model failed to load. Please check your model settings.")
            })?;

            self.ensure_file_transcription_not_cancelled()?;
            let chunking_for = |profile| {
                let max_chunk_secs =
                    effective_file_transcription_max_chunk_secs(&settings, profile);
                let use_chunking =
                    self.should_use_file_transcription_chunking(&settings, &audio, max_chunk_secs);
                (use_chunking, max_chunk_secs)
            };

            match engine {
                LoadedEngine::TranscribeCpp(session) => {
                    let initial_prompt = build_whisper_initial_prompt(
                        prompt_override
                            .filter(|prompt| !prompt.trim().is_empty())
                            .or_else(|| {
                                let current_model_id = self.current_model_id.lock().unwrap();
                                current_model_id
                                    .as_ref()
                                    .and_then(|id| settings.transcription_prompts.get(id))
                                    .filter(|prompt| !prompt.trim().is_empty())
                                    .cloned()
                            }),
                        &settings.custom_words,
                        apply_custom_words_enabled,
                    );
                    let is_whisper = session.model().arch() == "whisper";

                    if is_whisper {
                        let limits = WhisperChunkLimits::from_settings(&settings);
                        if should_chunk_whisper_file(&settings, audio.len(), limits) {
                            match self.transcribe_with_whisper_chunking(
                                &audio,
                                &settings,
                                merge_separator,
                                limits,
                                &|| self.ensure_file_transcription_not_cancelled(),
                                |samples, chunk_start_secs| {
                                    self.transcribe_cpp_chunk(
                                        session,
                                        samples,
                                        chunk_start_secs,
                                        &effective_language,
                                        translate_to_english,
                                        initial_prompt.clone(),
                                    )
                                },
                            ) {
                                Ok((chunked_result, chunk_count, chunking_trace)) => (
                                    chunked_result,
                                    FileTranscriptionExecutionMeta {
                                        used_vad_chunking: chunk_count > 1,
                                        chunk_count,
                                        chunking_trace,
                                    },
                                ),
                                Err(error) => {
                                    if self.is_file_transcription_cancel_requested() {
                                        return Err(error);
                                    }
                                    warn!(
                                        "Falling back to one-shot transcribe.cpp file transcription after chunking failed: {}",
                                        error
                                    );
                                    (
                                        self.run_cancelable_file_transcription(|| {
                                            transcribe_cpp_transcription_with_prompt(
                                                session,
                                                &audio,
                                                &effective_language,
                                                translate_to_english,
                                                initial_prompt.clone(),
                                            )
                                        })?,
                                        FileTranscriptionExecutionMeta::default(),
                                    )
                                }
                            }
                        } else {
                            (
                                self.run_cancelable_file_transcription(|| {
                                    transcribe_cpp_transcription_with_prompt(
                                        session,
                                        &audio,
                                        &effective_language,
                                        translate_to_english,
                                        initial_prompt,
                                    )
                                })?,
                                FileTranscriptionExecutionMeta::default(),
                            )
                        }
                    } else {
                        (
                            self.run_cancelable_file_transcription(|| {
                                transcribe_cpp_transcription_with_prompt(
                                    session,
                                    &audio,
                                    &effective_language,
                                    translate_to_english,
                                    initial_prompt,
                                )
                            })?,
                            FileTranscriptionExecutionMeta::default(),
                        )
                    }
                }
                LoadedEngine::Parakeet(parakeet_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    if use_chunking {
                        match self.transcribe_with_vad_chunking(
                            &audio,
                            &settings,
                            merge_separator,
                            max_chunk_secs,
                            &|| self.ensure_file_transcription_not_cancelled(),
                            |samples, chunk_start_secs| {
                                self.transcribe_parakeet_chunk(
                                    parakeet_engine,
                                    samples,
                                    chunk_start_secs,
                                )
                            },
                        ) {
                            Ok((chunked_result, chunk_count, chunking_trace)) => (
                                chunked_result,
                                FileTranscriptionExecutionMeta {
                                    used_vad_chunking: chunk_count > 1,
                                    chunk_count,
                                    chunking_trace,
                                },
                            ),
                            Err(error) => {
                                if self.is_file_transcription_cancel_requested() {
                                    return Err(error);
                                }
                                warn!(
                                    "Falling back to one-shot Parakeet file transcription after chunking failed: {}",
                                    error
                                );
                                let params = ParakeetParams {
                                    timestamp_granularity: Some(TimestampGranularity::Segment),
                                    ..Default::default()
                                };
                                (
                                    self.run_cancelable_file_transcription(|| {
                                        parakeet_engine.transcribe_with(&audio, &params).map_err(|e| {
                                            anyhow::anyhow!(
                                                "Parakeet transcription failed after chunking fallback: {}",
                                                e
                                            )
                                        })
                                    })?,
                                    FileTranscriptionExecutionMeta::default(),
                                )
                            }
                        }
                    } else {
                        let params = ParakeetParams {
                            timestamp_granularity: Some(TimestampGranularity::Segment),
                            ..Default::default()
                        };

                        (
                            self.run_cancelable_file_transcription(|| {
                                parakeet_engine
                                    .transcribe_with(&audio, &params)
                                    .map_err(|e| {
                                        anyhow::anyhow!("Parakeet transcription failed: {}", e)
                                    })
                            })?,
                            FileTranscriptionExecutionMeta::default(),
                        )
                    }
                }
                LoadedEngine::Moonshine(moonshine_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    let options = TranscribeOptions::default();
                    self.transcribe_speech_model_file(
                        moonshine_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "Moonshine",
                    )?
                }
                LoadedEngine::MoonshineStreaming(streaming_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    let options = TranscribeOptions::default();
                    self.transcribe_speech_model_file(
                        streaming_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "Moonshine streaming",
                    )?
                }
                LoadedEngine::SenseVoice(sense_voice_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    let language = match recognition_language.as_str() {
                        "zh" | "zh-Hans" | "zh-Hant" => Some("zh".to_string()),
                        "en" => Some("en".to_string()),
                        "ja" => Some("ja".to_string()),
                        "ko" => Some("ko".to_string()),
                        "yue" => Some("yue".to_string()),
                        _ => None,
                    };
                    let options = TranscribeOptions {
                        language,
                        ..Default::default()
                    };
                    self.transcribe_speech_model_file(
                        sense_voice_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "SenseVoice",
                    )?
                }
                LoadedEngine::GigaAM(gigaam_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    let options = TranscribeOptions::default();
                    self.transcribe_speech_model_file(
                        gigaam_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "GigaAM",
                    )?
                }
                LoadedEngine::Canary(canary_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Default);
                    let language = if recognition_language.as_str() == "auto" {
                        None
                    } else {
                        Some(recognition_language.to_string())
                    };
                    let options = TranscribeOptions {
                        language,
                        translate: translate_to_english,
                        ..Default::default()
                    };
                    self.transcribe_speech_model_file(
                        canary_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "Canary",
                    )?
                }
                LoadedEngine::Cohere(cohere_engine) => {
                    let (use_chunking, max_chunk_secs) =
                        chunking_for(FileTranscriptionChunkProfile::Cohere);
                    let language = if recognition_language.as_str() == "auto" {
                        None
                    } else if recognition_language.as_str() == "zh-Hans" || recognition_language.as_str() == "zh-Hant" {
                        Some("zh".to_string())
                    } else {
                        Some(recognition_language.to_string())
                    };
                    let options = TranscribeOptions {
                        language,
                        ..Default::default()
                    };
                    self.transcribe_speech_model_file(
                        cohere_engine,
                        &audio,
                        &settings,
                        merge_separator,
                        &options,
                        use_chunking,
                        max_chunk_secs,
                        "Cohere",
                    )?
                }
            }
        };

        self.ensure_file_transcription_not_cancelled()?;

        Ok((
            result,
            meta,
            effective_language,
            settings,
            translate_to_english,
            output_language,
            supported_languages,
        ))
    }

    fn should_use_file_transcription_chunking(
        &self,
        settings: &AppSettings,
        audio: &[f32],
        max_chunk_secs: f32,
    ) -> bool {
        if matches!(
            settings.file_transcription_chunking_mode,
            FileTranscriptionChunkingMode::Off
        ) {
            return false;
        }

        let duration_secs = audio.len() as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
        duration_secs > max_chunk_secs
    }

    fn resolve_chunking_vad_model_path(&self) -> Result<std::path::PathBuf> {
        self.app_handle
            .path()
            .resolve(
                "resources/models/silero_vad_v4.onnx",
                tauri::path::BaseDirectory::Resource,
            )
            .map_err(|e| ChunkingVadError(format!("Failed to resolve VAD path: {e}")).into())
    }

    fn transcribe_speech_model_file(
        &self,
        model: &mut dyn SpeechModel,
        audio: &[f32],
        settings: &AppSettings,
        merge_separator: &str,
        options: &TranscribeOptions,
        use_chunking: bool,
        max_chunk_secs: f32,
        engine_name: &str,
    ) -> Result<(TranscriptionResult, FileTranscriptionExecutionMeta)> {
        if use_chunking {
            match self.transcribe_with_vad_chunking(
                audio,
                settings,
                merge_separator,
                max_chunk_secs,
                &|| self.ensure_file_transcription_not_cancelled(),
                |samples, chunk_start_secs| {
                    self.transcribe_speech_model_chunk(model, samples, chunk_start_secs, options)
                },
            ) {
                Ok((chunked_result, chunk_count, chunking_trace)) => Ok((
                    chunked_result,
                    FileTranscriptionExecutionMeta {
                        used_vad_chunking: chunk_count > 1,
                        chunk_count,
                        chunking_trace,
                    },
                )),
                Err(error) => {
                    if self.is_file_transcription_cancel_requested() {
                        return Err(error);
                    }
                    warn!(
                        "Falling back to one-shot {} file transcription after chunking failed: {}",
                        engine_name, error
                    );
                    Ok((
                        self.run_cancelable_file_transcription(|| {
                            model.transcribe(audio, options).map_err(|e| {
                                anyhow::anyhow!(
                                    "{} transcription failed after chunking fallback: {}",
                                    engine_name,
                                    e
                                )
                            })
                        })?,
                        FileTranscriptionExecutionMeta::default(),
                    ))
                }
            }
        } else {
            Ok((
                self.run_cancelable_file_transcription(|| {
                    model
                        .transcribe(audio, options)
                        .map_err(|e| anyhow::anyhow!("{} transcription failed: {}", engine_name, e))
                })?,
                FileTranscriptionExecutionMeta::default(),
            ))
        }
    }

    fn transcribe_with_vad_chunking<F>(
        &self,
        audio: &[f32],
        settings: &AppSettings,
        merge_separator: &str,
        max_chunk_secs: f32,
        check_cancelled: &dyn Fn() -> Result<()>,
        recognize: F,
    ) -> Result<ChunkedTranscription>
    where
        F: FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    {
        check_cancelled()?;
        let vad_model_path = self.resolve_chunking_vad_model_path()?;
        let silero = ChunkingSileroVad::new(&vad_model_path, settings.vad_threshold)
            .map_err(|e| ChunkingVadError(format!("Failed to create chunking VAD: {e}")))?;
        let mut vad = ChunkingSmoothedVad::new(
            Box::new(silero),
            FILE_TRANSCRIPTION_VAD_PREFILL_FRAMES,
            FILE_TRANSCRIPTION_VAD_HANGOVER_FRAMES,
            FILE_TRANSCRIPTION_VAD_ONSET_FRAMES,
        );
        Self::transcribe_vad_chunks(
            audio,
            &mut vad,
            merge_separator,
            max_chunk_secs,
            check_cancelled,
            recognize,
        )
    }

    fn transcribe_vad_chunks(
        audio: &[f32],
        vad: &mut dyn Vad,
        merge_separator: &str,
        max_chunk_secs: f32,
        check_cancelled: &dyn Fn() -> Result<()>,
        mut recognize: impl FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    ) -> Result<ChunkedTranscription> {
        let mut transcribe_chunk = |samples, start_secs| {
            check_cancelled()?;
            let result = recognize(samples, start_secs)?;
            check_cancelled()?;
            Ok(result)
        };
        let frame_size = vad.frame_size();
        let search_secs = FILE_TRANSCRIPTION_SMART_SPLIT_SEARCH_SECS.min(max_chunk_secs / 2.0);

        let mut chunk_buffer = Vec::new();
        let mut pending = Vec::new();
        let mut elapsed_samples = 0usize;
        let earliest_prefill_sample = 0;
        let mut chunk_start_sample: Option<usize> = None;
        let mut chunk_results = Vec::new();
        let mut chunk_count = 0usize;
        let mut chunking_trace = Vec::new();

        for frame in audio.chunks(frame_size) {
            check_cancelled()?;
            if frame.len() < frame_size {
                pending.extend_from_slice(frame);
                continue;
            }

            let frame_start_sample = elapsed_samples;
            let is_speech = vad
                .is_speech(frame)
                .map_err(|e| ChunkingVadError(format!("Chunking VAD failed: {e}")))?;
            elapsed_samples += frame_size;

            if is_speech {
                if chunk_start_sample.is_none() {
                    chunk_start_sample = Some(append_vad_prefill(
                        &mut chunk_buffer,
                        vad,
                        frame_start_sample,
                        earliest_prefill_sample,
                    ));
                }

                chunk_buffer.extend_from_slice(frame);
            } else if chunk_start_sample.is_some() {
                chunk_buffer.extend_from_slice(frame);

                let chunk_secs = chunk_buffer.len() as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
                if chunk_secs >= FILE_TRANSCRIPTION_MIN_CHUNK_SECS {
                    let result = Self::flush_transcription_chunk(
                        &mut chunk_buffer,
                        &mut chunk_start_sample,
                        elapsed_samples,
                        "silence_boundary",
                        &mut chunking_trace,
                        &mut transcribe_chunk,
                    )?;
                    if !result.text.trim().is_empty() {
                        chunk_results.push(result);
                        chunk_count += 1;
                    }
                }
            } else {
                continue;
            }
            let chunk_secs = chunk_buffer.len() as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
            if chunk_secs >= max_chunk_secs {
                let result = Self::flush_or_split_transcription_chunk(
                    &mut chunk_buffer,
                    &mut chunk_start_sample,
                    elapsed_samples,
                    frame_size,
                    search_secs,
                    &mut chunking_trace,
                    &mut transcribe_chunk,
                )?;
                if !result.text.trim().is_empty() {
                    chunk_results.push(result);
                    chunk_count += 1;
                }
            }
        }

        check_cancelled()?;
        if !pending.is_empty() {
            let frame_start_sample = elapsed_samples;
            let pending_len = pending.len();
            let mut padded_frame = pending.clone();
            padded_frame.resize(frame_size, 0.0);
            let is_speech = vad.is_speech(&padded_frame).map_err(|e| {
                ChunkingVadError(format!("Chunking VAD failed at end of audio: {e}"))
            })?;
            elapsed_samples += pending_len;

            if is_speech && chunk_start_sample.is_none() {
                chunk_start_sample = Some(append_vad_prefill(
                    &mut chunk_buffer,
                    vad,
                    frame_start_sample,
                    earliest_prefill_sample,
                ));
            }
            if chunk_start_sample.is_some() {
                // Feed a full frame to VAD, but preserve only real input in
                // the transcription chunk; zero padding is classifier-only.
                chunk_buffer.extend_from_slice(&pending);
            }
        }

        if !chunk_buffer.is_empty() {
            let result = Self::flush_transcription_chunk(
                &mut chunk_buffer,
                &mut chunk_start_sample,
                elapsed_samples,
                "end_of_file",
                &mut chunking_trace,
                &mut transcribe_chunk,
            )?;
            if !result.text.trim().is_empty() {
                chunk_results.push(result);
                chunk_count += 1;
            }
        }

        if chunk_results.is_empty() {
            warn!(
                "VAD chunking produced no speech regions for {:.2}s of audio; falling back to bounded fixed-size chunks",
                audio.len() as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE
            );
            let (fallback_results, fallback_chunk_count) = Self::transcribe_with_fixed_chunks(
                audio,
                max_chunk_secs,
                &mut chunking_trace,
                &mut transcribe_chunk,
            )?;
            if fallback_results.is_empty() {
                return Ok((
                    TranscriptionResult {
                        text: String::new(),
                        segments: None,
                    },
                    fallback_chunk_count,
                    chunking_trace,
                ));
            }
            return Ok((
                merge_transcription_results(fallback_results, merge_separator),
                fallback_chunk_count,
                chunking_trace,
            ));
        }

        check_cancelled()?;
        Ok((
            merge_transcription_results(chunk_results, merge_separator),
            chunk_count,
            chunking_trace,
        ))
    }

    fn transcribe_with_whisper_chunking<F>(
        &self,
        audio: &[f32],
        settings: &AppSettings,
        merge_separator: &str,
        limits: WhisperChunkLimits,
        check_cancelled: &dyn Fn() -> Result<()>,
        recognize: F,
    ) -> Result<ChunkedTranscription>
    where
        F: FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    {
        check_cancelled()?;
        let vad_model_path = self.resolve_chunking_vad_model_path()?;
        let silero = ChunkingSileroVad::new(&vad_model_path, settings.vad_threshold)
            .map_err(|e| ChunkingVadError(format!("Failed to create chunking VAD: {e}")))?;
        // No prefill: the planner only needs per-frame pause detection.
        let mut vad = ChunkingSmoothedVad::new(
            Box::new(silero),
            0,
            WHISPER_CHUNK_VAD_HANGOVER_FRAMES,
            FILE_TRANSCRIPTION_VAD_ONSET_FRAMES,
        );
        Self::transcribe_whisper_chunks(
            audio,
            &mut vad,
            merge_separator,
            limits,
            check_cancelled,
            recognize,
        )
    }

    /// Whisper chunking shared by dictation and file transcription: chunks are
    /// planned up front by `plan_whisper_chunks`; chunks below -48 dBFS are
    /// not recognized.
    fn transcribe_whisper_chunks(
        audio: &[f32],
        vad: &mut dyn Vad,
        merge_separator: &str,
        limits: WhisperChunkLimits,
        check_cancelled: &dyn Fn() -> Result<()>,
        mut recognize: impl FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    ) -> Result<ChunkedTranscription> {
        let frame_size = vad.frame_size();
        let mut speech = Vec::with_capacity(audio.len() / frame_size);
        for frame in audio.chunks_exact(frame_size) {
            check_cancelled()?;
            speech.push(
                vad.is_speech(frame)
                    .map_err(|e| ChunkingVadError(format!("Chunking VAD failed: {e}")))?,
            );
        }

        let mut results = Vec::new();
        let mut trace = Vec::new();
        for chunk in plan_whisper_chunks(audio, &speech, frame_size, limits) {
            check_cancelled()?;
            let samples = &audio[chunk.start..chunk.end];
            let start_secs = chunk.start as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
            let peak = samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
            if peak < WHISPER_CHUNK_SILENCE_PEAK {
                push_chunk_trace(&mut trace, start_secs, samples.len(), "silent_skipped");
                continue;
            }
            push_chunk_trace(&mut trace, start_secs, samples.len(), chunk.reason);
            let result = recognize(samples.to_vec(), start_secs)?;
            check_cancelled()?;
            if !result.text.trim().is_empty() {
                results.push(result);
            }
        }

        let chunk_count = results.len();
        Ok((
            merge_transcription_results(results, merge_separator),
            chunk_count,
            trace,
        ))
    }

    fn transcribe_with_fixed_chunks<F>(
        audio: &[f32],
        max_chunk_secs: f32,
        trace: &mut Vec<FileTranscriptionChunkTraceEntry>,
        transcribe_chunk: &mut F,
    ) -> Result<(Vec<TranscriptionResult>, usize)>
    where
        F: FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    {
        let mut results = Vec::new();
        let mut chunk_count = 0usize;

        for (start, end) in chunk_sample_ranges(audio.len(), max_chunk_secs) {
            let chunk_start_secs = start as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE;
            push_chunk_trace(
                trace,
                chunk_start_secs,
                end.saturating_sub(start),
                "fixed_fallback",
            );
            let result = transcribe_chunk(audio[start..end].to_vec(), chunk_start_secs)?;
            if !result.text.trim().is_empty() {
                results.push(result);
                chunk_count += 1;
            }
        }

        Ok((results, chunk_count))
    }

    fn flush_or_split_transcription_chunk<F>(
        speech_buffer: &mut Vec<f32>,
        speech_start_sample: &mut Option<usize>,
        elapsed_samples: usize,
        frame_size: usize,
        search_secs: f32,
        trace: &mut Vec<FileTranscriptionChunkTraceEntry>,
        transcribe_chunk: &mut F,
    ) -> Result<TranscriptionResult>
    where
        F: FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    {
        if search_secs <= 0.0 || speech_buffer.len() <= frame_size {
            return Self::flush_transcription_chunk(
                speech_buffer,
                speech_start_sample,
                elapsed_samples,
                "hard_limit",
                trace,
                transcribe_chunk,
            );
        }

        let search_samples = (search_secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;
        let buffer_len = speech_buffer.len();
        let search_start = (buffer_len.saturating_sub(search_samples) / frame_size) * frame_size;

        let mut min_rms = f32::MAX;
        let mut best_offset = buffer_len;
        let mut offset = search_start;
        while offset + frame_size <= buffer_len {
            let frame = &speech_buffer[offset..offset + frame_size];
            let rms = rms_energy(frame);
            if rms < min_rms {
                min_rms = rms;
                best_offset = offset + frame_size;
            }
            offset += frame_size;
        }

        let chunk: Vec<f32> = speech_buffer.drain(..best_offset).collect();
        let chunk_start_secs = speech_start_sample
            .unwrap_or_else(|| elapsed_samples.saturating_sub(speech_buffer.len() + chunk.len()))
            as f32
            / FILE_TRANSCRIPTION_SAMPLE_RATE;

        if speech_buffer.is_empty() {
            *speech_start_sample = None;
        } else {
            *speech_start_sample = speech_start_sample.map(|start| start + best_offset);
        }

        push_chunk_trace(
            trace,
            chunk_start_secs,
            chunk.len(),
            "quiet_point_near_limit",
        );
        transcribe_chunk(chunk, chunk_start_secs)
    }

    fn flush_transcription_chunk<F>(
        speech_buffer: &mut Vec<f32>,
        speech_start_sample: &mut Option<usize>,
        elapsed_samples: usize,
        reason: &str,
        trace: &mut Vec<FileTranscriptionChunkTraceEntry>,
        transcribe_chunk: &mut F,
    ) -> Result<TranscriptionResult>
    where
        F: FnMut(Vec<f32>, f32) -> Result<TranscriptionResult>,
    {
        let samples = std::mem::take(speech_buffer);
        let chunk_start_secs = speech_start_sample
            .unwrap_or_else(|| elapsed_samples.saturating_sub(samples.len()))
            as f32
            / FILE_TRANSCRIPTION_SAMPLE_RATE;
        *speech_start_sample = None;
        push_chunk_trace(trace, chunk_start_secs, samples.len(), reason);
        transcribe_chunk(samples, chunk_start_secs)
    }

    fn transcribe_speech_model_chunk(
        &self,
        model: &mut dyn SpeechModel,
        samples: Vec<f32>,
        chunk_start_secs: f32,
        options: &TranscribeOptions,
    ) -> Result<TranscriptionResult> {
        let padding_ms = (FILE_TRANSCRIPTION_CHUNK_PADDING_SECS * 1000.0) as u32;
        let padding_samples =
            (FILE_TRANSCRIPTION_CHUNK_PADDING_SECS * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;
        let min_total_samples =
            (FILE_TRANSCRIPTION_MIN_CHUNK_SECS * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;
        let min_content_samples = min_total_samples.saturating_sub(padding_samples * 2);

        let mut content = samples;
        if content.len() < min_content_samples {
            content.resize(min_content_samples, 0.0);
        }

        let mut chunk_options = options.clone();
        chunk_options.leading_silence_ms = Some(padding_ms);
        chunk_options.trailing_silence_ms = Some(padding_ms);

        let mut result = self.run_cancelable_file_transcription(|| {
            model
                .transcribe(&content, &chunk_options)
                .map_err(|e| anyhow::anyhow!("Chunk transcription failed: {}", e))
        })?;
        if chunk_start_secs > 0.0 {
            result.offset_timestamps(chunk_start_secs);
        }
        Ok(result)
    }

    fn transcribe_cpp_chunk(
        &self,
        session: &mut Session,
        samples: Vec<f32>,
        chunk_start_secs: f32,
        effective_language: &str,
        translate_to_english: bool,
        initial_prompt: Option<String>,
    ) -> Result<TranscriptionResult> {
        let padded = padded_chunk_audio(&samples);

        let mut result = self.run_cancelable_file_transcription(|| {
            transcribe_cpp_transcription_with_prompt(
                session,
                &padded,
                effective_language,
                translate_to_english,
                initial_prompt,
            )
        })?;
        result
            .offset_timestamps((chunk_start_secs - FILE_TRANSCRIPTION_CHUNK_PADDING_SECS).max(0.0));
        Ok(result)
    }

    fn transcribe_parakeet_chunk(
        &self,
        parakeet_engine: &mut ParakeetModel,
        samples: Vec<f32>,
        chunk_start_secs: f32,
    ) -> Result<TranscriptionResult> {
        let padded = padded_chunk_audio(&samples);

        let params = ParakeetParams {
            timestamp_granularity: Some(TimestampGranularity::Segment),
            ..Default::default()
        };

        let mut result = self.run_cancelable_file_transcription(|| {
            parakeet_engine
                .transcribe_with(&padded, &params)
                .map_err(|e| anyhow::anyhow!("Parakeet chunk transcription failed: {}", e))
        })?;
        result
            .offset_timestamps((chunk_start_secs - FILE_TRANSCRIPTION_CHUNK_PADDING_SECS).max(0.0));
        Ok(result)
    }
}

#[derive(Serialize, Clone, Debug, Type)]
pub struct AvailableAccelerators {
    pub whisper: Vec<String>,
    pub ort: Vec<String>,
    pub gpu_devices: Vec<GpuDeviceOption>,
}

#[derive(Serialize, Clone, Debug, Type)]
pub struct GpuDeviceOption {
    pub id: String,
    pub legacy_id: Option<String>,
    pub device_uuid: Option<String>,
    pub pci_id: Option<String>,
    pub name: String,
    pub total_vram_mb: usize,
}

impl From<DeviceInfo> for GpuDeviceOption {
    fn from(device: DeviceInfo) -> Self {
        Self {
            legacy_id: device.legacy_key(),
            id: device.key,
            device_uuid: device.device_uuid,
            pci_id: device.device_id,
            name: if device.description.is_empty() { device.name } else { device.description },
            total_vram_mb: (device.memory_total / (1024 * 1024)) as usize,
        }
    }
}

fn transcribe_gpu_disabled_for_host() -> bool {
    crate::utils::is_windows_x64_emulated_on_arm64()
}

fn effective_whisper_accelerator(
    setting: WhisperAcceleratorSetting,
    gpu_disabled: bool,
) -> WhisperAcceleratorSetting {
    if gpu_disabled {
        WhisperAcceleratorSetting::Cpu
    } else {
        setting
    }
}

fn is_transcribe_cpp_gpu_device(device: &DeviceInfo) -> bool {
    matches!(
        device.device_type,
        transcribe_cpp::DeviceType::Gpu | transcribe_cpp::DeviceType::Igpu
    )
}

fn transcribe_cpp_device_allowed(
    device_type: transcribe_cpp::DeviceType,
    kind: &str,
    gpu_disabled: bool,
) -> bool {
    !gpu_disabled
        || kind == "cpu"
        || matches!(device_type, transcribe_cpp::DeviceType::Accel)
}

fn transcribe_compute_devices() -> Vec<DeviceInfo> {
    let devices = native_engine_supervisor().devices().unwrap_or_default();
    let gpu_disabled = transcribe_gpu_disabled_for_host();
    if !gpu_disabled {
        return devices;
    }

    devices
        .into_iter()
        .filter(|device| {
            transcribe_cpp_device_allowed(device.device_type, &device.kind, gpu_disabled)
        })
        .collect()
}

fn available_whisper_accelerators(gpu_disabled: bool) -> Vec<String> {
    if gpu_disabled {
        vec!["cpu".to_string()]
    } else {
        vec!["auto".to_string(), "cpu".to_string(), "gpu".to_string()]
    }
}

fn cached_gpu_devices() -> Vec<GpuDeviceOption> {
    // The supervisor caches enumeration and refreshes it after a worker load;
    // keep recovery results visible instead of freezing a failed first probe.
    transcribe_compute_devices()
        .into_iter()
        .filter(is_transcribe_cpp_gpu_device)
        .map(GpuDeviceOption::from)
        .collect()
}

fn select_transcribe_cpp_backend(setting: WhisperAcceleratorSetting) -> Backend {
    select_transcribe_cpp_backend_for_host(setting, transcribe_gpu_disabled_for_host())
}

fn select_transcribe_cpp_backend_for_host(
    setting: WhisperAcceleratorSetting,
    gpu_disabled: bool,
) -> Backend {
    match effective_whisper_accelerator(setting, gpu_disabled) {
        WhisperAcceleratorSetting::Cpu => Backend::Cpu,
        WhisperAcceleratorSetting::Auto | WhisperAcceleratorSetting::Gpu => Backend::Auto,
    }
}

fn transcribe_device_label(device: &DeviceInfo) -> String {
    if device.description.is_empty() {
        device.name.clone()
    } else {
        device.description.clone()
    }
}

pub fn describe_compute_devices() -> Vec<String> {
    let cpp_devices = transcribe_compute_devices();
    if !cpp_devices.is_empty() {
        return cpp_devices
            .into_iter()
            .map(|device| {
                let index = device
                    .index
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".to_string());
                let name = transcribe_device_label(&device);
                format!(
                    "index={} kind={} name={} vram={}MB",
                    index,
                    device.kind,
                    name,
                    device.memory_total / (1024 * 1024)
                )
            })
            .collect();
    }

    vec!["index=0 kind=cpu name=CPU".to_string()]
}

pub fn describe_effective_whisper_device(device_index: Option<usize>) -> String {
    match device_index {
        Some(index) => match transcribe_compute_devices()
            .into_iter()
            .find(|device| device.index == Some(index))
        {
            Some(device) => format!(
                "{}:{}:{}",
                device.kind,
                index,
                transcribe_device_label(&device)
            ),
            None => format!("transcribe.cpp:index:{}:unknown", index),
        },
        None => "transcribe.cpp:settings".to_string(),
    }
}

struct StreamPerf {
    feed_count: u64,
    emit_count: u64,
    streamed_samples: u64,
    stream_compute_elapsed: Duration,
    last_log: Instant,
    latest_revision: i32,
    latest_input_received_ms: i64,
    latest_audio_committed_ms: i64,
    latest_buffered_ms: i64,
}

impl StreamPerf {
    fn new() -> Self {
        Self {
            feed_count: 0,
            emit_count: 0,
            streamed_samples: 0,
            stream_compute_elapsed: Duration::ZERO,
            last_log: Instant::now(),
            latest_revision: 0,
            latest_input_received_ms: 0,
            latest_audio_committed_ms: 0,
            latest_buffered_ms: 0,
        }
    }

    fn record_feed(&mut self, samples: usize) {
        self.feed_count += 1;
        self.streamed_samples += samples as u64;
    }

    fn record_compute(&mut self, elapsed: Duration) {
        self.stream_compute_elapsed += elapsed;
    }

    fn record_update(
        &mut self,
        revision: i32,
        input_received_ms: i64,
        audio_committed_ms: i64,
        buffered_ms: i64,
    ) {
        self.latest_revision = revision;
        self.latest_input_received_ms = input_received_ms;
        self.latest_audio_committed_ms = audio_committed_ms;
        self.latest_buffered_ms = buffered_ms;
    }

    fn record_emit(&mut self) {
        self.emit_count += 1;
    }

    fn maybe_log(&mut self) {
        if self.last_log.elapsed() < STREAM_PERF_LOG_INTERVAL {
            return;
        }

        let audio_secs = self.audio_secs();
        let compute_secs = self.compute_secs();
        debug!(
            "Native stream perf: {:.2}s audio, {:.2}s compute ({:.2}x), \
             input_received={:.2}s, committed_audio={:.2}s, buffered={}ms, revision={}, \
             {} frames fed, {} updates emitted",
            audio_secs,
            compute_secs,
            stream_real_time_factor(audio_secs, compute_secs),
            self.latest_input_received_ms as f64 / 1000.0,
            self.latest_audio_committed_ms as f64 / 1000.0,
            self.latest_buffered_ms,
            self.latest_revision,
            self.feed_count,
            self.emit_count,
        );
        self.last_log = Instant::now();
    }

    fn log_finalized(&self, chars: usize) {
        let audio_secs = self.audio_secs();
        let compute_secs = self.compute_secs();
        info!(
            "Native stream finalized: {:.2}s audio, {:.2}s compute ({:.2}x), \
             input_received={:.2}s, committed_audio={:.2}s, buffered={}ms, revision={}, \
             {} frames fed, {} updates emitted, {} chars",
            audio_secs,
            compute_secs,
            stream_real_time_factor(audio_secs, compute_secs),
            self.latest_input_received_ms as f64 / 1000.0,
            self.latest_audio_committed_ms as f64 / 1000.0,
            self.latest_buffered_ms,
            self.latest_revision,
            self.feed_count,
            self.emit_count,
            chars
        );
    }

    fn audio_secs(&self) -> f64 {
        self.streamed_samples as f64 / 16_000.0
    }

    fn compute_secs(&self) -> f64 {
        self.stream_compute_elapsed.as_secs_f64()
    }
}

fn stream_real_time_factor(audio_secs: f64, compute_secs: f64) -> f64 {
    if compute_secs > 0.0 {
        audio_secs / compute_secs
    } else {
        0.0
    }
}

fn post_process_stream_text(
    raw: String,
    settings: &AppSettings,
    output_language: &OutputLanguageEvidence,
    supported_languages: &[String],
) -> String {
    post_process_transcription_text(
        raw,
        settings,
        settings.custom_words_enabled,
        output_language,
        supported_languages,
    )
}

fn post_process_transcription_text(
    raw: String,
    settings: &AppSettings,
    apply_custom_words_enabled: bool,
    output_language: &OutputLanguageEvidence,
    supported_languages: &[String],
) -> String {
    fail_open_text_transform(raw, |raw| {
        let raw = crate::chinese_script::convert_with_evidence(
            &raw, settings, output_language, supported_languages,
        );
        let corrected = if apply_custom_words_enabled && !settings.custom_words.is_empty() {
            apply_custom_words(
                &raw,
                &settings.custom_words,
                settings.word_correction_threshold,
                settings.custom_words_ngram_enabled,
            )
        } else {
            raw
        };

        let text = clean_transcription_output(
            &corrected,
            output_language,
            supported_languages,
            &settings.custom_filler_words,
            settings.filler_word_filter_enabled,
        );
        if text.chars().any(char::is_alphanumeric) { text } else { String::new() }
    })
}

/// Optional text cleanup must never discard a successful model result. The
/// transform is pure and owns its input, so recovering the untouched text is
/// safe even if a bug in custom-word or filler filtering unwinds.
fn fail_open_text_transform<F>(raw: String, transform: F) -> String
where
    F: FnOnce(String) -> String,
{
    let fallback = raw.clone();
    match catch_unwind(AssertUnwindSafe(|| transform(raw))) {
        Ok(processed) => processed,
        Err(payload) => {
            error!(
                "Optional transcription text post-processing panicked: {}; using the raw transcription",
                panic_payload_message(payload.as_ref())
            );
            fallback
        }
    }
}

fn drain_until_finalize(rx: mpsc::Receiver<StreamCmd>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            StreamCmd::Feed(_) => {}
            StreamCmd::Finalize(reply) => {
                let _ = reply.send(None);
                break;
            }
            StreamCmd::Cancel => break,
        }
    }
}

fn ensure_transcribe_backend_initialized() -> Result<()> {
    let _ = native_engine_supervisor();
    Ok(())
}

pub fn init_transcribe_backend() {
    let _ = native_engine_supervisor();
}

/// Device enumeration opens the GPU, so GUI startup reports from its prewarm thread.
pub fn report_compute_devices() {
    let devices = transcribe_compute_devices();
    info!(
        "transcribe.cpp initialized with {} compute device(s): [{}]",
        devices.len(),
        devices
            .iter()
            .map(|device| format!("{} ({})", device.name, device.kind))
            .collect::<Vec<_>>()
            .join(", ")
    );
}

pub fn prewarm_local_transcription_backends() {
    init_transcribe_backend();
    report_compute_devices();
    let _ = get_available_accelerators();
}

pub fn apply_accelerator_settings(app: &tauri::AppHandle) {
    use transcribe_rs::accel;

    let settings = get_settings(app);

    let effective_transcribe = effective_whisper_accelerator(
        settings.whisper_accelerator,
        transcribe_gpu_disabled_for_host(),
    );
    info!(
        "transcribe.cpp accelerator preference set to: {:?}, gpu_device: {:?} (applied on model load)",
        effective_transcribe,
        settings.whisper_gpu_device
    );

    let ort_pref = match settings.ort_accelerator {
        OrtAcceleratorSetting::Auto => accel::OrtAccelerator::Auto,
        OrtAcceleratorSetting::Cpu => accel::OrtAccelerator::CpuOnly,
        OrtAcceleratorSetting::Cuda => accel::OrtAccelerator::Cuda,
        OrtAcceleratorSetting::DirectMl => accel::OrtAccelerator::DirectMl,
        OrtAcceleratorSetting::Rocm => accel::OrtAccelerator::Rocm,
    };
    accel::set_ort_accelerator(ort_pref);
    info!("ORT accelerator set to: {}", ort_pref);
}

pub fn get_available_accelerators() -> AvailableAccelerators {
    use transcribe_rs::accel::OrtAccelerator;

    let ort_options = OrtAccelerator::available()
        .into_iter()
        .map(|accelerator| accelerator.to_string())
        .collect();

    AvailableAccelerators {
        whisper: available_whisper_accelerators(transcribe_gpu_disabled_for_host()),
        ort: ort_options,
        gpu_devices: cached_gpu_devices(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use transcribe_rs::TranscriptionSegment;

    fn languages(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|code| (*code).to_string()).collect()
    }

    #[test]
    fn a_new_stream_starts_while_a_cancelled_one_still_holds_the_engine() {
        let workers = super::StreamWorkers::new();
        let old = workers.claim().unwrap();
        assert!(old.wait_for_engine());
        assert!(workers.claim().is_none(), "a running stream is not replaced");

        workers.cancel_active();
        assert!(old.is_cancelled());
        let new = workers.claim().unwrap();
        assert!(!new.is_cancelled() && new.is_active() && !old.is_active());

        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            tx.send(new.wait_for_engine()).unwrap();
            new
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(50)).is_err());
        workers.streaming.store(true, std::sync::atomic::Ordering::Release);
        drop(old);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
        assert!(workers.is_running());
        assert!(workers.streaming.load(std::sync::atomic::Ordering::Acquire));
        drop(waiting.join().unwrap());
        assert!(!workers.is_running());
        assert!(!workers.streaming.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn a_stream_cancelled_while_waiting_for_the_engine_gives_up() {
        let workers = super::StreamWorkers::new();
        let old = workers.claim().unwrap();
        assert!(old.wait_for_engine());
        workers.cancel_active();
        let new = workers.claim().unwrap();
        workers.cancel_active();
        assert!(!new.wait_for_engine());
    }

    #[test]
    fn model_stays_loaded_while_a_transcription_waits_behind_another() {
        let users = ModelUsers::default();
        assert!(!users.any());
        let file = users.enter();
        let waiting_dictation = users.clone().enter();
        drop(file);
        assert!(users.any());
        drop(waiting_dictation);
        assert!(!users.any());
    }

    #[test]
    fn explicit_output_language_uses_the_applied_hint() {
        assert_eq!(
            resolve_output_language_evidence("pt-BR", Some("pt"), &languages(&["en", "pt"]), false,),
            OutputLanguageEvidence::UserSelected("pt".to_string())
        );
    }

    #[test]
    fn norwegian_alias_is_recorded_as_user_selected_evidence() {
        assert_eq!(
            resolve_output_language_evidence("no", Some("nb"), &languages(&["nb"]), false),
            OutputLanguageEvidence::UserSelected("nb".to_string())
        );
    }

    #[test]
    fn unapplied_language_is_not_output_evidence() {
        assert_eq!(
            resolve_output_language_evidence("en", None, &languages(&["en", "de", "pt"]), false,),
            OutputLanguageEvidence::Unknown
        );
    }

    #[test]
    fn single_language_model_is_constrained() {
        assert_eq!(
            resolve_output_language_evidence("auto", None, &languages(&["en"]), false),
            OutputLanguageEvidence::ModelConstrained("en".to_string())
        );
    }

    #[test]
    fn translated_output_is_english() {
        assert_eq!(
            resolve_output_language_evidence("pt", Some("pt"), &languages(&["en", "pt"]), true,),
            OutputLanguageEvidence::TranslatedToEnglish
        );
    }

    #[test]
    fn gpu_device_options_expose_worker_keys_and_raw_hardware_ids() {
        let uuid = "11111111-2222-3333-4444-555555555555";
        let mut device = DeviceInfo {
            name: "Vulkan1".to_string(),
            description: "AMD Radeon Graphics".to_string(),
            kind: "vulkan".to_string(),
            device_type: transcribe_cpp::DeviceType::Igpu,
            device_id: None,
            device_uuid: Some(uuid.to_string()),
            memory_total: 0,
            index: Some(3),
            key: format!(r#"["vulkan","uuid","{uuid}"]"#),
        };
        let option = GpuDeviceOption::from(device.clone());
        assert_eq!(option.name, "AMD Radeon Graphics");
        assert_eq!(option.id, device.key);
        assert_eq!(option.device_uuid.as_deref(), Some(uuid));
        assert_eq!(option.pci_id, None);
        let old_key = r#"["vulkan","name","Vulkan1"]"#;
        assert_eq!(option.legacy_id.as_deref(), Some(old_key));
        assert!(device.matches_persisted_key(old_key));

        device.device_id = Some("0000:01:00.0".to_string());
        device.key = r#"["vulkan","id","0000:01:00.0"]"#.to_string();
        assert!(!device.matches_persisted_key(old_key));
        let pci = GpuDeviceOption::from(device);
        assert_eq!(pci.id, r#"["vulkan","id","0000:01:00.0"]"#);
        assert_eq!(pci.legacy_id, None);
        assert_eq!(pci.device_uuid.as_deref(), Some(uuid));
        assert_eq!(pci.pci_id.as_deref(), Some("0000:01:00.0"));
    }

    #[test]
    fn normal_hosts_preserve_every_whisper_accelerator_setting() {
        for setting in [
            WhisperAcceleratorSetting::Auto,
            WhisperAcceleratorSetting::Cpu,
            WhisperAcceleratorSetting::Gpu,
        ] {
            assert_eq!(effective_whisper_accelerator(setting, false), setting);
        }
        assert_eq!(
            available_whisper_accelerators(false),
            ["auto", "cpu", "gpu"]
        );
        assert_eq!(
            select_transcribe_cpp_backend_for_host(WhisperAcceleratorSetting::Auto, false),
            Backend::Auto
        );
        assert_eq!(
            select_transcribe_cpp_backend_for_host(WhisperAcceleratorSetting::Cpu, false),
            Backend::Cpu
        );
        assert_eq!(
            select_transcribe_cpp_backend_for_host(WhisperAcceleratorSetting::Gpu, false),
            Backend::Auto
        );
        for (device_type, kind) in [
            (transcribe_cpp::DeviceType::Unknown, "cpu"),
            (transcribe_cpp::DeviceType::Accel, "accel"),
            (transcribe_cpp::DeviceType::Gpu, "metal"),
            (transcribe_cpp::DeviceType::Gpu, "cuda"),
            (transcribe_cpp::DeviceType::Gpu, "vulkan"),
            (transcribe_cpp::DeviceType::Igpu, "gpu"),
        ] {
            assert!(transcribe_cpp_device_allowed(device_type, kind, false));
        }
    }

    #[test]
    fn emulated_x64_on_arm64_forces_ggml_acceleration_to_cpu() {
        for setting in [
            WhisperAcceleratorSetting::Auto,
            WhisperAcceleratorSetting::Cpu,
            WhisperAcceleratorSetting::Gpu,
        ] {
            assert_eq!(
                effective_whisper_accelerator(setting, true),
                WhisperAcceleratorSetting::Cpu
            );
        }
        assert_eq!(available_whisper_accelerators(true), ["cpu"]);
        for setting in [
            WhisperAcceleratorSetting::Auto,
            WhisperAcceleratorSetting::Cpu,
            WhisperAcceleratorSetting::Gpu,
        ] {
            assert_eq!(
                select_transcribe_cpp_backend_for_host(setting, true),
                Backend::Cpu
            );
        }
        assert!(transcribe_cpp_device_allowed(
            transcribe_cpp::DeviceType::Unknown,
            "cpu",
            true
        ));
        assert!(transcribe_cpp_device_allowed(
            transcribe_cpp::DeviceType::Accel,
            "accel",
            true
        ));
        for (device_type, kind) in [
            (transcribe_cpp::DeviceType::Gpu, "metal"),
            (transcribe_cpp::DeviceType::Gpu, "cuda"),
            (transcribe_cpp::DeviceType::Gpu, "vulkan"),
            (transcribe_cpp::DeviceType::Igpu, "gpu"),
            (transcribe_cpp::DeviceType::Unknown, "unknown"),
        ] {
            assert!(!transcribe_cpp_device_allowed(device_type, kind, true));
        }
    }

    #[test]
    fn optional_text_transform_falls_back_to_raw_text_after_panic() {
        let raw = "原始轉錄。".to_string();
        let result = fail_open_text_transform(raw.clone(), |_| {
            panic!("simulated optional cleanup failure")
        });

        assert_eq!(result, raw);
    }

    #[test]
    fn transcribe_cpp_run_plan_maps_chinese_variants() {
        let plan = transcribe_cpp_run_plan(false, "zh-Hant", &languages(&["zh"]), true);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("zh"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn transcribe_cpp_run_plan_matches_base_language_locale() {
        let plan = transcribe_cpp_run_plan(false, "es", &languages(&["en-US", "es-ES"]), true);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("es-ES"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn transcribe_cpp_run_plan_skips_english_translation() {
        let plan = transcribe_cpp_run_plan(true, "en", &languages(&["en", "es"]), true);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("en"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn transcribe_cpp_run_plan_translates_supported_non_english() {
        let plan = transcribe_cpp_run_plan(true, "es", &languages(&["en", "es"]), true);

        assert!(matches!(plan.task, Task::Translate));
        assert_eq!(plan.language.as_deref(), Some("es"));
        assert_eq!(plan.target_language.as_deref(), Some("en"));
    }

    #[test]
    fn transcribe_cpp_run_plan_requires_model_translation_support() {
        let plan = transcribe_cpp_run_plan(true, "es", &languages(&["en", "es"]), false);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("es"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn transcribe_cpp_run_plan_keeps_language_when_model_languages_are_unknown() {
        let plan = transcribe_cpp_run_plan(false, "fi", &[], true);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("fi"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn transcribe_cpp_run_plan_skips_english_translation_with_unknown_languages() {
        let plan = transcribe_cpp_run_plan(true, "en", &[], true);

        assert!(matches!(plan.task, Task::Transcribe));
        assert_eq!(plan.language.as_deref(), Some("en"));
        assert_eq!(plan.target_language, None);
    }

    #[test]
    fn os_input_language_resolves_before_model_language_selection() {
        assert_eq!(
            resolve_os_input_language("os_input", Some("fi".to_string())),
            "fi"
        );
        assert_eq!(
            resolve_os_input_language("OS_INPUT", Some("zh-Hant".to_string())),
            "zh-Hant"
        );
    }

    #[test]
    fn unavailable_os_input_language_falls_back_to_auto() {
        assert_eq!(resolve_os_input_language("os_input", None), "auto");
        assert_eq!(
            resolve_os_input_language("os_input", Some("  ".to_string())),
            "auto"
        );
    }

    #[test]
    fn explicit_and_auto_languages_do_not_consult_os_input() {
        assert_eq!(
            resolve_os_input_language("es", Some("fi".to_string())),
            "es"
        );
        assert_eq!(
            resolve_os_input_language("auto", Some("fi".to_string())),
            "auto"
        );
    }

    #[test]
    fn transcribe_cpp_timestamps_drop_to_none_when_model_has_no_timestamps() {
        assert_eq!(
            transcribe_cpp_supported_timestamp_kind(TimestampKind::Segment, TimestampKind::None),
            TimestampKind::None
        );
    }

    #[test]
    fn transcribe_cpp_timestamps_preserve_supported_segment_request() {
        assert_eq!(
            transcribe_cpp_supported_timestamp_kind(TimestampKind::Segment, TimestampKind::Segment),
            TimestampKind::Segment
        );
    }

    #[test]
    fn transcribe_cpp_timestamps_clamp_to_model_maximum() {
        assert_eq!(
            transcribe_cpp_supported_timestamp_kind(TimestampKind::Token, TimestampKind::Word),
            TimestampKind::Word
        );
    }

    fn kennedy_fixture_path() -> std::path::PathBuf {
        std::env::var_os("AIVORELAY_KENNEDY_WAV")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from("../.AGENTS/.untracked/kennedy-30s-16k.wav")
            })
    }

    fn moonshine_base_model_path() -> std::path::PathBuf {
        std::env::var_os("AIVORELAY_MOONSHINE_BASE_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("APPDATA").map(|appdata| {
                    std::path::PathBuf::from(appdata)
                        .join("fi.maxits.aivorelay")
                        .join("models")
                        .join("moonshine-base")
                })
            })
            .unwrap_or_else(|| std::path::PathBuf::from("moonshine-base"))
    }

    fn moonshine_streaming_small_gguf_path() -> std::path::PathBuf {
        if let Some(path) = std::env::var_os("AIVORELAY_MOONSHINE_STREAMING_SMALL_GGUF") {
            return std::path::PathBuf::from(path);
        }

        let Some(home) = std::env::var_os("USERPROFILE") else {
            return std::path::PathBuf::from("moonshine-streaming-small-Q8_0.gguf");
        };
        let repo = std::path::PathBuf::from(home)
            .join(".cache")
            .join("huggingface")
            .join("hub")
            .join("models--handy-computer--moonshine-streaming-small-gguf");
        let revision = std::fs::read_to_string(repo.join("refs").join("main"))
            .unwrap_or_else(|_| "41444173ed8210852a883e046fadcfba3e7bfbae".to_string());
        repo.join("snapshots")
            .join(revision.trim())
            .join("moonshine-streaming-small-Q8_0.gguf")
    }

    fn read_kennedy_fixture() -> Result<Vec<f32>> {
        let path = kennedy_fixture_path();
        anyhow::ensure!(
            path.exists(),
            "Kennedy fixture is missing at {}. Set AIVORELAY_KENNEDY_WAV to a 16 kHz mono WAV.",
            path.display()
        );
        crate::audio_toolkit::read_wav_samples(&path)
    }

    fn assert_kennedy_transcription(text: &str) {
        let trimmed = text.trim();
        assert!(
            trimmed.len() > 20,
            "expected non-empty Kennedy transcription, got {trimmed:?}"
        );
        let lower = trimmed.to_lowercase();
        assert!(
            lower.contains("houses")
                || lower.contains("churchill")
                || lower.contains("president")
                || lower.contains("historic"),
            "transcription did not look like the Kennedy fixture: {trimmed:?}"
        );
    }

    #[test]
    #[ignore = "requires local Kennedy WAV fixture and downloaded Moonshine Base model"]
    fn moonshine_base_transcribes_kennedy_fixture() -> Result<()> {
        let audio = read_kennedy_fixture()?;
        let model_path = moonshine_base_model_path();
        anyhow::ensure!(
            model_path.exists(),
            "Moonshine Base model is missing at {}. Set AIVORELAY_MOONSHINE_BASE_DIR.",
            model_path.display()
        );

        let mut model = MoonshineModel::load(
            &model_path,
            MoonshineVariant::Base,
            &Quantization::default(),
        )?;
        let result = model.transcribe(&audio, &TranscribeOptions::default())?;
        println!("Moonshine Base smoke text: {}", result.text);
        assert_kennedy_transcription(&result.text);
        Ok(())
    }

    #[test]
    #[ignore = "requires local Kennedy WAV fixture and downloaded Moonshine Streaming Small GGUF"]
    fn transcribe_cpp_moonshine_streaming_small_transcribes_kennedy_fixture() -> Result<()> {
        init_transcribe_backend();
        let audio = read_kennedy_fixture()?;
        let model_path = moonshine_streaming_small_gguf_path();
        anyhow::ensure!(
            model_path.exists(),
            "Moonshine Streaming Small GGUF is missing at {}. Set AIVORELAY_MOONSHINE_STREAMING_SMALL_GGUF.",
            model_path.display()
        );

        let model = Model::load_with(
            &model_path,
            &ModelOptions {
                backend: Backend::Cpu,
                device: None,
            },
        )?;
        let mut session = model.session()?;
        let result =
            transcribe_cpp_transcription_with_prompt(&mut session, &audio, "en", false, None)?;
        println!("transcribe.cpp Moonshine smoke text: {}", result.text);
        assert_kennedy_transcription(&result.text);
        Ok(())
    }

    #[test]
    fn loading_guard_drop_recovers_poisoned_mutex() {
        let is_loading = Arc::new(Mutex::new(true));
        let mutex_to_poison = is_loading.clone();

        let poison_result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = mutex_to_poison.lock().unwrap();
            panic!("poison loading mutex");
        }));
        assert!(poison_result.is_err());

        let drop_result = catch_unwind(AssertUnwindSafe(|| {
            drop(LoadingGuard {
                is_loading: is_loading.clone(),
                loading_condvar: Arc::new(Condvar::new()),
            });
        }));
        assert!(drop_result.is_ok());

        let is_loading = is_loading
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(!*is_loading);
    }

    #[test]
    fn merge_keeps_segments_none_when_chunks_have_no_segments() {
        let merged = merge_transcription_results(
            vec![
                TranscriptionResult {
                    text: "hello".to_string(),
                    segments: None,
                },
                TranscriptionResult {
                    text: "world".to_string(),
                    segments: None,
                },
            ],
            " ",
        );

        assert_eq!(merged.text, "hello world");
        assert!(merged.segments.is_none());
    }

    #[test]
    fn merge_uses_cjk_safe_separator_when_requested() {
        let merged = merge_transcription_results(
            vec![
                TranscriptionResult {
                    text: "你好".to_string(),
                    segments: None,
                },
                TranscriptionResult {
                    text: "世界".to_string(),
                    segments: None,
                },
            ],
            merge_separator_for_language("zh-Hans"),
        );

        assert_eq!(merged.text, "你好世界");
    }

    #[test]
    fn merge_detects_cjk_script_when_language_is_auto() {
        let merged = merge_transcription_results(
            vec![
                TranscriptionResult {
                    text: "第一段".to_string(),
                    segments: None,
                },
                TranscriptionResult {
                    text: "第二段".to_string(),
                    segments: None,
                },
            ],
            merge_separator_for_language("auto"),
        );

        assert_eq!(merged.text, "第一段第二段");
    }

    #[test]
    fn merge_preserves_segments_when_present() {
        let merged = merge_transcription_results(
            vec![TranscriptionResult {
                text: "hello".to_string(),
                segments: Some(vec![TranscriptionSegment {
                    start: 0.0,
                    end: 1.0,
                    text: "hello".to_string(),
                }]),
            }],
            " ",
        );

        assert_eq!(merged.segments.unwrap().len(), 1);
    }

    const TEST_FRAME: usize = 480;

    fn test_limits() -> WhisperChunkLimits {
        WhisperChunkLimits {
            min_secs: 12.0,
            max_secs: 28.0,
        }
    }

    /// Alternating (amplitude, seconds) segments rendered at 16 kHz.
    fn test_audio(segments: &[(f32, f32)]) -> Vec<f32> {
        segments
            .iter()
            .flat_map(|&(amplitude, secs)| {
                vec![amplitude; (secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize]
            })
            .collect()
    }

    fn test_speech_flags(audio: &[f32]) -> Vec<bool> {
        let mut vad = transcribe_rs::vad::EnergyVad::new(TEST_FRAME, 0.1);
        audio
            .chunks_exact(TEST_FRAME)
            .map(|frame| vad.is_speech(frame).unwrap())
            .collect()
    }

    fn secs(samples: usize) -> f32 {
        samples as f32 / FILE_TRANSCRIPTION_SAMPLE_RATE
    }

    fn assert_contiguous(plan: &[PlannedWhisperChunk], total: usize) {
        assert_eq!(plan.first().unwrap().start, 0);
        assert_eq!(plan.last().unwrap().end, total);
        assert!(plan.windows(2).all(|pair| pair[0].end == pair[1].start));
    }

    #[test]
    fn whisper_chunking_requires_opt_in_audio_beyond_the_max_and_whisper_architecture() {
        let limits = test_limits();
        let max = 28 * 16_000;
        assert!(!should_chunk_whisper_dictation(false, "whisper", max + 1, limits));
        assert!(!should_chunk_whisper_dictation(true, "parakeet", max + 1, limits));
        assert!(!should_chunk_whisper_dictation(true, "whisper", max, limits));
        assert!(should_chunk_whisper_dictation(true, "whisper", max + 1, limits));
        // 25.8 s fits one Whisper window and is transcribed whole.
        assert!(!should_chunk_whisper_dictation(
            true,
            "whisper",
            (25.8 * 16_000.0) as usize,
            limits
        ));
        for max_secs in [39.0, 40.0] {
            let raised = WhisperChunkLimits {
                min_secs: 12.0,
                max_secs,
            };
            let raised_max = (max_secs * 16_000.0) as usize;
            assert!(!should_chunk_whisper_dictation(
                true,
                "whisper",
                raised_max,
                raised
            ));
            assert!(should_chunk_whisper_dictation(
                true,
                "whisper",
                raised_max + 1,
                raised
            ));
        }
    }

    #[test]
    fn whisper_file_chunking_follows_the_mode_and_the_whisper_max() {
        let limits = test_limits();
        let mut settings = crate::settings::get_default_settings();
        settings.file_transcription_chunking_mode = FileTranscriptionChunkingMode::Auto;
        assert!(!should_chunk_whisper_file(&settings, 28 * 16_000, limits));
        assert!(should_chunk_whisper_file(&settings, 28 * 16_000 + 1, limits));
        for max_secs in [39.0, 40.0] {
            let raised = WhisperChunkLimits {
                min_secs: 12.0,
                max_secs,
            };
            let raised_max = (max_secs * 16_000.0) as usize;
            assert!(!should_chunk_whisper_file(&settings, raised_max, raised));
            assert!(should_chunk_whisper_file(&settings, raised_max + 1, raised));
        }
        settings.file_transcription_chunking_mode = FileTranscriptionChunkingMode::Off;
        assert!(!should_chunk_whisper_file(&settings, 600 * 16_000, limits));
    }

    #[test]
    fn whisper_limits_are_clamped_to_the_supported_ranges() {
        let mut settings = crate::settings::get_default_settings();
        let defaults = WhisperChunkLimits::from_settings(&settings);
        assert_eq!((defaults.min_secs, defaults.max_secs), (12.0, 28.0));
        settings.whisper_chunk_max_secs = 39;
        let explicit_39 = WhisperChunkLimits::from_settings(&settings);
        assert_eq!((explicit_39.min_secs, explicit_39.max_secs), (12.0, 39.0));
        settings.whisper_chunk_min_secs = 20;
        settings.whisper_chunk_max_secs = 40;
        let explicit_40 = WhisperChunkLimits::from_settings(&settings);
        assert_eq!((explicit_40.min_secs, explicit_40.max_secs), (20.0, 40.0));
        settings.whisper_chunk_min_secs = 40;
        settings.whisper_chunk_max_secs = 5;
        let limits = WhisperChunkLimits::from_settings(&settings);
        assert_eq!((limits.min_secs, limits.max_secs), (14.0, 15.0));
        settings.whisper_chunk_min_secs = 1;
        settings.whisper_chunk_max_secs = 99;
        let limits = WhisperChunkLimits::from_settings(&settings);
        assert_eq!((limits.min_secs, limits.max_secs), (5.0, 40.0));
    }

    #[test]
    fn recording_that_fits_the_max_is_one_chunk() {
        for total_secs in [3.0, 25.8, 28.0] {
            let audio = test_audio(&[(1.0, total_secs)]);
            let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, test_limits());
            assert_eq!(plan.len(), 1);
            assert_contiguous(&plan, audio.len());
        }
        let raised = WhisperChunkLimits {
            min_secs: 12.0,
            max_secs: 40.0,
        };
        for total_secs in [3.0, 28.0, 39.0, 40.0] {
            let audio = test_audio(&[(1.0, total_secs)]);
            let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, raised);
            assert_eq!(plan.len(), 1);
            assert_contiguous(&plan, audio.len());
        }
    }

    #[test]
    fn long_recording_is_cut_at_pauses_within_min_and_max() {
        // 78 s of speech with a 2.5 s pause every ~11.5 s.
        let mut segments = Vec::new();
        for _ in 0..6 {
            segments.push((1.0, 9.0));
            segments.push((0.0, 2.5));
        }
        segments.push((1.0, 9.0));
        let audio = test_audio(&segments);
        assert!((secs(audio.len()) - 78.0).abs() < 0.01);
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, test_limits());
        assert_contiguous(&plan, audio.len());
        assert_eq!(plan.len(), 5, "{plan:?}");
        for chunk in &plan {
            let len = secs(chunk.end - chunk.start);
            assert!((12.0..=28.0).contains(&len), "{len}s in {plan:?}");
        }
        assert!(plan[..3]
            .iter()
            .all(|chunk| chunk.reason == "silence_boundary"));
        // The first pause that starts after 12 s (20.5-23.0 s) is the first cut;
        // the 9.0-11.5 s pause ends before the minimum length.
        let first_cut = secs(plan[0].end);
        assert!((20.5..=23.0).contains(&first_cut), "{first_cut}");
    }

    #[test]
    fn continuous_speech_is_cut_at_the_quietest_300ms_window() {
        // A 0.4 s dip is shorter than a 2 s pause, so it only wins on energy.
        let audio = test_audio(&[(1.0, 19.8), (0.0, 0.4), (1.0, 19.8)]);
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, test_limits());
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].reason, "quiet_point_near_limit");
        assert!((secs(plan[0].end) - 20.0).abs() < 0.3, "{plan:?}");
    }

    #[test]
    fn long_recording_uses_raised_whisper_max_up_to_40s() {
        let limits = WhisperChunkLimits {
            min_secs: 12.0,
            max_secs: 40.0,
        };
        let audio = test_audio(&[(1.0, 34.0), (0.0, 2.5), (1.0, 34.0)]);
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, limits);
        assert_contiguous(&plan, audio.len());
        assert_eq!(plan.len(), 2, "{plan:?}");
        assert_eq!(plan[0].reason, "silence_boundary");
        for chunk in &plan {
            let len = secs(chunk.end - chunk.start);
            assert!((34.0..=36.5).contains(&len), "{len}s in {plan:?}");
        }
    }

    #[test]
    fn no_short_tail_is_left_for_any_length_or_limits() {
        for (min_secs, max_secs) in [
            (12.0, 28.0),
            (5.0, 15.0),
            (20.0, 28.0),
            (14.0, 15.0),
            (12.0, 40.0),
            (20.0, 39.0),
            (20.0, 40.0),
        ] {
            let limits = WhisperChunkLimits { min_secs, max_secs };
            let max_allowed_secs =
                max_secs.max(WHISPER_WINDOW_SECS - 2.0 * FILE_TRANSCRIPTION_CHUNK_PADDING_SECS);
            let mut total_secs = min_secs;
            while total_secs < 200.0 {
                let audio = test_audio(&[(1.0, total_secs)]);
                let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, limits);
                assert_contiguous(&plan, audio.len());
                for (index, chunk) in plan.iter().enumerate() {
                    let len = secs(chunk.end - chunk.start);
                    // Without a cut that keeps every part within min and max, parts are balanced.
                    let feasible = (1..=20)
                        .any(|n| n as f32 * min_secs + 0.1 <= total_secs && total_secs <= n as f32 * max_secs - 0.1);
                    let floor = if feasible {
                        min_secs
                    } else {
                        (total_secs / plan.len() as f32 - 2.1).min(min_secs)
                    };
                    assert!(len >= floor - 0.05, "{len}s < {floor} for {total_secs}s");
                    assert!(
                        len <= max_allowed_secs + 0.001,
                        "{len}s over ceiling {max_allowed_secs} for {total_secs}s"
                    );
                    // When a cut within min and max exists, max holds.
                    assert!(
                        !feasible || len <= max_secs + 0.001,
                        "{len}s (chunk {index}) over max {max_secs} for {total_secs}s"
                    );
                }
                total_secs += 0.7;
            }
        }
        // Not enough room for two chunks of 20 s: stays one window-sized chunk.
        let audio = test_audio(&[(1.0, 29.0)]);
        let limits = WhisperChunkLimits {
            min_secs: 20.0,
            max_secs: 28.0,
        };
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, limits);
        assert_eq!(plan.len(), 1);
        // Above the 30 s Whisper window, an infeasible remainder splits into balanced
        // window-sized chunks instead of leaving a short tail or exceeding max.
        let audio = test_audio(&[(1.0, 39.5)]);
        let limits = WhisperChunkLimits {
            min_secs: 20.0,
            max_secs: 39.0,
        };
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, limits);
        assert_eq!(plan.len(), 2);
        assert_contiguous(&plan, audio.len());
        for chunk in &plan {
            let len = secs(chunk.end - chunk.start);
            assert!(
                len <= 29.5 + 0.001,
                "{len}s over the 30 s Whisper window in {plan:?}"
            );
            assert!(len >= 17.5, "{len}s left a short tail in {plan:?}");
        }
    }

    #[test]
    fn short_tail_pulls_the_previous_cut_earlier() {
        // A cut at the 28 s max would leave a 4 s tail, so the cut moves earlier.
        let audio = test_audio(&[(1.0, 27.0), (0.0, 2.5), (1.0, 2.5)]);
        let plan = plan_whisper_chunks(&audio, &test_speech_flags(&audio), TEST_FRAME, test_limits());
        assert_eq!(plan.len(), 2);
        assert!(secs(plan[1].end - plan[1].start) >= 12.0, "{plan:?}");
    }

    #[test]
    fn silent_chunks_are_not_sent_and_chunks_are_recognized_with_their_start() {
        let audio = test_audio(&[(0.0, 30.0), (1.0, 30.0)]);
        let mut vad = transcribe_rs::vad::EnergyVad::new(TEST_FRAME, 0.1);
        let mut calls = Vec::new();
        let (result, chunk_count, trace) = TranscriptionManager::transcribe_whisper_chunks(
            &audio,
            &mut vad,
            " ",
            test_limits(),
            &|| Ok(()),
            |samples, start_secs| {
                assert!(samples.iter().fold(0.0f32, |p, s| p.max(s.abs())) >= WHISPER_CHUNK_SILENCE_PEAK);
                calls.push((start_secs, secs(samples.len())));
                Ok(TranscriptionResult {
                    text: format!("Part {}.", calls.len()),
                    segments: None,
                })
            },
        )
        .unwrap();
        assert!(trace.iter().any(|entry| entry.reason == "silent_skipped"));
        let sent: Vec<_> = trace
            .iter()
            .filter(|entry| entry.reason != "silent_skipped")
            .collect();
        assert_eq!(sent.len(), calls.len());
        assert_eq!(chunk_count, calls.len());
        for (entry, (start, len)) in sent.iter().zip(&calls) {
            assert!((entry.start_secs - start).abs() < 0.001);
            assert!((entry.duration_secs - len).abs() < 0.001);
            assert!(*len >= 12.0);
        }
        assert!(calls[0].0 >= 12.0);
        assert!(result.text.starts_with("Part 1."));
    }

    #[test]
    fn audio_below_minus_48_dbfs_is_skipped_but_quiet_speech_is_sent() {
        for (amplitude, expect_calls) in [(0.002f32, false), (0.01, true)] {
            let audio = test_audio(&[(amplitude, 40.0)]);
            let mut vad = transcribe_rs::vad::EnergyVad::new(TEST_FRAME, 0.1);
            let mut calls = 0;
            let (result, _, _) = TranscriptionManager::transcribe_whisper_chunks(
                &audio,
                &mut vad,
                " ",
                test_limits(),
                &|| Ok(()),
                |_, _| {
                    calls += 1;
                    Ok(TranscriptionResult {
                        text: "x".into(),
                        segments: None,
                    })
                },
            )
            .unwrap();
            assert_eq!(calls > 0, expect_calls);
            assert_eq!(result.text.is_empty(), !expect_calls);
        }
    }

    #[test]
    fn cancellation_stops_whisper_chunk_recognition_between_chunks() {
        let audio = test_audio(&[(1.0, 70.0)]);
        let mut vad = transcribe_rs::vad::EnergyVad::new(TEST_FRAME, 0.1);
        let cancelled = std::cell::Cell::new(false);
        let mut calls = 0;
        let result = TranscriptionManager::transcribe_whisper_chunks(
            &audio,
            &mut vad,
            " ",
            test_limits(),
            &|| {
                anyhow::ensure!(!cancelled.get(), "recording cancelled");
                Ok(())
            },
            |_, _| {
                calls += 1;
                cancelled.set(true);
                Ok(TranscriptionResult {
                    text: "partial".into(),
                    segments: None,
                })
            },
        );
        assert_eq!(calls, 1);
        assert_eq!(result.err().unwrap().to_string(), "recording cancelled");
    }

    #[test]
    fn chunk_ranges_split_long_audio_into_bounded_ranges() {
        let max_chunk_secs = 30.0;
        let total_samples = ((max_chunk_secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize) * 3 + 17;
        let ranges = chunk_sample_ranges(total_samples, max_chunk_secs);
        let max_chunk_samples = (max_chunk_secs * FILE_TRANSCRIPTION_SAMPLE_RATE) as usize;

        assert!(ranges.len() >= 4);
        assert_eq!(ranges.first().copied(), Some((0, max_chunk_samples)));
        assert_eq!(
            ranges.last().copied(),
            Some((max_chunk_samples * 3, total_samples))
        );
        assert!(ranges.iter().all(|(start, end)| end > start));
        assert!(ranges
            .iter()
            .all(|(start, end)| end.saturating_sub(*start) <= max_chunk_samples));
    }

    #[test]
    fn cohere_chunk_profile_caps_custom_chunk_minutes() {
        let mut settings = crate::settings::get_default_settings();
        settings.file_transcription_chunking_max_minutes = 2.75;

        assert_eq!(
            effective_file_transcription_max_chunk_secs(
                &settings,
                FileTranscriptionChunkProfile::Default
            ),
            165.0
        );
        assert_eq!(
            effective_file_transcription_max_chunk_secs(
                &settings,
                FileTranscriptionChunkProfile::Cohere
            ),
            FILE_TRANSCRIPTION_COHERE_MAX_CHUNK_SECS
        );
    }

    #[test]
    fn cohere_chunk_profile_keeps_minimum_chunk_floor() {
        let mut settings = crate::settings::get_default_settings();
        settings.file_transcription_chunking_max_minutes = 0.25;

        assert_eq!(
            effective_file_transcription_max_chunk_secs(
                &settings,
                FileTranscriptionChunkProfile::Cohere
            ),
            15.0
        );
    }

    #[test]
    fn chunk_trace_records_indices_timing_and_reason() {
        let mut trace = Vec::new();

        push_chunk_trace(&mut trace, 12.5, 32_000, "silence_boundary");
        push_chunk_trace(&mut trace, 14.5, 8_000, "hard_limit");

        assert_eq!(trace.len(), 2);
        assert_eq!(trace[0].chunk_index, 1);
        assert_eq!(trace[0].start_secs, 12.5);
        assert_eq!(trace[0].end_secs, 14.5);
        assert_eq!(trace[0].duration_secs, 2.0);
        assert_eq!(trace[0].reason, "silence_boundary");
        assert_eq!(trace[1].chunk_index, 2);
        assert_eq!(trace[1].start_secs, 14.5);
        assert_eq!(trace[1].end_secs, 15.0);
        assert_eq!(trace[1].duration_secs, 0.5);
        assert_eq!(trace[1].reason, "hard_limit");
    }
}

impl Drop for TranscriptionManager {
    fn drop(&mut self) {
        if Arc::strong_count(&self.engine) > 1 {
            return;
        }

        // Signal the watcher thread to shutdown
        self.shutdown_signal.store(true, Ordering::Relaxed);

        // Wait for the thread to finish gracefully
        let mut watcher_handle = match self.watcher_handle.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(handle) = watcher_handle.take() {
            if let Err(e) = handle.join() {
                warn!("Failed to join idle watcher thread: {:?}", e);
            } else {
                debug!("Idle watcher thread joined successfully");
            }
        }
    }
}
