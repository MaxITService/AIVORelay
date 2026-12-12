use crate::audio_toolkit::encode_wav_bytes;
use crate::file_transcription_diarization::RawSpeakerBlock;
use crate::settings::SonioxContext;
use crate::subtitle::TimedTranscriptToken;
use anyhow::{anyhow, Result};
use futures_util::{SinkExt, StreamExt};
use log::{debug, info, warn};
use reqwest::multipart;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

const SONIOX_API_URL: &str = "https://api.soniox.com/v1";
const SONIOX_WS_URL: &str = "wss://stt-rt.soniox.com/transcribe-websocket";
const MAX_RETRIES: u32 = 3;
const INITIAL_RETRY_DELAY_MS: u64 = 500;
const MAX_RETRY_DELAY_MS: u64 = 5000;

/// A Soniox REST error that keeps the HTTP status so retries can skip
/// permanent client errors.
#[derive(Debug)]
struct SonioxHttpError {
    status: reqwest::StatusCode,
    message: String,
}

impl std::fmt::Display for SonioxHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SonioxHttpError {}

fn is_permanent_client_error(status: reqwest::StatusCode) -> bool {
    status.is_client_error()
        && status != reqwest::StatusCode::REQUEST_TIMEOUT
        && status != reqwest::StatusCode::TOO_MANY_REQUESTS
}
const ASYNC_STATUS_POLL_INTERVAL_MS: u64 = 500;
const ASYNC_STATUS_MAX_POLL_INTERVAL_MS: u64 = 1000;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 60;
const AUDIO_CHUNK_SIZE_BYTES: usize = 32 * 1024;
const MIN_TIMEOUT_SECONDS: u32 = 5;
const SONIOX_FALLBACK_SAMPLE_RATE: u32 = 16_000;
const SONIOX_FALLBACK_CHANNELS: u8 = 1;
const CANCELLATION_POLL_INTERVAL_MS: u64 = 25;
pub const SONIOX_ASYNC_MODEL_MAX_CHARS: usize = 32;
pub const SONIOX_LANGUAGE_HINTS_MAX_COUNT: usize = 100;

#[derive(Serialize)]
struct SonioxStartRequest {
    model: String,
    audio_format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    num_channels: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language_hints: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language_hints_strict: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<SonioxContext>,
    // This fallback WS path keeps endpoint detection enabled to ensure the
    // server emits proper completion/finalization signals for full-clip uploads.
    enable_endpoint_detection: bool,
}

#[derive(Deserialize, Debug, Default)]
struct SonioxToken {
    text: String,
    #[serde(default)]
    is_final: bool,
}

#[derive(Deserialize, Debug, Default)]
struct SonioxResponse {
    #[serde(default)]
    tokens: Vec<SonioxToken>,
    #[serde(default)]
    finished: bool,
    #[serde(default)]
    error_code: Option<u16>,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    error_type: Option<String>,
    #[serde(default, alias = "final_audio_proc_ms")]
    audio_final_proc_ms: Option<u64>,
    #[serde(default, alias = "total_audio_proc_ms")]
    audio_total_proc_ms: Option<u64>,
}

#[derive(Serialize)]
struct CreateTranscriptionRequest {
    file_id: String,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    language_hints: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language_hints_strict: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<SonioxContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_speaker_diarization: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_language_identification: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct SonioxAsyncTranscriptionOptions {
    pub language_hints: Option<Vec<String>>,
    pub context: Option<SonioxContext>,
    pub enable_speaker_diarization: Option<bool>,
    pub enable_language_identification: Option<bool>,
}

#[derive(Deserialize, Debug)]
struct FileUploadResponse {
    id: String,
}

#[derive(Deserialize, Debug)]
struct CreateTranscriptionResponse {
    id: String,
}

#[derive(Deserialize, Debug)]
struct TranscriptionStatusResponse {
    status: String,
    #[serde(default)]
    error_type: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
}

#[derive(Deserialize, Debug)]
struct TranscriptResponse {
    text: String,
    #[serde(default)]
    tokens: Vec<SonioxAsyncTranscriptToken>,
}

#[derive(Deserialize, Debug, Default)]
struct SonioxAsyncTranscriptToken {
    #[serde(default)]
    text: String,
    /// Actual per-token language, present when language identification is enabled.
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    speaker: Option<Value>,
    #[serde(default)]
    start_ms: Option<f64>,
    #[serde(default)]
    end_ms: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct SonioxAsyncTranscript {
    pub text: String,
    /// Set only when all content tokens identify the same output language.
    pub output_language: Option<String>,
    pub speaker_blocks: Vec<RawSpeakerBlock>,
    pub timed_tokens: Vec<TimedTranscriptToken>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TranscriptionDeleteStatusOutcome {
    Deleted,
    AlreadyGone,
    RetryableFailure,
    NonRetryableFailure,
}

pub struct SonioxSttManager {
    http_client: reqwest::Client,
    /// Monotonically increasing operation ID; when cancel() is called, all
    /// operations started before that point should abort.
    current_operation_id: AtomicU64,
    /// The operation ID at the time cancel() was last called.
    cancelled_before_id: AtomicU64,
}

impl SonioxSttManager {
    pub fn new(_app_handle: &AppHandle) -> Result<Self> {
        let http_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS))
            .redirect(crate::managers::remote_stt::same_origin_redirect_policy())
            .timeout(Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS))
            .build()
            .map_err(|e| anyhow!("Failed to build Soniox HTTP client: {}", e))?;

        Ok(Self {
            http_client,
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
        })
    }

    /// Returns a new operation ID for tracking cancellation.
    pub fn start_operation(&self) -> u64 {
        self.current_operation_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Marks all operations started before now as cancelled.
    pub fn cancel(&self) {
        let current = self.current_operation_id.load(Ordering::SeqCst);
        self.cancelled_before_id
            .store(current + 1, Ordering::SeqCst);
        info!(
            "SonioxSttManager: cancelled all operations up to id {}",
            current + 1
        );
    }

    /// Returns true if the given operation ID has been cancelled.
    pub fn is_cancelled(&self, operation_id: u64) -> bool {
        operation_id < self.cancelled_before_id.load(Ordering::SeqCst)
    }

    fn ensure_not_cancelled(&self, operation_id: Option<u64>) -> Result<()> {
        if let Some(op_id) = operation_id {
            if self.is_cancelled(op_id) {
                return Err(anyhow!("Transcription cancelled"));
            }
        }
        Ok(())
    }

    async fn await_with_cancellation<T, F>(&self, operation_id: Option<u64>, future: F) -> Result<T>
    where
        F: Future<Output = T>,
    {
        let Some(operation_id) = operation_id else {
            return Ok(future.await);
        };

        tokio::select! {
            biased;
            _ = self.wait_for_cancellation(operation_id) => {
                Err(anyhow!("Transcription cancelled"))
            }
            output = future => Ok(output),
        }
    }

    async fn wait_for_cancellation(&self, operation_id: u64) {
        loop {
            if self.is_cancelled(operation_id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(CANCELLATION_POLL_INTERVAL_MS)).await;
        }
    }

    fn encode_pcm_s16le_bytes(samples: &[f32]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(samples.len() * std::mem::size_of::<i16>());
        for sample in samples {
            let sample_i16 = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            bytes.extend_from_slice(&sample_i16.to_le_bytes());
        }
        bytes
    }

    async fn with_retry<F, Fut, T>(
        &self,
        operation_name: &str,
        operation_id: Option<u64>,
        operation: F,
    ) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        self.with_retry_impl(operation_name, operation_id, true, operation)
            .await
    }

    /// `cancel_in_flight = false` lets an already sent attempt finish, while
    /// cancellation is still observed before each attempt and during backoff.
    async fn with_retry_impl<F, Fut, T>(
        &self,
        operation_name: &str,
        operation_id: Option<u64>,
        cancel_in_flight: bool,
        mut operation: F,
    ) -> Result<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut delay = Duration::from_millis(INITIAL_RETRY_DELAY_MS);

