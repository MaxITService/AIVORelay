use crate::audio_toolkit::encode_wav_bytes;
use crate::elevenlabs_language::{
    resolve_requested_language_for_elevenlabs, ElevenLabsLanguageResolutionStatus,
};
use crate::file_transcription_diarization::{
    RawSpeakerBlock, UNATTRIBUTED_SPEAKER_KEY, UNATTRIBUTED_SPEAKER_NAME,
};
use crate::gemini_config::{EffectiveGeminiConfig, GeminiWorkflow};
use crate::managers::openai_realtime_whisper::{
    OpenAiRealtimeWhisperManager, OpenAiRealtimeWhisperOptions, OPENAI_TRANSCRIBE_MODEL,
};
use crate::managers::provider_error::{parse_provider_error, parse_provider_error_value};
use crate::managers::stt_audio::{AudioClip, RequestAudio};
use crate::settings::{
    AppSettings, GeminiTranscriptionMode, RemoteSttDebugMode, RemoteSttSettings,
    TranscriptionProfile, TranscriptionProvider,
};
use crate::subtitle::{
    timed_tokens_to_subtitle_segments, SubtitleSegment, TimedTranscriptToken,
};
use crate::url_security::{
    is_gemini_llm_stt, validate_remote_stt_base_url, GEMINI_NEON_MODEL, REMOTE_STT_GOOGLE_BASE_URL,
    REMOTE_STT_GOOGLE_DEFAULT_MODEL, REMOTE_STT_OPENAI_BASE_URL,
    REMOTE_STT_PRESET_GOOGLE,
    REMOTE_STT_PRESET_RESON8, REMOTE_STT_PRESET_VERCEL, REMOTE_STT_PRESET_VERTEX,
    REMOTE_STT_RESON8_BASE_URL,
    REMOTE_STT_RESON8_DEFAULT_MODEL, REMOTE_STT_VERCEL_BASE_URL, REMOTE_STT_VERCEL_DEFAULT_MODEL,
};
pub use crate::url_security::{
    REMOTE_STT_ELEVENLABS_BASE_URL, REMOTE_STT_ELEVENLABS_DEFAULT_MODEL,
    REMOTE_STT_ELEVENLABS_FILE_MODEL, REMOTE_STT_PRESET_ELEVENLABS,
};
use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use futures_util::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;

/// Default timeout for Remote STT requests (60 seconds)
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 60;
/// Default connection timeout (10 seconds)
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
/// Gemini file transcription can accept up to one hour of audio. Leave an
/// additional processing margin while retaining a finite request deadline.
const GEMINI_FILE_REQUEST_TIMEOUT_GRACE_SECS: u64 = 5 * 60;
const MAX_RESON8_PRERECORDED_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ELEVENLABS_PRERECORDED_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

const OPENAI_REALTIME_MODEL: &str = "gpt-realtime-2.1";
const OPENAI_REALTIME_LEGACY_MODEL: &str = "gpt-realtime-2";
const OPENAI_REALTIME_TRANSLATE_MODEL: &str = "gpt-realtime-translate";
const OPENAI_REALTIME_WS_URL: &str = "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1";
const OPENAI_REALTIME_LEGACY_WS_URL: &str = "wss://api.openai.com/v1/realtime?model=gpt-realtime-2";
const OPENAI_REALTIME_TRANSLATE_WS_URL: &str =
    "wss://api.openai.com/v1/realtime/translations?model=gpt-realtime-translate";
const VERCEL_GATEWAY_PROTOCOL_VERSION: &str = "0.0.1";
const VERCEL_TRANSCRIPTION_SPECIFICATION_VERSION: &str = "4";
const VERCEL_AI_GATEWAY_CREDITS_URL: &str = "https://ai-gateway.vercel.sh/v1/credits";
// Google documents inline audio as requiring a total request size under 20 MB.
// Keep the check on the serialized JSON body so base64 and request options count.
const GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES: usize = 20_000_000;
const OPENAI_REALTIME_AUDIO_CHUNK_BYTES: usize = 48_000;
const OPENAI_REALTIME_AGENT_DEFAULT_PROMPT: &str =
    "Additional context for speech-to-text transcription. \
     Current language setting: ${language}. Translate to English: ${translate_to_english}. \
     Preserve the speaker's language unless translation is enabled. \
     Use context to create proper punctuation and fix recognition errors only when the intended words are recoverable from audio and context. \
     If speech is not recoverable because of microphone noise, speech defects, or background noise, use [⚠️inaudible⚠️] instead of guessing. \
     The user may provide custom words that are rare in the language; try to recognize them properly. \
     Make sure to properly recognize names, product names, and vocabulary exactly when recognizable.";

#[cfg(test)]
fn remote_stt_api_key_redaction_marker(api_key: &str) -> String {
    crate::managers::provider_error::api_key_redaction_marker(api_key)
}

pub(crate) fn redact_remote_stt_api_key(value: &str, api_key: &str) -> String {
    crate::managers::provider_error::redact_secrets(value, Some(api_key))
}

fn redacted_remote_stt_snippet(value: &str, api_key: &str, max_chars: usize) -> String {
    redact_remote_stt_api_key(value, api_key)
        .chars()
        .take(max_chars)
        .collect()
}

fn remote_stt_log_value(value: &str, api_key: &str, unsafe_log_secrets: bool) -> String {
    if unsafe_log_secrets {
        value.to_string()
    } else {
        redact_remote_stt_api_key(value, api_key)
    }
}

fn remote_stt_log_snippet(
    value: &str,
    api_key: &str,
    max_chars: usize,
    unsafe_log_secrets: bool,
) -> String {
    remote_stt_log_value(value, api_key, unsafe_log_secrets)
        .chars()
        .take(max_chars)
        .collect()
}

/// Languages supported by Whisper models (ISO 639-1 codes)
/// Based on OpenAI Whisper documentation and Groq's supported languages list
/// https://github.com/openai/whisper/blob/main/whisper/tokenizer.py
const WHISPER_SUPPORTED_LANGUAGES: &[&str] = &[
    "af",  // Afrikaans
    "am",  // Amharic
    "ar",  // Arabic
    "as",  // Assamese
    "az",  // Azerbaijani
    "ba",  // Bashkir
    "be",  // Belarusian
    "bg",  // Bulgarian
    "bn",  // Bengali
    "bo",  // Tibetan
    "br",  // Breton
    "bs",  // Bosnian
    "ca",  // Catalan
    "cs",  // Czech
    "cy",  // Welsh
    "da",  // Danish
    "de",  // German
    "el",  // Greek
    "en",  // English
    "es",  // Spanish
    "et",  // Estonian
    "eu",  // Basque
    "fa",  // Persian
    "fi",  // Finnish
    "fo",  // Faroese
    "fr",  // French
    "gl",  // Galician
    "gu",  // Gujarati
    "ha",  // Hausa
    "haw", // Hawaiian
    "he",  // Hebrew
    "hi",  // Hindi
    "hr",  // Croatian
    "ht",  // Haitian Creole
    "hu",  // Hungarian
    "hy",  // Armenian
    "id",  // Indonesian
    "is",  // Icelandic
    "it",  // Italian
    "ja",  // Japanese
    "jv",  // Javanese
    "ka",  // Georgian
    "kk",  // Kazakh
    "km",  // Khmer
    "kn",  // Kannada
    "ko",  // Korean
    "la",  // Latin
    "lb",  // Luxembourgish
    "ln",  // Lingala
    "lo",  // Lao
    "lt",  // Lithuanian
    "lv",  // Latvian
    "mg",  // Malagasy
    "mi",  // Maori
    "mk",  // Macedonian
    "ml",  // Malayalam
    "mn",  // Mongolian
    "mr",  // Marathi
    "ms",  // Malay
    "mt",  // Maltese
    "my",  // Myanmar (Burmese)
    "ne",  // Nepali
    "nl",  // Dutch
    "nn",  // Norwegian Nynorsk
    "no",  // Norwegian
    "oc",  // Occitan
    "pa",  // Punjabi
    "pl",  // Polish
    "ps",  // Pashto
    "pt",  // Portuguese
    "ro",  // Romanian
    "ru",  // Russian
    "sa",  // Sanskrit
    "sd",  // Sindhi
    "si",  // Sinhala
    "sk",  // Slovak
    "sl",  // Slovenian
    "sn",  // Shona
    "so",  // Somali
    "sq",  // Albanian
    "sr",  // Serbian
    "su",  // Sundanese
    "sv",  // Swedish
    "sw",  // Swahili
    "ta",  // Tamil
    "te",  // Telugu
    "tg",  // Tajik
    "th",  // Thai
    "tk",  // Turkmen
    "tl",  // Tagalog
    "tr",  // Turkish
    "tt",  // Tatar
    "uk",  // Ukrainian
    "ur",  // Urdu
    "uz",  // Uzbek
    "vi",  // Vietnamese
    "yi",  // Yiddish
    "yo",  // Yoruba
    "yue", // Cantonese
    "zh",  // Chinese
];

/// Check if a language code is supported by Whisper models
fn is_whisper_supported_language(lang: &str) -> bool {
    WHISPER_SUPPORTED_LANGUAGES.contains(&lang)
}

#[derive(Debug, Deserialize)]
struct TranscriptionResponse {
    text: String,
    #[serde(default)]
    segments: Vec<SubtitleSegment>,
}

#[derive(Debug, Deserialize)]
struct Reson8PrerecordedResponse {
    text: String,
}

#[derive(Debug, Deserialize)]
struct ElevenLabsWord {
    #[serde(default)]
    text: String,
    #[serde(default)]
    start: Option<f32>,
    #[serde(default)]
    end: Option<f32>,
    #[serde(rename = "type", default)]
    word_type: Option<String>,
    #[serde(default)]
    speaker_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ElevenLabsPrerecordedResponse {
    #[serde(default)]
    text: String,
    #[serde(default)]
    #[allow(dead_code)]
    language_code: Option<String>,
    #[serde(default)]
    words: Vec<ElevenLabsWord>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VercelTranscriptionSegment {
    text: String,
    start_second: f32,
    end_second: f32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VercelTranscriptionResponse {
    text: String,
    #[serde(default)]
    segments: Vec<VercelTranscriptionSegment>,
}

#[derive(Debug, Deserialize)]
struct GoogleWordAnnotation {
    #[serde(rename = "type")]
    annotation_type: Option<String>,
    text: Option<String>,
    start_offset: Option<String>,
    end_offset: Option<String>,
    speaker: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GoogleInteractionContent {
    #[serde(rename = "type")]
    content_type: Option<String>,
    text: Option<String>,
    annotations: Option<Vec<GoogleWordAnnotation>>,
}

#[derive(Debug, Deserialize)]
struct GoogleInteractionStep {
    content: Option<Vec<GoogleInteractionContent>>,
}

#[derive(Debug, Deserialize)]
struct GoogleInteractionsTranscriptionResponse {
    steps: Option<Vec<GoogleInteractionStep>>,
    output_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnnotatedTranscriptWord {
    pub text: String,
    pub start: f32,
    pub end: f32,
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteFileTranscription {
    pub text: String,
    pub segments: Vec<SubtitleSegment>,
    // Retain provider-neutral word annotations for consumers that need the
    // original timing/speaker representation rather than derived outputs.
    #[allow(dead_code)]
    pub annotated_words: Vec<AnnotatedTranscriptWord>,
    pub speaker_blocks: Vec<RawSpeakerBlock>,
}

/// Returns `true` when `model_id` is an ElevenLabs Scribe v3 model (`scribe_v3_live` or `scribe_v3`).
pub fn is_elevenlabs_scribe_model(model_id: &str) -> bool {
    let model_id = model_id.trim();
    model_id.eq_ignore_ascii_case(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL)
        || model_id.eq_ignore_ascii_case(REMOTE_STT_ELEVENLABS_FILE_MODEL)
}

/// Returns whether a remote STT model supports translation to English.
/// Uses the OpenAI-compatible /audio/translations endpoint.
///
/// Known model support:
/// - Groq: whisper-large-v3 supports translation, whisper-large-v3-turbo does NOT
/// - OpenAI: whisper-1, gpt-realtime-2.1, gpt-realtime-2, and gpt-realtime-translate support translation
/// - ElevenLabs Scribe v3 / Scribe v3 Live do NOT translate speech
/// - Unknown models default to false (safe fallback)
pub fn supports_translation(model_id: &str) -> bool {
    if matches!(
        model_id,
        crate::url_security::ASTRA_MODEL
            | crate::url_security::ROUTER_ASTRA_MODEL
            | crate::url_security::GEMINI_NEON_MODEL
            | crate::url_security::GEMINI_HELIUM_MODEL
            | crate::url_security::ROUTER_GEMINI_NEON_MODEL
            | crate::url_security::ROUTER_GEMINI_HELIUM_MODEL
    ) {
        return false;
    }
    if is_elevenlabs_scribe_model(model_id) {
        return false;
    }

    let lower = model_id.to_lowercase();

    if lower == "gpt-transcribe"
        || lower == "gpt-live-transcribe"
        || lower == "gpt-realtime-whisper"
    {
        return false;
    }

    // Groq whisper-large-v3-turbo does NOT support translation
    // https://console.groq.com/docs/speech-to-text
    if lower.contains("whisper") && lower.contains("turbo") {
        return false;
    }

    // Groq whisper-large-v3 supports translation
    if lower.contains("whisper-large-v3") {
        return true;
    }

    // OpenAI whisper-1 and GPT Realtime 2 support /audio/translations.
    if lower == "whisper-1"
        || lower == "gpt-realtime-2.1"
        || lower == "gpt-realtime-2"
        || lower == "gpt-realtime-translate"
    {
        return true;
    }

    // Generic whisper models (e.g., self-hosted) - assume they support translation
    if lower.contains("whisper") && !lower.contains("turbo") {
        return true;
    }

    // Deepgram, Parakeet, and other non-Whisper models don't use OpenAI translation endpoint
    false
}

/// Resolves a saved translation preference against the active provider/model.
/// Unsupported providers keep the preference stored but do not apply it.
pub fn resolve_effective_translate_to_english(
    settings: &AppSettings,
    profile: Option<&TranscriptionProfile>,
) -> bool {
    let requested = profile
        .map(|profile| profile.translate_to_english)
        .unwrap_or(settings.translate_to_english);

    requested
        && match settings.transcription_provider {
            TranscriptionProvider::RemoteOpenAiCompatible => {
                supports_translation(&settings.remote_stt.model_id)
            }
            TranscriptionProvider::RemoteSoniox | TranscriptionProvider::RemoteDeepgram => false,
            _ => true,
        }
}

fn is_openai_realtime_model(model_id: &str) -> bool {
    let model_id = model_id.trim();
    model_id.eq_ignore_ascii_case(OPENAI_REALTIME_MODEL)
        || model_id.eq_ignore_ascii_case(OPENAI_REALTIME_LEGACY_MODEL)
}

fn openai_realtime_ws_url(model_id: &str) -> &'static str {
    if model_id
        .trim()
        .eq_ignore_ascii_case(OPENAI_REALTIME_LEGACY_MODEL)
    {
        OPENAI_REALTIME_LEGACY_WS_URL
    } else {
        OPENAI_REALTIME_WS_URL
    }
}

fn is_openai_realtime_translate_model(model_id: &str) -> bool {
    model_id
        .trim()
        .eq_ignore_ascii_case(OPENAI_REALTIME_TRANSLATE_MODEL)
}

fn uses_plural_language_hints(model_id: &str) -> bool {
    model_id
        .trim()
        .eq_ignore_ascii_case(OPENAI_TRANSCRIBE_MODEL)
}

/// Resolves multipart text fields for OpenAI-compatible `/audio/transcriptions`
/// and `/audio/translations` requests.
///
/// OpenAI `/v1/audio/translations` does not accept a `language` field and Groq
/// `/openai/v1/audio/translations` only allows `"en"`, so source language hints
/// are omitted whenever `use_translation` is true.
fn build_openai_audio_multipart_text_fields(
    model_id: &str,
    response_format: &str,
    use_translation: bool,
    resolved_language: Option<&str>,
    prompt: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("model", model_id.to_string()),
        ("response_format", response_format.to_string()),
    ];

    if !use_translation {
        if let Some(lang) = resolved_language {
            if lang != "auto" {
                // Normalize language code for OpenAI/Whisper
                // Convert zh-Hans and zh-Hant to zh since Whisper uses ISO 639-1 codes
                let normalized = if lang == "zh-Hans" || lang == "zh-Hant" {
                    "zh"
                } else {
                    lang
                };
                let field = if uses_plural_language_hints(model_id) {
                    "languages[]"
                } else {
                    "language"
                };
                fields.push((field, normalized.to_string()));
            }
        }
    }

    // Remote prompt limits may be token-based and vary by provider/model.
    // Pass the prompt through so the provider can apply its authoritative
    // tokenizer and return its normal API error when the limit is exceeded.
    if let Some(p) = prompt {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            fields.push(("prompt", trimmed.to_string()));
        }
    }

    fields
}

pub fn supports_subtitle_timestamps(model_id: &str) -> bool {
    let model_id = model_id.trim().to_ascii_lowercase();
    model_id == REMOTE_STT_VERCEL_DEFAULT_MODEL
        || model_id == REMOTE_STT_GOOGLE_DEFAULT_MODEL
        || is_elevenlabs_scribe_model(&model_id)
        || (model_id.contains("whisper")
            && !OpenAiRealtimeWhisperManager::is_realtime_model(&model_id)
            && !is_openai_realtime_model(&model_id)
            && !is_openai_realtime_translate_model(&model_id))
}

fn build_vercel_gemini_request_body(
    audio_base64: String,
    mime: &str,
    config: &EffectiveGeminiConfig,
) -> Value {
    let mut google_options = serde_json::Map::new();
    if let Some(language) = config.language_code.as_deref() {
        google_options.insert("languageCodes".to_string(), serde_json::json!([language]));
    }
    if !config.custom_vocabulary.is_empty() {
        google_options.insert(
            "customVocabulary".to_string(),
            serde_json::json!(config.custom_vocabulary),
        );
    }
    google_options.insert(
        "mode".to_string(),
        serde_json::json!(match config.mode {
            GeminiTranscriptionMode::Smart => "SMART",
            GeminiTranscriptionMode::Verbatim => "VERBATIM",
        }),
    );
    if config.word_timestamps {
        google_options.insert("wordTimestamp".to_string(), Value::Bool(true));
    }
    if config.diarization {
        google_options.insert("diarization".to_string(), Value::Bool(true));
    }

    let mut body = serde_json::json!({
        "audio": audio_base64,
        "mediaType": mime
    });
    if !google_options.is_empty() {
        body["providerOptions"] = serde_json::json!({
            "google": Value::Object(google_options)
        });
    }
    body
}

fn build_google_gemini_request_body(
    audio_base64: String,
    mime: &str,
    config: &EffectiveGeminiConfig,
) -> Value {
    let mut transcription_config = serde_json::Map::new();
    if let Some(language) = config.language_code.as_deref() {
        transcription_config.insert("language_codes".to_string(), serde_json::json!([language]));
    }
    if !config.custom_vocabulary.is_empty() {
        transcription_config.insert(
            "custom_vocabulary".to_string(),
            serde_json::json!(config.custom_vocabulary),
        );
    }
    let mode = match config.mode {
        GeminiTranscriptionMode::Smart => serde_json::json!("smart"),
        GeminiTranscriptionMode::Verbatim => {
            let mut mode = serde_json::Map::new();
            mode.insert("type".to_string(), serde_json::json!("verbatim"));
            if config.diarization {
                mode.insert("diarization_mode".to_string(), serde_json::json!("speaker"));
            }
            if config.word_timestamps {
                mode.insert(
                    "timestamp_granularities".to_string(),
                    serde_json::json!(["word"]),
                );
            }
            Value::Object(mode)
        }
    };
    transcription_config.insert("mode".to_string(), mode);

    let mut body = serde_json::json!({
        "model": REMOTE_STT_GOOGLE_DEFAULT_MODEL,
        "input": [{
            "type": "audio",
            "data": audio_base64,
            "mime_type": mime
        }]
    });
    if !transcription_config.is_empty() {
        body["generation_config"] = serde_json::json!({
            "transcription_config": Value::Object(transcription_config)
        });
    }
    body
}

fn build_vercel_gemini_request(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    body: &Value,
) -> reqwest::RequestBuilder {
    client
        .post(format!("{}/transcription-model", base_url))
        .bearer_auth(api_key)
        .header(
            "ai-gateway-protocol-version",
            VERCEL_GATEWAY_PROTOCOL_VERSION,
        )
        .header("ai-gateway-auth-method", "api-key")
        .header(
            "ai-transcription-model-specification-version",
            VERCEL_TRANSCRIPTION_SPECIFICATION_VERSION,
        )
        .header("ai-model-id", REMOTE_STT_VERCEL_DEFAULT_MODEL)
        .json(body)
}

fn build_google_gemini_request(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    serialized_body: Vec<u8>,
) -> reqwest::RequestBuilder {
    client
        .post(format!("{}/interactions", base_url))
        .header("x-goog-api-key", api_key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serialized_body)
}

pub(crate) fn resolve_reson8_language(language: Option<&str>) -> Option<String> {
    crate::reson8_language::resolve_requested_language_for_reson8(language)
}

fn build_reson8_prerecorded_request(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    language: Option<&str>,
    wav_bytes: Vec<u8>,
) -> Result<reqwest::RequestBuilder> {
    let endpoint = format!(
        "{}/speech-to-text/prerecorded",
        base_url.trim_end_matches('/')
    );
    let mut url = reqwest::Url::parse(&endpoint)
        .map_err(|error| anyhow!("Invalid Reson8 prerecorded URL: {error}"))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("model", REMOTE_STT_RESON8_DEFAULT_MODEL);
        if let Some(language) = language.map(str::trim).filter(|lang| !lang.is_empty()) {
            query.append_pair("language", language);
        }
    }

    Ok(client
        .post(url)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("ApiKey {}", api_key.trim()),
        )
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(wav_bytes))
}

fn elevenlabs_prerecorded_endpoint_url(base_url: &str) -> Result<reqwest::Url> {
    if base_url.trim_end_matches('/') != REMOTE_STT_ELEVENLABS_BASE_URL {
        return Err(anyhow!("ElevenLabs transcription requires its canonical HTTPS endpoint"));
    }
    let endpoint = format!("{}/speech-to-text", base_url.trim_end_matches('/'));
    reqwest::Url::parse(&endpoint)
        .map_err(|error| anyhow!("Invalid ElevenLabs speech-to-text URL: {error}"))
}

/// Batch keyterms above this count raise ElevenLabs' billed minimum per request.
const MAX_ELEVENLABS_PRERECORDED_KEYTERMS: usize = 100;
const MAX_ELEVENLABS_PRERECORDED_KEYTERM_CHARS: usize = 50;
const MAX_ELEVENLABS_PRERECORDED_KEYTERM_WORDS: usize = 5;

pub(crate) const ELEVENLABS_ZERO_RETENTION_HINT: &str = "Your ElevenLabs plan may not allow zero data retention. Turn off \"Don't let ElevenLabs keep data\" in Remote STT settings.";

/// Appends a pointer to the zero-retention setting when ElevenLabs rejects
/// `enable_logging=false`, which it allows only for Enterprise plans.
fn with_elevenlabs_zero_retention_hint(message: String, body: &[u8], zero_retention: bool) -> String {
    let lower = String::from_utf8_lossy(body).to_lowercase();
    if zero_retention
        && ["retention", "zrm", "enable_logging", "enterprise"]
            .iter()
            .any(|needle| lower.contains(needle))
    {
        format!("{message} {ELEVENLABS_ZERO_RETENTION_HINT}")
    } else {
        message
    }
}

/// Optional ElevenLabs Scribe request fields for completed recordings and files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ElevenLabsPrerecordedOptions {
    pub keyterms: Vec<String>,
    pub no_verbatim: bool,
    pub numbers_as_digits: bool,
    pub tag_audio_events: bool,
    pub zero_retention: bool,
}

