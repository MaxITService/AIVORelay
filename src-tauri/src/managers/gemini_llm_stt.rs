//! Basic speech-to-text through the Gemini audio LLMs (4 Neon and Helium).
//!
//! Completed recordings and files only. Five routes per model:
//! - `antigravity`: the local `agy` CLI over ACP with its own sign-in, no API key.
//! - `google`: Gemini API `generateContent` with the user's Google key.
//! - `vertex`: Vertex AI `generateContent` with the user's Google Cloud API key.
//! - `vercel`: Vercel AI Gateway Chat Completions with the user's Vercel key.
//! - `openrouter`: OpenRouter Chat Completions with the user's OpenRouter key.
//!
//! The Antigravity route can continue through the other four (`fallback`).

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio_util::sync::CancellationToken;

mod fallback;
mod route;
use route::Wire;
pub(crate) use fallback::{fallback_status, forget_key, validate_chain};

use super::astra_stt::{
    chat_audio_payload, parse_chat_completion, read_bounded, request_timeout, MAX_ERROR_BODY_BYTES, MAX_RESPONSE_BYTES, USER_INSTRUCTION,
};
use super::history::RequestRoute;
use super::provider_error::{parse_provider_error, parse_provider_error_value};
use super::remote_stt::{record_astra_remote_stt_debug, redact_remote_stt_api_key};
use super::remote_stt_keys::get_remote_stt_api_key_for_request;
use super::stt_audio::{AudioClip, RequestAudio};
use super::subscription_cli::{catalog::CliError, codex::TextError, is_quota_notice, pool};
use crate::settings::{AppSettings, CliKind, GeminiLlmFallbackRoute, LlmAudioCompression, RemoteSttSettings};
use crate::url_security::{is_gemini_llm_stt, REMOTE_STT_PRESET_ANTIGRAVITY};

const SAMPLE_RATE: usize = 16_000;
/// The Gemini API caps an inline request at 20 MB; base64 16 kHz mono WAV reaches
/// that shortly after seven minutes. All routes use the same limit.
pub(crate) const MAX_AUDIO_SECS: usize = 7 * 60;
/// Human-readable form of `MAX_AUDIO_SECS` for error messages.
pub(crate) const MAX_AUDIO_LABEL: &str = "7 minutes";
/// Model family used in error messages.
const NAME: &str = "Gemini";
const CHAT_REASONING_EFFORT: &str = "low";
// The `generateContent` models default to `high`.
const GENERATE_CONTENT_THINKING_LEVEL: &str = "LOW";
pub(crate) const VERTEX_KEY_REJECTED: &str =
    "Vertex AI rejected the API key. A Google Cloud API key with Vertex AI access is needed.";

fn validate_duration(audio_samples: &[f32]) -> Result<()> {
    if audio_samples.len() > MAX_AUDIO_SECS * SAMPLE_RATE {
        bail!("Gemini Neon/Helium accept recordings up to {MAX_AUDIO_LABEL}.");
    }
    Ok(())
}

/// Gemini API `generateContent` request body.
fn google_payload(clip: &AudioClip, prompt: &str) -> Value {
    json!({
        "systemInstruction": { "parts": [{ "text": prompt }] },
        "contents": [{
            "role": "user",
            "parts": [
                { "text": USER_INSTRUCTION },
                { "inlineData": { "mimeType": clip.mime(), "data": clip.base64() } },
            ],
        }],
        "generationConfig": {
            "thinkingConfig": { "thinkingLevel": GENERATE_CONTENT_THINKING_LEVEL },
        },
    })
}

/// Vercel AI Gateway request body. The gateway rejects `input_audio`, so the
/// clip goes as a file part.
fn vercel_payload(model: &str, clip: &AudioClip, prompt: &str) -> Value {
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": prompt },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": USER_INSTRUCTION },
                    {
                        "type": "file",
                        "file": {
                            "data": clip.base64(),
                            "media_type": clip.mime(),
                            "filename": clip.file_name(),
                        },
                    },
                ],
            },
        ],
        "reasoning_effort": CHAT_REASONING_EFFORT,
        "stream": false,
    })
}