        for attempt in 0..MAX_RETRIES {
            self.ensure_not_cancelled(operation_id)?;

            let attempt_result = if cancel_in_flight {
                self.await_with_cancellation(operation_id, operation())
                    .await?
            } else {
                operation().await
            };
            match attempt_result {
                Ok(result) => return Ok(result),
                Err(err)
                    if attempt < MAX_RETRIES - 1 && Self::should_retry(operation_name, &err) =>
                {
                    warn!(
                        "{} attempt {}/{} failed: {}. Retrying in {:?}",
                        operation_name,
                        attempt + 1,
                        MAX_RETRIES,
                        err,
                        delay
                    );
                    self.await_with_cancellation(operation_id, tokio::time::sleep(delay))
                        .await?;
                    delay = std::cmp::min(delay * 2, Duration::from_millis(MAX_RETRY_DELAY_MS));
                }
                Err(err) => {
                    let attempts = attempt + 1;
                    return Err(anyhow!(
                        "{} failed after {} attempt{}: {}",
                        operation_name,
                        attempts,
                        if attempts == 1 { "" } else { "s" },
                        err
                    ));
                }
            }
        }

        unreachable!()
    }

    fn should_retry(operation_name: &str, err: &anyhow::Error) -> bool {
        if let Some(http_error) = err.downcast_ref::<SonioxHttpError>() {
            if is_permanent_client_error(http_error.status) {
                return false;
            }
        }
        // For non-live Soniox WS transcription, server-side 408 usually means
        // the request already timed out in a non-recoverable way for this clip.
        // Retrying the same payload tends to extend "sending" UX without benefit.
        if operation_name == "Soniox WebSocket transcription" {
            let message = err.to_string().to_lowercase();
            if message.contains("soniox websocket error 408")
                || message.contains("soniox websocket read timed out")
                || message.contains("transcription timed out")
            {
                return false;
            }
        }
        true
    }

    fn normalized_language_hints(language: Option<&str>) -> Option<Vec<String>> {
        let resolution = crate::language_resolver::resolve_requested_language_for_soniox(language);
        match resolution.status {
            crate::language_resolver::SonioxLanguageResolutionStatus::Supported => {
                if let Some(normalized) = &resolution.normalized {
                    debug!(
                        "Soniox request language resolved: '{}' -> '{}'",
                        resolution.original.as_deref().unwrap_or(""),
                        normalized
                    );
                }
            }
            crate::language_resolver::SonioxLanguageResolutionStatus::AutoOrEmpty => {}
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

        resolution.hint.map(|hint| vec![hint])
    }

    fn normalize_model_for_realtime(model: &str) -> String {
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return "stt-rt-v6".to_string();
        }

        if let Some(version) = trimmed.strip_prefix("stt-async-v") {
            return format!("stt-rt-v{}", version);
        }

        trimmed.to_string()
    }

    fn normalize_model_for_async(model: &str) -> String {
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return "stt-async-v6".to_string();
        }

        if let Some(version) = trimmed.strip_prefix("stt-rt-v") {
            return format!("stt-async-v{}", version);
        }

        trimmed.to_string()
    }

    fn parse_async_speaker_key(value: &Value) -> Option<String> {
        if let Some(speaker) = value.as_str() {
            let trimmed = speaker.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }

        if let Some(number) = value.as_u64() {
            return Some(number.to_string());
        }
        if let Some(number) = value.as_i64() {
            return Some(number.to_string());
        }
        if let Some(number) = value.as_f64() {
            if number.is_finite() {
                return Some(number.to_string());
            }
        }

        None
    }

    fn is_async_control_token(text: &str) -> bool {
        matches!(text.trim(), "<end>" | "<fin>")
    }

    fn homogeneous_async_output_language(
        text: &str,
        tokens: &[SonioxAsyncTranscriptToken],
    ) -> Option<String> {
        let mut language: Option<String> = None;
        let mut covered_text = String::new();
        for token in tokens {
            if Self::is_async_control_token(&token.text) {
                continue;
            }
            covered_text.extend(token.text.chars().filter(|character| character.is_alphanumeric()));
            if !token.text.chars().any(|character| character.is_alphanumeric()) {
                continue;
            }
            // Hints describe requested recognition; only provider token metadata
            // proves the language actually produced. Missing metadata fails closed.
            let token_language = token.language.as_deref()?.trim()
                .split(['-', '_']).next()?.to_ascii_lowercase();
            if token_language.is_empty() {
                return None;
            }
            if language.as_ref().is_some_and(|language| language != &token_language) {
                return None;
            }
            language = Some(token_language);
        }
        let transcript_text: String = text.chars().filter(|character| character.is_alphanumeric()).collect();
        if covered_text != transcript_text {
            return None;
        }
        language
    }

    fn build_async_speaker_blocks(tokens: &[SonioxAsyncTranscriptToken]) -> Vec<RawSpeakerBlock> {
        let mut blocks: Vec<RawSpeakerBlock> = Vec::new();
        let mut current_speaker: Option<String> = None;
        let mut current_text = String::new();
        let mut pending_prefix = String::new();

        for token in tokens {
            if token.text.is_empty() || Self::is_async_control_token(&token.text) {
                continue;
            }

            let speaker = token
                .speaker
                .as_ref()
                .and_then(Self::parse_async_speaker_key)
                .or_else(|| current_speaker.clone());

            let Some(speaker) = speaker else {
                pending_prefix.push_str(&token.text);
                continue;
            };

            if current_speaker.as_deref() != Some(speaker.as_str())
                && !current_text.trim().is_empty()
            {
                blocks.push(RawSpeakerBlock {
                    speaker_key: current_speaker.clone().unwrap_or_default(),
                    default_name: None,
                    text: current_text.trim().to_string(),
                });
                current_text.clear();
            }

            if current_speaker.as_deref() != Some(speaker.as_str()) {
                current_speaker = Some(speaker.clone());
                if !pending_prefix.is_empty() {
                    current_text.push_str(&pending_prefix);
                    pending_prefix.clear();
                }
            }

            current_text.push_str(&token.text);
        }

        if let Some(speaker_key) = current_speaker {
            let text = current_text.trim();
            if !text.is_empty() {
                blocks.push(RawSpeakerBlock {
                    speaker_key,
                    default_name: None,
                    text: text.to_string(),
                });
            }
        }

        blocks
    }

    fn build_async_timed_tokens(
        tokens: &[SonioxAsyncTranscriptToken],
    ) -> Vec<TimedTranscriptToken> {
        tokens
            .iter()
            .filter_map(|token| {
                if token.text.is_empty() || Self::is_async_control_token(&token.text) {
                    return None;
                }
                let start_ms = token.start_ms?;
                let end_ms = token.end_ms?;
                if !start_ms.is_finite()
                    || !end_ms.is_finite()
                    || start_ms < 0.0
                    || end_ms < start_ms
                    || start_ms / 1000.0 > f32::MAX as f64
                    || end_ms / 1000.0 > f32::MAX as f64
                {
                    return None;
                }
                Some(TimedTranscriptToken {
                    start: (start_ms / 1000.0) as f32,
                    end: (end_ms / 1000.0) as f32,
                    text: token.text.clone(),
                    prepend_space: false,
                })
            })
            .collect()
    }

    fn ensure_within_timeout(start: Instant, timeout_seconds: u32) -> Result<()> {
        let timeout = Duration::from_secs(timeout_seconds.max(MIN_TIMEOUT_SECONDS) as u64);
        if start.elapsed() > timeout {
            return Err(anyhow!(
                "Transcription timed out after {} seconds",
                timeout_seconds
            ));
        }
        Ok(())
    }

    fn remaining_timeout(start: Instant, timeout_seconds: u32) -> Result<Duration> {
        let total = Duration::from_secs(timeout_seconds.max(MIN_TIMEOUT_SECONDS) as u64);
        let elapsed = start.elapsed();
        if elapsed >= total {
            return Err(anyhow!(
                "Transcription timed out after {} seconds",
                timeout_seconds
            ));
        }
        Ok(total - elapsed)
    }

    fn async_transcription_failure_message(payload: &TranscriptionStatusResponse) -> String {
        let error_type = payload
            .error_type
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let error_message = payload
            .error_message
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());

        match (error_type, error_message) {
            (Some(error_type), Some(error_message)) => format!(
                "Soniox transcription failed ({}): {}",
                error_type, error_message
            ),
            (Some(error_type), None) => {
                format!("Soniox transcription failed ({})", error_type)
            }
            (None, Some(error_message)) => {
                format!("Soniox transcription failed: {}", error_message)
            }
            (None, None) => "Soniox transcription failed".to_string(),
        }
    }

    async fn websocket_write_error<R>(
        &self,
        read: &mut R,
        operation_id: Option<u64>,
        started: Instant,
        timeout_seconds: u32,
        fallback: anyhow::Error,
    ) -> anyhow::Error
    where
        R: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        if let Err(error) = self.ensure_not_cancelled(operation_id) {
            return error;
        }
        let remaining = match Self::remaining_timeout(started, timeout_seconds) {
            Ok(remaining) => remaining,
            Err(error) => return error,
        };
        let recovery = async {
            while let Some(Ok(frame)) = read.next().await {
                if let Message::Text(text) = frame {
                    if let Ok(payload) = serde_json::from_str::<SonioxResponse>(text.as_ref()) {
                        if let Some(code) = payload.error_code {
                            let message = payload.error_message.or(payload.error_type)
                                .unwrap_or_else(|| "Unknown Soniox WebSocket error".to_string());
                            return Some(anyhow!("Soniox WebSocket error {}: {}", code, message));
                        }
                    }
                } else if matches!(frame, Message::Close(_)) {
                    break;
                }
                // Keep cancellation and the recovery timeout responsive even
                // when unrelated frames are continuously ready.
                tokio::task::yield_now().await;
            }
            None
        };
        match self.await_with_cancellation(operation_id, timeout(
            remaining.min(Duration::from_millis(250)), recovery,
        )).await {
            Err(error) => error,
            Ok(Ok(Some(error))) => error,
            _ => fallback,
        }
    }

    async fn transcribe_once_ws(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_data: &[u8],
        language_hints: Option<Vec<String>>,
        context: Option<SonioxContext>,
        language_hints_strict: bool,
    ) -> Result<String> {
        let started = Instant::now();
        self.ensure_not_cancelled(operation_id)?;
        Self::ensure_within_timeout(started, timeout_seconds)?;

        let connect_started_at = Instant::now();
        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(super::soniox_auth::websocket_request(SONIOX_WS_URL, api_key)?),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to Soniox WebSocket"))?
        .map_err(|e| anyhow!("Failed to connect to Soniox WebSocket: {}", e))?;
        let connect_ms = connect_started_at.elapsed().as_millis();

        let (mut write, mut read) = stream.split();

        let build_start_payload_started_at = Instant::now();
        let start_request = SonioxStartRequest {
            model: model.to_string(),
            audio_format: "pcm_s16le".to_string(),
            sample_rate: Some(SONIOX_FALLBACK_SAMPLE_RATE),
            num_channels: Some(SONIOX_FALLBACK_CHANNELS),
            language_hints_strict: (language_hints_strict && language_hints.is_some())
                .then_some(true),
            language_hints,
            context,
            // This manager's WS mode is a non-live full-clip upload fallback.
            // We currently keep this fixed instead of exposing the full live
            // tuning surface from soniox_realtime.rs.
            enable_endpoint_detection: true,
        };

        let start_payload = serde_json::to_string(&start_request)
            .map_err(|e| anyhow!("Failed to build Soniox start payload: {}", e))?;
        let build_start_payload_ms = build_start_payload_started_at.elapsed().as_millis();

        let send_start_started_at = Instant::now();
        if let Err(error) = write.send(Message::Text(start_payload.into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to send Soniox start request: {}", error),
            ).await);
        }
        let send_start_ms = send_start_started_at.elapsed().as_millis();

        let upload_started_at = Instant::now();
        let mut audio_chunk_count = 0usize;
        for chunk in audio_data.chunks(AUDIO_CHUNK_SIZE_BYTES) {
            self.ensure_not_cancelled(operation_id)?;
            Self::ensure_within_timeout(started, timeout_seconds)?;

            audio_chunk_count += 1;
            if let Err(error) = write.send(Message::Binary(chunk.to_vec().into())).await {
                return Err(self.websocket_write_error(
                    &mut read, operation_id, started, timeout_seconds,
                    anyhow!("Failed to send audio chunk to Soniox: {}", error),
                ).await);
            }
        }
        let upload_ms = upload_started_at.elapsed().as_millis();

        // Ask Soniox to finalize any pending tail audio before stream close.
        // This improves end-of-utterance completeness for non-live fallback flows
        // (AI Replace / Connector / Screenshot voice text), which do not use the
        // dedicated live session manager.
        let send_finalize_started_at = Instant::now();
        if let Err(error) = write.send(Message::Text(r#"{"type":"finalize"}"#.to_string().into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to send Soniox finalize control message: {}", error),
            ).await);
        }
        let send_finalize_ms = send_finalize_started_at.elapsed().as_millis();

        // Empty binary message signals end-of-audio for Soniox WebSocket API.
        let send_end_marker_started_at = Instant::now();
        if let Err(error) = write.send(Message::Binary(Vec::new().into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to finalize Soniox audio stream: {}", error),
            ).await);
        }
        let send_end_marker_ms = send_end_marker_started_at.elapsed().as_millis();

        let flush_started_at = Instant::now();
        if let Err(error) = write.flush().await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to flush Soniox WebSocket stream: {}", error),
            ).await);
        }
        let flush_ms = flush_started_at.elapsed().as_millis();

        info!(
            "Soniox WebSocket fallback upload complete: connect_ms={}, build_start_payload_ms={}, send_start_ms={}, upload_ms={}, audio_format=pcm_s16le, audio_bytes={}, audio_chunks={}, send_finalize_ms={}, send_end_marker_ms={}, flush_ms={}; waiting for final tokens",
            connect_ms,
            build_start_payload_ms,
            send_start_ms,
            upload_ms,
            audio_data.len(),
            audio_chunk_count,
            send_finalize_ms,
            send_end_marker_ms,
            flush_ms
        );

        let read_started_at = Instant::now();
        let mut final_tokens: Vec<String> = Vec::new();
        let mut finished = false;
        let mut text_frame_count = 0usize;
        let mut final_token_count = 0usize;
        let mut non_final_token_count = 0usize;
        let mut first_response_wait_ms: Option<u128> = None;
        let mut first_final_token_wait_ms: Option<u128> = None;
        let mut soniox_audio_final_proc_ms: Option<u64> = None;
        let mut soniox_audio_total_proc_ms: Option<u64> = None;

        loop {
            self.ensure_not_cancelled(operation_id)?;
            Self::ensure_within_timeout(started, timeout_seconds)?;

            let wait = Self::remaining_timeout(started, timeout_seconds)?;
            let frame = timeout(wait, read.next())
                .await
                .map_err(|_| anyhow!("Soniox WebSocket read timed out"))?;
            let Some(frame) = frame else {
                break;
            };
            let frame = frame.map_err(|e| anyhow!("Soniox WebSocket read failed: {}", e))?;

            match frame {
                Message::Text(text) => {
                    text_frame_count += 1;
                    first_response_wait_ms
                        .get_or_insert_with(|| read_started_at.elapsed().as_millis());
                    let payload: SonioxResponse =
                        serde_json::from_str(text.as_ref()).map_err(|e| {
                            let preview: String = text.chars().take(200).collect();
                            anyhow!(
                                "Invalid Soniox WebSocket payload: {} (body: {})",
                                e,
                                preview
                            )
                        })?;

                    if let Some(code) = payload.error_code {
                        let message = payload
                            .error_message
                            .or(payload.error_type)
                            .unwrap_or_else(|| "Unknown Soniox WebSocket error".to_string());
                        return Err(anyhow!("Soniox WebSocket error {}: {}", code, message));
                    }

                    let mut finalization_complete = false;
                    for token in payload.tokens {
                        if !token.is_final {
                            non_final_token_count += 1;
                            continue;
                        }
                        first_final_token_wait_ms
                            .get_or_insert_with(|| read_started_at.elapsed().as_millis());
                        final_token_count += 1;
                        if token.text == "<fin>" {
                            finalization_complete = true;
                            continue;
                        }
                        if !token.text.is_empty() && token.text != "<end>" {
                            final_tokens.push(token.text);
                        }
                    }

                    if payload.finished {
                        if let Some(ms) = payload.audio_final_proc_ms {
                            soniox_audio_final_proc_ms = Some(ms);
                            debug!("Soniox final audio processing: {}ms", ms);
                        }
                        if let Some(ms) = payload.audio_total_proc_ms {
                            soniox_audio_total_proc_ms = Some(ms);
                            debug!("Soniox total audio processing: {}ms", ms);
                        }
                        finished = true;
                        break;
                    }

                    if finalization_complete {
                        debug!("Soniox manual finalization completed");
                        finished = true;
                        break;
                    }
                }
                Message::Binary(_) => {
                    // Server binary frames are currently ignored.
                }
                Message::Ping(_) | Message::Pong(_) => {
                    // Managed by tungstenite internals.
                }
                Message::Close(frame) => {
                    if !finished {
                        if let Some(frame) = frame {
                            return Err(anyhow!(
                                "Soniox WebSocket closed before completion (code: {}, reason: {})",
                                frame.code,
                                frame.reason
                            ));
                        }
                        return Err(anyhow!("Soniox WebSocket closed before completion"));
                    }
                    break;
                }
                _ => {
                    // Ignore unsupported frame variants.
                }
            }
        }

        if !finished {
            return Err(anyhow!(
                "Soniox WebSocket transcription did not report completion"
            ));
        }

        let final_text = final_tokens.concat();
        info!(
            "Soniox WebSocket fallback timings: total_ms={}, connect_ms={}, build_start_payload_ms={}, send_start_ms={}, upload_ms={}, send_finalize_ms={}, send_end_marker_ms={}, flush_ms={}, wait_finished_ms={}, first_response_wait_ms={:?}, first_final_token_wait_ms={:?}, audio_format=pcm_s16le, audio_bytes={}, audio_chunks={}, text_frames={}, final_tokens={}, non_final_tokens={}, output_len={}, soniox_audio_final_proc_ms={:?}, soniox_audio_total_proc_ms={:?}",
            started.elapsed().as_millis(),
            connect_ms,
            build_start_payload_ms,
            send_start_ms,
            upload_ms,
            send_finalize_ms,
            send_end_marker_ms,
            flush_ms,
            read_started_at.elapsed().as_millis(),
            first_response_wait_ms,
            first_final_token_wait_ms,
            audio_data.len(),
            audio_chunk_count,
            text_frame_count,
            final_token_count,
            non_final_token_count,
            final_text.len(),
            soniox_audio_final_proc_ms,
            soniox_audio_total_proc_ms
        );

        Ok(final_text)
    }

    async fn transcribe_once_ws_with_callback<F>(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_data: &[u8],
        language_hints: Option<Vec<String>>,
        context: Option<SonioxContext>,
        language_hints_strict: bool,
        on_final_chunk: &mut F,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Result<()>,
    {
        let started = Instant::now();
        self.ensure_not_cancelled(operation_id)?;
        Self::ensure_within_timeout(started, timeout_seconds)?;

        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(super::soniox_auth::websocket_request(SONIOX_WS_URL, api_key)?),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to Soniox WebSocket"))?
        .map_err(|e| anyhow!("Failed to connect to Soniox WebSocket: {}", e))?;

        let (mut write, mut read) = stream.split();

        let start_request = SonioxStartRequest {
            model: model.to_string(),
            audio_format: "pcm_s16le".to_string(),
            sample_rate: Some(SONIOX_FALLBACK_SAMPLE_RATE),
            num_channels: Some(SONIOX_FALLBACK_CHANNELS),
            language_hints_strict: (language_hints_strict && language_hints.is_some())
                .then_some(true),
            language_hints,
            context,
            enable_endpoint_detection: true,
        };

        let start_payload = serde_json::to_string(&start_request)
            .map_err(|e| anyhow!("Failed to build Soniox start payload: {}", e))?;

        if let Err(error) = write.send(Message::Text(start_payload.into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to send Soniox start request: {}", error),
            ).await);
        }

        for chunk in audio_data.chunks(AUDIO_CHUNK_SIZE_BYTES) {
            self.ensure_not_cancelled(operation_id)?;
            Self::ensure_within_timeout(started, timeout_seconds)?;

            if let Err(error) = write.send(Message::Binary(chunk.to_vec().into())).await {
                return Err(self.websocket_write_error(
                    &mut read, operation_id, started, timeout_seconds,
                    anyhow!("Failed to send audio chunk to Soniox: {}", error),
                ).await);
            }
        }

        // Ask Soniox to finalize pending tail audio before closing the stream.
        if let Err(error) = write.send(Message::Text(r#"{"type":"finalize"}"#.to_string().into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to send Soniox finalize control message: {}", error),
            ).await);
        }

        if let Err(error) = write.send(Message::Binary(Vec::new().into())).await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to finalize Soniox audio stream: {}", error),
            ).await);
        }

        if let Err(error) = write.flush().await {
            return Err(self.websocket_write_error(
                &mut read, operation_id, started, timeout_seconds,
                anyhow!("Failed to flush Soniox WebSocket stream: {}", error),
            ).await);
        }

        let mut final_tokens: Vec<String> = Vec::new();
        let mut finished = false;

        loop {
            self.ensure_not_cancelled(operation_id)?;
            Self::ensure_within_timeout(started, timeout_seconds)?;

            let wait = Self::remaining_timeout(started, timeout_seconds)?;
            let frame = timeout(wait, read.next())
                .await
                .map_err(|_| anyhow!("Soniox WebSocket read timed out"))?;
            let Some(frame) = frame else {
                break;
            };
            let frame = frame.map_err(|e| anyhow!("Soniox WebSocket read failed: {}", e))?;

            match frame {
                Message::Text(text) => {
                    let payload: SonioxResponse =
                        serde_json::from_str(text.as_ref()).map_err(|e| {
                            let preview: String = text.chars().take(200).collect();
                            anyhow!(
                                "Invalid Soniox WebSocket payload: {} (body: {})",
                                e,
                                preview
                            )
                        })?;

                    if let Some(code) = payload.error_code {
                        let message = payload
                            .error_message
                            .or(payload.error_type)
                            .unwrap_or_else(|| "Unknown Soniox WebSocket error".to_string());
                        return Err(anyhow!("Soniox WebSocket error {}: {}", code, message));
                    }

                    let mut chunk_text = String::new();
                    let mut finalization_complete = false;
                    for token in payload.tokens.into_iter().filter(|token| token.is_final) {
                        if token.text == "<fin>" {
                            finalization_complete = true;
                            continue;
                        }
                        if token.text.is_empty() || token.text == "<end>" {
                            continue;
                        }
                        chunk_text.push_str(&token.text);
                        final_tokens.push(token.text);
                    }

                    if !chunk_text.is_empty() {
                        on_final_chunk(&chunk_text)?;
                    }

                    if payload.finished {
                        if let Some(ms) = payload.audio_final_proc_ms {
                            debug!("Soniox final audio processing: {}ms", ms);
                        }
                        if let Some(ms) = payload.audio_total_proc_ms {
                            debug!("Soniox total audio processing: {}ms", ms);
                        }
                        finished = true;
                        break;
                    }

                    if finalization_complete {
                        debug!("Soniox manual finalization completed");
                        finished = true;
                        break;
                    }
                }
                Message::Binary(_) => {}
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(frame) => {
                    if !finished {
                        if let Some(frame) = frame {
                            return Err(anyhow!(
                                "Soniox WebSocket closed before completion (code: {}, reason: {})",
                                frame.code,
                                frame.reason
                            ));
                        }
                        return Err(anyhow!("Soniox WebSocket closed before completion"));
                    }
                    break;
                }
                _ => {}
            }
        }

        if !finished {
            return Err(anyhow!(
                "Soniox WebSocket transcription did not report completion"
            ));
        }

        Ok(final_tokens.concat())
    }

    async fn upload_file_impl(&self, api_key: &str, wav_data: &[u8]) -> Result<String> {
        let part = multipart::Part::bytes(wav_data.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")?;

        let form = multipart::Form::new().part("file", part);
        let response = self
            .http_client
            .post(format!("{}/files", SONIOX_API_URL))
            .header("Authorization", format!("Bearer {}", api_key))
            .multipart(form)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SonioxHttpError {
                status,
                message: format!("Failed to upload file: {}", body),
            }
            .into());
        }

        let payload: FileUploadResponse = response.json().await?;
        debug!("Soniox file uploaded: {}", payload.id);
        Ok(payload.id)
    }

    fn build_create_transcription_request(
        file_id: &str,
        model: &str,
        language_hints: Option<Vec<String>>,
        language_hints_strict: bool,
        context: Option<SonioxContext>,
        enable_speaker_diarization: Option<bool>,
        enable_language_identification: Option<bool>,
    ) -> CreateTranscriptionRequest {
        let language_hints = language_hints.filter(|hints| !hints.is_empty());
        let language_hints_strict =
            (language_hints_strict && language_hints.is_some()).then_some(true);
        CreateTranscriptionRequest {
            file_id: file_id.to_string(),
            model: model.to_string(),
            language_hints,
            language_hints_strict,
            context,
            enable_speaker_diarization,
            enable_language_identification,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_transcription_impl(
        &self,
        api_key: &str,
        file_id: &str,
        model: &str,
        language_hints: Option<Vec<String>>,
        language_hints_strict: bool,
        context: Option<SonioxContext>,
        enable_speaker_diarization: Option<bool>,
        enable_language_identification: Option<bool>,
    ) -> Result<String> {
        let request = Self::build_create_transcription_request(
            file_id,
            model,
            language_hints,
            language_hints_strict,
            context,
            enable_speaker_diarization,
            enable_language_identification,
        );

        let response = self
            .http_client
            .post(format!("{}/transcriptions", SONIOX_API_URL))
            .header("Authorization", format!("Bearer {}", api_key))
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SonioxHttpError {
                status,
                message: format!("Failed to create transcription: {}", body),
            }
            .into());
        }

        let payload: CreateTranscriptionResponse = response.json().await?;
        debug!("Soniox transcription created: {}", payload.id);
        Ok(payload.id)
    }

    fn is_terminal_transcription_status(status: &str) -> bool {
        matches!(status, "completed" | "error")
    }

    fn transcription_id_for_cleanup(
        created_transcription_id: Option<String>,
        reached_terminal_state: bool,
    ) -> Option<String> {
        if reached_terminal_state {
            created_transcription_id
        } else {
            None
        }
    }

    async fn wait_for_completion(
        &self,
        api_key: &str,
        transcription_id: &str,
        timeout_seconds: u32,
        operation_id: Option<u64>,
        reached_terminal_state: &mut bool,
    ) -> Result<()> {
        let start = Instant::now();
        let timeout = Duration::from_secs(timeout_seconds.max(MIN_TIMEOUT_SECONDS) as u64);
        let mut poll_count = 0u32;
        let mut poll_interval = Duration::from_millis(ASYNC_STATUS_POLL_INTERVAL_MS);
        let max_poll_interval = Duration::from_millis(ASYNC_STATUS_MAX_POLL_INTERVAL_MS);

        while start.elapsed() < timeout {
            self.ensure_not_cancelled(operation_id)?;
            poll_count += 1;

            let request = self
                .http_client
                .get(format!(
                    "{}/transcriptions/{}",
                    SONIOX_API_URL, transcription_id
                ))
                .header("Authorization", format!("Bearer {}", api_key));
            let response = self
                .await_with_cancellation(operation_id, request.send())
                .await??;

            if !response.status().is_success() {
                let body = self
                    .await_with_cancellation(operation_id, response.text())
                    .await?
                    .unwrap_or_default();
                return Err(anyhow!("Failed to check transcription status: {}", body));
            }

            let payload: TranscriptionStatusResponse = self
                .await_with_cancellation(operation_id, response.json())
                .await??;
            if Self::is_terminal_transcription_status(&payload.status) {
                *reached_terminal_state = true;
            }
            match payload.status.as_str() {
                "completed" => {
                    debug!(
                        "Soniox async transcription completed after {}ms ({} polls)",
                        start.elapsed().as_millis(),
                        poll_count
                    );
                    return Ok(());
                }
                "error" => {
                    return Err(anyhow!(Self::async_transcription_failure_message(&payload)));
                }
                _ => {
                    self.await_with_cancellation(operation_id, tokio::time::sleep(poll_interval))
                        .await?;
                    poll_interval = std::cmp::min(poll_interval * 2, max_poll_interval);
                }
            }
        }

        Err(anyhow!(
            "Transcription timed out after {} seconds",
            timeout_seconds
        ))
    }

    async fn get_transcript_impl(
        &self,
        api_key: &str,
        transcription_id: &str,
    ) -> Result<SonioxAsyncTranscript> {
        let response = self
            .http_client
            .get(format!(
                "{}/transcriptions/{}/transcript",
                SONIOX_API_URL, transcription_id
            ))
            .header("Authorization", format!("Bearer {}", api_key))
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(SonioxHttpError {
                status,
                message: format!("Failed to get transcript: {}", body),
            }
            .into());
        }

        let raw_text = response.text().await?;
        let payload: TranscriptResponse = serde_json::from_str(&raw_text).map_err(|e| {
            let preview: String = raw_text.chars().take(200).collect();
            anyhow!(
                "Failed to parse transcript response: {} - body: {}",
                e,
                preview
            )
        })?;

        let output_language = Self::homogeneous_async_output_language(&payload.text, &payload.tokens);
        Ok(SonioxAsyncTranscript {
            text: payload.text,
            output_language,
            speaker_blocks: Self::build_async_speaker_blocks(&payload.tokens),
            timed_tokens: Self::build_async_timed_tokens(&payload.tokens),
        })
    }

    fn classify_transcription_delete_status(
        status: reqwest::StatusCode,
    ) -> TranscriptionDeleteStatusOutcome {
        if status.is_success() {
            TranscriptionDeleteStatusOutcome::Deleted
        } else if status == reqwest::StatusCode::NOT_FOUND {
            TranscriptionDeleteStatusOutcome::AlreadyGone
        } else if status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::REQUEST_TIMEOUT
            || status.is_server_error()
        {
            TranscriptionDeleteStatusOutcome::RetryableFailure
        } else {
            TranscriptionDeleteStatusOutcome::NonRetryableFailure
        }
    }

    async fn delete_transcription(
        http_client: &reqwest::Client,
        api_key: &str,
        transcription_id: &str,
    ) -> std::result::Result<reqwest::StatusCode, reqwest::Error> {
        let response = http_client
            .delete(format!(
                "{}/transcriptions/{}",
                SONIOX_API_URL, transcription_id
            ))
            .header("Authorization", format!("Bearer {}", api_key))
            .send()
            .await?;

        Ok(response.status())
    }

    async fn delete_transcription_with_retry(
        http_client: &reqwest::Client,
        api_key: &str,
        transcription_id: &str,
    ) {
        Self::delete_transcription_with_retry_using(transcription_id, move || {
            Self::delete_transcription(http_client, api_key, transcription_id)
        })
        .await;
    }

    async fn delete_transcription_with_retry_using<F, Fut, E>(
        transcription_id: &str,
        mut delete_once: F,
    ) where
        F: FnMut() -> Fut,
        Fut: Future<Output = std::result::Result<reqwest::StatusCode, E>>,
        E: std::fmt::Display,
    {
        const CLEANUP_RETRIES: u32 = 3;
        const CLEANUP_DELAY: Duration = Duration::from_secs(1);

        for attempt in 0..CLEANUP_RETRIES {
            match delete_once().await {
                Ok(status) => match Self::classify_transcription_delete_status(status) {
                    TranscriptionDeleteStatusOutcome::Deleted => {
                        debug!(
                            "Soniox cleanup: deleted transcription {}",
                            transcription_id
                        );
                        return;
                    }
                    TranscriptionDeleteStatusOutcome::AlreadyGone => {
                        debug!(
                            "Soniox cleanup: transcription {} already absent ({})",
                            transcription_id, status
                        );
                        return;
                    }
                    TranscriptionDeleteStatusOutcome::NonRetryableFailure => {
                        warn!(
                            "Soniox cleanup skipping retries for transcription {} after non-retryable status {}",
                            transcription_id, status
                        );
                        return;
                    }
                    TranscriptionDeleteStatusOutcome::RetryableFailure => {
                        warn!(
                            "Soniox cleanup failed for transcription {} (attempt {}/{}): {}",
                            transcription_id,
                            attempt + 1,
                            CLEANUP_RETRIES,
                            status
                        );
                    }
                },
                Err(err) => {
                    warn!(
                        "Soniox cleanup failed for transcription {} (attempt {}/{}): {}",
                        transcription_id,
                        attempt + 1,
                        CLEANUP_RETRIES,
                        err
                    );
                }
            }

            if attempt < CLEANUP_RETRIES - 1 {
                tokio::time::sleep(CLEANUP_DELAY).await;
            }
        }
    }

    async fn delete_file(
        http_client: &reqwest::Client,
        api_key: &str,
        file_id: &str,
    ) -> Result<()> {
        let response = http_client
            .delete(format!("{}/files/{}", SONIOX_API_URL, file_id))
            .header("Authorization", format!("Bearer {}", api_key))
            .send()
            .await?;

        if !response.status().is_success() {
            return Err(anyhow!(
                "Failed to delete file {}: {}",
                file_id,
                response.status()
            ));
        }

        Ok(())
    }

    /// Polls a transcription after the caller stopped waiting for it. Returns
    /// true once it is terminal or already gone, false if it never finished
    /// within the cleanup window.
    async fn wait_for_terminal_status_for_cleanup(
        http_client: &reqwest::Client,
        api_key: &str,
        transcription_id: &str,
    ) -> bool {
        const CLEANUP_WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);
        const CLEANUP_POLL_INTERVAL: Duration = Duration::from_secs(5);

        let start = Instant::now();
        while start.elapsed() < CLEANUP_WAIT_LIMIT {
            let response = http_client
                .get(format!(
                    "{}/transcriptions/{}",
                    SONIOX_API_URL, transcription_id
                ))
                .header("Authorization", format!("Bearer {}", api_key))
                .send()
                .await;
            match response {
                Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => {
                    return true;
                }
                Ok(response) if response.status().is_success() => {
                    if let Ok(payload) = response.json::<TranscriptionStatusResponse>().await {
                        if Self::is_terminal_transcription_status(&payload.status) {
                            return true;
                        }
                    }
                }
                Ok(response) if is_permanent_client_error(response.status()) => {
                    warn!(
                        "Soniox cleanup: status check for {} returned {}; giving up",
                        transcription_id,
                        response.status()
                    );
                    return false;
                }
                Ok(response) => {
                    debug!(
                        "Soniox cleanup: status check for {} returned {}",
                        transcription_id,
                        response.status()
                    );
                }
                Err(err) => {
                    debug!(
                        "Soniox cleanup: status check for {} failed: {}",
                        transcription_id, err
                    );
                }
            }
            tokio::time::sleep(CLEANUP_POLL_INTERVAL).await;
        }
        false
    }

    async fn delete_file_with_retry(http_client: &reqwest::Client, api_key: &str, file_id: &str) {
        const CLEANUP_RETRIES: u32 = 3;
        const CLEANUP_DELAY: Duration = Duration::from_secs(1);

        for attempt in 0..CLEANUP_RETRIES {
            match Self::delete_file(http_client, api_key, file_id).await {
                Ok(()) => {
                    debug!("Soniox cleanup: deleted uploaded file {}", file_id);
                    return;
                }
                Err(err) => {
                    warn!(
                        "Soniox cleanup failed for {} (attempt {}/{}): {}",
                        file_id,
                        attempt + 1,
                        CLEANUP_RETRIES,
                        err
                    );
                    if attempt < CLEANUP_RETRIES - 1 {
                        tokio::time::sleep(CLEANUP_DELAY).await;
                    }
                }
            }
        }
    }

    // Non-live shortcut fallback path: collect full audio locally, then
    // transcribe via Soniox WebSocket in one request/response session.
    pub async fn transcribe(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_samples: &[f32],
        language: Option<&str>,
        context: Option<SonioxContext>,
        language_hints_strict: bool,
    ) -> Result<String> {
        if audio_samples.is_empty() {
            return Ok(String::new());
        }
        if api_key.trim().is_empty() {
            return Err(anyhow!("Soniox API key is missing"));
        }

        self.ensure_not_cancelled(operation_id)?;

        let started_at = Instant::now();
        let model = Self::normalize_model_for_realtime(model);
        let encode_started_at = Instant::now();
        let audio_data = Self::encode_pcm_s16le_bytes(audio_samples);
        let encode_ms = encode_started_at.elapsed().as_millis();
        let language_hints = Self::normalized_language_hints(language);

        info!(
            "Soniox WebSocket fallback prepared audio: model={}, samples={}, audio_format=pcm_s16le, audio_bytes={}, sample_rate={}, channels={}, encode_ms={}",
            model,
            audio_samples.len(),
            audio_data.len(),
            SONIOX_FALLBACK_SAMPLE_RATE,
            SONIOX_FALLBACK_CHANNELS,
            encode_ms
        );

        let text = self
            .with_retry("Soniox WebSocket transcription", operation_id, || async {
                self.transcribe_once_ws(
                    operation_id,
                    api_key,
                    &model,
                    timeout_seconds,
                    &audio_data,
                    language_hints.clone(),
                    context.clone(),
                    language_hints_strict,
                )
                .await
            })
            .await?;
        info!(
            "Soniox WebSocket transcription completed in {}ms, encode_ms={}, output_len={}",
            started_at.elapsed().as_millis(),
            encode_ms,
            text.len()
        );

        Ok(text)
    }

    // Live transcription path with streaming callback for final chunks.
    // NOTE: This path intentionally avoids retry after output has started, to prevent duplicate insertions.
    pub async fn transcribe_with_streaming_callback<F>(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_samples: &[f32],
        language: Option<&str>,
        context: Option<SonioxContext>,
        language_hints_strict: bool,
        mut on_final_chunk: F,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Result<()>,
    {
        if audio_samples.is_empty() {
            return Ok(String::new());
        }
        if api_key.trim().is_empty() {
            return Err(anyhow!("Soniox API key is missing"));
        }

        self.ensure_not_cancelled(operation_id)?;

        let started_at = Instant::now();
        let model = Self::normalize_model_for_realtime(model);
        let encode_started_at = Instant::now();
        let audio_data = Self::encode_pcm_s16le_bytes(audio_samples);
        let encode_ms = encode_started_at.elapsed().as_millis();
        let language_hints = Self::normalized_language_hints(language);

        info!(
            "Soniox WebSocket streaming fallback prepared audio: model={}, samples={}, audio_format=pcm_s16le, audio_bytes={}, sample_rate={}, channels={}, encode_ms={}",
            model,
            audio_samples.len(),
            audio_data.len(),
            SONIOX_FALLBACK_SAMPLE_RATE,
            SONIOX_FALLBACK_CHANNELS,
            encode_ms
        );

        let text = self
            .await_with_cancellation(
                operation_id,
                self.transcribe_once_ws_with_callback(
                    operation_id,
                    api_key,
                    &model,
                    timeout_seconds,
                    &audio_data,
                    language_hints,
                    context,
                    language_hints_strict,
                    &mut on_final_chunk,
                ),
            )
            .await??;
        info!(
            "Soniox WebSocket streaming transcription completed in {}ms, encode_ms={}, output_len={}",
            started_at.elapsed().as_millis(),
            encode_ms,
            text.len()
        );

        Ok(text)
    }

    // File transcription path: Soniox async REST API.
    // This path uses the async transcriptions contract (language hints +
    // diarization/language-identification flags) and intentionally remains
    // separate from WS/live-only controls.
    #[cfg(test)]
    pub async fn transcribe_file_async(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_samples: &[f32],
        language: Option<&str>,
        options: SonioxAsyncTranscriptionOptions,
    ) -> Result<SonioxAsyncTranscript> {
        self.transcribe_file_async_with_strict(
            operation_id,
            api_key,
            model,
            timeout_seconds,
            audio_samples,
            language,
            options,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn transcribe_file_async_with_strict(
        &self,
        operation_id: Option<u64>,
        api_key: &str,
        model: &str,
        timeout_seconds: u32,
        audio_samples: &[f32],
        language: Option<&str>,
        options: SonioxAsyncTranscriptionOptions,
        language_hints_strict: bool,
    ) -> Result<SonioxAsyncTranscript> {
        if audio_samples.is_empty() {
            return Ok(SonioxAsyncTranscript::default());
        }
        if api_key.trim().is_empty() {
            return Err(anyhow!("Soniox API key is missing"));
        }

        self.ensure_not_cancelled(operation_id)?;

        let model = Self::normalize_model_for_async(model);
        let wav_data = encode_wav_bytes(audio_samples)?;
        let SonioxAsyncTranscriptionOptions {
            language_hints: explicit_language_hints,
            context,
            enable_speaker_diarization,
            enable_language_identification,
        } = options;
        let language_hints =
            explicit_language_hints.or_else(|| Self::normalized_language_hints(language));
        if model.chars().count() > SONIOX_ASYNC_MODEL_MAX_CHARS {
            return Err(anyhow!(
                "Soniox async model id must not exceed {} characters; received {}",
                SONIOX_ASYNC_MODEL_MAX_CHARS,
                model.chars().count()
            ));
        }
        if let Some(hints) = language_hints.as_ref() {
            if hints.len() > SONIOX_LANGUAGE_HINTS_MAX_COUNT {
                return Err(anyhow!(
                    "Soniox accepts at most {} language hints; received {}",
                    SONIOX_LANGUAGE_HINTS_MAX_COUNT,
                    hints.len()
                ));
            }
        }
        let started_at = Instant::now();

        let file_id = self
            .with_retry("Soniox file upload", operation_id, || async {
                self.upload_file_impl(api_key, &wav_data).await
            })
            .await?;

        let mut created_transcription_id: Option<String> = None;
        let mut transcription_reached_terminal_state = false;
        let result: Result<SonioxAsyncTranscript> = async {
            self.ensure_not_cancelled(operation_id)?;
            // Not cancellable once sent: if Cancel dropped an accepted create
            // request, the job ID would be lost and cleanup would delete the
            // upload while Soniox still needs it. Cancel still stops further
            // retries, and is observed again in `wait_for_completion`.
            let transcription_id = self
                .with_retry_impl("Soniox create transcription", operation_id, false, || async {
                    self.create_transcription_impl(
                        api_key,
                        &file_id,
                        &model,
                        language_hints.clone(),
                        language_hints_strict,
                        context.clone(),
                        enable_speaker_diarization,
                        enable_language_identification,
                    )
                    .await
                })
                .await?;
            created_transcription_id = Some(transcription_id.clone());

            self.wait_for_completion(
                api_key,
                &transcription_id,
                timeout_seconds,
                operation_id,
                &mut transcription_reached_terminal_state,
            )
            .await?;

            self.with_retry("Soniox get transcript", operation_id, || async {
                self.get_transcript_impl(api_key, &transcription_id).await
            })
            .await
        }
        .await;

        // A job that was cancelled or timed out may still be queued or running on
        // Soniox and still needs its uploaded file. Its cleanup waits in the
        // background for a terminal status and only then deletes both resources.
        let pending_transcription_id = if transcription_reached_terminal_state {
            None
        } else {
            created_transcription_id.clone()
        };
        let mut cleanup_transcription_id = Self::transcription_id_for_cleanup(
            created_transcription_id,
            transcription_reached_terminal_state,
        );
        let http_client = self.http_client.clone();
        let api_key = api_key.to_string();
        let cleanup_file_id = file_id;
        tokio::spawn(async move {
            if let Some(transcription_id) = pending_transcription_id {
                debug!(
                    "Soniox cleanup: waiting for non-terminal transcription {} before deleting it and its file",
                    transcription_id
                );
                if !Self::wait_for_terminal_status_for_cleanup(
                    &http_client,
                    &api_key,
                    &transcription_id,
                )
                .await
                {
                    warn!(
                        "Soniox cleanup: transcription {} did not finish in time; leaving it and file {} to Soniox retention",
                        transcription_id, cleanup_file_id
                    );
                    return;
                }
                cleanup_transcription_id = Some(transcription_id);
            }
            if let Some(transcription_id) = cleanup_transcription_id {
                Self::delete_transcription_with_retry(
                    &http_client,
                    &api_key,
                    &transcription_id,
                )
                .await;
            }
            Self::delete_file_with_retry(&http_client, &api_key, &cleanup_file_id).await;
        });

        if let Ok(ref text) = result {
            info!(
                "Soniox async REST transcription completed in {}ms, output_len={}",
                started_at.elapsed().as_millis(),
                text.text.len()
            );
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_start_payload_contains_configuration_without_credentials() {
        let request = SonioxStartRequest {
            model: "stt-rt-v6".into(),
            audio_format: "pcm_s16le".into(),
            sample_rate: Some(16_000),
            num_channels: Some(1),
            language_hints: Some(vec!["zh".into()]),
            language_hints_strict: None,
            context: None,
            enable_endpoint_detection: true,
        };
        let payload = serde_json::to_value(request).unwrap();

        assert_eq!(payload, serde_json::json!({
            "model": "stt-rt-v6",
            "audio_format": "pcm_s16le",
            "sample_rate": 16_000,
            "num_channels": 1,
            "language_hints": ["zh"],
            "enable_endpoint_detection": true
        }));
    }

    fn async_output_language(text: &str, tokens: Value) -> Option<String> {
        let tokens = serde_json::from_value::<Vec<SonioxAsyncTranscriptToken>>(tokens).unwrap();
        SonioxSttManager::homogeneous_async_output_language(text, &tokens)
    }

    #[test]
    fn async_language_uses_all_content_tokens_and_ignores_control_and_punctuation() {
        let language = async_output_language("你好，世界！", serde_json::json!([
            { "text": "你好", "language": " ZH-Hans " },
            { "text": "，" },
            { "text": "世界", "language": "zh_Hant" },
            { "text": "！" },
            { "text": "<end>" },
            { "text": "<fin>" }
        ]));

        assert_eq!(language.as_deref(), Some("zh"));
    }

    #[test]
    fn async_language_requires_complete_consistent_provider_metadata() {
        for tokens in [
            serde_json::json!([{ "text": "你好", "language": "zh" }, { "text": "世界" }]),
            serde_json::json!([{ "text": "你好", "language": "zh" }, { "text": "世界", "language": "en" }]),
            serde_json::json!([{ "text": "你好", "language": "zh" }, { "text": "世界", "language": " " }]),
            serde_json::json!([{ "text": "你好", "language": "zh" }]),
            serde_json::json!([{ "text": "世界你好", "language": "zh" }]),
            serde_json::json!([]),
        ] {
            assert_eq!(async_output_language("你好世界", tokens.clone()), None, "{tokens}");
        }
        assert_eq!(async_output_language("！", serde_json::json!([
            { "text": "！", "language": "zh" }
        ])), None);
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_aborts_pending_request_and_allows_next_operation() {
        let manager = SonioxSttManager {
            http_client: reqwest::Client::new(),
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
        };
        let operation_id = manager.start_operation();
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            manager.cancel();
        };
        let pending = manager.await_with_cancellation(
            Some(operation_id), std::future::pending::<()>(),
        );
        let (result, ()) = tokio::join!(pending, cancel);

        assert_eq!(result.unwrap_err().to_string(), "Transcription cancelled");
        let next = manager.start_operation();
        assert!(!manager.is_cancelled(next));
        assert_eq!(manager.await_with_cancellation(Some(next), async { "recovered" }).await.unwrap(), "recovered");
    }

    #[tokio::test(start_paused = true)]
    async fn websocket_write_recovery_returns_provider_auth_error() {
        let manager = SonioxSttManager {
            http_client: reqwest::Client::new(),
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
        };
        let mut read = futures_util::stream::iter(vec![
            Ok(Message::Ping(Vec::new())),
            Ok(Message::Text(r#"{"error_code":401,"error_type":"invalid_api_key"}"#.into())),
        ]);

        let error = manager.websocket_write_error(
            &mut read, None, Instant::now(), 30, anyhow!("original write failure"),
        ).await;
        assert_eq!(error.to_string(), "Soniox WebSocket error 401: invalid_api_key");
    }

    #[tokio::test(start_paused = true)]
    async fn websocket_write_recovery_is_bounded_and_cancellable() {
        let manager = SonioxSttManager {
            http_client: reqwest::Client::new(),
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
        };
        let mut read = futures_util::stream::pending::<Result<Message, tokio_tungstenite::tungstenite::Error>>();
        let started = tokio::time::Instant::now();
        let error = manager.websocket_write_error(
            &mut read, None, Instant::now(), 30, anyhow!("original write failure"),
        ).await;
        assert_eq!(error.to_string(), "original write failure");
        assert_eq!(started.elapsed(), Duration::from_millis(250));

        let operation_id = manager.start_operation();
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            manager.cancel();
        };
        let recover = manager.websocket_write_error(
            &mut read, Some(operation_id), Instant::now(), 30, anyhow!("original write failure"),
        );
        let started = tokio::time::Instant::now();
        let (error, ()) = tokio::join!(recover, cancel);
        assert_eq!(error.to_string(), "Transcription cancelled");
        assert!(started.elapsed() < Duration::from_millis(250));
    }

    #[test]
    fn websocket_read_timeout_is_not_retried() {
        let err = anyhow!("Soniox WebSocket read timed out");

        assert!(!SonioxSttManager::should_retry(
            "Soniox WebSocket transcription",
            &err
        ));
    }

    #[test]
    fn websocket_total_timeout_is_not_retried() {
        let err = anyhow!("Transcription timed out after 30 seconds");

        assert!(!SonioxSttManager::should_retry(
            "Soniox WebSocket transcription",
            &err
        ));
    }

    #[test]
    fn non_websocket_operations_keep_retry_policy() {
        let err = anyhow!("temporary network hiccup");

        assert!(SonioxSttManager::should_retry("Soniox file upload", &err));
    }

    #[test]
    fn permanent_http_client_errors_are_not_retried() {
        let http_error = |status| -> anyhow::Error {
            SonioxHttpError {
                status,
                message: "Failed to upload file: rejected".to_string(),
            }
            .into()
        };
        for operation in ["Soniox file upload", "Soniox get transcript"] {
            assert!(!SonioxSttManager::should_retry(
                operation,
                &http_error(reqwest::StatusCode::UNAUTHORIZED)
            ));
            assert!(SonioxSttManager::should_retry(
                operation,
                &http_error(reqwest::StatusCode::TOO_MANY_REQUESTS)
            ));
            assert!(SonioxSttManager::should_retry(
                operation,
                &http_error(reqwest::StatusCode::BAD_GATEWAY)
            ));
        }
    }

    #[test]
    fn async_tokens_keep_provider_timestamps_and_exact_spacing() {
        let tokens: Vec<SonioxAsyncTranscriptToken> = serde_json::from_value(serde_json::json!([
            { "text": "Beau", "start_ms": 300, "end_ms": 420 },
            { "text": "ti", "start_ms": 420, "end_ms": 540 },
            { "text": "ful day.", "start_ms": 540, "end_ms": 900 },
            { "text": "<end>", "start_ms": 900, "end_ms": 900 }
        ]))
        .unwrap();

        let timed = SonioxSttManager::build_async_timed_tokens(&tokens);
        assert_eq!(timed.len(), 3);
        assert_eq!(timed[0].start, 0.3);
        assert_eq!(timed[2].end, 0.9);
        assert!(!timed[0].prepend_space);
        assert_eq!(
            timed
                .iter()
                .map(|token| token.text.as_str())
                .collect::<String>(),
            "Beautiful day."
        );
    }

    #[test]
    fn async_failure_preserves_provider_error_details() {
        let payload: TranscriptionStatusResponse = serde_json::from_value(serde_json::json!({
            "status": "error",
            "error_type": "invalid_audio_file",
            "error_message": "Audio could not be decoded"
        }))
        .unwrap();

        assert_eq!(
            SonioxSttManager::async_transcription_failure_message(&payload),
            "Soniox transcription failed (invalid_audio_file): Audio could not be decoded"
        );
    }

    #[test]
    fn create_transcription_request_serializes_language_hints_strict_only_with_hints() {
        let strict_with_hints = SonioxSttManager::build_create_transcription_request(
            "file_1",
            "stt-async-v6",
            Some(vec!["en".into(), "ru".into()]),
            true,
            None,
            Some(true),
            Some(false),
        );
        let payload = serde_json::to_value(strict_with_hints).unwrap();
        assert_eq!(
            payload,
            serde_json::json!({
                "file_id": "file_1",
                "model": "stt-async-v6",
                "language_hints": ["en", "ru"],
                "language_hints_strict": true,
                "enable_speaker_diarization": true,
                "enable_language_identification": false
            })
        );

        let non_strict = SonioxSttManager::build_create_transcription_request(
            "file_1",
            "stt-async-v6",
            Some(vec!["en".into()]),
            false,
            None,
            None,
            None,
        );
        let payload = serde_json::to_value(non_strict).unwrap();
        assert!(payload.get("language_hints_strict").is_none());
        assert_eq!(payload["language_hints"], serde_json::json!(["en"]));

        let strict_without_hints = SonioxSttManager::build_create_transcription_request(
            "file_1",
            "stt-async-v6",
            None,
            true,
            None,
            None,
            None,
        );
        let payload = serde_json::to_value(strict_without_hints).unwrap();
        assert!(payload.get("language_hints").is_none());
        assert!(payload.get("language_hints_strict").is_none());

        let strict_with_empty_hints = SonioxSttManager::build_create_transcription_request(
            "file_1",
            "stt-async-v6",
            Some(Vec::new()),
            true,
            None,
            None,
            None,
        );
        let payload = serde_json::to_value(strict_with_empty_hints).unwrap();
        assert!(payload.get("language_hints").is_none());
        assert!(payload.get("language_hints_strict").is_none());
    }

    #[test]
    fn transcription_delete_status_classification_separates_non_retryable_from_retryable() {
        assert_eq!(
            SonioxSttManager::classify_transcription_delete_status(reqwest::StatusCode::OK),
            TranscriptionDeleteStatusOutcome::Deleted
        );
        assert_eq!(
            SonioxSttManager::classify_transcription_delete_status(reqwest::StatusCode::NO_CONTENT),
            TranscriptionDeleteStatusOutcome::Deleted
        );
        assert_eq!(
            SonioxSttManager::classify_transcription_delete_status(reqwest::StatusCode::NOT_FOUND),
            TranscriptionDeleteStatusOutcome::AlreadyGone
        );
        for status in [
            reqwest::StatusCode::CONFLICT,
            reqwest::StatusCode::BAD_REQUEST,
            reqwest::StatusCode::UNAUTHORIZED,
            reqwest::StatusCode::FORBIDDEN,
        ] {
            assert_eq!(
                SonioxSttManager::classify_transcription_delete_status(status),
                TranscriptionDeleteStatusOutcome::NonRetryableFailure,
                "{status}"
            );
        }
        for status in [
            reqwest::StatusCode::REQUEST_TIMEOUT,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            reqwest::StatusCode::BAD_GATEWAY,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert_eq!(
                SonioxSttManager::classify_transcription_delete_status(status),
                TranscriptionDeleteStatusOutcome::RetryableFailure,
                "{status}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn delete_transcription_with_retry_skips_404_and_409_and_retries_429_and_5xx() {
        for status in [
            reqwest::StatusCode::NOT_FOUND,
            reqwest::StatusCode::CONFLICT,
        ] {
            let mut attempts = 0u32;
            let started = tokio::time::Instant::now();
            SonioxSttManager::delete_transcription_with_retry_using("tx_non_retryable", || {
                attempts += 1;
                async move { Ok::<_, &str>(status) }
            })
            .await;
            assert_eq!(attempts, 1, "{status}");
            assert_eq!(started.elapsed(), Duration::ZERO, "{status}");
        }

        for status in [
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let mut attempts = 0u32;
            let started = tokio::time::Instant::now();
            SonioxSttManager::delete_transcription_with_retry_using("tx_retryable", || {
                attempts += 1;
                async move { Ok::<_, &str>(status) }
            })
            .await;
            assert_eq!(attempts, 3, "{status}");
            assert_eq!(started.elapsed(), Duration::from_secs(2), "{status}");
        }

        let mut attempts = 0u32;
        let started = tokio::time::Instant::now();
        SonioxSttManager::delete_transcription_with_retry_using("tx_recover", || {
            attempts += 1;
            let status = if attempts == 1 {
                reqwest::StatusCode::INTERNAL_SERVER_ERROR
            } else {
                reqwest::StatusCode::OK
            };
            async move { Ok::<_, &str>(status) }
        })
        .await;
        assert_eq!(attempts, 2);
        assert_eq!(started.elapsed(), Duration::from_secs(1));

        let mut attempts = 0u32;
        let started = tokio::time::Instant::now();
        SonioxSttManager::delete_transcription_with_retry_using("tx_transport_err", || {
            attempts += 1;
            async { Err::<reqwest::StatusCode, _>("connection reset") }
        })
        .await;
        assert_eq!(attempts, 3);
        assert_eq!(started.elapsed(), Duration::from_secs(2));
    }

    #[test]
    fn async_transcription_cleanup_gates_deletion_on_terminal_state() {
        assert!(SonioxSttManager::is_terminal_transcription_status("completed"));
        assert!(SonioxSttManager::is_terminal_transcription_status("error"));
        for status in ["queued", "processing", ""] {
            assert!(
                !SonioxSttManager::is_terminal_transcription_status(status),
                "{status}"
            );
        }

        assert_eq!(
            SonioxSttManager::transcription_id_for_cleanup(Some("tx_1".into()), true),
            Some("tx_1".into())
        );
        assert_eq!(
            SonioxSttManager::transcription_id_for_cleanup(Some("tx_1".into()), false),
            None
        );
        assert_eq!(SonioxSttManager::transcription_id_for_cleanup(None, true), None);
        assert_eq!(SonioxSttManager::transcription_id_for_cleanup(None, false), None);
    }
}