impl ElevenLabsPrerecordedOptions {
    pub(crate) fn from_settings(settings: &AppSettings) -> Self {
        Self {
            keyterms: if settings.custom_words_enabled {
                sanitize_elevenlabs_prerecorded_keyterms(&settings.custom_words)
            } else {
                Vec::new()
            },
            no_verbatim: settings.elevenlabs_stt_no_verbatim,
            numbers_as_digits: settings.elevenlabs_stt_numbers_as_digits,
            tag_audio_events: settings.elevenlabs_stt_tag_audio_events,
            zero_retention: settings.elevenlabs_stt_zero_retention,
        }
    }
}

/// Keeps keyterms ElevenLabs accepts: at most 50 characters and 5 words, without
/// `<>{}[]\`, deduplicated case-insensitively and capped at 100 terms.
fn sanitize_elevenlabs_prerecorded_keyterms(terms: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    terms
        .iter()
        .map(|term| term.trim())
        .filter(|term| {
            !term.is_empty()
                && term.chars().count() <= MAX_ELEVENLABS_PRERECORDED_KEYTERM_CHARS
                && term.split_whitespace().count() <= MAX_ELEVENLABS_PRERECORDED_KEYTERM_WORDS
                && !term.contains(['<', '>', '{', '}', '[', ']', '\\'])
        })
        .filter(|term| seen.insert(term.to_lowercase()))
        .take(MAX_ELEVENLABS_PRERECORDED_KEYTERMS)
        .map(str::to_string)
        .collect()
}

/// Text fields of the multipart request; `keyterms` repeats once per term.
fn elevenlabs_prerecorded_text_fields(
    language: Option<&str>,
    options: &ElevenLabsPrerecordedOptions,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("model_id", REMOTE_STT_ELEVENLABS_FILE_MODEL.to_string()),
        ("timestamps_granularity", "word".to_string()),
        ("tag_audio_events", options.tag_audio_events.to_string()),
    ];
    if let Some(language_code) = language.map(str::trim).filter(|code| !code.is_empty()) {
        fields.push(("language_code", language_code.to_string()));
    }
    if options.no_verbatim {
        fields.push(("no_verbatim", "true".to_string()));
    }
    if options.numbers_as_digits {
        fields.push(("numbers_format", "digits".to_string()));
    }
    fields.extend(options.keyterms.iter().map(|term| ("keyterms", term.clone())));
    fields
}

fn build_elevenlabs_prerecorded_request(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    language: Option<&str>,
    options: &ElevenLabsPrerecordedOptions,
    wav_bytes: Vec<u8>,
) -> Result<reqwest::RequestBuilder> {
    let mut url = elevenlabs_prerecorded_endpoint_url(base_url)?;
    if options.zero_retention {
        url.query_pairs_mut().append_pair("enable_logging", "false");
    }
    let file_part = reqwest::multipart::Part::bytes(wav_bytes)
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|error| anyhow!("Failed to build ElevenLabs multipart audio part: {error}"))?;
    let mut form = reqwest::multipart::Form::new();
    for (name, value) in elevenlabs_prerecorded_text_fields(language, options) {
        form = form.text(name, value);
    }
    let form = form.part("file", file_part);

    Ok(client
        .post(url)
        .header("xi-api-key", api_key.trim())
        .multipart(form))
}

async fn read_bounded_reson8_response(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if let Some(content_length) = response.content_length() {
        if content_length > max_bytes as u64 {
            return Err(anyhow!(
                "Reson8 prerecorded response exceeded the {} byte limit ({} bytes)",
                max_bytes,
                content_length
            ));
        }
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| anyhow!("Reson8 prerecorded response could not be read: {error}"))?
    {
        let next_len = body.len().checked_add(chunk.len()).ok_or_else(|| {
            anyhow!(
                "Reson8 prerecorded response exceeded the {} byte limit",
                max_bytes
            )
        })?;
        if next_len > max_bytes {
            return Err(anyhow!(
                "Reson8 prerecorded response exceeded the {} byte limit",
                max_bytes
            ));
        }
        body.extend_from_slice(&chunk);
    }

    Ok(body)
}

async fn read_bounded_elevenlabs_response(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if let Some(content_length) = response.content_length() {
        if content_length > max_bytes as u64 {
            return Err(anyhow!(
                "ElevenLabs speech-to-text response exceeded the {} byte limit ({} bytes)",
                max_bytes,
                content_length
            ));
        }
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| anyhow!("ElevenLabs speech-to-text response could not be read: {error}"))?
    {
        let next_len = body.len().checked_add(chunk.len()).ok_or_else(|| {
            anyhow!(
                "ElevenLabs speech-to-text response exceeded the {} byte limit",
                max_bytes
            )
        })?;
        if next_len > max_bytes {
            return Err(anyhow!(
                "ElevenLabs speech-to-text response exceeded the {} byte limit",
                max_bytes
            ));
        }
        body.extend_from_slice(&chunk);
    }

    Ok(body)
}

fn parse_elevenlabs_prerecorded_response(
    response: ElevenLabsPrerecordedResponse,
) -> RemoteFileTranscription {
    let mut annotated_words = Vec::new();
    let mut timed_tokens = Vec::new();
    let mut speaker_blocks = Vec::new();
    let has_speaker_ids = response.words.iter().any(|word| {
        word.word_type
            .as_deref()
            .map(str::trim)
            .unwrap_or("word")
            == "word"
            && word
                .speaker_id
                .as_deref()
                .is_some_and(|speaker| !speaker.trim().is_empty())
    });

    for word in response.words {
        let word_type = word.word_type.as_deref().map(str::trim).unwrap_or("word");
        if word_type != "word" {
            continue;
        }
        let trimmed = word.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let speaker = word
            .speaker_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if has_speaker_ids {
            append_google_speaker_word(&mut speaker_blocks, speaker.as_deref(), trimmed);
        }
        if let (Some(start), Some(end)) = (word.start, word.end) {
            if start.is_finite() && end.is_finite() && start >= 0.0 && end >= start {
                annotated_words.push(AnnotatedTranscriptWord {
                    text: trimmed.to_string(),
                    start,
                    end,
                    speaker,
                });
                timed_tokens.push(TimedTranscriptToken {
                    start,
                    end,
                    text: trimmed.to_string(),
                    prepend_space: true,
                });
            }
        }
    }

    let text = if !response.text.trim().is_empty() {
        response.text
    } else if !annotated_words.is_empty() {
        annotated_words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        response.text
    };

    RemoteFileTranscription {
        text,
        segments: timed_tokens_to_subtitle_segments(&timed_tokens),
        annotated_words,
        speaker_blocks,
    }
}

fn validate_google_gemini_inline_request_size(serialized_body: Vec<u8>) -> Result<Vec<u8>> {
    validate_google_gemini_inline_request_byte_len(serialized_body.len())?;
    Ok(serialized_body)
}

fn validate_google_gemini_inline_request_byte_len(request_bytes: usize) -> Result<()> {
    if request_bytes >= GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES {
        return Err(anyhow!(
            "Google Direct accepts inline requests up to 20 MB, and the complete JSON request must remain under 20,000,000 bytes. The prepared JSON request is {:.2} MB ({} bytes), so it was not sent. Select a shorter file or another provider/model.",
            request_bytes as f64 / 1_000_000.0,
            request_bytes,
        ));
    }
    Ok(())
}

pub(crate) fn validate_google_gemini_inline_request_duration(
    duration_seconds: f64,
    compression: crate::settings::LlmAudioCompression,
    config: &EffectiveGeminiConfig,
) -> Result<(), String> {
    // 256 kbps is the 16 kHz WAV itself.
    let bytes_per_second = f64::from(compression.bitrate_kbps().unwrap_or(256)) * 125.0;
    let audio_bytes = ((duration_seconds * bytes_per_second).ceil() as usize)
        .checked_add(44)
        .ok_or_else(|| "The prepared Gemini audio size is too large to calculate safely.".to_string())?;
    let base64_bytes = audio_bytes
        .checked_add(2)
        .and_then(|bytes| bytes.checked_div(3))
        .and_then(|groups| groups.checked_mul(4))
        .ok_or_else(|| "The prepared Gemini request size is too large to calculate safely.".to_string())?;
    let json_overhead = serde_json::to_vec(&build_google_gemini_request_body(
        String::new(),
        "audio/wav",
        config,
    ))
    .map_err(|error| format!("Google Gemini request size could not be estimated: {error}"))?
    .len();
    let estimated_bytes = json_overhead
        .checked_add(base64_bytes)
        .ok_or_else(|| "The prepared Gemini request size is too large to calculate safely.".to_string())?;
    validate_google_gemini_inline_request_byte_len(estimated_bytes)
        .map_err(|error| error.to_string())
}

fn parse_google_offset_seconds(offset: &str) -> Option<f32> {
    let seconds = offset.trim().strip_suffix('s').unwrap_or(offset.trim());
    seconds.parse::<f32>().ok().filter(|value| value.is_finite())
}

fn gemini_file_request_timeout(config: &EffectiveGeminiConfig) -> Duration {
    Duration::from_secs(
        config
            .max_duration_seconds
            .saturating_add(GEMINI_FILE_REQUEST_TIMEOUT_GRACE_SECS),
    )
}

fn append_google_speaker_word(
    speaker_blocks: &mut Vec<RawSpeakerBlock>,
    speaker: Option<&str>,
    text: &str,
) {
    let (speaker_key, default_name) = speaker
        .map(|speaker| (speaker, speaker))
        .unwrap_or((UNATTRIBUTED_SPEAKER_KEY, UNATTRIBUTED_SPEAKER_NAME));
    if let Some(last) = speaker_blocks
        .last_mut()
        .filter(|block| block.speaker_key == speaker_key)
    {
        if !last.text.is_empty() {
            last.text.push(' ');
        }
        last.text.push_str(text);
    } else {
        speaker_blocks.push(RawSpeakerBlock {
            speaker_key: speaker_key.to_string(),
            default_name: Some(default_name.to_string()),
            text: text.to_string(),
        });
    }
}

fn append_google_content_text(text: &mut String, fragment: &str) {
    if !text.is_empty()
        && !text.chars().last().is_some_and(char::is_whitespace)
        && !fragment.chars().next().is_some_and(char::is_whitespace)
    {
        text.push(' ');
    }
    text.push_str(fragment);
}

fn timed_tokens_from_vercel_segments(
    segments: Vec<VercelTranscriptionSegment>,
) -> Vec<TimedTranscriptToken> {
    segments
        .into_iter()
        .map(|segment| TimedTranscriptToken {
            start: segment.start_second,
            end: segment.end_second,
            text: segment.text,
            prepend_space: true,
        })
        .collect()
}