/// Extracts the text of a fully finished `generateContent` answer.
fn parse_google_response(json: &Value, label: &str, api_key: &str) -> Result<String> {
    if json.get("error").is_some_and(|error| !error.is_null()) {
        bail!(
            "{label} Gemini error: {}",
            parse_provider_error_value(json, "unknown error", Some(api_key))
        );
    }
    if let Some(reason) = json
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        bail!("{label} blocked the transcription request ({reason}).");
    }
    let candidate = json
        .pointer("/candidates/0")
        .ok_or_else(|| anyhow!("{label} returned an invalid Gemini response."))?;
    match candidate.get("finishReason").and_then(Value::as_str) {
        Some("STOP") => {}
        Some(reason) => bail!("{label} returned an incomplete Gemini transcript ({reason})."),
        None => bail!("{label} returned an unfinished Gemini transcript."),
    }
    let text: String = candidate
        .pointer("/content/parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    Ok(text.trim().to_string())
}

fn configure_process_mode(settings: &AppSettings, trigger: pool::Trigger) {
    pool::configure(
        CliKind::Antigravity,
        pool::Owner::GeminiStt,
        pool::ProcessMode::from_settings(
            Some(settings.gemini_llm_antigravity_process_mode),
            settings.gemini_llm_antigravity_idle_timeout_minutes,
        ),
        super::subscription_cli::catalog::released(CliKind::Antigravity),
        trigger,
    );
}

pub(crate) fn initialize_process_mode(settings: &AppSettings) {
    configure_process_mode(settings, pool::Trigger::AppStart);
}

pub(crate) fn set_process_mode(settings: &AppSettings) {
    configure_process_mode(settings, pool::Trigger::SettingsChange);
}

fn warm_key(recording_id: u64) -> pool::WarmKey {
    pool::WarmKey { owner: pool::Owner::GeminiStt, recording_id }
}

fn antigravity_spec(model: &str, prompt: &str) -> pool::SessionSpec {
    pool::SessionSpec::new(CliKind::Antigravity, model.into(), prompt.into())
}

fn start_reason(trigger: pool::Trigger) -> pool::StartReason {
    pool::StartReason { owner: pool::Owner::GeminiStt, trigger, profile: None }
}

/// Prepares `agy` while the user speaks. Astra's release and cancel calls cover
/// this worker too.
pub(crate) fn begin_dictation_warmup(recording_id: u64, settings: &RemoteSttSettings, prompt: &str) {
    let model = settings.model_id.trim();
    if settings.provider_preset == REMOTE_STT_PRESET_ANTIGRAVITY
        && is_gemini_llm_stt(&settings.provider_preset, model)
    {
        pool::begin(
            warm_key(recording_id),
            antigravity_spec(model, prompt),
            start_reason(pool::Trigger::Dictation),
        );
    }
}

/// One ACP turn on a pooled `agy` worker.
async fn antigravity_turn(
    model: &str,
    prompt: &str,
    wav: &[u8],
) -> Result<(String, bool), CliError> {
    let (login, lease) = tokio::join!(
        super::subscription_cli::require_antigravity_stt_login(),
        pool::acquire(
            super::astra_stt::current_recording().map(warm_key),
            antigravity_spec(model, prompt),
            start_reason(pool::Trigger::OnDemand),
            CancellationToken::new(),
        ),
    );
    login?;
    let mut lease = lease.map_err(|error| {
        error
            .downcast_ref::<TextError>()
            .map_or(CliError::Protocol, |error| error.0)
    })?;
    let answer = lease.run_acp_audio(Some(prompt), wav).await?;
    pool::recycle(lease).await;
    Ok(answer)
}

