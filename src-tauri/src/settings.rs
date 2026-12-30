use crate::managers::subscription_cli::catalog;
use log::{debug, info, warn};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

use crate::url_security::{
    infer_remote_stt_preset, is_plain_http_url, remote_stt_base_url_for_preset,
    LLM_ANTHROPIC_BASE_URL, LLM_CEREBRAS_BASE_URL, LLM_GROQ_BASE_URL, LLM_OPENAI_BASE_URL,
    LLM_OPENROUTER_BASE_URL, LLM_ZAI_BASE_URL, REMOTE_STT_GROQ_BASE_URL,
    REMOTE_STT_GROQ_DEFAULT_MODEL, REMOTE_STT_PRESET_GROQ,
};

pub const APPLE_INTELLIGENCE_PROVIDER_ID: &str = "apple_intelligence";
pub const APPLE_INTELLIGENCE_DEFAULT_MODEL_ID: &str = "Apple Intelligence";
pub const MAX_HISTORY_LIMIT: usize = 1000;
pub const MAX_LLM_POST_PROCESS_BENCHMARK_LOG_ITEMS: usize = 50;
pub const MAX_DICTATION_STATS_COUNT: u64 = 9_007_199_254_740_991;
pub const SCREENSHOT_TIMEOUT_MIN_SECONDS: u32 = 1;
pub const SCREENSHOT_TIMEOUT_MAX_SECONDS: u32 = 60;
pub const SCREENSHOT_QUICK_TAP_MIN_MS: u32 = 100;
pub const SCREENSHOT_QUICK_TAP_MAX_MS: u32 = 2_000;
pub const ANNOTATE_SCREENSHOT_BINDING_ID: &str = "annotate_screenshot";
pub const ANNOTATE_SCREENSHOT_PASTE_DELAY_MIN_MS: u32 = 0;
pub const ANNOTATE_SCREENSHOT_PASTE_DELAY_MAX_MS: u32 = 5_000;
pub const ANNOTATE_SCREENSHOT_PASTE_DELAY_DEFAULT_MS: u32 = 300;
pub const DICTATION_STATS_WARNING_THRESHOLD: u64 =
    MAX_DICTATION_STATS_COUNT - (MAX_DICTATION_STATS_COUNT / 20);
pub const DEFAULT_MICROPHONE_INPUT_BOOST_DEVICE_KEY: &str = "__default__";

pub struct DictationStatsEditState(pub AtomicBool);

static SETTINGS_STORE_RESET_NOTICE_PENDING: AtomicBool = AtomicBool::new(false);
static SETTINGS_MUTATION_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock_settings_mutation(operation: &str) -> Result<MutexGuard<'static, ()>, String> {
    SETTINGS_MUTATION_LOCK
        .lock()
        .map_err(|_| format!("Settings lock is unavailable while {operation}"))
}

/// Returns and clears the one-shot notice set when a malformed settings store
/// was replaced with defaults during this app session.
pub fn take_settings_store_reset_notice() -> bool {
    SETTINGS_STORE_RESET_NOTICE_PENDING.swap(false, Ordering::SeqCst)
}

impl Default for DictationStatsEditState {
    fn default() -> Self {
        Self(AtomicBool::new(false))
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

// Custom deserializer to handle both old numeric format (1-5) and new string format ("trace", "debug", etc.)
impl<'de> Deserialize<'de> for LogLevel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct LogLevelVisitor;

        impl<'de> Visitor<'de> for LogLevelVisitor {
            type Value = LogLevel;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a string or integer representing log level")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<LogLevel, E> {
                match value.to_lowercase().as_str() {
                    "trace" => Ok(LogLevel::Trace),
                    "debug" => Ok(LogLevel::Debug),
                    "info" => Ok(LogLevel::Info),
                    "warn" => Ok(LogLevel::Warn),
                    "error" => Ok(LogLevel::Error),
                    _ => Err(E::unknown_variant(
                        value,
                        &["trace", "debug", "info", "warn", "error"],
                    )),
                }
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<LogLevel, E> {
                match value {
                    1 => Ok(LogLevel::Trace),
                    2 => Ok(LogLevel::Debug),
                    3 => Ok(LogLevel::Info),
                    4 => Ok(LogLevel::Warn),
                    5 => Ok(LogLevel::Error),
                    _ => Err(E::invalid_value(de::Unexpected::Unsigned(value), &"1-5")),
                }
            }
        }

        deserializer.deserialize_any(LogLevelVisitor)
    }
}

impl From<LogLevel> for tauri_plugin_log::LogLevel {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Trace => tauri_plugin_log::LogLevel::Trace,
            LogLevel::Debug => tauri_plugin_log::LogLevel::Debug,
            LogLevel::Info => tauri_plugin_log::LogLevel::Info,
            LogLevel::Warn => tauri_plugin_log::LogLevel::Warn,
            LogLevel::Error => tauri_plugin_log::LogLevel::Error,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct ShortcutBinding {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_binding: String,
    pub current_binding: String,
}

pub const PREVIEW_DELETE_LAST_WORD_BINDING_ID: &str = "preview_delete_last_word";
pub const TTS_PLAY_HISTORY_FALLBACK_BINDING_ID: &str = "tts_play_history_fallback";
pub const NOTE_RECORD_BINDING_ID: &str = "record_note";
pub const SEND_SELECTED_TEXT_BINDING_PREFIX: &str = "send_selected_text_";

pub fn send_selected_text_binding_id(preset_id: &str) -> String {
    format!("{SEND_SELECTED_TEXT_BINDING_PREFIX}{preset_id}")
}

pub fn build_send_selected_text_binding(
    preset_id: &str,
    preset_name: &str,
    current_binding: String,
) -> ShortcutBinding {
    ShortcutBinding {
        id: send_selected_text_binding_id(preset_id),
        name: format!("Send Selected Text: {preset_name}"),
        description: "Save the selected text with this preset and optionally run its command."
            .to_string(),
        default_binding: String::new(),
        current_binding,
    }
}

pub fn build_preview_delete_last_word_binding(current_binding: String) -> ShortcutBinding {
    ShortcutBinding {
        id: PREVIEW_DELETE_LAST_WORD_BINDING_ID.to_string(),
        name: "Preview Delete Last Word".to_string(),
        description: "Delete the last word from the active preview workflow.".to_string(),
        default_binding: String::new(),
        current_binding,
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Type)]
pub struct LLMPrompt {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct CustomPromptVariable {
    pub id: String,
    pub name: String,
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

pub const RESERVED_PROMPT_VARIABLE_NAMES: &[&str] = &[
    "output",
    "custom_words",
    "instruction",
    "selection",
    "current_app",
    "short_prev_transcript",
    "language",
    "profile_name",
    "time_local",
    "date_iso",
    "translate_to_english",
    "stable_context",
    "editable_tail",
    "new_chunk",
    "current_preview",
    "deterministic_notes",
];

pub fn is_valid_prompt_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn is_reserved_prompt_variable_name(name: &str) -> bool {
    RESERVED_PROMPT_VARIABLE_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
}

pub fn validate_custom_prompt_variable_name(
    raw_name: &str,
    existing: &[CustomPromptVariable],
    ignore_id: Option<&str>,
) -> Result<String, String> {
    let name = raw_name.trim();
    if name.is_empty() {
        return Err("Variable name cannot be empty.".to_string());
    }
    if !is_valid_prompt_variable_name(name) {
        return Err(format!(
            "Variable name '{}' must start with a letter or underscore and contain only letters, digits, and underscores.",
            name
        ));
    }
    if is_reserved_prompt_variable_name(name) {
        return Err(format!(
            "Variable name '{}' is reserved for a built-in variable.",
            name
        ));
    }
    if existing.iter().any(|var| {
        ignore_id.map_or(true, |id| var.id != id)
            && var.name.trim().eq_ignore_ascii_case(name)
    }) {
        return Err(format!("A variable named '{}' already exists.", name));
    }
    Ok(name.to_string())
}

const MAX_CUSTOM_PROMPT_VARIABLES: usize = 200;
const MAX_CUSTOM_PROMPT_VARIABLE_CHARS: usize = 50_000;

pub fn validate_custom_prompt_variables(
    variables: &[CustomPromptVariable],
) -> Result<Vec<CustomPromptVariable>, String> {
    if variables.len() > MAX_CUSTOM_PROMPT_VARIABLES {
        return Err(format!(
            "Too many variables: the limit is {}.",
            MAX_CUSTOM_PROMPT_VARIABLES
        ));
    }
    let mut validated: Vec<CustomPromptVariable> = Vec::with_capacity(variables.len());
    for var in variables {
        let id = var.id.trim();
        if id.is_empty() {
            return Err("Variable id cannot be empty.".to_string());
        }
        if validated.iter().any(|existing| existing.id == id) {
            return Err(format!("Duplicate variable id '{}'.", id));
        }
        let name = validate_custom_prompt_variable_name(&var.name, &validated, None)?;
        if var.value.chars().count() > MAX_CUSTOM_PROMPT_VARIABLE_CHARS {
            return Err(format!(
                "Variable '{}' is too long: the limit is {} characters.",
                name, MAX_CUSTOM_PROMPT_VARIABLE_CHARS
            ));
        }
        validated.push(CustomPromptVariable {
            id: id.to_string(),
            name,
            value: var.value.clone(),
            enabled: var.enabled,
        });
    }
    Ok(validated)
}

/// Resolves a custom prompt variable by placeholder name (without `${}`).
/// Ignores invalid or reserved variable names so hand-edited settings can never
/// shadow built-in variables. Disabled variables resolve to `Some("")`.
pub fn resolve_custom_prompt_variable<'a>(
    custom_variables: &'a [CustomPromptVariable],
    name: &str,
) -> Option<&'a str> {
    if !is_valid_prompt_variable_name(name) || is_reserved_prompt_variable_name(name) {
        return None;
    }
    custom_variables
        .iter()
        .find(|var| {
            let trimmed = var.name.trim();
            is_valid_prompt_variable_name(trimmed)
                && !is_reserved_prompt_variable_name(trimmed)
                && trimmed.eq_ignore_ascii_case(name)
        })
        .map(|var| if var.enabled { var.value.as_str() } else { "" })
}

/// Performs single-pass `${name}` substitution against built-in variables first,
/// then user-defined custom prompt variables. Inserted values are never re-scanned.
pub(crate) fn expand_template_vars_once(
    template: &str,
    built_ins: &[(&str, &str)],
    custom_variables: &[CustomPromptVariable],
) -> String {
    let mut rendered = String::with_capacity(template.len());
    let mut cursor = 0;

    while let Some(relative_start) = template[cursor..].find("${") {
        let start = cursor + relative_start;
        rendered.push_str(&template[cursor..start]);

        let name_start = start + 2;
        let Some(relative_end) = template[name_start..].find('}') else {
            rendered.push_str(&template[start..]);
            return rendered;
        };
        let end = name_start + relative_end;
        let name = &template[name_start..end];

        let resolved = built_ins
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
            .or_else(|| resolve_custom_prompt_variable(custom_variables, name));

        if let Some(value) = resolved {
            rendered.push_str(value);
        } else {
            rendered.push_str(&template[start..=end]);
        }
        cursor = end + 1;
    }

    rendered.push_str(&template[cursor..]);
    rendered
}

/// Per-profile LLM post-processing settings.
/// Used as a parameter struct for update_transcription_profile to reduce argument count.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
#[serde(rename_all = "camelCase")]
pub struct ProfileLlmSettings {
    pub enabled: bool,
    pub prompt_override: Option<String>,
    pub model_override: Option<String>,
    /// `None` keeps the stored value on update and inherits the global value on creation.
    #[serde(default)]
    pub live_stream_insert: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct SonioxContextGeneralItem {
    pub key: String,
    pub value: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type, Default)]
pub struct SonioxContext {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub general: Vec<SonioxContextGeneralItem>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<String>,
}

/// When the Codex sign-in route keeps its app-server process running.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum AstraCodexProcessMode {
    /// Start on press, stop after each dictation.
    OnPress,
    /// Start on the first press, stop after `astra_codex_idle_timeout_minutes`
    /// without dictation.
    IdleTimeout,
    /// Start with the app and keep running.
    Always,
}

/// How recordings are compressed before upload to the audio LLMs: Astra, Gemini
/// Neon/Helium and Gemini 3.5 Transcribe.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Type)]
#[serde(rename_all = "snake_case")]
pub enum LlmAudioCompression {
    /// Uncompressed 16 kHz WAV (256 kbps).
    Original,
    High,
    #[default]
    Balanced,
    Compact,
    Smallest,
}

impl LlmAudioCompression {
    /// Ogg Opus bitrate for the 16 kHz mono recording; `None` keeps the WAV.
    pub fn bitrate_kbps(self) -> Option<u16> {
        match self {
            Self::Original => None,
            Self::High => Some(96),
            Self::Balanced => Some(64),
            Self::Compact => Some(32),
            Self::Smallest => Some(16),
        }
    }
}

pub const ASTRA_CODEX_IDLE_TIMEOUT_MINUTES_MIN: u32 = 1;
pub const ASTRA_CODEX_IDLE_TIMEOUT_MINUTES_MAX: u32 = 240;

pub const ASTRA_FALLBACK_COOLDOWN_HOURS_MAX: u32 = 720;
pub const ASTRA_FALLBACK_MAX_STEPS: usize = 12;
pub const ASTRA_FALLBACK_CHAIN_TIMEOUT_MINUTES_MAX: u32 = 720;

pub const POST_PROCESS_SKIP_SHORT_MIN_WORDS_DEFAULT: u32 = 15;
pub const POST_PROCESS_SKIP_SHORT_MIN_WORDS_MIN: u32 = 1;
pub const POST_PROCESS_SKIP_SHORT_MIN_WORDS_MAX: u32 = 500;

pub(crate) fn default_post_process_skip_short_min_words() -> u32 {
    POST_PROCESS_SKIP_SHORT_MIN_WORDS_DEFAULT
}

pub fn clamp_post_process_skip_short_min_words(min_words: u32) -> u32 {
    min_words.clamp(
        POST_PROCESS_SKIP_SHORT_MIN_WORDS_MIN,
        POST_PROCESS_SKIP_SHORT_MIN_WORDS_MAX,
    )
}

pub(crate) fn default_astra_fallback_cooldown_hours() -> u32 {
    5
}

pub fn clamp_astra_fallback_cooldown_hours(hours: u32) -> u32 {
    hours.min(ASTRA_FALLBACK_COOLDOWN_HOURS_MAX)
}

/// A user-selected Astra route after the primary Codex profile.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AstraFallbackRoute {
    CodexProfile { profile: String },
    OpenAi,
    OpenRouter,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct AstraFallbackStep {
    pub route: AstraFallbackRoute,
    /// Slot of an additional API key of this provider; `None` is its main key.
    #[serde(default)]
    pub key: Option<u32>,
    #[serde(default = "default_astra_fallback_cooldown_hours")]
    pub cooldown_hours: u32,
}

/// An API route of the Gemini Neon/Helium chain behind the Antigravity route.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GeminiLlmFallbackRoute {
    Google,
    Vertex,
    Vercel,
    OpenRouter,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct GeminiLlmFallbackStep {
    pub route: GeminiLlmFallbackRoute,
    /// Slot of an additional API key of this provider; `None` is its main key.
    #[serde(default)]
    pub key: Option<u32>,
    #[serde(default = "default_astra_fallback_cooldown_hours")]
    pub cooldown_hours: u32,
}

fn default_gemini_llm_antigravity_process_mode() -> AstraCodexProcessMode {
    AstraCodexProcessMode::OnPress
}

/// Persisted cooldown metadata contains only a route fingerprint, timestamps,
/// and the safe CLI error category. It never contains audio, text, paths, or keys.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct AstraFallbackCooldown {
    pub step_id: String,
    pub failed_at_ms: i64,
    #[serde(default)]
    pub reset_at_ms: Option<i64>,
    pub reason: catalog::CliError,
}

fn default_astra_codex_idle_timeout_minutes() -> u32 {
    10
}

pub fn clamp_astra_codex_idle_timeout_minutes(minutes: u32) -> u32 {
    minutes.clamp(
        ASTRA_CODEX_IDLE_TIMEOUT_MINUTES_MIN,
        ASTRA_CODEX_IDLE_TIMEOUT_MINUTES_MAX,
    )
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum GeminiTranscriptionMode {
    Smart,
    Verbatim,
}

impl Default for GeminiTranscriptionMode {
    fn default() -> Self {
        Self::Smart
    }
}

impl SonioxContext {
    pub fn is_empty(&self) -> bool {
        self.general.is_empty() && self.text.trim().is_empty() && self.terms.is_empty()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChineseScript {
    #[default]
    AsTranscribed,
    Simplified,
    // Keep the original variety-dependent behavior for existing settings and snapshots.
    Traditional,
    TraditionalTw,
    TraditionalHk,
}

fn default_chinese_script() -> ChineseScript {
    tauri_plugin_os::locale()
        .and_then(|locale| crate::chinese_script::chinese_script_for_locale(&locale))
        .unwrap_or_default()
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum AstraPromptMode {
    #[default]
    Inherit,
    Preset,
    Custom,
}

/// Audio LLMs for speech-to-text. Each has its own system prompts, on all its routes.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LlmSttModel {
    Astra,
    GeminiNeon,
    GeminiHelium,
}

impl LlmSttModel {
    pub const ALL: [Self; 3] = [Self::Astra, Self::GeminiNeon, Self::GeminiHelium];

    /// The model behind a remote STT route; `None` for ordinary speech-to-text.
    pub fn of(remote_stt: &RemoteSttSettings) -> Option<Self> {
        use crate::url_security::{GEMINI_NEON_MODEL, ROUTER_GEMINI_NEON_MODEL};
        if is_astra_remote_stt(remote_stt) {
            Some(Self::Astra)
        } else if !is_gemini_llm_remote_stt(remote_stt) {
            None
        } else if [GEMINI_NEON_MODEL, ROUTER_GEMINI_NEON_MODEL]
            .contains(&remote_stt.model_id.trim())
        {
            Some(Self::GeminiNeon)
        } else {
            Some(Self::GeminiHelium)
        }
    }
}

/// System prompts of one Gemini audio LLM. Astra keeps the same data in its
/// `astra_prompts`, `astra_selected_prompt_id` and `astra_default_prompt_version`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Type)]
pub struct LlmSttPromptSet {
    pub prompts: Vec<LLMPrompt>,
    #[serde(default)]
    pub selected_id: Option<String>,
    #[serde(default)]
    pub default_version: u32,
}

impl Default for LlmSttPromptSet {
    fn default() -> Self {
        Self {
            prompts: default_astra_prompts(),
            selected_id: None,
            default_version: crate::managers::astra_stt::ASTRA_PROMPT_VERSION,
        }
    }
}

/// How a profile chooses the system prompt of one Gemini audio LLM. Astra keeps the
/// same data in its `astra_prompt_mode`, `astra_prompt_id` and `astra_custom_prompt`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default, Type)]
#[serde(default)]
pub struct ProfileLlmSttPrompt {
    pub mode: AstraPromptMode,
    pub id: Option<String>,
    pub custom: String,
}

/// A custom transcription profile with its own language and translation settings.
/// Each profile creates a separate shortcut binding (e.g., "transcribe_profile_abc123").
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TranscriptionProfile {
    /// Unique identifier (e.g., "profile_1704067200000")
    pub id: String,
    /// User-friendly name (e.g., "French to English", "Spanish Native")
    pub name: String,
    /// Language code for speech recognition (e.g., "fr", "es", "auto")
    pub language: String,
    /// Independent languages and detector preferences for this profile's Auto mode.
    #[serde(default)]
    pub spoken_languages: Vec<String>,
    #[serde(default)]
    pub language_detection: crate::language_detection::LanguageDetectionMode,
    #[serde(default = "default_language_detection_window_secs")]
    pub language_detection_window_secs: u32,
    /// None inherits the global script preference.
    #[serde(default)]
    pub chinese_script: Option<ChineseScript>,
    /// Whether to translate the transcription to English
    pub translate_to_english: bool,
    /// Optional description shown in UI
    #[serde(default)]
    pub description: String,
    /// Foreground application rules that automatically select this profile for
    /// the main Transcribe shortcut. Rules may target an executable, window
    /// title, or executable path; see `active_app::automatic_profile_id_for_context`.
    #[serde(default)]
    pub automatic_app_rules: Vec<String>,
    /// Optional system prompt for STT models (context hints, terminology, etc.)
    /// Character limits are enforced based on the active model (e.g., Whisper: 896 chars)
    #[serde(default)]
    pub system_prompt: String,
    /// Whether to override the global per-model STT prompt with this profile's system_prompt.
    /// When true, uses system_prompt (even if empty) instead of global transcription_prompts.
    /// When false, falls back to global per-model prompt.
    #[serde(default)]
    pub stt_prompt_override_enabled: bool,
    /// How this profile chooses the GPT-6.3 Astra system prompt (independent of generic STT overrides).
    #[serde(default)]
    pub astra_prompt_mode: AstraPromptMode,
    /// Stable ID of a saved global Astra prompt when `astra_prompt_mode` is `Preset`.
    #[serde(default)]
    pub astra_prompt_id: Option<String>,
    /// Profile-local custom Astra system prompt when `astra_prompt_mode` is `Custom`.
    #[serde(default)]
    pub astra_custom_prompt: String,
    /// The same choice for Gemini 4 Neon.
    #[serde(default)]
    pub gemini_neon_prompt: ProfileLlmSttPrompt,
    /// The same choice for Gemini Helium.
    #[serde(default)]
    pub gemini_helium_prompt: ProfileLlmSttPrompt,
    /// Optional provider/model override used only by ordinary dictation.
    /// File transcription may use it as an initial default, but keeps its own selection.
    #[serde(default)]
    pub stt_model_selection_override: Option<SttModelSelection>,
    /// Whether this profile participates in the cycle shortcut rotation
    #[serde(default = "default_true")]
    pub include_in_cycle: bool,
    /// Push-to-talk mode for this profile (hold key to record vs toggle)
    #[serde(default = "default_true")]
    pub push_to_talk: bool,
    /// Start immediately, then treat a quick release as toggle and a held shortcut as push-to-talk.
    #[serde(default)]
    pub auto_shortcut_activation: bool,
    /// Route transcription output to the preview window instead of auto-inserting.
    /// The user explicitly controls when text is inserted via preview actions.
    #[serde(default)]
    pub preview_output_only_enabled: bool,
    /// Unset output fields use the program defaults; profiles never follow the Default profile.
    #[serde(default)]
    pub output_settings: ProfileOutputSettings,
    /// Enforce language hints strictly in Soniox (None = inherit global)
    #[serde(default)]
    pub soniox_language_hints_strict: Option<bool>,
    /// Gemini exact BCP-47 locale, `auto`, or `os_input`; None inherits global.
    #[serde(default)]
    pub gemini_language_code_override: Option<String>,
    /// Gemini vocabulary replacement; None inherits global and Some([]) explicitly clears it.
    #[serde(default)]
    pub gemini_custom_vocabulary_override: Option<Vec<String>>,
    // ==================== LLM Post-Processing Settings ====================
    /// Whether LLM post-processing is enabled for this profile
    /// Inherits from global post_process_enabled when profile is created
    #[serde(default)]
    pub llm_post_process_enabled: bool,
    /// Override the global LLM system prompt for this profile
    /// If Some, uses this text instead of the global selected prompt
    #[serde(default)]
    pub llm_prompt_override: Option<String>,
    /// Override the global LLM model for this profile
    /// If Some, uses this model instead of the global model for the current provider
    #[serde(default)]
    pub llm_model_override: Option<String>,
    /// Insert the streamed LLM answer live into the target window while it is generated.
    /// Inherits from global post_process_live_stream_insert when profile is created
    #[serde(default)]
    pub llm_live_stream_insert: bool,
    /// Soniox context.general as JSON array string.
    #[serde(default)]
    pub soniox_context_general_json: String,
    /// Soniox context.text free-form text.
    #[serde(default)]
    pub soniox_context_text: String,
    /// Soniox context.terms list.
    #[serde(default)]
    pub soniox_context_terms: Vec<String>,
}

pub const AUTOMATIC_APP_RULES_MAX_COUNT: usize = 64;
pub const AUTOMATIC_APP_RULE_MAX_CHARS: usize = 512;

pub fn normalize_automatic_app_rules(rules: &[String]) -> Result<Vec<String>, String> {
    let mut normalized = Vec::new();
    for rule in rules {
        let trimmed = rule.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > AUTOMATIC_APP_RULE_MAX_CHARS {
            return Err(format!(
                "Automatic application rules must be at most {} characters each",
                AUTOMATIC_APP_RULE_MAX_CHARS
            ));
        }
        let lowercase = trimmed.to_lowercase();
        let has_supported_prefix = ["exe:", "title:", "path:"]
            .iter()
            .any(|prefix| lowercase.starts_with(prefix));
        if has_supported_prefix
            && trimmed
                .split_once(':')
                .is_some_and(|(_, value)| value.trim().is_empty())
        {
            return Err("Automatic application rule prefix must be followed by a value".into());
        }
        if !normalized
            .iter()
            .any(|existing: &String| existing.to_lowercase() == lowercase)
        {
            normalized.push(trimmed.to_string());
        }
    }

    if normalized.len() > AUTOMATIC_APP_RULES_MAX_COUNT {
        return Err(format!(
            "A profile can contain at most {} automatic application rules",
            AUTOMATIC_APP_RULES_MAX_COUNT
        ));
    }
    Ok(normalized)
}

#[cfg(test)]
mod automatic_app_rule_tests {
    use super::normalize_automatic_app_rules;

    #[test]
    fn normalization_trims_deduplicates_and_ignores_blank_lines() {
        let rules = vec![
            " code.exe ".to_string(),
            String::new(),
            "CODE.EXE".to_string(),
            "title:Microsoft Teams".to_string(),
        ];
        assert_eq!(
            normalize_automatic_app_rules(&rules).unwrap(),
            vec!["code.exe", "title:Microsoft Teams"]
        );
    }

    #[test]
    fn normalization_rejects_empty_prefixed_rules() {
        assert!(normalize_automatic_app_rules(&["title:  ".to_string()]).is_err());
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct DiarizationSpeakerNameProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub speaker_names: Vec<String>,
}

impl TranscriptionProfile {
    /// Resolves the STT prompt based on profile override settings.
    /// Returns the profile's system_prompt if override is enabled, otherwise None
    /// (caller should fall back to global prompt).
    pub fn resolve_prompt(&self) -> Option<String> {
        if self.stt_prompt_override_enabled {
            let trimmed = self.system_prompt.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(self.system_prompt.clone())
            }
        } else {
            None
        }
    }
}

/// Resolves the STT prompt to use for transcription.
/// - If profile exists and has override enabled: uses profile's prompt (or None if empty)
/// - Otherwise: uses the global per-model prompt from transcription_prompts
pub fn resolve_stt_prompt(
    profile: Option<&TranscriptionProfile>,
    transcription_prompts: &HashMap<String, String>,
    model_id: &str,
) -> Option<String> {
    if let Some(p) = profile {
        if p.stt_prompt_override_enabled {
            // Profile overrides global prompt - use profile's prompt (even if empty)
            return p.resolve_prompt();
        }
    }
    // No profile or no override - fall back to global per-model prompt
    transcription_prompts
        .get(model_id)
        .filter(|p| !p.trim().is_empty())
        .cloned()
}

const SONIOX_CONTEXT_MAX_CHARS: usize = 10_000;

pub fn parse_soniox_context_general_json(
    raw_json: &str,
) -> Result<Vec<SonioxContextGeneralItem>, String> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let parsed: Vec<SonioxContextGeneralItem> =
        serde_json::from_str(trimmed).map_err(|e| format!("Invalid Soniox general JSON: {}", e))?;

    for (idx, item) in parsed.iter().enumerate() {
        if item.key.trim().is_empty() {
            return Err(format!(
                "Invalid Soniox general JSON at item {}: key must not be empty",
                idx
            ));
        }
        if item.value.trim().is_empty() {
            return Err(format!(
                "Invalid Soniox general JSON at item {}: value must not be empty",
                idx
            ));
        }
    }

    Ok(parsed)
}

pub fn normalize_soniox_terms(terms: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for term in terms {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn build_soniox_context_from_parts(
    general_json: &str,
    text: &str,
    terms: &[String],
) -> Result<Option<SonioxContext>, String> {
    let general = parse_soniox_context_general_json(general_json)?;
    let text = text.trim().to_string();
    let terms = normalize_soniox_terms(terms);

    let context = SonioxContext {
        general,
        text,
        terms,
    };

    if context.is_empty() {
        return Ok(None);
    }

    let context_json = serde_json::to_string(&context)
        .map_err(|e| format!("Failed to serialize Soniox context: {}", e))?;
    if context_json.chars().count() > SONIOX_CONTEXT_MAX_CHARS {
        return Err(format!(
            "Soniox context is too long (max {} characters).",
            SONIOX_CONTEXT_MAX_CHARS
        ));
    }

    Ok(Some(context))
}

pub fn resolve_soniox_context(
    profile: Option<&TranscriptionProfile>,
    settings: &AppSettings,
) -> Option<SonioxContext> {
    let (general_json, text, terms) = if let Some(profile) = profile {
        (
            profile.soniox_context_general_json.as_str(),
            profile.soniox_context_text.as_str(),
            profile.soniox_context_terms.as_slice(),
        )
    } else {
        (
            settings.soniox_context_general_json.as_str(),
            settings.soniox_context_text.as_str(),
            settings.soniox_context_terms.as_slice(),
        )
    };

    match build_soniox_context_from_parts(general_json, text, terms) {
        Ok(context) => context,
        Err(err) => {
            warn!("Ignoring invalid Soniox context settings: {}", err);
            None
        }
    }
}

/// PowerShell execution policy for voice commands.
/// Controls script execution permissions.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionPolicy {
    /// Use system default policy (no -ExecutionPolicy flag)
    Default,
    /// Bypass all restrictions (recommended for scripts)
    Bypass,
    /// No restrictions on local scripts, remote scripts require signature
    Unrestricted,
    /// Remote scripts require signature
    RemoteSigned,
}

impl Default for ExecutionPolicy {
    fn default() -> Self {
        ExecutionPolicy::Bypass
    }
}

/// Global default settings for voice command execution.
/// These settings are used for new commands and LLM fallback.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct VoiceCommandDefaults {
    /// Silent execution (hidden window, non-interactive, output captured)
    #[serde(default = "default_true")]
    pub silent: bool,
    /// Skip profile loading (-NoProfile flag)
    #[serde(default)]
    pub no_profile: bool,
    /// Use PowerShell 7 (pwsh) instead of Windows PowerShell 5.1
    #[serde(default)]
    pub use_pwsh: bool,
    /// Execution policy for scripts
    #[serde(default)]
    pub execution_policy: ExecutionPolicy,
}

impl Default for VoiceCommandDefaults {
    fn default() -> Self {
        Self {
            silent: true,
            no_profile: false,
            use_pwsh: false,
            execution_policy: ExecutionPolicy::default(),
        }
    }
}

/// A voice command that triggers a script when the user speaks a matching phrase.
/// Used by the Voice Command Center feature for hands-free automation.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct VoiceCommand {
    /// Unique identifier (e.g., "vc_1704067200000")
    pub id: String,
    /// User-friendly name shown in UI (e.g., "Lock Computer")
    pub name: String,
    /// The trigger phrase to match (e.g., "lock computer", "open browser")
    pub trigger_phrase: String,
    /// The script/command to execute (e.g., "rundll32.exe user32.dll,LockWorkStation")
    pub script: String,
    /// Similarity threshold for fuzzy matching (0.0-1.0, default 0.8)
    #[serde(default = "default_voice_command_threshold")]
    pub similarity_threshold: f64,
    /// Whether this command is enabled
    #[serde(default = "default_true")]
    pub enabled: bool,
    // ==================== Execution Options ====================
    /// Silent execution (hidden window, non-interactive)
    #[serde(default = "default_true")]
    pub silent: bool,
    /// Skip profile loading (-NoProfile flag)
    #[serde(default)]
    pub no_profile: bool,
    /// Use PowerShell 7 (pwsh) instead of Windows PowerShell 5.1
    #[serde(default)]
    pub use_pwsh: bool,
    /// Execution policy (None = inherit from defaults)
    #[serde(default)]
    pub execution_policy: Option<ExecutionPolicy>,
    /// Working directory for this command (None = current directory)
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// Resolved execution options for a voice command.
/// Used when actually executing the command.
#[derive(Debug, Clone)]
pub struct ResolvedExecutionOptions {
    pub silent: bool,
    pub no_profile: bool,
    pub use_pwsh: bool,
    pub execution_policy: ExecutionPolicy,
    pub working_directory: Option<String>,
}

impl VoiceCommand {
    /// Resolves execution options by merging command-level settings with global defaults.
    /// Command-level settings take priority over defaults.
    pub fn resolve_execution_options(
        &self,
        defaults: &VoiceCommandDefaults,
    ) -> ResolvedExecutionOptions {
        ResolvedExecutionOptions {
            silent: self.silent,
            no_profile: self.no_profile,
            use_pwsh: self.use_pwsh,
            // Use command's execution_policy if set, otherwise inherit from defaults
            execution_policy: self.execution_policy.unwrap_or(defaults.execution_policy),
            working_directory: self.working_directory.clone(),
        }
    }
}

impl VoiceCommandDefaults {
    /// Creates ResolvedExecutionOptions from defaults (for LLM fallback commands).
    pub fn to_resolved_options(&self) -> ResolvedExecutionOptions {
        ResolvedExecutionOptions {
            silent: self.silent,
            no_profile: self.no_profile,
            use_pwsh: self.use_pwsh,
            execution_policy: self.execution_policy,
            working_directory: None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendSelectedTextFormat {
    #[default]
    Markdown,
    Json,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendSelectedTextWriteMode {
    #[default]
    CreateNew,
    AppendLast,
    AppendFile,
    OverwriteFile,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendSelectedTextCaptureMode {
    #[default]
    Auto,
    ClipboardCopy,
    Accessibility,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum SendSelectedTextOversizeBehavior {
    #[default]
    Reject,
    Truncate,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct SendSelectedTextPreset {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub format: SendSelectedTextFormat,
    #[serde(default)]
    pub write_mode: SendSelectedTextWriteMode,
    #[serde(default)]
    pub capture_mode: SendSelectedTextCaptureMode,
    #[serde(default)]
    pub destination_directory: String,
    #[serde(default = "default_send_selected_text_filename_template")]
    pub filename_template: String,
    #[serde(default = "default_send_selected_text_content_template")]
    pub content_template: String,
    #[serde(default = "default_send_selected_text_max_chars")]
    pub max_chars: u32,
    #[serde(default)]
    pub oversize_behavior: SendSelectedTextOversizeBehavior,
    #[serde(default = "default_send_selected_text_json_keep_last")]
    pub json_keep_last: u32,
    #[serde(default)]
    pub command_enabled: bool,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub allow_text_variable: bool,
    #[serde(default = "default_true")]
    pub command_silent: bool,
    #[serde(default)]
    pub command_no_profile: bool,
    #[serde(default)]
    pub command_use_pwsh: bool,
    #[serde(default = "default_send_selected_text_execution_policy")]
    pub command_execution_policy: ExecutionPolicy,
    #[serde(default)]
    pub command_working_directory: String,
}

impl Default for SendSelectedTextPreset {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "New Markdown note".to_string(),
            enabled: true,
            format: SendSelectedTextFormat::Markdown,
            write_mode: SendSelectedTextWriteMode::CreateNew,
            capture_mode: SendSelectedTextCaptureMode::Auto,
            destination_directory: String::new(),
            filename_template: default_send_selected_text_filename_template(),
            content_template: default_send_selected_text_content_template(),
            max_chars: default_send_selected_text_max_chars(),
            oversize_behavior: SendSelectedTextOversizeBehavior::Reject,
            json_keep_last: default_send_selected_text_json_keep_last(),
            command_enabled: false,
            command: String::new(),
            allow_text_variable: false,
            command_silent: true,
            command_no_profile: false,
            command_use_pwsh: false,
            command_execution_policy: default_send_selected_text_execution_policy(),
            command_working_directory: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct SendSelectedTextSettings {
    #[serde(default)]
    pub presets: Vec<SendSelectedTextPreset>,
    #[serde(default = "default_send_selected_text_history_limit")]
    pub history_limit: u32,
    #[serde(default = "default_send_selected_text_error_overlay_auto_hide_ms")]
    pub error_overlay_auto_hide_ms: u64,
}

impl Default for SendSelectedTextSettings {
    fn default() -> Self {
        Self {
            presets: Vec::new(),
            history_limit: default_send_selected_text_history_limit(),
            error_overlay_auto_hide_ms: default_send_selected_text_error_overlay_auto_hide_ms(),
        }
    }
}

fn default_send_selected_text_filename_template() -> String {
    "selected-{{date}}-{{time}}.md".to_string()
}

fn default_send_selected_text_content_template() -> String {
    "{{text}}".to_string()
}

fn default_send_selected_text_max_chars() -> u32 {
    100_000
}

fn default_send_selected_text_json_keep_last() -> u32 {
    100
}

fn default_send_selected_text_history_limit() -> u32 {
    200
}

fn default_send_selected_text_error_overlay_auto_hide_ms() -> u64 {
    10_000
}

fn default_send_selected_text_execution_policy() -> ExecutionPolicy {
    ExecutionPolicy::Default
}

/// A text replacement rule that substitutes one text pattern with another.
/// Supports escape sequences for special characters (e.g., \n for newline).
/// Used to automatically fix common misheard phrases or apply consistent formatting.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TextReplacement {
    /// Unique identifier (e.g., "tr_1704067200000")
    pub id: String,
    /// The text pattern to search for (supports escape sequences: \n, \r\n, \t, \\)
    /// If is_regex is true, this is treated as a regular expression pattern.
    pub from: String,
    /// The replacement text (supports escape sequences: \n, \r\n, \t, \\)
    /// For regex replacements, supports $1, $2, etc. for capture groups.
    pub to: String,
    /// Whether this replacement rule is enabled
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Whether the match should be case-sensitive (default: true)
    #[serde(default = "default_true")]
    pub case_sensitive: bool,
    /// Whether the 'from' field is a regular expression (default: false)
    #[serde(default)]
    pub is_regex: bool,
}

/// Processes application-level escape sequences in a text replacement value.
///
/// Malformed Unicode-style escapes are left unchanged in their entirety. This
/// helper is intentionally not applied to regex from patterns, whose
/// backslashes are part of the regex syntax.
pub(crate) fn process_text_replacement_escapes(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();

    while let Some((index, c)) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }

        match chars.peek().copied().map(|(_, ch)| ch) {
            Some('n') => {
                result.push('\n');
                chars.next();
            }
            Some('r') => {
                chars.next();
                let mut lookahead = chars.clone();
                if lookahead.next().map(|(_, ch)| ch) == Some('\\')
                    && lookahead.next().map(|(_, ch)| ch) == Some('n')
                {
                    result.push_str("\r\n");
                    chars.next();
                    chars.next();
                } else {
                    result.push('\r');
                }
            }
            Some('t') => {
                result.push('\t');
                chars.next();
            }
            Some('\\') => {
                result.push('\\');
                chars.next();
            }
            Some('u') => {
                // Validate the full candidate before advancing the real iterator.
                let mut candidate = chars.clone();
                let is_unicode_candidate = candidate.next().map(|(_, ch)| ch) == Some('u')
                    && candidate.next().map(|(_, ch)| ch) == Some('{');

                if is_unicode_candidate {
                    let mut hex = String::new();
                    let mut valid = true;
                    let mut closing_end = None;

                    while let Some((_, ch)) = candidate.next() {
                        if ch == '}' {
                            closing_end = Some(
                                candidate
                                    .peek()
                                    .map(|&(next_index, _)| next_index)
                                    .unwrap_or(s.len()),
                            );
                            break;
                        }
                        if valid {
                            if !ch.is_ascii_hexdigit() || hex.len() >= 6 {
                                valid = false;
                            } else {
                                hex.push(ch);
                            }
                        }
                    }

                    match closing_end {
                        Some(end) => {
                            if valid && !hex.is_empty() {
                                if let Some(unicode_char) = u32::from_str_radix(&hex, 16)
                                    .ok()
                                    .and_then(char::from_u32)
                                {
                                    result.push(unicode_char);
                                    chars = candidate;
                                    continue;
                                }
                            }

                            result.push_str(&s[index..end]);
                            chars = candidate;
                            continue;
                        }
                        None => {
                            result.push_str(&s[index..]);
                            break;
                        }
                    }
                }

                // A braced candidate was not found, so retain ordinary unknown-escape behavior.
                result.push('\\');
            }
            _ => {
                // Keep the backslash if this is not a recognized escape.
                result.push('\\');
            }
        }
    }

    result
}

impl TextReplacement {
    /// Applies this replacement rule to the given text.
    /// Returns the text with all occurrences of `from` replaced with `to`.
    pub fn apply(&self, text: &str) -> String {
        if !self.enabled || self.from.is_empty() {
            return text.to_string();
        }

        let to_processed = process_text_replacement_escapes(&self.to);

        if self.is_regex {
            // Regex mode
            let pattern = if self.case_sensitive {
                self.from.clone()
            } else {
                format!("(?i){}", self.from)
            };

            match regex::Regex::new(&pattern) {
                Ok(re) => re.replace_all(text, to_processed.as_str()).to_string(),
                Err(e) => {
                    log::warn!(
                        "Invalid regex pattern '{}' in text replacement: {}",
                        self.from,
                        e
                    );
                    text.to_string()
                }
            }
        } else {
            // Plain text mode
            let from_processed = process_text_replacement_escapes(&self.from);

            if self.case_sensitive {
                text.replace(&from_processed, &to_processed)
            } else {
                // Case-insensitive plain text replacement with Unicode-safe indexing
                replace_case_insensitive_literal(text, &from_processed, &to_processed)
            }
        }
    }
}

fn replace_case_insensitive_literal(text: &str, from: &str, to: &str) -> String {
    if from.is_empty() {
        return text.to_string();
    }

    let pattern = format!("(?i){}", regex::escape(from));
    match regex::Regex::new(&pattern) {
        Ok(re) => re.replace_all(text, regex::NoExpand(to)).into_owned(),
        Err(err) => {
            warn!(
                "Failed to build case-insensitive replacement regex for '{}': {}",
                from, err
            );
            text.to_string()
        }
    }
}

/// Applies all enabled text replacement rules to the given text.
pub fn apply_text_replacements(text: &str, replacements: &[TextReplacement]) -> String {
    walk_text_replacements(text, replacements, |_, _, _, _| {})
}

/// Runs the same ordered replacement pass while optionally observing each rule.
pub(crate) fn walk_text_replacements(
    text: &str,
    replacements: &[TextReplacement],
    mut observe: impl FnMut(usize, &TextReplacement, &str, &str),
) -> String {
    let mut result = text.to_string();
    for (index, replacement) in replacements.iter().enumerate() {
        if replacement.enabled {
            let next = replacement.apply(&result);
            observe(index, replacement, &result, &next);
            result = next;
        }
    }
    result
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsProvider {
    Soniox,
    Deepgram,
    #[serde(rename = "openai")]
    OpenAi,
    Murf,
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    Cartesia,
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    Edge,
    LocalQwen,
    LocalKokoro,
    Windows,
}

pub(crate) const DEFAULT_TTS_SONIOX_VOICE: &str = "Maya";
pub(crate) const DEFAULT_TTS_DEEPGRAM_MODEL: &str = "flux-kit-en";
pub(crate) const DEFAULT_TTS_OPENAI_VOICE: &str = "marin";
pub(crate) const DEFAULT_TTS_OPENAI_COMPATIBLE_BASE_URL: &str = "https://api.openai.com/v1";
pub(crate) const DEFAULT_TTS_OPENAI_COMPATIBLE_MODEL: &str = "tts-1";
pub(crate) const DEFAULT_TTS_OPENAI_COMPATIBLE_VOICE: &str = "alloy";
pub(crate) const DEFAULT_TTS_MURF_VOICE: &str = "Gordon";
pub(crate) const DEFAULT_TTS_MURF_GEN2_VOICE: &str = "en-US-natalie";
pub(crate) const DEFAULT_TTS_ELEVENLABS_MODEL: &str = "eleven_flash_v2_5";

pub(crate) fn elevenlabs_supports_speed(model: &str) -> bool {
    !matches!(model, "eleven_v3" | "eleven_v4_turbo")
}

pub(crate) fn elevenlabs_supports_style(model: &str) -> bool {
    model != "eleven_v4_turbo"
}

pub(crate) fn elevenlabs_supports_speaker_boost(model: &str) -> bool {
    !matches!(model, "eleven_v3" | "eleven_v4_turbo")
}
pub(crate) const DEFAULT_TTS_ELEVENLABS_VOICE: &str = "JBFqnCBsd6RMkjVDRZzb";
pub(crate) const DEFAULT_TTS_CARTESIA_VOICE: &str =
    "f786b574-daa5-4673-aa0c-cbe3e8534c02";
const DEFAULT_TTS_SYNTHESIS_PRESET_SEED_VERSION: u8 = 4;
// Deepgram recommends requests close to its 2,000-character maximum when
// chunking long input: https://developers.deepgram.com/docs/text-to-speech-latency
const DEEPGRAM_RECOMMENDED_INTERACTIVE_TARGET_CHARS: u32 = 2_000;
// ElevenLabs recommends requests below 1,000 characters for low latency. Keep
// the target on the UI's 50-character step: https://elevenlabs.io/text-to-speech-api
const ELEVENLABS_RECOMMENDED_INTERACTIVE_TARGET_CHARS: u32 = 950;

impl Default for TtsProvider {
    fn default() -> Self {
        Self::Soniox
    }
}

impl TtsProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Soniox => "soniox",
            Self::Deepgram => "deepgram",
            Self::OpenAi => "openai",
            Self::Murf => "murf",
            Self::ElevenLabs => "elevenlabs",
            Self::Cartesia => "cartesia",
            Self::OpenAiCompatible => "openai_compatible",
            Self::Edge => "edge",
            Self::LocalQwen => "local_qwen",
            Self::LocalKokoro => "local_kokoro",
            Self::Windows => "windows",
        }
    }

    /// Provider-documented request size guidance for latency-sensitive TTS.
    /// Providers without a numeric recommendation retain the user setting.
    pub const fn recommended_interactive_target_chars(self) -> Option<u32> {
        match self {
            Self::Deepgram => Some(DEEPGRAM_RECOMMENDED_INTERACTIVE_TARGET_CHARS),
            Self::ElevenLabs => Some(ELEVENLABS_RECOMMENDED_INTERACTIVE_TARGET_CHARS),
            _ => None,
        }
    }

    pub fn requires_api_key(self) -> bool {
        matches!(
            self,
            Self::Soniox
                | Self::Deepgram
                | Self::OpenAi
                | Self::OpenAiCompatible
                | Self::Murf
                | Self::ElevenLabs
                | Self::Cartesia
        )
    }

    pub fn requires_paid_confirmation(self) -> bool {
        matches!(
            self,
            Self::Soniox
                | Self::Deepgram
                | Self::OpenAi
                | Self::Murf
                | Self::ElevenLabs
                | Self::Cartesia
        )
    }

    pub fn supports_instructions(self, model: &str) -> bool {
        self == Self::OpenAi
            && (model.trim().is_empty() || model.trim().starts_with("gpt-4o-mini-tts"))
    }

    pub fn is_local_or_system(self) -> bool {
        matches!(self, Self::LocalQwen | Self::LocalKokoro | Self::Windows)
    }

    #[allow(dead_code)] // Used by the next downloadable provider registry slice.
    pub fn supports_downloadable_local_runtime(self) -> bool {
        matches!(self, Self::LocalQwen | Self::LocalKokoro)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ElevenLabsTextNormalization {
    Auto,
    On,
    Off,
}

impl Default for ElevenLabsTextNormalization {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsPlaybackEffect {
    None,
    Radio,
    Retro,
}

impl Default for TtsPlaybackEffect {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsKeySource {
    Shared,
    Separate,
}

impl Default for TtsKeySource {
    fn default() -> Self {
        Self::Shared
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsOutputFormat {
    #[serde(rename = "mp3")]
    Mp3,
    Opus,
    Wav,
}

impl Default for TtsOutputFormat {
    fn default() -> Self {
        Self::Mp3
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsPromptPreset {
    pub id: String,
    pub name: String,
    pub instructions: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsOperationScope {
    Interactive,
    File,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsSynthesisConfig {
    pub provider: TtsProvider,
    pub model: String,
    pub voice: String,
    pub language: String,
    #[serde(default = "default_tts_openai_compatible_base_url")]
    pub openai_compatible_base_url: String,
    #[serde(default)]
    pub openai_compatible_allow_insecure_http: bool,
    #[serde(default = "default_tts_speed")]
    pub speed: f32,
    #[serde(default = "default_tts_murf_rate")]
    pub murf_rate: i8,
    #[serde(default = "default_tts_murf_pitch")]
    pub murf_pitch: i8,
    #[serde(default = "default_tts_murf_variation")]
    pub murf_variation: u8,
    #[serde(default)]
    pub murf_style: Option<String>,
    #[serde(default = "default_tts_elevenlabs_stability")]
    pub elevenlabs_stability: f32,
    #[serde(default = "default_tts_elevenlabs_similarity_boost")]
    pub elevenlabs_similarity_boost: f32,
    #[serde(default = "default_tts_elevenlabs_style")]
    pub elevenlabs_style: f32,
    #[serde(default = "default_true")]
    pub elevenlabs_use_speaker_boost: bool,
    #[serde(default)]
    pub elevenlabs_apply_text_normalization: ElevenLabsTextNormalization,
    #[serde(default)]
    pub cartesia_emotion: Option<String>,
    #[serde(default = "default_tts_cartesia_volume")]
    pub cartesia_volume: f32,
    #[serde(default)]
    pub voice_instructions: String,
    #[serde(default)]
    pub voice_prompt_preset_id: String,
    #[serde(default = "default_true")]
    pub preprocessing_enabled: bool,
    #[serde(default)]
    pub preprocessing_rules: Vec<TextReplacement>,
    #[serde(default = "default_tts_interactive_target_chars")]
    pub target_chars: u32,
    #[serde(default = "default_tts_retry_count")]
    pub retry_count: u8,
    #[serde(default = "default_tts_retry_base_delay_ms")]
    pub retry_base_delay_ms: u32,
    #[serde(default = "default_tts_inter_chunk_pause_ms")]
    pub inter_chunk_pause_ms: u32,
    #[serde(default = "default_tts_paragraph_pause_ms")]
    pub paragraph_pause_ms: u32,
}

impl TtsSynthesisConfig {
    pub fn model_key(&self) -> String {
        tts_model_key(
            self.provider,
            &self.model,
            &self.openai_compatible_base_url,
        )
    }

    pub fn from_settings(settings: &TtsSettings, scope: TtsOperationScope) -> Self {
        let (model, voice, language) = match settings.provider {
            TtsProvider::Soniox => (
                settings.soniox_model.clone(),
                settings.soniox_voice.clone(),
                settings.soniox_language.clone(),
            ),
            TtsProvider::Deepgram => (
                settings.deepgram_model.clone(),
                settings.deepgram_model.clone(),
                String::new(),
            ),
            TtsProvider::OpenAi => (
                settings.openai_model.clone(),
                settings.openai_voice.clone(),
                String::new(),
            ),
            TtsProvider::OpenAiCompatible => (
                settings.openai_compatible_model.clone(),
                settings.openai_compatible_voice.clone(),
                String::new(),
            ),
            TtsProvider::Murf => (
                settings.murf_model.clone(),
                settings.murf_voice.clone(),
                settings.murf_language.clone(),
            ),
            TtsProvider::ElevenLabs => (
                settings.elevenlabs_model.clone(),
                settings.elevenlabs_voice.clone(),
                settings.elevenlabs_language.clone(),
            ),
            TtsProvider::Cartesia => (
                settings.cartesia_model.clone(),
                settings.cartesia_voice.clone(),
                settings.cartesia_language.clone(),
            ),
            TtsProvider::Edge => (
                "microsoft-edge-read-aloud".to_string(),
                settings.edge_voice.clone(),
                settings.edge_voice_language.clone(),
            ),
            TtsProvider::LocalQwen => (
                "qwen3-tts-12hz-0.6b-customvoice".to_string(),
                settings.local_qwen_voice.clone(),
                settings.local_qwen_language.clone(),
            ),
            TtsProvider::LocalKokoro => (
                "kokoro-82m".to_string(),
                settings.local_kokoro_voice.clone(),
                settings.local_kokoro_language.clone(),
            ),
            TtsProvider::Windows => (
                "windows.media.speechsynthesis".to_string(),
                settings.windows_voice_id.clone(),
                settings.windows_voice_language.clone(),
            ),
        };
        let target_chars = match scope {
            TtsOperationScope::Interactive => settings.interactive_target_chars,
            TtsOperationScope::File => settings.file_target_chars,
        };
        Self {
            provider: settings.provider,
            model,
            voice,
            language,
            openai_compatible_base_url: settings.openai_compatible_base_url.clone(),
            openai_compatible_allow_insecure_http: settings.openai_compatible_allow_insecure_http,
            speed: settings.speed,
            murf_rate: settings.murf_rate,
            murf_pitch: settings.murf_pitch,
            murf_variation: settings.murf_variation,
            murf_style: settings.murf_style.clone(),
            elevenlabs_stability: settings.elevenlabs_stability,
            elevenlabs_similarity_boost: settings.elevenlabs_similarity_boost,
            elevenlabs_style: settings.elevenlabs_style,
            elevenlabs_use_speaker_boost: settings.elevenlabs_use_speaker_boost,
            elevenlabs_apply_text_normalization: settings
                .elevenlabs_apply_text_normalization,
            cartesia_emotion: settings.cartesia_emotion.clone(),
            cartesia_volume: settings.cartesia_volume,
            voice_instructions: settings.openai_instructions.clone(),
            voice_prompt_preset_id: settings.selected_prompt_id.clone(),
            preprocessing_enabled: settings.preprocessing_enabled,
            preprocessing_rules: settings.preprocessing_rules.clone(),
            target_chars,
            retry_count: settings.retry_count,
            retry_base_delay_ms: settings.retry_base_delay_ms,
            inter_chunk_pause_ms: settings.inter_chunk_pause_ms,
            paragraph_pause_ms: settings.paragraph_pause_ms,
        }
    }

    pub fn apply_to(&self, settings: &mut TtsSettings, scope: TtsOperationScope) {
        settings.provider = self.provider;
        match self.provider {
            TtsProvider::Soniox => {
                settings.soniox_model = self.model.clone();
                settings.soniox_voice = self.voice.clone();
                settings.soniox_language = self.language.clone();
            }
            TtsProvider::Deepgram => {
                settings.deepgram_model = self.model.clone();
            }
            TtsProvider::OpenAi => {
                settings.openai_model = self.model.clone();
                settings.openai_voice = self.voice.clone();
            }
            TtsProvider::OpenAiCompatible => {
                settings.openai_compatible_model = self.model.clone();
                settings.openai_compatible_voice = self.voice.clone();
                settings.openai_compatible_base_url = self.openai_compatible_base_url.clone();
                settings.openai_compatible_allow_insecure_http = self.openai_compatible_allow_insecure_http;
            }
            TtsProvider::Murf => {
                settings.murf_model = self.model.clone();
                settings.murf_voice = self.voice.clone();
                settings.murf_language = self.language.clone();
                settings.murf_rate = self.murf_rate;
                settings.murf_pitch = self.murf_pitch;
                settings.murf_variation = self.murf_variation;
                settings.murf_style = self.murf_style.clone();
            }
            TtsProvider::ElevenLabs => {
                settings.elevenlabs_model = self.model.clone();
                settings.elevenlabs_voice = self.voice.clone();
                settings.elevenlabs_language = self.language.clone();
                settings.elevenlabs_stability = self.elevenlabs_stability;
                settings.elevenlabs_similarity_boost = self.elevenlabs_similarity_boost;
                settings.elevenlabs_style = self.elevenlabs_style;
                settings.elevenlabs_use_speaker_boost = self.elevenlabs_use_speaker_boost;
                settings.elevenlabs_apply_text_normalization =
                    self.elevenlabs_apply_text_normalization;
            }
            TtsProvider::Cartesia => {
                settings.cartesia_model = self.model.clone();
                settings.cartesia_voice = self.voice.clone();
                settings.cartesia_language = self.language.clone();
                settings.cartesia_emotion = self.cartesia_emotion.clone();
                settings.cartesia_volume = self.cartesia_volume;
            }
            TtsProvider::Edge => {
                settings.edge_voice = self.voice.clone();
                settings.edge_voice_language = self.language.clone();
            }
            TtsProvider::LocalQwen => {
                settings.local_qwen_voice = self.voice.clone();
                settings.local_qwen_language = self.language.clone();
            }
            TtsProvider::LocalKokoro => {
                settings.local_kokoro_voice = self.voice.clone();
                settings.local_kokoro_language = self.language.clone();
            }
            TtsProvider::Windows => {
                settings.windows_voice_id = self.voice.clone();
                settings.windows_voice_language = self.language.clone();
            }
        }
        settings.speed = if self.provider == TtsProvider::Murf
            || (self.provider == TtsProvider::ElevenLabs && !elevenlabs_supports_speed(&self.model))
        {
            1.0
        } else {
            self.speed
        };
        settings.openai_instructions = self.voice_instructions.clone();
        settings.selected_prompt_id = self.voice_prompt_preset_id.clone();
        settings.preprocessing_enabled = self.preprocessing_enabled;
        settings.preprocessing_rules = self.preprocessing_rules.clone();
        match scope {
            TtsOperationScope::Interactive => {
                settings.interactive_target_chars = self.target_chars;
            }
            TtsOperationScope::File => {
                settings.file_target_chars = self.target_chars;
            }
        }
        settings.retry_count = self.retry_count;
        settings.retry_base_delay_ms = self.retry_base_delay_ms;
        settings.inter_chunk_pause_ms = self.inter_chunk_pause_ms;
        settings.paragraph_pause_ms = self.paragraph_pause_ms;
    }

    fn normalize_legacy_openai_tts1_voice(&mut self) {
        if self.provider == TtsProvider::OpenAi {
            self.voice =
                crate::managers::tts::normalize_openai_tts_voice(&self.model, &self.voice);
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsModelSynthesisSettings {
    pub model_key: String,
    pub config: TtsSynthesisConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsProviderModelSelection {
    pub provider: TtsProvider,
    pub model_key: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, Type)]
pub struct TtsScopeSynthesisSettings {
    #[serde(default)]
    pub active_model_key: String,
    #[serde(default)]
    pub selected_preset_id: String,
    #[serde(default)]
    pub models: Vec<TtsModelSynthesisSettings>,
    #[serde(default)]
    pub active_models_by_provider: Vec<TtsProviderModelSelection>,
    #[serde(default)]
    pub initialized_providers: Vec<TtsProvider>,
}

impl TtsScopeSynthesisSettings {
    fn active_config(&self) -> Option<&TtsSynthesisConfig> {
        self.models
            .iter()
            .find(|entry| entry.model_key == self.active_model_key)
            .map(|entry| &entry.config)
    }

    fn mark_provider_initialized(&mut self, provider: TtsProvider) {
        if !self.initialized_providers.contains(&provider) {
            self.initialized_providers.push(provider);
        }
    }

    fn remember_active_model(&mut self, provider: TtsProvider, model_key: &str) {
        if let Some(selection) = self
            .active_models_by_provider
            .iter_mut()
            .find(|selection| selection.provider == provider)
        {
            selection.model_key = model_key.to_string();
        } else {
            self.active_models_by_provider
                .push(TtsProviderModelSelection {
                    provider,
                    model_key: model_key.to_string(),
                });
        }
    }

    fn upsert(&mut self, config: TtsSynthesisConfig) {
        self.normalize_provider_memories();
        let provider = config.provider;
        let model_key = config.model_key();
        if let Some(existing) = self
            .models
            .iter_mut()
            .find(|entry| entry.model_key == model_key)
        {
            existing.config = config;
        } else {
            self.models.push(TtsModelSynthesisSettings {
                model_key: model_key.clone(),
                config,
            });
        }
        self.active_model_key = model_key;
        let active_model_key = self.active_model_key.clone();
        self.remember_active_model(provider, &active_model_key);
        self.mark_provider_initialized(provider);
    }

    pub(crate) fn normalize_provider_memories(&mut self) {
        let previous_active_model_key = self.active_model_key.clone();
        let mut exact_key_migrations = Vec::with_capacity(self.models.len());
        let mut legacy_key_migrations = Vec::with_capacity(self.models.len());
        for entry in &mut self.models {
            let previous_model_key = entry.model_key.clone();
            let model_key = entry.config.model_key();
            exact_key_migrations.push((
                entry.config.provider,
                previous_model_key,
                model_key.clone(),
            ));
            legacy_key_migrations.push((
                entry.config.provider,
                legacy_tts_model_key(entry.config.provider, &entry.config.model),
                model_key.clone(),
            ));
            entry.model_key = model_key;
        }
        let mut model_keys = std::collections::HashSet::new();
        self.models
            .retain(|entry| model_keys.insert(entry.model_key.clone()));

        let migrated_key = |provider: Option<TtsProvider>, previous_key: &str| {
            exact_key_migrations
                .iter()
                .rev()
                .find(|(candidate_provider, old_key, _)| {
                    provider.map_or(true, |expected| expected == *candidate_provider)
                        && old_key == previous_key
                })
                .or_else(|| {
                    legacy_key_migrations
                        .iter()
                        .rev()
                        .find(|(candidate_provider, legacy_key, _)| {
                            provider.map_or(true, |expected| expected == *candidate_provider)
                                && legacy_key == previous_key
                        })
                })
                .map(|(_, _, new_key)| new_key.clone())
        };

        if let Some(model_key) = migrated_key(None, &previous_active_model_key) {
            self.active_model_key = model_key;
        }
        for selection in &mut self.active_models_by_provider {
            if let Some(model_key) = migrated_key(Some(selection.provider), &selection.model_key) {
                selection.model_key = model_key;
            }
        }

        let valid_selection = |selection: &TtsProviderModelSelection,
                               models: &[TtsModelSynthesisSettings]| {
            models.iter().any(|entry| {
                entry.model_key == selection.model_key
                    && entry.config.provider == selection.provider
            })
        };
        let mut remembered_providers = std::collections::HashSet::new();
        let models = &self.models;
        self.active_models_by_provider.retain(|selection| {
            valid_selection(selection, models)
                && remembered_providers.insert(selection.provider.as_str())
        });

        let active = self
            .models
            .iter()
            .find(|entry| entry.model_key == self.active_model_key)
            .map(|entry| (entry.config.provider, entry.model_key.clone()));
        if let Some((provider, model_key)) = active {
            self.remember_active_model(provider, &model_key);
        } else if let Some(entry) = self.models.last() {
            let provider = entry.config.provider;
            let model_key = entry.model_key.clone();
            self.active_model_key = model_key.clone();
            self.remember_active_model(provider, &model_key);
        }

        let model_providers = self
            .models
            .iter()
            .map(|entry| entry.config.provider)
            .collect::<Vec<_>>();
        let mut initialized = Vec::new();
        for provider in self
            .initialized_providers
            .iter()
            .copied()
            .chain(model_providers)
        {
            if !initialized.contains(&provider) {
                initialized.push(provider);
            }
        }
        self.initialized_providers = initialized;
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsSynthesisPreset {
    pub id: String,
    pub name: String,
    pub config: TtsSynthesisConfig,
}

fn builtin_tts_synthesis_preset(
    id: &str,
    name: &str,
    provider: TtsProvider,
    model: &str,
    voice: &str,
    language: &str,
    speed: f32,
) -> TtsSynthesisPreset {
    TtsSynthesisPreset {
        id: id.to_string(),
        name: name.to_string(),
        config: TtsSynthesisConfig {
            provider,
            model: model.to_string(),
            voice: voice.to_string(),
            language: language.to_string(),
            openai_compatible_base_url: default_tts_openai_compatible_base_url(),
            openai_compatible_allow_insecure_http: false,
            speed,
            murf_rate: default_tts_murf_rate(),
            murf_pitch: default_tts_murf_pitch(),
            murf_variation: default_tts_murf_variation(),
            murf_style: None,
            elevenlabs_stability: default_tts_elevenlabs_stability(),
            elevenlabs_similarity_boost: default_tts_elevenlabs_similarity_boost(),
            elevenlabs_style: default_tts_elevenlabs_style(),
            elevenlabs_use_speaker_boost: true,
            elevenlabs_apply_text_normalization: ElevenLabsTextNormalization::Auto,
            cartesia_emotion: None,
            cartesia_volume: default_tts_cartesia_volume(),
            voice_instructions: String::new(),
            voice_prompt_preset_id: String::new(),
            preprocessing_enabled: true,
            preprocessing_rules: Vec::new(),
            target_chars: provider
                .recommended_interactive_target_chars()
                .unwrap_or_else(default_tts_interactive_target_chars),
            retry_count: default_tts_retry_count(),
            retry_base_delay_ms: default_tts_retry_base_delay_ms(),
            inter_chunk_pause_ms: default_tts_inter_chunk_pause_ms(),
            paragraph_pause_ms: default_tts_paragraph_pause_ms(),
        },
    }
}

/// Document-aware starter presets for every provider. Keep the catalog values
/// aligned with the provider documentation linked in
/// `src/lib/tts/ttsProviderMetadata.ts` and with the local runtime catalogs.
/// These are seeded once by `ensure_default_tts_synthesis_presets`; the seed
/// marker is deliberately separate so deleting a preset is permanent.
fn default_tts_synthesis_presets() -> Vec<TtsSynthesisPreset> {
    vec![
        builtin_tts_synthesis_preset(
            "builtin_tts_soniox_maya",
            "Soniox — Maya",
            TtsProvider::Soniox,
            "tts-rt-v2",
            "Maya",
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_soniox_daniel",
            "Soniox — Daniel",
            TtsProvider::Soniox,
            "tts-rt-v2",
            "Daniel",
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_deepgram_flux_kit",
            "Deepgram Flux — Kit (Recommended)",
            TtsProvider::Deepgram,
            DEFAULT_TTS_DEEPGRAM_MODEL,
            DEFAULT_TTS_DEEPGRAM_MODEL,
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_deepgram_thalia",
            "Deepgram — Thalia (Clear)",
            TtsProvider::Deepgram,
            "aura-2-thalia-en",
            "aura-2-thalia-en",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_deepgram_arcas",
            "Deepgram — Arcas (Smooth)",
            TtsProvider::Deepgram,
            "aura-2-arcas-en",
            "aura-2-arcas-en",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_openai_marin",
            "OpenAI — Marin (Recommended)",
            TtsProvider::OpenAi,
            "gpt-4o-mini-tts",
            "marin",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_openai_cedar",
            "OpenAI — Cedar (Recommended)",
            TtsProvider::OpenAi,
            "gpt-4o-mini-tts",
            "cedar",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_openai_compatible_custom",
            "OpenAI-compatible — Custom (Default)",
            TtsProvider::OpenAiCompatible,
            "tts-1",
            "alloy",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_murf_falcon2",
            "Murf AI — Falcon 2.1 (Recommended)",
            TtsProvider::Murf,
            "falcon-2.1",
            DEFAULT_TTS_MURF_VOICE,
            "en-US",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_murf_gen2_natural",
            "Murf AI — Gen2 (Natural)",
            TtsProvider::Murf,
            "gen2",
            DEFAULT_TTS_MURF_GEN2_VOICE,
            "en-US",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_elevenlabs_flash_v2_5",
            "ElevenLabs — Flash v2.5 (Interactive)",
            TtsProvider::ElevenLabs,
            "eleven_flash_v2_5",
            DEFAULT_TTS_ELEVENLABS_VOICE,
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_elevenlabs_v4_turbo",
            "ElevenLabs — Eleven v4 Turbo (Fast, Expressive)",
            TtsProvider::ElevenLabs,
            "eleven_v4_turbo",
            DEFAULT_TTS_ELEVENLABS_VOICE,
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_elevenlabs_multilingual_v2",
            "ElevenLabs — Multilingual v2 (Long-form)",
            TtsProvider::ElevenLabs,
            "eleven_multilingual_v2",
            DEFAULT_TTS_ELEVENLABS_VOICE,
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_elevenlabs_v3_expressive",
            "ElevenLabs — Eleven v3 (Expressive)",
            TtsProvider::ElevenLabs,
            "eleven_v3",
            DEFAULT_TTS_ELEVENLABS_VOICE,
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_cartesia_sonic_3_5",
            "Cartesia — Sonic 3.6 (Recommended)",
            TtsProvider::Cartesia,
            "sonic-3.6",
            DEFAULT_TTS_CARTESIA_VOICE,
            "en",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_edge_aria",
            "Microsoft Read Aloud (unofficial) — Aria",
            TtsProvider::Edge,
            "microsoft-edge-read-aloud",
            "en-US-AriaNeural",
            "en-US",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_edge_guy",
            "Microsoft Read Aloud (unofficial) — Guy",
            TtsProvider::Edge,
            "microsoft-edge-read-aloud",
            "en-US-GuyNeural",
            "en-US",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_qwen_ryan",
            "Qwen3-TTS — Ryan (English)",
            TtsProvider::LocalQwen,
            "qwen3-tts-12hz-0.6b-customvoice",
            "Ryan",
            "English",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_qwen_aiden",
            "Qwen3-TTS — Aiden (English)",
            TtsProvider::LocalQwen,
            "qwen3-tts-12hz-0.6b-customvoice",
            "Aiden",
            "English",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_kokoro_maple",
            "Kokoro — Maple (English)",
            TtsProvider::LocalKokoro,
            "kokoro-82m",
            "af_maple",
            "English",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_kokoro_sol",
            "Kokoro — Sol (English)",
            TtsProvider::LocalKokoro,
            "kokoro-82m",
            "af_sol",
            "English",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_windows_default",
            "Windows — System Default",
            TtsProvider::Windows,
            "windows.media.speechsynthesis",
            "",
            "",
            1.0,
        ),
        builtin_tts_synthesis_preset(
            "builtin_tts_windows_default_slow",
            "Windows — System Default (Slower)",
            TtsProvider::Windows,
            "windows.media.speechsynthesis",
            "",
            "",
            0.9,
        ),
    ]
}

fn recommended_tts_synthesis_preset(
    provider: TtsProvider,
    scope: TtsOperationScope,
) -> Option<TtsSynthesisPreset> {
    default_tts_synthesis_presets()
        .into_iter()
        .find(|preset| {
            preset.config.provider == provider
                && (provider != TtsProvider::ElevenLabs
                    || match scope {
                        TtsOperationScope::Interactive => {
                            preset.config.model == "eleven_flash_v2_5"
                        }
                        TtsOperationScope::File => {
                            preset.config.model == "eleven_multilingual_v2"
                        }
                    })
        })
}

fn legacy_tts_model_key(provider: TtsProvider, model: &str) -> String {
    format!("{}:{}", provider.as_str(), model.trim())
}

pub fn tts_model_key(
    provider: TtsProvider,
    model: &str,
    openai_compatible_base_url: &str,
) -> String {
    if provider != TtsProvider::OpenAiCompatible {
        return legacy_tts_model_key(provider, model);
    }

    let normalized_endpoint = crate::url_security::validate_openai_compatible_tts_base_url(
        openai_compatible_base_url,
        true,
    )
    .unwrap_or_else(|_| {
        openai_compatible_base_url
            .trim()
            .trim_end_matches('/')
            .to_string()
    });
    format!(
        "{}:{}:{}:{}",
        provider.as_str(),
        normalized_endpoint.chars().count(),
        normalized_endpoint,
        model.trim()
    )
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TtsLlmScope {
    Interactive,
    File,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsLlmPreprocessingSettings {
    #[serde(default)]
    pub interactive_enabled: bool,
    #[serde(default)]
    pub file_enabled: bool,
    #[serde(default = "default_tts_llm_provider_id")]
    pub provider_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub key_source: TtsKeySource,
    /// Providers with a key chosen for the cleanup itself while `key_source` is shared.
    #[serde(default)]
    pub own_key_providers: Vec<String>,
    /// Key source of the custom server. `None` follows `key_source`.
    #[serde(default)]
    pub custom_key_source: Option<TtsKeySource>,
    #[serde(default)]
    pub custom_base_url: String,
    #[serde(default)]
    pub custom_allow_insecure_http: bool,
    #[serde(default)]
    pub reasoning_enabled: bool,
    #[serde(default = "default_reasoning_budget")]
    pub reasoning_budget: u32,
    #[serde(default = "default_tts_llm_chunk_target_chars")]
    pub chunk_target_chars: u32,
    #[serde(default = "default_tts_llm_retry_count")]
    pub retry_count: u8,
    #[serde(default = "default_tts_llm_retry_base_delay_ms")]
    pub retry_base_delay_ms: u32,
    #[serde(default = "default_tts_llm_request_timeout_seconds")]
    pub request_timeout_seconds: u32,
    #[serde(default = "default_tts_llm_interactive_prompts")]
    pub interactive_prompts: Vec<LLMPrompt>,
    #[serde(default = "default_tts_llm_interactive_selected_prompt_id")]
    pub interactive_selected_prompt_id: String,
    #[serde(default = "default_tts_llm_file_prompts")]
    pub file_prompts: Vec<LLMPrompt>,
    #[serde(default = "default_tts_llm_file_selected_prompt_id")]
    pub file_selected_prompt_id: String,
    #[serde(default = "default_true")]
    pub section_collapsed: bool,
    #[serde(default = "default_true")]
    pub benchmark_collapsed: bool,
    #[serde(default = "default_tts_llm_interactive_benchmark_text")]
    pub interactive_benchmark_text: String,
    #[serde(default = "default_tts_llm_file_benchmark_text")]
    pub file_benchmark_text: String,
    #[serde(default)]
    pub interactive_benchmark_log: Vec<LlmPostProcessBenchmarkResult>,
    #[serde(default)]
    pub file_benchmark_log: Vec<LlmPostProcessBenchmarkResult>,
}

impl TtsLlmPreprocessingSettings {
    /// Whether the cleanup has a key of its own for `provider` instead of the
    /// one of post-processing.
    pub fn uses_own_key(&self, provider: &str) -> bool {
        if provider == "custom" {
            return self.custom_key_source.unwrap_or(self.key_source) == TtsKeySource::Separate;
        }
        self.key_source == TtsKeySource::Separate
            || self.own_key_providers.iter().any(|own| own == provider)
    }
}

impl Default for TtsLlmPreprocessingSettings {
    fn default() -> Self {
        Self {
            interactive_enabled: false,
            file_enabled: false,
            provider_id: default_tts_llm_provider_id(),
            model: String::new(),
            key_source: TtsKeySource::Shared,
            own_key_providers: Vec::new(),
            custom_key_source: None,
            custom_base_url: String::new(),
            custom_allow_insecure_http: false,
            reasoning_enabled: false,
            reasoning_budget: default_reasoning_budget(),
            chunk_target_chars: default_tts_llm_chunk_target_chars(),
            retry_count: default_tts_llm_retry_count(),
            retry_base_delay_ms: default_tts_llm_retry_base_delay_ms(),
            request_timeout_seconds: default_tts_llm_request_timeout_seconds(),
            interactive_prompts: default_tts_llm_interactive_prompts(),
            interactive_selected_prompt_id: default_tts_llm_interactive_selected_prompt_id(),
            file_prompts: default_tts_llm_file_prompts(),
            file_selected_prompt_id: default_tts_llm_file_selected_prompt_id(),
            section_collapsed: true,
            benchmark_collapsed: true,
            interactive_benchmark_text: default_tts_llm_interactive_benchmark_text(),
            file_benchmark_text: default_tts_llm_file_benchmark_text(),
            interactive_benchmark_log: Vec::new(),
            file_benchmark_log: Vec::new(),
        }
    }
}

/// Text-to-Speech configuration with separate Interactive and File Operations
/// synthesis profiles plus a shared named-preset catalog.
///
/// API secrets are deliberately excluded and live in Windows Credential Manager.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct TtsSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub provider: TtsProvider,
    #[serde(default)]
    pub soniox_key_source: TtsKeySource,
    #[serde(default)]
    pub deepgram_key_source: TtsKeySource,
    #[serde(default)]
    pub openai_key_source: TtsKeySource,
    #[serde(default = "default_tts_separate_key_source")]
    pub openai_compatible_key_source: TtsKeySource,
    #[serde(default = "default_tts_separate_key_source")]
    pub murf_key_source: TtsKeySource,
    #[serde(default = "default_tts_separate_key_source")]
    pub elevenlabs_key_source: TtsKeySource,
    #[serde(default = "default_tts_separate_key_source")]
    pub cartesia_key_source: TtsKeySource,
    #[serde(default = "default_tts_soniox_model")]
    pub soniox_model: String,
    #[serde(default = "default_tts_soniox_language")]
    pub soniox_language: String,
    #[serde(default = "default_tts_soniox_voice")]
    pub soniox_voice: String,
    #[serde(default = "default_tts_deepgram_model")]
    pub deepgram_model: String,
    #[serde(default = "default_tts_openai_model")]
    pub openai_model: String,
    #[serde(default = "default_tts_openai_voice")]
    pub openai_voice: String,
    #[serde(default = "default_tts_openai_compatible_base_url")]
    pub openai_compatible_base_url: String,
    #[serde(default)]
    pub openai_compatible_allow_insecure_http: bool,
    #[serde(default = "default_tts_openai_compatible_model")]
    pub openai_compatible_model: String,
    #[serde(default = "default_tts_openai_compatible_voice")]
    pub openai_compatible_voice: String,
    #[serde(default = "default_tts_murf_model")]
    pub murf_model: String,
    #[serde(default = "default_tts_murf_voice")]
    pub murf_voice: String,
    #[serde(default = "default_tts_murf_language")]
    pub murf_language: String,
    #[serde(default = "default_tts_murf_rate")]
    pub murf_rate: i8,
    #[serde(default = "default_tts_murf_pitch")]
    pub murf_pitch: i8,
    #[serde(default = "default_tts_murf_variation")]
    pub murf_variation: u8,
    #[serde(default)]
    pub murf_style: Option<String>,
    #[serde(default = "default_tts_elevenlabs_model")]
    pub elevenlabs_model: String,
    #[serde(default = "default_tts_elevenlabs_voice")]
    pub elevenlabs_voice: String,
    #[serde(default = "default_tts_elevenlabs_language")]
    pub elevenlabs_language: String,
    #[serde(default = "default_tts_elevenlabs_stability")]
    pub elevenlabs_stability: f32,
    #[serde(default = "default_tts_elevenlabs_similarity_boost")]
    pub elevenlabs_similarity_boost: f32,
    #[serde(default = "default_tts_elevenlabs_style")]
    pub elevenlabs_style: f32,
    #[serde(default = "default_true")]
    pub elevenlabs_use_speaker_boost: bool,
    #[serde(default)]
    pub elevenlabs_apply_text_normalization: ElevenLabsTextNormalization,
    #[serde(default = "default_tts_cartesia_model")]
    pub cartesia_model: String,
    #[serde(default = "default_tts_cartesia_voice")]
    pub cartesia_voice: String,
    #[serde(default = "default_tts_cartesia_language")]
    pub cartesia_language: String,
    #[serde(default)]
    pub cartesia_emotion: Option<String>,
    #[serde(default = "default_tts_cartesia_volume")]
    pub cartesia_volume: f32,
    #[serde(default = "default_tts_edge_voice")]
    pub edge_voice: String,
    #[serde(default = "default_tts_edge_voice_language")]
    pub edge_voice_language: String,
    #[serde(default = "default_tts_local_qwen_voice")]
    pub local_qwen_voice: String,
    #[serde(default = "default_tts_local_qwen_language")]
    pub local_qwen_language: String,
    #[serde(default = "default_tts_local_kokoro_voice")]
    pub local_kokoro_voice: String,
    #[serde(default = "default_tts_local_kokoro_language")]
    pub local_kokoro_language: String,
    /// Stable WinRT VoiceInformation ID. Empty selects the current OS default.
    #[serde(default)]
    pub windows_voice_id: String,
    #[serde(default)]
    pub windows_voice_language: String,
    #[serde(default)]
    pub openai_instructions: String,
    #[serde(default)]
    pub prompt_presets: Vec<TtsPromptPreset>,
    #[serde(default)]
    pub selected_prompt_id: String,
    #[serde(default)]
    pub synthesis_presets: Vec<TtsSynthesisPreset>,
    /// Version of the built-in synthesis-preset seed already applied.
    /// This is separate from the preset list so user deletion is permanent.
    #[serde(default)]
    pub synthesis_presets_seed_version: u8,
    #[serde(default)]
    pub interactive_synthesis: TtsScopeSynthesisSettings,
    #[serde(default)]
    pub file_synthesis: TtsScopeSynthesisSettings,
    #[serde(default = "default_tts_speed")]
    pub speed: f32,
    #[serde(default)]
    pub llm_preprocessing: TtsLlmPreprocessingSettings,
    #[serde(default = "default_true")]
    pub preprocessing_enabled: bool,
    #[serde(default)]
    pub preprocessing_rules: Vec<TextReplacement>,
    #[serde(default = "default_tts_interactive_target_chars")]
    pub interactive_target_chars: u32,
    #[serde(default = "default_tts_file_target_chars")]
    pub file_target_chars: u32,
    #[serde(default = "default_tts_retry_count")]
    pub retry_count: u8,
    #[serde(default = "default_tts_retry_base_delay_ms")]
    pub retry_base_delay_ms: u32,
    #[serde(default = "default_tts_inter_chunk_pause_ms")]
    pub inter_chunk_pause_ms: u32,
    #[serde(default = "default_tts_paragraph_pause_ms")]
    pub paragraph_pause_ms: u32,
    #[serde(default = "default_tts_play_pause_hotkey")]
    pub play_pause_hotkey: String,
    #[serde(default)]
    pub play_history_when_overlay_closed: bool,
    #[serde(default = "default_tts_stop_hotkey")]
    pub stop_hotkey: String,
    /// Keeps interactive clipboard and selection requests in an in-memory
    /// listen-later queue instead of replacing the current playback.
    #[serde(default)]
    pub listen_queue_enabled: bool,
    #[serde(default = "default_true")]
    pub autoplay: bool,
    #[serde(default = "default_true")]
    pub overlay_auto_hide_enabled: bool,
    #[serde(default = "default_tts_overlay_auto_hide_delay_seconds")]
    pub overlay_auto_hide_delay_seconds: u32,
    /// Pitch-only overlay playback transform. The stored/generated audio is unchanged.
    #[serde(default = "default_tts_playback_pitch")]
    pub playback_pitch: f32,
    /// Optional overlay playback effect. The stored/generated audio is unchanged.
    #[serde(default)]
    pub playback_effect: TtsPlaybackEffect,
    #[serde(default)]
    pub output_format: TtsOutputFormat,
    #[serde(default = "default_tts_mp3_bitrate_kbps")]
    pub mp3_bitrate_kbps: u16,
    #[serde(default = "default_tts_opus_bitrate_kbps")]
    pub opus_bitrate_kbps: u16,
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default)]
    pub watch_recursive: bool,
    #[serde(default)]
    pub watch_input_directory: String,
    #[serde(default)]
    pub watch_output_directory: String,
    #[serde(default = "default_tts_watch_settle_delay_ms")]
    pub watch_settle_delay_ms: u32,
    #[serde(default = "default_tts_disk_reserve_mb")]
    pub disk_reserve_mb: u32,
    #[serde(default)]
    pub interactive_history_enabled: bool,
    #[serde(default = "default_tts_history_max_entries")]
    pub interactive_history_max_entries: u32,
    #[serde(default = "default_tts_history_max_storage_mb")]
    pub interactive_history_max_storage_mb: u32,
    #[serde(default)]
    pub file_history_enabled: bool,
    #[serde(default = "default_tts_history_max_entries")]
    pub file_history_max_entries: u32,
    #[serde(default = "default_tts_history_max_storage_mb")]
    pub file_history_max_storage_mb: u32,
}

impl Default for TtsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: TtsProvider::default(),
            soniox_key_source: TtsKeySource::Shared,
            deepgram_key_source: TtsKeySource::Shared,
            openai_key_source: TtsKeySource::Shared,
            openai_compatible_key_source: TtsKeySource::Separate,
            murf_key_source: TtsKeySource::Separate,
            elevenlabs_key_source: TtsKeySource::Separate,
            cartesia_key_source: TtsKeySource::Separate,
            soniox_model: default_tts_soniox_model(),
            soniox_language: default_tts_soniox_language(),
            soniox_voice: default_tts_soniox_voice(),
            deepgram_model: default_tts_deepgram_model(),
            openai_model: default_tts_openai_model(),
            openai_voice: default_tts_openai_voice(),
            openai_compatible_base_url: default_tts_openai_compatible_base_url(),
            openai_compatible_allow_insecure_http: false,
            openai_compatible_model: default_tts_openai_compatible_model(),
            openai_compatible_voice: default_tts_openai_compatible_voice(),
            murf_model: default_tts_murf_model(),
            murf_voice: default_tts_murf_voice(),
            murf_language: default_tts_murf_language(),
            murf_rate: default_tts_murf_rate(),
            murf_pitch: default_tts_murf_pitch(),
            murf_variation: default_tts_murf_variation(),
            murf_style: None,
            elevenlabs_model: default_tts_elevenlabs_model(),
            elevenlabs_voice: default_tts_elevenlabs_voice(),
            elevenlabs_language: default_tts_elevenlabs_language(),
            elevenlabs_stability: default_tts_elevenlabs_stability(),
            elevenlabs_similarity_boost: default_tts_elevenlabs_similarity_boost(),
            elevenlabs_style: default_tts_elevenlabs_style(),
            elevenlabs_use_speaker_boost: true,
            elevenlabs_apply_text_normalization: ElevenLabsTextNormalization::Auto,
            cartesia_model: default_tts_cartesia_model(),
            cartesia_voice: default_tts_cartesia_voice(),
            cartesia_language: default_tts_cartesia_language(),
            cartesia_emotion: None,
            cartesia_volume: default_tts_cartesia_volume(),
            edge_voice: default_tts_edge_voice(),
            edge_voice_language: default_tts_edge_voice_language(),
            local_qwen_voice: default_tts_local_qwen_voice(),
            local_qwen_language: default_tts_local_qwen_language(),
            local_kokoro_voice: default_tts_local_kokoro_voice(),
            local_kokoro_language: default_tts_local_kokoro_language(),
            windows_voice_id: String::new(),
            windows_voice_language: String::new(),
            openai_instructions: String::new(),
            prompt_presets: Vec::new(),
            selected_prompt_id: String::new(),
            synthesis_presets: Vec::new(),
            synthesis_presets_seed_version: 0,
            interactive_synthesis: TtsScopeSynthesisSettings::default(),
            file_synthesis: TtsScopeSynthesisSettings::default(),
            speed: default_tts_speed(),
            llm_preprocessing: TtsLlmPreprocessingSettings::default(),
            preprocessing_enabled: true,
            preprocessing_rules: Vec::new(),
            interactive_target_chars: default_tts_interactive_target_chars(),
            file_target_chars: default_tts_file_target_chars(),
            retry_count: default_tts_retry_count(),
            retry_base_delay_ms: default_tts_retry_base_delay_ms(),
            inter_chunk_pause_ms: default_tts_inter_chunk_pause_ms(),
            paragraph_pause_ms: default_tts_paragraph_pause_ms(),
            play_pause_hotkey: default_tts_play_pause_hotkey(),
            play_history_when_overlay_closed: false,
            stop_hotkey: default_tts_stop_hotkey(),
            listen_queue_enabled: false,
            autoplay: true,
            overlay_auto_hide_enabled: true,
            overlay_auto_hide_delay_seconds: default_tts_overlay_auto_hide_delay_seconds(),
            playback_pitch: default_tts_playback_pitch(),
            playback_effect: TtsPlaybackEffect::default(),
            output_format: TtsOutputFormat::default(),
            mp3_bitrate_kbps: default_tts_mp3_bitrate_kbps(),
            opus_bitrate_kbps: default_tts_opus_bitrate_kbps(),
            watch_folder_enabled: false,
            watch_recursive: false,
            watch_input_directory: String::new(),
            watch_output_directory: String::new(),
            watch_settle_delay_ms: default_tts_watch_settle_delay_ms(),
            disk_reserve_mb: default_tts_disk_reserve_mb(),
            interactive_history_enabled: false,
            interactive_history_max_entries: default_tts_history_max_entries(),
            interactive_history_max_storage_mb: default_tts_history_max_storage_mb(),
            file_history_enabled: false,
            file_history_max_entries: default_tts_history_max_entries(),
            file_history_max_storage_mb: default_tts_history_max_storage_mb(),
        }
    }
}

impl TtsSettings {
    pub fn scope_synthesis(&self, scope: TtsOperationScope) -> &TtsScopeSynthesisSettings {
        match scope {
            TtsOperationScope::Interactive => &self.interactive_synthesis,
            TtsOperationScope::File => &self.file_synthesis,
        }
    }

    pub fn scope_synthesis_mut(
        &mut self,
        scope: TtsOperationScope,
    ) -> &mut TtsScopeSynthesisSettings {
        match scope {
            TtsOperationScope::Interactive => &mut self.interactive_synthesis,
            TtsOperationScope::File => &mut self.file_synthesis,
        }
    }

    pub fn effective_for_scope(&self, scope: TtsOperationScope) -> Self {
        let mut effective = self.clone();
        if let Some(config) = self.scope_synthesis(scope).active_config() {
            config.apply_to(&mut effective, scope);
        }
        effective
    }

    /// Captures one immutable Interactive execution revision for Listen Later.
    ///
    /// Queue items must retain the provider, preprocessing, playback, retry,
    /// disk-reserve, and History inputs that were effective when they were
    /// enqueued. They must not retain settings-editor catalogs or benchmark
    /// output: those can contain several MiB and would otherwise be cloned for
    /// every item. When adding another heap-backed `TtsSettings` field, review
    /// this compaction boundary before allowing it into the in-memory queue.
    pub fn into_interactive_queue_execution_snapshot(mut self) -> Self {
        let active_config = self
            .scope_synthesis(TtsOperationScope::Interactive)
            .active_config()
            .cloned();
        if let Some(config) = active_config {
            config.apply_to(&mut self, TtsOperationScope::Interactive);
        }
        let mut snapshot = self;

        // The effective flat fields above already contain the active synthesis
        // profile. Provider memories and preset catalogs are editor state, not
        // execution inputs.
        snapshot.interactive_synthesis = TtsScopeSynthesisSettings::default();
        snapshot.file_synthesis = TtsScopeSynthesisSettings::default();
        snapshot.synthesis_presets.clear();

        // History records only the selected preset identity/name and the
        // already-resolved instructions. Do not retain every preset or a
        // duplicate copy of the selected instructions.
        let selected_prompt_id = snapshot.selected_prompt_id.clone();
        snapshot
            .prompt_presets
            .retain(|preset| preset.id == selected_prompt_id);
        for preset in &mut snapshot.prompt_presets {
            preset.instructions.clear();
        }

        // Runtime validation expects each LLM scope's selected prompt to
        // remain present even when that scope is disabled. One selected prompt
        // per scope is sufficient; benchmark inputs/results are never used by
        // synthesis or History metadata.
        let interactive_prompt_id = snapshot
            .llm_preprocessing
            .interactive_selected_prompt_id
            .clone();
        snapshot
            .llm_preprocessing
            .interactive_prompts
            .retain(|prompt| prompt.id == interactive_prompt_id);
        if !snapshot.llm_preprocessing.interactive_enabled {
            for prompt in &mut snapshot.llm_preprocessing.interactive_prompts {
                prompt.name = "Unused queued execution prompt".to_string();
                prompt.prompt = "unused".to_string();
            }
        }
        let file_prompt_id = snapshot
            .llm_preprocessing
            .file_selected_prompt_id
            .clone();
        snapshot
            .llm_preprocessing
            .file_prompts
            .retain(|prompt| prompt.id == file_prompt_id);
        snapshot.llm_preprocessing.file_enabled = false;
        for prompt in &mut snapshot.llm_preprocessing.file_prompts {
            prompt.name = "Unused queued execution prompt".to_string();
            prompt.prompt = "unused".to_string();
        }
        snapshot
            .llm_preprocessing
            .interactive_benchmark_text
            .clear();
        snapshot.llm_preprocessing.file_benchmark_text.clear();
        snapshot.llm_preprocessing.interactive_benchmark_log.clear();
        snapshot.llm_preprocessing.file_benchmark_log.clear();

        snapshot.watch_folder_enabled = false;
        snapshot.watch_recursive = false;
        snapshot.watch_input_directory.clear();
        snapshot.watch_output_directory.clear();
        snapshot.file_history_enabled = false;
        snapshot
    }

    pub fn apply_scope_to_flat(&mut self, scope: TtsOperationScope) {
        let config = self.scope_synthesis(scope).active_config().cloned();
        if let Some(config) = config {
            config.apply_to(self, scope);
        }
    }

    pub fn ensure_synthesis_scopes(&mut self) {
        self.normalize_synthesis_memories();
        for scope in [TtsOperationScope::Interactive, TtsOperationScope::File] {
            if self.scope_synthesis(scope).active_config().is_none() {
                let config = TtsSynthesisConfig::from_settings(self, scope);
                self.scope_synthesis_mut(scope).upsert(config);
            }
        }
    }

    pub fn normalize_synthesis_memories(&mut self) {
        self.interactive_synthesis.normalize_provider_memories();
        self.file_synthesis.normalize_provider_memories();
    }

    pub fn capture_scope_settings(&mut self, scope: TtsOperationScope, settings: &TtsSettings) {
        let config = TtsSynthesisConfig::from_settings(settings, scope);
        self.scope_synthesis_mut(scope).upsert(config);
    }

    pub fn select_scope_model(&mut self, scope: TtsOperationScope, requested: &TtsSettings) {
        let mut requested_config = TtsSynthesisConfig::from_settings(requested, scope);
        let requested_key = requested_config.model_key();
        let scope_settings = self.scope_synthesis_mut(scope);
        scope_settings.normalize_provider_memories();
        if let Some(existing) = scope_settings
            .models
            .iter_mut()
            .find(|entry| entry.model_key == requested_key)
        {
            existing.config.normalize_legacy_openai_tts1_voice();
            scope_settings.active_model_key = requested_key;
        } else {
            requested_config.normalize_legacy_openai_tts1_voice();
            scope_settings.upsert(requested_config);
        }
        scope_settings.selected_preset_id.clear();
    }

    pub fn select_scope_provider(
        &mut self,
        scope: TtsOperationScope,
        provider: TtsProvider,
    ) -> Result<(), String> {
        self.ensure_synthesis_scopes();
        let initialized = {
            let scope_settings = self.scope_synthesis(scope);
            scope_settings.initialized_providers.contains(&provider)
                || scope_settings
                    .models
                    .iter()
                    .any(|entry| entry.config.provider == provider)
        };

        let remembered = if initialized {
            let scope_settings = self.scope_synthesis(scope);
            let remembered_key = scope_settings
                .active_models_by_provider
                .iter()
                .find(|selection| selection.provider == provider)
                .map(|selection| selection.model_key.as_str());
            remembered_key
                .and_then(|model_key| {
                    scope_settings
                        .models
                        .iter()
                        .find(|entry| entry.model_key == model_key)
                })
                .or_else(|| {
                    scope_settings
                        .models
                        .iter()
                        .rev()
                        .find(|entry| entry.config.provider == provider)
                })
                .map(|entry| entry.config.clone())
        } else {
            None
        };

        let (mut config, selected_preset_id) = if let Some(config) = remembered {
            (config, String::new())
        } else if !initialized {
            if let Some(preset) = recommended_tts_synthesis_preset(provider, scope) {
                let selected_preset_id = self
                    .synthesis_presets
                    .iter()
                    .any(|existing| existing.id == preset.id)
                    .then_some(preset.id)
                    .unwrap_or_default();
                (preset.config, selected_preset_id)
            } else {
                let mut defaults = TtsSettings::default();
                defaults.provider = provider;
                (
                    TtsSynthesisConfig::from_settings(&defaults, scope),
                    String::new(),
                )
            }
        } else {
            let mut defaults = TtsSettings::default();
            defaults.provider = provider;
            (
                TtsSynthesisConfig::from_settings(&defaults, scope),
                String::new(),
            )
        };

        if scope == TtsOperationScope::File {
            config.target_chars = self.file_target_chars;
        }
        config.normalize_legacy_openai_tts1_voice();
        let applied = config.clone();
        let scope_settings = self.scope_synthesis_mut(scope);
        scope_settings.upsert(config);
        scope_settings.selected_preset_id = selected_preset_id;
        applied.apply_to(self, scope);
        Ok(())
    }

    pub fn load_synthesis_preset(
        &mut self,
        scope: TtsOperationScope,
        preset_id: &str,
    ) -> Result<(), String> {
        let preset = self
            .synthesis_presets
            .iter()
            .find(|preset| preset.id == preset_id)
            .cloned()
            .ok_or_else(|| "The selected TTS synthesis preset no longer exists".to_string())?;
        let mut config = preset.config;
        config.normalize_legacy_openai_tts1_voice();
        if scope == TtsOperationScope::File && preset.id.starts_with("builtin_tts_") {
            config.target_chars = self.file_target_chars;
        }
        let scope_settings = self.scope_synthesis_mut(scope);
        scope_settings.upsert(config);
        scope_settings.selected_preset_id = preset.id;
        Ok(())
    }
}

pub fn text_has_leading_whitespace(text: &str) -> bool {
    text.chars()
        .next()
        .map(|ch| ch.is_whitespace())
        .unwrap_or(false)
}

pub fn text_has_trailing_whitespace(text: &str) -> bool {
    text.chars()
        .last()
        .map(|ch| ch.is_whitespace())
        .unwrap_or(false)
}

pub fn apply_output_whitespace_policy(
    text: &str,
    leading_mode: OutputWhitespaceMode,
    trailing_mode: OutputWhitespaceMode,
) -> String {
    if text.is_empty() {
        return String::new();
    }

    let mut result = match leading_mode {
        OutputWhitespaceMode::Preserve => text.to_string(),
        OutputWhitespaceMode::RemoveIfPresent => {
            text.trim_start_matches(char::is_whitespace).to_string()
        }
        OutputWhitespaceMode::AddIfMissing => {
            if text_has_leading_whitespace(text) {
                text.to_string()
            } else {
                format!(" {}", text)
            }
        }
    };

    if result.is_empty() {
        return result;
    }

    result = match trailing_mode {
        OutputWhitespaceMode::Preserve => result,
        OutputWhitespaceMode::RemoveIfPresent => {
            result.trim_end_matches(char::is_whitespace).to_string()
        }
        OutputWhitespaceMode::AddIfMissing => {
            if text_has_trailing_whitespace(&result) {
                result
            } else {
                result.push(' ');
                result
            }
        }
    };

    result
}

pub fn apply_output_whitespace_policy_for_settings(text: &str, settings: &AppSettings) -> String {
    apply_output_whitespace_policy(
        text,
        settings.output_whitespace_leading_mode,
        settings.output_whitespace_trailing_mode,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CliKind {
    Codex,
    Claude,
    Antigravity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct CliOptions {
    pub profile: Option<String>,
    pub path: Option<String>,
    pub process_mode: AstraCodexProcessMode,
    pub idle_timeout_minutes: u32,
    pub api_fallback: Option<CliApiFallback>,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            path: None,
            profile: None,
            process_mode: AstraCodexProcessMode::OnPress,
            idle_timeout_minutes: default_astra_codex_idle_timeout_minutes(),
            api_fallback: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CliApiFallback {
    pub provider_id: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct CliSettings {
    pub codex: CliOptions,
    pub claude: CliOptions,
    pub antigravity: CliOptions,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct PostProcessProvider {
    pub id: String,
    pub label: String,
    pub base_url: String,
    #[serde(default)]
    pub allow_base_url_edit: bool,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default)]
    pub models_endpoint: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct LlmPostProcessBenchmarkResult {
    pub timestamp_ms: i64,
    pub provider_id: String,
    pub provider_label: String,
    pub model: String,
    pub duration_ms: u64,
    /// Time until the first answer text arrived; only known for streamed answers.
    #[serde(default)]
    pub first_token_ms: Option<u64>,
    /// The run asked the provider to stream its answer.
    #[serde(default)]
    pub stream_requested: bool,
    /// The answer arrived as a stream; false when the model answered all at once.
    #[serde(default)]
    pub streamed: bool,
    pub chars_per_second: f64,
    pub input_chars: usize,
    pub output_chars: usize,
    pub success: bool,
    pub system_prompt: String,
    pub user_message: String,
    pub response_text: String,
    pub error: Option<String>,
}

/// Which feature is requesting LLM access.
/// Used to resolve the correct provider/key/model configuration.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LlmFeature {
    /// Post-processing of transcriptions
    PostProcessing,
    /// AI Replace selection feature
    AiReplace,
    /// Voice Command LLM fallback
    VoiceCommand,
}

/// Resolved LLM configuration for a specific feature.
/// Contains all information needed to make an LLM API call.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct LlmConfig {
    pub provider_id: String,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionProvider {
    Local,
    #[serde(rename = "remote_openai_compatible")]
    RemoteOpenAiCompatible,
    #[serde(rename = "remote_soniox")]
    RemoteSoniox,
    #[serde(rename = "remote_deepgram")]
    RemoteDeepgram,
}

/// A workflow-specific STT provider/model choice. Provider credentials and
/// advanced controls remain in their existing global settings; this value only
/// selects which configured provider/model a workflow should use.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Type)]
pub struct SttModelSelection {
    pub provider: TranscriptionProvider,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub provider_preset: String,
}

pub fn stt_model_selection_key(selection: &SttModelSelection) -> String {
    let provider = match selection.provider {
        TranscriptionProvider::Local => "local",
        TranscriptionProvider::RemoteOpenAiCompatible => "remote_openai_compatible",
        TranscriptionProvider::RemoteSoniox => "remote_soniox",
        TranscriptionProvider::RemoteDeepgram => "remote_deepgram",
    };
    format!(
        "{}|{}|{}",
        provider,
        selection.provider_preset.trim(),
        selection.model_id.trim()
    )
}

pub fn stt_model_selection_supports_file(selection: &SttModelSelection) -> bool {
    let model_id = selection.model_id.trim().to_ascii_lowercase();
    if model_id.is_empty() {
        return false;
    }

    match selection.provider {
        TranscriptionProvider::Local | TranscriptionProvider::RemoteDeepgram => true,
        TranscriptionProvider::RemoteSoniox => model_id.starts_with("stt-async"),
        TranscriptionProvider::RemoteOpenAiCompatible => {
            if selection
                .provider_preset
                .trim()
                .eq_ignore_ascii_case("elevenlabs")
            {
                return matches!(model_id.as_str(), "scribe_v3" | "scribe_v3_live");
            }
            !model_id.contains("transcribe-live")
                && !model_id.contains("live-transcribe")
                && !model_id.contains("realtime")
        }
    }
}

/// File-only values saved independently for every compatible STT model.
/// The existing top-level file fields mirror the currently selected entry so
/// older UI and CLI code can keep reading a simple active configuration.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct FileTranscriptionModelConfig {
    #[serde(default)]
    pub profile_snapshot: Option<TranscriptionProfile>,
    #[serde(default = "default_file_transcription_chunking_mode")]
    pub chunking_mode: FileTranscriptionChunkingMode,
    #[serde(default = "default_file_transcription_chunking_max_minutes")]
    pub chunking_max_minutes: f32,
    #[serde(default = "default_soniox_language_hints")]
    pub soniox_language_hints: Vec<String>,
    #[serde(default = "default_true")]
    pub soniox_enable_speaker_diarization: bool,
    #[serde(default = "default_true")]
    pub soniox_enable_language_identification: bool,
    #[serde(default)]
    pub deepgram_diarize: bool,
    #[serde(default)]
    pub deepgram_multichannel: bool,
    #[serde(default)]
    pub gemini_mode: GeminiTranscriptionMode,
    #[serde(default)]
    pub gemini_diarization: bool,
}

/// Applies a model selection all or nothing: on error `settings` is unchanged.
pub fn apply_stt_model_selection(
    settings: &mut AppSettings,
    selection: &SttModelSelection,
) -> Result<(), String> {
    let mut updated = settings.clone();
    apply_stt_model_selection_to(&mut updated, selection)?;
    *settings = updated;
    Ok(())
}

fn apply_stt_model_selection_to(
    settings: &mut AppSettings,
    selection: &SttModelSelection,
) -> Result<(), String> {
    let model_id = selection.model_id.trim();
    if model_id.is_empty() {
        return Err("STT model selection is empty.".to_string());
    }

    settings.transcription_provider = selection.provider;
    match selection.provider {
        TranscriptionProvider::Local => settings.selected_model = model_id.to_string(),
        TranscriptionProvider::RemoteSoniox => settings.soniox_model = model_id.to_string(),
        TranscriptionProvider::RemoteDeepgram => settings.deepgram_model = model_id.to_string(),
        TranscriptionProvider::RemoteOpenAiCompatible => {
            let preset = selection.provider_preset.trim();
            if preset.is_empty() {
                return Err("Remote STT provider selection is empty.".to_string());
            }
            if preset != crate::url_security::REMOTE_STT_PRESET_CUSTOM {
                let Some(base_url) = remote_stt_base_url_for_preset(preset) else {
                    return Err(format!("Unknown Remote STT provider preset '{preset}'."));
                };
                settings.remote_stt.base_url = base_url.to_string();
                settings.remote_stt.allow_insecure_http = false;
            } else if settings.remote_stt.provider_preset
                != crate::url_security::REMOTE_STT_PRESET_CUSTOM
            {
                return Err(
                    "Configure the Custom Remote STT endpoint in Models before selecting it here."
                        .to_string(),
                );
            }
            settings.remote_stt.provider_preset = preset.to_string();
            settings.remote_stt.model_id = model_id.to_string();
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum FileTranscriptionChunkingMode {
    Auto,
    Off,
    Custom,
}

impl Default for FileTranscriptionChunkingMode {
    fn default() -> Self {
        Self::Auto
    }
}

/// Recording-side voice activity detector. This does not affect file
/// transcription chunking, which has its own VAD configuration.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum VadBackend {
    #[default]
    Silero,
    Earshot,
}

/// Algorithm used when microphone noise cancellation is enabled. The enable
/// toggle stays separate so "off" keeps meaning raw microphone audio.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "lowercase")]
pub enum MicrophoneNoiseCancellationMethod {
    #[default]
    Rnnoise,
    DpdfNet4,
}

pub const SONIOX_DEFAULT_MODEL: &str = "stt-rt-v6";
pub const SONIOX_DEFAULT_MAX_ENDPOINT_DELAY_MS: u32 = 2000;
pub const SONIOX_DEFAULT_ENDPOINT_SENSITIVITY: f32 = 0.0;
pub const SONIOX_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS: u32 = 500;
pub const DEEPGRAM_DEFAULT_MODEL: &str = "nova-3";
pub const DEEPGRAM_DEFAULT_ENDPOINTING_MS: u32 = 400;
pub const DEEPGRAM_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS: u32 = 1200;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "lowercase")]
pub enum OpenAiRealtimeWhisperDelay {
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
}

impl OpenAiRealtimeWhisperDelay {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
        }
    }
}

impl Default for OpenAiRealtimeWhisperDelay {
    fn default() -> Self {
        Self::Low
    }
}

/// Shortcut engine selection for Windows.
/// Controls which mechanism is used to listen for global hotkeys.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutEngine {
    /// Use tauri-plugin-global-shortcut (high performance, limited key support)
    /// Does NOT support: Caps Lock, Num Lock, Scroll Lock, modifier-only shortcuts
    Tauri,
    /// Use the upstream handy-keys backend (global hotkeys with backend-side recording)
    /// Supports broader key coverage than Tauri without replacing fork-specific rdev monitors
    HandyKeys,
    /// Use rdev low-level hooks (all keys supported, higher CPU usage)
    /// Supports ALL keys including Caps Lock, Num Lock, and modifier-only shortcuts
    Rdev,
    /// No built-in global shortcuts on Linux; use the tray or compositor CLI bindings.
    None,
}

impl Default for ShortcutEngine {
    fn default() -> Self {
        // Default to HandyKeys on Windows to match upstream behavior and
        // support backend-side shortcut recording out of the box.
        #[cfg(target_os = "windows")]
        return ShortcutEngine::HandyKeys;
        #[cfg(not(target_os = "windows"))]
        return ShortcutEngine::Tauri;
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSttDebugMode {
    Normal,
    Verbose,
}

#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct RemoteSttSettings {
    pub base_url: String,
    #[serde(default = "default_remote_stt_provider_preset")]
    pub provider_preset: String,
    #[serde(default)]
    pub allow_insecure_http: bool,
    pub model_id: String,
    #[serde(default = "default_remote_stt_debug_capture")]
    pub debug_capture: bool,
    #[serde(default = "default_remote_stt_debug_mode")]
    pub debug_mode: RemoteSttDebugMode,
    /// Allows raw provider-echoed API keys in Remote STT diagnostic logs.
    /// This is intentionally opt-in and disabled by default.
    #[serde(default)]
    pub unsafe_log_secrets: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum OverlayPosition {
    None,
    Top,
    TopLeft,
    TopRight,
    Bottom,
    BottomLeft,
    BottomRight,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SonioxLivePreviewPosition {
    Top,
    Bottom,
    NearCursor,
    CustomXY,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SonioxLivePreviewSize {
    Small,
    Medium,
    Large,
    Custom,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayTheme {
    Classic,
    Minimal,
    Glass,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayBackgroundMode {
    None,
    Mist,
    PetalsHaze,
    SoftGlowField,
    Stardust,
    SilkFog,
    FireflyVeil,
    RoseSparks,
    HorizonGrid,
    StarfieldWarp,
    TunnelRings,
    GalaxySpiral,
    DotSwell,
    AuroraCurtain,
    NeonRain,
    Kintsugi,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayMaterialMode {
    LiquidGlass,
    Pearl,
    VelvetNeon,
    Frost,
    CandyChrome,
    Graphite,
    Obsidian,
    GradientMesh,
    Porcelain,
    Clay,
    Keycap,
    HoloFoil,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayCenterpieceMode {
    None,
    HaloCore,
    AuroraRibbon,
    OrbitalBeads,
    BloomHeart,
    SignalCrown,
    Gyroscope,
    HoloGlobe,
    RingedPlanet,
    PlasmaOrb,
    BlackHole,
    Jellyfish,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayAnimatedBorderMode {
    None,
    ShimmerEdge,
    TravelingHighlight,
    BreathingContour,
    SpectrumEdge,
}

/// How the status icon is framed. `Auto` picks a frame that suits the material.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayStatusIconStyle {
    Auto,
    Capsule,
    Bare,
    Ring,
    Tile,
    Dot,
    Orb,
    Coin,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayEntranceAnimation {
    None,
    Spring,
    Blur,
    Rise,
    Island,
    Jelly,
    Portal,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayExitAnimation {
    None,
    Shrink,
    Blur,
    Island,
    Drop,
    Portal,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Type)]
#[serde(rename_all = "snake_case")]
pub enum LowMemoryOverlayDesign {
    #[default]
    NeonBars,
    FlowWave,
    PulseOrb,
    LightInk,
    EmberBars,
    DotMatrix,
    Ribbon,
    VuMeter,
    Aurora,
    Heartbeat,
    Phosphor,
    Helix,
    HaloRing,
    Ripple,
    Eclipse,
    LiquidBlob,
    TinyDot,
    Hairline,
    PaperWave,
    Constellation,
}

impl LowMemoryOverlayDesign {
    pub fn from_key(key: &str) -> Option<Self> {
        serde_json::from_value(key.into()).ok()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayBarStyle {
    Solid,
    Capsule,
    Glow,
    Prism,
    Radar,
    Shards,
    Retro,
    Needles,
    Orbit,
    Aurora,
    BloomBounce,
    PulseRings,
    Fireflies,
    Helix,
    Constellation,
    Petals,
    PetalRain,
    Daisy,
    Lotus,
    GardenSway,
    Matrix,
    Skyline,
    Comet,
    Tuner,
    Ember,
    Hologram,
    Vinyl,
    Morse,
    Crown,
    WaveLine,
    Mirror,
    DotMatrix,
    Spectrum,
    Liquid,
    Pillars,
    Orbs,
    Cubes,
    Ridgeline,
    Carousel,
    TwistRibbon,
    Lightning,
    NeonTube,
    InkBrush,
    Flame,
    VuMeter,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingOverlayDecapitalizeIndicatorMode {
    Text,
    Custom,
    Hidden,
}

/// A complete appearance update, excluding visibility, mode, and window position.
/// User presets store it too, so a field added later needs a serde default.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
#[serde(deny_unknown_fields)]
pub struct RecordingOverlayAppearanceSettings {
    pub recording_overlay_theme: RecordingOverlayTheme,
    pub recording_overlay_show_cancel_button: bool,
    pub recording_overlay_width_px: u16,
    pub recording_overlay_status_icon_color: String,
    pub recording_overlay_cancel_icon_color: String,
    pub recording_overlay_decapitalize_indicator_mode: RecordingOverlayDecapitalizeIndicatorMode,
    pub recording_overlay_decapitalize_indicator_custom_text: String,
    pub recording_overlay_decapitalize_indicator_font_family: String,
    pub recording_overlay_decapitalize_indicator_font_size_px: u8,
    pub recording_overlay_decapitalize_indicator_color: String,
    pub recording_overlay_background_mode: RecordingOverlayBackgroundMode,
    pub recording_overlay_material_mode: RecordingOverlayMaterialMode,
    pub recording_overlay_centerpiece_mode: RecordingOverlayCenterpieceMode,
    pub recording_overlay_animated_border_mode: RecordingOverlayAnimatedBorderMode,
    pub recording_overlay_surface_base_color: String,
    pub recording_overlay_body_background_color: String,
    pub recording_overlay_show_status_icon: bool,
    #[serde(default = "default_recording_overlay_status_icon_style")]
    pub recording_overlay_status_icon_style: RecordingOverlayStatusIconStyle,
    /// Keeps the cancel button clickable but draws nothing in its place.
    #[serde(default)]
    pub recording_overlay_cancel_button_invisible: bool,
    pub recording_overlay_bar_count: u8,
    pub recording_overlay_bar_width_px: u8,
    pub recording_overlay_bar_style: RecordingOverlayBarStyle,
    pub recording_overlay_accent_color: String,
    pub recording_overlay_show_drag_grip: bool,
    pub recording_overlay_audio_reactive_scale: bool,
    pub recording_overlay_audio_reactive_scale_max_percent: u8,
    pub recording_overlay_voice_sensitivity_percent: u8,
    pub recording_overlay_animation_softness_percent: u8,
    pub recording_overlay_depth_parallax_percent: u8,
    pub recording_overlay_opacity_percent: u8,
    pub recording_overlay_silence_fade: bool,
    pub recording_overlay_silence_opacity_percent: u8,
}

impl RecordingOverlayAppearanceSettings {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            recording_overlay_theme: settings.recording_overlay_theme,
            recording_overlay_show_cancel_button: settings.recording_overlay_show_cancel_button,
            recording_overlay_width_px: settings.recording_overlay_width_px,
            recording_overlay_status_icon_color: settings.recording_overlay_status_icon_color.clone(),
            recording_overlay_cancel_icon_color: settings.recording_overlay_cancel_icon_color.clone(),
            recording_overlay_decapitalize_indicator_mode: settings
                .recording_overlay_decapitalize_indicator_mode,
            recording_overlay_decapitalize_indicator_custom_text: settings
                .recording_overlay_decapitalize_indicator_custom_text
                .clone(),
            recording_overlay_decapitalize_indicator_font_family: settings
                .recording_overlay_decapitalize_indicator_font_family
                .clone(),
            recording_overlay_decapitalize_indicator_font_size_px: settings
                .recording_overlay_decapitalize_indicator_font_size_px,
            recording_overlay_decapitalize_indicator_color: settings
                .recording_overlay_decapitalize_indicator_color
                .clone(),
            recording_overlay_background_mode: settings.recording_overlay_background_mode,
            recording_overlay_material_mode: settings.recording_overlay_material_mode,
            recording_overlay_centerpiece_mode: settings.recording_overlay_centerpiece_mode,
            recording_overlay_animated_border_mode: settings.recording_overlay_animated_border_mode,
            recording_overlay_surface_base_color: settings.recording_overlay_surface_base_color.clone(),
            recording_overlay_body_background_color: settings
                .recording_overlay_body_background_color
                .clone(),
            recording_overlay_show_status_icon: settings.recording_overlay_show_status_icon,
            recording_overlay_status_icon_style: settings.recording_overlay_status_icon_style,
            recording_overlay_cancel_button_invisible: settings
                .recording_overlay_cancel_button_invisible,
            recording_overlay_bar_count: settings.recording_overlay_bar_count,
            recording_overlay_bar_width_px: settings.recording_overlay_bar_width_px,
            recording_overlay_bar_style: settings.recording_overlay_bar_style,
            recording_overlay_accent_color: settings.recording_overlay_accent_color.clone(),
            recording_overlay_show_drag_grip: settings.recording_overlay_show_drag_grip,
            recording_overlay_audio_reactive_scale: settings.recording_overlay_audio_reactive_scale,
            recording_overlay_audio_reactive_scale_max_percent: settings
                .recording_overlay_audio_reactive_scale_max_percent,
            recording_overlay_voice_sensitivity_percent: settings
                .recording_overlay_voice_sensitivity_percent,
            recording_overlay_animation_softness_percent: settings
                .recording_overlay_animation_softness_percent,
            recording_overlay_depth_parallax_percent: settings.recording_overlay_depth_parallax_percent,
            recording_overlay_opacity_percent: settings.recording_overlay_opacity_percent,
            recording_overlay_silence_fade: settings.recording_overlay_silence_fade,
            recording_overlay_silence_opacity_percent: settings
                .recording_overlay_silence_opacity_percent,
        }
    }
}

/// A named recording overlay look saved by the user.
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct RecordingOverlayUserPreset {
    pub id: String,
    pub name: String,
    pub appearance: RecordingOverlayAppearanceSettings,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SonioxLivePreviewTheme {
    MainDark,
    Ocean,
    Light,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotCaptureMethod {
    ExternalProgram,
    Native,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum NativeRegionCaptureMode {
    /// Most performant: transparent picker over the live desktop.
    LiveDesktop,
    /// Legacy: capture a full screenshot first and use it as the picker background.
    ScreenshotBackground,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelUnloadTimeout {
    Never,
    Immediately,
    #[serde(rename = "min_2", alias = "min2")]
    Min2,
    #[serde(rename = "min_5", alias = "min5")]
    Min5,
    #[serde(rename = "min_10", alias = "min10")]
    Min10,
    #[serde(rename = "min_15", alias = "min15")]
    Min15,
    #[serde(rename = "hour_1", alias = "hour1")]
    Hour1,
    #[serde(rename = "sec_5", alias = "sec5")]
    Sec5, // Debug mode only
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum WhisperAcceleratorSetting {
    Auto,
    Cpu,
    Gpu,
}

impl Default for WhisperAcceleratorSetting {
    fn default() -> Self {
        WhisperAcceleratorSetting::Auto
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum OrtAcceleratorSetting {
    Auto,
    Cpu,
    Cuda,
    #[serde(rename = "directml")]
    DirectMl,
    Rocm,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum NativeStreamingLatencyPreset {
    Fastest,
    Fast,
    Balanced,
    #[default]
    Accurate,
}

impl Default for OrtAcceleratorSetting {
    fn default() -> Self {
        OrtAcceleratorSetting::Auto
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum PasteMethod {
    CtrlV,
    Direct,
    None,
    ShiftInsert,
    CtrlShiftV,
    /// Hand the text to a user-configured script as its only argument.
    ExternalScript,
}

pub(crate) const EXTERNAL_SCRIPT_TIMEOUT_MS: u64 = 30_000;

/// Linux tool used for direct typing. Ignored on other platforms.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum TypingTool {
    #[default]
    Auto,
    Wtype,
    Kwtype,
    Dotool,
    Ydotool,
    Xdotool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardHandling {
    /// Do nothing after pasting: the transcript stays in the clipboard and
    /// the previous clipboard content is lost.
    KeepTranscription,
    /// Restore plain text after pasting.
    #[serde(alias = "dont_modify")]
    RestorePlainText,
    /// Experimental: Try to restore all clipboard formats including images, HTML, files (Windows-only)
    RestoreAdvanced,
    /// Restore all supported formats using an AivoRelay HWND as the documented clipboard owner.
    RestoreAdvancedOwned,
}
 

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum AutoSubmitKey {
    Enter,
    CtrlEnter,
    CmdEnter,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq, Type)]
#[serde(default)]
pub struct ProfileOutputSettings {
    pub paste_method: Option<PasteMethod>,
    pub clipboard_handling: Option<ClipboardHandling>,
    pub clipboard_history_allowed: Option<bool>,
    pub copy_on_elevated_window: Option<bool>,
    /// Experimental: keep streaming audio to cloud live models while recording,
    /// but hold recognized text in a buffer and insert it once after stopping.
    /// Ignored when Preview is active or for non-live/local models.
    pub buffer_live_output_until_stop: Option<bool>,
    pub convert_lf_to_crlf: Option<bool>,
    pub paste_delay_ms: Option<u64>,
    pub check_active_window: Option<bool>,
    pub live_window_resume_delay_ms: Option<u64>,
    pub live_window_stop_action: Option<LiveWindowStopAction>,
    /// Seconds a finished remainder waits for its window before `live_window_wait_limit_action`
    /// runs. None: the program default (no limit); 0 means no limit.
    pub live_window_wait_limit_secs: Option<u64>,
    pub live_window_wait_limit_action: Option<LiveWindowWaitLimitAction>,
    pub auto_submit: Option<bool>,
    pub auto_submit_key: Option<AutoSubmitKey>,
    /// An empty string disables the opening key. In a profile, None means the program
    /// default (no key); profiles never follow the Default profile.
    pub before_insert_key: Option<String>,
    pub before_insert_delay_ms: Option<u64>,
    /// Pressed once when recording starts, independent of `before_insert_key`.
    /// None or an empty string: no key.
    pub recording_start_key: Option<String>,
    pub recording_start_delay_ms: Option<u64>,
    pub auto_submit_delay_ms: Option<u64>,
    /// Pressed when a recording is cancelled or empty after the recording-start key was
    /// pressed. None or an empty string: no key.
    pub cancel_key_after_early_open: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LiveWindowStopAction {
    History,
    #[default]
    Preview,
    WaitForWindow,
}

/// What happens to a waiting remainder when its time limit runs out.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LiveWindowWaitLimitAction {
    #[default]
    Preview,
    History,
}

#[derive(Debug, Clone)]
pub struct ResolvedOutputSettings {
    pub paste_method: PasteMethod,
    pub clipboard_handling: ClipboardHandling,
    pub clipboard_history_allowed: bool,
    pub copy_on_elevated_window: bool,
    pub buffer_live_output_until_stop: bool,
    pub convert_lf_to_crlf: bool,
    pub paste_delay_ms: u64,
    pub check_active_window: bool,
    pub live_window_resume_delay_ms: u64,
    pub live_window_stop_action: LiveWindowStopAction,
    /// 0: wait without a time limit.
    pub live_window_wait_limit_secs: u64,
    pub live_window_wait_limit_action: LiveWindowWaitLimitAction,
    pub auto_submit: bool,
    pub auto_submit_key: AutoSubmitKey,
    pub before_insert_key: String,
    pub before_insert_delay_ms: u64,
    pub recording_start_key: String,
    pub recording_start_delay_ms: u64,
    pub auto_submit_delay_ms: u64,
    pub cancel_key_after_early_open: String,
    /// Applied to live-stream chunks only at finalization; not a profile override.
    pub trailing_whitespace_mode: OutputWhitespaceMode,
    /// Runtime state of the early opening key, shared by every clone of this recording's
    /// settings. Never a setting; a fresh value is idle (key pressed at completion).
    pub early_opening_key: crate::early_open::EarlyOpeningKey,
    /// Runtime-only flag set at recording start when this recording uses a cloud live
    /// model with buffered-until-stop output (and not Preview). Keeps local native
    /// streaming unaffected even if `buffer_live_output_until_stop` is enabled on a profile.
    pub(crate) active_cloud_live_buffering: bool,
}

impl ResolvedOutputSettings {
    pub fn resolve(settings: &AppSettings, profile_id: Option<&str>) -> Self {
        let profile = profile_id.and_then(|id| settings.transcription_profile(id));
        // A profile lives on its own: it gets the Default profile's values copied when it is
        // created, and what it does not set uses the program defaults, never the Default profile.
        let program_defaults;
        let base = if profile.is_some() {
            program_defaults = get_default_settings();
            &program_defaults
        } else {
            settings
        };
        let defaults = &base.transcription_output_defaults;
        let mut output = Self {
            paste_method: base.paste_method,
            clipboard_handling: base.clipboard_handling,
            clipboard_history_allowed: base.clipboard_history_allowed,
            copy_on_elevated_window: defaults.copy_on_elevated_window.unwrap_or(false),
            buffer_live_output_until_stop: defaults.buffer_live_output_until_stop.unwrap_or(false),
            convert_lf_to_crlf: base.convert_lf_to_crlf,
            paste_delay_ms: base.paste_delay_ms,
            check_active_window: defaults.check_active_window.unwrap_or(false),
            live_window_resume_delay_ms: defaults.live_window_resume_delay_ms.unwrap_or(500),
            live_window_stop_action: defaults.live_window_stop_action.unwrap_or_default(),
            live_window_wait_limit_secs: defaults.live_window_wait_limit_secs.unwrap_or(0),
            live_window_wait_limit_action: defaults.live_window_wait_limit_action.unwrap_or_default(),
            auto_submit: base.auto_submit,
            auto_submit_key: base.auto_submit_key,
            before_insert_key: defaults.before_insert_key.clone().unwrap_or_default(),
            before_insert_delay_ms: defaults.before_insert_delay_ms.unwrap_or(150),
            recording_start_key: defaults.recording_start_key.clone().unwrap_or_default(),
            recording_start_delay_ms: defaults.recording_start_delay_ms.unwrap_or(150),
            auto_submit_delay_ms: defaults.auto_submit_delay_ms.unwrap_or(50),
            cancel_key_after_early_open: defaults.cancel_key_after_early_open.clone().unwrap_or_default(),
            trailing_whitespace_mode: settings.output_whitespace_trailing_mode,
            early_opening_key: Default::default(),
            active_cloud_live_buffering: false,
        };
        if let Some(profile) = profile {
            let overrides = &profile.output_settings;
            macro_rules! override_field {
                ($($field:ident),+ $(,)?) => { $(
                    if let Some(value) = overrides.$field { output.$field = value; }
                )+ };
            }
            override_field!(paste_method, clipboard_handling, clipboard_history_allowed, copy_on_elevated_window,
                buffer_live_output_until_stop, convert_lf_to_crlf, paste_delay_ms, check_active_window, auto_submit, auto_submit_key,
                before_insert_delay_ms, recording_start_delay_ms, auto_submit_delay_ms, live_window_resume_delay_ms,
                live_window_stop_action, live_window_wait_limit_secs, live_window_wait_limit_action);
            if let Some(key) = &overrides.before_insert_key {
                output.before_insert_key = key.clone();
            }
            if let Some(key) = &overrides.recording_start_key {
                output.recording_start_key = key.clone();
            }
            if let Some(key) = &overrides.cancel_key_after_early_open {
                output.cancel_key_after_early_open = key.clone();
            }
        }
        output
    }

    /// The start key is independent of the key pressed before inserting completed text.
    pub fn opens_at_start(&self) -> bool {
        self.paste_method != PasteMethod::None
            && !self.recording_start_key.is_empty()
    }

    /// Scripts receive the complete transcript once. A completion key holds text
    /// until completion; auto-submit alone allows live text with a separate start key.
    pub fn buffers_external_output(&self) -> bool {
        self.paste_method != PasteMethod::None
            && (self.paste_method == PasteMethod::ExternalScript
                || !self.before_insert_key.is_empty() || (self.auto_submit && !self.opens_at_start()))
    }

    /// Cloud live models can also buffer recognized text until recording stops,
    /// independently of key actions or external scripts.
    pub fn buffers_cloud_live_output(&self) -> bool {
        self.paste_method != PasteMethod::None
            && (self.buffers_external_output() || self.buffer_live_output_until_stop)
    }

    /// Whether the active recording session holds streaming chunks in memory and
    /// inserts the completed transcript once at finalization.
    pub(crate) fn buffers_live_session_output(&self) -> bool {
        self.buffers_external_output()
            || (self.paste_method != PasteMethod::None && self.active_cloud_live_buffering)
    }

    pub fn apply_to_recording(&self, settings: &mut AppSettings) {
        settings.paste_method = self.paste_method;
        settings.clipboard_handling = self.clipboard_handling;
        settings.clipboard_history_allowed = self.clipboard_history_allowed;
        settings.transcription_output_defaults.copy_on_elevated_window = Some(self.copy_on_elevated_window);
        settings.transcription_output_defaults.buffer_live_output_until_stop = Some(self.buffer_live_output_until_stop);
        settings.convert_lf_to_crlf = self.convert_lf_to_crlf;
        settings.paste_delay_ms = self.paste_delay_ms;
        settings.auto_submit = self.auto_submit;
        settings.auto_submit_key = self.auto_submit_key;
        settings.transcription_output_defaults.before_insert_key = Some(self.before_insert_key.clone());
        settings.transcription_output_defaults.recording_start_key = Some(self.recording_start_key.clone());
        settings.transcription_output_defaults.recording_start_delay_ms = Some(self.recording_start_delay_ms);
        settings.transcription_output_defaults.check_active_window = Some(self.check_active_window);
        settings.transcription_output_defaults.live_window_resume_delay_ms = Some(self.live_window_resume_delay_ms);
        settings.transcription_output_defaults.live_window_stop_action = Some(self.live_window_stop_action);
        settings.transcription_output_defaults.live_window_wait_limit_secs = Some(self.live_window_wait_limit_secs);
        settings.transcription_output_defaults.live_window_wait_limit_action = Some(self.live_window_wait_limit_action);
        settings.transcription_output_defaults.before_insert_delay_ms = Some(self.before_insert_delay_ms);
        settings.transcription_output_defaults.auto_submit_delay_ms = Some(self.auto_submit_delay_ms);
        settings.transcription_output_defaults.cancel_key_after_early_open = Some(self.cancel_key_after_early_open.clone());
    }

    pub fn timeout_ms(&self) -> u64 {
        self.paste_delay_ms.saturating_add(self.before_insert_delay_ms)
            .saturating_add(self.auto_submit_delay_ms)
            .saturating_add(if self.opens_at_start() { self.recording_start_delay_ms } else { 0 })
            .saturating_add(if self.paste_method == PasteMethod::ExternalScript { EXTERNAL_SCRIPT_TIMEOUT_MS } else { 0 })
            .saturating_add(5000)
    }

    /// Repaste and retry only insert the text: no opening, after-insertion or cancel key.
    pub fn without_key_actions(mut self) -> Self {
        self.before_insert_key.clear();
        self.recording_start_key.clear();
        self.auto_submit = false;
        self.cancel_key_after_early_open.clear();
        self
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum OutputWhitespaceMode {
    Preserve,
    RemoveIfPresent,
    AddIfMissing,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingRetentionPeriod {
    Never,
    PreserveLimit,
    Days3,
    Weeks2,
    Months3,
}

impl Default for ModelUnloadTimeout {
    fn default() -> Self {
        ModelUnloadTimeout::Min15
    }
}

impl Default for PasteMethod {
    fn default() -> Self {
        // Default to CtrlV for macOS and Windows, Direct for Linux
        #[cfg(target_os = "linux")]
        return PasteMethod::Direct;
        #[cfg(not(target_os = "linux"))]
        return PasteMethod::CtrlV;
    }
}

impl Default for ClipboardHandling {
    fn default() -> Self {
        ClipboardHandling::RestorePlainText
    }
}

impl Default for AutoSubmitKey {
    fn default() -> Self {
        AutoSubmitKey::Enter
    }
}

impl Default for OutputWhitespaceMode {
    fn default() -> Self {
        OutputWhitespaceMode::Preserve
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LiveSoundCaptureSource {
    Microphone,
    SystemOutput,
    Both,
}

impl Default for LiveSoundCaptureSource {
    fn default() -> Self {
        Self::SystemOutput
    }
}

impl LiveSoundCaptureSource {
    /// CPAL's output-device-as-input loopback path is implemented by WASAPI only.
    /// Keep saved preferences intact when the same configuration is used elsewhere.
    pub(crate) fn effective_for_platform(self) -> Self {
        if cfg!(target_os = "windows") { self } else { Self::Microphone }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum LiveSoundTranscriptionProvider {
    System,
    #[serde(rename = "remote_soniox")]
    RemoteSoniox,
    #[serde(rename = "remote_deepgram")]
    RemoteDeepgram,
    #[serde(rename = "remote_openai_compatible")]
    RemoteOpenAiCompatible,
}

impl Default for LiveSoundTranscriptionProvider {
    fn default() -> Self {
        Self::RemoteSoniox
    }
}

impl LiveSoundTranscriptionProvider {
    pub fn from_transcription_provider(provider: TranscriptionProvider) -> Option<Self> {
        match provider {
            TranscriptionProvider::RemoteSoniox => Some(Self::RemoteSoniox),
            TranscriptionProvider::RemoteDeepgram => Some(Self::RemoteDeepgram),
            TranscriptionProvider::RemoteOpenAiCompatible => Some(Self::RemoteOpenAiCompatible),
            TranscriptionProvider::Local => None,
        }
    }
}

/// Resolve the effective transcription provider for Live Sound Transcription.
/// `System` is a legacy alias kept so old settings still deserialize; it maps to
/// Soniox (the current default), matching the frontend migration semantics.
pub fn resolve_live_sound_provider(settings: &AppSettings) -> TranscriptionProvider {
    match settings.live_sound_transcription_provider {
        LiveSoundTranscriptionProvider::System => TranscriptionProvider::RemoteSoniox,
        LiveSoundTranscriptionProvider::RemoteSoniox => TranscriptionProvider::RemoteSoniox,
        LiveSoundTranscriptionProvider::RemoteDeepgram => TranscriptionProvider::RemoteDeepgram,
        LiveSoundTranscriptionProvider::RemoteOpenAiCompatible => {
            TranscriptionProvider::RemoteOpenAiCompatible
        }
    }
}

impl ModelUnloadTimeout {
    pub fn to_minutes(self) -> Option<u64> {
        match self {
            ModelUnloadTimeout::Never => None,
            ModelUnloadTimeout::Immediately => Some(0), // Special case for immediate unloading
            ModelUnloadTimeout::Min2 => Some(2),
            ModelUnloadTimeout::Min5 => Some(5),
            ModelUnloadTimeout::Min10 => Some(10),
            ModelUnloadTimeout::Min15 => Some(15),
            ModelUnloadTimeout::Hour1 => Some(60),
            ModelUnloadTimeout::Sec5 => Some(0), // Special case for debug - handled separately
        }
    }

    pub fn to_seconds(self) -> Option<u64> {
        match self {
            ModelUnloadTimeout::Never => None,
            ModelUnloadTimeout::Immediately => Some(0), // Special case for immediate unloading
            ModelUnloadTimeout::Sec5 => Some(5),
            _ => self.to_minutes().map(|m| m * 60),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Type)]
#[serde(rename_all = "snake_case")]
pub enum SoundTheme {
    Marimba,
    Pop,
    Custom,
}

impl SoundTheme {
    fn as_str(&self) -> &'static str {
        match self {
            SoundTheme::Marimba => "marimba",
            SoundTheme::Pop => "pop",
            SoundTheme::Custom => "custom",
        }
    }

    pub fn to_start_path(&self) -> String {
        format!("resources/{}_start.wav", self.as_str())
    }

    pub fn to_stop_path(&self) -> String {
        format!("resources/{}_stop.wav", self.as_str())
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SecretMap(HashMap<String, String>);

impl fmt::Debug for SecretMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted: HashMap<&String, &str> = self
            .0
            .iter()
            .map(|(key, value)| (key, if value.is_empty() { "" } else { "[REDACTED]" }))
            .collect();
        redacted.fmt(f)
    }
}

impl std::ops::Deref for SecretMap {
    type Target = HashMap<String, String>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SecretMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(transparent)]
pub struct SecretString(String);

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            "".fmt(f)
        } else {
            "[REDACTED]".fmt(f)
        }
    }
}

impl std::ops::Deref for SecretString {
    type Target = String;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SecretString {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl PartialEq<String> for SecretString {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

impl PartialEq<SecretString> for String {
    fn eq(&self, other: &SecretString) -> bool {
        *self == other.0
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(transparent)]
pub struct SecretOptionString(Option<String>);

impl fmt::Debug for SecretOptionString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.as_deref() {
            Some("") => Some("").fmt(f),
            Some(_) => Some("[REDACTED]").fmt(f),
            None => None::<&str>.fmt(f),
        }
    }
}

impl std::ops::Deref for SecretOptionString {
    type Target = Option<String>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SecretOptionString {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<Option<String>> for SecretOptionString {
    fn from(value: Option<String>) -> Self {
        Self(value)
    }
}

/* still handy for composing the initial JSON in the store ------------- */
#[derive(Serialize, Deserialize, Debug, Clone, Type)]
pub struct AppSettings {
    pub bindings: HashMap<String, ShortcutBinding>,
    pub push_to_talk: bool,
    #[serde(default)]
    pub auto_shortcut_activation: bool,
    #[serde(default)]
    pub allow_shared_profile_shortcuts: bool,
    #[serde(default = "default_shortcut_hold_threshold_ms")]
    pub shortcut_hold_threshold_ms: u32,
    #[serde(default)]
    pub preview_output_only_enabled: bool,
    pub audio_feedback: bool,
    #[serde(default)]
    pub result_ready_audio_feedback: bool,
    #[serde(default = "default_audio_feedback_volume")]
    pub audio_feedback_volume: f32,
    #[serde(default = "default_sound_theme")]
    pub sound_theme: SoundTheme,
    #[serde(default = "default_start_hidden")]
    pub start_hidden: bool,
    #[serde(default)]
    pub first_start_wizard_skipped: bool,
    #[serde(default)]
    pub never_launch_webview: bool,
    /// Windows: destroy the main window's WebView whenever the window is closed.
    #[serde(default)]
    pub unload_webview_on_close: bool,
    #[serde(default)]
    pub show_speech_only_mode_in_tray: bool,
    #[serde(default = "default_autostart_enabled")]
    pub autostart_enabled: bool,
    #[serde(default)]
    pub autostart_as_admin_enabled: bool,
    /// Hide "(Administrator)" from the main window title while administrator
    /// autostart is on. The tray always shows it.
    #[serde(default)]
    pub hide_admin_in_window_title: bool,
    #[serde(default = "default_show_tray_icon")]
    pub show_tray_icon: bool,
    #[serde(default = "default_true")]
    pub show_tray_shortcut_guide: bool,
    #[serde(default)]
    pub show_tray_shortcut_guide_in_main_menu: bool,
    #[serde(default)]
    pub tray_icon_blinking_enabled: bool,
    #[serde(default = "default_true")]
    pub tray_icon_blink_on_recording: bool,
    #[serde(default = "default_true")]
    pub tray_icon_blink_on_processing: bool,
    #[serde(default = "default_tray_icon_blink_frequency_hz")]
    pub tray_icon_blink_frequency_hz: f64,
    #[serde(default = "default_update_checks_enabled")]
    pub update_checks_enabled: bool,
    #[serde(default = "default_model")]
    pub selected_model: String,
    /// Local models this build could actually run, newest first. A build that no
    /// longer knows `selected_model` (for example after switching between a dev and
    /// a release build) falls back to the most recent entry it does have.
    #[serde(default)]
    pub recent_local_models: Vec<String>,
    /// Skip the explanation dialog when an unavailable local model is replaced.
    #[serde(default)]
    pub auto_switch_unavailable_model: bool,
    #[serde(default = "default_transcription_provider")]
    pub transcription_provider: TranscriptionProvider,
    #[serde(default = "default_remote_stt_settings")]
    pub remote_stt: RemoteSttSettings,
    /// Global thinking level for the GPT-6.3 Astra speech-to-text routes
    /// (Codex sign-in, OpenAI, OpenRouter). One of `low`, `medium`, `high`, `xhigh`.
    #[serde(default = "default_astra_reasoning_effort")]
    pub astra_reasoning_effort: String,
    /// System prompts for the GPT-6.3 Astra speech-to-text routes. The built-in
    /// prompt (`ASTRA_DEFAULT_PROMPT_ID`) cannot be deleted.
    #[serde(default = "default_astra_prompts")]
    pub astra_prompts: Vec<LLMPrompt>,
    /// Built-in prompt version the user has. An older one means that they edited the
    /// built-in prompt and have not yet decided about the new text.
    #[serde(default)]
    pub astra_default_prompt_version: u32,
    /// Selected Astra prompt; the built-in prompt is used when unset or unknown.
    #[serde(default)]
    pub astra_selected_prompt_id: Option<String>,
    /// System prompts of Gemini 4 Neon, independent of the other models.
    #[serde(default)]
    pub gemini_neon_prompts: LlmSttPromptSet,
    /// System prompts of Gemini Helium, independent of the other models.
    #[serde(default)]
    pub gemini_helium_prompts: LlmSttPromptSet,
    /// Runtime only: the LLM speech-to-text prompt rendered when a recording started,
    /// so its warm session and its transcription get the same text.
    #[serde(skip)]
    pub recording_llm_stt_prompt: Option<String>,
    /// Legacy 1.0.61 keep-alive switch, migrated into `astra_codex_process_mode`
    /// and kept equal to its `Always` choice.
    #[serde(default)]
    pub astra_codex_keep_alive: bool,
    /// When the Codex sign-in route's app-server process runs between
    /// dictations (global). Each dictation still opens its own session.
    /// None only before settings repair. GUI app only.
    #[serde(default)]
    pub astra_codex_process_mode: Option<AstraCodexProcessMode>,
    /// Idle time before the `IdleTimeout` process mode stops the process.
    #[serde(default = "default_astra_codex_idle_timeout_minutes")]
    pub astra_codex_idle_timeout_minutes: u32,
    /// Ask for the faster, higher-usage service tier on all Astra routes
    /// (global, default off).
    #[serde(default)]
    pub astra_fast_mode: bool,
    #[serde(default)]
    pub llm_stt_audio_compression: LlmAudioCompression,
    /// Send compressed audio to OpenAI's Astra while recording (Debug, default off).
    #[serde(default)]
    pub llm_stt_stream_upload: bool,
    /// Allows explicitly selected Astra API fallback routes (global, default off).
    #[serde(default)]
    pub astra_codex_api_fallback: bool,
    /// Ordered, explicitly selected fallback routes after the primary Codex
    /// profile. None preserves the pre-chain API fallback selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub astra_fallback_chain: Option<Vec<AstraFallbackStep>>,
    /// Optional absolute timeout for the complete Astra route chain. None
    /// keeps the existing per-request timeout behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub astra_fallback_chain_timeout_minutes: Option<u32>,
    /// Cooldown for the primary Codex profile and legacy API fallback route.
    #[serde(default = "default_astra_fallback_cooldown_hours")]
    pub astra_codex_fallback_cooldown_hours: u32,
    /// Secret-free failure timestamps keyed by opaque route fingerprints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub astra_fallback_cooldowns: Vec<AstraFallbackCooldown>,
    /// Allows the Gemini Neon/Helium Antigravity route to continue through the
    /// API routes of its fallback chain (default off).
    #[serde(default)]
    pub gemini_llm_antigravity_api_fallback: bool,
    /// Ordered API routes after Antigravity. None means Google, then OpenRouter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_llm_fallback_chain: Option<Vec<GeminiLlmFallbackStep>>,
    /// Optional absolute timeout for the complete Gemini route chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_llm_fallback_chain_timeout_minutes: Option<u32>,
    /// Cooldown for the primary Antigravity route.
    #[serde(default = "default_astra_fallback_cooldown_hours")]
    pub gemini_llm_antigravity_fallback_cooldown_hours: u32,
    /// When the Antigravity speech-to-text process is kept running.
    #[serde(default = "default_gemini_llm_antigravity_process_mode")]
    pub gemini_llm_antigravity_process_mode: AstraCodexProcessMode,
    #[serde(default = "default_astra_codex_idle_timeout_minutes")]
    pub gemini_llm_antigravity_idle_timeout_minutes: u32,
    /// Independent model choice for Transcribe File. None inherits the current
    /// Speech / Mic selection until the user chooses a file-specific model.
    #[serde(default)]
    pub file_transcription_model_selection: Option<SttModelSelection>,
    /// Per-model file settings. Switching models restores the matching entry.
    #[serde(default)]
    pub file_transcription_model_configs: HashMap<String, FileTranscriptionModelConfig>,
    /// File-workflow Soniox diarization. None migrates from the legacy shared value.
    #[serde(default)]
    pub file_soniox_enable_speaker_diarization: Option<bool>,
    #[serde(default)]
    pub file_soniox_language_hints: Option<Vec<String>>,
    #[serde(default)]
    pub file_soniox_enable_language_identification: Option<bool>,
    /// File-workflow Deepgram diarization. None migrates from the legacy shared value.
    #[serde(default)]
    pub file_deepgram_diarize: Option<bool>,
    #[serde(default)]
    pub file_deepgram_multichannel: Option<bool>,
    /// Independent model choice for Live Monitor. None keeps the legacy
    /// provider-specific selection behavior.
    #[serde(default)]
    pub live_sound_model_selection: Option<SttModelSelection>,
    /// Gemini mode used only by Live Monitor. None migrates the legacy shared value.
    #[serde(default)]
    pub live_sound_gemini_mode: Option<GeminiTranscriptionMode>,
    #[serde(default)]
    pub openai_realtime_whisper_delay: OpenAiRealtimeWhisperDelay,
    #[serde(default)]
    pub openai_realtime_whisper_keywords: String,
    #[serde(default)]
    pub openai_realtime_whisper_flatten_enabled: bool,
    #[serde(default = "default_soniox_model")]
    pub soniox_model: String,
    #[serde(default = "default_soniox_timeout_seconds")]
    pub soniox_timeout_seconds: u32,
    #[serde(default = "default_soniox_live_enabled")]
    pub soniox_live_enabled: bool,
    #[serde(default = "default_soniox_language_hints")]
    pub soniox_language_hints: Vec<String>,
    /// Gemini exact BCP-47 locale, `auto`, or `os_input`.
    #[serde(default = "default_gemini_language_code")]
    pub gemini_language_code: String,
    #[serde(default)]
    pub gemini_custom_vocabulary: Vec<String>,
    #[serde(default)]
    pub gemini_live_mode: GeminiTranscriptionMode,
    #[serde(default = "default_true")]
    pub gemini_live_early_finalization_enabled: bool,
    #[serde(default = "default_gemini_early_finalization_delay_ms")]
    pub gemini_live_early_finalization_delay_ms: u32,
    /// Add one separator space when ordinary Gemini Live dictation is finalized early.
    #[serde(default = "default_true")]
    pub gemini_live_early_finalization_append_space: bool,
    /// Batch Gemini mode used by ordinary dictation. None migrates the former shared file value.
    #[serde(default)]
    pub gemini_dictation_mode: Option<GeminiTranscriptionMode>,
    #[serde(default)]
    pub gemini_file_mode: GeminiTranscriptionMode,
    #[serde(default)]
    pub gemini_file_diarization: bool,
    #[serde(default)]
    pub soniox_context_general_json: String,
    #[serde(default)]
    pub soniox_context_text: String,
    #[serde(default)]
    pub soniox_context_terms: Vec<String>,
    #[serde(default = "default_false")]
    pub soniox_use_profile_language_hint_only: bool,
    #[serde(default = "default_false")]
    pub soniox_language_hints_strict: bool,
    #[serde(default = "default_true")]
    pub soniox_enable_endpoint_detection: bool,
    #[serde(default = "default_soniox_max_endpoint_delay_ms")]
    pub soniox_max_endpoint_delay_ms: u32,
    #[serde(default = "default_soniox_endpoint_sensitivity")]
    pub soniox_endpoint_sensitivity: f32,
    #[serde(default = "default_true")]
    pub soniox_enable_language_identification: bool,
    #[serde(default = "default_true")]
    pub soniox_enable_speaker_diarization: bool,
    #[serde(default = "default_soniox_keepalive_interval_seconds")]
    pub soniox_keepalive_interval_seconds: u32,
    #[serde(default = "default_soniox_live_finalize_timeout_ms")]
    pub soniox_live_finalize_timeout_ms: u32,
    #[serde(default = "default_false")]
    pub soniox_live_instant_stop: bool,
    #[serde(default = "default_false")]
    pub soniox_optimize_delivery_preconnect_enabled: bool,
    #[serde(default = "default_false")]
    pub soniox_realtime_fuzzy_correction_enabled: bool,
    #[serde(default = "default_false")]
    pub soniox_realtime_keep_safety_buffer_enabled: bool,
    #[serde(default = "default_deepgram_model")]
    pub deepgram_model: String,
    #[serde(default = "default_deepgram_timeout_seconds")]
    pub deepgram_timeout_seconds: u32,
    #[serde(default = "default_deepgram_live_enabled")]
    pub deepgram_live_enabled: bool,
    #[serde(default = "default_deepgram_keepalive_interval_seconds")]
    pub deepgram_keepalive_interval_seconds: u32,
    #[serde(default = "default_deepgram_live_finalize_timeout_ms")]
    pub deepgram_live_finalize_timeout_ms: u32,
    #[serde(default = "default_false")]
    pub deepgram_live_instant_stop: bool,
    #[serde(default = "default_true")]
    pub deepgram_interim_results: bool,
    #[serde(default = "default_true")]
    pub deepgram_smart_format: bool,
    #[serde(default = "default_false")]
    pub deepgram_diarize: bool,
    #[serde(default = "default_true")]
    pub live_sound_enable_speaker_diarization: bool,
    #[serde(default = "default_true")]
    pub deepgram_endpointing_enabled: bool,
    #[serde(default = "default_deepgram_endpointing_ms")]
    pub deepgram_endpointing_ms: u32,
    /// ElevenLabs Scribe: drop filler words, false starts and non-speech sounds (`no_verbatim`).
    #[serde(default = "default_false")]
    pub elevenlabs_stt_no_verbatim: bool,
    /// ElevenLabs Scribe completed-recording/file requests: write numbers as digits
    /// (`numbers_format=digits`). The realtime API has no equivalent.
    #[serde(default = "default_false")]
    pub elevenlabs_stt_numbers_as_digits: bool,
    /// ElevenLabs Scribe completed-recording/file requests: keep sound tags such as "(laughter)".
    #[serde(default = "default_false")]
    pub elevenlabs_stt_tag_audio_events: bool,
    /// ElevenLabs Scribe: ask ElevenLabs not to keep audio or transcripts
    /// (`enable_logging=false`). Requires a plan that supports Zero Retention.
    #[serde(default)]
    pub elevenlabs_stt_zero_retention: bool,
    #[serde(default = "default_always_on_microphone")]
    pub always_on_microphone: bool,
    #[serde(default)]
    pub selected_microphone: Option<String>,
    /// Which microphone input channel to use. None averages all channels.
    #[serde(default)]
    pub selected_channel: Option<u16>,
    #[serde(default)]
    pub last_manual_microphone: Option<String>,
    #[serde(default = "default_false")]
    pub selected_microphone_auto_switch_enabled: bool,
    #[serde(default)]
    pub selected_microphone_name_pattern: String,
    #[serde(default)]
    pub clamshell_microphone: Option<String>,
    /// Microphone used exclusively by the Live Sound pipeline.
    /// `None` means fall back to `selected_microphone` (global default).
    #[serde(default)]
    pub live_sound_microphone: Option<String>,
    #[serde(default)]
    pub selected_output_device: Option<String>,
    #[serde(default = "default_live_sound_capture_source")]
    pub live_sound_capture_source: LiveSoundCaptureSource,
    #[serde(default)]
    pub live_sound_transcription_provider: LiveSoundTranscriptionProvider,
    #[serde(default = "default_live_sound_auto_stop_minutes")]
    pub live_sound_auto_stop_minutes: u32,
    /// Overrides for Live Monitor sessions — None means inherit global provider setting.
    #[serde(default)]
    pub live_sound_soniox_endpoint_detection: Option<bool>,
    #[serde(default)]
    pub live_sound_soniox_max_endpoint_delay_ms: Option<u32>,
    #[serde(default)]
    pub live_sound_deepgram_endpointing_enabled: Option<bool>,
    #[serde(default)]
    pub live_sound_deepgram_endpointing_ms: Option<u32>,
    #[serde(default = "default_translate_to_english")]
    pub translate_to_english: bool,
    #[serde(default = "default_selected_language")]
    pub selected_language: String,
    /// Languages the speaker wants the local detector to distinguish, in preference order.
    #[serde(default)]
    pub spoken_languages: Vec<String>,
    #[serde(default)]
    pub language_detection: crate::language_detection::LanguageDetectionMode,
    #[serde(default = "default_language_detection_window_secs")]
    pub language_detection_window_secs: u32,
    #[serde(default)]
    pub chinese_script: ChineseScript,
    #[serde(default = "default_overlay_position")]
    pub overlay_position: OverlayPosition,
    // The JSON normalization step derives this from legacy `overlay_position`
    // before defaults are merged, so an old explicit `none` remains disabled.
    #[serde(default = "default_recording_overlay_enabled")]
    pub recording_overlay_enabled: bool,
    #[serde(default)]
    pub auto_position_allow_reserved_areas: bool,
    #[serde(default)]
    pub recording_overlay_use_manual_position: bool,
    #[serde(default)]
    pub recording_overlay_has_saved_custom_position: bool,
    #[serde(default)]
    pub recording_overlay_manual_position_uses_physical_px: bool,
    #[serde(default = "default_recording_overlay_custom_x_px")]
    pub recording_overlay_custom_x_px: i32,
    #[serde(default = "default_recording_overlay_custom_y_px")]
    pub recording_overlay_custom_y_px: i32,
    /// Auto-hide duration for error overlay in milliseconds.
    #[serde(default = "default_error_overlay_auto_hide_ms")]
    pub error_overlay_auto_hide_ms: u64,
    /// Show runtime errors in the recording overlay.
    #[serde(default = "default_true")]
    pub error_feedback_enabled: bool,
    #[serde(default)]
    pub recording_overlay_custom_enabled: bool,
    #[serde(default)]
    pub recording_overlay_show_drag_grip: bool,
    #[serde(default = "default_recording_overlay_entrance_animation")]
    pub recording_overlay_entrance_animation: RecordingOverlayEntranceAnimation,
    #[serde(default = "default_recording_overlay_exit_animation")]
    pub recording_overlay_exit_animation: RecordingOverlayExitAnimation,
    #[serde(default)]
    pub low_memory_overlay_design: LowMemoryOverlayDesign,
    #[serde(default = "default_true")]
    pub low_memory_overlay_enabled: bool,
    #[serde(default)]
    pub low_memory_overlay_in_normal_mode: bool,
    /// `#RRGGBB`, or empty for the own colors of the design.
    #[serde(default)]
    pub low_memory_overlay_color: String,
    #[serde(default = "default_recording_overlay_theme")]
    pub recording_overlay_theme: RecordingOverlayTheme,
    #[serde(default = "default_recording_overlay_background_mode")]
    pub recording_overlay_background_mode: RecordingOverlayBackgroundMode,
    #[serde(default = "default_recording_overlay_material_mode")]
    pub recording_overlay_material_mode: RecordingOverlayMaterialMode,
    #[serde(default = "default_recording_overlay_centerpiece_mode")]
    pub recording_overlay_centerpiece_mode: RecordingOverlayCenterpieceMode,
    #[serde(default = "default_recording_overlay_animated_border_mode")]
    pub recording_overlay_animated_border_mode: RecordingOverlayAnimatedBorderMode,
    #[serde(default = "default_true")]
    pub recording_overlay_show_status_icon: bool,
    #[serde(default = "default_recording_overlay_status_icon_style")]
    pub recording_overlay_status_icon_style: RecordingOverlayStatusIconStyle,
    /// Keeps the cancel button clickable but draws nothing in its place.
    #[serde(default)]
    pub recording_overlay_cancel_button_invisible: bool,
    #[serde(default = "default_true")]
    pub recording_overlay_show_cancel_button: bool,
    #[serde(default = "default_recording_overlay_bar_count")]
    pub recording_overlay_bar_count: u8,
    #[serde(default = "default_recording_overlay_width_px")]
    pub recording_overlay_width_px: u16,
    #[serde(default = "default_recording_overlay_bar_width_px")]
    pub recording_overlay_bar_width_px: u8,
    #[serde(default = "default_recording_overlay_bar_style")]
    pub recording_overlay_bar_style: RecordingOverlayBarStyle,
    #[serde(default = "default_recording_overlay_accent_color")]
    pub recording_overlay_accent_color: String,
    #[serde(default = "default_recording_overlay_status_icon_color")]
    pub recording_overlay_status_icon_color: String,
    #[serde(default = "default_recording_overlay_cancel_icon_color")]
    pub recording_overlay_cancel_icon_color: String,
    #[serde(default = "default_recording_overlay_surface_base_color")]
    pub recording_overlay_surface_base_color: String,
    #[serde(default = "default_recording_overlay_body_background_color")]
    pub recording_overlay_body_background_color: String,
    #[serde(default)]
    pub recording_overlay_audio_reactive_scale: bool,
    #[serde(default = "default_recording_overlay_audio_reactive_scale_max_percent")]
    pub recording_overlay_audio_reactive_scale_max_percent: u8,
    #[serde(default = "default_recording_overlay_voice_sensitivity_percent")]
    pub recording_overlay_voice_sensitivity_percent: u8,
    #[serde(default = "default_recording_overlay_animation_softness_percent")]
    pub recording_overlay_animation_softness_percent: u8,
    #[serde(default = "default_recording_overlay_depth_parallax_percent")]
    pub recording_overlay_depth_parallax_percent: u8,
    #[serde(default = "default_recording_overlay_opacity_percent")]
    pub recording_overlay_opacity_percent: u8,
    #[serde(default)]
    pub recording_overlay_silence_fade: bool,
    #[serde(default = "default_recording_overlay_silence_opacity_percent")]
    pub recording_overlay_silence_opacity_percent: u8,
    #[serde(default = "default_recording_overlay_decapitalize_indicator_mode")]
    pub recording_overlay_decapitalize_indicator_mode: RecordingOverlayDecapitalizeIndicatorMode,
    #[serde(default)]
    pub recording_overlay_decapitalize_indicator_custom_text: String,
    #[serde(default = "default_recording_overlay_decapitalize_indicator_font_family")]
    pub recording_overlay_decapitalize_indicator_font_family: String,
    #[serde(default = "default_recording_overlay_decapitalize_indicator_font_size_px")]
    pub recording_overlay_decapitalize_indicator_font_size_px: u8,
    #[serde(default = "default_recording_overlay_decapitalize_indicator_color")]
    pub recording_overlay_decapitalize_indicator_color: String,
    #[serde(default)]
    pub recording_overlay_user_presets: Vec<RecordingOverlayUserPreset>,
    #[serde(default = "default_soniox_live_preview_enabled")]
    pub soniox_live_preview_enabled: bool,
    #[serde(default = "default_soniox_live_preview_position")]
    pub soniox_live_preview_position: SonioxLivePreviewPosition,
    #[serde(default = "default_soniox_live_preview_cursor_offset_px")]
    pub soniox_live_preview_cursor_offset_px: u16,
    #[serde(default = "default_soniox_live_preview_custom_x_px")]
    pub soniox_live_preview_custom_x_px: i32,
    #[serde(default = "default_soniox_live_preview_custom_y_px")]
    pub soniox_live_preview_custom_y_px: i32,
    #[serde(default = "default_soniox_live_preview_size")]
    pub soniox_live_preview_size: SonioxLivePreviewSize,
    #[serde(default = "default_soniox_live_preview_custom_width_px")]
    pub soniox_live_preview_custom_width_px: u16,
    #[serde(default = "default_soniox_live_preview_custom_height_px")]
    pub soniox_live_preview_custom_height_px: u16,
    #[serde(default = "default_soniox_live_preview_theme")]
    pub soniox_live_preview_theme: SonioxLivePreviewTheme,
    #[serde(default = "default_soniox_live_preview_opacity_percent")]
    pub soniox_live_preview_opacity_percent: u8,
    #[serde(default = "default_soniox_live_preview_font_color")]
    pub soniox_live_preview_font_color: String,
    #[serde(default = "default_soniox_live_preview_interim_font_color")]
    pub soniox_live_preview_interim_font_color: String,
    #[serde(default = "default_soniox_live_preview_accent_color")]
    pub soniox_live_preview_accent_color: String,
    #[serde(default = "default_soniox_live_preview_interim_opacity_percent")]
    pub soniox_live_preview_interim_opacity_percent: u8,
    /// Model IDs whose native streaming output is pasted incrementally while recording.
    /// Only committed chunks are ever sent to the active application.
    #[serde(default)]
    pub native_streaming_live_output_models: Vec<String>,
    /// Keep Voxtral's tentative tail visible long enough to read in Live Preview.
    #[serde(default = "default_native_streaming_show_interim_longer")]
    pub native_streaming_show_interim_longer: bool,
    /// Per-model latency presets for native transcribe.cpp streaming.
    /// Missing entries intentionally preserve the runtime's accurate defaults.
    #[serde(default)]
    pub native_streaming_latency_presets: HashMap<String, NativeStreamingLatencyPreset>,
    #[serde(default)]
    pub soniox_live_preview_close_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_clear_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_flush_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_process_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_insert_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_delete_until_dot_or_comma_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_delete_until_dot_hotkey: String,
    #[serde(default)]
    pub soniox_live_preview_delete_last_word_hotkey: String,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_clear_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_flush_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_process_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_insert_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_delete_until_dot_or_comma_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_delete_until_dot_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_delete_last_word_button: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_ctrl_backspace_delete_last_word: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_backspace_delete_last_char: bool,
    #[serde(default = "default_true")]
    pub soniox_live_preview_show_drag_grip: bool,
    #[serde(
        default = "default_local_preview_auto_flush_enabled",
        alias = "soniox_live_preview_local_auto_flush_enabled"
    )]
    pub local_preview_auto_flush_enabled: bool,
    #[serde(
        default = "default_local_preview_auto_flush_interval_ms",
        alias = "soniox_live_preview_local_auto_flush_interval_ms"
    )]
    pub local_preview_auto_flush_interval_ms: u64,
    #[serde(
        default = "default_local_preview_auto_flush_overlap_ms",
        alias = "soniox_live_preview_local_auto_flush_overlap_ms"
    )]
    pub local_preview_auto_flush_overlap_ms: u16,
    #[serde(default)]
    pub soniox_live_preview_sliding_lm_window_enabled: bool,
    #[serde(default = "default_soniox_live_preview_sliding_lm_window_prompt")]
    pub soniox_live_preview_sliding_lm_window_prompt: String,
    #[serde(default = "default_soniox_live_preview_sliding_lm_window_tail_words")]
    pub soniox_live_preview_sliding_lm_window_tail_words: u16,
    #[serde(default = "default_debug_mode")]
    pub debug_mode: bool,
    #[serde(default = "default_log_level")]
    pub log_level: LogLevel,
    /// Allow recognized speech to appear in release diagnostic logs.
    /// API-key/secret logging is controlled independently.
    #[serde(default)]
    pub log_transcription_text: bool,
    #[serde(default)]
    pub custom_words: Vec<String>,
    #[serde(default = "default_custom_words_enabled")]
    pub custom_words_enabled: bool,
    #[serde(default = "default_custom_words_ngram_enabled")]
    pub custom_words_ngram_enabled: bool,
    #[serde(default)]
    pub model_unload_timeout: ModelUnloadTimeout,
    #[serde(default = "default_word_correction_threshold")]
    pub word_correction_threshold: f64,
    #[serde(default = "default_history_limit")]
    pub history_limit: usize,
    #[serde(default = "default_recording_retention_period")]
    pub recording_retention_period: RecordingRetentionPeriod,
    #[serde(default)]
    pub dictation_stats_enabled: bool,
    #[serde(default)]
    pub dictation_word_count: u64,
    #[serde(default)]
    pub dictation_word_count_since_ms: Option<i64>,
    #[serde(default)]
    pub dictation_character_count: u64,
    #[serde(default)]
    pub dictation_character_count_since_ms: Option<i64>,
    #[serde(default)]
    pub paste_method: PasteMethod,
    /// Linux direct-typing tool; `Auto` picks one for the session type.
    #[serde(default)]
    pub typing_tool: TypingTool,
    /// Script run by the External Script paste method.
    #[serde(default)]
    pub external_script_path: Option<String>,
    /// Use script stdout as text for app-managed direct insertion.
    #[serde(default)]
    pub external_script_capture_stdout: bool,
    #[serde(default = "default_paste_delay_ms")]
    pub paste_delay_ms: u64,
    /// Convert LF to CRLF before clipboard paste (fixes newlines on Windows)
    #[serde(default = "default_true")]
    pub convert_lf_to_crlf: bool,
    #[serde(default)]
    pub clipboard_handling: ClipboardHandling,
    #[serde(default = "default_true")]
    pub clipboard_history_allowed: bool,
    #[serde(default = "default_auto_submit")]
    pub auto_submit: bool,
    #[serde(default)]
    pub auto_submit_key: AutoSubmitKey,
    #[serde(default)]
    pub transcription_output_defaults: ProfileOutputSettings,
    #[serde(default = "default_post_process_enabled")]
    pub post_process_enabled: bool,
    /// Insert the streamed LLM answer live into the target window while it is generated.
    #[serde(default)]
    pub post_process_live_stream_insert: bool,
    /// Skip automatic LLM post-processing when a dictation has fewer words than
    /// `post_process_skip_short_min_words`.
    #[serde(default)]
    pub post_process_skip_short_enabled: bool,
    /// Minimum word count required to run automatic LLM post-processing when
    /// `post_process_skip_short_enabled` is enabled (clamped to 1..=500).
    #[serde(default = "default_post_process_skip_short_min_words")]
    pub post_process_skip_short_min_words: u32,
    #[serde(default)]
    pub beta_cli_post_processing_enabled: bool,
    #[serde(default)]
    pub post_process_cli: CliSettings,
    #[serde(default = "default_post_process_provider_id")]
    pub post_process_provider_id: String,
    #[serde(default = "default_post_process_providers")]
    pub post_process_providers: Vec<PostProcessProvider>,
    #[serde(default = "default_post_process_api_keys")]
    pub post_process_api_keys: SecretMap,
    #[serde(default = "default_post_process_models")]
    pub post_process_models: HashMap<String, String>,
    #[serde(default = "default_post_process_prompts")]
    pub post_process_prompts: Vec<LLMPrompt>,
    #[serde(default)]
    pub custom_prompt_variables: Vec<CustomPromptVariable>,
    #[serde(default)]
    pub post_process_selected_prompt_id: Option<String>,
    #[serde(default = "default_post_process_benchmark_collapsed")]
    pub post_process_benchmark_collapsed: bool,
    #[serde(default = "default_post_process_benchmark_system_prompt")]
    pub post_process_benchmark_system_prompt: String,
    #[serde(default = "default_post_process_benchmark_user_message")]
    pub post_process_benchmark_user_message: String,
    #[serde(default)]
    pub post_process_benchmark_log: Vec<LlmPostProcessBenchmarkResult>,
    /// When true, the benchmark uses the currently selected post-processing prompt as the system
    /// prompt instead of the separate custom benchmark system prompt field.
    #[serde(default = "default_true")]
    pub post_process_benchmark_use_selected_prompt: bool,
    /// When true, the benchmark asks for a streamed answer and measures time to first token.
    #[serde(default = "default_true")]
    pub post_process_benchmark_stream: bool,
    /// Whether ${short_prev_transcript} is enabled in LLM prompt templates.
    #[serde(default = "default_true")]
    pub llm_context_prev_transcript_enabled: bool,
    /// Max words retained for ${short_prev_transcript}.
    #[serde(default = "default_llm_context_prev_transcript_max_words")]
    pub llm_context_prev_transcript_max_words: usize,
    /// Expiry window (seconds) for ${short_prev_transcript}.
    #[serde(default = "default_llm_context_prev_transcript_expiry_seconds")]
    pub llm_context_prev_transcript_expiry_seconds: u64,
    #[serde(default = "default_ai_replace_system_prompt")]
    pub ai_replace_system_prompt: String,
    #[serde(default = "default_ai_replace_user_prompt")]
    pub ai_replace_user_prompt: String,
    #[serde(default = "default_ai_replace_max_chars")]
    pub ai_replace_max_chars: usize,
    #[serde(default = "default_ai_replace_restore_on_error")]
    pub ai_replace_restore_on_error: bool,
    #[serde(default = "default_true")]
    pub ai_replace_protect_target: bool,
    /// Foreground window at AI Replace start, scoped to this recording.
    #[serde(skip)]
    pub ai_replace_target_window: Option<usize>,
    #[serde(default = "default_ai_replace_allow_no_selection")]
    pub ai_replace_allow_no_selection: bool,
    #[serde(default = "default_ai_replace_no_selection_system_prompt")]
    pub ai_replace_no_selection_system_prompt: String,
    #[serde(default = "default_ai_replace_no_selection_user_prompt")]
    pub ai_replace_no_selection_user_prompt: String,
    #[serde(default = "default_ai_replace_allow_quick_tap")]
    pub ai_replace_allow_quick_tap: bool,
    #[serde(default = "default_ai_replace_quick_tap_threshold_ms")]
    pub ai_replace_quick_tap_threshold_ms: u32,
    #[serde(default = "default_ai_replace_quick_tap_system_prompt")]
    pub ai_replace_quick_tap_system_prompt: String,
    #[serde(default = "default_ai_replace_user_prompt")]
    pub ai_replace_quick_tap_user_prompt: String,
    /// AI Replace LLM provider ID (separate from post-processing)
    #[serde(default)]
    pub ai_replace_provider_id: Option<String>,
    /// AI Replace API keys per provider
    #[serde(default)]
    pub ai_replace_api_keys: SecretMap,
    /// AI Replace models per provider
    #[serde(default)]
    pub ai_replace_models: HashMap<String, String>,
    #[serde(default = "default_send_to_extension_with_selection_system_prompt")]
    pub send_to_extension_with_selection_system_prompt: String,
    #[serde(default = "default_send_to_extension_with_selection_user_prompt")]
    pub send_to_extension_with_selection_user_prompt: String,
    /// Whether the "Send Transcription to Extension" action is enabled (risky feature)
    #[serde(default)]
    pub send_to_extension_enabled: bool,
    #[serde(default = "default_true")]
    pub send_to_extension_push_to_talk: bool,
    /// Whether the "Send Transcription + Selection to Extension" action is enabled (risky feature)
    #[serde(default)]
    pub send_to_extension_with_selection_enabled: bool,
    #[serde(default = "default_true")]
    pub send_to_extension_with_selection_push_to_talk: bool,
    #[serde(default = "default_true")]
    pub send_to_extension_with_selection_allow_no_voice: bool,
    #[serde(default = "default_quick_tap_threshold_ms")]
    pub send_to_extension_with_selection_quick_tap_threshold_ms: u32,
    #[serde(default)]
    pub send_to_extension_with_selection_no_voice_system_prompt: String,
    #[serde(default = "default_true")]
    pub ai_replace_selection_push_to_talk: bool,
    #[serde(default)]
    pub mute_while_recording: bool,
    /// Mute microphone recordings before readiness/start feedback, and skip the start sound.
    #[serde(default)]
    pub mute_immediately: bool,
    #[serde(default)]
    pub pause_media_while_recording: bool,
    /// Start a recording requested while the previous one is processing once
    /// that processing finishes, instead of ignoring the request.
    #[serde(default)]
    pub queue_recording_during_processing: bool,
    /// Save cancelled dictation recordings to History as playable audio entries
    /// without transcribing or pasting them (Advanced, default off).
    #[serde(default)]
    pub save_cancelled_recordings_in_history: bool,
    #[serde(default = "default_filter_silence")]
    pub filter_silence: bool,
    #[serde(default)]
    pub vad_backend: VadBackend,
    #[serde(default)]
    pub dictation_whisper_chunking: bool,
    #[serde(default = "default_whisper_chunk_min_secs")]
    pub whisper_chunk_min_secs: u32,
    #[serde(default = "default_whisper_chunk_max_secs")]
    pub whisper_chunk_max_secs: u32,
    #[serde(default = "default_file_transcription_chunking_mode")]
    pub file_transcription_chunking_mode: FileTranscriptionChunkingMode,
    #[serde(default = "default_file_transcription_chunking_max_minutes")]
    pub file_transcription_chunking_max_minutes: f32,
    /// Optional microphone-only preamp in dB, saved per microphone device name.
    #[serde(default = "default_microphone_input_boost_db_by_device")]
    pub microphone_input_boost_db_by_device: HashMap<String, f32>,
    /// Optional microphone-only preamp in dB (0.0-12.0). Zero keeps the capture path vanilla.
    #[serde(default = "default_microphone_input_boost_db")]
    pub microphone_input_boost_db: f32,
    /// Apply noise cancellation to microphone input before VAD and speech-to-text.
    #[serde(default = "default_false")]
    pub microphone_noise_cancellation_enabled: bool,
    /// Algorithm used by microphone noise cancellation (RNNoise or DPDFNet-4).
    #[serde(default)]
    pub microphone_noise_cancellation_method: MicrophoneNoiseCancellationMethod,
    #[serde(default = "default_connector_port")]
    pub connector_port: u16,
    #[serde(default = "default_connector_enabled")]
    pub connector_enabled: bool,
    #[serde(default = "default_connector_encryption_enabled")]
    pub connector_encryption_enabled: bool,
    #[serde(default = "default_connector_allow_any_cors")]
    pub connector_allow_any_cors: bool,
    #[serde(default = "default_connector_cors")]
    pub connector_cors: String,
    #[serde(default = "default_connector_auto_open_enabled")]
    pub connector_auto_open_enabled: bool,
    #[serde(default = "default_connector_auto_open_url")]
    pub connector_auto_open_url: String,
    #[serde(default = "default_screenshot_capture_method")]
    pub screenshot_capture_method: ScreenshotCaptureMethod,
    #[serde(default = "default_native_region_capture_mode")]
    pub native_region_capture_mode: NativeRegionCaptureMode,
    #[serde(default = "default_screenshot_capture_command")]
    pub screenshot_capture_command: String,
    #[serde(default = "default_screenshot_folder")]
    pub screenshot_folder: String,
    #[serde(default = "default_true")]
    pub screenshot_require_recent: bool,
    #[serde(default = "default_screenshot_timeout_seconds")]
    pub screenshot_timeout_seconds: u32,
    #[serde(default)]
    pub screenshot_include_subfolders: bool,
    #[serde(default = "default_true")]
    pub screenshot_allow_no_voice: bool,
    #[serde(default = "default_quick_tap_threshold_ms")]
    pub screenshot_quick_tap_threshold_ms: u32,
    #[serde(default = "default_screenshot_no_voice_default_prompt")]
    pub screenshot_no_voice_default_prompt: String,
    /// Whether the "Send Transcription + Screenshot to Extension" action is enabled (risky feature)
    #[serde(default)]
    pub send_screenshot_to_extension_enabled: bool,
    #[serde(default = "default_true")]
    pub send_screenshot_to_extension_push_to_talk: bool,
    /// Whether the "Draw on Screen while Talking" annotated screenshot workflow is enabled
    #[serde(default)]
    pub annotate_screenshot_enabled: bool,
    #[serde(default)]
    pub annotate_screenshot_push_to_talk: bool,
    #[serde(default = "default_annotate_screenshot_paste_delay_ms")]
    pub annotate_screenshot_paste_delay_ms: u32,
    #[serde(default = "default_app_language")]
    pub app_language: String,
    #[serde(default)]
    pub connector_password: SecretString,
    /// Whether the user explicitly set the connector password (disables auto-generation)
    #[serde(default)]
    pub connector_password_user_set: bool,
    /// New password the extension has not acknowledged yet. Both passwords are
    /// accepted until it does, however long the extension stays offline.
    #[serde(default)]
    pub connector_pending_password: SecretOptionString,
    /// Last extension export directory created by AivoRelay for the browser connector.
    #[serde(default)]
    pub connector_last_export_dir: String,
    /// Last exported extension identity used by AivoRelay for browser connector packaging.
    #[serde(default)]
    pub connector_last_export_extension_id: String,
    /// Last exported manifest key used for connector identity continuity across re-extracts.
    #[serde(default)]
    pub connector_last_export_manifest_key: String,
    /// Per-model transcription prompts (model_id -> prompt text)
    /// For Whisper: context/terms prompt. For Parakeet: comma-separated boost words.
    #[serde(default)]
    pub transcription_prompts: HashMap<String, String>,
    /// Custom transcription profiles with per-profile language/translation settings.
    /// Each profile creates a dynamic shortcut binding.
    #[serde(default)]
    pub transcription_profiles: Vec<TranscriptionProfile>,
    /// Saved speaker-name presets for diarized file transcription.
    #[serde(default)]
    pub diarization_speaker_name_profiles: Vec<DiarizationSpeakerNameProfile>,
    /// ID of the currently active profile. "default" means use global settings.
    /// When the main "Transcribe" shortcut is pressed, this profile's settings are used.
    #[serde(default = "default_active_profile_id")]
    pub active_profile_id: String,
    /// Whether to show an overlay notification when switching profiles
    #[serde(default = "default_true")]
    pub profile_switch_overlay_enabled: bool,
    /// Whether to automatically select transcription profiles based on foreground application rules
    #[serde(default)]
    pub automatic_app_profiles_enabled: bool,
    /// Whether to display the active foreground application in the recording overlay
    #[serde(default)]
    pub recording_overlay_show_app: bool,
    #[serde(default)]
    pub shared_shortcut_show_profile: bool,
    // ==================== Send Selected Text ====================
    #[serde(default)]
    pub send_selected_text: SendSelectedTextSettings,
    // ==================== Voice Command Center ====================
    /// Whether the Voice Command feature is enabled
    #[serde(default)]
    pub voice_command_enabled: bool,
    /// Push-to-talk mode for voice commands
    #[serde(default = "default_true")]
    pub voice_command_push_to_talk: bool,
    /// Predefined voice commands (trigger phrase -> script)
    #[serde(default)]
    pub voice_commands: Vec<VoiceCommand>,
    /// Default similarity threshold for fuzzy matching (0.0-1.0)
    #[serde(default = "default_voice_command_threshold")]
    pub voice_command_default_threshold: f64,
    /// Whether to use LLM fallback when no predefined command matches
    #[serde(default = "default_true")]
    pub voice_command_llm_fallback: bool,
    /// System prompt for LLM command generation
    #[serde(default = "default_voice_command_system_prompt")]
    pub voice_command_system_prompt: String,
    /// Default execution options for new voice commands and LLM fallback
    #[serde(default)]
    pub voice_command_defaults: VoiceCommandDefaults,
    // DEPRECATED: voice_command_template - kept for migration only
    #[serde(default)]
    pub voice_command_template: String,
    // DEPRECATED: voice_command_keep_window_open - kept for migration only
    #[serde(default)]
    pub voice_command_keep_window_open: bool,
    /// Whether to auto-run predefined commands after countdown (not LLM-generated)
    #[serde(default)]
    pub voice_command_auto_run: bool,
    /// Countdown seconds before auto-running predefined commands (1-10)
    #[serde(default = "default_voice_command_auto_run_seconds")]
    pub voice_command_auto_run_seconds: u32,
    // ==================== Extended Thinking / Reasoning ====================
    /// Whether to enable extended thinking (reasoning tokens) for post-processing LLM calls
    #[serde(default)]
    pub post_process_reasoning_enabled: bool,
    /// Token budget for post-processing extended thinking (min: 1024, default: 2048)
    #[serde(default = "default_reasoning_budget")]
    pub post_process_reasoning_budget: u32,
    /// Send one cheap request to the LLM provider when a recording that will
    /// be post-processed (or AI Replace) starts, so the connection is open when
    /// the text arrives. Global, default off.
    #[serde(default)]
    pub post_process_connection_warmup: bool,
    /// Whether to enable extended thinking for AI Replace LLM calls
    #[serde(default)]
    pub ai_replace_reasoning_enabled: bool,
    /// Token budget for AI Replace extended thinking (min: 1024, default: 2048)
    #[serde(default = "default_reasoning_budget")]
    pub ai_replace_reasoning_budget: u32,
    /// OFF modes learned from providers that rejected disabling reasoning, keyed by
    /// provider id, endpoint and model. Managed by `llm_reasoning`; never holds secrets.
    #[serde(default)]
    pub learned_reasoning_modes: HashMap<String, crate::llm_reasoning::LearnedReasoningMode>,
    // ==================== Voice Command LLM Settings ====================
    /// Voice Command LLM provider ID (separate from post-processing)
    #[serde(default)]
    pub voice_command_provider_id: Option<String>,
    /// Voice Command API keys per provider
    #[serde(default)]
    pub voice_command_api_keys: SecretMap,
    /// Voice Command models per provider
    #[serde(default)]
    pub voice_command_models: HashMap<String, String>,
    /// Whether to enable extended thinking for Voice Command LLM fallback
    #[serde(default)]
    pub voice_command_reasoning_enabled: bool,
    /// Token budget for Voice Command extended thinking (min: 1024, default: 2048)
    #[serde(default = "default_reasoning_budget")]
    pub voice_command_reasoning_budget: u32,
    // ==================== Voice Command Fuzzy Matching ====================
    /// Whether to use Levenshtein distance for character-level matching
    #[serde(default = "default_true")]
    pub voice_command_use_levenshtein: bool,
    /// Per-word Levenshtein threshold (0.0-1.0, lower = more tolerant of typos)
    #[serde(default = "default_voice_command_levenshtein_threshold")]
    pub voice_command_levenshtein_threshold: f64,
    /// Whether to use phonetic (Soundex) matching
    #[serde(default = "default_true")]
    pub voice_command_use_phonetic: bool,
    /// Phonetic match boost multiplier (0.0-1.0)
    #[serde(default = "default_voice_command_phonetic_boost")]
    pub voice_command_phonetic_boost: f64,
    /// Word similarity threshold - minimum score for a word pair to be considered matching
    #[serde(default = "default_voice_command_word_similarity_threshold")]
    pub voice_command_word_similarity_threshold: f64,
    /// Minimum share of a trigger phrase's words that must be spoken (0.0 = any fragment)
    #[serde(default = "default_voice_command_min_phrase_completeness")]
    pub voice_command_min_phrase_completeness: f64,
    // ==================== Beta Feature Flags ====================
    /// Whether Voice Commands beta feature is enabled in the UI (Debug menu toggle)
    #[serde(default = "default_true")]
    pub beta_voice_commands_enabled: bool,
    /// Whether experimental Notes are enabled (Debug menu toggle). Never on in Store builds.
    #[serde(default)]
    pub beta_notes_enabled: bool,
    /// Whether to show the bottom always-on-top toggle row in the floating voice button window
    #[serde(default)]
    pub voice_button_show_aot_toggle: bool,
    /// Whether clicking the close "x" once should close the floating voice button window
    #[serde(default)]
    pub voice_button_single_click_close: bool,
    // ==================== Text Replacement ====================
    /// Whether text replacement feature is enabled globally
    #[serde(default)]
    pub text_replacements_enabled: bool,
    /// List of text replacement rules
    #[serde(default)]
    pub text_replacements: Vec<TextReplacement>,
    /// Text-to-Speech provider, preprocessing, playback, and export settings.
    #[serde(default)]
    pub tts: TtsSettings,
    /// Whether to apply text replacements BEFORE LLM post-processing (default: after)
    /// When true: STT → Text Replacement → LLM → Output
    /// When false (default): STT → LLM → Text Replacement → Output
    #[serde(default)]
    pub text_replacements_before_llm: bool,
    /// Enable passive key monitoring to decapitalize the next inserted chunk after manual edits.
    #[serde(default)]
    pub text_replacement_decapitalize_after_edit_key_enabled: bool,
    /// Keyboard key (or shortcut) to monitor for manual edits. Default: backspace.
    #[serde(default = "default_text_replacement_decapitalize_after_edit_key")]
    pub text_replacement_decapitalize_after_edit_key: String,
    /// Enable an optional second monitored key for decapitalize-after-edit.
    /// When enabled, either primary OR secondary key can arm decapitalization.
    #[serde(default)]
    pub text_replacement_decapitalize_after_edit_secondary_key_enabled: bool,
    /// Optional secondary keyboard key (or shortcut) for manual edits. Default: delete.
    #[serde(default = "default_text_replacement_decapitalize_after_edit_secondary_key")]
    pub text_replacement_decapitalize_after_edit_secondary_key: String,
    /// How long the decapitalize trigger remains active after the monitored key is pressed.
    #[serde(default = "default_text_replacement_decapitalize_timeout_ms")]
    pub text_replacement_decapitalize_timeout_ms: u32,
    /// For standard (non-realtime) STT only: how long after stop-recording
    /// we keep monitoring for the edit key to arm decapitalization on the next output.
    #[serde(default = "default_text_replacement_decapitalize_standard_post_recording_monitor_ms")]
    pub text_replacement_decapitalize_standard_post_recording_monitor_ms: u32,
    /// Output whitespace policy for the leading boundary.
    /// - preserve: keep provider/processing output as-is
    /// - remove_if_present: remove leading whitespace
    /// - add_if_missing: prefix one leading space when missing
    #[serde(default)]
    pub output_whitespace_leading_mode: OutputWhitespaceMode,
    /// Output whitespace policy for the trailing boundary.
    /// - preserve: keep provider/processing output as-is
    /// - remove_if_present: remove trailing whitespace
    /// - add_if_missing: suffix one trailing space when missing
    #[serde(default)]
    pub output_whitespace_trailing_mode: OutputWhitespaceMode,
    /// Context-aware spacing and capitalization around the active cursor (opt-in, default OFF).
    #[serde(default)]
    pub smart_spacing_enabled: bool,
    /// When Smart Spacing is enabled, fix first-word capitalization mid-sentence and match
    /// replaced selection case.
    #[serde(default = "default_true")]
    pub smart_spacing_fix_case: bool,
    /// When Smart Spacing is enabled, remove AivoRelay's own stray trailing period when
    /// continuing an unfinished sentence.
    #[serde(default = "default_true")]
    pub smart_spacing_join_sentences: bool,
    // ==================== Audio Processing ====================
    /// Whether to filter filler words (uh, um, hmm, etc.) from transcriptions
    #[serde(default)]
    pub filler_word_filter_enabled: bool,
    /// Optional custom filler words. When set, overrides language defaults for filler filtering.
    #[serde(default)]
    pub custom_filler_words: Option<Vec<String>>,
    #[serde(default)]
    pub whisper_accelerator: WhisperAcceleratorSetting,
    #[serde(default)]
    pub ort_accelerator: OrtAcceleratorSetting,
    /// Stable transcribe.cpp device selector. Derived from `device_id` when
    /// available, otherwise the device name; never a process-local index.
    #[serde(
        default = "default_whisper_gpu_device",
        deserialize_with = "deserialize_whisper_gpu_device"
    )]
    pub whisper_gpu_device: Option<String>,
    /// Whether to strip invisible Unicode characters (zero-width spaces, BOM) from LLM output
    #[serde(default = "default_true")]
    pub zero_width_filter_enabled: bool,
    /// VAD (Voice Activity Detection) threshold for speech detection (0.1-0.9)
    /// Lower = more sensitive (captures quieter speech but may include noise)
    /// Higher = less sensitive (cleaner input but may cut off quiet speech)
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    // ==================== Shortcut Engine (Windows only) ====================
    /// Which shortcut engine to use for global hotkeys (Windows only)
    /// - "tauri": High performance, but doesn't support Caps Lock, Num Lock, modifier-only shortcuts
    /// - "handy_keys": Upstream backend with backend-side shortcut recording
    /// - "rdev": Supports all keys, but uses more CPU (processes every keystroke)
    #[serde(default)]
    pub shortcut_engine: ShortcutEngine,
    // ==================== Recording Auto-Stop ====================
    /// Whether the recording auto-stop safety timer is enabled
    #[serde(default)]
    pub recording_auto_stop_enabled: bool,
    /// Seconds before auto-stopping recording (10..7200, default 1800 = 30 min)
    #[serde(default = "default_recording_auto_stop_timeout_seconds")]
    pub recording_auto_stop_timeout_seconds: u32,
    /// When true, auto-stop pastes normally; when false, cancels/wipes the recording
    #[serde(default = "default_true")]
    pub recording_auto_stop_paste: bool,
    /// Whether VAD silence auto-stop is enabled for hands-free toggle dictation
    #[serde(default)]
    pub recording_silence_auto_stop_enabled: bool,
    /// Seconds of silence after speech before auto-stopping (1.0..=15.0, default 2.5)
    #[serde(default = "default_recording_silence_auto_stop_seconds")]
    pub recording_silence_auto_stop_seconds: f32,
    // ==================== Spoken End-Word ====================
    /// Finish a Toggle-mode live dictation when the transcript ends with an end phrase
    #[serde(default)]
    pub recording_spoken_end_word_enabled: bool,
    /// Phrases that finish the recording
    #[serde(default = "default_recording_spoken_end_word_phrases")]
    pub recording_spoken_end_word_phrases: Vec<String>,
    /// Remove the matched end phrase from the transcript
    #[serde(default = "default_true")]
    pub recording_spoken_end_word_strip: bool,
    /// Extra trailing capture time for local STT paths after hotkey release (0..1500 ms)
    #[serde(default)]
    pub extra_recording_buffer_ms: u64,
    /// Suppress empty dictation errors and cancel empty live taps below this duration.
    #[serde(default = "default_dictation_quick_tap_threshold_ms")]
    pub dictation_quick_tap_threshold_ms: u32,
    /// Keep the microphone stream alive briefly after stop to reduce startup latency.
    #[serde(default)]
    pub lazy_stream_close: bool,
    /// Play silent output on the selected Bluetooth headset while recording (macOS).
    #[serde(default)]
    pub airpods_mode: bool,
    // ==================== UI State ====================
    /// Whether the hotkey sidebar is pinned open
    #[serde(default)]
    pub sidebar_pinned: bool,
    /// Width of the hotkey sidebar in pixels
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: u32,
    // ==================== Window Geometry ====================
    /// Remember the main window size between sessions
    #[serde(default)]
    pub remember_window_size: bool,
    /// Remember the main window position between sessions
    #[serde(default)]
    pub remember_window_position: bool,
    /// Saved main window inner width in physical pixels (0 = not set)
    #[serde(default)]
    pub saved_window_width: u32,
    /// Saved main window inner height in physical pixels (0 = not set)
    #[serde(default)]
    pub saved_window_height: u32,
    /// Saved main window X position in physical pixels (i32::MIN = not set)
    #[serde(default = "default_saved_window_coord")]
    pub saved_window_x: i32,
    /// Saved main window Y position in physical pixels (i32::MIN = not set)
    #[serde(default = "default_saved_window_coord")]
    pub saved_window_y: i32,
}

fn default_language_detection_window_secs() -> u32 { 5 }

fn default_recording_auto_stop_timeout_seconds() -> u32 {
    1800
}

pub const MIN_RECORDING_SILENCE_AUTO_STOP_SECONDS: f32 = 1.0;
pub const MAX_RECORDING_SILENCE_AUTO_STOP_SECONDS: f32 = 15.0;
pub const DEFAULT_RECORDING_SILENCE_AUTO_STOP_SECONDS: f32 = 2.5;

fn default_recording_silence_auto_stop_seconds() -> f32 {
    DEFAULT_RECORDING_SILENCE_AUTO_STOP_SECONDS
}

pub(crate) fn normalize_recording_silence_auto_stop_seconds(seconds: f32) -> f32 {
    if seconds.is_finite() {
        seconds.clamp(
            MIN_RECORDING_SILENCE_AUTO_STOP_SECONDS,
            MAX_RECORDING_SILENCE_AUTO_STOP_SECONDS,
        )
    } else {
        DEFAULT_RECORDING_SILENCE_AUTO_STOP_SECONDS
    }
}

fn default_recording_spoken_end_word_phrases() -> Vec<String> {
    vec!["over".to_string()]
}

fn default_whisper_gpu_device() -> Option<String> {
    None
}

/// Accept legacy numeric device indexes long enough to discard them safely.
/// transcribe.cpp 0.2 device indexes are process-local and cannot be persisted.
fn deserialize_whisper_gpu_device<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(Value::Number(_)) => Ok(None),
        Some(_) => Err(de::Error::custom(
            "whisper GPU device must be a string, number, or null",
        )),
    }
}

fn default_sidebar_width() -> u32 {
    350
}

fn default_saved_window_coord() -> i32 {
    i32::MIN
}

fn default_model() -> String {
    "".to_string()
}

fn default_transcription_provider() -> TranscriptionProvider {
    TranscriptionProvider::Local
}

fn default_remote_stt_debug_capture() -> bool {
    false
}

fn default_remote_stt_debug_mode() -> RemoteSttDebugMode {
    RemoteSttDebugMode::Normal
}

fn default_remote_stt_provider_preset() -> String {
    REMOTE_STT_PRESET_GROQ.to_string()
}

fn default_remote_stt_settings() -> RemoteSttSettings {
    RemoteSttSettings {
        base_url: REMOTE_STT_GROQ_BASE_URL.to_string(),
        provider_preset: default_remote_stt_provider_preset(),
        allow_insecure_http: false,
        model_id: REMOTE_STT_GROQ_DEFAULT_MODEL.to_string(),
        debug_capture: default_remote_stt_debug_capture(),
        debug_mode: default_remote_stt_debug_mode(),
        unsafe_log_secrets: false,
    }
}

fn default_soniox_model() -> String {
    SONIOX_DEFAULT_MODEL.to_string()
}

fn default_soniox_timeout_seconds() -> u32 {
    30
}

fn default_soniox_live_enabled() -> bool {
    true
}

fn default_soniox_language_hints() -> Vec<String> {
    vec!["en".to_string()]
}

fn default_gemini_language_code() -> String {
    "auto".to_string()
}

fn default_soniox_max_endpoint_delay_ms() -> u32 {
    SONIOX_DEFAULT_MAX_ENDPOINT_DELAY_MS
}

fn default_soniox_endpoint_sensitivity() -> f32 {
    SONIOX_DEFAULT_ENDPOINT_SENSITIVITY
}

fn default_soniox_keepalive_interval_seconds() -> u32 {
    10
}

fn default_soniox_live_finalize_timeout_ms() -> u32 {
    SONIOX_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS
}

fn default_deepgram_model() -> String {
    DEEPGRAM_DEFAULT_MODEL.to_string()
}

fn default_deepgram_timeout_seconds() -> u32 {
    3600
}

fn default_deepgram_live_enabled() -> bool {
    true
}

fn default_deepgram_keepalive_interval_seconds() -> u32 {
    5
}

fn default_deepgram_live_finalize_timeout_ms() -> u32 {
    DEEPGRAM_DEFAULT_LIVE_FINALIZE_TIMEOUT_MS
}

fn default_deepgram_endpointing_ms() -> u32 {
    DEEPGRAM_DEFAULT_ENDPOINTING_MS
}

fn default_vad_threshold() -> f32 {
    0.3 // Original Handy default - more sensitive
}

fn default_file_transcription_chunking_mode() -> FileTranscriptionChunkingMode {
    FileTranscriptionChunkingMode::Auto
}

pub const WHISPER_CHUNK_MIN_SECS_RANGE: std::ops::RangeInclusive<u32> = 5..=20;
pub const WHISPER_CHUNK_MAX_SECS_RANGE: std::ops::RangeInclusive<u32> = 15..=40;

fn default_whisper_chunk_min_secs() -> u32 {
    12
}

fn default_whisper_chunk_max_secs() -> u32 {
    28
}

fn default_file_transcription_chunking_max_minutes() -> f32 {
    0.5
}

fn default_microphone_input_boost_db() -> f32 {
    0.0
}

fn default_microphone_input_boost_db_by_device() -> HashMap<String, f32> {
    HashMap::new()
}

pub fn sanitize_microphone_input_boost_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(
            0.0,
            crate::audio_toolkit::constants::MAX_MICROPHONE_INPUT_BOOST_DB,
        )
    } else {
        0.0
    }
}

pub fn microphone_input_boost_device_key(device_name: Option<&str>) -> String {
    let normalized = device_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter(|name| !name.eq_ignore_ascii_case("default"));

    normalized
        .unwrap_or(DEFAULT_MICROPHONE_INPUT_BOOST_DEVICE_KEY)
        .to_string()
}

fn default_always_on_microphone() -> bool {
    false
}

fn default_live_sound_capture_source() -> LiveSoundCaptureSource {
    LiveSoundCaptureSource::default()
}

fn default_live_sound_auto_stop_minutes() -> u32 {
    60
}

fn default_translate_to_english() -> bool {
    false
}

fn default_start_hidden() -> bool {
    true
}

fn default_autostart_enabled() -> bool {
    false
}

fn default_update_checks_enabled() -> bool {
    true
}

fn default_selected_language() -> String {
    "auto".to_string()
}

pub(crate) fn default_overlay_position() -> OverlayPosition {
    OverlayPosition::BottomLeft
}

fn default_recording_overlay_enabled() -> bool {
    #[cfg(target_os = "linux")]
    return false;
    #[cfg(not(target_os = "linux"))]
    return true;
}

fn default_error_overlay_auto_hide_ms() -> u64 {
    3500
}

fn default_recording_overlay_custom_x_px() -> i32 {
    0
}

fn default_recording_overlay_custom_y_px() -> i32 {
    0
}

fn default_recording_overlay_theme() -> RecordingOverlayTheme {
    RecordingOverlayTheme::Classic
}

fn default_recording_overlay_background_mode() -> RecordingOverlayBackgroundMode {
    RecordingOverlayBackgroundMode::None
}

fn default_recording_overlay_material_mode() -> RecordingOverlayMaterialMode {
    RecordingOverlayMaterialMode::LiquidGlass
}

fn default_recording_overlay_centerpiece_mode() -> RecordingOverlayCenterpieceMode {
    RecordingOverlayCenterpieceMode::None
}

fn default_recording_overlay_animated_border_mode() -> RecordingOverlayAnimatedBorderMode {
    RecordingOverlayAnimatedBorderMode::None
}

fn default_recording_overlay_status_icon_style() -> RecordingOverlayStatusIconStyle {
    RecordingOverlayStatusIconStyle::Auto
}

fn default_recording_overlay_bar_count() -> u8 {
    9
}

fn default_recording_overlay_width_px() -> u16 {
    172
}

fn default_recording_overlay_bar_width_px() -> u8 {
    6
}

fn default_recording_overlay_bar_style() -> RecordingOverlayBarStyle {
    RecordingOverlayBarStyle::Solid
}

fn default_recording_overlay_entrance_animation() -> RecordingOverlayEntranceAnimation {
    RecordingOverlayEntranceAnimation::Spring
}

fn default_recording_overlay_exit_animation() -> RecordingOverlayExitAnimation {
    RecordingOverlayExitAnimation::None
}

fn default_recording_overlay_accent_color() -> String {
    "#ff4d8d".to_string()
}

fn default_recording_overlay_status_icon_color() -> String {
    "#faa2ca".to_string()
}

fn default_recording_overlay_cancel_icon_color() -> String {
    "#faa2ca".to_string()
}

fn default_recording_overlay_surface_base_color() -> String {
    "#101216".to_string()
}

fn default_recording_overlay_body_background_color() -> String {
    "#101216".to_string()
}

fn default_recording_overlay_audio_reactive_scale_max_percent() -> u8 {
    12
}

fn default_recording_overlay_voice_sensitivity_percent() -> u8 {
    50
}

fn default_recording_overlay_animation_softness_percent() -> u8 {
    55
}

fn default_recording_overlay_depth_parallax_percent() -> u8 {
    40
}

fn default_recording_overlay_opacity_percent() -> u8 {
    100
}

fn default_recording_overlay_silence_opacity_percent() -> u8 {
    58
}

fn default_recording_overlay_decapitalize_indicator_mode(
) -> RecordingOverlayDecapitalizeIndicatorMode {
    RecordingOverlayDecapitalizeIndicatorMode::Text
}

fn default_recording_overlay_decapitalize_indicator_font_family() -> String {
    "Segoe UI".to_string()
}

fn default_recording_overlay_decapitalize_indicator_font_size_px() -> u8 {
    11
}

fn default_recording_overlay_decapitalize_indicator_color() -> String {
    "#72f29a".to_string()
}

fn default_soniox_live_preview_enabled() -> bool {
    false
}

fn default_tts_soniox_model() -> String {
    "tts-rt-v2".to_string()
}

fn default_tts_soniox_language() -> String {
    "en".to_string()
}

fn default_tts_soniox_voice() -> String {
    DEFAULT_TTS_SONIOX_VOICE.to_string()
}

fn default_tts_deepgram_model() -> String {
    DEFAULT_TTS_DEEPGRAM_MODEL.to_string()
}

fn default_tts_openai_model() -> String {
    "gpt-4o-mini-tts".to_string()
}

fn default_tts_openai_voice() -> String {
    DEFAULT_TTS_OPENAI_VOICE.to_string()
}

fn default_tts_openai_compatible_base_url() -> String {
    DEFAULT_TTS_OPENAI_COMPATIBLE_BASE_URL.to_string()
}

fn default_tts_openai_compatible_model() -> String {
    DEFAULT_TTS_OPENAI_COMPATIBLE_MODEL.to_string()
}

fn default_tts_openai_compatible_voice() -> String {
    DEFAULT_TTS_OPENAI_COMPATIBLE_VOICE.to_string()
}

fn default_tts_separate_key_source() -> TtsKeySource {
    TtsKeySource::Separate
}

fn default_tts_murf_model() -> String {
    "falcon-2.1".to_string()
}

fn default_tts_murf_voice() -> String {
    DEFAULT_TTS_MURF_VOICE.to_string()
}

fn default_tts_murf_language() -> String {
    "en-US".to_string()
}

fn default_tts_murf_rate() -> i8 {
    0
}

fn default_tts_murf_pitch() -> i8 {
    0
}

fn default_tts_murf_variation() -> u8 {
    1
}

fn default_tts_elevenlabs_model() -> String {
    DEFAULT_TTS_ELEVENLABS_MODEL.to_string()
}

fn default_tts_elevenlabs_voice() -> String {
    DEFAULT_TTS_ELEVENLABS_VOICE.to_string()
}

fn default_tts_elevenlabs_language() -> String {
    "en".to_string()
}

fn default_tts_elevenlabs_stability() -> f32 {
    0.5
}

fn default_tts_elevenlabs_similarity_boost() -> f32 {
    0.75
}

fn default_tts_elevenlabs_style() -> f32 {
    0.0
}

fn default_tts_cartesia_model() -> String {
    "sonic-3.6".to_string()
}

fn default_tts_cartesia_voice() -> String {
    DEFAULT_TTS_CARTESIA_VOICE.to_string()
}

fn default_tts_cartesia_language() -> String {
    "en".to_string()
}

fn default_tts_cartesia_volume() -> f32 {
    1.0
}

fn default_tts_edge_voice() -> String {
    "en-US-AriaNeural".to_string()
}

fn default_tts_edge_voice_language() -> String {
    "en-US".to_string()
}

fn default_tts_local_qwen_voice() -> String {
    "Ryan".to_string()
}

fn default_tts_local_qwen_language() -> String {
    "Auto".to_string()
}

fn default_tts_local_kokoro_voice() -> String {
    "af_maple".to_string()
}

fn default_tts_local_kokoro_language() -> String {
    "English".to_string()
}

fn default_tts_speed() -> f32 {
    1.0
}

fn default_tts_playback_pitch() -> f32 {
    1.0
}

fn default_tts_llm_provider_id() -> String {
    "openrouter".to_string()
}

fn default_tts_llm_chunk_target_chars() -> u32 {
    12_000
}

fn default_tts_llm_retry_count() -> u8 {
    2
}

fn default_tts_llm_retry_base_delay_ms() -> u32 {
    750
}

fn default_tts_llm_request_timeout_seconds() -> u32 {
    120
}

fn default_tts_llm_interactive_selected_prompt_id() -> String {
    "tts_llm_interactive_clean".to_string()
}

fn default_tts_llm_file_selected_prompt_id() -> String {
    "tts_llm_file_narration".to_string()
}

fn default_tts_llm_interactive_prompts() -> Vec<LLMPrompt> {
    vec![
        LLMPrompt {
            id: default_tts_llm_interactive_selected_prompt_id(),
            name: "Clean selected text".to_string(),
            prompt: "Prepare the supplied text to be read aloud. Remove advertisements, navigation fragments, page numbers, duplicated boilerplate, and characters that are not meaningfully pronounceable. Preserve the original language, meaning, useful content, paragraph order, names, numbers, and URLs that should be spoken. Do not summarize or add facts. Return only the cleaned text without commentary, labels, Markdown fences, or surrounding quotes.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_interactive_remove_page_artifacts".to_string(),
            name: "Remove page numbers and headers".to_string(),
            prompt: "Remove standalone page numbers, running headers and footers, repeated document titles, scan artifacts, and broken line wrapping from the supplied text. Preserve every substantive sentence in its original language and order. Join words split only by a line-break hyphen, but preserve real hyphenated words. Return only the corrected text without commentary.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_interactive_shorten".to_string(),
            name: "Shorten while preserving meaning".to_string(),
            prompt: "Rewrite the supplied text more concisely for listening. Remove repetition, filler, advertisements, navigation, and nonessential asides while preserving the original language, facts, intent, names, numbers, warnings, and conclusions. Do not add information. Return only the shortened text without commentary.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_interactive_english".to_string(),
            name: "Rewrite in English".to_string(),
            prompt: "Rewrite the supplied text in clear, natural English for listening. Preserve its meaning, facts, names, numbers, tone, and paragraph order. Translate non-English content accurately, remove only obvious navigation or advertisement noise, and do not summarize or add facts. Return only the English text without commentary.".to_string(),
        },
    ]
}

fn default_tts_llm_file_prompts() -> Vec<LLMPrompt> {
    vec![
        LLMPrompt {
            id: default_tts_llm_file_selected_prompt_id(),
            name: "Prepare document for narration".to_string(),
            prompt: "Prepare the supplied document text for natural audiobook-style narration. Remove advertisements, cookie notices, repeated headers and footers, standalone page numbers, navigation fragments, citation noise, and characters that are not meaningfully pronounceable. Preserve the original language, meaning, chapter and paragraph order, useful headings, dialogue, names, numbers, and all substantive content. Do not summarize or add facts. Return only the cleaned narration text without commentary, labels, Markdown fences, or surrounding quotes.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_file_remove_page_artifacts".to_string(),
            name: "Remove page numbers and layout artifacts".to_string(),
            prompt: "Clean this document for continuous narration. Remove standalone page numbers, running headers and footers, repeated document titles, table-of-contents leader dots, scan artifacts, and line-break hyphenation. Preserve chapters, useful headings, every substantive sentence, dialogue, footnotes that carry meaning, and the original language and order. Return only the cleaned document text without commentary.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_file_shorten".to_string(),
            name: "Create a concise listening edition".to_string(),
            prompt: "Create a shorter listening edition of the supplied document. Remove repetition, advertisements, navigation, boilerplate, and nonessential digressions while preserving the original language, central argument or story, factual claims, names, numbers, warnings, dialogue needed for continuity, and chapter order. Do not add facts. Return only the shortened narration text without commentary.".to_string(),
        },
        LLMPrompt {
            id: "tts_llm_file_english".to_string(),
            name: "Rewrite document in English".to_string(),
            prompt: "Rewrite the supplied document in clear, natural English suitable for audiobook narration. Translate non-English content accurately while preserving meaning, facts, names, numbers, tone, dialogue, chapter structure, and paragraph order. Remove only obvious page-layout, navigation, and advertisement noise. Do not summarize or add facts. Return only the English document text without commentary.".to_string(),
        },
    ]
}

fn default_tts_llm_interactive_benchmark_text() -> String {
    "Article title\n\nAdvertisement: Save 50% today.\n\nThis is the useful sentence that should be read aloud.\n\nPage 3".to_string()
}

fn default_tts_llm_file_benchmark_text() -> String {
    "CHAPTER ONE\n\nCookie notice: Accept all cookies to continue.\n\nThe train crossed the valley before sunrise. The passengers watched the mountains turn gold.\n\n— 12 —\n\nSponsored links".to_string()
}

fn default_tts_interactive_target_chars() -> u32 {
    350
}

fn default_tts_file_target_chars() -> u32 {
    1_800
}

fn default_tts_retry_count() -> u8 {
    3
}

fn default_tts_retry_base_delay_ms() -> u32 {
    750
}

fn default_tts_inter_chunk_pause_ms() -> u32 {
    120
}

fn default_tts_paragraph_pause_ms() -> u32 {
    350
}

fn default_tts_play_pause_hotkey() -> String {
    "space".to_string()
}

fn default_tts_stop_hotkey() -> String {
    "escape".to_string()
}

fn default_tts_overlay_auto_hide_delay_seconds() -> u32 {
    2
}

fn default_tts_mp3_bitrate_kbps() -> u16 {
    256
}

fn default_tts_opus_bitrate_kbps() -> u16 {
    80
}

fn default_tts_watch_settle_delay_ms() -> u32 {
    1_500
}

fn default_tts_disk_reserve_mb() -> u32 {
    512
}

fn default_tts_history_max_entries() -> u32 {
    100
}

fn default_tts_history_max_storage_mb() -> u32 {
    1_024
}

/// Thinking levels accepted for the Astra speech-to-text routes, lowest latency first.
pub const ASTRA_REASONING_EFFORTS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// Id of the built-in Astra prompt. It is always present and cannot be deleted.
pub const ASTRA_DEFAULT_PROMPT_ID: &str = "astra_default_prompt";

fn default_astra_prompts() -> Vec<LLMPrompt> {
    vec![LLMPrompt {
        id: ASTRA_DEFAULT_PROMPT_ID.to_string(),
        name: "Default".to_string(),
        prompt: crate::managers::astra_stt::ASTRA_PROMPT.to_string(),
    }]
}

/// The stored system prompts of one audio LLM.
pub struct LlmSttPromptsMut<'a> {
    pub prompts: &'a mut Vec<LLMPrompt>,
    pub selected_id: &'a mut Option<String>,
    default_version: &'a mut u32,
}

impl AppSettings {
    /// The saved prompts of `model` and the selected id.
    pub fn llm_stt_prompts(&self, model: LlmSttModel) -> (&[LLMPrompt], Option<&str>) {
        let set = match model {
            LlmSttModel::Astra => {
                return (&self.astra_prompts, self.astra_selected_prompt_id.as_deref())
            }
            LlmSttModel::GeminiNeon => &self.gemini_neon_prompts,
            LlmSttModel::GeminiHelium => &self.gemini_helium_prompts,
        };
        (&set.prompts, set.selected_id.as_deref())
    }

    pub fn llm_stt_prompts_mut(&mut self, model: LlmSttModel) -> LlmSttPromptsMut<'_> {
        let set = match model {
            LlmSttModel::Astra => {
                return LlmSttPromptsMut {
                    prompts: &mut self.astra_prompts,
                    selected_id: &mut self.astra_selected_prompt_id,
                    default_version: &mut self.astra_default_prompt_version,
                }
            }
            LlmSttModel::GeminiNeon => &mut self.gemini_neon_prompts,
            LlmSttModel::GeminiHelium => &mut self.gemini_helium_prompts,
        };
        LlmSttPromptsMut {
            prompts: &mut set.prompts,
            selected_id: &mut set.selected_id,
            default_version: &mut set.default_version,
        }
    }
}

/// Moves a model's unedited built-in prompt to the current text. An edited one
/// stays and the update waits for the user (`pending_llm_stt_prompt_update`).
fn update_unedited_llm_stt_prompt(settings: &mut AppSettings, model: LlmSttModel) -> bool {
    use crate::managers::astra_stt::{ASTRA_PROMPT, ASTRA_PROMPT_VERSION, RETIRED_ASTRA_PROMPTS};
    let stored = settings.llm_stt_prompts_mut(model);
    if *stored.default_version >= ASTRA_PROMPT_VERSION {
        return false;
    }
    match stored.prompts.iter_mut().find(|prompt| prompt.id == ASTRA_DEFAULT_PROMPT_ID) {
        Some(built_in) => {
            let text = built_in.prompt.trim();
            if !text.is_empty() && text != ASTRA_PROMPT && !RETIRED_ASTRA_PROMPTS.contains(&text) {
                return false;
            }
            built_in.prompt = ASTRA_PROMPT.to_string();
        }
        None => stored.prompts.splice(0..0, default_astra_prompts()).for_each(drop),
    }
    *stored.default_version = ASTRA_PROMPT_VERSION;
    true
}

/// The new built-in prompt while the model's edited one waits for a decision.
pub fn pending_llm_stt_prompt_update(
    settings: &AppSettings,
    model: LlmSttModel,
) -> Option<&'static str> {
    use crate::managers::astra_stt::{ASTRA_PROMPT, ASTRA_PROMPT_VERSION};
    let version = match model {
        LlmSttModel::Astra => settings.astra_default_prompt_version,
        LlmSttModel::GeminiNeon => settings.gemini_neon_prompts.default_version,
        LlmSttModel::GeminiHelium => settings.gemini_helium_prompts.default_version,
    };
    (version < ASTRA_PROMPT_VERSION).then_some(ASTRA_PROMPT)
}

/// Ends a model's pending built-in prompt update. `backup` replaces the text and keeps
/// the edited one as a user prompt with that id and name; `None` keeps the edited text.
pub fn resolve_llm_stt_prompt_update(
    settings: &mut AppSettings,
    model: LlmSttModel,
    backup: Option<(String, String)>,
) {
    use crate::managers::astra_stt::{ASTRA_PROMPT, ASTRA_PROMPT_VERSION};
    if pending_llm_stt_prompt_update(settings, model).is_none() {
        return;
    }
    let stored = settings.llm_stt_prompts_mut(model);
    if let Some((id, name)) = backup {
        let built_in = stored.prompts.iter_mut().find(|prompt| prompt.id == ASTRA_DEFAULT_PROMPT_ID);
        if let Some(built_in) = built_in {
            let prompt = std::mem::replace(&mut built_in.prompt, ASTRA_PROMPT.to_string());
            stored.prompts.push(LLMPrompt { id, name, prompt });
        }
    }
    *stored.default_version = ASTRA_PROMPT_VERSION;
}

/// Returns true when `remote_stt` targets one of the three GPT-6.3 Astra routes
/// (Codex, OpenAI Astra, or OpenRouter Astra).
pub fn is_astra_remote_stt(remote_stt: &RemoteSttSettings) -> bool {
    remote_stt.provider_preset == "codex"
        || (remote_stt.provider_preset == "openrouter"
            && remote_stt.model_id.trim() == crate::url_security::ROUTER_ASTRA_MODEL)
        || (remote_stt.provider_preset == crate::url_security::REMOTE_STT_PRESET_OPENAI
            && remote_stt.model_id.trim() == crate::url_security::ASTRA_MODEL)
}

/// Returns true for the Gemini 4 Neon / Gemini Helium routes (Antigravity, Google,
/// Vertex AI, Vercel or OpenRouter).
pub fn is_gemini_llm_remote_stt(remote_stt: &RemoteSttSettings) -> bool {
    crate::url_security::is_gemini_llm_stt(&remote_stt.provider_preset, &remote_stt.model_id)
}

/// The model's global system prompt, sent on all its routes: the selected prompt,
/// else the built-in one, else the built-in text constant.
pub fn resolve_global_llm_stt_template(settings: &AppSettings, model: LlmSttModel) -> String {
    let (prompts, selected_id) = settings.llm_stt_prompts(model);
    selected_id
        .and_then(|id| usable_prompt(prompts, id))
        .or_else(|| usable_prompt(prompts, ASTRA_DEFAULT_PROMPT_ID))
        .unwrap_or_else(|| crate::managers::astra_stt::ASTRA_PROMPT.to_string())
}

fn usable_prompt(prompts: &[LLMPrompt], id: &str) -> Option<String> {
    prompts
        .iter()
        .find(|prompt| prompt.id == id)
        .map(|prompt| prompt.prompt.clone())
        .filter(|text| !text.trim().is_empty())
}

/// The model's system prompt for an optional transcription profile. The profile can
/// choose one of that model's saved prompts or its own text; a missing or blank
/// choice falls back to the model's global prompt.
pub fn resolve_llm_stt_template(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    model: LlmSttModel,
) -> String {
    profile
        .and_then(|profile| {
            let (mode, id, custom) = match model {
                LlmSttModel::Astra => (
                    profile.astra_prompt_mode,
                    &profile.astra_prompt_id,
                    &profile.astra_custom_prompt,
                ),
                LlmSttModel::GeminiNeon => {
                    let own = &profile.gemini_neon_prompt;
                    (own.mode, &own.id, &own.custom)
                }
                LlmSttModel::GeminiHelium => {
                    let own = &profile.gemini_helium_prompt;
                    (own.mode, &own.id, &own.custom)
                }
            };
            match mode {
                AstraPromptMode::Inherit => None,
                AstraPromptMode::Preset => {
                    usable_prompt(settings.llm_stt_prompts(model).0, id.as_deref()?.trim())
                }
                AstraPromptMode::Custom => Some(custom.clone()).filter(|t| !t.trim().is_empty()),
            }
        })
        .unwrap_or_else(|| resolve_global_llm_stt_template(settings, model))
}

/// The audio LLM that transcribes recordings, if one is selected.
pub fn active_llm_stt_model(settings: &AppSettings) -> Option<LlmSttModel> {
    (settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible)
        .then(|| LlmSttModel::of(&settings.remote_stt))
        .flatten()
}

/// True when recordings are transcribed by an LLM speech-to-text route (Astra or
/// Gemini Neon/Helium), which takes a system prompt.
pub fn uses_llm_stt(settings: &AppSettings) -> bool {
    active_llm_stt_model(settings).is_some()
}

/// Language name for a prompt: unlike `language_name` it keeps the Chinese script.
fn prompt_language_name(code: &str) -> String {
    match code.replace('_', "-").to_ascii_lowercase().as_str() {
        "zh-hans" | "zh-cn" | "zh-sg" => "Chinese (Simplified)".to_string(),
        "zh-hant" | "zh-tw" | "zh-hk" | "zh-mo" => "Chinese (Traditional)".to_string(),
        _ => crate::tray_language::language_name(code),
    }
}

/// Fills `${language}`, `${custom_words}`, `${current_app}` and user-defined
/// custom prompt variables in an LLM speech-to-text prompt in a single pass.
/// Built-in variables always take precedence. A variable without a value (or a
/// disabled custom variable) is dropped with a single following space when
/// adjacent to whitespace. Values are inserted as they are: placeholders inside
/// a value are never expanded. `language` is a language code; `auto` and an
/// unresolved `os_input` have no value.
pub fn render_llm_stt_prompt(
    template: &str,
    language: Option<&str>,
    custom_words: &[String],
    current_app: &str,
    custom_variables: &[CustomPromptVariable],
) -> String {
    let language = language
        .map(str::trim)
        .filter(|code| {
            !code.is_empty()
                && !code.eq_ignore_ascii_case("auto")
                && !code.eq_ignore_ascii_case("os_input")
        })
        .map(|code| format!("Language: {}.", prompt_language_name(code)))
        .unwrap_or_default();
    let words = custom_words
        .iter()
        .map(|word| word.trim())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    let words = if words.is_empty() { words } else { format!("Vocabulary: {words}.") };
    let app = match current_app.trim() {
        "" => String::new(),
        name => format!("Current application: {name}."),
    };
    let values = [
        ("language", language.as_str()),
        ("custom_words", words.as_str()),
        ("current_app", app.as_str()),
    ];
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        rendered.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest[2..].find('}').map(|offset| offset + 2) else {
            rendered.push_str(rest);
            return rendered.trim_end().to_string();
        };
        let placeholder_name = &rest[2..end];
        let resolved = values
            .iter()
            .find(|(name, _)| *name == placeholder_name)
            .map(|(_, value)| *value)
            .or_else(|| resolve_custom_prompt_variable(custom_variables, placeholder_name));
        let Some(value) = resolved else {
            rendered.push_str("${");
            rest = &rest[2..];
            continue;
        };
        rest = &rest[end + 1..];
        rendered.push_str(value);
        if value.is_empty() && (rendered.is_empty() || rendered.ends_with(char::is_whitespace)) {
            rest = rest.strip_prefix(' ').unwrap_or(rest);
        }
    }
    rendered.push_str(rest);
    rendered.trim_end().to_string()
}

/// Renders one LLM STT template for a request: `os_input` becomes the keyboard
/// layout language and `custom_words_enabled` overrides the Custom Words toggle.
/// A template that renders to nothing is replaced by the built-in prompt.
pub fn render_llm_stt_template(
    settings: &AppSettings,
    template: &str,
    selected_language: &str,
    custom_words_enabled: Option<bool>,
    current_app: &str,
) -> String {
    let language = if selected_language.eq_ignore_ascii_case("os_input") {
        crate::input_source::get_language_from_input_source()
    } else {
        Some(selected_language.to_string())
    };
    let custom_words: &[String] =
        if custom_words_enabled.unwrap_or(settings.custom_words_enabled) {
            &settings.custom_words
        } else {
            &[]
        };
    let render = |template| {
        render_llm_stt_prompt(
            template,
            language.as_deref(),
            custom_words,
            current_app,
            &settings.custom_prompt_variables,
        )
    };
    let rendered = render(template);
    if rendered.trim().is_empty() {
        render(crate::managers::astra_stt::ASTRA_PROMPT)
    } else {
        rendered
    }
}

/// The system prompt of the selected audio LLM exactly as it is sent.
pub fn resolve_llm_stt_prompt(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    custom_words_enabled: Option<bool>,
    current_app: &str,
) -> String {
    render_llm_stt_template(
        settings,
        &resolve_llm_stt_template(
            settings,
            profile,
            LlmSttModel::of(&settings.remote_stt).unwrap_or(LlmSttModel::Astra),
        ),
        profile.map_or(&settings.selected_language, |profile| &profile.language),
        custom_words_enabled,
        current_app,
    )
}

/// Resolves the prompt passed to `RemoteSttManager` for the effective remote STT route:
/// LLM STT routes use the rendered `resolve_llm_stt_prompt` (without an active app);
/// all other remote routes use the generic per-model / profile STT prompt
/// (`resolve_stt_prompt`).
pub fn resolve_remote_stt_prompt(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> Option<String> {
    resolve_remote_stt_prompt_with_custom_words(settings, profile, None)
}

/// `resolve_remote_stt_prompt` for a request that overrides the Custom Words toggle.
pub fn resolve_remote_stt_prompt_with_custom_words(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
    custom_words_enabled: Option<bool>,
) -> Option<String> {
    if LlmSttModel::of(&settings.remote_stt).is_some() {
        Some(resolve_llm_stt_prompt(settings, profile, custom_words_enabled, ""))
    } else {
        resolve_stt_prompt(
            profile,
            &settings.transcription_prompts,
            &settings.remote_stt.model_id,
        )
    }
}

fn default_astra_reasoning_effort() -> String {
    ASTRA_REASONING_EFFORTS[0].to_string()
}

/// Returns the canonical effort string, or `None` when the value is not a known level.
pub fn normalize_astra_reasoning_effort(value: &str) -> Option<&'static str> {
    let trimmed = value.trim();
    ASTRA_REASONING_EFFORTS
        .iter()
        .copied()
        .find(|level| level.eq_ignore_ascii_case(trimmed))
}

fn ensure_valid_astra_reasoning_effort(settings: &mut AppSettings) -> bool {
    let normalized = normalize_astra_reasoning_effort(&settings.astra_reasoning_effort)
        .map(str::to_string)
        .unwrap_or_else(default_astra_reasoning_effort);
    if settings.astra_reasoning_effort != normalized {
        settings.astra_reasoning_effort = normalized;
        return true;
    }
    false
}

fn default_soniox_live_preview_position() -> SonioxLivePreviewPosition {
    SonioxLivePreviewPosition::Bottom
}

fn default_soniox_live_preview_cursor_offset_px() -> u16 {
    96
}

fn default_soniox_live_preview_custom_x_px() -> i32 {
    240
}

fn default_soniox_live_preview_custom_y_px() -> i32 {
    120
}

fn default_soniox_live_preview_size() -> SonioxLivePreviewSize {
    SonioxLivePreviewSize::Medium
}

fn default_soniox_live_preview_custom_width_px() -> u16 {
    760
}

fn default_soniox_live_preview_custom_height_px() -> u16 {
    200
}

fn default_soniox_live_preview_theme() -> SonioxLivePreviewTheme {
    SonioxLivePreviewTheme::MainDark
}

fn default_soniox_live_preview_opacity_percent() -> u8 {
    88
}

fn default_soniox_live_preview_font_color() -> String {
    "#f5f5f5".to_string()
}

fn default_soniox_live_preview_interim_font_color() -> String {
    "#f5f5f5".to_string()
}

fn default_soniox_live_preview_accent_color() -> String {
    "#ff4d8d".to_string()
}

fn default_soniox_live_preview_interim_opacity_percent() -> u8 {
    58
}

fn default_native_streaming_show_interim_longer() -> bool {
    true
}

fn default_local_preview_auto_flush_enabled() -> bool {
    true
}

fn default_local_preview_auto_flush_interval_ms() -> u64 {
    8_000
}

fn default_local_preview_auto_flush_overlap_ms() -> u16 {
    750
}

fn default_soniox_live_preview_sliding_lm_window_prompt() -> String {
    concat!(
        "You are inside a speech recognition live preview system.\n",
        "Rewrite ONLY the editable tail so it fits naturally after the stable context.\n",
        "Stitch chunk boundaries, fix punctuation and capitalization, remove repeated boundary artifacts and hallucinated tails, and preserve the original meaning and language.\n",
        "Return ONLY the corrected final text for the editable tail. Do not explain, quote, or use JSON.\n\n",
        "Language: ${language}\n",
        "Profile: ${profile_name}\n",
        "Current app: ${current_app}\n\n",
        "Stable context before editable tail:\n${stable_context}\n\n",
        "Current full preview:\n${current_preview}\n\n",
        "Editable tail to return corrected:\n${editable_tail}\n\n",
        "Newest deterministic chunk:\n${new_chunk}\n\n",
        "Deterministic notes:\n${deterministic_notes}"
    )
    .to_string()
}

fn default_soniox_live_preview_sliding_lm_window_tail_words() -> u16 {
    80
}

fn default_debug_mode() -> bool {
    false
}

fn default_log_level() -> LogLevel {
    LogLevel::Error
}

fn default_word_correction_threshold() -> f64 {
    0.18
}

fn default_paste_delay_ms() -> u64 {
    60
}

fn default_auto_submit() -> bool {
    false
}

fn default_custom_words_enabled() -> bool {
    true
}

fn default_custom_words_ngram_enabled() -> bool {
    true
}

fn default_history_limit() -> usize {
    5
}

fn default_recording_retention_period() -> RecordingRetentionPeriod {
    RecordingRetentionPeriod::PreserveLimit
}

fn default_audio_feedback_volume() -> f32 {
    1.0
}

fn default_sound_theme() -> SoundTheme {
    SoundTheme::Marimba
}

fn default_post_process_enabled() -> bool {
    false
}

fn default_post_process_benchmark_collapsed() -> bool {
    true
}

fn default_post_process_benchmark_system_prompt() -> String {
    "You are a speech recognition post-processing engine.\nFix recognition mistakes, punctuation, capitalization, repeated words, and obvious casing problems while preserving the original meaning and language.\nReturn only the corrected text with no explanations.".to_string()
}

fn default_post_process_benchmark_user_message() -> String {
    "okay so lets test this this model can you fix punctuation and casing for me period also remove repeated words".to_string()
}

fn default_llm_context_prev_transcript_max_words() -> usize {
    200
}

fn default_llm_context_prev_transcript_expiry_seconds() -> u64 {
    300
}

fn default_app_language() -> String {
    tauri_plugin_os::locale()
        .and_then(|l| l.split(['-', '_']).next().map(String::from))
        .unwrap_or_else(|| "en".to_string())
}

fn default_show_tray_icon() -> bool {
    true
}

fn default_tray_icon_blink_frequency_hz() -> f64 {
    1.0
}

pub(crate) fn normalize_tray_icon_blink_frequency_hz(frequency_hz: f64) -> f64 {
    if frequency_hz.is_finite() {
        frequency_hz.clamp(0.5, 10.0)
    } else {
        default_tray_icon_blink_frequency_hz()
    }
}

fn default_filter_silence() -> bool {
    true
}

fn default_connector_port() -> u16 {
    38243
}

fn default_connector_enabled() -> bool {
    false
}

fn default_connector_encryption_enabled() -> bool {
    true
}

fn default_connector_allow_any_cors() -> bool {
    true
}

fn default_connector_cors() -> String {
    String::new()
}

fn default_connector_auto_open_enabled() -> bool {
    false
}

fn default_connector_auto_open_url() -> String {
    "".to_string()
}

fn default_screenshot_capture_method() -> ScreenshotCaptureMethod {
    ScreenshotCaptureMethod::Native
}

fn default_native_region_capture_mode() -> NativeRegionCaptureMode {
    NativeRegionCaptureMode::LiveDesktop
}

fn default_screenshot_capture_command() -> String {
    r#"& "C:\Program Files\ShareX\ShareX.exe" -RectangleRegion"#.to_string()
}

fn default_screenshot_folder() -> String {
    // Use %USERPROFILE%\Documents\ShareX\Screenshots as default (ShareX default location)
    // This will be expanded at runtime
    std::env::var("USERPROFILE")
        .map(|home| format!("{}\\Documents\\ShareX\\Screenshots", home))
        .unwrap_or_else(|_| "Documents\\ShareX\\Screenshots".to_string())
}

fn default_screenshot_timeout_seconds() -> u32 {
    5
}

fn default_screenshot_no_voice_default_prompt() -> String {
    "Look at this picture and provide a helpful response.".to_string()
}

fn default_quick_tap_threshold_ms() -> u32 {
    500
}

fn default_annotate_screenshot_paste_delay_ms() -> u32 {
    ANNOTATE_SCREENSHOT_PASTE_DELAY_DEFAULT_MS
}

pub fn clamp_annotate_screenshot_paste_delay_ms(delay_ms: u32) -> u32 {
    delay_ms.clamp(
        ANNOTATE_SCREENSHOT_PASTE_DELAY_MIN_MS,
        ANNOTATE_SCREENSHOT_PASTE_DELAY_MAX_MS,
    )
}

fn default_text_replacement_decapitalize_after_edit_key() -> String {
    "backspace".to_string()
}

fn default_text_replacement_decapitalize_after_edit_secondary_key() -> String {
    "delete".to_string()
}

fn default_text_replacement_decapitalize_timeout_ms() -> u32 {
    5000
}

fn default_text_replacement_decapitalize_standard_post_recording_monitor_ms() -> u32 {
    5000
}

fn default_voice_command_threshold() -> f64 {
    0.75
}

fn default_voice_command_auto_run_seconds() -> u32 {
    4
}

fn default_voice_command_levenshtein_threshold() -> f64 {
    0.3 // 30% of word length can be edits (typos)
}

fn default_voice_command_phonetic_boost() -> f64 {
    0.5 // Phonetic matches get 50% boost
}

fn default_voice_command_word_similarity_threshold() -> f64 {
    0.7 // Words must be 70% similar to match
}

fn default_voice_command_min_phrase_completeness() -> f64 {
    0.75 // "open" must not match "open browser"
}

fn default_voice_command_system_prompt() -> String {
    r#"You are a Windows command generator. The user will describe what they want to do, and you must generate a SINGLE PowerShell one-liner command that accomplishes it.

Rules:
1. Return ONLY the command, nothing else - no explanations, no markdown, no code blocks
2. The command must be a valid PowerShell one-liner that can run directly
3. Use Start-Process for launching applications
4. Use common Windows paths and commands
5. If the request is unclear or dangerous (like deleting system files), return: UNSAFE_REQUEST
6. Keep commands simple and safe

Example inputs and outputs:
- "open notepad" → Start-Process notepad
- "open chrome" → Start-Process chrome
- "lock the computer" → rundll32.exe user32.dll,LockWorkStation
- "open word and excel" → Start-Process winword; Start-Process excel
- "show my documents folder" → Start-Process explorer -ArgumentList "$env:USERPROFILE\Documents""#.to_string()
}

/// Default reasoning token budget for Extended Thinking (OpenRouter)
fn default_reasoning_budget() -> u32 {
    2048
}

/// Default active profile ID - "default" means use global transcription settings
fn default_active_profile_id() -> String {
    "default".to_string()
}

fn default_post_process_provider_id() -> String {
    "openai".to_string()
}

fn default_ai_replace_system_prompt() -> String {
    "You are a text transformation engine.\nReturn ONLY the final transformed text that is ready to be pasted directly into another application.\nDo not include explanations, commentary, labels, headings, lists, markdown, code fences, or any surrounding quotes.\nPreserve the original language and keep the original formatting (line breaks, punctuation, and spacing) unless the instruction explicitly asks to change it.\nMake the smallest change that satisfies the instruction.\nIf the instruction conflicts with the text or is unclear, prefer minimal edits and do not invent new facts.".to_string()
}

fn default_ai_replace_user_prompt() -> String {
    "INSTRUCTION:\n${instruction}\n\nTEXT:\n${output}".to_string()
}

fn default_ai_replace_no_selection_user_prompt() -> String {
    "INSTRUCTION:\n${instruction}".to_string()
}

fn default_ai_replace_max_chars() -> usize {
    20000
}

fn default_ai_replace_restore_on_error() -> bool {
    true
}

fn default_ai_replace_allow_no_selection() -> bool {
    true
}

fn default_true() -> bool {
    true
}

fn default_gemini_early_finalization_delay_ms() -> u32 {
    500
}

fn default_shortcut_hold_threshold_ms() -> u32 {
    300
}

fn default_dictation_quick_tap_threshold_ms() -> u32 {
    500
}

fn default_false() -> bool {
    false
}

fn default_ai_replace_no_selection_system_prompt() -> String {
    "You are in selected text replacement mode.\nAnswer the user's instruction directly and concisely.\nDo not include any preamble (like 'Here is the answer') or postscript.\nJust provide the content requested.".to_string()
}

fn default_ai_replace_allow_quick_tap() -> bool {
    true
}

fn default_ai_replace_quick_tap_threshold_ms() -> u32 {
    500
}

fn default_ai_replace_quick_tap_system_prompt() -> String {
    "You are a text improvement engine.\nImprove the provided text while preserving its original meaning and intent.\nFix any grammar, spelling, or punctuation errors.\nEnhance clarity and readability where possible.\nReturn ONLY the improved text without any explanations or commentary.\nPreserve the original language and formatting unless fixing errors requires changes.".to_string()
}

fn default_send_to_extension_with_selection_system_prompt() -> String {
    String::new()
}

fn default_send_to_extension_with_selection_user_prompt() -> String {
    default_ai_replace_user_prompt()
}

fn default_post_process_providers() -> Vec<PostProcessProvider> {
    // mut is required on macOS where we push Apple Intelligence provider
    #[allow(unused_mut)]
    let mut providers = vec![
        PostProcessProvider {
            id: "openai".to_string(),
            label: "OpenAI".to_string(),
            base_url: LLM_OPENAI_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
        PostProcessProvider {
            id: "zai".to_string(),
            label: "Z.AI".to_string(),
            base_url: LLM_ZAI_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
        PostProcessProvider {
            id: "openrouter".to_string(),
            label: "OpenRouter".to_string(),
            base_url: LLM_OPENROUTER_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
        PostProcessProvider {
            id: "anthropic".to_string(),
            label: "Anthropic".to_string(),
            base_url: LLM_ANTHROPIC_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
        PostProcessProvider {
            id: "groq".to_string(),
            label: "Groq".to_string(),
            base_url: LLM_GROQ_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
        PostProcessProvider {
            id: "cerebras".to_string(),
            label: "Cerebras".to_string(),
            base_url: LLM_CEREBRAS_BASE_URL.to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: Some("/models".to_string()),
        },
    ];

    // Note: We always include Apple Intelligence on macOS ARM64 without checking availability
    // at startup. The availability check is deferred to when the user actually tries to use it
    // (in actions.rs). This prevents crashes on macOS 26.x beta where accessing
    // SystemLanguageModel.default during early app initialization causes SIGABRT.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        providers.push(PostProcessProvider {
            id: APPLE_INTELLIGENCE_PROVIDER_ID.to_string(),
            label: "Apple Intelligence".to_string(),
            base_url: "apple-intelligence://local".to_string(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: None,
        });
    }

    // AWS Bedrock via Mantle (OpenAI-compatible endpoint)
    providers.push(PostProcessProvider {
        id: "bedrock_mantle".to_string(),
        label: "AWS Bedrock (Mantle)".to_string(),
        base_url: "https://bedrock-mantle.us-east-1.api.aws/v1".to_string(),
        allow_base_url_edit: false,
        allow_insecure_http: false,
        models_endpoint: Some("/models".to_string()),
    });

    // Custom provider always comes last
    providers.push(PostProcessProvider {
        id: "custom".to_string(),
        label: "Custom".to_string(),
        base_url: String::new(),
        allow_base_url_edit: true,
        allow_insecure_http: false,
        models_endpoint: Some("/models".to_string()),
    });

    providers
}

fn default_post_process_api_keys() -> SecretMap {
    let mut map = HashMap::new();
    for provider in default_post_process_providers() {
        map.insert(provider.id, String::new());
    }
    SecretMap(map)
}

fn default_model_for_provider(provider_id: &str) -> String {
    if provider_id == APPLE_INTELLIGENCE_PROVIDER_ID {
        return APPLE_INTELLIGENCE_DEFAULT_MODEL_ID.to_string();
    }
    String::new()
}

fn default_post_process_models() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for provider in default_post_process_providers() {
        map.insert(
            provider.id.clone(),
            default_model_for_provider(&provider.id),
        );
    }
    map
}

fn default_post_process_prompts() -> Vec<LLMPrompt> {
    vec![LLMPrompt {
        id: "default_improve_transcriptions".to_string(),
        name: "Improve Transcriptions".to_string(),
        prompt: "Clean this transcript:\n1. Fix spelling, capitalization, and punctuation errors\n2. Convert number words to digits (twenty-five → 25, ten percent → 10%, five dollars → $5)\n3. Replace spoken punctuation with symbols (period → ., comma → ,, question mark → ?)\n4. Remove filler words (um, uh, like as filler)\n5. Keep the language in the original version (if it was french, keep it in french for example)\n\nPreserve exact meaning and word order. Do not paraphrase or reorder content.\n\nReturn only the cleaned transcript.\n\nTranscript:\n${output}".to_string(),
    }]
}

fn ensure_post_process_defaults(settings: &mut AppSettings) -> bool {
    let mut changed = false;
    for provider in default_post_process_providers() {
        if settings
            .post_process_providers
            .iter()
            .all(|existing| existing.id != provider.id)
        {
            settings.post_process_providers.push(provider.clone());
            changed = true;
        } else if let Some(existing) = settings
            .post_process_providers
            .iter_mut()
            .find(|existing| existing.id == provider.id)
        {
            if existing.label != provider.label {
                existing.label = provider.label.clone();
                changed = true;
            }
            if existing.allow_base_url_edit != provider.allow_base_url_edit {
                existing.allow_base_url_edit = provider.allow_base_url_edit;
                changed = true;
            }
            if existing.models_endpoint != provider.models_endpoint {
                existing.models_endpoint = provider.models_endpoint.clone();
                changed = true;
            }

            if provider.id == "custom" {
                if is_plain_http_url(&existing.base_url) && !existing.allow_insecure_http {
                    existing.allow_insecure_http = true;
                    changed = true;
                }
            } else {
                if existing.base_url != provider.base_url {
                    existing.base_url = provider.base_url.clone();
                    changed = true;
                }
                if existing.allow_insecure_http {
                    existing.allow_insecure_http = false;
                    changed = true;
                }
            }
        }

        if !settings.post_process_api_keys.contains_key(&provider.id) {
            settings
                .post_process_api_keys
                .insert(provider.id.clone(), String::new());
            changed = true;
        }

        let default_model = default_model_for_provider(&provider.id);
        match settings.post_process_models.get_mut(&provider.id) {
            Some(existing) => {
                if existing.is_empty() && !default_model.is_empty() {
                    *existing = default_model.clone();
                    changed = true;
                }
            }
            None => {
                settings
                    .post_process_models
                    .insert(provider.id.clone(), default_model);
                changed = true;
            }
        }
    }

    changed
}

fn normalize_post_process_benchmark_log(settings: &mut AppSettings) -> bool {
    if settings.post_process_benchmark_log.len() <= MAX_LLM_POST_PROCESS_BENCHMARK_LOG_ITEMS {
        return false;
    }

    settings
        .post_process_benchmark_log
        .truncate(MAX_LLM_POST_PROCESS_BENCHMARK_LOG_ITEMS);
    true
}

fn ensure_remote_stt_defaults(settings: &mut AppSettings) -> bool {
    let mut changed = false;

    let inferred_preset = infer_remote_stt_preset(&settings.remote_stt.base_url);
    if settings.remote_stt.provider_preset.trim().is_empty() {
        settings.remote_stt.provider_preset = inferred_preset.to_string();
        changed = true;
    }

    if settings.remote_stt.provider_preset != "custom" {
        if let Some(base_url) = remote_stt_base_url_for_preset(&settings.remote_stt.provider_preset)
        {
            if settings.remote_stt.base_url != base_url {
                settings.remote_stt.base_url = base_url.to_string();
                changed = true;
            }
        } else {
            settings.remote_stt.provider_preset = inferred_preset.to_string();
            changed = true;
        }

        if settings.remote_stt.allow_insecure_http {
            settings.remote_stt.allow_insecure_http = false;
            changed = true;
        }
    } else {
        if is_plain_http_url(&settings.remote_stt.base_url)
            && !settings.remote_stt.allow_insecure_http
        {
            settings.remote_stt.allow_insecure_http = true;
            changed = true;
        }
    }

    changed
}

pub const SETTINGS_STORE_PATH: &str = "settings_store.json";

/// How this build was packaged, as far as the updater is concerned. Mirrors
/// the Linux cases of `tauri::utils::platform::BundleType`; `Other` covers
/// every other stamped type and `None` (at the call site) a binary the bundler
/// did not stamp, such as a source, AUR or other distro build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum BundleKind {
    AppImage,
    Deb,
    Rpm,
    Other,
}

/// Whether the updater plugin can install an update on Linux. It runs
/// `dpkg -i` for a deb build, `rpm -U` for an rpm build, and otherwise swaps
/// the running AppImage. A build with no bundle type, or one whose tool is
/// missing (the deb repacked for Arch), would only fail after a password
/// prompt. Pure so it can be tested on any OS.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_self_update_possible(kind: Option<BundleKind>, has_tool: impl Fn(&str) -> bool) -> bool {
    match kind {
        Some(BundleKind::AppImage) => true,
        Some(BundleKind::Deb) => has_tool("dpkg"),
        Some(BundleKind::Rpm) => has_tool("rpm"),
        Some(BundleKind::Other) | None => false,
    }
}

#[cfg(target_os = "linux")]
fn self_update_possible() -> bool {
    use std::os::unix::fs::PermissionsExt;
    use tauri::utils::config::BundleType;
    use tauri::utils::platform::bundle_type;

    let kind = bundle_type().map(|b| match b {
        BundleType::AppImage => BundleKind::AppImage,
        BundleType::Deb => BundleKind::Deb,
        BundleType::Rpm => BundleKind::Rpm,
        _ => BundleKind::Other,
    });
    let has_tool = |name: &str| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(std::path::PathBuf::from))
            .any(|dir| {
                std::fs::metadata(dir.join(name))
                    .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
            })
    };
    linux_self_update_possible(kind, has_tool)
}

#[cfg(not(target_os = "linux"))]
fn self_update_possible() -> bool {
    true
}

/// True when the packaging forces update checks off (AIVORELAY_DISABLE_UPDATER),
/// as the Nix package does: its install path is immutable, so self-update cannot
/// work. Linux packages without a supported bundle type or installer tool are
/// also disabled. This overlay is never written to the stored settings.
pub fn update_checks_forced_disabled() -> bool {
    static FORCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCED.get_or_init(|| {
        !crate::distribution::allows_update_checks() || std::env::var("AIVORELAY_DISABLE_UPDATER").is_ok_and(|value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off"
            )
        }) || !self_update_possible()
    })
}

/// The stored preference with the packaging override applied.
pub fn update_checks_effectively_enabled(settings: &AppSettings) -> bool {
    settings.update_checks_enabled && !update_checks_forced_disabled()
}

/// Saves the settings store and, on Unix, limits it to its owner. On Linux and
/// macOS the file can hold API keys, so other local users must not read it.
pub(crate) fn save_store_privately(
    app: &AppHandle,
    store: &tauri_plugin_store::Store<tauri::Wry>,
) -> Result<(), tauri_plugin_store::Error> {
    store.save()?;
    #[cfg(unix)]
    if let Some(path) = settings_store_disk_path(app) {
        restrict_to_owner(&path);
    }
    save_last_good_copy(app, store);
    Ok(())
}

/// The store plugin overwrites the settings file in place, also on its own
/// timer and at exit, so a crash or power loss can leave it cut off. This copy
/// is replaced atomically and is what a malformed file is restored from.
fn save_last_good_copy(app: &AppHandle, store: &tauri_plugin_store::Store<tauri::Wry>) {
    let Some(path) = settings_store_disk_path(app) else {
        return;
    };
    let document: serde_json::Map<String, Value> = store.entries().into_iter().collect();
    let result = serde_json::to_vec_pretty(&document)
        .map_err(std::io::Error::from)
        .and_then(|bytes| write_file_atomic(&last_good_copy_path(&path), &bytes));
    if let Err(error) = result {
        warn!("Failed to update the recovery copy of the settings: {error}");
    }
}

fn last_good_copy_path(store_path: &std::path::Path) -> PathBuf {
    store_path.with_file_name(format!("{SETTINGS_STORE_PATH}.last-good"))
}

/// On Unix the temporary file, and so the result, is readable by its owner only.
fn write_file_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn restore_last_good_copy(store_path: &std::path::Path) -> bool {
    let Ok(bytes) = fs::read(last_good_copy_path(store_path)) else {
        return false;
    };
    if parse_settings_store_document(&bytes).is_err() {
        return false;
    }
    match write_file_atomic(store_path, &bytes) {
        Ok(()) => true,
        Err(error) => {
            warn!("Failed to restore the settings from their recovery copy: {error}");
            false
        }
    }
}

/// Limits an existing settings store to its owner, so a file written by an earlier
/// version stops being readable by other users. No-op off Unix.
#[cfg(not(target_os = "windows"))]
pub(crate) fn restrict_settings_store_permissions(app: &AppHandle) {
    #[cfg(unix)]
    if let Some(path) = settings_store_disk_path(app) {
        if path.exists() {
            restrict_to_owner(&path);
        }
    }
    #[cfg(not(unix))]
    let _ = app;
}

#[cfg(unix)]
fn restrict_to_owner(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Err(error) = fs::set_permissions(path, fs::Permissions::from_mode(0o600)) {
        warn!("Failed to restrict {} to its owner: {error}", path.display());
    }
}

fn settings_store_disk_path(app: &AppHandle) -> Option<PathBuf> {
    crate::portable::resolve_app_data(app, SETTINGS_STORE_PATH).ok()
}

fn parse_settings_store_document(
    bytes: &[u8],
) -> Result<HashMap<String, Value>, serde_json::Error> {
    serde_json::from_slice(bytes)
}

fn settings_store_file_is_corrupted(app: &AppHandle) -> bool {
    let Some(path) = settings_store_disk_path(app) else {
        return false;
    };

    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => {
            warn!(
                "Could not read settings store '{}': {}",
                path.display(),
                error
            );
            return false;
        }
    };

    match parse_settings_store_document(&bytes) {
        Ok(_) => false,
        Err(error) => {
            // Once loaded, memory holds the settings, and a save in progress can
            // look malformed here. Only a file about to be loaded needs repair.
            if app
                .get_store(crate::portable::store_path(SETTINGS_STORE_PATH))
                .is_some()
            {
                return false;
            }
            backup_settings_bytes(&path, &bytes, "malformed");
            if restore_last_good_copy(&path) {
                warn!(
                    "Settings store '{}' was malformed and was restored from the last good copy: {}",
                    path.display(),
                    error
                );
                return false;
            }
            warn!(
                "Settings store '{}' is malformed and will be replaced with defaults: {}",
                path.display(),
                error
            );
            true
        }
    }
}

fn backup_settings_store_before_repair(app: &AppHandle, reason: &str) {
    let Some(path) = settings_store_disk_path(app) else {
        return;
    };
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            warn!("Failed to read settings for {reason} backup: {error}");
            return;
        }
    };
    backup_settings_bytes(&path, &bytes, reason);
}

fn backup_settings_bytes(path: &std::path::Path, bytes: &[u8], reason: &str) {
    use std::io::Write;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let backup_path = path.with_file_name(format!(
        "{}.{}.{}.bak",
        SETTINGS_STORE_PATH, timestamp, reason
    ));

    let mut backup_options = fs::OpenOptions::new();
    backup_options.write(true).create_new(true);
    // A backup is a full copy of the store, keys included.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        backup_options.mode(0o600);
    }
    let result = backup_options
        .open(&backup_path)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        });
    if let Err(err) = result {
        warn!(
            "Failed to back up settings store before {}: {}",
            reason, err
        );
    } else {
        info!(
            "Created settings backup before normalization or repair ({}) at {}",
            reason,
            backup_path.display()
        );
    }
}

pub fn get_default_settings() -> AppSettings {
    #[cfg(target_os = "windows")]
    let default_shortcut = "ctrl+space";
    #[cfg(target_os = "macos")]
    let default_shortcut = "option+space";
    #[cfg(target_os = "linux")]
    let default_shortcut = "ctrl+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_shortcut = "alt+space";

    #[cfg(target_os = "windows")]
    let default_send_shortcut = "ctrl+alt+space";
    #[cfg(target_os = "macos")]
    let default_send_shortcut = "option+command+space";
    #[cfg(target_os = "linux")]
    let default_send_shortcut = "ctrl+alt+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_send_shortcut = "alt+space";

    #[cfg(target_os = "windows")]
    let default_send_selection_shortcut = "ctrl+alt+shift+space";
    #[cfg(target_os = "macos")]
    let default_send_selection_shortcut = "option+command+shift+space";
    #[cfg(target_os = "linux")]
    let default_send_selection_shortcut = "ctrl+alt+shift+space";
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let default_send_selection_shortcut = "alt+shift+space";

    let mut bindings = HashMap::new();
    bindings.insert(
        "transcribe".to_string(),
        ShortcutBinding {
            id: "transcribe".to_string(),
            name: "Transcribe".to_string(),
            description: "Converts your speech into text.".to_string(),
            default_binding: default_shortcut.to_string(),
            current_binding: default_shortcut.to_string(),
        },
    );
    bindings.insert(
        "send_to_extension".to_string(),
        ShortcutBinding {
            id: "send_to_extension".to_string(),
            name: "Send to Extension".to_string(),
            description: "Send transcription to AivoRelay Connector.".to_string(),
            default_binding: default_send_shortcut.to_string(),
            current_binding: default_send_shortcut.to_string(),
        },
    );
    bindings.insert(
        "send_to_extension_with_selection".to_string(),
        ShortcutBinding {
            id: "send_to_extension_with_selection".to_string(),
            name: "Send + Selection to Extension".to_string(),
            description: "Send transcription plus copied selection to AivoRelay Connector."
                .to_string(),
            default_binding: default_send_selection_shortcut.to_string(),
            current_binding: default_send_selection_shortcut.to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    bindings.insert(
        "ai_replace_selection".to_string(),
        ShortcutBinding {
            id: "ai_replace_selection".to_string(),
            name: "AI Replace Selection".to_string(),
            description:
                "Cut selected text, speak an instruction, replace selection with AI output"
                    .to_string(),
            default_binding: "ctrl+shift+space".to_string(),
            current_binding: "ctrl+shift+space".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    bindings.insert(
        "send_screenshot_to_extension".to_string(),
        ShortcutBinding {
            id: "send_screenshot_to_extension".to_string(),
            name: "Send Screenshot to Extension".to_string(),
            description:
                "Capture screenshot with voice instruction and send to AivoRelay Connector."
                    .to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    bindings.insert(
        ANNOTATE_SCREENSHOT_BINDING_ID.to_string(),
        ShortcutBinding {
            id: ANNOTATE_SCREENSHOT_BINDING_ID.to_string(),
            name: "Draw on Screen while Talking".to_string(),
            description:
                "Draw annotations on a frozen screenshot while speaking and paste both into the focused app."
                    .to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    bindings.insert(
        "cancel".to_string(),
        ShortcutBinding {
            id: "cancel".to_string(),
            name: "Cancel".to_string(),
            description: "Cancels the current recording.".to_string(),
            default_binding: "escape".to_string(),
            current_binding: "escape".to_string(),
        },
    );
    bindings.insert(
        "repaste_last".to_string(),
        ShortcutBinding {
            id: "repaste_last".to_string(),
            name: "Repaste Last".to_string(),
            description: "Repastes latest text. Or, in case of network error, resends the recording and tries again.".to_string(),
            default_binding: "ctrl+shift+z".to_string(),
            current_binding: "ctrl+shift+z".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    bindings.insert(
        "voice_command".to_string(),
        ShortcutBinding {
            id: "voice_command".to_string(),
            name: "Voice Command".to_string(),
            description: "Speak to run predefined scripts or get AI-suggested PowerShell commands."
                .to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    #[cfg(target_os = "windows")]
    bindings.insert(
        "spawn_button".to_string(),
        ShortcutBinding {
            id: "spawn_button".to_string(),
            name: "Spawn Voice Activation Button".to_string(),
            description: "Open a floating on-screen voice activation button window.".to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    // Default profile shortcut (optional - uses global settings when active)
    bindings.insert(
        "transcribe_default".to_string(),
        ShortcutBinding {
            id: "transcribe_default".to_string(),
            name: "Transcribe (Default Profile)".to_string(),
            description: "Transcribe using global language settings, regardless of active profile."
                .to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    // Cycle through transcription profiles
    bindings.insert(
        "cycle_profile".to_string(),
        ShortcutBinding {
            id: "cycle_profile".to_string(),
            name: "Cycle Transcription Profile".to_string(),
            description: "Switch to the next transcription profile in the rotation.".to_string(),
            default_binding: "".to_string(),
            current_binding: "".to_string(),
        },
    );
    bindings.insert(
        PREVIEW_DELETE_LAST_WORD_BINDING_ID.to_string(),
        build_preview_delete_last_word_binding(String::new()),
    );
    bindings.insert(
        "read_clipboard".to_string(),
        ShortcutBinding {
            id: "read_clipboard".to_string(),
            name: "Read Clipboard".to_string(),
            description: "Read the current clipboard text with Text-to-Speech.".to_string(),
            default_binding: String::new(),
            current_binding: String::new(),
        },
    );
    bindings.insert(
        "read_selection_tts".to_string(),
        ShortcutBinding {
            id: "read_selection_tts".to_string(),
            name: "Copy Selection and Read".to_string(),
            description:
                "Copy selected text without replacing the clipboard, then read it with Text-to-Speech."
                    .to_string(),
            default_binding: String::new(),
            current_binding: String::new(),
        },
    );
    bindings.insert(
        "read_selection_direct_tts".to_string(),
        ShortcutBinding {
            id: "read_selection_direct_tts".to_string(),
            name: "Read Selection Without Copying".to_string(),
            description:
                "Read text exposed as selected by Windows accessibility without using the clipboard."
                    .to_string(),
            default_binding: String::new(),
            current_binding: String::new(),
        },
    );
    bindings.insert(
        TTS_PLAY_HISTORY_FALLBACK_BINDING_ID.to_string(),
        ShortcutBinding {
            id: TTS_PLAY_HISTORY_FALLBACK_BINDING_ID.to_string(),
            name: "TTS Play / Pause History Fallback".to_string(),
            description:
                "Play or pause the active TTS overlay, or replay the newest Interactive History result when the overlay is closed."
                    .to_string(),
            default_binding: default_tts_play_pause_hotkey(),
            current_binding: default_tts_play_pause_hotkey(),
        },
    );
    bindings.insert(
        NOTE_RECORD_BINDING_ID.to_string(),
        ShortcutBinding {
            id: NOTE_RECORD_BINDING_ID.to_string(),
            name: "Record Note".to_string(),
            description: "Start or stop recording a voice note.".to_string(),
            default_binding: String::new(),
            current_binding: String::new(),
        },
    );

    AppSettings {
        bindings,
        push_to_talk: true,
        auto_shortcut_activation: false,
        allow_shared_profile_shortcuts: false,
        shortcut_hold_threshold_ms: default_shortcut_hold_threshold_ms(),
        preview_output_only_enabled: false,
        audio_feedback: false,
        result_ready_audio_feedback: false,
        audio_feedback_volume: default_audio_feedback_volume(),
        sound_theme: default_sound_theme(),
        start_hidden: default_start_hidden(),
        first_start_wizard_skipped: false,
        never_launch_webview: false,
        unload_webview_on_close: false,
        show_speech_only_mode_in_tray: false,
        autostart_enabled: default_autostart_enabled(),
        autostart_as_admin_enabled: false,
        hide_admin_in_window_title: false,
        show_tray_icon: default_show_tray_icon(),
        show_tray_shortcut_guide: default_true(),
        show_tray_shortcut_guide_in_main_menu: false,
        tray_icon_blinking_enabled: false,
        tray_icon_blink_on_recording: true,
        tray_icon_blink_on_processing: true,
        tray_icon_blink_frequency_hz: default_tray_icon_blink_frequency_hz(),
        update_checks_enabled: default_update_checks_enabled(),
        selected_model: "".to_string(),
        recent_local_models: Vec::new(),
        auto_switch_unavailable_model: false,
        transcription_provider: default_transcription_provider(),
        remote_stt: default_remote_stt_settings(),
        astra_reasoning_effort: default_astra_reasoning_effort(),
        astra_prompts: default_astra_prompts(),
        astra_default_prompt_version: crate::managers::astra_stt::ASTRA_PROMPT_VERSION,
        astra_selected_prompt_id: None,
        gemini_neon_prompts: LlmSttPromptSet::default(),
        gemini_helium_prompts: LlmSttPromptSet::default(),
        recording_llm_stt_prompt: None,
        astra_codex_keep_alive: false,
        astra_codex_process_mode: Some(AstraCodexProcessMode::OnPress),
        astra_codex_idle_timeout_minutes: default_astra_codex_idle_timeout_minutes(),
        astra_fast_mode: false,
        llm_stt_audio_compression: LlmAudioCompression::default(),
        llm_stt_stream_upload: false,
        astra_codex_api_fallback: false,
        astra_fallback_chain: None,
        astra_fallback_chain_timeout_minutes: None,
        astra_codex_fallback_cooldown_hours: default_astra_fallback_cooldown_hours(),
        astra_fallback_cooldowns: Vec::new(),
        gemini_llm_antigravity_api_fallback: false,
        gemini_llm_fallback_chain: None,
        gemini_llm_fallback_chain_timeout_minutes: None,
        gemini_llm_antigravity_fallback_cooldown_hours: default_astra_fallback_cooldown_hours(),
        gemini_llm_antigravity_process_mode: default_gemini_llm_antigravity_process_mode(),
        gemini_llm_antigravity_idle_timeout_minutes: default_astra_codex_idle_timeout_minutes(),
        file_transcription_model_selection: None,
        file_transcription_model_configs: HashMap::new(),
        file_soniox_enable_speaker_diarization: None,
        file_soniox_language_hints: None,
        file_soniox_enable_language_identification: None,
        file_deepgram_diarize: None,
        file_deepgram_multichannel: None,
        live_sound_model_selection: None,
        live_sound_gemini_mode: None,
        openai_realtime_whisper_delay: OpenAiRealtimeWhisperDelay::default(),
        openai_realtime_whisper_keywords: String::new(),
        openai_realtime_whisper_flatten_enabled: false,
        soniox_model: default_soniox_model(),
        soniox_timeout_seconds: default_soniox_timeout_seconds(),
        soniox_live_enabled: default_soniox_live_enabled(),
        soniox_language_hints: default_soniox_language_hints(),
        gemini_language_code: default_gemini_language_code(),
        gemini_custom_vocabulary: Vec::new(),
        gemini_live_mode: GeminiTranscriptionMode::Smart,
        gemini_live_early_finalization_enabled: true,
        gemini_live_early_finalization_delay_ms: default_gemini_early_finalization_delay_ms(),
        gemini_live_early_finalization_append_space: true,
        gemini_dictation_mode: None,
        gemini_file_mode: GeminiTranscriptionMode::Smart,
        gemini_file_diarization: false,
        soniox_context_general_json: String::new(),
        soniox_context_text: String::new(),
        soniox_context_terms: Vec::new(),
        soniox_use_profile_language_hint_only: default_false(),
        soniox_language_hints_strict: default_false(),
        soniox_enable_endpoint_detection: default_true(),
        soniox_max_endpoint_delay_ms: default_soniox_max_endpoint_delay_ms(),
        soniox_endpoint_sensitivity: default_soniox_endpoint_sensitivity(),
        soniox_enable_language_identification: default_true(),
        soniox_enable_speaker_diarization: default_true(),
        soniox_keepalive_interval_seconds: default_soniox_keepalive_interval_seconds(),
        soniox_live_finalize_timeout_ms: default_soniox_live_finalize_timeout_ms(),
        soniox_live_instant_stop: default_false(),
        soniox_optimize_delivery_preconnect_enabled: default_false(),
        soniox_realtime_fuzzy_correction_enabled: default_false(),
        soniox_realtime_keep_safety_buffer_enabled: default_false(),
        deepgram_model: default_deepgram_model(),
        deepgram_timeout_seconds: default_deepgram_timeout_seconds(),
        deepgram_live_enabled: default_deepgram_live_enabled(),
        deepgram_keepalive_interval_seconds: default_deepgram_keepalive_interval_seconds(),
        deepgram_live_finalize_timeout_ms: default_deepgram_live_finalize_timeout_ms(),
        deepgram_live_instant_stop: default_false(),
        deepgram_interim_results: default_true(),
        live_sound_enable_speaker_diarization: default_true(),
        deepgram_smart_format: default_true(),
        deepgram_diarize: default_false(),
        deepgram_endpointing_enabled: default_true(),
        deepgram_endpointing_ms: default_deepgram_endpointing_ms(),
        elevenlabs_stt_no_verbatim: false,
        elevenlabs_stt_numbers_as_digits: false,
        elevenlabs_stt_tag_audio_events: false,
        elevenlabs_stt_zero_retention: false,
        always_on_microphone: false,
        selected_microphone: None,
        selected_channel: None,
        last_manual_microphone: None,
        selected_microphone_auto_switch_enabled: default_false(),
        selected_microphone_name_pattern: String::new(),
        clamshell_microphone: None,
        live_sound_microphone: None,
        selected_output_device: None,
        live_sound_capture_source: default_live_sound_capture_source(),
        live_sound_transcription_provider: LiveSoundTranscriptionProvider::RemoteSoniox,
        live_sound_auto_stop_minutes: default_live_sound_auto_stop_minutes(),
        live_sound_soniox_endpoint_detection: None,
        live_sound_soniox_max_endpoint_delay_ms: None,
        live_sound_deepgram_endpointing_enabled: None,
        live_sound_deepgram_endpointing_ms: None,
        translate_to_english: false,
        selected_language: "auto".to_string(),
        spoken_languages: Vec::new(),
        language_detection: crate::language_detection::LanguageDetectionMode::WhenNeeded,
        language_detection_window_secs: default_language_detection_window_secs(),
        chinese_script: default_chinese_script(),
        overlay_position: default_overlay_position(),
        recording_overlay_enabled: default_recording_overlay_enabled(),
        auto_position_allow_reserved_areas: false,
        recording_overlay_use_manual_position: false,
        recording_overlay_has_saved_custom_position: false,
        recording_overlay_manual_position_uses_physical_px: false,
        recording_overlay_custom_x_px: default_recording_overlay_custom_x_px(),
        recording_overlay_custom_y_px: default_recording_overlay_custom_y_px(),
        error_overlay_auto_hide_ms: default_error_overlay_auto_hide_ms(),
        error_feedback_enabled: default_true(),
        recording_overlay_custom_enabled: false,
        recording_overlay_show_drag_grip: true,
        recording_overlay_entrance_animation: default_recording_overlay_entrance_animation(),
        recording_overlay_exit_animation: default_recording_overlay_exit_animation(),
        low_memory_overlay_design: LowMemoryOverlayDesign::default(),
        low_memory_overlay_enabled: true,
        low_memory_overlay_in_normal_mode: false,
        low_memory_overlay_color: String::new(),
        recording_overlay_theme: default_recording_overlay_theme(),
        recording_overlay_background_mode: default_recording_overlay_background_mode(),
        recording_overlay_material_mode: default_recording_overlay_material_mode(),
        recording_overlay_centerpiece_mode: default_recording_overlay_centerpiece_mode(),
        recording_overlay_animated_border_mode: default_recording_overlay_animated_border_mode(),
        recording_overlay_show_status_icon: default_true(),
        recording_overlay_status_icon_style: default_recording_overlay_status_icon_style(),
        recording_overlay_cancel_button_invisible: false,
        recording_overlay_show_cancel_button: default_true(),
        recording_overlay_bar_count: default_recording_overlay_bar_count(),
        recording_overlay_width_px: default_recording_overlay_width_px(),
        recording_overlay_bar_width_px: default_recording_overlay_bar_width_px(),
        recording_overlay_bar_style: default_recording_overlay_bar_style(),
        recording_overlay_accent_color: default_recording_overlay_accent_color(),
        recording_overlay_status_icon_color: default_recording_overlay_status_icon_color(),
        recording_overlay_cancel_icon_color: default_recording_overlay_cancel_icon_color(),
        recording_overlay_surface_base_color: default_recording_overlay_surface_base_color(),
        recording_overlay_body_background_color: default_recording_overlay_body_background_color(),
        recording_overlay_audio_reactive_scale: false,
        recording_overlay_audio_reactive_scale_max_percent:
            default_recording_overlay_audio_reactive_scale_max_percent(),
        recording_overlay_voice_sensitivity_percent:
            default_recording_overlay_voice_sensitivity_percent(),
        recording_overlay_animation_softness_percent:
            default_recording_overlay_animation_softness_percent(),
        recording_overlay_depth_parallax_percent: default_recording_overlay_depth_parallax_percent(
        ),
        recording_overlay_opacity_percent: default_recording_overlay_opacity_percent(),
        recording_overlay_silence_fade: false,
        recording_overlay_silence_opacity_percent:
            default_recording_overlay_silence_opacity_percent(),
        recording_overlay_decapitalize_indicator_mode:
            default_recording_overlay_decapitalize_indicator_mode(),
        recording_overlay_decapitalize_indicator_custom_text: String::new(),
        recording_overlay_decapitalize_indicator_font_family:
            default_recording_overlay_decapitalize_indicator_font_family(),
        recording_overlay_decapitalize_indicator_font_size_px:
            default_recording_overlay_decapitalize_indicator_font_size_px(),
        recording_overlay_decapitalize_indicator_color:
            default_recording_overlay_decapitalize_indicator_color(),
        recording_overlay_user_presets: Vec::new(),
        soniox_live_preview_enabled: default_soniox_live_preview_enabled(),
        soniox_live_preview_position: default_soniox_live_preview_position(),
        soniox_live_preview_cursor_offset_px: default_soniox_live_preview_cursor_offset_px(),
        soniox_live_preview_size: default_soniox_live_preview_size(),
        soniox_live_preview_custom_x_px: default_soniox_live_preview_custom_x_px(),
        soniox_live_preview_custom_y_px: default_soniox_live_preview_custom_y_px(),
        soniox_live_preview_custom_width_px: default_soniox_live_preview_custom_width_px(),
        soniox_live_preview_custom_height_px: default_soniox_live_preview_custom_height_px(),
        soniox_live_preview_theme: default_soniox_live_preview_theme(),
        soniox_live_preview_opacity_percent: default_soniox_live_preview_opacity_percent(),
        soniox_live_preview_font_color: default_soniox_live_preview_font_color(),
        soniox_live_preview_interim_font_color: default_soniox_live_preview_interim_font_color(),
        soniox_live_preview_accent_color: default_soniox_live_preview_accent_color(),
        soniox_live_preview_interim_opacity_percent:
            default_soniox_live_preview_interim_opacity_percent(),
        native_streaming_live_output_models: Vec::new(),
        native_streaming_show_interim_longer: default_native_streaming_show_interim_longer(),
        native_streaming_latency_presets: HashMap::new(),
        soniox_live_preview_close_hotkey: String::new(),
        soniox_live_preview_clear_hotkey: String::new(),
        soniox_live_preview_flush_hotkey: String::new(),
        soniox_live_preview_process_hotkey: String::new(),
        soniox_live_preview_insert_hotkey: String::new(),
        soniox_live_preview_delete_until_dot_or_comma_hotkey: String::new(),
        soniox_live_preview_delete_until_dot_hotkey: String::new(),
        soniox_live_preview_delete_last_word_hotkey: String::new(),
        soniox_live_preview_show_clear_button: default_true(),
        soniox_live_preview_show_flush_button: default_true(),
        soniox_live_preview_show_process_button: default_true(),
        soniox_live_preview_show_insert_button: default_true(),
        soniox_live_preview_show_delete_until_dot_or_comma_button: default_true(),
        soniox_live_preview_show_delete_until_dot_button: default_true(),
        soniox_live_preview_show_delete_last_word_button: default_true(),
        soniox_live_preview_ctrl_backspace_delete_last_word: default_true(),
        soniox_live_preview_backspace_delete_last_char: default_true(),
        soniox_live_preview_show_drag_grip: default_true(),
        local_preview_auto_flush_enabled: default_local_preview_auto_flush_enabled(),
        local_preview_auto_flush_interval_ms: default_local_preview_auto_flush_interval_ms(),
        local_preview_auto_flush_overlap_ms: default_local_preview_auto_flush_overlap_ms(),
        soniox_live_preview_sliding_lm_window_enabled: false,
        soniox_live_preview_sliding_lm_window_prompt:
            default_soniox_live_preview_sliding_lm_window_prompt(),
        soniox_live_preview_sliding_lm_window_tail_words:
            default_soniox_live_preview_sliding_lm_window_tail_words(),
        debug_mode: false,
        log_level: default_log_level(),
        log_transcription_text: false,
        custom_words: Vec::new(),
        custom_words_enabled: default_custom_words_enabled(),
        custom_words_ngram_enabled: default_custom_words_ngram_enabled(),
        model_unload_timeout: ModelUnloadTimeout::default(),
        word_correction_threshold: default_word_correction_threshold(),
        history_limit: default_history_limit(),
        recording_retention_period: default_recording_retention_period(),
        dictation_stats_enabled: false,
        dictation_word_count: 0,
        dictation_word_count_since_ms: None,
        dictation_character_count: 0,
        dictation_character_count_since_ms: None,
        paste_method: PasteMethod::default(),
        typing_tool: TypingTool::default(),
        external_script_path: None,
        external_script_capture_stdout: false,
        paste_delay_ms: default_paste_delay_ms(),
        convert_lf_to_crlf: true,
        clipboard_handling: ClipboardHandling::default(),
        clipboard_history_allowed: default_true(),
        auto_submit: default_auto_submit(),
        auto_submit_key: AutoSubmitKey::default(),
        transcription_output_defaults: ProfileOutputSettings::default(),
        post_process_enabled: default_post_process_enabled(),
        post_process_live_stream_insert: false,
        post_process_skip_short_enabled: false,
        post_process_skip_short_min_words: default_post_process_skip_short_min_words(),
        beta_cli_post_processing_enabled: false,
        post_process_cli: CliSettings::default(),
        post_process_provider_id: default_post_process_provider_id(),
        post_process_providers: default_post_process_providers(),
        post_process_api_keys: default_post_process_api_keys(),
        post_process_models: default_post_process_models(),
        post_process_prompts: default_post_process_prompts(),
        custom_prompt_variables: Vec::new(),
        post_process_selected_prompt_id: None,
        post_process_benchmark_collapsed: default_post_process_benchmark_collapsed(),
        post_process_benchmark_system_prompt: default_post_process_benchmark_system_prompt(),
        post_process_benchmark_user_message: default_post_process_benchmark_user_message(),
        post_process_benchmark_log: Vec::new(),
        post_process_benchmark_use_selected_prompt: true,
        post_process_benchmark_stream: true,
        llm_context_prev_transcript_enabled: true,
        llm_context_prev_transcript_max_words: default_llm_context_prev_transcript_max_words(),
        llm_context_prev_transcript_expiry_seconds:
            default_llm_context_prev_transcript_expiry_seconds(),
        ai_replace_system_prompt: default_ai_replace_system_prompt(),
        ai_replace_user_prompt: default_ai_replace_user_prompt(),
        ai_replace_max_chars: default_ai_replace_max_chars(),
        ai_replace_restore_on_error: default_ai_replace_restore_on_error(),
        ai_replace_protect_target: true,
        ai_replace_target_window: None,
        ai_replace_allow_no_selection: default_ai_replace_allow_no_selection(),
        ai_replace_no_selection_system_prompt: default_ai_replace_no_selection_system_prompt(),
        ai_replace_no_selection_user_prompt: default_ai_replace_no_selection_user_prompt(),
        ai_replace_allow_quick_tap: default_ai_replace_allow_quick_tap(),
        ai_replace_quick_tap_threshold_ms: default_ai_replace_quick_tap_threshold_ms(),
        ai_replace_quick_tap_system_prompt: default_ai_replace_quick_tap_system_prompt(),
        ai_replace_quick_tap_user_prompt: default_ai_replace_user_prompt(),
        ai_replace_provider_id: None,
        ai_replace_api_keys: SecretMap::default(),
        ai_replace_models: HashMap::new(),
        send_to_extension_with_selection_system_prompt:
            default_send_to_extension_with_selection_system_prompt(),
        send_to_extension_with_selection_user_prompt:
            default_send_to_extension_with_selection_user_prompt(),
        send_to_extension_with_selection_allow_no_voice: true,
        send_to_extension_with_selection_quick_tap_threshold_ms: default_quick_tap_threshold_ms(),
        send_to_extension_with_selection_no_voice_system_prompt: String::new(),
        send_to_extension_enabled: false,
        send_to_extension_push_to_talk: true,
        send_to_extension_with_selection_enabled: false,
        send_to_extension_with_selection_push_to_talk: true,
        ai_replace_selection_push_to_talk: true,
        mute_while_recording: false,
        mute_immediately: false,
        pause_media_while_recording: false,
        queue_recording_during_processing: false,
        save_cancelled_recordings_in_history: false,
        filter_silence: default_filter_silence(),
        vad_backend: VadBackend::default(),
        dictation_whisper_chunking: false,
        whisper_chunk_min_secs: default_whisper_chunk_min_secs(),
        whisper_chunk_max_secs: default_whisper_chunk_max_secs(),
        file_transcription_chunking_mode: default_file_transcription_chunking_mode(),
        file_transcription_chunking_max_minutes: default_file_transcription_chunking_max_minutes(),
        microphone_input_boost_db_by_device: default_microphone_input_boost_db_by_device(),
        microphone_input_boost_db: default_microphone_input_boost_db(),
        microphone_noise_cancellation_enabled: false,
        microphone_noise_cancellation_method: MicrophoneNoiseCancellationMethod::default(),
        connector_port: default_connector_port(),
        connector_enabled: default_connector_enabled(),
        connector_encryption_enabled: default_connector_encryption_enabled(),
        connector_allow_any_cors: default_connector_allow_any_cors(),
        connector_cors: default_connector_cors(),
        connector_auto_open_enabled: default_connector_auto_open_enabled(),
        connector_auto_open_url: default_connector_auto_open_url(),
        screenshot_capture_method: default_screenshot_capture_method(),
        native_region_capture_mode: default_native_region_capture_mode(),
        screenshot_capture_command: default_screenshot_capture_command(),
        screenshot_folder: default_screenshot_folder(),
        screenshot_require_recent: true,
        screenshot_timeout_seconds: default_screenshot_timeout_seconds(),
        screenshot_include_subfolders: true,
        screenshot_allow_no_voice: true,
        screenshot_quick_tap_threshold_ms: default_quick_tap_threshold_ms(),
        screenshot_no_voice_default_prompt: default_screenshot_no_voice_default_prompt(),
        send_screenshot_to_extension_enabled: false,
        send_screenshot_to_extension_push_to_talk: true,
        annotate_screenshot_enabled: false,
        annotate_screenshot_push_to_talk: false,
        annotate_screenshot_paste_delay_ms: default_annotate_screenshot_paste_delay_ms(),
        app_language: default_app_language(),
        connector_password: SecretString::default(),
        connector_password_user_set: false,
        connector_pending_password: None.into(),
        connector_last_export_dir: String::new(),
        connector_last_export_extension_id: String::new(),
        connector_last_export_manifest_key: String::new(),
        transcription_prompts: HashMap::new(),
        transcription_profiles: Vec::new(),
        diarization_speaker_name_profiles: Vec::new(),
        active_profile_id: default_active_profile_id(),
        profile_switch_overlay_enabled: true,
        automatic_app_profiles_enabled: false,
        recording_overlay_show_app: false,
        shared_shortcut_show_profile: false,
        send_selected_text: SendSelectedTextSettings::default(),
        // Voice Command Center
        voice_command_enabled: false,
        voice_command_push_to_talk: true,
        voice_commands: Vec::new(),
        voice_command_default_threshold: default_voice_command_threshold(),
        voice_command_llm_fallback: true,
        voice_command_system_prompt: default_voice_command_system_prompt(),
        voice_command_defaults: VoiceCommandDefaults::default(),
        voice_command_template: String::new(), // Deprecated, kept for migration
        voice_command_keep_window_open: false, // Deprecated, kept for migration
        voice_command_auto_run: false,
        voice_command_auto_run_seconds: default_voice_command_auto_run_seconds(),
        // Extended Thinking / Reasoning
        post_process_reasoning_enabled: false,
        post_process_reasoning_budget: default_reasoning_budget(),
        post_process_connection_warmup: false,
        ai_replace_reasoning_enabled: false,
        ai_replace_reasoning_budget: default_reasoning_budget(),
        learned_reasoning_modes: HashMap::new(),
        // Voice Command LLM Settings
        voice_command_provider_id: None,
        voice_command_api_keys: SecretMap::default(),
        voice_command_models: HashMap::new(),
        voice_command_reasoning_enabled: false,
        voice_command_reasoning_budget: default_reasoning_budget(),
        // Voice Command Fuzzy Matching
        voice_command_use_levenshtein: true,
        voice_command_levenshtein_threshold: default_voice_command_levenshtein_threshold(),
        voice_command_use_phonetic: true,
        voice_command_phonetic_boost: default_voice_command_phonetic_boost(),
        voice_command_word_similarity_threshold: default_voice_command_word_similarity_threshold(),
        voice_command_min_phrase_completeness: default_voice_command_min_phrase_completeness(),
        // Beta Feature Flags
        beta_voice_commands_enabled: false,
        beta_notes_enabled: false,
        voice_button_show_aot_toggle: false,
        voice_button_single_click_close: false,
        // Text Replacement
        text_replacements_enabled: false,
        text_replacements: Vec::new(),
        tts: TtsSettings::default(),
        text_replacements_before_llm: false,
        text_replacement_decapitalize_after_edit_key_enabled: false,
        text_replacement_decapitalize_after_edit_key:
            default_text_replacement_decapitalize_after_edit_key(),
        text_replacement_decapitalize_after_edit_secondary_key_enabled: false,
        text_replacement_decapitalize_after_edit_secondary_key:
            default_text_replacement_decapitalize_after_edit_secondary_key(),
        text_replacement_decapitalize_timeout_ms: default_text_replacement_decapitalize_timeout_ms(
        ),
        text_replacement_decapitalize_standard_post_recording_monitor_ms:
            default_text_replacement_decapitalize_standard_post_recording_monitor_ms(),
        output_whitespace_leading_mode: OutputWhitespaceMode::default(),
        output_whitespace_trailing_mode: OutputWhitespaceMode::default(),
        smart_spacing_enabled: false,
        smart_spacing_fix_case: true,
        smart_spacing_join_sentences: true,
        // Audio Processing
        filler_word_filter_enabled: false,
        custom_filler_words: None,
        whisper_accelerator: WhisperAcceleratorSetting::default(),
        ort_accelerator: OrtAcceleratorSetting::default(),
        whisper_gpu_device: default_whisper_gpu_device(),
        zero_width_filter_enabled: true,
        vad_threshold: default_vad_threshold(),
        // Shortcut Engine (Windows only)
        shortcut_engine: ShortcutEngine::default(),
        // UI State
        sidebar_pinned: false,
        sidebar_width: default_sidebar_width(),
        // Recording Auto-Stop
        recording_auto_stop_enabled: false,
        recording_auto_stop_timeout_seconds: 1800,
        recording_auto_stop_paste: false,
        recording_silence_auto_stop_enabled: false,
        recording_silence_auto_stop_seconds: default_recording_silence_auto_stop_seconds(),
        // Spoken End-Word
        recording_spoken_end_word_enabled: false,
        recording_spoken_end_word_phrases: default_recording_spoken_end_word_phrases(),
        recording_spoken_end_word_strip: true,
        extra_recording_buffer_ms: 0,
        dictation_quick_tap_threshold_ms: default_dictation_quick_tap_threshold_ms(),
        lazy_stream_close: false,
        airpods_mode: false,
        // Window Geometry
        remember_window_size: true,
        remember_window_position: true,
        saved_window_width: 0,
        saved_window_height: 0,
        saved_window_x: i32::MIN,
        saved_window_y: i32::MIN,
    }
}

#[derive(Clone, Debug)]
enum JsonPathSegment {
    Key(String),
    Index(usize),
}

fn parse_json_path(path: &str) -> Vec<JsonPathSegment> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = path.chars().collect();
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '.' => {
                if !current.is_empty() {
                    segments.push(JsonPathSegment::Key(std::mem::take(&mut current)));
                }
                index += 1;
            }
            '[' => {
                if !current.is_empty() {
                    segments.push(JsonPathSegment::Key(std::mem::take(&mut current)));
                }
                index += 1;
                let mut raw_index = String::new();
                while index < chars.len() && chars[index] != ']' {
                    raw_index.push(chars[index]);
                    index += 1;
                }
                if let Ok(parsed) = raw_index.parse::<usize>() {
                    segments.push(JsonPathSegment::Index(parsed));
                }
                if index < chars.len() && chars[index] == ']' {
                    index += 1;
                }
            }
            ch => {
                current.push(ch);
                index += 1;
            }
        }
    }

    if !current.is_empty() {
        segments.push(JsonPathSegment::Key(current));
    }

    segments
}

fn merge_json_with_defaults(default_value: &Value, current_value: &Value) -> Value {
    match (default_value, current_value) {
        (Value::Object(default_map), Value::Object(current_map)) => {
            let mut merged = default_map.clone();
            for (key, current_child) in current_map {
                if let Some(default_child) = default_map.get(key) {
                    merged.insert(
                        key.clone(),
                        merge_json_with_defaults(default_child, current_child),
                    );
                } else {
                    merged.insert(key.clone(), current_child.clone());
                }
            }
            Value::Object(merged)
        }
        (Value::Array(default_items), Value::Array(current_items)) => {
            if let Some(default_item) = default_items.first() {
                Value::Array(
                    current_items
                        .iter()
                        .map(|item| {
                            // Items that carry an `id` merge against their own default,
                            // not the first one: providers differ in which optional
                            // fields are null (Apple Intelligence has no models endpoint).
                            let template = item
                                .get("id")
                                .and_then(|id| {
                                    default_items.iter().find(|default| default.get("id") == Some(id))
                                })
                                .unwrap_or(default_item);
                            merge_json_with_defaults(template, item)
                        })
                        .collect(),
                )
            } else {
                Value::Array(current_items.clone())
            }
        }
        (Value::Null, current) => current.clone(),
        (default, current)
            if std::mem::discriminant(default) == std::mem::discriminant(current) =>
        {
            current.clone()
        }
        (default, _) => default.clone(),
    }
}

fn value_at_path<'a>(value: &'a Value, path: &[JsonPathSegment]) -> Option<&'a Value> {
    let mut current = value;
    for segment in path {
        match segment {
            JsonPathSegment::Key(key) => {
                current = current.as_object()?.get(key)?;
            }
            JsonPathSegment::Index(index) => {
                current = current.as_array()?.get(*index)?;
            }
        }
    }
    Some(current)
}

fn set_value_at_path(target: &mut Value, path: &[JsonPathSegment], replacement: Value) -> bool {
    if path.is_empty() {
        *target = replacement;
        return true;
    }

    let mut current = target;
    for segment in &path[..path.len() - 1] {
        match segment {
            JsonPathSegment::Key(key) => {
                let Some(next) = current.as_object_mut().and_then(|map| map.get_mut(key)) else {
                    return false;
                };
                current = next;
            }
            JsonPathSegment::Index(index) => {
                let Some(next) = current
                    .as_array_mut()
                    .and_then(|items| items.get_mut(*index))
                else {
                    return false;
                };
                current = next;
            }
        }
    }

    match &path[path.len() - 1] {
        JsonPathSegment::Key(key) => current
            .as_object_mut()
            .map(|map| {
                map.insert(key.clone(), replacement);
                true
            })
            .unwrap_or(false),
        JsonPathSegment::Index(index) => current
            .as_array_mut()
            .and_then(|items| items.get_mut(*index))
            .map(|slot| {
                *slot = replacement;
                true
            })
            .unwrap_or(false),
    }
}

fn remove_value_at_path(target: &mut Value, path: &[JsonPathSegment]) -> bool {
    if path.is_empty() {
        return false;
    }

    let mut current = target;
    for segment in &path[..path.len() - 1] {
        match segment {
            JsonPathSegment::Key(key) => {
                let Some(next) = current.as_object_mut().and_then(|map| map.get_mut(key)) else {
                    return false;
                };
                current = next;
            }
            JsonPathSegment::Index(index) => {
                let Some(next) = current
                    .as_array_mut()
                    .and_then(|items| items.get_mut(*index))
                else {
                    return false;
                };
                current = next;
            }
        }
    }

    match &path[path.len() - 1] {
        JsonPathSegment::Key(key) => current
            .as_object_mut()
            .map(|map| map.remove(key).is_some())
            .unwrap_or(false),
        JsonPathSegment::Index(index) => current
            .as_array_mut()
            .map(|items| {
                if *index < items.len() {
                    items.remove(*index);
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false),
    }
}

fn repair_settings_value_at_path(candidate: &mut Value, default_value: &Value, path: &str) -> bool {
    let segments = parse_json_path(path);
    if segments.is_empty() {
        return false;
    }

    for prefix_len in (1..=segments.len()).rev() {
        let prefix = &segments[..prefix_len];
        if let Some(default_replacement) = value_at_path(default_value, prefix) {
            if set_value_at_path(candidate, prefix, default_replacement.clone()) {
                return true;
            }
        }
        if remove_value_at_path(candidate, prefix) {
            return true;
        }
    }

    false
}

fn normalize_legacy_alias(candidate: &mut Value, canonical_key: &str, legacy_alias: &str) -> bool {
    let Some(object) = candidate.as_object_mut() else {
        return false;
    };

    let Some(alias_value) = object.remove(legacy_alias) else {
        return false;
    };

    object.entry(canonical_key).or_insert(alias_value);
    true
}

fn normalize_legacy_aliases(candidate: &mut Value) -> bool {
    let mut changed = false;
    changed |= normalize_legacy_alias(
        candidate,
        "local_preview_auto_flush_enabled",
        "soniox_live_preview_local_auto_flush_enabled",
    );
    changed |= normalize_legacy_alias(
        candidate,
        "local_preview_auto_flush_interval_ms",
        "soniox_live_preview_local_auto_flush_interval_ms",
    );
    changed |= normalize_legacy_alias(
        candidate,
        "local_preview_auto_flush_overlap_ms",
        "soniox_live_preview_local_auto_flush_overlap_ms",
    );
    changed |= normalize_legacy_recording_overlay_settings(candidate);
    changed |= normalize_legacy_clipboard_history(candidate);
    changed |= normalize_legacy_astra_codex_process_mode(candidate);
    changed
}

fn normalize_legacy_astra_codex_process_mode(candidate: &mut Value) -> bool {
    let Some(object) = candidate.as_object_mut() else {
        return false;
    };
    let missing_or_null = matches!(
        object.get("astra_codex_process_mode"),
        None | Some(Value::Null)
    );
    if !missing_or_null {
        return false;
    }
    let Some(keep_alive) = object
        .get("astra_codex_keep_alive")
        .and_then(Value::as_bool)
    else {
        return false;
    };
    let mode = if keep_alive { "always" } else { "on_press" };
    object.insert(
        "astra_codex_process_mode".to_string(),
        Value::String(mode.to_string()),
    );
    true
}

fn normalize_legacy_whisper_gpu_device(candidate: &mut Value) -> bool {
    let Some(object) = candidate.as_object_mut() else {
        return false;
    };

    if !matches!(object.get("whisper_gpu_device"), Some(Value::Number(_))) {
        return false;
    }

    object.insert("whisper_gpu_device".to_string(), Value::Null);
    true
}

/// Legacy `copy_to_clipboard` handling mode is superseded by the dedicated
/// history setting: it used to keep the final transcription on the clipboard,
/// which now maps to "don't restore" + "save final text only".
/// Migrates two legacy clipboard shapes:
/// - `clipboard_handling: "copy_to_clipboard"` (pre-history-setting builds)
///   becomes `keep_transcription` with history capture allowed, preserving
///   the exact legacy behavior.
/// - `clipboard_history_mode` (short-lived enum: dont_save /
///   save_final_text_only / keep_chunks) becomes the boolean
///   `clipboard_history_allowed`.
fn normalize_legacy_clipboard_history(candidate: &mut Value) -> bool {
    let Some(object) = candidate.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    if object.get("clipboard_handling").and_then(Value::as_str)
        == Some("copy_to_clipboard")
    {
        object.insert(
            "clipboard_handling".to_string(),
            Value::String("keep_transcription".to_string()),
        );
        object
            .entry("clipboard_history_allowed".to_string())
            .or_insert(Value::Bool(true));
        changed = true;
    }
    if object.get("clipboard_handling").and_then(Value::as_str) == Some("dont_modify") {
        object.insert(
            "clipboard_handling".to_string(),
            Value::String("restore_plain_text".to_string()),
        );
        changed = true;
    }
    if let Some(mode) = object.get("clipboard_history_mode").and_then(Value::as_str) {
        let allowed = mode != "dont_save";
        object
            .entry("clipboard_history_allowed".to_string())
            .or_insert(Value::Bool(allowed));
        object.remove("clipboard_history_mode");
        changed = true;
    }
    changed
}

fn normalize_legacy_recording_overlay_settings(candidate: &mut Value) -> bool {
    let Some(object) = candidate.as_object_mut() else {
        return false;
    };

    let legacy_position = object
        .get("overlay_position")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut changed = false;

    if !object.contains_key("recording_overlay_enabled") {
        let enabled = match legacy_position.as_deref() {
            Some("none") => false,
            Some(_) => true,
            None => default_recording_overlay_enabled(),
        };
        object.insert(
            "recording_overlay_enabled".to_string(),
            Value::Bool(enabled),
        );
        changed = true;
    }

    // `None` used to carry visibility. Keep accepting it from old JSON, but
    // retain a useful automatic position now that visibility has its own field.
    if legacy_position.as_deref() == Some("none") {
        object.insert(
            "overlay_position".to_string(),
            Value::String("bottom_left".to_string()),
        );
        changed = true;
    }

    if !object.contains_key("recording_overlay_has_saved_custom_position") {
        // The physical-pixel marker was set by the existing drag path and was
        // retained when an automatic preset was selected, so it is a safe
        // legacy existence signal without treating (0, 0) as a sentinel.
        let has_saved_custom = object
            .get("recording_overlay_use_manual_position")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || object
                .get("recording_overlay_manual_position_uses_physical_px")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        object.insert(
            "recording_overlay_has_saved_custom_position".to_string(),
            Value::Bool(has_saved_custom),
        );
        changed = true;
    }

    changed
}

fn migrate_chinese_script_settings(value: &mut Value) -> bool {
    let Some(object) = value.as_object_mut() else { return false; };
    let mut changed = false;
    if object.get("chinese_script").is_none_or(Value::is_null) {
        let script = object.get("selected_language").and_then(Value::as_str)
            .and_then(crate::chinese_script::legacy_script).unwrap_or_default();
        object.insert("chinese_script".into(), serde_json::to_value(script).unwrap());
        changed = true;
    }
    if object.get("selected_language").and_then(Value::as_str)
        .and_then(crate::chinese_script::legacy_script).is_some()
    {
        object.insert("selected_language".into(), Value::String("zh".into()));
        changed = true;
    }
    if let Some(configs) = object.get_mut("file_transcription_model_configs").and_then(Value::as_object_mut) {
        for config in configs.values_mut() {
            if let Some(snapshot) = config.get_mut("profile_snapshot").and_then(Value::as_object_mut) {
                let legacy_script = snapshot.get("language").and_then(Value::as_str)
                    .and_then(crate::chinese_script::legacy_script);
                if !snapshot.contains_key("chinese_script")
                    || (legacy_script.is_some() && snapshot.get("chinese_script").is_some_and(Value::is_null))
                {
                    snapshot.insert("chinese_script".into(), serde_json::to_value(legacy_script.unwrap_or_default()).unwrap());
                    changed = true;
                }
                if legacy_script.is_some() {
                    snapshot.insert("language".into(), Value::String("zh".into()));
                    changed = true;
                }
            }
        }
    }
    if let Some(profiles) = object.get_mut("transcription_profiles").and_then(Value::as_array_mut) {
        for profile in profiles {
            let Some(profile) = profile.as_object_mut() else { continue; };
            let legacy_script = profile.get("language").and_then(Value::as_str)
                .and_then(crate::chinese_script::legacy_script);
            if !profile.contains_key("chinese_script")
                || (legacy_script.is_some() && profile.get("chinese_script").is_some_and(Value::is_null))
            {
                // Existing profiles had independent script intent, not a global
                // inherited preference. New profiles may explicitly inherit.
                profile.insert("chinese_script".into(), serde_json::to_value(legacy_script.unwrap_or_default()).unwrap());
                changed = true;
            }
            if legacy_script.is_some() {
                profile.insert("language".into(), Value::String("zh".into()));
                changed = true;
            }
        }
    }
    changed
}

#[tauri::command]
#[specta::specta]
pub fn change_chinese_script_setting(
    app: AppHandle,
    script: Option<ChineseScript>,
    profile_id: Option<String>,
) -> Result<(), String> {
    let _guard = lock_settings_mutation("changing Chinese output script")?;
    let mut settings = get_settings(&app);
    if let Some(id) = profile_id.filter(|id| id != "default") {
        let profile = settings.transcription_profiles.iter_mut().find(|profile| profile.id == id)
            .ok_or_else(|| format!("Transcription profile '{}' not found", id))?;
        profile.chinese_script = script;
        if crate::chinese_script::legacy_script(&profile.language).is_some() {
            profile.language = "zh".into();
        }
    } else {
        settings.chinese_script = script.unwrap_or_default();
    }
    write_settings_checked(&app, settings)
}

fn deserialize_settings_value_with_repair(settings_value: &Value) -> (AppSettings, bool) {
    let default_settings = get_default_settings();
    let default_value = serde_json::to_value(&default_settings).unwrap();
    let mut normalized_value = settings_value.clone();
    let mut repaired = normalize_legacy_aliases(&mut normalized_value);
    repaired |= normalize_legacy_whisper_gpu_device(&mut normalized_value);
    repaired |= migrate_chinese_script_settings(&mut normalized_value);
    // Settings from before the field: the default would mark an old prompt as current.
    if let Some(object) = normalized_value.as_object_mut() {
        object.entry("astra_default_prompt_version").or_insert_with(|| 0.into());
    }
    let mut candidate = merge_json_with_defaults(&default_value, &normalized_value);
    repaired |= candidate != *settings_value;

    for _ in 0..64 {
        let serialized = candidate.to_string();
        let mut deserializer = serde_json::Deserializer::from_str(&serialized);
        match serde_path_to_error::deserialize::<_, AppSettings>(&mut deserializer) {
            Ok(settings) => return (settings, repaired),
            Err(error) => {
                let path = error.path().to_string();
                warn!("Repairing invalid settings value at '{}': {}", path, error);
                if path.is_empty()
                    || !repair_settings_value_at_path(&mut candidate, &default_value, &path)
                {
                    warn!("Falling back to default settings after unrecoverable parse error");
                    return (default_settings, true);
                }
                repaired = true;
            }
        }
    }

    warn!("Falling back to default settings after repeated repair attempts");
    (default_settings, true)
}

fn ensure_default_bindings(settings: &mut AppSettings) -> bool {
    let mut changed = false;
    for (key, value) in get_default_settings().bindings {
        if !settings.bindings.contains_key(&key) {
            debug!("Adding missing binding: {}", key);
            settings.bindings.insert(key, value);
            changed = true;
        }
    }

    changed
}

fn ensure_send_selected_text_bindings(settings: &mut AppSettings) -> bool {
    let mut changed = false;
    for preset in &settings.send_selected_text.presets {
        let binding_id = send_selected_text_binding_id(&preset.id);
        match settings.bindings.get_mut(&binding_id) {
            Some(binding) => {
                let expected_name = format!("Send Selected Text: {}", preset.name);
                if binding.name != expected_name {
                    binding.name = expected_name;
                    changed = true;
                }
            }
            None => {
                debug!("Adding missing Send Selected Text binding: {binding_id}");
                settings.bindings.insert(
                    binding_id,
                    build_send_selected_text_binding(&preset.id, &preset.name, String::new()),
                );
                changed = true;
            }
        }
    }
    changed
}

fn ensure_default_tts_synthesis_presets(settings: &mut AppSettings) -> bool {
    let mut changed = false;
    for preset in &mut settings.tts.synthesis_presets {
        let replacement = match (preset.id.as_str(), preset.name.as_str()) {
            ("builtin_tts_edge_aria", "Edge TTS — Aria") => {
                Some("Microsoft Read Aloud (unofficial) — Aria")
            }
            ("builtin_tts_edge_guy", "Edge TTS — Guy") => {
                Some("Microsoft Read Aloud (unofficial) — Guy")
            }
            _ => None,
        };
        if let Some(name) = replacement {
            preset.name = name.to_string();
            changed = true;
        }
    }

    let previous_seed_version = settings.tts.synthesis_presets_seed_version;
    if previous_seed_version >= DEFAULT_TTS_SYNTHESIS_PRESET_SEED_VERSION {
        return changed;
    }

    let existing_ids = settings
        .tts
        .synthesis_presets
        .iter()
        .map(|preset| preset.id.clone())
        .collect::<std::collections::HashSet<_>>();
    let existing_names = settings
        .tts
        .synthesis_presets
        .iter()
        .map(|preset| preset.name.trim().to_lowercase())
        .collect::<std::collections::HashSet<_>>();
    let mut ids = existing_ids;
    let mut names = existing_names;
    let mut added = 0usize;

    const VERSION_TWO_PRESET_IDS: [&str; 5] = [
        "builtin_tts_murf_falcon2",
        "builtin_tts_murf_gen2_natural",
        "builtin_tts_elevenlabs_multilingual_v2",
        "builtin_tts_elevenlabs_v3_expressive",
        "builtin_tts_cartesia_sonic_3_5",
    ];
    const VERSION_THREE_PRESET_IDS: [&str; 1] = ["builtin_tts_elevenlabs_flash_v2_5"];
    const VERSION_FOUR_PRESET_IDS: [&str; 1] = ["builtin_tts_deepgram_flux_kit"];
    for preset in default_tts_synthesis_presets().into_iter().filter(|preset| {
        previous_seed_version == 0
            || (previous_seed_version < 2
                && VERSION_TWO_PRESET_IDS.contains(&preset.id.as_str()))
            || (previous_seed_version < 3
                && VERSION_THREE_PRESET_IDS.contains(&preset.id.as_str()))
            || (previous_seed_version < 4
                && VERSION_FOUR_PRESET_IDS.contains(&preset.id.as_str()))
    }) {
        if settings.tts.synthesis_presets.len() >= 100 {
            break;
        }

        let name = preset.name.trim().to_lowercase();
        if !ids.insert(preset.id.clone()) || !names.insert(name) {
            continue;
        }

        settings.tts.synthesis_presets.push(preset);
        added += 1;
    }

    settings.tts.synthesis_presets_seed_version = DEFAULT_TTS_SYNTHESIS_PRESET_SEED_VERSION;
    debug!(
        "Seeded {} built-in TTS synthesis presets (version {})",
        added, DEFAULT_TTS_SYNTHESIS_PRESET_SEED_VERSION
    );
    true
}

fn ensure_preview_delete_last_word_binding(settings: &mut AppSettings) -> bool {
    let preview_delete_last_word_binding = build_preview_delete_last_word_binding(
        settings
            .soniox_live_preview_delete_last_word_hotkey
            .trim()
            .to_string(),
    );

    match settings.bindings.get(PREVIEW_DELETE_LAST_WORD_BINDING_ID) {
        Some(binding)
            if binding.current_binding == preview_delete_last_word_binding.current_binding
                && binding.name == preview_delete_last_word_binding.name
                && binding.description == preview_delete_last_word_binding.description
                && binding.default_binding == preview_delete_last_word_binding.default_binding =>
        {
            false
        }
        _ => {
            settings.bindings.insert(
                PREVIEW_DELETE_LAST_WORD_BINDING_ID.to_string(),
                preview_delete_last_word_binding,
            );
            true
        }
    }
}

fn migrate_legacy_settings_fields(settings: &mut AppSettings) -> bool {
    let mut changed = false;

    if settings.overlay_position == OverlayPosition::None {
        settings.overlay_position = default_overlay_position();
        changed = true;
    }

    if settings.recording_overlay_use_manual_position
        && !settings.recording_overlay_has_saved_custom_position
    {
        settings.recording_overlay_has_saved_custom_position = true;
        changed = true;
    }

    for model in LlmSttModel::ALL {
        changed |= update_unedited_llm_stt_prompt(settings, model);
    }

    if settings.astra_codex_process_mode.is_none() {
        settings.astra_codex_process_mode = Some(if settings.astra_codex_keep_alive {
            AstraCodexProcessMode::Always
        } else {
            AstraCodexProcessMode::OnPress
        });
        changed = true;
    }

    let idle_minutes =
        clamp_astra_codex_idle_timeout_minutes(settings.astra_codex_idle_timeout_minutes);
    if settings.astra_codex_idle_timeout_minutes != idle_minutes {
        settings.astra_codex_idle_timeout_minutes = idle_minutes;
        changed = true;
    }

    let gemini_idle_minutes = clamp_astra_codex_idle_timeout_minutes(
        settings.gemini_llm_antigravity_idle_timeout_minutes,
    );
    if settings.gemini_llm_antigravity_idle_timeout_minutes != gemini_idle_minutes {
        settings.gemini_llm_antigravity_idle_timeout_minutes = gemini_idle_minutes;
        changed = true;
    }

    if settings.voice_command_keep_window_open {
        debug!("Migrating voice_command_keep_window_open to voice_command_defaults.silent");
        settings.voice_command_defaults.silent = false;
        settings.voice_command_keep_window_open = false;
        changed = true;
    }

    changed
}

fn normalize_whisper_accelerator(settings: &mut AppSettings) -> bool {
    if settings.whisper_accelerator == WhisperAcceleratorSetting::Gpu
        && settings.whisper_gpu_device.is_none()
    {
        // The retired generic GPU choice is represented by Auto without an exact device.
        settings.whisper_accelerator = WhisperAcceleratorSetting::Auto;
        return true;
    }

    false
}

fn ensure_active_profile_exists(settings: &mut AppSettings) -> bool {
    if settings.active_profile_id != "default"
        && !settings
            .transcription_profiles
            .iter()
            .any(|p| p.id == settings.active_profile_id)
    {
        warn!(
            "Active profile '{}' not found, resetting to default",
            settings.active_profile_id
        );
        settings.active_profile_id = "default".to_string();
        return true;
    }

    false
}

/// Custom profile names use the same comparison for validation and legacy repair.
pub(crate) fn normalize_transcription_profile_name(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The built-in profile is not stored in `transcription_profiles`, so its name
/// is reserved explicitly to keep custom profiles distinguishable from it.
const RESERVED_DEFAULT_PROFILE_NAME: &str = "default";

pub(crate) fn validate_transcription_profile_name(
    settings: &AppSettings,
    name: &str,
    except_profile_id: Option<&str>,
) -> Result<(), String> {
    let normalized = normalize_transcription_profile_name(name);
    if normalized.is_empty() {
        return Err("profile_name_required".to_string());
    }
    if normalized == RESERVED_DEFAULT_PROFILE_NAME {
        return Err("profile_name_duplicate".to_string());
    }
    if settings.transcription_profiles.iter().any(|profile| {
        Some(profile.id.as_str()) != except_profile_id
            && normalize_transcription_profile_name(&profile.name) == normalized
    }) {
        return Err("profile_name_duplicate".to_string());
    }
    Ok(())
}

fn ensure_unique_transcription_profile_names(settings: &mut AppSettings) -> bool {
    // Reserve original names before generating suffixes: an existing "Work (2)"
    // keeps its name even when a preceding second "Work" needs a new name.
    let mut reserved: HashSet<String> = settings.transcription_profiles.iter()
        .map(|profile| normalize_transcription_profile_name(&profile.name))
        .collect();
    // The built-in profile already owns its name, so a legacy custom "Default"
    // is repaired like any other duplicate.
    let mut seen = HashSet::from([RESERVED_DEFAULT_PROFILE_NAME.to_string()]);
    let mut changed = false;
    for profile in &mut settings.transcription_profiles {
        if seen.insert(normalize_transcription_profile_name(&profile.name)) {
            continue;
        }
        let base = profile.name.trim();
        let mut suffix = 2u64;
        let name = loop {
            let candidate = format!("{base} ({suffix})");
            if reserved.insert(normalize_transcription_profile_name(&candidate)) {
                break candidate;
            }
            suffix += 1;
        };
        profile.name = name;
        profile.description = if profile.translate_to_english {
            format!("{} → English", profile.name)
        } else {
            profile.name.clone()
        };
        if let Some(binding) = settings.bindings.get_mut(&format!("transcribe_{}", profile.id)) {
            binding.name = profile.name.clone();
            binding.description = profile.description.clone();
        }
        changed = true;
    }
    changed
}

#[cfg(test)]
mod profile_name_tests {
    use super::*;

    fn profile(id: &str, name: &str, translate: bool) -> TranscriptionProfile {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "language": "auto", "translate_to_english": translate
        }))
        .unwrap()
    }

    /// Builds settings with one custom profile and one shortcut binding per name.
    fn settings_with(names: &[&str]) -> AppSettings {
        let mut settings = get_default_settings();
        settings.transcription_profiles.clear();
        for (index, name) in names.iter().enumerate() {
            let id = format!("p{index}");
            settings.transcription_profiles.push(profile(&id, name, false));
            settings.bindings.insert(
                format!("transcribe_{id}"),
                ShortcutBinding {
                    id: format!("transcribe_{id}"),
                    name: name.to_string(),
                    description: format!("keep {id}"),
                    default_binding: String::new(),
                    current_binding: format!("ctrl+{index}"),
                },
            );
        }
        settings
    }

    fn names(settings: &AppSettings) -> Vec<String> {
        settings.transcription_profiles.iter().map(|p| p.name.clone()).collect()
    }

    #[test]
    fn validation_rejects_empty_and_duplicate_names_ignoring_case_and_edges() {
        let settings = settings_with(&["Работа", "Home"]);
        for empty in ["", "   ", "\t\n"] {
            assert_eq!(
                validate_transcription_profile_name(&settings, empty, None),
                Err("profile_name_required".to_string())
            );
        }
        for taken in ["Работа", "работа", "  РАБОТА  ", "home"] {
            assert_eq!(
                validate_transcription_profile_name(&settings, taken, None),
                Err("profile_name_duplicate".to_string()),
                "{taken:?} must be rejected"
            );
        }
        assert!(validate_transcription_profile_name(&settings, "Работа (2)", None).is_ok());
    }

    #[test]
    fn validation_allows_a_profile_to_keep_or_recase_its_own_name() {
        let settings = settings_with(&["Работа", "Home"]);
        assert!(validate_transcription_profile_name(&settings, "Работа", Some("p0")).is_ok());
        assert!(validate_transcription_profile_name(&settings, "РАБОТА ", Some("p0")).is_ok());
        // Taking another profile's name is still a duplicate when renaming.
        assert_eq!(
            validate_transcription_profile_name(&settings, "home", Some("p0")),
            Err("profile_name_duplicate".to_string())
        );
    }

    #[test]
    fn migration_leaves_unique_names_and_bindings_untouched() {
        let mut settings = settings_with(&["Работа", "Home", "Other"]);
        let before = serde_json::to_value(&settings.bindings).unwrap();
        assert!(!ensure_unique_transcription_profile_names(&mut settings));
        assert_eq!(names(&settings), ["Работа", "Home", "Other"]);
        assert_eq!(serde_json::to_value(&settings.bindings).unwrap(), before);
    }

    #[test]
    fn migration_renames_duplicates_without_touching_names_already_taken() {
        // An existing "Работа (2)" keeps its name; later duplicates skip it.
        let mut settings = settings_with(&["Работа", "работа", "Работа (2)", " Работа ", "Other"]);
        assert!(ensure_unique_transcription_profile_names(&mut settings));
        assert_eq!(
            names(&settings),
            ["Работа", "работа (3)", "Работа (2)", "Работа (4)", "Other"]
        );

        let unique: HashSet<_> = settings
            .transcription_profiles
            .iter()
            .map(|p| normalize_transcription_profile_name(&p.name))
            .collect();
        assert_eq!(unique.len(), settings.transcription_profiles.len());
    }

    #[test]
    fn migration_keeps_first_profile_hotkeys_and_syncs_renamed_binding_text() {
        let mut settings = settings_with(&["Работа", "Работа"]);
        settings.transcription_profiles[1].translate_to_english = true;
        assert!(ensure_unique_transcription_profile_names(&mut settings));

        let renamed = &settings.transcription_profiles[1];
        assert_eq!(renamed.name, "Работа (2)");
        assert_eq!(renamed.description, "Работа (2) → English");
        let binding = &settings.bindings["transcribe_p1"];
        assert_eq!(binding.name, "Работа (2)");
        assert_eq!(binding.description, "Работа (2) → English");
        // The assigned shortcut must survive the rename.
        assert_eq!(binding.current_binding, "ctrl+1");

        let first = &settings.bindings["transcribe_p0"];
        assert_eq!(first.name, "Работа");
        assert_eq!(first.description, "keep p0");
        assert_eq!(first.current_binding, "ctrl+0");
    }

    #[test]
    fn migration_is_idempotent() {
        let mut settings = settings_with(&["A", "a", "A", "A (2)"]);
        assert!(ensure_unique_transcription_profile_names(&mut settings));
        let after_first = names(&settings);
        assert!(!ensure_unique_transcription_profile_names(&mut settings));
        assert_eq!(names(&settings), after_first);
    }

    #[test]
    fn built_in_default_name_is_reserved_for_new_names_and_legacy_profiles() {
        let settings = settings_with(&["Home"]);
        for taken in ["Default", "default", "  DEFAULT "] {
            assert_eq!(
                validate_transcription_profile_name(&settings, taken, None),
                Err("profile_name_duplicate".to_string()),
                "{taken:?} must be rejected"
            );
        }
        assert!(validate_transcription_profile_name(&settings, "Default (2)", None).is_ok());

        // A legacy custom "Default" is renamed, keeping its hotkey.
        let mut legacy = settings_with(&["Default", "Home"]);
        assert!(ensure_unique_transcription_profile_names(&mut legacy));
        assert_eq!(names(&legacy), ["Default (2)", "Home"]);
        assert_eq!(legacy.bindings["transcribe_p0"].current_binding, "ctrl+0");
        assert!(!ensure_unique_transcription_profile_names(&mut legacy));
    }
}

fn repair_soniox_context_portion(
    label: &str,
    general_json: &mut String,
    text: &mut String,
    terms: &mut Vec<String>,
    default_general_json: &str,
    default_text: &str,
    default_terms: &[String],
) -> bool {
    if let Err(err) = build_soniox_context_from_parts(general_json, text, terms) {
        warn!(
            "Resetting invalid {} Soniox context to defaults: {}",
            label, err
        );
        *general_json = default_general_json.to_string();
        *text = default_text.to_string();
        *terms = default_terms.to_vec();
        return true;
    }

    false
}

fn ensure_valid_soniox_contexts(settings: &mut AppSettings) -> bool {
    let default_settings = get_default_settings();
    let mut changed = repair_soniox_context_portion(
        "global",
        &mut settings.soniox_context_general_json,
        &mut settings.soniox_context_text,
        &mut settings.soniox_context_terms,
        &default_settings.soniox_context_general_json,
        &default_settings.soniox_context_text,
        &default_settings.soniox_context_terms,
    );

    for profile in &mut settings.transcription_profiles {
        changed |= repair_soniox_context_portion(
            &format!("profile '{}'", profile.id),
            &mut profile.soniox_context_general_json,
            &mut profile.soniox_context_text,
            &mut profile.soniox_context_terms,
            "",
            "",
            &[],
        );
    }

    changed
}

fn ensure_soniox_v5_model_defaults(settings: &mut AppSettings) -> bool {
    let current_model = settings.soniox_model.trim().to_string();
    match current_model.as_str() {
        "stt-rt-v4" => {
            settings.soniox_model = "stt-rt-v5".to_string();
            true
        }
        "stt-async-v4" => {
            settings.soniox_model = "stt-async-v5".to_string();
            true
        }
        _ => false,
    }
}

/// True when experimental Notes are switched on and this build may offer them.
pub fn notes_enabled(settings: &AppSettings) -> bool {
    settings.beta_notes_enabled && crate::distribution::allows_experimental_notes()
}

fn repair_runtime_settings(settings: &mut AppSettings) -> bool {
    let mut changed = false;

    // The preview gallery passes this value back to the strict preview command.
    if crate::native_overlay::parse_color(&settings.low_memory_overlay_color).is_err() {
        settings.low_memory_overlay_color.clear();
        changed = true;
    }

    // Leave room for startup in the shared shortcut's two-second audio buffer.
    let threshold = settings.shortcut_hold_threshold_ms.clamp(50, 1000);
    if settings.shortcut_hold_threshold_ms != threshold {
        settings.shortcut_hold_threshold_ms = threshold;
        changed = true;
    }

    if settings.beta_notes_enabled && !crate::distribution::allows_experimental_notes() {
        settings.beta_notes_enabled = false;
        changed = true;
    }

    let tray_icon_blink_frequency_hz =
        normalize_tray_icon_blink_frequency_hz(settings.tray_icon_blink_frequency_hz);
    if settings.tray_icon_blink_frequency_hz != tray_icon_blink_frequency_hz {
        settings.tray_icon_blink_frequency_hz = tray_icon_blink_frequency_hz;
        changed = true;
    }

    let silence_auto_stop_seconds =
        normalize_recording_silence_auto_stop_seconds(settings.recording_silence_auto_stop_seconds);
    if settings.recording_silence_auto_stop_seconds != silence_auto_stop_seconds {
        settings.recording_silence_auto_stop_seconds = silence_auto_stop_seconds;
        changed = true;
    }

    if !settings.automatic_app_profiles_enabled && settings.recording_overlay_show_app {
        settings.recording_overlay_show_app = false;
        changed = true;
    }

    changed |= ensure_default_bindings(settings);
    changed |= ensure_send_selected_text_bindings(settings);
    changed |= ensure_default_tts_synthesis_presets(settings);
    changed |= ensure_preview_delete_last_word_binding(settings);
    changed |= migrate_legacy_settings_fields(settings);
    changed |= normalize_whisper_accelerator(settings);
    changed |= catalog::sanitize(settings);
    changed |= ensure_post_process_defaults(settings);
    changed |= normalize_post_process_benchmark_log(settings);
    changed |= ensure_remote_stt_defaults(settings);
    changed |= ensure_valid_astra_reasoning_effort(settings);
    changed |= ensure_active_profile_exists(settings);
    changed |= ensure_unique_transcription_profile_names(settings);
    changed |= ensure_valid_soniox_contexts(settings);
    changed |= ensure_soniox_v5_model_defaults(settings);
    changed
}

fn migrate_legacy_recording_overlay_coordinates(
    app: &AppHandle,
    settings: &mut AppSettings,
) -> bool {
    if !settings.recording_overlay_use_manual_position
        || settings.recording_overlay_manual_position_uses_physical_px
    {
        return false;
    }

    let Ok(monitors) = app.available_monitors() else {
        return false;
    };
    let x = settings.recording_overlay_custom_x_px as f64;
    let y = settings.recording_overlay_custom_y_px as f64;
    let mut nearest_scale: Option<(f64, f64)> = None;

    for monitor in monitors {
        let scale = monitor.scale_factor();
        let left = monitor.position().x as f64 / scale;
        let top = monitor.position().y as f64 / scale;
        let right = left + monitor.size().width as f64 / scale;
        let bottom = top + monitor.size().height as f64 / scale;

        if x >= left && x < right && y >= top && y < bottom {
            nearest_scale = Some((0.0, scale));
            break;
        }

        let dx = if x < left {
            left - x
        } else if x > right {
            x - right
        } else {
            0.0
        };
        let dy = if y < top {
            top - y
        } else if y > bottom {
            y - bottom
        } else {
            0.0
        };
        let distance = (dx * dx) + (dy * dy);
        if nearest_scale
            .as_ref()
            .map(|(best_distance, _)| distance < *best_distance)
            .unwrap_or(true)
        {
            nearest_scale = Some((distance, scale));
        }
    }

    let Some((_, scale)) = nearest_scale else {
        return false;
    };

    settings.recording_overlay_custom_x_px = (x * scale).round() as i32;
    settings.recording_overlay_custom_y_px = (y * scale).round() as i32;
    settings.recording_overlay_custom_x_px = settings
        .recording_overlay_custom_x_px
        .clamp(-100000, 100000);
    settings.recording_overlay_custom_y_px = settings
        .recording_overlay_custom_y_px
        .clamp(-100000, 100000);
    settings.recording_overlay_manual_position_uses_physical_px = true;
    true
}

impl AppSettings {
    pub fn microphone_input_boost_db_for_device(&self, device_name: Option<&str>) -> f32 {
        let key = microphone_input_boost_device_key(device_name);

        self.microphone_input_boost_db_by_device
            .get(&key)
            .copied()
            .unwrap_or(self.microphone_input_boost_db)
    }

    pub fn active_post_process_provider(&self) -> Option<&PostProcessProvider> {
        self.post_process_provider(&self.post_process_provider_id)
    }

    /// Get the active LLM provider for Voice Commands.
    /// If voice_command_provider_id is set, uses that; otherwise falls back to post-processing provider.
    pub fn active_voice_command_provider(&self) -> Option<&PostProcessProvider> {
        if let Some(ref provider_id) = self.voice_command_provider_id {
            if catalog::reserved(provider_id) {
                return None;
            }
            self.post_process_provider(provider_id)
        } else {
            // Fallback to post-processing provider for backwards compatibility
            self.active_post_process_provider()
        }
    }

    /// Resolve the Voice Command model while preserving a separate per-provider override.
    pub fn voice_command_model(&self, provider_id: &str) -> String {
        if self.voice_command_provider_id.as_deref() != Some(provider_id) {
            return self
                .post_process_models
                .get(provider_id)
                .cloned()
                .unwrap_or_default();
        }

        self.voice_command_models
            .get(provider_id)
            .filter(|model| !model.trim().is_empty())
            .cloned()
            .or_else(|| self.post_process_models.get(provider_id).cloned())
            .unwrap_or_default()
    }

    /// Get a transcription profile by its ID.
    pub fn transcription_profile(&self, profile_id: &str) -> Option<&TranscriptionProfile> {
        self.transcription_profiles
            .iter()
            .find(|p| p.id == profile_id)
    }

    /// Get a transcription profile by its binding ID (e.g., "transcribe_profile_abc123").
    /// Returns None if binding_id doesn't match the expected pattern.
    pub fn transcription_profile_by_binding(
        &self,
        binding_id: &str,
    ) -> Option<&TranscriptionProfile> {
        if let Some(profile_id) = binding_id.strip_prefix("transcribe_") {
            self.transcription_profile(profile_id)
        } else {
            None
        }
    }

    pub fn post_process_provider(&self, provider_id: &str) -> Option<&PostProcessProvider> {
        if catalog::reserved(provider_id) {
            return catalog::kind(provider_id).map(catalog::descriptor);
        }
        self.post_process_providers
            .iter()
            .find(|provider| provider.id == provider_id)
    }

    pub fn post_process_provider_mut(
        &mut self,
        provider_id: &str,
    ) -> Option<&mut PostProcessProvider> {
        if catalog::reserved(provider_id) {
            return None;
        }
        self.post_process_providers
            .iter_mut()
            .find(|provider| provider.id == provider_id)
    }

    /// Get the active AI Replace LLM provider.
    /// Falls back to post-processing provider if none is set.
    pub fn active_ai_replace_provider(&self) -> Option<&PostProcessProvider> {
        if let Some(ref provider_id) = self.ai_replace_provider_id {
            if catalog::reserved(provider_id) {
                return None;
            }
            self.post_process_provider(provider_id)
        } else {
            self.active_post_process_provider()
        }
    }

    /// Get AI Replace API key for a provider.
    /// Uses post-processing API key only when AI Replace provider is set to
    /// "same as post-processing" (ai_replace_provider_id = None).
    pub fn ai_replace_api_key(&self, provider_id: &str) -> String {
        if catalog::reserved(provider_id) {
            return String::new();
        }
        if self.ai_replace_provider_id.as_deref() != Some(provider_id) {
            return crate::secure_keys::get_post_process_api_key(provider_id);
        }
        crate::secure_keys::get_ai_replace_api_key(provider_id)
    }

    /// Get AI Replace model for a provider.
    /// Falls back to post-processing model if not set.
    pub fn ai_replace_model(&self, provider_id: &str) -> String {
        // If AI Replace is configured to use the same provider as post-processing,
        // use the post-processing model (ignore any AI Replace overrides).
        if self.ai_replace_provider_id.as_deref() != Some(provider_id) {
            return self
                .post_process_models
                .get(provider_id)
                .cloned()
                .unwrap_or_default();
        }

        self.ai_replace_models
            .get(provider_id)
            .filter(|m| !m.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                self.post_process_models
                    .get(provider_id)
                    .cloned()
                    .unwrap_or_default()
            })
    }

    /// Get the fully resolved LLM configuration for a specific feature.
    /// This is the primary entry point for getting LLM settings with proper fallback chains.
    /// API keys are fetched from the key storage.
    pub fn llm_config_for(&self, feature: LlmFeature) -> Option<LlmConfig> {
        self.resolve_llm_config(feature, |provider| self.api_llm_config(feature, provider))
    }

    pub(crate) fn resolve_llm_config(
        &self,
        feature: LlmFeature,
        resolve_api: impl FnOnce(&PostProcessProvider) -> Option<LlmConfig>,
    ) -> Option<LlmConfig> {
        let provider = match feature {
            LlmFeature::PostProcessing => self.active_post_process_provider(),
            LlmFeature::AiReplace => self.active_ai_replace_provider(),
            LlmFeature::VoiceCommand => self.active_voice_command_provider(),
        }?;
        if catalog::reserved(&provider.id) {
            return Some(LlmConfig {
                provider_id: provider.id.clone(),
                api_key: String::new(),
                model: self.post_process_models.get(&provider.id).cloned().unwrap_or_default(),
                base_url: String::new(),
            });
        }

        resolve_api(provider)
    }

    pub(crate) fn api_llm_config(&self, feature: LlmFeature, provider: &PostProcessProvider) -> Option<LlmConfig> {
        match feature {
            LlmFeature::PostProcessing => {
                let api_key = crate::secure_keys::get_post_process_api_key(&provider.id);
                let model = self
                    .post_process_models
                    .get(&provider.id)
                    .cloned()
                    .unwrap_or_default();

                Some(LlmConfig {
                    provider_id: provider.id.clone(),
                    api_key,
                    model,
                    base_url: provider.base_url.clone(),
                })
            }
            LlmFeature::AiReplace => {
                let api_key = self.ai_replace_api_key(&provider.id);
                let model = self.ai_replace_model(&provider.id);

                Some(LlmConfig {
                    provider_id: provider.id.clone(),
                    api_key,
                    model,
                    base_url: provider.base_url.clone(),
                })
            }
            LlmFeature::VoiceCommand => {
                // Use post-processing key only when voice command provider is set to
                // "same as post-processing" (voice_command_provider_id = None).
                let api_key = if self.voice_command_provider_id.as_deref()
                    != Some(provider.id.as_str())
                {
                    crate::secure_keys::get_post_process_api_key(&provider.id)
                } else {
                    crate::secure_keys::get_voice_command_api_key(&provider.id).unwrap_or_default()
                };

                let model = self.voice_command_model(&provider.id);

                Some(LlmConfig {
                    provider_id: provider.id.clone(),
                    api_key,
                    model,
                    base_url: provider.base_url.clone(),
                })
            }
        }
    }
}

/// Move legacy credentials before any settings repair can copy them to a backup.
pub fn move_api_keys_out_of_settings(app: &AppHandle) {
    let _guard = match lock_settings_mutation("moving API keys") {
        Ok(guard) => guard,
        Err(error) => {
            warn!("{error}");
            return;
        }
    };
    let mut settings = read_settings(app, true);
    let (migrated, post_process, ai_replace, voice_command) =
        crate::secure_keys::migrate_keys_from_settings(
            &settings.post_process_api_keys,
            &settings.ai_replace_api_keys,
            &settings.voice_command_api_keys,
        );
    if !migrated {
        return;
    }
    // Only keys that are safely stored are cleared; the rest is tried again.
    for (ids, keys) in [
        (post_process, &mut settings.post_process_api_keys),
        (ai_replace, &mut settings.ai_replace_api_keys),
        (voice_command, &mut settings.voice_command_api_keys),
    ] {
        for id in ids {
            keys.insert(id, String::new());
        }
    }
    if let Err(error) = write_settings_checked(app, settings) {
        warn!("Failed to clear moved API keys from the settings: {error}");
    }
}

// Also serialize writes from callers that do not take SETTINGS_MUTATION_LOCK.
// In particular, a repair must not restore a just-replaced credential reference.
static STORE_WRITE: Mutex<()> = Mutex::new(());

fn store_value(settings: &AppSettings, previous: Option<&Value>) -> Value {
    let value = serde_json::to_value(settings).unwrap();
    #[cfg(target_os = "windows")]
    if let Some(previous) = previous {
        let mut value = value;
        crate::secure_keys::connector::preserve(previous, &mut value);
        return value;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = previous;
    value
}

pub fn load_or_create_app_settings(app: &AppHandle) -> AppSettings {
    let settings_store_was_corrupted = settings_store_file_is_corrupted(app);

    // Initialize store
    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");

    let settings = if let Some(settings_value) = store.get("settings") {
        let (mut settings, mut updated) = deserialize_settings_value_with_repair(&settings_value);
        debug!("Found existing settings: {:?}", settings);

        updated |= repair_runtime_settings(&mut settings);
        updated |= migrate_legacy_recording_overlay_coordinates(app, &mut settings);

        if updated {
            debug!("Settings updated while loading");
            backup_settings_store_before_repair(app, "load-repair");
            let _write = STORE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
            store.set("settings", store_value(&settings, store.get("settings").as_ref()));
            if let Err(e) = save_store_privately(app, &store) {
                warn!("Failed to flush repaired settings to disk: {}", e);
            }
        } else {
            save_last_good_copy(app, &store);
        }

        settings
    } else {
        let mut default_settings = get_default_settings();
        repair_runtime_settings(&mut default_settings);
        store.set("settings", serde_json::to_value(&default_settings).unwrap());
        if let Err(e) = save_store_privately(app, &store) {
            warn!("Failed to flush default settings to disk: {}", e);
        } else if settings_store_was_corrupted {
            SETTINGS_STORE_RESET_NOTICE_PENDING.store(true, Ordering::SeqCst);
            warn!("Replaced malformed settings store with default settings");
        }
        default_settings
    };

    settings
}

pub fn get_settings(app: &AppHandle) -> AppSettings {
    read_settings(app, false)
}

fn read_settings(app: &AppHandle, migrate_connector: bool) -> AppSettings {
    #[cfg(not(target_os = "windows"))]
    let _ = migrate_connector;
    let settings_store_was_corrupted = settings_store_file_is_corrupted(app);

    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");

    let settings = if let Some(settings_value) = store.get("settings") {
        let (mut settings, mut repaired) = deserialize_settings_value_with_repair(&settings_value);
        #[cfg(target_os = "windows")]
        if migrate_connector
            && crate::managers::connector::has_connector_password(&settings)
            && matches!(crate::secure_keys::connector::account(&settings_value), Ok(None))
        {
            let _write = STORE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
            // Keep the original document intact for the subsequent repair backup,
            // except for the credentials that were moved.
            if let Err(error) = crate::secure_keys::connector::save(
                &settings_value, &settings, settings_value.clone(),
                |value| persist_store_value(app, &store, Some(&settings_value), value),
            ) {
                warn!("Could not migrate the browser connector password: {error}");
            }
        }
        repaired |= repair_runtime_settings(&mut settings);
        repaired |= migrate_legacy_recording_overlay_coordinates(app, &mut settings);
        if repaired {
            backup_settings_store_before_repair(app, "get-repair");
            let _write = STORE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
            store.set("settings", store_value(&settings, store.get("settings").as_ref()));
            if let Err(e) = save_store_privately(app, &store) {
                warn!("Failed to flush repaired settings to disk: {}", e);
            }
        }
        #[cfg(target_os = "windows")]
        if let Err(error) = crate::secure_keys::connector::restore(&settings_value, &mut settings) {
            warn!("Cannot load browser connector credentials: {error}");
        }
        settings
    } else {
        let mut default_settings = get_default_settings();
        repair_runtime_settings(&mut default_settings);
        store.set("settings", serde_json::to_value(&default_settings).unwrap());
        if let Err(e) = save_store_privately(app, &store) {
            warn!("Failed to flush default settings to disk: {}", e);
        } else if settings_store_was_corrupted {
            SETTINGS_STORE_RESET_NOTICE_PENDING.store(true, Ordering::SeqCst);
            warn!("Replaced malformed settings store with default settings");
        }
        default_settings
    };

    settings
}

pub fn write_settings_checked(app: &AppHandle, settings: AppSettings) -> Result<(), String> {
    persist_settings(app, settings, false)
}

pub(crate) fn write_connector_settings(app: &AppHandle, settings: AppSettings) -> Result<(), String> {
    if settings.connector_password.is_empty() {
        return Err("The browser connector password is unavailable".into());
    }
    persist_settings(app, settings, true)
}

fn persist_store_value(
    app: &AppHandle,
    store: &tauri_plugin_store::Store<tauri::Wry>,
    previous: Option<&Value>,
    value: Value,
) -> Result<(), String> {
    store.set("settings", value);
    if let Err(error) = save_store_privately(app, store) {
        if let Some(previous) = previous {
            store.set("settings", previous.clone());
        } else {
            store.delete("settings");
        }
        return Err(format!("Failed to save settings to disk: {error}"));
    }
    Ok(())
}

fn persist_settings(
    app: &AppHandle,
    mut settings: AppSettings,
    update_password: bool,
) -> Result<(), String> {
    let store = app
        .store(crate::portable::store_path(SETTINGS_STORE_PATH))
        .expect("Failed to initialize store");
    let write = STORE_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let previous_settings = store.get("settings");
    crate::llm_dispatch::validate_fallback_changes(&settings, previous_settings.as_ref())?;

    if repair_runtime_settings(&mut settings) {
        debug!("Settings repaired before persisting");
    }

    let persist = |value| persist_store_value(app, &store, previous_settings.as_ref(), value);
    if update_password {
        let value = serde_json::to_value(&settings).unwrap();
        #[cfg(target_os = "windows")]
        crate::secure_keys::connector::save(
            previous_settings.as_ref().unwrap_or(&Value::Null), &settings, value, persist,
        )?;
        #[cfg(not(target_os = "windows"))]
        persist(value)?;
    } else {
        persist(store_value(&settings, previous_settings.as_ref()))?;
    }
    drop(write);
    crate::managers::subscription_cli::configure(&settings);
    crate::managers::astra_stt::configure_codex_process(
        &settings,
        crate::managers::subscription_cli::pool::Trigger::SettingsChange,
    );
    Ok(())
}

pub fn write_settings(app: &AppHandle, settings: AppSettings) {
    if let Err(error) = write_settings_checked(app, settings) {
        warn!("{error}");
    }
}

pub fn get_bindings(app: &AppHandle) -> HashMap<String, ShortcutBinding> {
    let settings = get_settings(app);

    settings.bindings
}

pub fn get_stored_binding(app: &AppHandle, id: &str) -> Result<ShortcutBinding, String> {
    let bindings = get_bindings(app);

    bindings
        .get(id)
        .cloned()
        .ok_or_else(|| format!("Binding with id '{}' not found", id))
}

pub fn get_history_limit(app: &AppHandle) -> usize {
    let settings = get_settings(app);
    settings.history_limit.min(MAX_HISTORY_LIMIT)
}

pub fn get_recording_retention_period(app: &AppHandle) -> RecordingRetentionPeriod {
    let settings = get_settings(app);
    settings.recording_retention_period
}

pub fn count_dictation_words(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

pub fn count_dictation_characters(text: &str) -> u64 {
    text.chars().count() as u64
}

pub fn clamp_dictation_stats_count(value: u64) -> u64 {
    value.min(MAX_DICTATION_STATS_COUNT)
}

pub fn add_dictation_stats_count(current: u64, delta: u64) -> u64 {
    clamp_dictation_stats_count(current.saturating_add(delta))
}

pub fn record_dictation_stats_for_text(app: &AppHandle, text: &str) {
    if text.trim().is_empty() {
        return;
    }

    if app
        .state::<DictationStatsEditState>()
        .0
        .load(Ordering::SeqCst)
    {
        return;
    }

    let mut settings = get_settings(app);
    if !settings.dictation_stats_enabled {
        return;
    }

    let words = count_dictation_words(text);
    let characters = count_dictation_characters(text);

    settings.dictation_word_count = add_dictation_stats_count(settings.dictation_word_count, words);
    settings.dictation_character_count =
        add_dictation_stats_count(settings.dictation_character_count, characters);

    write_settings(app, settings);
    let _ = app.emit("dictation-stats-updated", ());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llm_stt_prompt_variables_render_their_values() {
        let words = ["AivoRelay".to_string(), " ".to_string(), "Tauri ".to_string()];
        assert_eq!(
            render_llm_stt_prompt(
                "Go. ${language} ${custom_words} ${current_app}",
                Some("ru"),
                &words,
                " Notepad ",
                &[],
            ),
            "Go. Language: Russian. Vocabulary: AivoRelay, Tauri. Current application: Notepad."
        );
        for (code, name) in [
            ("zh-Hans", "Chinese (Simplified)"),
            ("zh-TW", "Chinese (Traditional)"),
            ("zh", "Chinese"),
            ("pt-BR", "Portuguese"),
        ] {
            assert_eq!(
                render_llm_stt_prompt("${language}", Some(code), &[], "", &[]),
                format!("Language: {name}.")
            );
        }
        assert_eq!(
            render_llm_stt_prompt("Plain", Some("ru"), &words, "Notepad", &[]),
            "Plain"
        );
    }

    #[test]
    fn llm_stt_prompt_values_are_not_templates() {
        let words = ["Tauri".to_string()];
        assert_eq!(
            render_llm_stt_prompt(
                "${current_app} ${custom_words} ${other} $",
                None,
                &words,
                "a ${custom_words}",
                &[],
            ),
            "Current application: a ${custom_words}. Vocabulary: Tauri. ${other} $"
        );
        // An empty variable leaves no double space.
        assert_eq!(
            render_llm_stt_prompt("Go. ${language} ${custom_words} End.", None, &words, "", &[]),
            "Go. Vocabulary: Tauri. End."
        );
    }

    fn custom_var(id: &str, name: &str, value: &str, enabled: bool) -> CustomPromptVariable {
        CustomPromptVariable {
            id: id.to_string(),
            name: name.to_string(),
            value: value.to_string(),
            enabled,
        }
    }

    #[test]
    fn custom_prompt_variable_validation_rejects_invalid_reserved_and_duplicate_names() {
        let valid = validate_custom_prompt_variables(&[
            custom_var("v1", " about_me ", "Engineer", true),
            custom_var("v2", "_style_rules2", "Concise\nActive voice", false),
        ])
        .unwrap();
        assert_eq!(valid[0].name, "about_me");
        assert_eq!(valid[1].name, "_style_rules2");

        // Invalid names
        for bad in ["", "   ", "1invalid", "has-dash", "has space", "dot.name", "привет"] {
            assert!(
                validate_custom_prompt_variable_name(bad, &[], None).is_err(),
                "expected error for invalid name {bad:?}"
            );
        }

        // Reserved built-in names (including different casing)
        for reserved in RESERVED_PROMPT_VARIABLE_NAMES {
            assert!(
                validate_custom_prompt_variable_name(reserved, &[], None).is_err(),
                "expected error for reserved name {reserved:?}"
            );
            assert!(
                validate_custom_prompt_variable_name(&reserved.to_ascii_uppercase(), &[], None)
                    .is_err(),
                "expected error for uppercase reserved name {reserved:?}"
            );
        }

        // Case-insensitive duplicate rejection, while editing the same id is allowed
        let existing = vec![custom_var("v1", "About_Me", "Bio", true)];
        assert!(validate_custom_prompt_variable_name("about_me", &existing, None).is_err());
        assert!(validate_custom_prompt_variable_name("ABOUT_ME", &existing, Some("v2")).is_err());
        assert_eq!(
            validate_custom_prompt_variable_name("about_me", &existing, Some("v1")).unwrap(),
            "about_me"
        );

        // Duplicate id rejection
        assert!(validate_custom_prompt_variables(&[
            custom_var("dup", "var_a", "1", true),
            custom_var("dup", "var_b", "2", true),
        ])
        .is_err());
    }

    #[test]
    fn expand_template_vars_once_supports_custom_vars_without_recursion_or_shadowing() {
        let custom = vec![
            custom_var("v1", "about_me", "Имя: Анна\nRef: ${output} ${style_rules}", true),
            custom_var("v2", "style_rules", "Коротко и ясно — 中文", true),
            custom_var("v3", "disabled_ctx", "SHOULD NOT APPEAR", false),
            // Hand-edited reserved collision must never shadow built-in variables.
            custom_var("v4", "output", "HIJACKED", true),
            custom_var("v5", "LANGUAGE", "HIJACKED_LANG", true),
        ];

        let rendered = expand_template_vars_once(
            "${output}|${about_me}|${STYLE_RULES}|[${disabled_ctx}]|${language}|${LANGUAGE}|${unknown}|${unfinished",
            &[("output", "Transcript with ${style_rules}"), ("language", "ru")],
            &custom,
        );

        assert_eq!(
            rendered,
            "Transcript with ${style_rules}|Имя: Анна\nRef: ${output} ${style_rules}|Коротко и ясно — 中文|[]|ru|${LANGUAGE}|${unknown}|${unfinished"
        );

        // An unknown placeholder stays literal as a whole, including text nested in it.
        assert_eq!(
            expand_template_vars_once("${bad ${output}} ${output}", &[("output", "X")], &custom),
            "${bad ${output}} X"
        );
    }

    #[test]
    fn llm_stt_prompt_expands_custom_variables_single_pass_with_builtin_precedence() {
        let words = ["AivoRelay".to_string()];
        let custom = vec![
            custom_var(
                "v1",
                "about_me",
                "Line 1: Привет 世界\nLine 2: ${language} ${custom_words} ${other_var}",
                true,
            ),
            custom_var("v2", "other_var", "NEVER_NESTED", true),
            custom_var("v3", "disabled_var", "HIDDEN", false),
            // Hand-edited reserved names must never override built-ins.
            custom_var("v4", "language", "HIJACKED_LANG", true),
            custom_var("v5", "custom_words", "HIJACKED_WORDS", true),
        ];

        assert_eq!(
            render_llm_stt_prompt(
                "Go. ${language} ${custom_words} ${about_me} ${disabled_var} ${unknown}",
                Some("ru"),
                &words,
                "Editor ${other_var}",
                &custom,
            ),
            "Go. Language: Russian. Vocabulary: AivoRelay. Line 1: Привет 世界\nLine 2: ${language} ${custom_words} ${other_var} ${unknown}"
        );

        // Built-in value containing a custom variable placeholder must not expand it.
        assert_eq!(
            render_llm_stt_prompt(
                "${current_app} | Prefix${disabled_var}Suffix | ${other_var}",
                None,
                &[],
                "App ${other_var}",
                &custom,
            ),
            "Current application: App ${other_var}. | PrefixSuffix | NEVER_NESTED"
        );

        // End-to-end via resolve_llm_stt_prompt with AppSettings.
        let mut settings = get_default_settings();
        settings.astra_prompts[0].prompt = "Ctx: ${about_me} | ${disabled_var} | ${unknown}".to_string();
        settings.custom_prompt_variables = vec![
            custom_var("v1", "about_me", "Dev team: ${unknown}", true),
            custom_var("v2", "disabled_var", "OFF", false),
        ];
        assert_eq!(
            resolve_llm_stt_prompt(&settings, None, None, ""),
            "Ctx: Dev team: ${unknown} | | ${unknown}"
        );
    }

    #[test]
    fn unedited_built_in_llm_stt_prompt_is_updated_silently() {
        use crate::managers::astra_stt::{ASTRA_PROMPT, ASTRA_PROMPT_VERSION, RETIRED_ASTRA_PROMPTS};
        assert_eq!(pending_llm_stt_prompt_update(&get_default_settings(), LlmSttModel::Astra), None);
        assert!(!RETIRED_ASTRA_PROMPTS.contains(&ASTRA_PROMPT));

        for old in RETIRED_ASTRA_PROMPTS.into_iter().chain([ASTRA_PROMPT, " "]) {
            let mut stored = serde_json::to_value(get_default_settings()).unwrap();
            stored.as_object_mut().unwrap().remove("astra_default_prompt_version");
            stored["astra_prompts"][0]["prompt"] = format!("{old}\n").into();
            let (mut settings, _) = deserialize_settings_value_with_repair(&stored);
            assert_eq!(settings.astra_default_prompt_version, 0);
            assert!(migrate_legacy_settings_fields(&mut settings));
            assert_eq!(settings.astra_prompts[0].prompt, ASTRA_PROMPT);
            assert_eq!(settings.astra_default_prompt_version, ASTRA_PROMPT_VERSION);
            assert_eq!(pending_llm_stt_prompt_update(&settings, LlmSttModel::Astra), None);
            assert!(!migrate_legacy_settings_fields(&mut settings));
        }

        // A missing built-in prompt comes back; the user's own prompts stay.
        let mut settings = get_default_settings();
        settings.astra_default_prompt_version = 0;
        settings.astra_prompts = vec![astra_prompt("mine", "My prompt")];
        assert!(update_unedited_llm_stt_prompt(&mut settings, LlmSttModel::Astra));
        assert_eq!(settings.astra_prompts[0].id, ASTRA_DEFAULT_PROMPT_ID);
        assert_eq!(settings.astra_prompts[1].prompt, "My prompt");
    }

    #[test]
    fn edited_built_in_llm_stt_prompt_waits_for_the_user() {
        use crate::managers::astra_stt::ASTRA_PROMPT;
        let mut settings = get_default_settings();
        settings.astra_default_prompt_version = 0;
        settings.astra_prompts[0].prompt = "Edited".to_string();
        assert!(!update_unedited_llm_stt_prompt(&mut settings, LlmSttModel::Astra));
        assert_eq!(resolve_global_llm_stt_template(&settings, LlmSttModel::Astra), "Edited");
        assert_eq!(pending_llm_stt_prompt_update(&settings, LlmSttModel::Astra), Some(ASTRA_PROMPT));

        let mut kept = settings.clone();
        resolve_llm_stt_prompt_update(&mut kept, LlmSttModel::Astra, None);
        assert_eq!(resolve_global_llm_stt_template(&kept, LlmSttModel::Astra), "Edited");
        assert_eq!(kept.astra_prompts.len(), 1);
        assert_eq!(pending_llm_stt_prompt_update(&kept, LlmSttModel::Astra), None);

        let backup = || Some(("old".to_string(), "My old prompt".to_string()));
        resolve_llm_stt_prompt_update(&mut settings, LlmSttModel::Astra, backup());
        assert_eq!(resolve_global_llm_stt_template(&settings, LlmSttModel::Astra), ASTRA_PROMPT);
        assert_eq!(settings.astra_prompts[1].name, "My old prompt");
        assert_eq!(settings.astra_prompts[1].prompt, "Edited");
        // A second click changes nothing.
        resolve_llm_stt_prompt_update(&mut settings, LlmSttModel::Astra, backup());
        assert_eq!(settings.astra_prompts.len(), 2);
    }

    #[test]
    fn every_llm_stt_model_has_its_own_prompts() {
        use crate::managers::astra_stt::ASTRA_PROMPT;
        use crate::url_security::{
            ASTRA_MODEL, GEMINI_HELIUM_MODEL, GEMINI_NEON_MODEL, ROUTER_ASTRA_MODEL,
            ROUTER_GEMINI_HELIUM_MODEL, ROUTER_GEMINI_NEON_MODEL,
        };
        let route = |settings: &mut AppSettings, preset: &str, model: &str| {
            settings.remote_stt.provider_preset = preset.to_string();
            settings.remote_stt.model_id = model.to_string();
        };
        let routes = |model| match model {
            LlmSttModel::Astra => vec![("codex", ASTRA_MODEL), ("openrouter", ROUTER_ASTRA_MODEL)],
            LlmSttModel::GeminiNeon => {
                vec![("antigravity", GEMINI_NEON_MODEL), ("vercel", ROUTER_GEMINI_NEON_MODEL)]
            }
            LlmSttModel::GeminiHelium => {
                vec![("vertex", GEMINI_HELIUM_MODEL), ("openrouter", ROUTER_GEMINI_HELIUM_MODEL)]
            }
        };
        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "p1", "name": "P", "language": "auto", "translate_to_english": false
        }))
        .unwrap();
        profile.astra_prompt_mode = AstraPromptMode::Custom;
        profile.astra_custom_prompt = "Profile Astra".to_string();
        profile.gemini_helium_prompt = ProfileLlmSttPrompt {
            mode: AstraPromptMode::Preset,
            id: Some("mine".to_string()),
            custom: String::new(),
        };

        for changed in LlmSttModel::ALL {
            let mut settings = get_default_settings();
            let stored = settings.llm_stt_prompts_mut(changed);
            stored.prompts[0].prompt = "Edited built-in".to_string();
            stored.prompts.push(astra_prompt("mine", "Mine"));
            *stored.selected_id = Some("mine".to_string());
            *stored.default_version = 0;
            let mut settings: AppSettings =
                serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            migrate_legacy_settings_fields(&mut settings);
            for model in LlmSttModel::ALL {
                let own = model == changed;
                assert_eq!(pending_llm_stt_prompt_update(&settings, model).is_some(), own);
                assert_eq!(settings.llm_stt_prompts(model).0.len(), if own { 2 } else { 1 });
                let global = if own { "Mine".to_string() } else { rendered_astra_prompt() };
                let profiled = match model {
                    LlmSttModel::Astra => "Profile Astra".to_string(),
                    // The preset id means a saved Helium prompt only.
                    _ => global.clone(),
                };
                for (preset, id) in routes(model) {
                    route(&mut settings, preset, id);
                    assert_eq!(LlmSttModel::of(&settings.remote_stt), Some(model));
                    assert_eq!(resolve_llm_stt_prompt(&settings, None, None, ""), global);
                    assert_eq!(
                        resolve_llm_stt_prompt(&settings, Some(&profile), None, ""),
                        profiled
                    );
                }
            }
            resolve_llm_stt_prompt_update(
                &mut settings,
                changed,
                Some(("old".to_string(), "Old".to_string())),
            );
            for model in LlmSttModel::ALL {
                let prompts = settings.llm_stt_prompts(model).0;
                assert_eq!(prompts[0].prompt, ASTRA_PROMPT);
                assert_eq!(prompts.len(), if model == changed { 3 } else { 1 });
            }
        }

        // Settings saved before the Gemini prompts existed get the built-in one.
        let mut stored = serde_json::to_value(get_default_settings()).unwrap();
        stored.as_object_mut().unwrap().remove("gemini_neon_prompts");
        stored["astra_prompts"][0]["prompt"] = "Edited".into();
        let (settings, _) = deserialize_settings_value_with_repair(&stored);
        assert_eq!(settings.gemini_neon_prompts, LlmSttPromptSet::default());
        assert_eq!(settings.astra_prompts[0].prompt, "Edited");
    }

    #[test]
    fn llm_stt_prompt_variables_without_a_value_are_dropped() {
        for language in [None, Some(""), Some("auto"), Some("os_input")] {
            assert_eq!(
                render_llm_stt_prompt(
                    "Go. ${language} ${custom_words} ${current_app}",
                    language,
                    &[],
                    "  ",
                    &[],
                ),
                "Go.",
                "{language:?}"
            );
        }
    }

    #[test]
    fn llm_stt_prompt_follows_the_custom_words_toggle_and_the_profile_language() {
        let mut settings = get_default_settings();
        settings.astra_prompts[0].prompt = "Go. ${language} ${custom_words}".to_string();
        settings.selected_language = "de".to_string();
        settings.custom_words = vec!["Tauri".to_string()];
        settings.custom_words_enabled = false;
        assert_eq!(
            resolve_llm_stt_prompt(&settings, None, None, ""),
            "Go. Language: German."
        );
        assert_eq!(
            resolve_llm_stt_prompt(&settings, None, Some(true), ""),
            "Go. Language: German. Vocabulary: Tauri."
        );

        // A template that renders to nothing falls back to the built-in prompt.
        settings.astra_prompts[0].prompt = "${current_app}".to_string();
        assert!(resolve_llm_stt_prompt(&settings, None, None, "")
            .starts_with("You are a speech recognition module inside AivoRelay application."));
    }

    /// The built-in prompt as sent with Auto language, no custom words and no app.
    fn rendered_astra_prompt() -> String {
        render_llm_stt_prompt(crate::managers::astra_stt::ASTRA_PROMPT, None, &[], "", &[])
    }

    #[test]
    fn built_in_llm_stt_prompt_never_asks_for_the_active_app() {
        // The window title is private: `${current_app}` is opt-in.
        assert!(crate::managers::astra_stt::ASTRA_PROMPT
            .ends_with("notes about silence. ${language} ${custom_words}"));
        assert!(!crate::managers::astra_stt::ASTRA_PROMPT.contains("${current_app}"));
        assert!(rendered_astra_prompt().ends_with("notes about silence."));
    }

    fn astra_prompt(id: &str, text: &str) -> LLMPrompt {
        LLMPrompt {
            id: id.to_string(),
            name: id.to_string(),
            prompt: text.to_string(),
        }
    }

    #[test]
    fn astra_default_prompt_is_the_built_in_constant() {
        let settings = get_default_settings();
        assert_eq!(settings.astra_prompts.len(), 1);
        assert_eq!(settings.astra_prompts[0].id, ASTRA_DEFAULT_PROMPT_ID);
        assert_eq!(
            settings.astra_prompts[0].prompt,
            crate::managers::astra_stt::ASTRA_PROMPT
        );
        assert_eq!(settings.astra_selected_prompt_id, None);
        assert_eq!(
            resolve_global_llm_stt_template(&settings, LlmSttModel::Astra),
            crate::managers::astra_stt::ASTRA_PROMPT
        );
    }

    #[test]
    fn astra_prompt_resolution_prefers_selected_then_built_in() {
        let mut settings = get_default_settings();
        settings.astra_prompts.push(astra_prompt("mine", "My prompt"));

        settings.astra_selected_prompt_id = Some("mine".to_string());
        assert_eq!(resolve_global_llm_stt_template(&settings, LlmSttModel::Astra), "My prompt");

        settings.astra_selected_prompt_id = Some("gone".to_string());
        assert_eq!(
            resolve_global_llm_stt_template(&settings, LlmSttModel::Astra),
            crate::managers::astra_stt::ASTRA_PROMPT
        );

        settings.astra_prompts[1].prompt = "  ".to_string();
        settings.astra_selected_prompt_id = Some("mine".to_string());
        assert_eq!(
            resolve_global_llm_stt_template(&settings, LlmSttModel::Astra),
            crate::managers::astra_stt::ASTRA_PROMPT
        );

        settings.astra_prompts.clear();
        assert_eq!(
            resolve_global_llm_stt_template(&settings, LlmSttModel::Astra),
            crate::managers::astra_stt::ASTRA_PROMPT
        );
    }

    #[test]
    fn astra_profile_prompt_modes_fallback_and_stt_independence() {
        let mut settings = get_default_settings();
        settings
            .astra_prompts
            .push(astra_prompt("global_p", "Global Astra prompt"));
        settings
            .astra_prompts
            .push(astra_prompt("saved_p", "Saved Astra preset v1"));
        settings.astra_selected_prompt_id = Some("global_p".to_string());
        settings
            .transcription_prompts
            .insert("whisper-1".to_string(), "Global Whisper hint".to_string());

        let mut profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "p1",
            "name": "Astra Profile",
            "language": "auto",
            "translate_to_english": false,
            "system_prompt": "Profile Whisper hint",
            "stt_prompt_override_enabled": true
        }))
        .unwrap();

        // Missing fields default to Inherit without migration.
        assert_eq!(profile.astra_prompt_mode, AstraPromptMode::Inherit);
        assert_eq!(profile.astra_prompt_id, None);
        assert_eq!(profile.astra_custom_prompt, "");
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );

        // Named preset resolves by stable ID and reflects later edits/renames.
        profile.astra_prompt_mode = AstraPromptMode::Preset;
        profile.astra_prompt_id = Some("saved_p".to_string());
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Saved Astra preset v1"
        );
        settings.astra_prompts[2].name = "Renamed preset".to_string();
        settings.astra_prompts[2].prompt = "Saved Astra preset v2".to_string();
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Saved Astra preset v2"
        );

        // Empty preset body safely falls back to global without mutating global settings.
        settings.astra_prompts[2].prompt = "   \n\t ".to_string();
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );
        assert_eq!(settings.astra_selected_prompt_id.as_deref(), Some("global_p"));

        // Deleted/missing preset ID safely falls back to global.
        profile.astra_prompt_id = Some("deleted_id".to_string());
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );
        profile.astra_prompt_id = None;
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );

        // Custom text overrides independently of generic STT system_prompt.
        profile.astra_prompt_mode = AstraPromptMode::Custom;
        profile.astra_custom_prompt = "Custom Astra instructions".to_string();
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Custom Astra instructions"
        );

        // Blank custom override safely falls back to global.
        profile.astra_custom_prompt = "  \n ".to_string();
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );

        // Restore custom prompt and verify all three Astra routes vs non-Astra route.
        profile.astra_custom_prompt = "Custom Astra instructions".to_string();
        for (preset, model) in [
            ("codex", crate::url_security::ASTRA_MODEL),
            ("openai", crate::url_security::ASTRA_MODEL),
            ("openrouter", crate::url_security::ROUTER_ASTRA_MODEL),
        ] {
            settings.remote_stt.provider_preset = preset.to_string();
            settings.remote_stt.model_id = model.to_string();
            assert!(is_astra_remote_stt(&settings.remote_stt), "{preset}/{model}");
            assert_eq!(
                resolve_remote_stt_prompt(&settings, Some(&profile)).as_deref(),
                Some("Custom Astra instructions")
            );
            assert_eq!(
                resolve_remote_stt_prompt(&settings, None).as_deref(),
                Some("Global Astra prompt")
            );
        }

        // Astra's prompts and the profile's Astra override never reach the Gemini audio LLMs.
        let built_in = rendered_astra_prompt();
        for (preset, model) in [
            ("antigravity", crate::url_security::GEMINI_NEON_MODEL),
            ("antigravity", crate::url_security::GEMINI_HELIUM_MODEL),
            ("google", crate::url_security::GEMINI_NEON_MODEL),
            ("google", crate::url_security::GEMINI_HELIUM_MODEL),
            ("vertex", crate::url_security::GEMINI_NEON_MODEL),
            ("vertex", crate::url_security::GEMINI_HELIUM_MODEL),
            ("vercel", crate::url_security::ROUTER_GEMINI_NEON_MODEL),
            ("vercel", crate::url_security::ROUTER_GEMINI_HELIUM_MODEL),
            ("openrouter", crate::url_security::ROUTER_GEMINI_NEON_MODEL),
            ("openrouter", crate::url_security::ROUTER_GEMINI_HELIUM_MODEL),
        ] {
            settings.remote_stt.provider_preset = preset.to_string();
            settings.remote_stt.model_id = model.to_string();
            assert!(!is_astra_remote_stt(&settings.remote_stt), "{preset}/{model}");
            assert!(is_gemini_llm_remote_stt(&settings.remote_stt), "{preset}/{model}");
            assert_eq!(
                resolve_remote_stt_prompt(&settings, Some(&profile)).as_deref(),
                Some(built_in.as_str()),
                "{preset}/{model}"
            );
        }

        // Non-Astra OpenAI model still uses generic STT prompt, unaffected by Astra fields.
        settings.remote_stt.provider_preset = "openai".to_string();
        settings.remote_stt.model_id = "whisper-1".to_string();
        assert!(!is_astra_remote_stt(&settings.remote_stt));
        assert_eq!(
            resolve_remote_stt_prompt(&settings, Some(&profile)).as_deref(),
            Some("Profile Whisper hint")
        );

        // JSON persistence round-trip and reset back to Inherit.
        settings.transcription_profiles.push(profile.clone());
        let reloaded: AppSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        let persisted = reloaded.transcription_profile("p1").unwrap();
        assert_eq!(persisted.astra_prompt_mode, AstraPromptMode::Custom);
        assert_eq!(persisted.astra_custom_prompt, "Custom Astra instructions");

        profile.astra_prompt_mode = AstraPromptMode::Inherit;
        assert_eq!(
            resolve_llm_stt_template(&settings, Some(&profile), LlmSttModel::Astra),
            "Global Astra prompt"
        );
    }

    #[test]
    fn elevated_clipboard_fallback_is_independent_per_profile_and_captured() {
        let mut settings = get_default_settings();
        assert!(!ResolvedOutputSettings::resolve(&settings, None).copy_on_elevated_window);
        settings.transcription_output_defaults.copy_on_elevated_window = Some(true);
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "editor", "name": "Editor", "language": "auto", "translate_to_english": false
        })).unwrap();
        settings.transcription_profiles.push(profile);
        assert!(ResolvedOutputSettings::resolve(&settings, None).copy_on_elevated_window);
        assert!(!ResolvedOutputSettings::resolve(&settings, Some("editor")).copy_on_elevated_window);
        settings.transcription_profiles[0].output_settings.copy_on_elevated_window = Some(true);
        let output = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        let mut recording = get_default_settings();
        output.apply_to_recording(&mut recording);
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(&recording).unwrap()).unwrap();
        assert!(ResolvedOutputSettings::resolve(&restored, None).copy_on_elevated_window);
    }

    #[test]
    fn cloud_live_buffering_is_independent_per_profile_and_respects_paste_method_none() {
        let mut settings = get_default_settings();
        let default_resolved = ResolvedOutputSettings::resolve(&settings, None);
        assert!(!default_resolved.buffer_live_output_until_stop);
        assert!(!default_resolved.buffers_cloud_live_output());
        assert!(!default_resolved.buffers_external_output());

        settings.transcription_output_defaults.buffer_live_output_until_stop = Some(true);
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "live-buffered", "name": "Live Buffered", "language": "auto", "translate_to_english": false
        })).unwrap();
        settings.transcription_profiles.push(profile);

        let default_enabled = ResolvedOutputSettings::resolve(&settings, None);
        assert!(default_enabled.buffer_live_output_until_stop);
        assert!(default_enabled.buffers_cloud_live_output());
        assert!(!default_enabled.buffers_external_output());

        // Custom profiles do not inherit Default profile output overrides.
        let custom_default = ResolvedOutputSettings::resolve(&settings, Some("live-buffered"));
        assert!(!custom_default.buffer_live_output_until_stop);
        assert!(!custom_default.buffers_cloud_live_output());

        settings.transcription_profiles[0].output_settings.buffer_live_output_until_stop = Some(true);
        let custom_enabled = ResolvedOutputSettings::resolve(&settings, Some("live-buffered"));
        assert!(custom_enabled.buffer_live_output_until_stop);
        assert!(custom_enabled.buffers_cloud_live_output());

        // PasteMethod::None inserts nothing, so buffering is inactive.
        settings.transcription_profiles[0].output_settings.paste_method = Some(PasteMethod::None);
        let custom_none = ResolvedOutputSettings::resolve(&settings, Some("live-buffered"));
        assert!(custom_none.buffer_live_output_until_stop);
        assert!(!custom_none.buffers_cloud_live_output());

        // Recording snapshots preserve the setting across serialization.
        settings.transcription_profiles[0].output_settings.paste_method = Some(PasteMethod::CtrlV);
        let output = ResolvedOutputSettings::resolve(&settings, Some("live-buffered"));
        let mut recording = get_default_settings();
        output.apply_to_recording(&mut recording);
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(&recording).unwrap()).unwrap();
        assert!(ResolvedOutputSettings::resolve(&restored, None).buffer_live_output_until_stop);
        assert!(ResolvedOutputSettings::resolve(&restored, None).buffers_cloud_live_output());
    }

    #[test]
    fn legacy_profiles_use_program_output_defaults_without_resetting_saved_defaults() {
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "legacy", "name": "Legacy", "language": "auto", "translate_to_english": false
        })).unwrap();
        assert_eq!(profile.output_settings, ProfileOutputSettings::default());
        let mut settings = get_default_settings();
        settings.transcription_profiles.push(profile);
        settings.paste_method = PasteMethod::ShiftInsert;
        settings.clipboard_handling = ClipboardHandling::KeepTranscription;
        settings.auto_submit = true;
        settings.auto_submit_key = AutoSubmitKey::CtrlEnter;
        let mut document = serde_json::to_value(&settings).unwrap();
        document.as_object_mut().unwrap().remove("transcription_output_defaults");
        document["transcription_profiles"][0].as_object_mut().unwrap().remove("output_settings");
        let restored: AppSettings = serde_json::from_value(document).unwrap();
        // A profile never follows the Default profile: unset fields use the program defaults.
        let output = ResolvedOutputSettings::resolve(&restored, Some("legacy"));
        assert_eq!(output.paste_method, PasteMethod::default());
        assert_eq!(output.clipboard_handling, ClipboardHandling::default());
        assert!(!output.auto_submit);
        assert_eq!(output.auto_submit_key, AutoSubmitKey::Enter);
        assert!(output.before_insert_key.is_empty());
        let default_profile = ResolvedOutputSettings::resolve(&restored, None);
        assert_eq!(default_profile.paste_method, PasteMethod::ShiftInsert);
        assert_eq!(default_profile.clipboard_handling, ClipboardHandling::KeepTranscription);
        assert!(default_profile.auto_submit);
        assert_eq!(default_profile.auto_submit_key, AutoSubmitKey::CtrlEnter);
    }

    #[test]
    fn active_window_check_is_per_profile_and_keeps_the_recording_snapshot() {
        let mut settings = get_default_settings();
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "editor", "name": "Editor", "language": "auto", "translate_to_english": false
        })).unwrap();
        settings.transcription_profiles.push(profile);
        assert!(!ResolvedOutputSettings::resolve(&settings, Some("editor")).check_active_window);

        // The Default profile's value does not reach other profiles.
        settings.transcription_output_defaults.check_active_window = Some(true);
        assert!(ResolvedOutputSettings::resolve(&settings, None).check_active_window);
        assert!(!ResolvedOutputSettings::resolve(&settings, Some("editor")).check_active_window);

        settings.transcription_profiles[0].output_settings.check_active_window = Some(true);
        let output = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        assert!(output.check_active_window);
        let mut recording = settings.clone();
        output.apply_to_recording(&mut recording);
        settings.transcription_profiles[0].output_settings.check_active_window = Some(false);
        assert!(!ResolvedOutputSettings::resolve(&settings, Some("editor")).check_active_window);
        assert!(ResolvedOutputSettings::resolve(&recording, None).check_active_window);
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(recording).unwrap()).unwrap();
        assert!(ResolvedOutputSettings::resolve(&restored, Some("editor")).check_active_window);
    }

    #[test]
    fn output_overrides_preserve_explicit_off_and_use_program_defaults_for_unset_fields() {
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "editor", "name": "Editor", "language": "auto", "translate_to_english": false,
            "output_settings": {
                "paste_method": "direct", "auto_submit": false, "before_insert_key": "",
                "before_insert_delay_ms": 0, "clipboard_history_allowed": false
            }
        })).unwrap();
        let mut settings = get_default_settings();
        settings.transcription_profiles.push(profile);
        settings.auto_submit = true;
        settings.auto_submit_key = AutoSubmitKey::CtrlEnter;
        settings.paste_delay_ms = 123;
        settings.transcription_output_defaults.before_insert_key = Some("enter".into());
        settings.transcription_output_defaults.auto_submit_delay_ms = Some(321);
        let output = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        assert_eq!(output.paste_method, PasteMethod::Direct);
        assert!(!output.auto_submit);
        assert!(output.before_insert_key.is_empty());
        assert_eq!(output.before_insert_delay_ms, 0);
        assert!(!output.clipboard_history_allowed);
        assert_eq!(output.auto_submit_key, AutoSubmitKey::Enter);
        assert_eq!(output.paste_delay_ms, 60);
        assert_eq!(output.auto_submit_delay_ms, 50);
        assert!(!output.buffers_external_output());
        assert!(ResolvedOutputSettings::resolve(&settings, Some("missing")).auto_submit);
    }

    #[test]
    fn live_window_options_are_per_profile_preserve_zero_and_survive_recording_snapshot() {
        let mut settings = get_default_settings();
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "editor", "name": "Editor", "language": "auto", "translate_to_english": false
        })).unwrap();
        settings.transcription_profiles.push(profile);
        let defaults = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        assert_eq!(defaults.live_window_resume_delay_ms, 500);
        assert_eq!(defaults.live_window_stop_action, LiveWindowStopAction::Preview);
        assert_eq!(defaults.live_window_wait_limit_secs, 0);
        assert_eq!(defaults.live_window_wait_limit_action, LiveWindowWaitLimitAction::Preview);
        // The Default profile's values do not reach other profiles.
        settings.transcription_output_defaults.live_window_wait_limit_secs = Some(300);
        settings.transcription_output_defaults.live_window_resume_delay_ms = Some(750);
        settings.transcription_output_defaults.live_window_stop_action = Some(LiveWindowStopAction::History);
        let independent = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        assert_eq!(independent.live_window_wait_limit_secs, 0);
        assert_eq!(independent.live_window_resume_delay_ms, 500);
        assert_eq!(independent.live_window_stop_action, LiveWindowStopAction::Preview);
        settings.transcription_profiles[0].output_settings.live_window_wait_limit_secs = Some(300);
        settings.transcription_profiles[0].output_settings.live_window_wait_limit_action = Some(LiveWindowWaitLimitAction::History);
        let limited = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        assert_eq!(limited.live_window_wait_limit_secs, 300);
        assert_eq!(limited.live_window_wait_limit_action, LiveWindowWaitLimitAction::History);
        settings.transcription_profiles[0].output_settings.live_window_resume_delay_ms = Some(0);
        settings.transcription_profiles[0].output_settings.live_window_stop_action = Some(LiveWindowStopAction::WaitForWindow);
        let output = ResolvedOutputSettings::resolve(&settings, Some("editor"));
        output.apply_to_recording(&mut settings);
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
        let captured = ResolvedOutputSettings::resolve(&restored, None);
        assert_eq!(captured.live_window_resume_delay_ms, 0);
        assert_eq!(captured.live_window_stop_action, LiveWindowStopAction::WaitForWindow);
        assert_eq!(captured.live_window_wait_limit_secs, 300);
        assert_eq!(captured.live_window_wait_limit_action, LiveWindowWaitLimitAction::History);
    }

    #[test]
    fn key_actions_buffer_live_output_but_none_never_sends_keys() {
        let settings = get_default_settings();
        let mut output = ResolvedOutputSettings::resolve(&settings, None);
        output.paste_method = PasteMethod::Direct;
        output.auto_submit = false;
        assert!(!output.buffers_external_output());
        output.auto_submit = true;
        assert!(output.buffers_external_output());
        output.auto_submit = false;
        output.before_insert_key = "enter".into();
        assert!(output.buffers_external_output());
        output.paste_method = PasteMethod::None;
        output.auto_submit = true;
        assert!(!output.buffers_external_output());
    }

    #[test]
    fn defaults_keep_the_previous_buffering_rule_and_never_arm_the_early_key() {
        let settings = get_default_settings();
        let defaults = ResolvedOutputSettings::resolve(&settings, None);
        assert!(defaults.recording_start_key.is_empty());
        assert!(defaults.cancel_key_after_early_open.is_empty());
        assert!(!defaults.opens_at_start());
        assert_eq!(defaults.early_opening_key.state(), crate::early_open::EarlyKeyState::Idle);
        assert_eq!(settings.transcription_output_defaults.recording_start_key, None);
        assert_eq!(settings.transcription_output_defaults.cancel_key_after_early_open, None);
        // With the option off the rule is exactly the previous one.
        for method in [PasteMethod::None, PasteMethod::Direct, PasteMethod::CtrlV] {
            for auto_submit in [false, true] {
                for key in ["", "enter"] {
                    let mut output = defaults.clone();
                    output.paste_method = method;
                    output.auto_submit = auto_submit;
                    output.before_insert_key = key.into();
                    assert_eq!(
                        output.buffers_external_output(),
                        method != PasteMethod::None && (!key.is_empty() || auto_submit),
                    );
                }
            }
        }
    }

    #[test]
    fn recording_start_key_lets_live_text_flow_unless_a_key_before_insertion_is_set() {
        let settings = get_default_settings();
        let mut output = ResolvedOutputSettings::resolve(&settings, None);
        output.paste_method = PasteMethod::Direct;
        output.auto_submit = true;
        assert!(output.buffers_external_output());
        assert!(!output.opens_at_start());
        output.recording_start_key = "enter".into();
        assert!(output.opens_at_start());
        assert!(!output.buffers_external_output());
        // A key before insertion still holds the text until completion.
        output.before_insert_key = "enter".into();
        assert!(output.buffers_external_output());
        output.before_insert_key.clear();
        output.paste_method = PasteMethod::None;
        assert!(!output.opens_at_start());
        assert!(!output.buffers_external_output());
    }

    #[test]
    fn early_opening_options_are_per_profile_and_survive_recording_snapshot() {
        let mut settings = get_default_settings();
        let profile: TranscriptionProfile = serde_json::from_value(serde_json::json!({
            "id": "chat", "name": "Chat", "language": "auto", "translate_to_english": false
        })).unwrap();
        settings.transcription_profiles.push(profile);
        let defaults = ResolvedOutputSettings::resolve(&settings, Some("chat"));
        assert!(defaults.recording_start_key.is_empty());
        assert!(defaults.cancel_key_after_early_open.is_empty());

        // The Default profile's values do not reach other profiles.
        settings.transcription_output_defaults.recording_start_key = Some("enter".into());
        settings.transcription_output_defaults.cancel_key_after_early_open = Some("escape".into());
        assert!(ResolvedOutputSettings::resolve(&settings, None).opens_at_start());
        let independent = ResolvedOutputSettings::resolve(&settings, Some("chat"));
        assert!(independent.recording_start_key.is_empty());
        assert!(independent.cancel_key_after_early_open.is_empty());

        settings.transcription_profiles[0].output_settings.recording_start_key = Some("enter".into());
        settings.transcription_profiles[0].output_settings.cancel_key_after_early_open = Some("q".into());
        let output = ResolvedOutputSettings::resolve(&settings, Some("chat"));
        let mut recording = settings.clone();
        output.apply_to_recording(&mut recording);
        settings.transcription_profiles[0].output_settings.recording_start_key = None;
        settings.transcription_profiles[0].output_settings.cancel_key_after_early_open = None;
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(recording).unwrap()).unwrap();
        let captured = ResolvedOutputSettings::resolve(&restored, None);
        assert_eq!(captured.recording_start_key, "enter");
        assert_eq!(captured.cancel_key_after_early_open, "q");
        assert!(ResolvedOutputSettings::resolve(&settings, Some("chat")).recording_start_key.is_empty());
    }

    #[test]
    fn start_and_insertion_keys_are_independent_and_keep_zero_delays() {
        let mut settings = get_default_settings();
        assert_eq!(ResolvedOutputSettings::resolve(&settings, None).recording_start_delay_ms, 150);
        settings.transcription_output_defaults.before_insert_key = Some("enter".into());
        settings.transcription_output_defaults.before_insert_delay_ms = Some(230);
        settings.transcription_output_defaults.recording_start_key = Some("tab".into());
        settings.transcription_output_defaults.recording_start_delay_ms = Some(0);
        let both = ResolvedOutputSettings::resolve(&settings, None);
        assert_eq!(both.recording_start_key, "tab");
        assert_eq!(both.before_insert_key, "enter");
        assert_eq!(both.recording_start_delay_ms, 0);
        assert!(both.buffers_external_output());
        let mut recording = settings.clone();
        both.apply_to_recording(&mut recording);
        let restored: AppSettings = serde_json::from_value(serde_json::to_value(recording).unwrap()).unwrap();
        let captured = ResolvedOutputSettings::resolve(&restored, None);
        assert_eq!(captured.recording_start_key, "tab");
        assert_eq!(captured.before_insert_key, "enter");
        assert_eq!(captured.recording_start_delay_ms, 0);
        assert_eq!(captured.before_insert_delay_ms, 230);

        settings.transcription_output_defaults.recording_start_key = Some(String::new());
        let end_only = ResolvedOutputSettings::resolve(&settings, None);
        assert!(!end_only.opens_at_start());
        assert_eq!(end_only.before_insert_key, "enter");
        let no_keys = both.without_key_actions();
        assert!(no_keys.recording_start_key.is_empty());
        assert!(no_keys.before_insert_key.is_empty());
    }

    #[test]
    fn recording_output_snapshot_keeps_delays_after_saved_settings_change() {
        let mut settings = get_default_settings();
        settings.paste_delay_ms = 5000;
        settings.transcription_output_defaults.before_insert_delay_ms = Some(5000);
        settings.transcription_output_defaults.auto_submit_delay_ms = Some(5000);
        let output = ResolvedOutputSettings::resolve(&settings, None);
        let mut recording = settings.clone();
        settings.paste_delay_ms = 10;
        settings.transcription_output_defaults.before_insert_delay_ms = Some(20);
        output.apply_to_recording(&mut recording);
        assert_eq!(recording.paste_delay_ms, 5000);
        assert_eq!(recording.transcription_output_defaults.before_insert_delay_ms, Some(5000));
        assert_eq!(settings.paste_delay_ms, 10);
        assert_eq!(output.timeout_ms(), 20000);
    }

    #[test]
    fn external_scripts_receive_one_final_transcript_with_a_full_execution_budget() {
        let mut settings = get_default_settings();
        settings.paste_method = PasteMethod::ExternalScript;
        let output = ResolvedOutputSettings::resolve(&settings, None);
        assert!(output.buffers_external_output());
        assert!(output.timeout_ms() > EXTERNAL_SCRIPT_TIMEOUT_MS);
        assert!(!output.opens_at_start());
    }

    #[test]
    fn live_sound_sources_only_use_supported_platform_capture() {
        for source in [LiveSoundCaptureSource::Microphone, LiveSoundCaptureSource::SystemOutput, LiveSoundCaptureSource::Both] {
            let expected = if cfg!(target_os = "windows") { source } else { LiveSoundCaptureSource::Microphone };
            assert_eq!(source.effective_for_platform(), expected);
        }
    }

    #[test]
    fn chinese_script_migration_preserves_legacy_profiles_and_file_snapshots() {
        let mut value = serde_json::json!({
            "selected_language": "zh-Hant",
            "selected_model": "unchanged-model",
            "custom_words": ["AivoRelay"],
            "transcription_profiles": [
                {"id": "legacy", "language": "zh_Hans", "system_prompt": "keep"},
                {"id": "null-legacy", "language": "zh-Hant", "chinese_script": null},
                {"id": "old-auto", "language": "auto"},
                {"id": "inherit", "language": "zh", "chinese_script": null},
                {"id": "explicit", "language": "zh-Hant", "chinese_script": "as_transcribed"}
            ],
            "file_transcription_model_configs": {
                "legacy": {"profile_snapshot": {"language": "zh-Hant", "chinese_script": null}, "chunking_max_minutes": 7},
                "old-auto": {"profile_snapshot": {"language": "auto"}},
                "none": {"profile_snapshot": null}
            }
        });
        assert!(migrate_chinese_script_settings(&mut value));
        assert_eq!(value["selected_language"], "zh");
        assert_eq!(value["chinese_script"], "traditional");
        assert_eq!(value["selected_model"], "unchanged-model");
        assert_eq!(value["custom_words"], serde_json::json!(["AivoRelay"]));
        let profiles = &value["transcription_profiles"];
        assert_eq!(profiles[0]["language"], "zh");
        assert_eq!(profiles[0]["chinese_script"], "simplified");
        assert_eq!(profiles[0]["system_prompt"], "keep");
        assert_eq!(profiles[1]["chinese_script"], "traditional");
        assert_eq!(profiles[2]["chinese_script"], "as_transcribed");
        assert!(profiles[3]["chinese_script"].is_null());
        assert_eq!(profiles[4]["chinese_script"], "as_transcribed");
        let configs = &value["file_transcription_model_configs"];
        assert_eq!(configs["legacy"]["profile_snapshot"]["language"], "zh");
        assert_eq!(configs["legacy"]["profile_snapshot"]["chinese_script"], "traditional");
        assert_eq!(configs["legacy"]["chunking_max_minutes"], 7);
        assert_eq!(configs["old-auto"]["profile_snapshot"]["chinese_script"], "as_transcribed");
        assert!(configs["none"]["profile_snapshot"].is_null());
        let migrated = value.clone();
        assert!(!migrate_chinese_script_settings(&mut value));
        assert_eq!(value, migrated);
    }

    #[test]
    fn chinese_script_migration_preserves_explicit_choices_and_repairs_null_global() {
        for (language, script) in [("auto", "as_transcribed"), ("zh-Hans", "simplified"), ("zh-Hant", "traditional")] {
            for initial_script in [None, Some(Value::Null)] {
                let mut value = serde_json::json!({"selected_language": language, "volume": 0.37});
                if let Some(initial_script) = initial_script {
                    value["chinese_script"] = initial_script;
                }
                assert!(migrate_chinese_script_settings(&mut value));
                assert_eq!(value["chinese_script"], script);
                assert_eq!(value["volume"], 0.37);
            }
        }
        let mut explicit = serde_json::json!({"selected_language": "zh-Hans", "chinese_script": "traditional"});
        assert!(migrate_chinese_script_settings(&mut explicit));
        assert_eq!(explicit["chinese_script"], "traditional");
        assert_eq!(explicit["selected_language"], "zh");
    }

    #[test]
    fn chinese_script_migration_deserializes_without_resetting_unrelated_settings() {
        let mut settings = get_default_settings();
        settings.selected_language = "zh-Hant".into();
        settings.selected_model = "saved-model".into();
        settings.custom_words = vec!["AivoRelay".into()];
        settings.filler_word_filter_enabled = false;
        settings.transcription_profiles.push(serde_json::from_value(serde_json::json!({
            "id": "legacy", "name": "Keep this profile", "language": "zh-Hans",
            "translate_to_english": true, "system_prompt": "Keep this prompt"
        })).unwrap());
        let mut value = serde_json::to_value(&settings).unwrap();
        value.as_object_mut().unwrap().remove("chinese_script");
        value["transcription_profiles"][0].as_object_mut().unwrap().remove("chinese_script");
        let (restored, repaired) = deserialize_settings_value_with_repair(&value);
        assert!(repaired);
        assert_eq!(restored.selected_model, "saved-model");
        assert_eq!(restored.custom_words, vec!["AivoRelay"]);
        assert!(!restored.filler_word_filter_enabled);
        assert_eq!(restored.selected_language, "zh");
        assert_eq!(restored.chinese_script, ChineseScript::Traditional);
        let profile = &restored.transcription_profiles[0];
        assert_eq!(profile.name, "Keep this profile");
        assert_eq!(profile.system_prompt, "Keep this prompt");
        assert!(profile.translate_to_english);
        assert_eq!(profile.language, "zh");
        assert_eq!(profile.chinese_script, Some(ChineseScript::Simplified));
    }

    #[test]
    fn repair_backups_preserve_each_original_byte_sequence_without_overwriting() {
        let directory = std::env::temp_dir().join(format!(
            "aivorelay-settings-backup-{}-{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
        ));
        fs::create_dir(&directory).unwrap();
        let store = directory.join(SETTINGS_STORE_PATH);
        fs::write(&store, b"current store must remain unchanged").unwrap();
        let first = b"{malformed original\xff";
        let second = b"{different malformed original\0";
        backup_settings_bytes(&store, first, "malformed");
        backup_settings_bytes(&store, second, "malformed");
        let backups: Vec<_> = fs::read_dir(&directory).unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "bak"))
            .map(|path| fs::read(path).unwrap())
            .collect();
        assert_eq!(backups.len(), 2);
        assert!(backups.iter().any(|bytes| bytes == first));
        assert!(backups.iter().any(|bytes| bytes == second));
        assert_eq!(fs::read(&store).unwrap(), b"current store must remain unchanged");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cut_off_settings_file_is_restored_from_the_last_good_copy() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join(SETTINGS_STORE_PATH);
        fs::write(&store, b"{\"settings\": {").unwrap();
        assert!(!restore_last_good_copy(&store));

        write_file_atomic(&last_good_copy_path(&store), b"{\"settings\": {").unwrap();
        assert!(!restore_last_good_copy(&store));

        let good = b"{\"settings\": {\"history_limit\": 7}}";
        write_file_atomic(&last_good_copy_path(&store), good).unwrap();
        assert!(restore_last_good_copy(&store));
        assert_eq!(fs::read(&store).unwrap(), good);
    }
    use serde_json::json;

    fn test_text_replacement(
        from: &str,
        to: &str,
        case_sensitive: bool,
        is_regex: bool,
    ) -> TextReplacement {
        TextReplacement {
            id: "test".to_string(),
            from: from.to_string(),
            to: to.to_string(),
            enabled: true,
            case_sensitive,
            is_regex,
        }
    }

    #[test]
    fn text_replacement_escape_helper_handles_valid_sequences() {
        let cases = [
            (r"\n", "\n"),
            (r"\r", "\r"),
            (r"\r\n", "\r\n"),
            (r"\t", "\t"),
            (r"\\", "\\"),
            (r"\d\s\b\q", r"\d\s\b\q"),
            ("\n\r\n\t", "\n\r\n\t"),
            ("Привет 🙂", "Привет 🙂"),
            (r"\u{200D}", "\u{200D}"),
            (r"\u{1F642}", "🙂"),
        ];

        for (input, expected) in cases {
            assert_eq!(
                process_text_replacement_escapes(input),
                expected,
                "{:?}",
                input
            );
        }
    }

    #[test]
    fn text_replacement_malformed_unicode_escapes_remain_literal() {
        let malformed = [
            r"\u{}",
            r"\u{41G}",
            r"\u{1234567}",
            r"\u{41",
            r"\u41",
            r"\u{D800}",
            r"\u{110000}",
            r"\u{41\n}",
            r"\u{41\t",
        ];

        for candidate in malformed {
            let input = format!("prefix<{}>suffix", candidate);
            assert_eq!(
                process_text_replacement_escapes(&input),
                input,
                "{:?}",
                candidate
            );
        }

        let closed_with_external_suffix = format!("{}{}", r"\u{41G}", r"\n");
        assert_eq!(
            process_text_replacement_escapes(&closed_with_external_suffix),
            format!("{}\n", r"\u{41G}")
        );
    }

    #[test]
    fn text_replacement_literal_mode_handles_escapes_and_order() {
        let escaped = test_text_replacement(r"\n\t\\", r"\t\n\\", true, false);
        assert_eq!(escaped.apply("\n\t\\"), "\t\n\\");

        let case_insensitive = test_text_replacement("hello", "$1 $$", false, false);
        assert_eq!(case_insensitive.apply("HELLO"), "$1 $$");

        let delete = test_text_replacement("x", "", true, false);
        assert_eq!(delete.apply("xoxo"), "oo");

        let empty_from = test_text_replacement("", "x", true, false);
        assert_eq!(empty_from.apply("abc"), "abc");

        let ordered = vec![
            test_text_replacement("a", "b", true, false),
            test_text_replacement("b", "c", true, false),
        ];
        assert_eq!(apply_text_replacements("a", &ordered), "c");
    }

    #[test]
    fn text_replacement_regex_mode_preserves_patterns_and_expands_captures() {
        let captures = test_text_replacement(
            r"(?P<word>\b\w+\b)\s-(\d+)",
            "${word}:$1:$2:$$",
            true,
            true,
        );
        assert_eq!(captures.apply("foo -42"), "foo:foo:42:$");

        let unicode_pattern = test_text_replacement(r"\u{1F642}", "X", true, true);
        assert_eq!(unicode_pattern.apply("🙂"), "X");
    }

    #[test]
    fn recognizes_malformed_settings_store_documents() {
        assert!(parse_settings_store_document(br#"{"#).is_err());
        assert!(parse_settings_store_document(br#"[]"#).is_err());
        assert!(parse_settings_store_document(br#"{"settings": {}}"#).is_ok());
    }

    #[test]
    fn vad_backend_defaults_to_silero_when_missing() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value.as_object_mut().unwrap().remove("vad_backend");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.vad_backend, VadBackend::Silero);

        let earshot: AppSettings = serde_json::from_value({
            let mut value = serde_json::to_value(get_default_settings()).unwrap();
            value["vad_backend"] = json!("earshot");
            value
        })
        .unwrap();
        assert_eq!(earshot.vad_backend, VadBackend::Earshot);
    }

    #[test]
    fn never_launch_webview_is_opt_in_for_existing_settings() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("never_launch_webview");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!settings.never_launch_webview);
    }

    #[test]
    fn unload_webview_on_close_is_opt_in_for_existing_settings() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("unload_webview_on_close");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!settings.unload_webview_on_close);
    }

    #[test]
    fn speech_only_tray_action_is_opt_in_for_existing_settings() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("show_speech_only_mode_in_tray");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!settings.show_speech_only_mode_in_tray);
    }

    #[test]
    fn older_settings_deserialize_with_safe_gemini_defaults() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        let object = value.as_object_mut().unwrap();
        for key in [
            "gemini_language_code",
            "gemini_custom_vocabulary",
            "gemini_live_mode",
            "gemini_file_mode",
            "gemini_file_diarization",
        ] {
            object.remove(key);
        }

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.gemini_language_code, "auto");
        assert!(settings.gemini_custom_vocabulary.is_empty());
        assert_eq!(settings.gemini_live_mode, GeminiTranscriptionMode::Smart);
        assert_eq!(settings.gemini_file_mode, GeminiTranscriptionMode::Smart);
        assert!(!settings.gemini_file_diarization);
    }

    #[test]
    fn workflow_specific_stt_selections_and_file_config_survive_round_trip() {
        let mut settings = get_default_settings();
        let file_selection = SttModelSelection {
            provider: TranscriptionProvider::RemoteOpenAiCompatible,
            model_id: "gemini-3.5-transcribe".to_string(),
            provider_preset: crate::url_security::REMOTE_STT_PRESET_GOOGLE.to_string(),
        };
        let file_config = FileTranscriptionModelConfig {
            profile_snapshot: None,
            chunking_mode: FileTranscriptionChunkingMode::Custom,
            chunking_max_minutes: 1.25,
            soniox_language_hints: vec!["en".to_string(), "ru".to_string()],
            soniox_enable_speaker_diarization: false,
            soniox_enable_language_identification: true,
            deepgram_diarize: true,
            deepgram_multichannel: true,
            gemini_mode: GeminiTranscriptionMode::Verbatim,
            gemini_diarization: true,
        };
        let config_key = stt_model_selection_key(&file_selection);
        settings.file_transcription_model_selection = Some(file_selection.clone());
        settings
            .file_transcription_model_configs
            .insert(config_key.clone(), file_config);
        settings.live_sound_model_selection = Some(SttModelSelection {
            provider: TranscriptionProvider::RemoteDeepgram,
            model_id: "nova-3".to_string(),
            provider_preset: String::new(),
        });
        settings.live_sound_gemini_mode = Some(GeminiTranscriptionMode::Verbatim);

        let serialized = serde_json::to_string(&settings).unwrap();
        let restored: AppSettings = serde_json::from_str(&serialized).unwrap();
        let restored_config = restored
            .file_transcription_model_configs
            .get(&config_key)
            .unwrap();

        assert_eq!(restored.file_transcription_model_selection, Some(file_selection));
        assert_eq!(restored_config.chunking_mode, FileTranscriptionChunkingMode::Custom);
        assert_eq!(restored_config.chunking_max_minutes, 1.25);
        assert_eq!(restored_config.gemini_mode, GeminiTranscriptionMode::Verbatim);
        assert!(restored_config.gemini_diarization);
        assert_eq!(
            restored.live_sound_model_selection.unwrap().model_id,
            "nova-3"
        );
        assert_eq!(
            restored.live_sound_gemini_mode,
            Some(GeminiTranscriptionMode::Verbatim)
        );
    }

    #[test]
    fn file_model_compatibility_rejects_live_only_models() {
        let selection = |provider, preset: &str, model: &str| SttModelSelection {
            provider,
            provider_preset: preset.to_string(),
            model_id: model.to_string(),
        };
        for supported in [
            selection(TranscriptionProvider::Local, "", "whisper-large-v3-turbo"),
            selection(TranscriptionProvider::RemoteDeepgram, "", "nova-3"),
            selection(TranscriptionProvider::RemoteSoniox, "", "stt-async-v6"),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "google",
                "gemini-3.5-transcribe",
            ),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "elevenlabs",
                "scribe_v3",
            ),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "elevenlabs",
                "scribe_v3_live",
            ),
        ] {
            assert!(stt_model_selection_supports_file(&supported));
        }

        for unsupported in [
            selection(TranscriptionProvider::Local, "", ""),
            selection(TranscriptionProvider::RemoteSoniox, "", "stt-rt-v6"),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "vercel",
                "google/gemini-3.5-transcribe-live",
            ),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "custom",
                "vendor-live-transcribe-model",
            ),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "openai",
                "gpt-realtime",
            ),
            selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "elevenlabs",
                "scribe_v2_live",
            ),
        ] {
            assert!(!stt_model_selection_supports_file(&unsupported));
        }

        let mut settings = get_default_settings();
        apply_stt_model_selection(
            &mut settings,
            &selection(
                TranscriptionProvider::RemoteOpenAiCompatible,
                "elevenlabs",
                "scribe_v3_live",
            ),
        )
        .unwrap();
        assert_eq!(settings.remote_stt.provider_preset, "elevenlabs");
        assert_eq!(settings.remote_stt.model_id, "scribe_v3_live");
        assert_eq!(settings.remote_stt.base_url, "https://api.elevenlabs.io/v1");
        assert!(!settings.remote_stt.allow_insecure_http);
    }

    /// Finding 9: an invalid selection leaves every setting unchanged, so a
    /// failed per-binding override never switches the provider halfway.
    #[test]
    fn invalid_stt_model_selection_changes_nothing() {
        let selection = |provider, preset: &str, model: &str| SttModelSelection {
            provider,
            provider_preset: preset.to_string(),
            model_id: model.to_string(),
        };
        let mut settings = get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteSoniox;
        settings.remote_stt.provider_preset = "groq".to_string();
        let before = serde_json::to_value(&settings).unwrap();

        for invalid in [
            selection(TranscriptionProvider::RemoteOpenAiCompatible, "custom", "vendor-model"),
            selection(TranscriptionProvider::RemoteOpenAiCompatible, "no-such-preset", "m"),
            selection(TranscriptionProvider::RemoteOpenAiCompatible, "", "m"),
            selection(TranscriptionProvider::Local, "", "  "),
        ] {
            assert!(apply_stt_model_selection(&mut settings, &invalid).is_err());
            assert_eq!(serde_json::to_value(&settings).unwrap(), before);
        }
    }

    #[test]
    fn transcription_text_logging_defaults_to_off_when_missing() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("log_transcription_text");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!settings.log_transcription_text);
    }

    #[test]
    fn whisper_gpu_device_deserializes_stable_and_legacy_values() {
        #[derive(serde::Deserialize)]
        struct WhisperDeviceFixture {
            #[serde(
                default = "default_whisper_gpu_device",
                deserialize_with = "deserialize_whisper_gpu_device"
            )]
            whisper_gpu_device: Option<String>,
        }

        let missing: WhisperDeviceFixture = serde_json::from_value(json!({})).unwrap();
        assert_eq!(missing.whisper_gpu_device, None);

        let null: WhisperDeviceFixture =
            serde_json::from_value(json!({ "whisper_gpu_device": null })).unwrap();
        assert_eq!(null.whisper_gpu_device, None);

        let legacy: WhisperDeviceFixture =
            serde_json::from_value(json!({ "whisper_gpu_device": 3 })).unwrap();
        assert_eq!(legacy.whisper_gpu_device, None);

        let stable: WhisperDeviceFixture = serde_json::from_value(json!({
            "whisper_gpu_device": "[\"vulkan\",\"id\",\"0000:01:00.0\"]"
        }))
        .unwrap();
        assert_eq!(
            stable.whisper_gpu_device.as_deref(),
            Some("[\"vulkan\",\"id\",\"0000:01:00.0\"]")
        );

        assert!(serde_json::from_value::<WhisperDeviceFixture>(json!({
            "whisper_gpu_device": { "kind": "vulkan" }
        }))
        .is_err());
    }

    #[test]
    fn repairs_numeric_whisper_gpu_device_in_complete_settings_document() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["whisper_accelerator"] = json!("auto");
        value["whisper_gpu_device"] = json!(3);

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert_eq!(settings.whisper_gpu_device, None);
        assert_eq!(
            settings.whisper_accelerator,
            WhisperAcceleratorSetting::Auto
        );
    }

    #[test]
    fn list_items_merge_against_the_default_with_the_same_id() {
        let defaults = json!([
            { "id": "openai", "models_endpoint": "/models" },
            { "id": "apple", "models_endpoint": null },
        ]);
        let current = json!([{ "id": "apple", "models_endpoint": null }]);

        assert_eq!(merge_json_with_defaults(&defaults, &current), current);
    }

    #[test]
    fn preserves_null_and_stable_whisper_gpu_device_without_repair() {
        let mut null_value = serde_json::to_value(get_default_settings()).unwrap();
        null_value["whisper_accelerator"] = json!("auto");
        null_value["whisper_gpu_device"] = Value::Null;

        let (null_settings, null_repaired) =
            deserialize_settings_value_with_repair(&null_value);

        assert!(!null_repaired);
        assert_eq!(null_settings.whisper_gpu_device, None);

        let stable_id = "[\"vulkan\",\"id\",\"0000:01:00.0\"]";
        let mut stable_value = serde_json::to_value(get_default_settings()).unwrap();
        stable_value["whisper_accelerator"] = json!("gpu");
        stable_value["whisper_gpu_device"] = json!(stable_id);

        let (stable_settings, stable_repaired) =
            deserialize_settings_value_with_repair(&stable_value);

        assert!(!stable_repaired);
        assert_eq!(
            stable_settings.whisper_gpu_device.as_deref(),
            Some(stable_id)
        );
    }

    #[test]
    fn normalizes_whisper_gpu_without_exact_device_to_auto() {
        let mut settings = get_default_settings();
        settings.whisper_accelerator = WhisperAcceleratorSetting::Gpu;
        settings.whisper_gpu_device = None;

        assert!(normalize_whisper_accelerator(&mut settings));
        assert_eq!(
            settings.whisper_accelerator,
            WhisperAcceleratorSetting::Auto
        );
    }

    #[test]
    fn preserves_whisper_gpu_with_stable_device_identity() {
        let mut settings = get_default_settings();
        settings.whisper_accelerator = WhisperAcceleratorSetting::Gpu;
        settings.whisper_gpu_device = Some("[\"vulkan\",\"id\",\"0000:01:00.0\"]".into());

        assert!(!normalize_whisper_accelerator(&mut settings));
        assert_eq!(settings.whisper_accelerator, WhisperAcceleratorSetting::Gpu);
    }

    #[test]
    fn repairs_invalid_native_overlay_appearance_without_resetting_preferences() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["low_memory_overlay_design"] = json!("unknown_design");
        value["low_memory_overlay_color"] = json!("#nothex");
        value["low_memory_overlay_in_normal_mode"] = json!(true);

        let (mut settings, repaired) = deserialize_settings_value_with_repair(&value);
        assert!(repaired);
        assert!(repair_runtime_settings(&mut settings));
        assert_eq!(settings.low_memory_overlay_design, LowMemoryOverlayDesign::default());
        assert!(settings.low_memory_overlay_color.is_empty());
        assert!(settings.low_memory_overlay_in_normal_mode);
        assert!(LowMemoryOverlayDesign::from_key("unknown_design").is_none());
    }

    #[test]
    fn repairs_only_invalid_deserialized_portion() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["selected_model"] = json!("keep-me");
        value["remote_stt"]["debug_mode"] = json!("definitely_invalid");

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert_eq!(settings.selected_model, "keep-me");
        assert_eq!(settings.remote_stt.debug_mode, RemoteSttDebugMode::Normal);
    }

    #[test]
    fn repairs_legacy_preview_auto_flush_alias_duplicates_without_resetting_settings() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["selected_model"] = json!("keep-me");
        value["local_preview_auto_flush_enabled"] = json!(false);
        value["soniox_live_preview_local_auto_flush_enabled"] = json!(true);
        value["local_preview_auto_flush_interval_ms"] = json!(1234);
        value["soniox_live_preview_local_auto_flush_interval_ms"] = json!(5678);
        value["local_preview_auto_flush_overlap_ms"] = json!(123);
        value["soniox_live_preview_local_auto_flush_overlap_ms"] = json!(456);

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert_eq!(settings.selected_model, "keep-me");
        assert!(!settings.local_preview_auto_flush_enabled);
        assert_eq!(settings.local_preview_auto_flush_interval_ms, 1234);
        assert_eq!(settings.local_preview_auto_flush_overlap_ms, 123);
    }

    #[test]
    fn repairs_legacy_preview_auto_flush_aliases_without_losing_values() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["selected_model"] = json!("keep-me");
        value
            .as_object_mut()
            .unwrap()
            .remove("local_preview_auto_flush_enabled");
        value
            .as_object_mut()
            .unwrap()
            .remove("local_preview_auto_flush_interval_ms");
        value
            .as_object_mut()
            .unwrap()
            .remove("local_preview_auto_flush_overlap_ms");
        value["soniox_live_preview_local_auto_flush_enabled"] = json!(false);
        value["soniox_live_preview_local_auto_flush_interval_ms"] = json!(2345);
        value["soniox_live_preview_local_auto_flush_overlap_ms"] = json!(321);

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert_eq!(settings.selected_model, "keep-me");
        assert!(!settings.local_preview_auto_flush_enabled);
        assert_eq!(settings.local_preview_auto_flush_interval_ms, 2345);
        assert_eq!(settings.local_preview_auto_flush_overlap_ms, 321);
    }

    #[test]
    fn shortcut_hold_threshold_defaults_to_300_and_bounds_custom_values() {
        let mut settings = get_default_settings();
        assert_eq!(settings.shortcut_hold_threshold_ms, 300);
        for (value, expected) in [(0, 50), (175, 175), (1001, 1000)] {
            settings.shortcut_hold_threshold_ms = value;
            repair_runtime_settings(&mut settings);
            assert_eq!(settings.shortcut_hold_threshold_ms, expected);
        }
    }

    #[test]
    fn repairs_invalid_soniox_context_portion_only() {
        let mut settings = get_default_settings();
        settings.selected_model = "keep-me".to_string();
        settings.soniox_context_general_json = "{".to_string();
        settings.soniox_context_text = "hello".to_string();
        settings.soniox_context_terms = vec!["term".to_string()];

        let repaired = repair_runtime_settings(&mut settings);

        assert!(repaired);
        assert_eq!(settings.selected_model, "keep-me");
        assert_eq!(settings.soniox_context_general_json, "");
        assert_eq!(settings.soniox_context_text, "");
        assert!(settings.soniox_context_terms.is_empty());
    }

    #[test]
    fn older_settings_without_tts_receive_safe_tts_defaults() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["selected_model"] = json!("keep-existing-model");
        value.as_object_mut().unwrap().remove("tts");

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert_eq!(settings.selected_model, "keep-existing-model");
        assert!(settings.tts.enabled);
        assert_eq!(settings.tts.provider, TtsProvider::Soniox);
        assert_eq!(settings.tts.retry_count, 3);
        assert_eq!(settings.tts.output_format, TtsOutputFormat::Mp3);
        assert_eq!(settings.tts.mp3_bitrate_kbps, 256);
        assert_eq!(settings.tts.opus_bitrate_kbps, 80);
        assert!(!settings.tts.watch_folder_enabled);
        assert!(!settings.tts.watch_recursive);
        assert!(!settings.tts.interactive_history_enabled);
        assert_eq!(settings.tts.interactive_history_max_entries, 100);
        assert_eq!(settings.tts.interactive_history_max_storage_mb, 1_024);
        assert!(!settings.tts.file_history_enabled);
        assert_eq!(settings.tts.file_history_max_entries, 100);
        assert_eq!(settings.tts.file_history_max_storage_mb, 1_024);
        assert!(settings.tts.synthesis_presets.is_empty());
        assert!(settings.tts.interactive_synthesis.models.is_empty());
        assert!(settings.tts.file_synthesis.models.is_empty());
    }

    #[test]
    fn partial_tts_settings_preserve_values_and_default_new_fields() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        value["tts"] = json!({
            "enabled": false,
            "provider": "deepgram",
            "deepgram_model": "custom-aura-model"
        });

        let (settings, repaired) = deserialize_settings_value_with_repair(&value);

        assert!(repaired);
        assert!(!settings.tts.enabled);
        assert_eq!(settings.tts.provider, TtsProvider::Deepgram);
        assert_eq!(settings.tts.deepgram_model, "custom-aura-model");
        assert_eq!(settings.tts.retry_count, 3);
        assert_eq!(settings.tts.output_format, TtsOutputFormat::Mp3);
        assert_eq!(settings.tts.mp3_bitrate_kbps, 256);
        assert_eq!(settings.tts.opus_bitrate_kbps, 80);
        assert!(!settings.tts.interactive_history_enabled);
        assert_eq!(settings.tts.interactive_history_max_entries, 100);
        assert_eq!(settings.tts.interactive_history_max_storage_mb, 1_024);
        assert!(!settings.tts.file_history_enabled);
        assert_eq!(settings.tts.file_history_max_entries, 100);
        assert_eq!(settings.tts.file_history_max_storage_mb, 1_024);
        assert!(settings.tts.synthesis_presets.is_empty());
        assert!(settings.tts.interactive_synthesis.models.is_empty());
        assert!(settings.tts.file_synthesis.models.is_empty());
    }

    #[test]
    fn debug_output_redacts_all_stored_secrets() {
        let mut settings = get_default_settings();
        settings
            .post_process_api_keys
            .insert("openai".to_string(), "sk-proj-secret-key-12345".to_string());
        settings.ai_replace_api_keys.insert(
            "anthropic".to_string(),
            "sk-ant-secret-key-67890".to_string(),
        );
        settings
            .voice_command_api_keys
            .insert("groq".to_string(), "gsk_secret_key_24680".to_string());
        settings.connector_password = "connector-secret-password".into();
        settings.connector_pending_password = Some("connector-pending-secret".to_string()).into();

        let debug_output = format!("{:?}", settings);

        assert!(!debug_output.contains("sk-proj-secret-key-12345"));
        assert!(!debug_output.contains("sk-ant-secret-key-67890"));
        assert!(!debug_output.contains("gsk_secret_key_24680"));
        assert!(!debug_output.contains("connector-secret-password"));
        assert!(!debug_output.contains("connector-pending-secret"));
        assert!(debug_output.contains("[REDACTED]"));
    }

    #[test]
    fn secret_map_debug_redacts_values() {
        let map = SecretMap(HashMap::from([("key".into(), "secret".into())]));
        let out = format!("{:?}", map);

        assert!(!out.contains("secret"));
        assert!(out.contains("[REDACTED]"));
    }

    #[test]
    fn secret_string_debug_redacts_values() {
        let secret = SecretString::from("secret");
        let pending = SecretOptionString::from(Some("secret".to_string()));

        let secret_out = format!("{:?}", secret);
        let pending_out = format!("{:?}", pending);

        assert!(!secret_out.contains("secret"));
        assert!(!pending_out.contains("secret"));
        assert!(secret_out.contains("[REDACTED]"));
        assert!(pending_out.contains("[REDACTED]"));
    }

    #[test]
    fn dictation_word_counter_uses_whitespace_boundaries() {
        assert_eq!(count_dictation_words(" one  two\nthree\t"), 3);
        assert_eq!(count_dictation_words(""), 0);
        assert_eq!(count_dictation_words("   "), 0);
    }

    #[test]
    fn post_process_skip_short_defaults_and_clamping() {
        let defaults = get_default_settings();
        assert!(!defaults.post_process_skip_short_enabled);
        assert_eq!(
            defaults.post_process_skip_short_min_words,
            POST_PROCESS_SKIP_SHORT_MIN_WORDS_DEFAULT
        );
        assert_eq!(clamp_post_process_skip_short_min_words(0), 1);
        assert_eq!(clamp_post_process_skip_short_min_words(1), 1);
        assert_eq!(clamp_post_process_skip_short_min_words(15), 15);
        assert_eq!(clamp_post_process_skip_short_min_words(500), 500);
        assert_eq!(clamp_post_process_skip_short_min_words(999), 500);

        let mut stored = serde_json::to_value(&defaults).unwrap();
        let fields = stored.as_object_mut().unwrap();
        fields.remove("post_process_skip_short_enabled").unwrap();
        fields.remove("post_process_skip_short_min_words").unwrap();
        let parsed: AppSettings = serde_json::from_value(stored).unwrap();
        assert!(!parsed.post_process_skip_short_enabled);
        assert_eq!(parsed.post_process_skip_short_min_words, 15);
    }

    #[test]
    fn dictation_character_counter_counts_unicode_scalars() {
        assert_eq!(count_dictation_characters("abc"), 3);
        assert_eq!(count_dictation_characters("åβ🙂"), 3);
    }

    #[test]
    fn dictation_stats_are_clamped_to_safe_javascript_limit() {
        assert_eq!(
            clamp_dictation_stats_count(u64::MAX),
            MAX_DICTATION_STATS_COUNT
        );
        assert_eq!(
            add_dictation_stats_count(MAX_DICTATION_STATS_COUNT - 10, 50),
            MAX_DICTATION_STATS_COUNT
        );
    }

    #[test]
    fn tts_provider_capabilities_and_windows_wire_id_are_stable() {
        assert_eq!(
            serde_json::to_string(&TtsProvider::Windows).unwrap(),
            "\"windows\""
        );
        assert!(!TtsProvider::Windows.requires_api_key());
        assert!(!TtsProvider::Windows.requires_paid_confirmation());
        assert!(TtsProvider::Windows.is_local_or_system());
        assert!(!TtsProvider::Windows.supports_downloadable_local_runtime());
        assert!(!TtsProvider::Windows.supports_instructions(""));
        assert!(TtsProvider::OpenAiCompatible.requires_api_key());
        assert!(!TtsProvider::OpenAiCompatible.requires_paid_confirmation());
        assert!(TtsProvider::OpenAi.supports_instructions("gpt-4o-mini-tts"));
        assert!(!TtsProvider::OpenAi.supports_instructions("tts-1"));
        assert!(TtsProvider::LocalKokoro.supports_downloadable_local_runtime());
        assert_eq!(TtsProvider::LocalKokoro.as_str(), "local_kokoro");
        assert_eq!(
            serde_json::to_string(&TtsProvider::Edge).unwrap(),
            "\"edge\""
        );
        assert!(!TtsProvider::Edge.requires_api_key());
        assert!(!TtsProvider::Edge.requires_paid_confirmation());
        assert!(!TtsProvider::Edge.is_local_or_system());
        assert_eq!(TtsSettings::default().playback_pitch, 1.0);
        assert_eq!(
            TtsSettings::default().playback_effect,
            TtsPlaybackEffect::None
        );
        assert!(TtsSettings::default().overlay_auto_hide_enabled);
        assert_eq!(TtsSettings::default().overlay_auto_hide_delay_seconds, 2);
    }

    #[test]
    fn tts_provider_defaults_match_documented_working_choices() {
        let settings = TtsSettings::default();
        assert_eq!(settings.provider, TtsProvider::Soniox);
        assert_eq!(settings.soniox_model, "tts-rt-v2");
        assert_eq!(settings.soniox_language, "en");
        assert_eq!(settings.soniox_voice, "Maya");
        assert_eq!(settings.deepgram_model, "flux-kit-en");
        assert_eq!(settings.openai_model, "gpt-4o-mini-tts");
        assert_eq!(settings.openai_voice, "marin");
        assert_eq!(settings.murf_model, "falcon-2.1");
        assert_eq!(settings.murf_voice, "Gordon");
        assert_eq!(settings.elevenlabs_model, "eleven_flash_v2_5");
        assert_eq!(settings.elevenlabs_voice, "JBFqnCBsd6RMkjVDRZzb");
        assert_eq!(settings.cartesia_model, "sonic-3.6");
        assert_eq!(
            settings.cartesia_voice,
            "f786b574-daa5-4673-aa0c-cbe3e8534c02"
        );
        assert_eq!(settings.cartesia_volume, 1.0);
        assert_eq!(settings.edge_voice, "en-US-AriaNeural");
        assert_eq!(settings.edge_voice_language, "en-US");
        assert_eq!(settings.local_qwen_voice, "Ryan");
        assert_eq!(settings.local_qwen_language, "Auto");
        assert_eq!(settings.local_kokoro_voice, "af_maple");
        assert_eq!(settings.local_kokoro_language, "English");
        assert_eq!(settings.speed, 1.0);
    }

    #[test]
    fn openai_compatible_model_identity_includes_normalized_endpoint() {
        let mut settings = TtsSettings::default();
        settings.provider = TtsProvider::OpenAiCompatible;
        settings.openai_compatible_model = "tts-1".to_string();
        settings.openai_compatible_base_url = "localhost:8000/v1/".to_string();
        let localhost =
            TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);

        settings.openai_compatible_base_url = "http://localhost:8000/v1".to_string();
        let normalized_localhost =
            TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);

        settings.openai_compatible_base_url = "https://vendor.example/v1".to_string();
        let vendor = TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);

        assert_eq!(localhost.model_key(), normalized_localhost.model_key());
        assert_ne!(localhost.model_key(), vendor.model_key());
        assert_eq!(
            localhost.model_key(),
            "openai_compatible:24:http://localhost:8000/v1:tts-1"
        );
    }

    #[test]
    fn openai_compatible_scope_migrates_legacy_model_key_and_memories() {
        let mut settings = TtsSettings::default();
        settings.provider = TtsProvider::OpenAiCompatible;
        settings.openai_compatible_model = "tts-1".to_string();
        settings.openai_compatible_base_url = "http://localhost:8000/v1".to_string();
        let config = TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);
        let legacy_key = legacy_tts_model_key(config.provider, &config.model);
        let expected_key = config.model_key();
        let mut scope = TtsScopeSynthesisSettings {
            active_model_key: legacy_key.clone(),
            models: vec![TtsModelSynthesisSettings {
                model_key: legacy_key.clone(),
                config,
            }],
            active_models_by_provider: vec![TtsProviderModelSelection {
                provider: TtsProvider::OpenAiCompatible,
                model_key: legacy_key,
            }],
            ..Default::default()
        };

        scope.normalize_provider_memories();

        assert_eq!(scope.models[0].model_key, expected_key);
        assert_eq!(scope.active_model_key, expected_key);
        assert_eq!(scope.active_models_by_provider[0].model_key, expected_key);
    }

    #[test]
    fn openai_compatible_scope_keeps_same_model_on_different_endpoints() {
        let mut settings = TtsSettings::default();
        settings.provider = TtsProvider::OpenAiCompatible;
        settings.openai_compatible_model = "tts-1".to_string();
        settings.openai_compatible_base_url = "http://localhost:8000/v1".to_string();
        let localhost =
            TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);

        settings.openai_compatible_base_url = "https://vendor.example/v1".to_string();
        let vendor = TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);

        let mut scope = TtsScopeSynthesisSettings::default();
        scope.upsert(localhost.clone());
        scope.upsert(vendor.clone());

        assert_eq!(scope.models.len(), 2);
        assert!(scope
            .models
            .iter()
            .any(|entry| entry.model_key == localhost.model_key()));
        assert!(scope
            .models
            .iter()
            .any(|entry| entry.model_key == vendor.model_key()));
        assert_eq!(scope.active_model_key, vendor.model_key());
    }

    #[test]
    fn built_in_tts_synthesis_preset_catalog_is_complete_and_unique() {
        let presets = default_tts_synthesis_presets();
        let ids = presets
            .iter()
            .map(|preset| preset.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        let names = presets
            .iter()
            .map(|preset| preset.name.trim().to_lowercase())
            .collect::<std::collections::HashSet<_>>();

        assert_eq!(ids.len(), presets.len());
        assert_eq!(names.len(), presets.len());

        for provider in [
            TtsProvider::Soniox,
            TtsProvider::Deepgram,
            TtsProvider::OpenAi,
            TtsProvider::Murf,
            TtsProvider::ElevenLabs,
            TtsProvider::Cartesia,
            TtsProvider::OpenAiCompatible,
            TtsProvider::Edge,
            TtsProvider::LocalQwen,
            TtsProvider::LocalKokoro,
            TtsProvider::Windows,
        ] {
            assert!(
                presets
                    .iter()
                    .any(|preset| preset.config.provider == provider),
                "missing built-in TTS preset for {}",
                provider.as_str()
            );
        }
    }

    #[test]
    fn built_in_tts_synthesis_presets_seed_once_and_stay_deleted() {
        let mut settings = get_default_settings();
        assert!(settings.tts.synthesis_presets.is_empty());
        assert_eq!(settings.tts.synthesis_presets_seed_version, 0);

        assert!(ensure_default_tts_synthesis_presets(&mut settings));
        assert_eq!(
            settings.tts.synthesis_presets.len(),
            default_tts_synthesis_presets().len()
        );
        assert_eq!(
            settings.tts.synthesis_presets_seed_version,
            DEFAULT_TTS_SYNTHESIS_PRESET_SEED_VERSION
        );

        let edge_aria = settings
            .tts
            .synthesis_presets
            .iter_mut()
            .find(|preset| preset.id == "builtin_tts_edge_aria")
            .unwrap();
        edge_aria.name = "Edge TTS — Aria".to_string();
        assert!(ensure_default_tts_synthesis_presets(&mut settings));
        assert_eq!(
            settings
                .tts
                .synthesis_presets
                .iter()
                .find(|preset| preset.id == "builtin_tts_edge_aria")
                .map(|preset| preset.name.as_str()),
            Some("Microsoft Read Aloud (unofficial) — Aria")
        );

        settings
            .tts
            .synthesis_presets
            .retain(|preset| !preset.id.starts_with("builtin_tts_"));
        assert!(settings.tts.synthesis_presets.is_empty());
        assert!(!ensure_default_tts_synthesis_presets(&mut settings));
        assert!(settings.tts.synthesis_presets.is_empty());
    }

    #[test]
    fn older_preset_seed_adds_only_later_provider_presets() {
        let mut settings = get_default_settings();
        assert!(ensure_default_tts_synthesis_presets(&mut settings));
        settings
            .tts
            .synthesis_presets
            .retain(|preset| !matches!(preset.config.provider, TtsProvider::Murf | TtsProvider::ElevenLabs | TtsProvider::Cartesia));
        settings
            .tts
            .synthesis_presets
            .retain(|preset| preset.id != "builtin_tts_edge_aria");
        settings
            .tts
            .synthesis_presets
            .retain(|preset| preset.id != "builtin_tts_deepgram_flux_kit");
        let presets_before_upgrade = settings.tts.synthesis_presets.len();
        settings.tts.synthesis_presets_seed_version = 1;
        let later_preset_ids = [
            "builtin_tts_murf_falcon2",
            "builtin_tts_murf_gen2_natural",
            "builtin_tts_elevenlabs_multilingual_v2",
            "builtin_tts_elevenlabs_v3_expressive",
            "builtin_tts_cartesia_sonic_3_5",
            "builtin_tts_elevenlabs_flash_v2_5",
            "builtin_tts_deepgram_flux_kit",
        ];

        assert!(ensure_default_tts_synthesis_presets(&mut settings));
        assert_eq!(
            settings.tts.synthesis_presets.len(),
            presets_before_upgrade + later_preset_ids.len()
        );
        assert!(!settings
            .tts
            .synthesis_presets
            .iter()
            .any(|preset| preset.id == "builtin_tts_edge_aria"));
        for preset_id in later_preset_ids {
            assert!(settings
                .tts
                .synthesis_presets
                .iter()
                .any(|preset| preset.id == preset_id));
        }
        assert_eq!(
            settings
                .tts
                .synthesis_presets
                .iter()
                .filter(|preset| matches!(
                    preset.config.provider,
                    TtsProvider::Murf | TtsProvider::ElevenLabs | TtsProvider::Cartesia
                ))
                .count(),
            6
        );
    }

    #[test]
    fn first_provider_selection_loads_recommended_preset_then_restores_edits() {
        let mut app_settings = get_default_settings();
        assert!(ensure_default_tts_synthesis_presets(&mut app_settings));
        let settings = &mut app_settings.tts;
        settings.ensure_synthesis_scopes();

        settings
            .select_scope_provider(TtsOperationScope::Interactive, TtsProvider::Murf)
            .unwrap();
        assert_eq!(settings.provider, TtsProvider::Murf);
        assert_eq!(settings.murf_model, "falcon-2.1");
        assert_eq!(
            settings.interactive_synthesis.selected_preset_id,
            "builtin_tts_murf_falcon2"
        );

        settings.murf_rate = 12;
        let edited = settings.clone();
        settings.capture_scope_settings(TtsOperationScope::Interactive, &edited);
        settings
            .select_scope_provider(TtsOperationScope::Interactive, TtsProvider::Soniox)
            .unwrap();
        settings
            .select_scope_provider(TtsOperationScope::Interactive, TtsProvider::Murf)
            .unwrap();

        assert_eq!(settings.murf_rate, 12);
        assert!(settings.interactive_synthesis.selected_preset_id.is_empty());
    }

    #[test]
    fn provider_recommended_interactive_chunk_targets_are_selected_by_default() {
        let mut app_settings = get_default_settings();
        assert!(ensure_default_tts_synthesis_presets(&mut app_settings));
        let settings = &mut app_settings.tts;
        settings.ensure_synthesis_scopes();

        settings
            .select_scope_provider(TtsOperationScope::Interactive, TtsProvider::Deepgram)
            .unwrap();
        assert_eq!(
            settings.interactive_target_chars,
            DEEPGRAM_RECOMMENDED_INTERACTIVE_TARGET_CHARS
        );

        settings
            .select_scope_provider(
                TtsOperationScope::Interactive,
                TtsProvider::ElevenLabs,
            )
            .unwrap();
        assert_eq!(settings.elevenlabs_model, "eleven_flash_v2_5");
        assert_eq!(
            settings.interactive_target_chars,
            ELEVENLABS_RECOMMENDED_INTERACTIVE_TARGET_CHARS
        );

        settings
            .select_scope_provider(TtsOperationScope::File, TtsProvider::ElevenLabs)
            .unwrap();
        assert_eq!(settings.elevenlabs_model, "eleven_multilingual_v2");
        assert_eq!(settings.file_target_chars, default_tts_file_target_chars());
    }

    #[test]
    fn chosen_tts_chunk_size_survives_loading() {
        let chosen = default_tts_interactive_target_chars();
        let mut settings = get_default_settings();
        repair_runtime_settings(&mut settings);
        settings
            .tts
            .select_scope_provider(TtsOperationScope::Interactive, TtsProvider::Deepgram)
            .unwrap();
        settings.tts.file_target_chars = chosen;
        settings
            .tts
            .load_synthesis_preset(TtsOperationScope::File, "builtin_tts_soniox_maya")
            .unwrap();
        settings.tts.interactive_target_chars = chosen;
        let active_model_key = settings.tts.interactive_synthesis.active_model_key.clone();
        settings
            .tts
            .interactive_synthesis
            .models
            .iter_mut()
            .find(|entry| entry.model_key == active_model_key)
            .unwrap()
            .config
            .target_chars = chosen;

        repair_runtime_settings(&mut settings);

        let tts = &settings.tts;
        assert_eq!(tts.interactive_target_chars, chosen);
        assert_eq!(tts.interactive_synthesis.active_config().unwrap().target_chars, chosen);
        assert_eq!(tts.file_target_chars, chosen);
        assert_eq!(tts.file_synthesis.active_config().unwrap().target_chars, chosen);
    }

    #[test]
    fn built_in_file_tts_preset_keeps_the_current_file_chunk_size() {
        let mut settings = get_default_settings();
        assert!(ensure_default_tts_synthesis_presets(&mut settings));
        settings.tts.file_target_chars = 2_400;

        settings
            .tts
            .load_synthesis_preset(TtsOperationScope::File, "builtin_tts_soniox_maya")
            .unwrap();

        let config = settings.tts.file_synthesis.active_config().unwrap();
        assert_eq!(config.provider, TtsProvider::Soniox);
        assert_eq!(config.target_chars, 2_400);
        assert_eq!(
            settings.tts.file_synthesis.selected_preset_id,
            "builtin_tts_soniox_maya"
        );
    }

    #[test]
    fn select_scope_model_coerces_incompatible_legacy_openai_tts1_voice() {
        let mut settings = TtsSettings {
            provider: TtsProvider::OpenAi,
            openai_model: "gpt-4o-mini-tts".to_string(),
            openai_voice: "marin".to_string(),
            ..TtsSettings::default()
        };
        let mini_config =
            TtsSynthesisConfig::from_settings(&settings, TtsOperationScope::Interactive);
        let mut tts1_config = mini_config.clone();
        tts1_config.model = "tts-1".to_string();
        tts1_config.voice = "marin".to_string();
        let mut tts1_hd_config = mini_config.clone();
        tts1_hd_config.model = "tts-1-hd".to_string();
        tts1_hd_config.voice = "cedar".to_string();

        settings.interactive_synthesis.active_model_key = mini_config.model_key();
        settings.interactive_synthesis.models = vec![
            TtsModelSynthesisSettings {
                model_key: mini_config.model_key(),
                config: mini_config,
            },
            TtsModelSynthesisSettings {
                model_key: tts1_config.model_key(),
                config: tts1_config,
            },
        ];
        settings.synthesis_presets.push(TtsSynthesisPreset {
            id: "legacy-tts1-hd".to_string(),
            name: "Legacy HD".to_string(),
            config: tts1_hd_config,
        });

        let tts1_request = TtsSettings {
            provider: TtsProvider::OpenAi,
            openai_model: "tts-1".to_string(),
            openai_voice: "alloy".to_string(),
            ..settings.clone()
        };
        settings.select_scope_model(TtsOperationScope::Interactive, &tts1_request);
        let interactive_tts1 = settings.effective_for_scope(TtsOperationScope::Interactive);
        assert_eq!(interactive_tts1.openai_model, "tts-1");
        assert_eq!(interactive_tts1.openai_voice, "alloy");

        let mini_request = TtsSettings {
            provider: TtsProvider::OpenAi,
            openai_model: "gpt-4o-mini-tts".to_string(),
            ..interactive_tts1
        };
        settings.select_scope_model(TtsOperationScope::Interactive, &mini_request);
        let interactive_mini = settings.effective_for_scope(TtsOperationScope::Interactive);
        assert_eq!(interactive_mini.openai_model, "gpt-4o-mini-tts");
        assert_eq!(interactive_mini.openai_voice, "marin");

        settings
            .load_synthesis_preset(TtsOperationScope::File, "legacy-tts1-hd")
            .expect("legacy tts-1-hd preset should load");
        let file_tts1_hd = settings.effective_for_scope(TtsOperationScope::File);
        assert_eq!(file_tts1_hd.openai_model, "tts-1-hd");
        assert_eq!(file_tts1_hd.openai_voice, "alloy");
    }

    #[test]
    fn old_tts_settings_default_windows_voice_fields() {
        let value = serde_json::json!({
            "enabled": true,
            "provider": "windows"
        });
        let settings: TtsSettings = serde_json::from_value(value).unwrap();
        assert!(settings.windows_voice_id.is_empty());
        assert!(settings.windows_voice_language.is_empty());
    }

    #[test]
    fn live_sound_resolver_maps_legacy_system_to_soniox() {
        let mut settings = get_default_settings();
        // A local global provider must not leak into the Live Sound branch.
        settings.transcription_provider = TranscriptionProvider::Local;

        settings.live_sound_transcription_provider = LiveSoundTranscriptionProvider::System;
        assert_eq!(
            resolve_live_sound_provider(&settings),
            TranscriptionProvider::RemoteSoniox
        );

        settings.live_sound_transcription_provider = LiveSoundTranscriptionProvider::RemoteSoniox;
        assert_eq!(
            resolve_live_sound_provider(&settings),
            TranscriptionProvider::RemoteSoniox
        );

        settings.live_sound_transcription_provider = LiveSoundTranscriptionProvider::RemoteDeepgram;
        assert_eq!(
            resolve_live_sound_provider(&settings),
            TranscriptionProvider::RemoteDeepgram
        );

        settings.live_sound_transcription_provider =
            LiveSoundTranscriptionProvider::RemoteOpenAiCompatible;
        assert_eq!(
            resolve_live_sound_provider(&settings),
            TranscriptionProvider::RemoteOpenAiCompatible
        );
    }

    #[test]
    fn legacy_system_live_sound_provider_value_still_deserializes() {
        let provider: LiveSoundTranscriptionProvider =
            serde_json::from_value(json!("system")).unwrap();
        assert_eq!(provider, LiveSoundTranscriptionProvider::System);
    }

    #[test]
    fn voice_command_model_switches_between_separate_and_inherited_without_losing_override() {
        let mut settings = get_default_settings();
        let provider = settings.post_process_providers.first_mut().unwrap();
        provider.id = "voice-model-regression".to_string();
        let provider_id = provider.id.clone();

        settings.post_process_provider_id = provider_id.clone();
        settings
            .post_process_models
            .insert(provider_id.clone(), "post-model-a".to_string());
        settings
            .voice_command_models
            .insert(provider_id.clone(), "voice-model-b".to_string());

        settings.voice_command_provider_id = Some(provider_id.clone());
        assert_eq!(
            settings
                .llm_config_for(LlmFeature::VoiceCommand)
                .unwrap()
                .model,
            "voice-model-b"
        );

        settings.voice_command_provider_id = None;
        assert_eq!(
            settings
                .llm_config_for(LlmFeature::VoiceCommand)
                .unwrap()
                .model,
            "post-model-a"
        );
        assert_eq!(
            settings.voice_command_models.get(&provider_id).map(String::as_str),
            Some("voice-model-b")
        );

        settings.voice_command_provider_id = Some(provider_id);
        assert_eq!(
            settings
                .llm_config_for(LlmFeature::VoiceCommand)
                .unwrap()
                .model,
            "voice-model-b"
        );
    }

    #[test]
    fn explicit_voice_command_model_falls_back_when_missing_or_empty() {
        let mut settings = get_default_settings();
        let provider = settings.post_process_providers.first_mut().unwrap();
        provider.id = "voice-model-empty-regression".to_string();
        let provider_id = provider.id.clone();

        settings.post_process_provider_id = provider_id.clone();
        settings.voice_command_provider_id = Some(provider_id.clone());
        settings
            .post_process_models
            .insert(provider_id.clone(), "post-model".to_string());

        assert_eq!(
            settings
                .llm_config_for(LlmFeature::VoiceCommand)
                .unwrap()
                .model,
            "post-model"
        );

        settings
            .voice_command_models
            .insert(provider_id, String::new());
        assert_eq!(
            settings
                .llm_config_for(LlmFeature::VoiceCommand)
                .unwrap()
                .model,
            "post-model"
        );
    }

    #[test]
    fn whisper_chunk_length_defaults_and_bounds_allow_up_to_40_seconds() {
        let settings = get_default_settings();
        assert_eq!(settings.whisper_chunk_min_secs, 12);
        assert_eq!(settings.whisper_chunk_max_secs, 28);
        assert_eq!(WHISPER_CHUNK_MIN_SECS_RANGE, 5..=20);
        assert_eq!(WHISPER_CHUNK_MAX_SECS_RANGE, 15..=40);
        assert!(!WHISPER_CHUNK_MAX_SECS_RANGE.contains(&14));
        assert!(WHISPER_CHUNK_MAX_SECS_RANGE.contains(&15));
        assert!(WHISPER_CHUNK_MAX_SECS_RANGE.contains(&28));
        assert!(WHISPER_CHUNK_MAX_SECS_RANGE.contains(&39));
        assert!(WHISPER_CHUNK_MAX_SECS_RANGE.contains(&40));
        assert!(!WHISPER_CHUNK_MAX_SECS_RANGE.contains(&41));
    }

    #[test]
    fn legacy_astra_codex_keep_alive_migrates_to_always_process_mode() {
        let legacy = serde_json::json!({
            "astra_codex_keep_alive": true
        });
        let (migrated, repaired) = deserialize_settings_value_with_repair(&legacy);
        assert!(repaired);
        assert_eq!(
            migrated.astra_codex_process_mode,
            Some(AstraCodexProcessMode::Always)
        );

        let explicit = serde_json::json!({
            "astra_codex_keep_alive": true,
            "astra_codex_process_mode": "idle_timeout"
        });
        let (preserved, _) = deserialize_settings_value_with_repair(&explicit);
        assert_eq!(
            preserved.astra_codex_process_mode,
            Some(AstraCodexProcessMode::IdleTimeout)
        );
    }

    #[test]
    fn annotate_screenshot_defaults_and_paste_delay_clamping() {
        let defaults = get_default_settings();
        assert!(!defaults.annotate_screenshot_enabled);
        assert!(!defaults.annotate_screenshot_push_to_talk);
        assert_eq!(
            defaults.annotate_screenshot_paste_delay_ms,
            ANNOTATE_SCREENSHOT_PASTE_DELAY_DEFAULT_MS
        );
        #[cfg(target_os = "windows")]
        assert!(defaults.bindings.contains_key(ANNOTATE_SCREENSHOT_BINDING_ID));

        assert_eq!(clamp_annotate_screenshot_paste_delay_ms(0), 0);
        assert_eq!(clamp_annotate_screenshot_paste_delay_ms(300), 300);
        assert_eq!(clamp_annotate_screenshot_paste_delay_ms(5000), 5000);
        assert_eq!(
            clamp_annotate_screenshot_paste_delay_ms(99_999),
            ANNOTATE_SCREENSHOT_PASTE_DELAY_MAX_MS
        );
    }
}