fn parse_google_gemini_response(
    response: GoogleInteractionsTranscriptionResponse,
) -> RemoteFileTranscription {
    let mut text = response
        .output_text
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_default();
    let use_content_text = text.is_empty();
    let mut annotated_words = Vec::new();
    let mut speaker_blocks = Vec::new();

    for step in response.steps.unwrap_or_default() {
        for content in step.content.unwrap_or_default() {
            if content.content_type.as_deref() != Some("text") {
                continue;
            }
            if use_content_text {
                if let Some(content_text) = content.text {
                    append_google_content_text(&mut text, &content_text);
                }
            }
            for annotation in content.annotations.unwrap_or_default() {
                if annotation.annotation_type.as_deref() != Some("word_info") {
                    continue;
                }
                let Some(annotation_text) = annotation.text else {
                    continue;
                };
                let speaker = annotation
                    .speaker
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string);
                append_google_speaker_word(
                    &mut speaker_blocks,
                    speaker.as_deref(),
                    &annotation_text,
                );
                let start = annotation
                    .start_offset
                    .as_deref()
                    .and_then(parse_google_offset_seconds);
                let end = annotation
                    .end_offset
                    .as_deref()
                    .and_then(parse_google_offset_seconds);
                if let (Some(start), Some(end)) = (start, end) {
                    annotated_words.push(AnnotatedTranscriptWord {
                        start,
                        end,
                        text: annotation_text,
                        speaker,
                    });
                }
            }
        }
    }

    let timed_tokens = annotated_words
        .iter()
        .map(|word| TimedTranscriptToken {
            start: word.start,
            end: word.end,
            text: word.text.clone(),
            prepend_space: true,
        })
        .collect::<Vec<_>>();
    RemoteFileTranscription {
        text,
        segments: timed_tokens_to_subtitle_segments(&timed_tokens),
        annotated_words,
        speaker_blocks,
    }
}

fn resample_16khz_f32_to_24khz_pcm16(samples: &[f32]) -> Vec<u8> {
    if samples.is_empty() {
        return Vec::new();
    }

    let output_len = samples.len().saturating_mul(3) / 2;
    let mut out = Vec::with_capacity(output_len.saturating_mul(2));
    for out_index in 0..output_len {
        let src_numerator = out_index.saturating_mul(2);
        let src_index = src_numerator / 3;
        let frac = (src_numerator % 3) as f32 / 3.0;
        let left = samples.get(src_index).copied().unwrap_or(0.0);
        let right = samples.get(src_index + 1).copied().unwrap_or(left);
        let sample = left + (right - left) * frac;
        let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

fn build_openai_realtime_agent_transcription_prompt(
    prompt: Option<String>,
    language: Option<String>,
    translate_to_english: bool,
    custom_variables: &[crate::settings::CustomPromptVariable],
) -> String {
    let task = if translate_to_english {
        "Translate the user's spoken audio into English."
    } else {
        "Transcribe the user's spoken audio in the original language."
    };
    let language_for_template = resolve_realtime_agent_language_for_prompt(language.as_deref());
    let language_hint = language_for_template
        .clone()
        .filter(|lang| !lang.trim().is_empty() && !lang.eq_ignore_ascii_case("auto"))
        .map(|lang| format!("\nLanguage hint: {}.", lang))
        .unwrap_or_default();
    let prompt_text = prompt
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| OPENAI_REALTIME_AGENT_DEFAULT_PROMPT.to_string());
    let prompt_hint = format!(
        "\nAdditional STT instructions/context: {}",
        apply_realtime_agent_prompt_vars(
            prompt_text.trim(),
            language_for_template.as_deref(),
            translate_to_english,
            custom_variables,
        )
    );

    format!(
        "You are being used as a speech-to-text engine inside AivoRelay STT application. \
         {} Output ONLY the final transcript text. Do not answer the speaker, \
         summarize, explain, add labels, add Markdown, or mention that you are an AI. \
         If a word is unclear, use [⚠️inaudible⚠️].{}{}",
        task, language_hint, prompt_hint
    )
}

fn build_openai_realtime_agent_session_update(model_id: &str, instructions: &str) -> Value {
    serde_json::json!({
        "type": "session.update",
        "session": {
            "type": "realtime",
            "model": model_id.trim(),
            "output_modalities": ["text"],
            "instructions": instructions,
            "audio": {
                "input": {
                    "format": {
                        "type": "audio/pcm",
                        "rate": 24000
                    },
                    "turn_detection": null
                }
            }
        }
    })
}

fn resolve_realtime_agent_language_for_prompt(language: Option<&str>) -> Option<String> {
    let requested = language?.trim();
    if requested.is_empty() {
        return None;
    }
    if requested.eq_ignore_ascii_case("os_input") {
        return crate::input_source::get_language_from_input_source();
    }
    Some(requested.to_string())
}

fn apply_realtime_agent_prompt_vars(
    template: &str,
    language: Option<&str>,
    translate_to_english: bool,
    custom_variables: &[crate::settings::CustomPromptVariable],
) -> String {
    let translate = translate_to_english.to_string();
    crate::settings::expand_template_vars_once(
        template,
        &[
            ("language", language.unwrap_or("auto")),
            ("translate_to_english", translate.as_str()),
        ],
        custom_variables,
    )
}

fn resolve_explicit_realtime_language(language: Option<String>) -> Option<String> {
    let mut lang = language?;
    if lang == "os_input" || lang == "auto" {
        lang = crate::input_source::get_language_from_input_source()?;
    }
    if lang.trim().is_empty() {
        return None;
    }
    if lang == "zh-Hans" || lang == "zh-Hant" {
        return Some("zh".to_string());
    }
    Some(lang)
}

#[derive(Default)]
struct DebugBuffer {
    lines: VecDeque<String>,
    cap_normal: usize,
    cap_verbose: usize,
}

impl DebugBuffer {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            cap_normal: 50,
            cap_verbose: 300,
        }
    }

    fn push_line(&mut self, line: String, mode: RemoteSttDebugMode) {
        let cap = match mode {
            RemoteSttDebugMode::Verbose => self.cap_verbose,
            RemoteSttDebugMode::Normal => self.cap_normal,
        };

        self.lines.push_back(line);
        while self.lines.len() > cap {
            self.lines.pop_front();
        }
    }
}

pub struct RemoteSttManager {
    client: reqwest::Client,
    debug: Mutex<DebugBuffer>,
    app_handle: AppHandle,
    /// Monotonically increasing operation ID; when cancel() is called, all
    /// operations started before that point should abort.
    current_operation_id: AtomicU64,
    /// The operation ID at the time cancel() was last called.
    cancelled_before_id: AtomicU64,
    /// Cancellation tokens for requests that are currently awaiting remote I/O.
    active_requests: Mutex<HashMap<u64, CancellationToken>>,
}

/// Route diagnostics from realtime managers through the same bounded buffer
/// and frontend event used by request-based remote STT. Callers must provide
/// metadata-only messages that do not contain credentials, audio, or transcript text.
pub(crate) fn record_external_remote_stt_debug(
    app_handle: &AppHandle,
    line: String,
    is_error: bool,
) {
    let Some(manager) = app_handle.try_state::<Arc<RemoteSttManager>>() else {
        return;
    };
    let settings = crate::settings::get_settings(app_handle);
    manager.record_line(&settings.remote_stt, line, is_error);
}

/// Astra diagnostics use the request's settings snapshot and metadata-only lines.
pub(crate) fn record_astra_remote_stt_debug(
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    line: String,
    is_error: bool,
) {
    let Some(manager) = app_handle.try_state::<Arc<RemoteSttManager>>() else {
        return;
    };
    manager.record_line(settings, line, is_error);
}

impl RemoteSttManager {
    pub(crate) fn http_client(&self) -> reqwest::Client {
        self.client.clone()
    }

    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Every request of this client carries an API key (Bearer or
        // x-goog-api-key), so redirects may only stay on the same origin.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS))
            .redirect(same_origin_redirect_policy())
            .build()
            .map_err(|e| anyhow!("Failed to build HTTP client: {}", e))?;

        Ok(Self {
            client,
            debug: Mutex::new(DebugBuffer::new()),
            app_handle: app_handle.clone(),
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
            active_requests: Mutex::new(HashMap::new()),
        })
    }