fn antigravity_error(error: CliError) -> &'static str {
    match error {
        CliError::NotFound | CliError::FoundNotRunnable | CliError::ProfileUnavailable => {
            "Antigravity CLI (agy) was not found or cannot run. Install it, or set its path in the post-processing settings."
        }
        CliError::ModelUnavailable => {
            "Your Antigravity account or CLI version does not offer this Gemini model. Update agy or choose another model."
        }
        CliError::Disabled => "The Antigravity CLI is not available in this build.",
        CliError::FoundNotSignedIn => {
            "Sign in to Antigravity: run 'agy login' in a terminal, then try again."
        }
        CliError::VersionTooOld => {
            "Update the Antigravity CLI (agy): this version cannot transcribe audio."
        }
        CliError::QuotaExceeded | CliError::SpendLimit => {
            "Antigravity quota is used up. Try again after it resets."
        }
        CliError::RateLimited | CliError::RetryLimit => {
            "Antigravity is rate limited. Try again shortly."
        }
        CliError::Timeout => "Antigravity transcription timed out.",
        CliError::Cancelled => "Antigravity transcription was cancelled.",
        CliError::Unsafe => {
            "Antigravity transcription was stopped: the agent did something other than answer."
        }
        CliError::Empty | CliError::Protocol | CliError::ApiFailed => {
            "Antigravity transcription failed."
        }
    }
}

/// Connection test for the Antigravity route: `agy` is found and signed in.
pub(crate) async fn check_antigravity_login() -> Result<()> {
    super::subscription_cli::require_antigravity_stt_login()
        .await
        .map_err(|error| anyhow!(antigravity_error(error)))
}

/// A failed route and the error kind that drives the backup chain.
struct RouteFailure {
    reason: CliError,
    message: String,
    /// Time until the limit resets, when the route reports one.
    reset_in_ms: Option<i64>,
}

/// The `Resets in 1h36m11s` part of a quota notice, in milliseconds.
fn quota_reset_in_ms(notice: &str) -> Option<i64> {
    let notice = notice.to_ascii_lowercase();
    let (_, rest) = notice.split_once("resets in ")?;
    let mut number: Option<i64> = None;
    let mut total: i64 = 0;
    for c in rest.chars() {
        if let Some(digit) = c.to_digit(10) {
            number = Some(number.unwrap_or(0).saturating_mul(10).saturating_add(digit.into()));
            continue;
        }
        let seconds = match c {
            'd' => 86_400,
            'h' => 3_600,
            'm' => 60,
            's' => 1,
            _ => break,
        };
        let Some(value) = number.take() else { break };
        total = total.saturating_add(value.saturating_mul(seconds));
    }
    (total > 0).then(|| total.saturating_mul(1_000))
}

/// The quota message with the reset time, when the notice has one.
fn quota_message(reset_in_ms: Option<i64>) -> String {
    let Some(ms) = reset_in_ms else {
        return antigravity_error(CliError::QuotaExceeded).to_string();
    };
    // Rounded up: the quota is not back before the shown time.
    let minutes = ms.saturating_add(59_999) / 60_000;
    let (days, hours, minutes) = (minutes / 1_440, minutes / 60 % 24, minutes % 60);
    let time = match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    };
    format!("Antigravity quota is used up. It resets in {time}.")
}

/// The key-less route. It never reads an API key.
async fn transcribe_antigravity(
    model: &str,
    prompt: &str,
    wav: &[u8],
) -> Result<String, RouteFailure> {
    antigravity_outcome(antigravity_turn(model, prompt, wav).await)
}

/// Turns the answer of an `agy` turn into a transcript or a route failure.
fn antigravity_outcome(turn: Result<(String, bool), CliError>) -> Result<String, RouteFailure> {
    let mut reset_in_ms = None;
    let (reason, message) = match turn {
        Ok((text, _)) if is_quota_notice(&text) => {
            reset_in_ms = quota_reset_in_ms(&text);
            (
                CliError::QuotaExceeded,
                quota_message(reset_in_ms),
            )
        }
        Ok((text, false)) => return Ok(text.trim().to_string()),
        // No answer text for a finished turn means there was nothing to transcribe.
        Err(CliError::Empty) => return Ok(String::new()),
        Ok((_, true)) => (
            CliError::Protocol,
            "Antigravity returned an incomplete Gemini transcript.".to_string(),
        ),
        Err(error) => (error, antigravity_error(error).to_string()),
    };
    Err(RouteFailure {
        reason,
        message,
        reset_in_ms,
    })
}

fn http_failure_kind(status: reqwest::StatusCode, body: &str) -> CliError {
    crate::llm_dispatch::limit_kind(&format!("{status} {body}")).unwrap_or(match status.as_u16() {
        402 => CliError::SpendLimit,
        // 503 and 529 mean the model has no capacity right now.
        429 | 503 | 529 => CliError::RateLimited,
        _ => CliError::ApiFailed,
    })
}

/// The request of an API route with the user's key.
fn api_request(
    client: &reqwest::Client,
    route: GeminiLlmFallbackRoute,
    model: &str,
    key: &str,
    clip: &AudioClip,
    prompt: &str,
) -> reqwest::RequestBuilder {
    let base_url = route.base_url();
    match route.wire() {
        Wire::GenerateContent => client
            .post(format!("{base_url}/models/{model}:generateContent"))
            .header("x-goog-api-key", key)
            .json(&google_payload(clip, prompt)),
        Wire::ChatCompletions => client
            .post(format!("{base_url}/chat/completions"))
            .headers(crate::llm_client::openrouter_attribution_headers())
            .bearer_auth(key)
            .json(&chat_audio_payload(
                model,
                clip,
                CHAT_REASONING_EFFORT,
                prompt,
            )),
        Wire::VercelChat => client
            .post(format!("{base_url}/chat/completions"))
            .bearer_auth(key)
            .json(&vercel_payload(model, clip, prompt)),
    }
}

/// Error text of a refused request. Vertex AI answers a key it cannot accept with
/// a 401 that asks for OAuth2, which misleads.
fn http_error_message(
    route: GeminiLlmFallbackRoute,
    status: reqwest::StatusCode,
    body: &[u8],
    api_key: &str,
) -> String {
    if route == GeminiLlmFallbackRoute::Vertex && status == reqwest::StatusCode::UNAUTHORIZED {
        return VERTEX_KEY_REJECTED.to_string();
    }
    format!("{} Gemini error: {}", route.label(), parse_provider_error(body, status, api_key))
}

/// One request of an API route with the user's key.
async fn transcribe_api(
    client: &reqwest::Client,
    route: GeminiLlmFallbackRoute,
    settings: &RemoteSttSettings,
    key: &str,
    audio: &RequestAudio<'_>,
    prompt: &str,
    timeout: std::time::Duration,
) -> Result<String, RouteFailure> {
    let model = settings.model_id.trim();
    let label = route.label();

    let mut reason = CliError::ApiFailed;
    let result = async {
        let started = std::time::Instant::now();
        let mut clip = audio.best()?;
        let response = loop {
            log::debug!("Gemini audio sent to {label}: {}", clip.summary());
            let response = api_request(client, route, model, key, clip, prompt)
                .timeout(timeout.saturating_sub(started.elapsed()))
                .send()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        reason = CliError::Timeout;
                        anyhow!("Gemini request to {label} timed out.")
                    } else {
                        anyhow!("Gemini request to {label} failed: {error}")
                    }
                })?;
            match audio.wav_after_rejection(clip, response.status()) {
                Some(wav) => clip = wav,
                None => break response,
            }
        };
        let status = response.status();
        if !status.is_success() {
            let body = read_bounded(response, MAX_ERROR_BODY_BYTES, NAME)
                .await
                .unwrap_or_default();
            reason = http_failure_kind(status, &String::from_utf8_lossy(&body));
            bail!(http_error_message(route, status, &body, key));
        }
        let body = read_bounded(response, MAX_RESPONSE_BYTES, NAME).await?;
        let json: Value = serde_json::from_slice(&body)
            .map_err(|_| anyhow!("{label} returned an invalid Gemini response."))?;
        let parsed = match route.wire() {
            Wire::GenerateContent => parse_google_response(&json, label, key),
            Wire::ChatCompletions => parse_chat_completion(&json, NAME, key),
            // The shared parser names OpenRouter in its errors.
            Wire::VercelChat => parse_chat_completion(&json, NAME, key)
                .map_err(|error| anyhow!(error.to_string().replacen("OpenRouter", label, 1))),
        };
        parsed.inspect_err(|error| {
            if let Some(limit) = crate::llm_dispatch::limit_kind(&error.to_string()) {
                reason = limit;
            }
        })
    }
    .await;

    result.map_err(|error| RouteFailure {
        reason,
        message: redact_remote_stt_api_key(&error.to_string(), key),
        reset_in_ms: None,
    })
}