    /// Returns a new operation ID for tracking cancellation.
    pub fn start_operation(&self) -> u64 {
        self.current_operation_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Marks all operations started before now as cancelled.
    pub fn cancel(&self) {
        let current = self.current_operation_id.load(Ordering::SeqCst);
        let cancelled_before_id = current + 1;
        self.cancelled_before_id
            .store(cancelled_before_id, Ordering::SeqCst);
        for (operation_id, token) in self.active_requests.lock().unwrap().iter() {
            if *operation_id < cancelled_before_id {
                token.cancel();
            }
        }
        super::astra_stt::cancel_dictation_warmups();
        log::info!(
            "RemoteSttManager: cancelled all operations up to id {}",
            current + 1
        );
    }

    /// Returns true if the given operation ID has been cancelled.
    pub fn is_cancelled(&self, operation_id: u64) -> bool {
        operation_id < self.cancelled_before_id.load(Ordering::SeqCst)
    }

    pub fn get_debug_dump(&self) -> Vec<String> {
        let buffer = self.debug.lock().unwrap();
        buffer.lines.iter().cloned().collect()
    }

    pub fn clear_debug(&self) {
        let mut buffer = self.debug.lock().unwrap();
        buffer.lines.clear();
    }

    fn record_line(&self, settings: &RemoteSttSettings, line: String, is_error: bool) {
        if !settings.debug_capture {
            return;
        }

        if settings.debug_mode == RemoteSttDebugMode::Normal && !is_error {
            return;
        }

        {
            let mut buffer = self.debug.lock().unwrap();
            buffer.push_line(line.clone(), settings.debug_mode);
        }

        let _ = self.app_handle.emit("remote-stt-debug-line", line);
    }

    fn record_info(&self, settings: &RemoteSttSettings, line: String) {
        self.record_line(settings, line, false);
    }

    fn record_error(&self, settings: &RemoteSttSettings, line: String) {
        self.record_line(settings, line, true);
    }

    pub async fn transcribe_with_operation(
        &self,
        operation_id: u64,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        gemini_config: Option<EffectiveGeminiConfig>,
    ) -> Result<String> {
        self.transcribe_with_operation_inner(
            operation_id,
            settings,
            audio_samples,
            prompt,
            language,
            translate_to_english,
            false,
            gemini_config,
            None,
        )
        .await
        .map(|result| result.text)
    }

    #[cfg(test)]
    pub async fn transcribe_file_with_operation(
        &self,
        operation_id: u64,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        request_segments: bool,
        gemini_config: Option<EffectiveGeminiConfig>,
    ) -> Result<RemoteFileTranscription> {
        self.transcribe_file_with_operation_and_custom_words(
            operation_id,
            settings,
            audio_samples,
            prompt,
            language,
            translate_to_english,
            request_segments,
            gemini_config,
            None,
        )
        .await
    }

    /// `custom_words_enabled` overrides the global Custom Words toggle for
    /// providers that send them as request vocabulary (ElevenLabs keyterms).
    pub async fn transcribe_file_with_operation_and_custom_words(
        &self,
        operation_id: u64,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        request_segments: bool,
        gemini_config: Option<EffectiveGeminiConfig>,
        custom_words_enabled: Option<bool>,
    ) -> Result<RemoteFileTranscription> {
        self.transcribe_with_operation_inner(
            operation_id,
            settings,
            audio_samples,
            prompt,
            language,
            translate_to_english,
            request_segments,
            gemini_config,
            custom_words_enabled,
        )
        .await
    }

    async fn transcribe_with_operation_inner(
        &self,
        operation_id: u64,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        request_segments: bool,
        gemini_config: Option<EffectiveGeminiConfig>,
        custom_words_enabled: Option<bool>,
    ) -> Result<RemoteFileTranscription> {
        let cancel_token = CancellationToken::new();
        self.active_requests
            .lock()
            .unwrap()
            .insert(operation_id, cancel_token.clone());
        if self.is_cancelled(operation_id) {
            cancel_token.cancel();
        }

        let result = tokio::select! {
            biased;
            _ = cancel_token.cancelled() => Err(anyhow!("Remote STT operation was cancelled")),
            result = self.transcribe_inner(
                settings,
                audio_samples,
                prompt,
                language,
                translate_to_english,
                request_segments,
                gemini_config,
                custom_words_enabled,
            ) => result,
        };

        self.active_requests.lock().unwrap().remove(&operation_id);
        result
    }

    async fn transcribe_inner(
        &self,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        request_segments: bool,
        gemini_config: Option<EffectiveGeminiConfig>,
        custom_words_enabled: Option<bool>,
    ) -> Result<RemoteFileTranscription> {
        if audio_samples.is_empty() {
            return Ok(RemoteFileTranscription::default());
        }

        let base_url = validate_remote_stt_base_url(settings, None).map_err(|message| {
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;

        if settings.model_id.trim().is_empty() {
            let message = "Remote STT model ID is empty".to_string();
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        // Callers pass the LLM STT prompt already rendered; only the fallback renders here.
        let default_llm_stt_prompt = |app_settings: &crate::settings::AppSettings| {
            crate::settings::render_llm_stt_template(
                app_settings,
                &crate::settings::resolve_global_llm_stt_template(
                    app_settings,
                    crate::settings::LlmSttModel::of(settings)
                        .unwrap_or(crate::settings::LlmSttModel::Astra),
                ),
                language.as_deref().unwrap_or_default(),
                custom_words_enabled,
                "",
            )
        };

        if crate::settings::is_astra_remote_stt(settings) {
            if translate_to_english {
                return Err(anyhow!("Astra supports transcription only. Disable translation to English."));
            }
            let app_settings = crate::settings::get_settings(&self.app_handle);
            let prompt = prompt
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default_llm_stt_prompt(&app_settings));
            return super::astra_stt::transcribe(
                &self.client,
                &self.app_handle,
                settings,
                audio_samples,
                app_settings.llm_stt_audio_compression,
                &app_settings.astra_reasoning_effort,
                app_settings.astra_fast_mode,
                &prompt,
                app_settings.astra_codex_api_fallback,
                || crate::settings::get_settings(&self.app_handle).astra_codex_api_fallback,
            )
                .await
                .map(|text| RemoteFileTranscription {
                    text: super::astra_stt::without_silence_note(text),
                    ..Default::default()
                });
        }

        // Must stay ahead of the Gemini 3.5 Transcribe check for the `google` preset.
        // Antigravity has no HTTP API and Vertex AI serves only these models, so an
        // unsupported model must not fall through.
        if crate::settings::is_gemini_llm_remote_stt(settings)
            || settings.provider_preset == "antigravity"
            || settings.provider_preset == REMOTE_STT_PRESET_VERTEX
        {
            if translate_to_english {
                return Err(anyhow!(
                    "Gemini Neon/Helium support transcription only. Disable translation to English."
                ));
            }
            let app_settings = crate::settings::get_settings(&self.app_handle);
            let prompt = prompt
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| default_llm_stt_prompt(&app_settings));
            return super::gemini_llm_stt::transcribe(
                &self.client,
                &self.app_handle,
                settings,
                audio_samples,
                app_settings.llm_stt_audio_compression,
                &prompt,
            )
            .await
            .map(|text| RemoteFileTranscription {
                text: super::astra_stt::without_silence_note(text),
                ..Default::default()
            });
        }

        let gemini_expected_model = match settings.provider_preset.as_str() {
            REMOTE_STT_PRESET_VERCEL => Some(REMOTE_STT_VERCEL_DEFAULT_MODEL),
            REMOTE_STT_PRESET_GOOGLE => Some(REMOTE_STT_GOOGLE_DEFAULT_MODEL),
            _ => None,
        };
        let mut effective_gemini_config = gemini_config;
        if let Some(expected_model) = gemini_expected_model {
            if settings.model_id.trim() != expected_model {
                let message = format!(
                    "The {} Gemini 3.5 Transcribe route requires model '{}', but settings contain '{}'. Select Gemini 3.5 Transcribe again in Settings -> Models.",
                    remote_stt_api_key_provider_label(settings),
                    expected_model,
                    settings.model_id.trim()
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }
            if effective_gemini_config.is_none() {
                let app_settings = crate::settings::get_settings(&self.app_handle);
                let profile = app_settings.transcription_profile(&app_settings.active_profile_id);
                let os_locale = crate::input_source::get_language_from_input_source();
                effective_gemini_config = Some(
                    crate::gemini_config::resolve_effective_config(
                        &app_settings,
                        profile,
                        GeminiWorkflow::Dictation,
                        os_locale.as_deref(),
                    )
                    .map_err(anyhow::Error::msg)?,
                );
            }
            let effective = effective_gemini_config
                .as_ref()
                .expect("Gemini effective config was resolved");
            let max_audio_samples = effective.max_duration_seconds as usize * 16_000;
            if audio_samples.len() > max_audio_samples {
                let message = format!(
                    "The decoded audio is {:.2} minutes, exceeding the {}-minute Gemini limit for this configuration. The file was not sent.",
                    audio_samples.len() as f64 / 16_000.0 / 60.0,
                    effective.max_duration_seconds / 60,
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }
        }

        if settings.provider_preset == REMOTE_STT_PRESET_RESON8
            && settings.model_id.trim() != REMOTE_STT_RESON8_DEFAULT_MODEL
        {
            let message = format!(
                "The Reson8 route only supports model '{}', but settings contain '{}'. Select Reson8 Rumble-2 again in Settings -> Models.",
                REMOTE_STT_RESON8_DEFAULT_MODEL,
                settings.model_id.trim()
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if settings.provider_preset == REMOTE_STT_PRESET_ELEVENLABS
            && !is_elevenlabs_scribe_model(&settings.model_id)
        {
            let message = format!(
                "The ElevenLabs route only supports models '{}' and '{}', but settings contain '{}'. Select ElevenLabs Scribe v3 again in Settings -> Models.",
                REMOTE_STT_ELEVENLABS_DEFAULT_MODEL,
                REMOTE_STT_ELEVENLABS_FILE_MODEL,
                settings.model_id.trim()
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if is_elevenlabs_scribe_model(&settings.model_id)
            && (settings.provider_preset != REMOTE_STT_PRESET_ELEVENLABS
                || base_url != REMOTE_STT_ELEVENLABS_BASE_URL)
        {
            let message = format!(
                "{} requires the ElevenLabs Remote STT preset at {}.",
                settings.model_id.trim(),
                REMOTE_STT_ELEVENLABS_BASE_URL
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if request_segments && !supports_subtitle_timestamps(&settings.model_id) {
            let message = if settings.provider_preset == REMOTE_STT_PRESET_RESON8 {
                format!(
                    "Model '{}' does not expose subtitle segment timestamps in this integration. Select Text output or a timestamp-capable model.",
                    settings.model_id
                )
            } else {
                format!(
                    "Model '{}' does not expose segment timestamps through its OpenAI-compatible transcription endpoint. Select Text output or a timestamp-capable Whisper model.",
                    settings.model_id
                )
            };
            return Err(anyhow!(message));
        }

        let api_key = get_remote_stt_api_key_for_request(settings).map_err(|e| {
            let message = e.to_string();
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;

        if settings.provider_preset == REMOTE_STT_PRESET_RESON8 && translate_to_english {
            let message = format!(
                "{} does not support Translate to English. Disable translation or select another model.",
                settings.model_id
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if (settings.provider_preset == REMOTE_STT_PRESET_ELEVENLABS
            || is_elevenlabs_scribe_model(&settings.model_id))
            && translate_to_english
        {
            let message = format!(
                "{} does not support Translate to English. Disable translation or select another model.",
                settings.model_id
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if uses_plural_language_hints(&settings.model_id) && translate_to_english {
            let message = format!(
                "{} does not support Translate to English. Disable translation or select whisper-1.",
                settings.model_id
            );
            self.record_error(settings, message.clone());
            return Err(anyhow!(message));
        }

        if OpenAiRealtimeWhisperManager::is_realtime_model(&settings.model_id) {
            if base_url != REMOTE_STT_OPENAI_BASE_URL {
                let message = format!(
                    "{} requires the OpenAI Remote STT preset at {}.",
                    settings.model_id, REMOTE_STT_OPENAI_BASE_URL
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }
            if translate_to_english {
                let message = format!(
                    "{} does not support Translate to English. Disable translation or select whisper-1.",
                    settings.model_id
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }

            let app_settings = crate::settings::get_settings(&self.app_handle);
            let manager = OpenAiRealtimeWhisperManager::new(&self.app_handle)?;
            let result = manager
                .transcribe_flattened(
                    audio_samples,
                    &api_key.value,
                    OpenAiRealtimeWhisperOptions {
                        model: settings.model_id.clone(),
                        language,
                        prompt,
                        keywords: crate::actions::parse_openai_realtime_keywords(
                            &app_settings.openai_realtime_whisper_keywords,
                        ),
                        delay: app_settings.openai_realtime_whisper_delay,
                    },
                )
                .await;
            if let Err(error) = &result {
                self.record_error(settings, error.to_string());
            }
            return result.map(|text| RemoteFileTranscription {
                    text,
                    segments: Vec::new(),
                    ..Default::default()
                });
        }

        if is_openai_realtime_model(&settings.model_id) {
            if base_url != REMOTE_STT_OPENAI_BASE_URL {
                let message = format!(
                    "{} requires the OpenAI Remote STT preset at {}.",
                    settings.model_id, REMOTE_STT_OPENAI_BASE_URL
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }

            let result = self
                .transcribe_openai_realtime_agent(
                    settings,
                    audio_samples,
                    prompt,
                    language,
                    translate_to_english,
                    &api_key.value,
                )
                .await;
            return result.map(|text| RemoteFileTranscription {
                    text,
                    segments: Vec::new(),
                    ..Default::default()
                });
        }

        if is_openai_realtime_translate_model(&settings.model_id) {
            if base_url != REMOTE_STT_OPENAI_BASE_URL {
                let message = format!(
                    "{} requires the OpenAI Remote STT preset at {}.",
                    settings.model_id, REMOTE_STT_OPENAI_BASE_URL
                );
                self.record_error(settings, message.clone());
                return Err(anyhow!(message));
            }

            let result = self
                .transcribe_openai_realtime_translate(
                    settings,
                    audio_samples,
                    prompt,
                    language,
                    translate_to_english,
                    &api_key.value,
                )
                .await;
            return result.map(|text| RemoteFileTranscription {
                    text,
                    segments: Vec::new(),
                    ..Default::default()
                });
        }

        if gemini_expected_model.is_some() {
            if prompt.as_deref().is_some_and(|value| !value.trim().is_empty()) {
                self.record_info(
                    settings,
                    "Gemini 3.5 Transcribe does not accept a free-form STT prompt; AivoRelay omitted it from the request.".to_string(),
                );
            }
            let effective = effective_gemini_config
                .as_ref()
                .expect("Gemini effective config was resolved");
            if let Some(warning) = effective.language_warning.as_deref() {
                self.record_info(settings, warning.to_string());
            }
            let audio = RequestAudio::new(
                audio_samples,
                crate::settings::get_settings(&self.app_handle).llm_stt_audio_compression,
            );
            let result = match settings.provider_preset.as_str() {
                REMOTE_STT_PRESET_VERCEL => {
                    self.transcribe_gemini_via_vercel(
                        settings,
                        &base_url,
                        &audio,
                        effective,
                        &api_key.value,
                    )
                    .await
                }
                REMOTE_STT_PRESET_GOOGLE => {
                    self.transcribe_gemini_via_google(
                        settings,
                        &base_url,
                        &audio,
                        effective,
                        &api_key.value,
                    )
                    .await
                }
                _ => unreachable!("Gemini 3.5 Transcribe route was checked above"),
            };
            return result;
        }

        let wav_bytes = encode_wav_bytes(audio_samples).map_err(|e| {
            let message = format!("Failed to encode WAV: {}", e);
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;

        let file_size = wav_bytes.len();

        if settings.provider_preset == REMOTE_STT_PRESET_RESON8 {
            if prompt.as_deref().is_some_and(|value| !value.trim().is_empty()) {
                self.record_info(
                    settings,
                    "Reson8 Rumble-2 does not accept a free-form STT prompt; AivoRelay omitted it from the request.".to_string(),
                );
            }
            return self
                .transcribe_reson8_prerecorded(
                    settings,
                    &base_url,
                    &wav_bytes,
                    resolve_reson8_language(language.as_deref()),
                    &api_key.value,
                )
                .await;
        }

        if settings.provider_preset == REMOTE_STT_PRESET_ELEVENLABS
            || is_elevenlabs_scribe_model(&settings.model_id)
        {
            if prompt.as_deref().is_some_and(|value| !value.trim().is_empty()) {
                self.record_info(
                    settings,
                    "ElevenLabs Scribe v3 does not accept a free-form STT prompt; AivoRelay omitted it from the request.".to_string(),
                );
            }
            let language_resolution = resolve_requested_language_for_elevenlabs(language.as_deref());
            if matches!(
                language_resolution.status,
                ElevenLabsLanguageResolutionStatus::Unsupported
                    | ElevenLabsLanguageResolutionStatus::OsInputUnavailable
            ) {
                self.record_info(
                    settings,
                    "The selected language is unavailable for ElevenLabs Scribe; using automatic language detection.".to_string(),
                );
            }
            return self
                .transcribe_elevenlabs_prerecorded(
                    settings,
                    &base_url,
                    &wav_bytes,
                    language_resolution.code,
                    &api_key.value,
                    custom_words_enabled,
                )
                .await;
        }

        // Use /audio/translations endpoint if translate_to_english is enabled AND model supports it
        // Otherwise use /audio/transcriptions (default behavior)
        let use_translation = translate_to_english && supports_translation(&settings.model_id);
        let endpoint = if use_translation {
            "translations"
        } else {
            "transcriptions"
        };
        let url = format!("{}/audio/{}", base_url, endpoint);

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Remote STT request base_url={} model={} bytes={} endpoint={}",
                    base_url, settings.model_id, file_size, endpoint
                ),
            );
        }

        let response_format = if request_segments {
            "verbose_json"
        } else {
            "json"
        };
        let resolved_language = if use_translation {
            None
        } else {
            language.map(|mut lang| {
                // Handle "os_input" - resolve to current keyboard layout language
                if lang == "os_input" {
                    if let Some(resolved) = crate::input_source::get_language_from_input_source() {
                        // Only use resolved language if it's supported by Whisper
                        if is_whisper_supported_language(&resolved) {
                            lang = resolved;
                        } else {
                            // Unsupported language - fall back to auto-detect
                            log::debug!(
                                "OS keyboard language '{}' is not supported by Whisper, using auto-detect",
                                resolved
                            );
                            lang = "auto".to_string();
                        }
                    } else {
                        // Fall back to auto-detect if OS language can't be determined
                        lang = "auto".to_string();
                    }
                }
                lang
            })
        };

        let mut form = reqwest::multipart::Form::new();
        for (name, value) in build_openai_audio_multipart_text_fields(
            &settings.model_id,
            response_format,
            use_translation,
            resolved_language.as_deref(),
            prompt.as_deref(),
        ) {
            form = form.text(name, value);
        }
        form = form.part(
            "file",
            reqwest::multipart::Part::bytes(wav_bytes)
                .file_name("audio.wav")
                .mime_str("audio/wav")
                .map_err(|e| anyhow!("Failed to build multipart file: {}", e))?,
        );

        let start = Instant::now();
        let response = self
            .client
            .post(url)
            .bearer_auth(&api_key.value)
            .multipart(form)
            .send()
            .await
            .map_err(|e| {
                let message = format!("Remote STT request failed: {}", e);
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;

        let status = response.status();
        let body = response.bytes().await.map_err(|e| {
            let message = format!("Remote STT response read failed: {}", e);
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;
        let elapsed_ms = start.elapsed().as_millis();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Remote STT response status={} elapsed_ms={}",
                    status, elapsed_ms
                ),
            );
        }

        if !status.is_success() {
            let snippet = remote_stt_log_snippet(
                &String::from_utf8_lossy(&body),
                &api_key.value,
                500,
                settings.unsafe_log_secrets,
            );
            let diagnostic = format!(
                "Remote STT failed: status={} elapsed_ms={} body_snippet={}",
                status, elapsed_ms, snippet
            );
            self.record_error(settings, diagnostic);
            return Err(anyhow!(redact_remote_stt_api_key(
                &parse_provider_error(&body, status),
                &api_key.value,
            )));
        }

        let parsed: TranscriptionResponse = serde_json::from_slice(&body).map_err(|e| {
            let message = format!("Remote STT response parse failed: {}", e);
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!("Remote STT success output_len={}", parsed.text.len()),
            );
        }

        Ok(RemoteFileTranscription {
            text: parsed.text,
            segments: parsed
                .segments
                .into_iter()
                .filter(|segment| {
                    segment.start.is_finite()
                        && segment.end.is_finite()
                        && segment.start >= 0.0
                        && segment.end >= segment.start
                        && !segment.text.trim().is_empty()
                })
                .collect(),
            ..Default::default()
        })
    }

    /// `build` makes the request for one clip; a refused compressed clip is
    /// sent once more as WAV.
    async fn send_gemini_json_request(
        &self,
        settings: &RemoteSttSettings,
        route: &str,
        audio: &RequestAudio<'_>,
        api_key: &str,
        build: impl Fn(&AudioClip) -> Result<reqwest::RequestBuilder>,
    ) -> Result<Vec<u8>> {
        let mut clip = audio
            .best()
            .inspect_err(|error| self.record_error(settings, error.to_string()))?;
        let mut request = build(clip)?;
        let mut start = Instant::now();
        let response = loop {
            if settings.debug_mode == RemoteSttDebugMode::Verbose {
                self.record_info(
                    settings,
                    format!(
                        "Gemini 3.5 Transcribe request route={} model={} audio={}",
                        route,
                        settings.model_id,
                        clip.summary()
                    ),
                );
            }
            let response = request.send().await.map_err(|error| {
                let message = format!(
                    "Gemini 3.5 Transcribe request via {} failed: {}",
                    route, error
                );
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;
            // A WAV over the route's size limit cannot be sent; the provider's own error stands.
            let resend = audio
                .wav_after_rejection(clip, response.status())
                .and_then(|wav| Some((wav, build(wav).ok()?)));
            match resend {
                Some((wav, wav_request)) => {
                    clip = wav;
                    request = wav_request;
                    start = Instant::now();
                }
                None => break response,
            }
        };
        let status = response.status();
        let body = response.bytes().await.map_err(|error| {
            let message = format!(
                "Gemini 3.5 Transcribe response via {} could not be read: {}",
                route, error
            );
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;
        let elapsed_ms = start.elapsed().as_millis();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Gemini 3.5 Transcribe response route={} status={} elapsed_ms={}",
                    route, status, elapsed_ms
                ),
            );
        }

        if !status.is_success() {
            let snippet = remote_stt_log_snippet(
                &String::from_utf8_lossy(&body),
                api_key,
                500,
                settings.unsafe_log_secrets,
            );
            self.record_error(
                settings,
                format!(
                    "Gemini 3.5 Transcribe failed: route={} status={} elapsed_ms={} body_snippet={}",
                    route, status, elapsed_ms, snippet
                ),
            );
            return Err(anyhow!(redact_remote_stt_api_key(
                &parse_provider_error(&body, status),
                api_key,
            )));
        }

        Ok(body.to_vec())
    }

    async fn transcribe_gemini_via_vercel(
        &self,
        settings: &RemoteSttSettings,
        base_url: &str,
        audio: &RequestAudio<'_>,
        config: &EffectiveGeminiConfig,
        api_key: &str,
    ) -> Result<RemoteFileTranscription> {
        let response_body = self
            .send_gemini_json_request(
                settings,
                "Vercel AI Gateway",
                audio,
                api_key,
                |clip| {
                    let body = build_vercel_gemini_request_body(clip.base64(), clip.mime(), config);
                    Ok(build_vercel_gemini_request(&self.client, base_url, api_key, &body)
                        .timeout(gemini_file_request_timeout(config)))
                },
            )
            .await?;
        let parsed: VercelTranscriptionResponse = serde_json::from_slice(&response_body)
            .map_err(|error| {
                let message = format!(
                    "Vercel Gemini 3.5 Transcribe response could not be parsed: {}",
                    error
                );
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;
        let timed_tokens = timed_tokens_from_vercel_segments(parsed.segments);
        let result = RemoteFileTranscription {
            text: parsed.text,
            segments: timed_tokens_to_subtitle_segments(&timed_tokens),
            ..Default::default()
        };
        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Gemini 3.5 Transcribe success output_len={}",
                    result.text.len()
                ),
            );
        }
        Ok(result)
    }

    async fn transcribe_gemini_via_google(
        &self,
        settings: &RemoteSttSettings,
        base_url: &str,
        audio: &RequestAudio<'_>,
        config: &EffectiveGeminiConfig,
        api_key: &str,
    ) -> Result<RemoteFileTranscription> {
        let response_body = self
            .send_gemini_json_request(
                settings,
                "Google Gemini API",
                audio,
                api_key,
                |clip| {
                    let body = build_google_gemini_request_body(clip.base64(), clip.mime(), config);
                    let serialized_body = serde_json::to_vec(&body).map_err(|error| {
                        anyhow!(
                            "Google Gemini 3.5 Transcribe request could not be prepared: {}",
                            error
                        )
                    })?;
                    let serialized_body =
                        validate_google_gemini_inline_request_size(serialized_body)?;
                    Ok(build_google_gemini_request(
                        &self.client,
                        base_url,
                        api_key,
                        serialized_body,
                    )
                    .timeout(gemini_file_request_timeout(config)))
                },
            )
            .await?;
        let parsed: GoogleInteractionsTranscriptionResponse =
            serde_json::from_slice(&response_body).map_err(|error| {
                let message = format!(
                    "Google Gemini 3.5 Transcribe response could not be parsed: {}",
                    error
                );
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;
        let result = parse_google_gemini_response(parsed);
        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Gemini 3.5 Transcribe success output_len={}",
                    result.text.len()
                ),
            );
        }
        Ok(result)
    }

    async fn transcribe_reson8_prerecorded(
        &self,
        settings: &RemoteSttSettings,
        base_url: &str,
        wav_bytes: &[u8],
        language: Option<String>,
        api_key: &str,
    ) -> Result<RemoteFileTranscription> {
        let request = build_reson8_prerecorded_request(
            &self.client,
            base_url,
            api_key,
            language.as_deref(),
            wav_bytes.to_vec(),
        )
        .map_err(|error| {
            let message = redact_remote_stt_api_key(&error.to_string(), api_key);
            self.record_error(
                settings,
                remote_stt_log_value(&error.to_string(), api_key, settings.unsafe_log_secrets),
            );
            anyhow!(message)
        })?;

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Reson8 prerecorded request model={} wav_bytes={} language={}",
                    REMOTE_STT_RESON8_DEFAULT_MODEL,
                    wav_bytes.len(),
                    language.as_deref().unwrap_or("auto")
                ),
            );
        }

        let start = Instant::now();
        let response = request.send().await.map_err(|error| {
            let raw_message = format!("Reson8 prerecorded request failed: {}", error);
            self.record_error(
                settings,
                remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
            );
            anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
        })?;
        let status = response.status();
        let body = read_bounded_reson8_response(response, MAX_RESON8_PRERECORDED_RESPONSE_BYTES)
            .await
            .map_err(|error| {
                let raw_message = error.to_string();
                self.record_error(
                    settings,
                    remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
                );
                anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
            })?;
        let elapsed_ms = start.elapsed().as_millis();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Reson8 prerecorded response status={} elapsed_ms={}",
                    status, elapsed_ms
                ),
            );
        }

        if !status.is_success() {
            let snippet = remote_stt_log_snippet(
                &String::from_utf8_lossy(&body),
                api_key,
                500,
                settings.unsafe_log_secrets,
            );
            self.record_error(
                settings,
                format!(
                    "Reson8 prerecorded failed: status={} elapsed_ms={} body_snippet={}",
                    status, elapsed_ms, snippet
                ),
            );
            return Err(anyhow!(redact_remote_stt_api_key(
                &parse_provider_error(&body, status),
                api_key,
            )));
        }

        let parsed: Reson8PrerecordedResponse = serde_json::from_slice(&body).map_err(|error| {
            let raw_message = format!("Reson8 prerecorded response could not be parsed: {}", error);
            self.record_error(
                settings,
                remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
            );
            anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
        })?;

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Reson8 prerecorded success output_len={}",
                    parsed.text.len()
                ),
            );
        }

        Ok(RemoteFileTranscription {
            text: parsed.text,
            segments: Vec::new(),
            ..Default::default()
        })
    }

    async fn transcribe_elevenlabs_prerecorded(
        &self,
        settings: &RemoteSttSettings,
        base_url: &str,
        wav_bytes: &[u8],
        language: Option<String>,
        api_key: &str,
        custom_words_enabled: Option<bool>,
    ) -> Result<RemoteFileTranscription> {
        // xi-api-key is a custom header; an HTTP redirect must never forward
        // it to a different origin. Keep other providers' redirect policy unchanged.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut app_settings = crate::settings::get_settings(&self.app_handle);
        if let Some(enabled) = custom_words_enabled {
            app_settings.custom_words_enabled = enabled;
        }
        let options = ElevenLabsPrerecordedOptions::from_settings(&app_settings);
        let request = build_elevenlabs_prerecorded_request(
            &client,
            base_url,
            api_key,
            language.as_deref(),
            &options,
            wav_bytes.to_vec(),
        )
        .map_err(|error| {
            let message = redact_remote_stt_api_key(&error.to_string(), api_key);
            self.record_error(
                settings,
                remote_stt_log_value(&error.to_string(), api_key, settings.unsafe_log_secrets),
            );
            anyhow!(message)
        })?;

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "ElevenLabs prerecorded request model={} wav_bytes={} language={} keyterms={} no_verbatim={} numbers_as_digits={} tag_audio_events={} zero_retention={}",
                    REMOTE_STT_ELEVENLABS_FILE_MODEL,
                    wav_bytes.len(),
                    language.as_deref().unwrap_or("auto"),
                    options.keyterms.len(),
                    options.no_verbatim,
                    options.numbers_as_digits,
                    options.tag_audio_events,
                    options.zero_retention
                ),
            );
        }

        let start = Instant::now();
        let response = request.send().await.map_err(|error| {
            let raw_message = format!("ElevenLabs prerecorded request failed: {}", error);
            self.record_error(
                settings,
                remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
            );
            anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
        })?;
        let status = response.status();
        let body = read_bounded_elevenlabs_response(
            response,
            MAX_ELEVENLABS_PRERECORDED_RESPONSE_BYTES,
        )
        .await
        .map_err(|error| {
            let raw_message = error.to_string();
            self.record_error(
                settings,
                remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
            );
            anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
        })?;
        let elapsed_ms = start.elapsed().as_millis();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "ElevenLabs prerecorded response status={} elapsed_ms={}",
                    status, elapsed_ms
                ),
            );
        }

        if !status.is_success() {
            let snippet = remote_stt_log_snippet(
                &String::from_utf8_lossy(&body),
                api_key,
                500,
                settings.unsafe_log_secrets,
            );
            self.record_error(
                settings,
                format!(
                    "ElevenLabs prerecorded failed: status={} elapsed_ms={} body_snippet={}",
                    status, elapsed_ms, snippet
                ),
            );
            let message = with_elevenlabs_zero_retention_hint(
                parse_provider_error(&body, status),
                &body,
                options.zero_retention,
            );
            return Err(anyhow!(redact_remote_stt_api_key(&message, api_key)));
        }

        let parsed: ElevenLabsPrerecordedResponse = serde_json::from_slice(&body).map_err(|error| {
            let raw_message = format!(
                "ElevenLabs prerecorded response could not be parsed: {}",
                error
            );
            self.record_error(
                settings,
                remote_stt_log_value(&raw_message, api_key, settings.unsafe_log_secrets),
            );
            anyhow!(redact_remote_stt_api_key(&raw_message, api_key))
        })?;

        let result = parse_elevenlabs_prerecorded_response(parsed);

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "ElevenLabs prerecorded success output_len={} segments={}",
                    result.text.len(),
                    result.segments.len()
                ),
            );
        }

        Ok(result)
    }

    async fn transcribe_openai_realtime_agent(
        &self,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        api_key: &str,
    ) -> Result<String> {
        let started = Instant::now();
        let pcm_bytes = resample_16khz_f32_to_24khz_pcm16(audio_samples);
        let app_settings = crate::settings::get_settings(&self.app_handle);
        let instructions = build_openai_realtime_agent_transcription_prompt(
            prompt,
            language,
            translate_to_english,
            &app_settings.custom_prompt_variables,
        );

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "OpenAI Realtime STT request model={} pcm_bytes={}",
                    settings.model_id,
                    pcm_bytes.len()
                ),
            );
        }

        let mut request = openai_realtime_ws_url(&settings.model_id)
            .into_client_request()
            .map_err(|e| anyhow!("Failed to create OpenAI Realtime request: {}", e))?;
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", api_key.trim())
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI auth header: {}", e))?,
        );
        request.headers_mut().insert(
            "OpenAI-Safety-Identifier",
            "aivorelay-remote-stt"
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI safety identifier header: {}", e))?,
        );

        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(request),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to OpenAI Realtime WebSocket"))?
        .map_err(|e| anyhow!("Failed to connect to OpenAI Realtime WebSocket: {}", e))?;
        let (mut write, mut read) = stream.split();

        let session_update =
            build_openai_realtime_agent_session_update(&settings.model_id, &instructions);
        write
            .send(Message::Text(session_update.to_string().into()))
            .await
            .map_err(|e| anyhow!("Failed to send OpenAI Realtime session update: {}", e))?;
        self.wait_for_openai_realtime_event(
            settings,
            &mut read,
            "session.updated",
            "session update",
            started,
            api_key,
        )
        .await?;

        for chunk in pcm_bytes.chunks(OPENAI_REALTIME_AUDIO_CHUNK_BYTES) {
            let append = serde_json::json!({
                "type": "input_audio_buffer.append",
                "audio": BASE64_STANDARD.encode(chunk)
            });
            write
                .send(Message::Text(append.to_string().into()))
                .await
                .map_err(|e| anyhow!("Failed to send OpenAI Realtime audio chunk: {}", e))?;
        }

        write
            .send(Message::Text(
                serde_json::json!({ "type": "input_audio_buffer.commit" })
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to commit OpenAI Realtime audio buffer: {}", e))?;
        self.wait_for_openai_realtime_event(
            settings,
            &mut read,
            "input_audio_buffer.committed",
            "audio commit",
            started,
            api_key,
        )
        .await?;

        let response_create = serde_json::json!({
            "type": "response.create",
            "response": {
                "output_modalities": ["text"],
                "instructions": instructions
            }
        });
        write
            .send(Message::Text(response_create.to_string().into()))
            .await
            .map_err(|e| anyhow!("Failed to create OpenAI Realtime response: {}", e))?;
        write
            .flush()
            .await
            .map_err(|e| anyhow!("Failed to flush OpenAI Realtime stream: {}", e))?;

        let mut deltas = String::new();
        let mut final_text: Option<String> = None;

        loop {
            let frame = timeout(
                Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
                read.next(),
            )
            .await
            .map_err(|_| anyhow!("OpenAI Realtime WebSocket read timed out"))?;
            let Some(frame) = frame else {
                break;
            };
            let frame =
                frame.map_err(|e| anyhow!("OpenAI Realtime WebSocket read failed: {}", e))?;

            let Message::Text(text) = frame else {
                continue;
            };
            let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                let preview = redacted_remote_stt_snippet(text.as_ref(), api_key, 200);
                anyhow!(
                    "Invalid OpenAI Realtime WebSocket payload: {} (body: {})",
                    e,
                    preview
                )
            })?;
            let msg_type = payload
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            if msg_type == "error" {
                let raw_message =
                    parse_provider_error_value(&payload, "OpenAI Realtime returned an error");
                self.record_error(
                    settings,
                    remote_stt_log_value(
                        &raw_message,
                        api_key,
                        settings.unsafe_log_secrets,
                    ),
                );
                return Err(anyhow!(redact_remote_stt_api_key(
                    &raw_message,
                    api_key,
                )));
            }

            if msg_type == "response.output_text.delta" {
                if let Some(delta) = payload.get("delta").and_then(|v| v.as_str()) {
                    deltas.push_str(delta);
                }
            } else if msg_type == "response.output_text.done" {
                if let Some(text) = payload.get("text").and_then(|v| v.as_str()) {
                    final_text = Some(text.to_string());
                }
            } else if msg_type == "response.done" {
                break;
            }
        }

        let text = final_text.unwrap_or(deltas).trim().to_string();
        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!("OpenAI Realtime STT success output_len={}", text.len()),
            );
        }
        Ok(text)
    }

    async fn transcribe_openai_realtime_translate(
        &self,
        settings: &RemoteSttSettings,
        audio_samples: &[f32],
        prompt: Option<String>,
        language: Option<String>,
        translate_to_english: bool,
        api_key: &str,
    ) -> Result<String> {
        let target_language = if translate_to_english {
            "en".to_string()
        } else {
            resolve_explicit_realtime_language(language).ok_or_else(|| {
                anyhow!(
                    "{} requires an output target language or a detectable OS input language. Input speech can be multilingual, but same-language STT still needs AivoRelay to choose the output language. Auto is resolved from the current OS input language for this model; select the spoken language manually if OS input detection fails.",
                    OPENAI_REALTIME_TRANSLATE_MODEL
                )
            })?
        };
        let pcm_bytes = resample_16khz_f32_to_24khz_pcm16(audio_samples);

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "OpenAI Realtime Translate request model={} target_language={} pcm_bytes={}",
                    settings.model_id,
                    target_language,
                    pcm_bytes.len()
                ),
            );
        }

        let mut request = OPENAI_REALTIME_TRANSLATE_WS_URL
            .into_client_request()
            .map_err(|e| anyhow!("Failed to create OpenAI Realtime Translate request: {}", e))?;
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", api_key.trim())
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI auth header: {}", e))?,
        );
        request.headers_mut().insert(
            "OpenAI-Safety-Identifier",
            "aivorelay-remote-stt"
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI safety identifier header: {}", e))?,
        );

        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(request),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to OpenAI Realtime Translate WebSocket"))?
        .map_err(|e| {
            anyhow!(
                "Failed to connect to OpenAI Realtime Translate WebSocket: {}",
                e
            )
        })?;
        let (mut write, mut read) = stream.split();

        let session_update = serde_json::json!({
            "type": "session.update",
            "session": {
                "audio": {
                    "output": {
                        "language": target_language
                    }
                }
            }
        });
        write
            .send(Message::Text(session_update.to_string().into()))
            .await
            .map_err(|e| {
                anyhow!(
                    "Failed to send OpenAI Realtime Translate session update: {}",
                    e
                )
            })?;

        let prompt_text = prompt
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("");
        if !prompt_text.is_empty() && settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                "OpenAI Realtime Translate does not expose prompt instructions; using language-only session configuration.".to_string(),
            );
        }

        for chunk in pcm_bytes.chunks(OPENAI_REALTIME_AUDIO_CHUNK_BYTES) {
            let append = serde_json::json!({
                "type": "session.input_audio_buffer.append",
                "audio": BASE64_STANDARD.encode(chunk)
            });
            write
                .send(Message::Text(append.to_string().into()))
                .await
                .map_err(|e| {
                    anyhow!(
                        "Failed to send OpenAI Realtime Translate audio chunk: {}",
                        e
                    )
                })?;
        }

        // Translation sessions use session.close as their end-of-input signal.
        // It flushes pending audio and must be followed by reads through session.closed.
        write
            .send(Message::Text(
                serde_json::json!({ "type": "session.close" })
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to close OpenAI Realtime Translate session: {}", e))?;
        write
            .flush()
            .await
            .map_err(|e| anyhow!("Failed to flush OpenAI Realtime Translate stream: {}", e))?;

        let mut output_text = String::new();
        let mut input_text = String::new();
        let close_deadline = Instant::now() + Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS);

        loop {
            let now = Instant::now();
            if now >= close_deadline {
                return Err(anyhow!(
                    "OpenAI Realtime Translate timed out waiting for session.closed"
                ));
            }
            let wait = close_deadline.saturating_duration_since(now);
            let frame = match timeout(wait, read.next()).await {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    return Err(anyhow!(
                        "OpenAI Realtime Translate WebSocket closed before session.closed"
                    ));
                }
                Err(_) => {
                    return Err(anyhow!(
                        "OpenAI Realtime Translate timed out waiting for session.closed"
                    ))
                }
            };
            let frame = frame
                .map_err(|e| anyhow!("OpenAI Realtime Translate WebSocket read failed: {}", e))?;

            let Message::Text(text) = frame else {
                continue;
            };
            let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                let preview = redacted_remote_stt_snippet(text.as_ref(), api_key, 200);
                anyhow!(
                    "Invalid OpenAI Realtime Translate WebSocket payload: {} (body: {})",
                    e,
                    preview
                )
            })?;
            let msg_type = payload
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            if msg_type == "error" {
                let raw_message = parse_provider_error_value(
                    &payload,
                    "OpenAI Realtime Translate returned an error",
                );
                self.record_error(
                    settings,
                    remote_stt_log_value(
                        &raw_message,
                        api_key,
                        settings.unsafe_log_secrets,
                    ),
                );
                return Err(anyhow!(redact_remote_stt_api_key(
                    &raw_message,
                    api_key,
                )));
            }

            if msg_type == "session.output_transcript.delta" {
                if let Some(delta) = payload.get("delta").and_then(|v| v.as_str()) {
                    output_text.push_str(delta);
                }
            } else if msg_type == "session.input_transcript.delta" {
                if let Some(delta) = payload.get("delta").and_then(|v| v.as_str()) {
                    input_text.push_str(delta);
                }
            } else if msg_type == "session.closed" {
                break;
            }
        }

        let text = if output_text.trim().is_empty() {
            input_text
        } else {
            output_text
        }
        .trim()
        .to_string();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "OpenAI Realtime Translate success output_len={}",
                    text.len()
                ),
            );
        }
        Ok(text)
    }

    async fn wait_for_openai_realtime_event<R>(
        &self,
        settings: &RemoteSttSettings,
        read: &mut R,
        expected_type: &str,
        action: &str,
        _started: Instant,
        api_key: &str,
    ) -> Result<()>
    where
        R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        loop {
            let frame = timeout(
                Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
                read.next(),
            )
            .await
            .map_err(|_| anyhow!("OpenAI Realtime {} timed out", action))?;
            let Some(frame) = frame else {
                return Err(anyhow!(
                    "OpenAI Realtime WebSocket closed during {}",
                    action
                ));
            };
            let frame =
                frame.map_err(|e| anyhow!("OpenAI Realtime WebSocket read failed: {}", e))?;
            let Message::Text(text) = frame else {
                continue;
            };
            let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                let preview = redacted_remote_stt_snippet(text.as_ref(), api_key, 200);
                anyhow!(
                    "Invalid OpenAI Realtime WebSocket payload: {} (body: {})",
                    e,
                    preview
                )
            })?;
            let msg_type = payload
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if msg_type == expected_type {
                return Ok(());
            }
            if msg_type == "error" {
                let raw_message =
                    parse_provider_error_value(&payload, "OpenAI Realtime returned an error");
                self.record_error(
                    settings,
                    remote_stt_log_value(
                        &raw_message,
                        api_key,
                        settings.unsafe_log_secrets,
                    ),
                );
                return Err(anyhow!(redact_remote_stt_api_key(
                    &raw_message,
                    api_key,
                )));
            }
        }
    }

    pub async fn test_connection(
        &self,
        settings: &RemoteSttSettings,
        base_url: &str,
    ) -> Result<()> {
        if settings.provider_preset == "codex" {
            return super::astra_stt::check_login().await;
        }
        if settings.provider_preset == "antigravity" {
            return super::gemini_llm_stt::check_antigravity_login().await;
        }
        let override_base_url = (!base_url.trim().is_empty()).then_some(base_url.trim());
        let base_url =
            validate_remote_stt_base_url(settings, override_base_url).map_err(|message| {
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;

        // Pick the key for the server actually being tested: a Custom URL typed
        // but not saved yet must not receive the saved server's key.
        let mut key_settings = settings.clone();
        key_settings.base_url = base_url.to_string();
        let api_key = get_remote_stt_api_key_for_request(&key_settings).map_err(|e| {
            let message = e.to_string();
            self.record_error(settings, message.clone());
            anyhow!(message)
        })?;

        if settings.provider_preset == REMOTE_STT_PRESET_RESON8
            || base_url == REMOTE_STT_RESON8_BASE_URL
        {
            let message = "Reson8 does not provide a /models connection-test endpoint. Save your API key and verify it by recording or transcribing a file.".to_string();
            self.record_info(settings, message.clone());
            return Err(anyhow!(message));
        }

        if settings.provider_preset == REMOTE_STT_PRESET_ELEVENLABS
            || base_url == REMOTE_STT_ELEVENLABS_BASE_URL
            || is_elevenlabs_scribe_model(&settings.model_id)
        {
            let message = "ElevenLabs Speech-to-Text does not provide a /models connection-test endpoint. Save your API key and verify it by recording or transcribing a file.".to_string();
            self.record_info(settings, message.clone());
            return Err(anyhow!(message));
        }

        let (target, request) =
            build_test_connection_request(&self.client, settings, &base_url, &api_key.value)
                .map_err(|e| {
                    let message = e.to_string();
                    self.record_error(settings, message.clone());
                    anyhow!(message)
                })?;

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Remote STT test request base_url={} url={}",
                    base_url, target.url
                ),
            );
        }

        let start = Instant::now();
        let response = request
            .send()
            .await
            .map_err(|e| {
                let message = format!("Remote STT test request failed: {}", e);
                self.record_error(settings, message.clone());
                anyhow!(message)
            })?;

        let status = response.status();
        let elapsed_ms = start.elapsed().as_millis();

        if settings.debug_mode == RemoteSttDebugMode::Verbose {
            self.record_info(
                settings,
                format!(
                    "Remote STT test response status={} elapsed_ms={}",
                    status, elapsed_ms
                ),
            );
        }

        if !status.is_success() {
            let body = response.bytes().await.unwrap_or_default();
            let snippet = remote_stt_log_snippet(
                &String::from_utf8_lossy(&body),
                &api_key.value,
                500,
                settings.unsafe_log_secrets,
            );
            let diagnostic = format!(
                "Remote STT test failed: status={} elapsed_ms={} body_snippet={}",
                status, elapsed_ms, snippet
            );
            self.record_error(settings, diagnostic);
            if target.auth == RemoteSttTestAuth::VertexCountTokens
                && status == reqwest::StatusCode::UNAUTHORIZED
            {
                return Err(anyhow!(super::gemini_llm_stt::VERTEX_KEY_REJECTED));
            }
            return Err(anyhow!(redact_remote_stt_api_key(
                &parse_provider_error(&body, status),
                &api_key.value,
            )));
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteSttTestAuth {
    Bearer,
    GoogleApiKey,
    /// The Google key header on a POST: Vertex AI is tested with `countTokens`.
    VertexCountTokens,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteSttTestConnectionTarget {
    url: String,
    auth: RemoteSttTestAuth,
}

fn is_google_gemini_direct_model(model_id: &str) -> bool {
    let model_id = model_id.trim();
    model_id.eq_ignore_ascii_case(REMOTE_STT_GOOGLE_DEFAULT_MODEL)
        || model_id.eq_ignore_ascii_case(
            crate::managers::gemini_realtime::GEMINI_LIVE_GOOGLE_DEFAULT_MODEL,
        )
}

fn is_google_gemini_base_url(base_url: &str) -> bool {
    let normalized = base_url.trim().trim_end_matches('/');
    normalized.eq_ignore_ascii_case(REMOTE_STT_GOOGLE_BASE_URL)
        || reqwest::Url::parse(normalized)
            .ok()
            .and_then(|url| {
                url.host_str()
                    .map(|host| host.eq_ignore_ascii_case("generativelanguage.googleapis.com"))
            })
            .unwrap_or(false)
}

fn is_vercel_ai_gateway_base_url(base_url: &str) -> bool {
    let normalized = base_url.trim().trim_end_matches('/');
    normalized.eq_ignore_ascii_case(REMOTE_STT_VERCEL_BASE_URL)
        || reqwest::Url::parse(normalized)
            .ok()
            .and_then(|url| {
                url.host_str()
                    .map(|host| host.eq_ignore_ascii_case("ai-gateway.vercel.sh"))
            })
            .unwrap_or(false)
}

fn vercel_test_connection_url(base_url: &str) -> String {
    let normalized = base_url.trim().trim_end_matches('/');
    if let Ok(url) = reqwest::Url::parse(normalized) {
        if url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("ai-gateway.vercel.sh"))
        {
            // Keep the configured scheme and port: a Custom URL on this host
            // (for example a local tunnel) must be tested where its key lives.
            let origin = url.origin().ascii_serialization();
            if origin != "null" {
                return format!("{}/v1/credits", origin);
            }
        }
        if let Some(prefix) = normalized.strip_suffix("/v4/ai") {
            return format!("{}/v1/credits", prefix.trim_end_matches('/'));
        }
        let origin = url.origin().ascii_serialization();
        if origin != "null" {
            return format!("{}/v1/credits", origin);
        }
    }
    VERCEL_AI_GATEWAY_CREDITS_URL.to_string()
}

fn build_test_connection_target(
    settings: &RemoteSttSettings,
    base_url: &str,
) -> RemoteSttTestConnectionTarget {
    let normalized_base_url = base_url.trim().trim_end_matches('/');

    if settings.provider_preset == REMOTE_STT_PRESET_VERCEL {
        return RemoteSttTestConnectionTarget {
            url: vercel_test_connection_url(normalized_base_url),
            auth: RemoteSttTestAuth::Bearer,
        };
    }

    // Vertex AI has no model list for API keys; `countTokens` is free.
    if settings.provider_preset == REMOTE_STT_PRESET_VERTEX {
        let model = match settings.model_id.trim() {
            model if is_gemini_llm_stt(REMOTE_STT_PRESET_VERTEX, model) => model,
            _ => GEMINI_NEON_MODEL,
        };
        return RemoteSttTestConnectionTarget {
            url: format!("{}/models/{}:countTokens", normalized_base_url, model),
            auth: RemoteSttTestAuth::VertexCountTokens,
        };
    }

    if settings.provider_preset == REMOTE_STT_PRESET_GOOGLE {
        return RemoteSttTestConnectionTarget {
            url: format!("{}/models", normalized_base_url),
            auth: RemoteSttTestAuth::GoogleApiKey,
        };
    }

    // OpenRouter /models is public; /key is the authenticated key check.
    if settings.provider_preset == "openrouter" {
        return RemoteSttTestConnectionTarget {
            url: format!("{}/key", normalized_base_url),
            auth: RemoteSttTestAuth::Bearer,
        };
    }

    if is_vercel_ai_gateway_base_url(normalized_base_url) {
        return RemoteSttTestConnectionTarget {
            url: vercel_test_connection_url(normalized_base_url),
            auth: RemoteSttTestAuth::Bearer,
        };
    }

    if is_google_gemini_base_url(normalized_base_url)
        || is_google_gemini_direct_model(&settings.model_id)
    {
        return RemoteSttTestConnectionTarget {
            url: format!("{}/models", normalized_base_url),
            auth: RemoteSttTestAuth::GoogleApiKey,
        };
    }

    RemoteSttTestConnectionTarget {
        url: format!("{}/models", normalized_base_url),
        auth: RemoteSttTestAuth::Bearer,
    }
}

/// Builds the authenticated test request. The key is only attached when the
/// request goes to the same origin (scheme, host, effective port) as the base
/// URL the key was chosen for.
fn build_test_connection_request(
    client: &reqwest::Client,
    settings: &RemoteSttSettings,
    base_url: &str,
    api_key: &str,
) -> Result<(RemoteSttTestConnectionTarget, reqwest::RequestBuilder)> {
    let target = build_test_connection_target(settings, base_url);
    let key_origin = reqwest::Url::parse(base_url.trim())
        .map_err(|_| anyhow!("The Remote STT base URL is not a valid URL."))?;
    let target_origin = reqwest::Url::parse(&target.url)
        .map_err(|_| anyhow!("The connection test URL is not a valid URL."))?;
    if !same_origin(&key_origin, &target_origin) {
        bail!(
            "The connection test would go to {} instead of {}, so the API key was not sent.",
            target_origin.origin().ascii_serialization(),
            key_origin.origin().ascii_serialization()
        );
    }
    let api_key = api_key.trim();
    let request = match target.auth {
        RemoteSttTestAuth::Bearer => client.get(&target.url).bearer_auth(api_key),
        RemoteSttTestAuth::GoogleApiKey => {
            client.get(&target.url).header("x-goog-api-key", api_key)
        }
        RemoteSttTestAuth::VertexCountTokens => client
            .post(&target.url)
            .header("x-goog-api-key", api_key)
            .json(&serde_json::json!({
                "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }],
            })),
    };
    Ok((target, request))
}

/// Scheme, host and effective port are equal.
fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && a.port_or_known_default() == b.port_or_known_default()
}