fn log_request(
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    route: &str,
    sample_count: usize,
) {
    record_astra_remote_stt_debug(
        app_handle,
        settings,
        format!(
            "Gemini request (route: {route}; model: {}; audio: {:.1}s).",
            settings.model_id.trim(),
            sample_count as f64 / SAMPLE_RATE as f64,
        ),
        false,
    );
}

pub(crate) async fn transcribe(
    client: &reqwest::Client,
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    audio_samples: &[f32],
    compression: LlmAudioCompression,
    prompt: &str,
) -> Result<String> {
    let model = settings.model_id.trim();
    if !is_gemini_llm_stt(&settings.provider_preset, model) {
        bail!(
            "Gemini Neon/Helium are not available for '{}' with model '{model}'.",
            settings.provider_preset
        );
    }
    validate_duration(audio_samples)?;
    if audio_samples.is_empty() {
        return Ok(String::new());
    }

    let audio = RequestAudio::new(audio_samples, compression);
    if settings.provider_preset == REMOTE_STT_PRESET_ANTIGRAVITY {
        return fallback::transcribe_chain(
            client,
            app_handle,
            settings,
            &audio,
            audio_samples.len(),
            prompt,
        )
        .await;
    }
    let route = GeminiLlmFallbackRoute::from_preset(&settings.provider_preset)
        .ok_or_else(|| anyhow!("Unknown Gemini route '{}'.", settings.provider_preset))?;
    let key = get_remote_stt_api_key_for_request(settings)?.value;
    let (route_id, provider) = fallback::history_ids(Some(route));
    let mut history = RequestRoute::new(route_id, provider);
    history.key_name = super::remote_stt_keys::request_key_name(&key);
    super::astra_stt::record(history.clone(), None);
    log_request(app_handle, settings, provider, audio_samples.len());

    transcribe_api(
        client,
        route,
        settings,
        &key,
        &audio,
        prompt,
        request_timeout(audio_samples.len()),
    )
    .await
    .map_err(|failure| {
        history.error = Some(failure.reason);
        super::astra_stt::record(history, None);
        record_astra_remote_stt_debug(app_handle, settings, failure.message.clone(), true);
        anyhow!(failure.message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_errors_tell_limits_and_capacity_apart() {
        use reqwest::StatusCode;
        let kind = |status, body| http_failure_kind(status, body);
        assert_eq!(
            kind(StatusCode::TOO_MANY_REQUESTS, "Resource has been exhausted"),
            CliError::RateLimited
        );
        assert_eq!(
            kind(StatusCode::SERVICE_UNAVAILABLE, "overloaded"),
            CliError::RateLimited
        );
        assert_eq!(kind(StatusCode::PAYMENT_REQUIRED, ""), CliError::SpendLimit);
        assert_eq!(kind(StatusCode::BAD_REQUEST, "bad"), CliError::ApiFailed);
    }

    #[test]
    fn payloads_carry_the_prompt_and_wav() {
        let google = google_payload(&AudioClip::wav_for_test(b"wav"), "PROMPT");
        assert_eq!(google["systemInstruction"]["parts"][0]["text"], "PROMPT");
        let parts = &google["contents"][0]["parts"];
        assert_eq!(parts[0]["text"], USER_INSTRUCTION);
        assert_eq!(parts[1]["inlineData"]["mimeType"], "audio/wav");
        assert_eq!(parts[1]["inlineData"]["data"], "d2F2");
        // Google and Vertex AI share this body.
        assert_eq!(google["generationConfig"]["thinkingConfig"]["thinkingLevel"], "LOW");

        let router = chat_audio_payload(
            crate::url_security::ROUTER_GEMINI_NEON_MODEL,
            &AudioClip::wav_for_test(b"wav"),
            CHAT_REASONING_EFFORT,
            "PROMPT",
        );
        assert_eq!(router["model"], "google/gemini-4-neon");
        assert_eq!(router["messages"][0]["content"], "PROMPT");
        assert_eq!(router["messages"][1]["content"][1]["input_audio"]["format"], "wav");
        assert_eq!(router["reasoning"]["effort"], "low");
        assert_eq!(router["stream"], false);
        assert!(router.get("service_tier").is_none());
    }

    #[test]
    fn payloads_name_the_format_of_a_compressed_clip() {
        let clip = AudioClip::ogg_for_test(b"OggS");
        let google = google_payload(&clip, "PROMPT");
        let inline = &google["contents"][0]["parts"][1]["inlineData"];
        assert_eq!(inline["mimeType"], "audio/ogg");
        assert_eq!(inline["data"], "T2dnUw==");
        let vercel = vercel_payload("google/gemini-helium", &clip, "PROMPT");
        let file = &vercel["messages"][1]["content"][1]["file"];
        assert_eq!(file["media_type"], "audio/ogg");
        assert_eq!(file["filename"], "audio.ogg");
    }

    #[test]
    fn google_response_skips_thoughts_and_reports_problems() {
        let ok = json!({ "candidates": [{
            "finishReason": "STOP",
            "content": { "parts": [
                { "text": "thinking", "thought": true },
                { "text": "Hello " },
                { "text": "world." },
            ] },
        }] });
        assert_eq!(parse_google_response(&ok, "Google", "").unwrap(), "Hello world.");

        let blocked = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        assert_eq!(
            parse_google_response(&blocked, "Vertex AI", "").unwrap_err().to_string(),
            "Vertex AI blocked the transcription request (SAFETY)."
        );

        let truncated = json!({ "candidates": [{ "finishReason": "MAX_TOKENS" }] });
        assert!(parse_google_response(&truncated, "Google", "")
            .unwrap_err()
            .to_string()
            .contains("MAX_TOKENS"));
    }

    #[test]
    fn vertex_requests_go_to_the_vertex_endpoint_with_the_api_key_header() {
        let client = reqwest::Client::new();
        let request = |route| {
            api_request(&client, route, "gemini-4-neon", "test-key", &AudioClip::wav_for_test(b"wav"), "PROMPT")
                .build()
                .unwrap()
        };
        let vertex = request(GeminiLlmFallbackRoute::Vertex);
        assert_eq!(vertex.method(), reqwest::Method::POST);
        assert_eq!(
            vertex.url().as_str(),
            "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-4-neon:generateContent"
        );
        assert_eq!(vertex.headers()["x-goog-api-key"], "test-key");
        assert!(vertex.headers().get("authorization").is_none());
        let google = request(GeminiLlmFallbackRoute::Google);
        assert_eq!(
            vertex.body().and_then(|body| body.as_bytes()),
            google.body().and_then(|body| body.as_bytes())
        );
        assert_eq!(google.url().host_str(), Some("generativelanguage.googleapis.com"));
    }

    #[test]
    fn vercel_requests_carry_the_audio_as_a_file_part() {
        let request = api_request(
            &reqwest::Client::new(),
            GeminiLlmFallbackRoute::Vercel,
            crate::url_security::ROUTER_GEMINI_HELIUM_MODEL,
            "test-key",
            &AudioClip::wav_for_test(b"wav"),
            "PROMPT",
        )
        .build()
        .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.url().as_str(), "https://ai-gateway.vercel.sh/v1/chat/completions");
        assert_eq!(request.headers()["authorization"], "Bearer test-key");
        let body: Value = serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["model"], "google/gemini-helium");
        assert_eq!(body["messages"][0]["content"], "PROMPT");
        let audio = &body["messages"][1]["content"][1];
        assert_eq!(audio["type"], "file");
        assert_eq!(audio["file"]["data"], "d2F2");
        assert_eq!(audio["file"]["media_type"], "audio/wav");
        assert_eq!(audio["file"]["filename"], "audio.wav");
        assert!(!body.to_string().contains("input_audio"));
        assert_eq!(body["reasoning_effort"], "low");
        assert!(body.get("reasoning").is_none());
        assert_eq!(body["stream"], false);
    }

    #[test]
    fn a_rejected_vertex_key_gets_a_short_message() {
        use reqwest::StatusCode;
        let body = br#"{"error":{"message":"API keys are not supported by this API. Expected OAuth2 access token."}}"#;
        let message = |route, status| http_error_message(route, status, body, "");
        assert_eq!(
            message(GeminiLlmFallbackRoute::Vertex, StatusCode::UNAUTHORIZED),
            VERTEX_KEY_REJECTED
        );
        for (route, status) in [
            (GeminiLlmFallbackRoute::Vertex, StatusCode::FORBIDDEN),
            (GeminiLlmFallbackRoute::Google, StatusCode::UNAUTHORIZED),
        ] {
            let text = message(route, status);
            assert!(text.starts_with(route.label()) && text.contains("OAuth2"), "{text}");
        }
    }

    #[test]
    fn openrouter_response_returns_content() {
        let ok = json!({ "choices": [{
            "finish_reason": "stop",
            "message": { "content": " Hello. " },
        }] });
        assert_eq!(parse_chat_completion(&ok, NAME, "").unwrap(), "Hello.");
    }

    #[test]
    fn antigravity_errors_tell_the_user_what_to_do() {
        assert!(antigravity_error(CliError::NotFound).contains("Install"));
        assert!(antigravity_error(CliError::FoundNotSignedIn).contains("agy login"));
        assert!(antigravity_error(CliError::QuotaExceeded).contains("quota"));
        assert!(antigravity_error(CliError::RateLimited).contains("rate limited"));
    }

    #[test]
    fn antigravity_quota_notice_is_an_error_not_a_transcript() {
        let notice = "\u{26A0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h36m11s.";
        for truncated in [false, true] {
            let failure = antigravity_outcome(Ok((notice.to_string(), truncated))).unwrap_err();
            assert_eq!(failure.reason, CliError::QuotaExceeded);
            assert_eq!(failure.reset_in_ms, Some((3600 + 36 * 60 + 11) * 1000));
            assert_eq!(failure.message, "Antigravity quota is used up. It resets in 1 h 37 min.");
        }
        assert_eq!(quota_reset_in_ms("Resets in 45s."), Some(45_000));
        assert_eq!(quota_reset_in_ms("Resets soon."), None);
        assert!(quota_message(Some(45_000)).ends_with("in 1 min."));
        assert!(quota_message(Some(50 * 3_600_000)).ends_with("in 2 d 2 h."));
        assert!(quota_message(None).contains("after it resets"));
        // A long dictation about a quota stays a transcript.
        let spoken = "Individual quota reached. Please upgrade your subscription. ".repeat(6);
        let spoken = spoken.trim();
        assert_eq!(antigravity_outcome(Ok((spoken.to_string(), false))).ok().unwrap(), spoken);
    }

    #[test]
    fn audio_longer_than_the_limit_is_rejected() {
        assert!(validate_duration(&vec![0.0; MAX_AUDIO_SECS * SAMPLE_RATE]).is_ok());
        assert!(validate_duration(&vec![0.0; MAX_AUDIO_SECS * SAMPLE_RATE + 1]).is_err());
    }
}