const MAX_SAME_ORIGIN_REDIRECTS: usize = 10;

/// Decides one redirect hop for an authenticated request: follow it only while
/// it stays on the origin of the first request.
fn redirect_stays_on_origin(first: &reqwest::Url, next: &reqwest::Url, hops: usize) -> bool {
    hops < MAX_SAME_ORIGIN_REDIRECTS && same_origin(first, next)
}

/// Redirect policy for clients that send API keys in headers: a redirect that
/// leaves the original scheme, host or port is not followed (the redirect
/// response is returned instead), so the key never reaches another server.
pub(crate) fn same_origin_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let hops = attempt.previous().len();
        let allowed = attempt
            .previous()
            .first()
            .is_some_and(|first| redirect_stays_on_origin(first, attempt.url(), hops));
        if allowed {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Test helper: sends one request with `header` through `client` to a local
/// server that answers with a redirect to another local port. Returns the
/// status the client ended with and whether anything reached the other port.
#[cfg(test)]
pub(crate) fn cross_origin_redirect_probe(
    client: reqwest::Client,
    header: (&'static str, &'static str),
) -> (u16, bool) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other_port = other.local_addr().unwrap().port();
    other.set_nonblocking(true).unwrap();
    let origin = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin_port = origin.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = origin.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf);
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{other_port}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).unwrap();
    });

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let status = runtime.block_on(async {
        client
            .get(format!("http://127.0.0.1:{origin_port}/v1/models"))
            .header(header.0, header.1)
            .send()
            .await
            .unwrap()
            .status()
    });
    server.join().unwrap();
    (status.as_u16(), other.accept().is_ok())
}

pub use super::remote_stt_keys::{get_remote_stt_api_key, has_remote_stt_api_key};
use super::remote_stt_keys::{get_remote_stt_api_key_for_request, remote_stt_api_key_provider_label};

#[cfg(test)]
mod tests {
    use super::{
        build_elevenlabs_prerecorded_request, build_google_gemini_request,
        build_test_connection_request, build_test_connection_target, redirect_stays_on_origin,
        elevenlabs_prerecorded_text_fields, sanitize_elevenlabs_prerecorded_keyterms,
        with_elevenlabs_zero_retention_hint,
        ElevenLabsPrerecordedOptions,
        build_google_gemini_request_body, build_openai_audio_multipart_text_fields,
        build_openai_realtime_agent_session_update,
        build_reson8_prerecorded_request, build_vercel_gemini_request,
        build_vercel_gemini_request_body, elevenlabs_prerecorded_endpoint_url,
        gemini_file_request_timeout, is_elevenlabs_scribe_model,
        parse_elevenlabs_prerecorded_response, parse_google_gemini_response,
        redact_remote_stt_api_key, remote_stt_api_key_redaction_marker, remote_stt_log_value,
        resolve_reson8_language, supports_subtitle_timestamps,
        supports_translation, uses_plural_language_hints,
        validate_google_gemini_inline_request_size, ElevenLabsPrerecordedResponse,
        GoogleInteractionsTranscriptionResponse,
        RemoteSttTestAuth, RemoteSttTestConnectionTarget,
        Reson8PrerecordedResponse, TranscriptionResponse, GEMINI_FILE_REQUEST_TIMEOUT_GRACE_SECS,
        GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES,
    };
    use crate::managers::remote_stt_keys::remote_stt_api_key_user;
    use crate::url_security::{
        REMOTE_STT_ELEVENLABS_BASE_URL, REMOTE_STT_ELEVENLABS_DEFAULT_MODEL,
        REMOTE_STT_ELEVENLABS_FILE_MODEL, REMOTE_STT_GOOGLE_BASE_URL, REMOTE_STT_GROQ_BASE_URL,
        REMOTE_STT_OPENAI_BASE_URL, REMOTE_STT_PRESET_CUSTOM, REMOTE_STT_PRESET_GOOGLE,
        REMOTE_STT_PRESET_GROQ, REMOTE_STT_PRESET_OPENAI, REMOTE_STT_PRESET_VERCEL,
        REMOTE_STT_RESON8_BASE_URL, REMOTE_STT_VERCEL_BASE_URL,
    };
    use crate::gemini_config::{EffectiveGeminiConfig, GeminiRoute};
    use crate::settings::GeminiTranscriptionMode;

    fn gemini_config(route: GeminiRoute) -> EffectiveGeminiConfig {
        EffectiveGeminiConfig {
            language_code: Some("ru-RU".to_string()),
            language_warning: None,
            custom_vocabulary: vec!["Gemini".to_string(), "Kubernetes".to_string()],
            mode: GeminiTranscriptionMode::Verbatim,
            diarization: false,
            word_timestamps: true,
            max_duration_seconds: 1_800,
            route,
        }
    }

    fn remote_settings(provider_preset: &str) -> crate::settings::RemoteSttSettings {
        crate::settings::RemoteSttSettings {
            base_url: "https://example.com".to_string(),
            provider_preset: provider_preset.to_string(),
            allow_insecure_http: false,
            model_id: "test-model".to_string(),
            debug_capture: false,
            debug_mode: crate::settings::RemoteSttDebugMode::Normal,
            unsafe_log_secrets: false,
        }
    }

    #[test]
    fn realtime_agent_session_update_uses_selected_model() {
        let legacy = build_openai_realtime_agent_session_update(" gpt-realtime-2 ", "test");
        assert_eq!(legacy["session"]["model"], "gpt-realtime-2");

        let latest = build_openai_realtime_agent_session_update("gpt-realtime-2.1", "test");
        assert_eq!(latest["session"]["model"], "gpt-realtime-2.1");
    }

    #[test]
    fn gpt_realtime_2_supports_remote_stt_translation() {
        assert!(supports_translation("gpt-realtime-2"));
    }

    #[test]
    fn gpt_realtime_2_1_supports_remote_stt_translation() {
        assert!(supports_translation("gpt-realtime-2.1"));
    }

    #[test]
    fn gpt_realtime_translate_supports_remote_stt_translation() {
        assert!(supports_translation("gpt-realtime-translate"));
    }

    #[test]
    fn whisper_turbo_still_does_not_support_remote_stt_translation() {
        assert!(!supports_translation("whisper-large-v3-turbo"));
    }

    #[test]
    fn gpt_transcribe_uses_plural_language_hints_without_translation() {
        assert!(uses_plural_language_hints("gpt-transcribe"));
        assert!(!uses_plural_language_hints("gpt-live-transcribe"));
        assert!(!supports_translation("gpt-transcribe"));
        assert!(!supports_translation("gpt-live-transcribe"));
        assert!(!supports_translation("gpt-realtime-whisper"));
    }

    #[test]
    fn openai_and_groq_translations_omit_language_field_while_transcriptions_keep_it() {
        let openai_translation = build_openai_audio_multipart_text_fields(
            "whisper-1",
            "json",
            true,
            Some("ru"),
            Some("  Technical terms  "),
        );
        assert_eq!(
            openai_translation,
            vec![
                ("model", "whisper-1".to_string()),
                ("response_format", "json".to_string()),
                ("prompt", "Technical terms".to_string()),
            ]
        );

        let groq_translation = build_openai_audio_multipart_text_fields(
            "whisper-large-v3",
            "verbose_json",
            true,
            Some("ru"),
            None,
        );
        assert_eq!(
            groq_translation,
            vec![
                ("model", "whisper-large-v3".to_string()),
                ("response_format", "verbose_json".to_string()),
            ]
        );

        let transcription = build_openai_audio_multipart_text_fields(
            "whisper-1",
            "json",
            false,
            Some("ru"),
            Some("  Technical terms  "),
        );
        assert_eq!(
            transcription,
            vec![
                ("model", "whisper-1".to_string()),
                ("response_format", "json".to_string()),
                ("language", "ru".to_string()),
                ("prompt", "Technical terms".to_string()),
            ]
        );

        let zh_transcription = build_openai_audio_multipart_text_fields(
            "whisper-large-v3",
            "json",
            false,
            Some("zh-Hans"),
            Some("   "),
        );
        assert_eq!(
            zh_transcription,
            vec![
                ("model", "whisper-large-v3".to_string()),
                ("response_format", "json".to_string()),
                ("language", "zh".to_string()),
            ]
        );

        let auto_transcription = build_openai_audio_multipart_text_fields(
            "whisper-1",
            "json",
            false,
            Some("auto"),
            None,
        );
        assert_eq!(
            auto_transcription,
            vec![
                ("model", "whisper-1".to_string()),
                ("response_format", "json".to_string()),
            ]
        );

        let plural_transcription = build_openai_audio_multipart_text_fields(
            "gpt-transcribe",
            "json",
            false,
            Some("ru"),
            None,
        );
        assert_eq!(
            plural_transcription,
            vec![
                ("model", "gpt-transcribe".to_string()),
                ("response_format", "json".to_string()),
                ("languages[]", "ru".to_string()),
            ]
        );
    }

    #[test]
    fn subtitle_timestamps_require_non_realtime_whisper_endpoint() {
        assert!(supports_subtitle_timestamps("whisper-1"));
        assert!(supports_subtitle_timestamps("whisper-large-v3"));
        assert!(supports_subtitle_timestamps(
            "google/gemini-3.5-transcribe"
        ));
        assert!(supports_subtitle_timestamps("gemini-3.5-transcribe"));
        assert!(!supports_subtitle_timestamps("gpt-transcribe"));
        assert!(!supports_subtitle_timestamps("gpt-realtime-whisper"));
        assert!(!supports_subtitle_timestamps("gpt-realtime-2.1"));
    }

    #[test]
    fn vercel_gemini_request_matches_gateway_transcription_v4_contract() {
        let body = build_vercel_gemini_request_body(
            "AQIDBA==".to_string(),
            "audio/wav",
            &gemini_config(GeminiRoute::VercelGateway),
        );
        assert_eq!(
            body,
            serde_json::json!({
                "audio": "AQIDBA==",
                "mediaType": "audio/wav",
                "providerOptions": {
                    "google": {
                        "languageCodes": ["ru-RU"],
                        "customVocabulary": ["Gemini", "Kubernetes"],
                        "mode": "VERBATIM",
                        "wordTimestamp": true
                    }
                }
            })
        );

        let request = build_vercel_gemini_request(
            &reqwest::Client::new(),
            REMOTE_STT_VERCEL_BASE_URL,
            "test-vercel-key",
            &body,
        )
        .build()
        .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://ai-gateway.vercel.sh/v4/ai/transcription-model"
        );
        assert_eq!(request.headers()["authorization"], "Bearer test-vercel-key");
        assert_eq!(request.headers()["ai-gateway-protocol-version"], "0.0.1");
        assert_eq!(request.headers()["ai-gateway-auth-method"], "api-key");
        assert_eq!(
            request.headers()["ai-transcription-model-specification-version"],
            "4"
        );
        assert_eq!(
            request.headers()["ai-model-id"],
            "google/gemini-3.5-transcribe"
        );
        assert_eq!(request.headers()["content-type"], "application/json");
        let wire_body: serde_json::Value = serde_json::from_slice(
            request.body().unwrap().as_bytes().unwrap(),
        )
        .unwrap();
        assert_eq!(wire_body, body);
    }

    #[test]
    fn direct_google_gemini_request_matches_interactions_contract() {
        let body = build_google_gemini_request_body(
            "AQIDBA==".to_string(),
            "audio/wav",
            &gemini_config(GeminiRoute::GoogleDirect),
        );
        assert_eq!(
            body,
            serde_json::json!({
                "model": "gemini-3.5-transcribe",
                "input": [{
                    "type": "audio",
                    "data": "AQIDBA==",
                    "mime_type": "audio/wav"
                }],
                "generation_config": {
                    "transcription_config": {
                        "language_codes": ["ru-RU"],
                        "custom_vocabulary": ["Gemini", "Kubernetes"],
                        "mode": {
                            "type": "verbatim",
                            "timestamp_granularities": ["word"]
                        }
                    }
                }
            })
        );

        let request = build_google_gemini_request(
            &reqwest::Client::new(),
            REMOTE_STT_GOOGLE_BASE_URL,
            "test-google-key",
            serde_json::to_vec(&body).unwrap(),
        )
        .build()
        .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://generativelanguage.googleapis.com/v1beta/interactions"
        );
        assert_eq!(request.headers()["x-goog-api-key"], "test-google-key");
        assert!(request.headers().get("authorization").is_none());
        assert_eq!(request.headers()["content-type"], "application/json");
        let wire_body: serde_json::Value = serde_json::from_slice(
            request.body().unwrap().as_bytes().unwrap(),
        )
        .unwrap();
        assert_eq!(wire_body, body);
    }

    #[test]
    fn direct_google_inline_limit_checks_exact_serialized_request_boundaries() {
        let request_with_size = |target_size: usize| {
            let config = gemini_config(GeminiRoute::GoogleDirect);
            let empty_body = build_google_gemini_request_body(String::new(), "audio/wav", &config);
            let fixed_size = serde_json::to_vec(&empty_body).unwrap().len();
            let body = build_google_gemini_request_body(
                "A".repeat(target_size - fixed_size),
                "audio/wav",
                &config,
            );
            let serialized = serde_json::to_vec(&body).unwrap();
            assert_eq!(serialized.len(), target_size);
            serialized
        };

        assert!(validate_google_gemini_inline_request_size(request_with_size(
            GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES - 1,
        ))
        .is_ok());

        let at_limit = validate_google_gemini_inline_request_size(request_with_size(
            GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES,
        ))
        .unwrap_err();
        assert!(at_limit.to_string().contains("up to 20 MB"));
        assert!(at_limit
            .to_string()
            .contains("20.00 MB (20000000 bytes)"));

        assert!(validate_google_gemini_inline_request_size(request_with_size(
            GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES + 1,
        ))
        .is_err());
    }

    #[test]
    fn vercel_gemini_route_does_not_use_google_inline_request_limit() {
        let body = build_vercel_gemini_request_body(
            "A".repeat(GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES),
            "audio/wav",
            &gemini_config(GeminiRoute::VercelGateway),
        );
        let request = build_vercel_gemini_request(
            &reqwest::Client::new(),
            REMOTE_STT_VERCEL_BASE_URL,
            "test-vercel-key",
            &body,
        )
        .build()
        .unwrap();

        assert!(request.body().unwrap().as_bytes().unwrap().len()
            > GOOGLE_GEMINI_INLINE_REQUEST_LIMIT_BYTES);
    }

    #[test]
    fn gemini_request_omits_disabled_optional_fields() {
        let config = EffectiveGeminiConfig {
            language_code: None,
            language_warning: None,
            custom_vocabulary: vec![],
            mode: GeminiTranscriptionMode::Smart,
            diarization: false,
            word_timestamps: false,
            max_duration_seconds: 3_600,
            route: GeminiRoute::GoogleDirect,
        };
        let vercel = build_vercel_gemini_request_body("AQID".to_string(), "audio/wav", &config);
        assert!(vercel["providerOptions"]["google"].get("languageCodes").is_none());
        assert!(vercel["providerOptions"]["google"].get("wordTimestamp").is_none());
        assert!(vercel["providerOptions"]["google"].get("diarization").is_none());
        assert_eq!(vercel["providerOptions"]["google"]["mode"], "SMART");

        let google = build_google_gemini_request_body("AQID".to_string(), "audio/wav", &config);
        assert_eq!(google["generation_config"]["transcription_config"]["mode"], "smart");
    }

    #[test]
    fn direct_google_verbatim_feature_payloads_are_independent_and_composable() {
        let base = EffectiveGeminiConfig {
            language_code: None,
            language_warning: None,
            custom_vocabulary: vec![],
            mode: GeminiTranscriptionMode::Verbatim,
            diarization: false,
            word_timestamps: false,
            max_duration_seconds: 3_600,
            route: GeminiRoute::GoogleDirect,
        };

        let timestamps = build_google_gemini_request_body(
            "AQID".to_string(),
            "audio/wav",
            &EffectiveGeminiConfig { word_timestamps: true, ..base.clone() },
        );
        assert_eq!(
            timestamps["generation_config"]["transcription_config"]["mode"],
            serde_json::json!({
                "type": "verbatim",
                "timestamp_granularities": ["word"]
            })
        );

        let diarization = build_google_gemini_request_body(
            "AQID".to_string(),
            "audio/wav",
            &EffectiveGeminiConfig { diarization: true, ..base.clone() },
        );
        assert_eq!(
            diarization["generation_config"]["transcription_config"]["mode"],
            serde_json::json!({
                "type": "verbatim",
                "diarization_mode": "speaker"
            })
        );

        let combined = build_google_gemini_request_body(
            "AQID".to_string(),
            "audio/wav",
            &EffectiveGeminiConfig {
                diarization: true,
                word_timestamps: true,
                ..base
            },
        );
        assert_eq!(
            combined["generation_config"]["transcription_config"]["mode"],
            serde_json::json!({
                "type": "verbatim",
                "diarization_mode": "speaker",
                "timestamp_granularities": ["word"]
            })
        );
    }

    #[test]
    fn direct_google_response_extracts_text_and_word_timestamps() {
        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "status": "completed",
                "steps": [{
                    "type": "model_output",
                    "content": [{
                        "type": "text",
                        "text": "The quick fox.",
                        "annotations": [
                            {
                                "type": "word_info",
                                "text": "The",
                                "start_offset": "0.100s",
                                "end_offset": "0.300s"
                            },
                            {
                                "type": "word_info",
                                "text": "quick",
                                "start_offset": "0.300s",
                                "end_offset": "0.600s"
                            },
                            {
                                "type": "word_info",
                                "text": "fox.",
                                "start_offset": "0.600s",
                                "end_offset": "1s"
                            }
                        ]
                    }]
                }]
            }))
            .unwrap();
        let parsed = parse_google_gemini_response(response);
        assert_eq!(parsed.text, "The quick fox.");
        assert_eq!(parsed.segments.len(), 1);
        assert_eq!(parsed.segments[0].text, "The quick fox.");
        assert_eq!(parsed.segments[0].start, 0.1);
        assert_eq!(parsed.segments[0].end, 1.0);
    }

    #[test]
    fn direct_google_response_concatenates_ordered_text_blocks_without_non_text() {
        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "steps": [{ "content": [
                    { "type": "text", "text": "First " },
                    { "type": "image", "text": "ignored" },
                    { "type": "text", "text": "second" }
                ] }, { "content": [{ "type": "text", "text": " third" }] }]
            }))
            .unwrap();
        let parsed = parse_google_gemini_response(response);
        assert_eq!(parsed.text, "First second third");

        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "output_text": "authoritative",
                "steps": [{ "content": [{ "type": "text", "text": "duplicate" }] }]
            }))
            .unwrap();
        assert_eq!(parse_google_gemini_response(response).text, "authoritative");
    }

    #[test]
    fn direct_google_response_preserves_speaker_changes() {
        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "output_text": "Hello there General Kenobi",
                "steps": [{ "content": [{
                    "type": "text",
                    "annotations": [
                        { "type": "word_info", "text": "Hello", "speaker": "spk_1", "start_offset": "0s", "end_offset": "0.2s" },
                        { "type": "word_info", "text": "there", "speaker": "spk_1", "start_offset": "0.2s", "end_offset": "0.4s" },
                        { "type": "word_info", "text": "General", "speaker": "spk_2", "start_offset": "0.5s", "end_offset": "0.8s" },
                        { "type": "word_info", "text": "Kenobi", "speaker": "spk_2", "start_offset": "0.8s", "end_offset": "1.1s" }
                    ]
                }] }]
            })).unwrap();
        let parsed = parse_google_gemini_response(response);
        assert_eq!(parsed.annotated_words.len(), 4);
        assert_eq!(parsed.speaker_blocks.len(), 2);
        assert_eq!(parsed.speaker_blocks[0].speaker_key, "spk_1");
        assert_eq!(parsed.speaker_blocks[0].text, "Hello there");
        assert_eq!(parsed.speaker_blocks[1].speaker_key, "spk_2");
        assert_eq!(parsed.speaker_blocks[1].text, "General Kenobi");
    }

    #[test]
    fn direct_google_diarization_does_not_require_timestamp_offsets() {
        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "output_text": "Hello there General Kenobi",
                "steps": [{ "content": [{
                    "type": "text",
                    "annotations": [
                        { "type": "word_info", "text": "Hello", "speaker": "spk_1" },
                        { "type": "word_info", "text": "there", "speaker": "spk_1" },
                        { "type": "word_info", "text": "General", "speaker": "spk_2" },
                        { "type": "word_info", "text": "Kenobi", "speaker": "spk_2" }
                    ]
                }] }]
            }))
            .unwrap();
        let parsed = parse_google_gemini_response(response);
        assert!(parsed.annotated_words.is_empty());
        assert!(parsed.segments.is_empty());
        assert_eq!(parsed.speaker_blocks.len(), 2);
        assert_eq!(parsed.speaker_blocks[0].text, "Hello there");
        assert_eq!(parsed.speaker_blocks[1].text, "General Kenobi");
    }

    #[test]
    fn direct_google_diarization_preserves_words_without_speaker_metadata() {
        let response: GoogleInteractionsTranscriptionResponse =
            serde_json::from_value(serde_json::json!({
                "output_text": "Hello there again",
                "steps": [{ "content": [{
                    "type": "text",
                    "annotations": [
                        { "type": "word_info", "text": "Hello", "speaker": "spk_1" },
                        { "type": "word_info", "text": "there" },
                        { "type": "word_info", "text": "again", "speaker": "spk_1" }
                    ]
                }] }]
            }))
            .unwrap();
        let parsed = parse_google_gemini_response(response);
        assert_eq!(parsed.speaker_blocks.len(), 3);
        assert_eq!(parsed.speaker_blocks[0].text, "Hello");
        assert_eq!(
            parsed.speaker_blocks[1].default_name.as_deref(),
            Some(crate::file_transcription_diarization::UNATTRIBUTED_SPEAKER_NAME)
        );
        assert_eq!(parsed.speaker_blocks[1].text, "there");
        assert_eq!(parsed.speaker_blocks[2].text, "again");
        assert_eq!(
            parsed
                .speaker_blocks
                .iter()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            parsed.text
        );
    }

    #[test]
    fn gemini_file_timeout_covers_the_supported_duration_plus_processing_margin() {
        let config = gemini_config(GeminiRoute::GoogleDirect);
        assert_eq!(
            gemini_file_request_timeout(&config),
            std::time::Duration::from_secs(
                config.max_duration_seconds + GEMINI_FILE_REQUEST_TIMEOUT_GRACE_SECS
            )
        );
    }

    #[test]
    fn verbose_json_segments_deserialize_with_real_timestamps() {
        let response: TranscriptionResponse = serde_json::from_value(serde_json::json!({
            "text": "Hello world.",
            "segments": [{ "start": 0.25, "end": 1.75, "text": "Hello world.", "id": 0 }]
        }))
        .unwrap();

        assert_eq!(response.segments.len(), 1);
        assert_eq!(response.segments[0].start, 0.25);
        assert_eq!(response.segments[0].end, 1.75);
    }

    #[test]
    fn provider_errors_redact_every_api_key_occurrence() {
        let key = "stt-secret-key";
        let safe = redact_remote_stt_api_key(
            &format!("Authorization: Bearer {key}; echoed again: {key}"),
            key,
        );

        assert!(!safe.contains(key));
        let marker = remote_stt_api_key_redaction_marker(key);
        assert_eq!(marker, "[redacted key, SHA-256: 384a8ae6f981e822]");
        assert_eq!(safe.matches(&marker).count(), 2);
    }

    #[test]
    fn unsafe_secret_logging_only_bypasses_log_redaction() {
        let key = "stt-secret-key";
        let provider_error = format!("Provider echoed {key}");

        assert!(!remote_stt_log_value(&provider_error, key, false).contains(key));
        assert_eq!(
            remote_stt_log_value(&provider_error, key, true),
            provider_error
        );
        assert!(!redact_remote_stt_api_key(&provider_error, key).contains(key));
    }

    #[test]
    fn reson8_prerecorded_request_uses_apikey_auth_and_raw_octet_stream_body() {
        let request = build_reson8_prerecorded_request(
            &reqwest::Client::new(),
            REMOTE_STT_RESON8_BASE_URL,
            "  test-reson8-key  ",
            Some("en"),
            vec![1, 2, 3, 4],
        )
        .unwrap()
        .build()
        .unwrap();

        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://api.reson8.dev/v1/speech-to-text/prerecorded?model=rumble-2&language=en"
        );
        assert_eq!(request.headers()["authorization"], "ApiKey test-reson8-key");
        assert_eq!(
            request.headers()["content-type"],
            "application/octet-stream"
        );
        assert_eq!(request.body().unwrap().as_bytes().unwrap(), &[1, 2, 3, 4]);
    }

    #[test]
    fn reson8_prerecorded_request_omits_language_when_absent_and_never_sends_auto() {
        assert_eq!(resolve_reson8_language(None), None);
        assert_eq!(resolve_reson8_language(Some("auto")), None);
        assert_eq!(resolve_reson8_language(Some(" AUTO ")), None);
        assert_eq!(resolve_reson8_language(Some("zh-Hans")), Some("zh".to_string()));
        assert_eq!(resolve_reson8_language(Some("no")), Some("nb".to_string()));
        assert_eq!(resolve_reson8_language(Some("tl")), Some("fil".to_string()));
        assert_eq!(resolve_reson8_language(Some("jw")), Some("jv".to_string()));
        assert_eq!(resolve_reson8_language(Some("he")), None);
        assert_eq!(resolve_reson8_language(Some("en,he")), Some("en".to_string()));

        let request = build_reson8_prerecorded_request(
            &reqwest::Client::new(),
            REMOTE_STT_RESON8_BASE_URL,
            "test-reson8-key",
            resolve_reson8_language(Some("auto")).as_deref(),
            vec![9],
        )
        .unwrap()
        .build()
        .unwrap();

        assert_eq!(
            request.url().as_str(),
            "https://api.reson8.dev/v1/speech-to-text/prerecorded?model=rumble-2"
        );
    }

    #[test]
    fn reson8_route_keeps_isolated_key_scope_and_conservative_capabilities() {
        let settings = remote_settings("reson8");
        assert_eq!(
            remote_stt_api_key_user(&settings).as_deref(),
            Some("remote_stt_api_key_reson8")
        );
        assert!(!supports_translation("rumble-2"));
        assert!(!supports_subtitle_timestamps("rumble-2"));
        let parsed: Reson8PrerecordedResponse =
            serde_json::from_value(serde_json::json!({ "text": "hello world" })).unwrap();
        assert_eq!(parsed.text, "hello world");
    }

    #[test]
    fn elevenlabs_route_isolates_key_scope_and_exposes_model_capabilities() {
        let settings = remote_settings("elevenlabs");
        assert_eq!(
            remote_stt_api_key_user(&settings).as_deref(),
            Some("remote_stt_api_key_elevenlabs")
        );
        assert!(is_elevenlabs_scribe_model(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL));
        assert!(is_elevenlabs_scribe_model(REMOTE_STT_ELEVENLABS_FILE_MODEL));
        assert!(!is_elevenlabs_scribe_model("whisper-1"));
        assert!(!supports_translation(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL));
        assert!(!supports_translation(REMOTE_STT_ELEVENLABS_FILE_MODEL));
        assert!(supports_subtitle_timestamps(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL));
        assert!(supports_subtitle_timestamps(REMOTE_STT_ELEVENLABS_FILE_MODEL));
    }

    #[test]
    fn elevenlabs_prerecorded_request_uses_xi_api_key_header_and_multipart_body() {
        let endpoint =
            elevenlabs_prerecorded_endpoint_url(REMOTE_STT_ELEVENLABS_BASE_URL).unwrap();
        assert_eq!(
            endpoint.as_str(),
            "https://api.elevenlabs.io/v1/speech-to-text"
        );

        let request = build_elevenlabs_prerecorded_request(
            &reqwest::Client::new(),
            REMOTE_STT_ELEVENLABS_BASE_URL,
            "  xi-secret-test-key  ",
            Some("en"),
            &ElevenLabsPrerecordedOptions::default(),
            vec![1, 2, 3, 4],
        )
        .unwrap()
        .build()
        .unwrap();

        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://api.elevenlabs.io/v1/speech-to-text"
        );
        assert_eq!(request.headers()["xi-api-key"], "xi-secret-test-key");
        assert!(request.headers().get("authorization").is_none());
        let content_type = request.headers()["content-type"].to_str().unwrap();
        assert!(content_type.starts_with("multipart/form-data; boundary="));
    }

    #[test]
    fn elevenlabs_prerecorded_request_sends_optional_fields_and_zero_retention() {
        let options = ElevenLabsPrerecordedOptions {
            keyterms: vec!["AIVORelay".to_string(), "Kubernetes".to_string()],
            no_verbatim: true,
            numbers_as_digits: true,
            tag_audio_events: false,
            zero_retention: true,
        };
        let fields = elevenlabs_prerecorded_text_fields(Some("en"), &options);
        let value = |name: &str| -> Vec<&str> {
            fields
                .iter()
                .filter(|(field, _)| *field == name)
                .map(|(_, value)| value.as_str())
                .collect()
        };
        assert_eq!(value("model_id"), vec![REMOTE_STT_ELEVENLABS_FILE_MODEL]);
        assert_eq!(value("tag_audio_events"), vec!["false"]);
        assert_eq!(value("language_code"), vec!["en"]);
        assert_eq!(value("no_verbatim"), vec!["true"]);
        assert_eq!(value("numbers_format"), vec!["digits"]);
        assert_eq!(value("keyterms"), vec!["AIVORelay", "Kubernetes"]);

        let defaults =
            elevenlabs_prerecorded_text_fields(None, &ElevenLabsPrerecordedOptions::default());
        assert!(defaults.iter().all(|(field, _)| !matches!(
            *field,
            "language_code" | "no_verbatim" | "numbers_format" | "keyterms"
        )));

        let request = build_elevenlabs_prerecorded_request(
            &reqwest::Client::new(),
            REMOTE_STT_ELEVENLABS_BASE_URL,
            "key",
            None,
            &options,
            vec![0; 4],
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://api.elevenlabs.io/v1/speech-to-text?enable_logging=false"
        );
    }

    #[test]
    fn elevenlabs_zero_retention_hint_only_for_retention_errors() {
        let body = br#"{"detail":{"message":"Zero retention mode (enable_logging=false) is only available to enterprise customers"}}"#;
        let hinted = with_elevenlabs_zero_retention_hint("refused".into(), body, true);
        assert!(hinted.contains("Don't let ElevenLabs keep data"));
        assert_eq!(
            with_elevenlabs_zero_retention_hint("refused".into(), body, false),
            "refused"
        );
        assert_eq!(
            with_elevenlabs_zero_retention_hint("bad key".into(), br#"{"detail":"invalid_api_key"}"#, true),
            "bad key"
        );
    }

    #[test]
    fn elevenlabs_prerecorded_keyterms_follow_documented_limits() {
        let mut terms = vec![
            " AIVORelay ".to_string(),
            "aivorelay".to_string(),
            "".to_string(),
            "one two three four five six".to_string(),
            "x".repeat(51),
            "bad[term]".to_string(),
            r"back\slash".to_string(),
            "one two three four five".to_string(),
        ];
        terms.extend((0..200).map(|index| format!("term{index}")));
        let sanitized = sanitize_elevenlabs_prerecorded_keyterms(&terms);
        assert_eq!(sanitized.len(), 100);
        assert_eq!(sanitized[0], "AIVORelay");
        assert_eq!(sanitized[1], "one two three four five");
        assert_eq!(sanitized[2], "term0");
    }

    #[test]
    fn elevenlabs_prerecorded_response_maps_word_timestamps_into_subtitle_segments() {
        let response: ElevenLabsPrerecordedResponse =
            serde_json::from_value(serde_json::json!({
                "language_code": "eng",
                "language_probability": 0.99,
                "text": "Hello world again.",
                "words": [
                    { "text": "Hello", "start": 0.10, "end": 0.45, "type": "word", "speaker_id": "speaker_0" },
                    { "text": " ", "start": 0.45, "end": 0.50, "type": "spacing", "speaker_id": "speaker_0" },
                    { "text": "world", "start": 0.50, "end": 0.90, "type": "word", "speaker_id": "speaker_0" },
                    { "text": " ", "start": 0.90, "end": 0.95, "type": "spacing", "speaker_id": "speaker_0" },
                    { "text": "again.", "start": 0.95, "end": 1.40, "type": "word", "speaker_id": "speaker_0" },
                    { "text": "(laughter)", "start": 1.40, "end": 1.80, "type": "audio_event" }
                ]
            }))
            .unwrap();

        let parsed = parse_elevenlabs_prerecorded_response(response);
        assert_eq!(parsed.text, "Hello world again.");
        assert_eq!(parsed.annotated_words.len(), 3);
        assert_eq!(parsed.segments.len(), 1);
        assert_eq!(parsed.segments[0].text, "Hello world again.");
        assert!((parsed.segments[0].start - 0.10).abs() < 1e-6);
        assert!((parsed.segments[0].end - 1.40).abs() < 1e-6);
    }

    #[test]
    fn elevenlabs_secret_redaction_strips_api_key_and_single_use_tokens() {
        let key = "xi-super-secret-key";
        let message = format!(
            "Connect failed for wss://api.elevenlabs.io/v1/speech-to-text/realtime?token=sutkn_abc123xyz with xi-api-key: {key}"
        );
        let safe = redact_remote_stt_api_key(&message, key);
        assert!(!safe.contains(key));
        assert!(!safe.contains("sutkn_abc123xyz"));
        assert!(safe.contains("sutkn_[REDACTED]"));
    }

    #[test]
    fn test_connection_request_uses_google_api_key_header_for_gemini() {
        let client = reqwest::Client::new();
        let mut settings = remote_settings(REMOTE_STT_PRESET_GOOGLE);
        settings.base_url = REMOTE_STT_GOOGLE_BASE_URL.to_string();
        settings.model_id = "gemini-3.5-transcribe".to_string();

        let (target, builder) = build_test_connection_request(
            &client,
            &settings,
            "https://generativelanguage.googleapis.com/v1beta/",
            "AIza-test-key",
        )
        .unwrap();
        let request = builder.build().unwrap();
        assert_eq!(
            target,
            RemoteSttTestConnectionTarget {
                url: "https://generativelanguage.googleapis.com/v1beta/models".to_string(),
                auth: RemoteSttTestAuth::GoogleApiKey,
            }
        );
        assert_eq!(
            request.url().as_str(),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        assert_eq!(
            request
                .headers()
                .get("x-goog-api-key")
                .and_then(|v| v.to_str().ok()),
            Some("AIza-test-key")
        );
        assert!(request.headers().get("authorization").is_none());

        // Custom preset targeting Google URL or direct Gemini model also uses x-goog-api-key.
        settings.provider_preset = REMOTE_STT_PRESET_CUSTOM.to_string();
        settings.model_id = "gemini-3.5-transcribe-live".to_string();
        let custom_target =
            build_test_connection_target(&settings, "https://proxy.example.com/v1beta");
        assert_eq!(
            custom_target,
            RemoteSttTestConnectionTarget {
                url: "https://proxy.example.com/v1beta/models".to_string(),
                auth: RemoteSttTestAuth::GoogleApiKey,
            }
        );
    }

    #[test]
    fn test_connection_request_counts_tokens_on_vertex() {
        let client = reqwest::Client::new();
        let base_url = crate::url_security::REMOTE_STT_VERTEX_BASE_URL;
        let mut settings = remote_settings(crate::url_security::REMOTE_STT_PRESET_VERTEX);
        for (model, tested) in [
            (crate::url_security::GEMINI_HELIUM_MODEL, "gemini-helium"),
            ("whisper-1", "gemini-4-neon"),
        ] {
            settings.model_id = model.to_string();
            let (_, builder) =
                build_test_connection_request(&client, &settings, base_url, "test-key").unwrap();
            let request = builder.build().unwrap();
            assert_eq!(request.method(), reqwest::Method::POST);
            assert_eq!(
                request.url().as_str(),
                format!("{base_url}/models/{tested}:countTokens")
            );
            assert_eq!(request.headers()["x-goog-api-key"], "test-key");
            assert!(request.headers().get("authorization").is_none());
            let body = request.body().and_then(|body| body.as_bytes()).unwrap();
            assert_eq!(serde_json::from_slice::<serde_json::Value>(body).unwrap()["contents"][0]["role"], "user");
        }
    }

    #[test]
    fn test_connection_request_uses_credits_endpoint_and_bearer_for_vercel() {
        let client = reqwest::Client::new();
        let mut settings = remote_settings(REMOTE_STT_PRESET_VERCEL);
        settings.base_url = REMOTE_STT_VERCEL_BASE_URL.to_string();
        settings.model_id = "google/gemini-3.5-transcribe".to_string();

        let (target, builder) = build_test_connection_request(
            &client,
            &settings,
            "https://ai-gateway.vercel.sh/v4/ai/",
            "vck_test_secret",
        )
        .unwrap();
        let request = builder.build().unwrap();
        assert_eq!(
            target,
            RemoteSttTestConnectionTarget {
                url: "https://ai-gateway.vercel.sh/v1/credits".to_string(),
                auth: RemoteSttTestAuth::Bearer,
            }
        );
        assert_eq!(
            request.url().as_str(),
            "https://ai-gateway.vercel.sh/v1/credits"
        );
        assert_eq!(
            request
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer vck_test_secret")
        );
        assert!(request.headers().get("x-goog-api-key").is_none());

        // Custom proxy with /v4/ai suffix derives /v1/credits cleanly.
        let proxy_target = build_test_connection_target(&settings, "http://127.0.0.1:8787/v4/ai/");
        assert_eq!(
            proxy_target,
            RemoteSttTestConnectionTarget {
                url: "http://127.0.0.1:8787/v1/credits".to_string(),
                auth: RemoteSttTestAuth::Bearer,
            }
        );
    }

    #[test]
    fn test_connection_request_keeps_models_and_bearer_for_openai_and_groq() {
        let client = reqwest::Client::new();
        let mut settings = remote_settings(REMOTE_STT_PRESET_OPENAI);
        settings.base_url = REMOTE_STT_OPENAI_BASE_URL.to_string();
        settings.model_id = "gpt-transcribe".to_string();

        let (openai_target, openai_builder) = build_test_connection_request(
            &client,
            &settings,
            REMOTE_STT_OPENAI_BASE_URL,
            "sk-openai-test",
        )
        .unwrap();
        let openai_req = openai_builder.build().unwrap();
        assert_eq!(
            openai_target,
            RemoteSttTestConnectionTarget {
                url: "https://api.openai.com/v1/models".to_string(),
                auth: RemoteSttTestAuth::Bearer,
            }
        );
        assert_eq!(
            openai_req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok()),
            Some("Bearer sk-openai-test")
        );
        assert!(openai_req.headers().get("x-goog-api-key").is_none());

        settings.provider_preset = REMOTE_STT_PRESET_GROQ.to_string();
        settings.base_url = REMOTE_STT_GROQ_BASE_URL.to_string();
        settings.model_id = "whisper-large-v3-turbo".to_string();
        let groq_target = build_test_connection_target(&settings, REMOTE_STT_GROQ_BASE_URL);
        assert_eq!(
            groq_target,
            RemoteSttTestConnectionTarget {
                url: "https://api.groq.com/openai/v1/models".to_string(),
                auth: RemoteSttTestAuth::Bearer,
            }
        );
    }

    #[test]
    fn test_connection_uses_authenticated_key_endpoint_for_openrouter() {
        let mut settings = remote_settings("openrouter");
        settings.model_id = crate::url_security::ROUTER_ASTRA_MODEL.to_string();
        assert_eq!(
            build_test_connection_target(&settings, crate::url_security::LLM_OPENROUTER_BASE_URL),
            RemoteSttTestConnectionTarget {
                url: "https://openrouter.ai/api/v1/key".to_string(),
                auth: RemoteSttTestAuth::Bearer,
            }
        );
    }

    /// Finding 3: a Custom URL on the Vercel host keeps its scheme and port,
    /// and the key is never attached to a request for another origin.
    #[test]
    fn test_connection_keeps_custom_origin_on_vercel_host_and_checks_origin() {
        let client = reqwest::Client::new();
        let mut settings = remote_settings(REMOTE_STT_PRESET_CUSTOM);
        settings.model_id = "google/gemini-3.5-transcribe".to_string();

        let (target, builder) = build_test_connection_request(
            &client,
            &settings,
            "http://ai-gateway.vercel.sh:8080/v4/ai",
            "custom-test-key",
        )
        .unwrap();
        assert_eq!(target.url, "http://ai-gateway.vercel.sh:8080/v1/credits");
        let request = builder.build().unwrap();
        assert_eq!(
            request.url().as_str(),
            "http://ai-gateway.vercel.sh:8080/v1/credits"
        );

        let target = build_test_connection_target(&settings, "https://AI-Gateway.vercel.sh/x");
        assert_eq!(target.url, "https://ai-gateway.vercel.sh/v1/credits");

        // An unparsable base URL never gets the canonical Vercel URL with the key.
        settings.provider_preset = REMOTE_STT_PRESET_VERCEL.to_string();
        assert!(build_test_connection_request(&client, &settings, "not a url", "k").is_err());
    }

    /// Finding 4: authenticated clients only follow redirects that stay on
    /// the original scheme, host and effective port.
    #[test]
    fn redirects_are_followed_only_on_the_same_origin() {
        let url = |s: &str| reqwest::Url::parse(s).unwrap();
        let first = url("https://api.example.com/v1/audio/transcriptions");

        assert!(redirect_stays_on_origin(&first, &url("https://api.example.com/v2/x"), 1));
        assert!(redirect_stays_on_origin(&first, &url("https://API.example.com:443/v2"), 1));
        assert!(!redirect_stays_on_origin(&first, &url("https://evil.example.net/v1"), 1));
        assert!(!redirect_stays_on_origin(&first, &url("http://api.example.com/v1"), 1));
        assert!(!redirect_stays_on_origin(&first, &url("https://api.example.com:8443/v1"), 1));
        assert!(!redirect_stays_on_origin(&first, &url("https://sub.api.example.com/v1"), 1));
        assert!(!redirect_stays_on_origin(&first, &url("https://api.example.com/v2"), 10));
    }

    /// Finding 4: end to end, a cross-origin redirect is not followed, so the
    /// Authorization header never reaches the other server.
    #[test]
    fn shared_client_does_not_follow_cross_origin_redirects() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other.local_addr().unwrap().port();
        other.set_nonblocking(true).unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = origin.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{other_port}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let status = runtime.block_on(async {
            let client = reqwest::Client::builder()
                .redirect(super::same_origin_redirect_policy())
                .build()
                .unwrap();
            client
                .get(format!("http://127.0.0.1:{origin_port}/v1/models"))
                .bearer_auth("redirect-test-key")
                .send()
                .await
                .unwrap()
                .status()
        });
        server.join().unwrap();
        assert_eq!(status.as_u16(), 302);
        // Nothing connected to the other server.
        assert!(other.accept().is_err());
    }
}
