//! Basic speech-to-text through GPT Astra.
//!
//! Three routes are supported, each with exactly one accepted model:
//! - `codex`: the local ChatGPT Codex app-server child process (see `codex.rs`);
//!   dictation uses warm per-recording sessions (see `pool.rs`).
//! - `openai`: direct OpenAI Responses API with the user's OpenAI key.
//! - `openrouter`: OpenRouter Chat Completions with the user's OpenRouter key.
//!
//! With `astra_codex_api_fallback` on, a failed Codex request is retried once
//! with a saved OpenAI (then OpenRouter) key.
//!
//! The whole transcript is returned only when the provider reports a completed
//! answer; incomplete or truncated answers are errors, never partial text.

pub(super) mod codex;
mod pool;

pub(crate) use codex::{check_login, codex_path};
pub(crate) use pool::ProcessMode as CodexProcessMode;
pub(crate) use pool::{
    begin_dictation_warmup, cancel_dictation_warmups, release_dictation_warmup,
    invalidate_codex_path, initialize_codex_process_mode, set_codex_process_mode, shutdown_codex, with_dictation_recording,
};

use super::{history::RequestRoute, subscription_cli::catalog::CliError};
use crate::audio_toolkit::encode_wav_bytes;

tokio::task_local! {
    static HISTORY: std::cell::RefCell<Option<RequestRoute>>;
}

pub(crate) async fn capture_history<F: std::future::Future>(future: F) -> F::Output {
    HISTORY.scope(Default::default(), future).await
}

pub(crate) fn history_route() -> Option<RequestRoute> {
    HISTORY.try_with(|slot| slot.borrow().clone()).ok().flatten()
}

fn record(
    route: RequestRoute,
    debug_context: Option<(&AppHandle, &RemoteSttSettings)>,
) {
    let debug_line = if route.error.is_none() {
        Some(if route.fallback_to.is_some() {
            format!("Astra fallback route selected: {}.", route.provider)
        } else {
            format!("Astra route selected: {}.", route.provider)
        })
    } else {
        None
    };
    let _ = HISTORY.try_with(|slot| slot.replace(Some(route)));
    if let (Some((app_handle, settings)), Some(line)) = (debug_context, debug_line) {
        super::remote_stt::record_astra_remote_stt_debug(app_handle, settings, line, false);
    }
}

fn safe_error_code(error: CliError) -> &'static str {
    match error {
        CliError::Disabled => "disabled",
        CliError::NotFound => "not_found",
        CliError::ProfileUnavailable => "profile_unavailable",
        CliError::FoundNotRunnable => "not_runnable",
        CliError::FoundNotSignedIn => "not_signed_in",
        CliError::VersionTooOld => "version_too_old",
        CliError::Timeout => "timeout",
        CliError::RateLimited => "rate_limited",
        CliError::QuotaExceeded => "quota_exceeded",
        CliError::SpendLimit => "spend_limit",
        CliError::RetryLimit => "retry_limit",
        CliError::Empty => "empty",
        CliError::Protocol => "protocol",
        CliError::Unsafe => "unsafe",
        CliError::Cancelled => "cancelled",
        CliError::ApiFailed => "api_failed",
    }
}

fn route_label(route: Route) -> &'static str {
    match route {
        Route::Codex => "Codex",
        Route::OpenAi => "OpenAI",
        Route::OpenRouter => "OpenRouter",
    }
}

fn failure_kind(message: &str) -> CliError {
    let lower = message.to_ascii_lowercase();
    crate::llm_dispatch::limit_kind(message).unwrap_or_else(|| {
        if lower.contains("codex profile unavailable") { CliError::ProfileUnavailable }
        else if lower.contains("timed out") { CliError::Timeout }
        else if lower.contains("not runnable") || lower.contains("checking codex login") ||
            lower.contains("failed to run codex") { CliError::FoundNotRunnable }
        else if lower.contains("not signed in") || lower.contains("not logged in") ||
            lower.contains("requires a chatgpt login") { CliError::FoundNotSignedIn }
        else if lower.contains("not found") { CliError::NotFound }
        else if lower.contains("disallowed tool") || lower.contains("disallowed action") { CliError::Unsafe }
        else if lower.contains("retry") { CliError::RetryLimit }
        else { CliError::Protocol }
    })
}
use crate::managers::provider_error::parse_provider_error;
use crate::managers::remote_stt::redact_remote_stt_api_key;
use crate::managers::remote_stt_keys::get_remote_stt_api_key_for_request;
use crate::settings::RemoteSttSettings;
use crate::url_security::{
    ASTRA_MODEL, LLM_OPENROUTER_BASE_URL, REMOTE_STT_OPENAI_BASE_URL, REMOTE_STT_PRESET_OPENAI,
    ROUTER_ASTRA_MODEL,
};
use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::AppHandle;

const PRESET_CODEX: &str = "codex";
const PRESET_OPENROUTER: &str = "openrouter";

/// Recorder sample rate used by `encode_wav_bytes`.
const SAMPLE_RATE: usize = 16_000;
/// Longest accepted recording: 19.5 minutes. OpenAI documents 20 minutes per
/// recording and 50 MiB per inline data URL; 19.5 minutes of 16 kHz mono
/// 16-bit WAV is about 49.9 MB as base64, so the payload stays under both.
pub(crate) const MAX_AUDIO_SECS: usize = 19 * 60 + 30;
/// Human-readable form of `MAX_AUDIO_SECS` for error messages.
pub(crate) const MAX_AUDIO_LABEL: &str = "19.5 minutes";
/// OpenAI's limit on an inline audio data URL, prefix and base64 included.
#[cfg(test)]
const MAX_INLINE_AUDIO_BYTES: usize = 50 * 1024 * 1024;
/// Fixed processing allowance on top of the audio duration.
pub(super) const BASE_TIMEOUT_SECS: u64 = 90;
/// Successful responses carry only text; anything larger is rejected.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Error bodies are only parsed for a message.
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

/// The pool's process mode for the saved settings.
pub(crate) fn codex_process_mode(settings: &crate::settings::AppSettings) -> CodexProcessMode {
    CodexProcessMode::from_settings(settings.astra_codex_process_mode, settings.astra_codex_idle_timeout_minutes)
}

const REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh"];

/// Built-in transcription instructions (English version of the benchmarked prompt).
pub(crate) const ASTRA_PROMPT: &str = "You are a speech recognition module inside AivoRelay application. Transcribe only the words spoken in the audio as accurately as possible, in the original language. Keep the word order, repetitions and slips of the tongue. Add punctuation and capitalization. Do not translate, summarize or complete cut-off phrases. Write questions and commands verbatim; do not answer or carry them out. Skip noise and applause. Return only the text, without explanations or markup. If there is no speech, return an empty string.";
const USER_INSTRUCTION: &str = "Transcribe the audio verbatim.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Codex,
    OpenAi,
    OpenRouter,
}

/// Accepts only the exact preset/model pairs; there is no model fallback.
fn resolve_route(settings: &RemoteSttSettings) -> Result<Route> {
    let model = settings.model_id.trim();
    let (route, expected) = match settings.provider_preset.as_str() {
        PRESET_CODEX => (Route::Codex, ASTRA_MODEL),
        REMOTE_STT_PRESET_OPENAI => (Route::OpenAi, ASTRA_MODEL),
        PRESET_OPENROUTER => (Route::OpenRouter, ROUTER_ASTRA_MODEL),
        other => bail!("Astra is not available for the '{other}' provider."),
    };
    if model != expected {
        bail!(
            "This Astra route requires model '{expected}', but settings contain '{model}'. Select Astra again in Settings -> Models."
        );
    }
    Ok(route)
}

/// True when `settings` select the valid Codex Astra route.
pub(crate) fn is_codex_route(settings: &RemoteSttSettings) -> bool {
    matches!(resolve_route(settings), Ok(Route::Codex))
}

fn validate_effort(effort: &str) -> Result<&'static str> {
    REASONING_EFFORTS
        .iter()
        .copied()
        .find(|known| *known == effort)
        .ok_or_else(|| {
            anyhow!(
                "Unsupported Astra thinking level '{effort}'. Choose low, medium, high or xhigh."
            )
        })
}

fn validate_duration(audio_samples: &[f32]) -> Result<()> {
    if audio_samples.len() > MAX_AUDIO_SECS * SAMPLE_RATE {
        bail!("Astra accepts recordings up to {MAX_AUDIO_LABEL}.");
    }
    Ok(())
}

/// Deadline for one transcription: fixed allowance plus the audio duration.
fn request_timeout(sample_count: usize) -> Duration {
    let audio_secs = sample_count.div_ceil(SAMPLE_RATE) as u64;
    Duration::from_secs(BASE_TIMEOUT_SECS + audio_secs)
}

pub(crate) async fn transcribe(
    client: &reqwest::Client,
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    audio_samples: &[f32],
    effort: &str,
    fast: bool,
    prompt: &str,
    codex_api_fallback: bool,
    fallback_still_enabled: impl FnOnce() -> bool + Send,
) -> Result<String> {
    let started = Instant::now();
    super::remote_stt::record_astra_remote_stt_debug(
        app_handle,
        settings,
        "Astra transcription started.".to_string(),
        false,
    );
    let result = transcribe_inner(
        client,
        app_handle,
        settings,
        audio_samples,
        effort,
        fast,
        prompt,
        codex_api_fallback,
        fallback_still_enabled,
    )
    .await;
    match &result {
        Ok(_) => super::remote_stt::record_astra_remote_stt_debug(
            app_handle,
            settings,
            format!(
                "Astra transcription succeeded (elapsed: {} ms).",
                started.elapsed().as_millis()
            ),
            false,
        ),
        Err(error) => {
            let history = history_route();
            let route = resolve_route(settings).ok();
            let code = history
                .as_ref()
                .and_then(|route| route.error)
                .unwrap_or_else(|| failure_kind(&error.to_string()));
            let provider = history
                .as_ref()
                .map(|route| route.provider.as_str())
                .or_else(|| route.map(route_label))
                .unwrap_or("Astra");
            super::remote_stt::record_astra_remote_stt_debug(
                app_handle,
                settings,
                format!(
                    "Astra {provider} transcription failed (code: {}; elapsed: {} ms).",
                    safe_error_code(code),
                    started.elapsed().as_millis()
                ),
                true,
            );
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn transcribe_inner(
    client: &reqwest::Client,
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    audio_samples: &[f32],
    effort: &str,
    fast: bool,
    prompt: &str,
    codex_api_fallback: bool,
    fallback_still_enabled: impl FnOnce() -> bool + Send,
) -> Result<String> {
    let route = resolve_route(settings)?;
    let effort = validate_effort(effort)?;
    validate_duration(audio_samples)?;
    if audio_samples.is_empty() {
        return Ok(String::new());
    }

    let wav = encode_wav_bytes(audio_samples)
        .map_err(|error| anyhow!("Failed to encode audio for Astra: {error}"))?;
    let deadline = request_timeout(audio_samples.len());
    super::remote_stt::record_astra_remote_stt_debug(
        app_handle,
        settings,
        format!(
            "Astra request settings (route: {}; thinking: {}; fast: {}; audio: {:.1}s).",
            route_label(route),
            effort,
            if fast { "on" } else { "off" },
            audio_samples.len() as f64 / SAMPLE_RATE as f64,
        ),
        false,
    );

    match route {
        Route::Codex => {
            record(
                RequestRoute::new("cli_codex", "Codex"),
                Some((app_handle, settings)),
            );
            let fallback = api_fallback_with(settings, codex_api_fallback, |candidate| {
                get_remote_stt_api_key_for_request(candidate).is_ok()
            });
            let fallback_ready = fallback.is_some();
            let request = async {
                match pool::current_recording() {
                    Some(recording_id) => {
                        pool::transcribe_dictation(
                            recording_id,
                            wav.clone(),
                            prompt.to_string(),
                            effort,
                            fast,
                            fallback_ready,
                        )
                        .await
                    }
                    None => codex::transcribe(&wav, prompt, effort, fast, fallback_ready).await,
                }
            };
            let codex_result = tokio::time::timeout(deadline, request)
                .await
                .map_err(|_| anyhow!("Astra through ChatGPT Codex timed out."))
                .and_then(|result| result);
            let codex_error = match codex_result {
                Ok(text) => return Ok(text),
                Err(error) => error,
            };
            let reason = codex_error
                .downcast_ref::<super::subscription_cli::codex::TextError>()
                .map(|error| error.0)
                .unwrap_or_else(|| failure_kind(&codex_error.to_string()));
            let mut failed = RequestRoute::new("cli_codex", "Codex");
            failed.error = Some(reason);
            record(failed, None);
            let fallback = confirmed_fallback(fallback, fallback_still_enabled);
            let Some((fallback_route, fallback_settings)) = fallback else {
                if crate::llm_dispatch::limit_kind(&codex_error.to_string()).is_some() {
                    bail!(crate::llm_dispatch::error_message("Codex", reason));
                }
                return Err(codex_error);
            };
            super::remote_stt::record_astra_remote_stt_debug(
                app_handle,
                settings,
                format!("Astra Codex route failed (code: {}).", safe_error_code(reason)),
                true,
            );
            log::warn!(
                "Astra through Codex failed (code: {}); retrying with the saved API key.",
                safe_error_code(reason)
            );
            transcribe_api(client, app_handle, fallback_route, &fallback_settings, &wav, effort, fast, prompt, deadline, Some(reason))
                .await
                .map_err(|api_error| {
                    anyhow!("{}; API fallback failed: {api_error}", crate::llm_dispatch::error_message("Codex", reason))
                })
        }
        Route::OpenAi | Route::OpenRouter => {
            transcribe_api(client, app_handle, route, settings, &wav, effort, fast, prompt, deadline, None).await
        }
    }
}

// A paid retry requires consent both when Codex starts and when it fails.
fn confirmed_fallback(
    candidate: Option<(Route, RemoteSttSettings)>,
    still_enabled: impl FnOnce() -> bool,
) -> Option<(Route, RemoteSttSettings)> {
    candidate.filter(|_| still_enabled())
}

/// Settings for the first Astra API route with a saved key: OpenAI, then
/// OpenRouter. Nothing is looked up unless the fallback is `enabled`.
fn api_fallback_with(
    settings: &RemoteSttSettings,
    enabled: bool,
    mut has_key: impl FnMut(&RemoteSttSettings) -> bool,
) -> Option<(Route, RemoteSttSettings)> {
    if !enabled {
        return None;
    }
    [
        (Route::OpenAi, REMOTE_STT_PRESET_OPENAI, REMOTE_STT_OPENAI_BASE_URL, ASTRA_MODEL),
        (Route::OpenRouter, PRESET_OPENROUTER, LLM_OPENROUTER_BASE_URL, ROUTER_ASTRA_MODEL),
    ]
    .into_iter()
    .find_map(|(route, preset, base_url, model)| {
        let candidate = RemoteSttSettings {
            provider_preset: preset.to_string(),
            base_url: base_url.to_string(),
            model_id: model.to_string(),
            ..settings.clone()
        };
        has_key(&candidate).then_some((route, candidate))
    })
}

#[allow(clippy::too_many_arguments)]
async fn transcribe_api(
    client: &reqwest::Client,
    app_handle: &AppHandle,
    route: Route,
    settings: &RemoteSttSettings,
    wav: &[u8],
    effort: &str,
    fast: bool,
    prompt: &str,
    deadline: Duration,
    fallback: Option<CliError>,
) -> Result<String> {
    let api_key = get_remote_stt_api_key_for_request(settings)?.value;
    let (url, body, label) = match route {
        Route::OpenAi => (
            format!("{REMOTE_STT_OPENAI_BASE_URL}/responses"),
            openai_payload(wav, effort, fast, prompt),
            "OpenAI",
        ),
        _ => (
            format!("{LLM_OPENROUTER_BASE_URL}/chat/completions"),
            openrouter_payload(wav, effort, fast, prompt),
            "OpenRouter",
        ),
    };
    let mut history = RequestRoute::new("api", label);
    history.key_name = super::remote_stt_keys::request_key_name(&api_key);
    if let Some(reason) = fallback { history.fallback("cli_codex", reason); }
    record(history.clone(), Some((app_handle, settings)));
    let record_failure = |code| {
        let mut failed = history.clone();
        failed.error = Some(code);
        record(failed, None);
    };
    let mut request = client.post(&url);
    if route == Route::OpenRouter {
        request = request.headers(crate::llm_client::openrouter_attribution_headers());
    }
    let response = request
        .bearer_auth(&api_key)
        .timeout(deadline)
        .json(&body)
        .send()
        .await
        .map_err(|error| {
            let message = if error.is_timeout() {
                record_failure(CliError::Timeout);
                format!("Astra request to {label} timed out.")
            } else {
                record_failure(CliError::ApiFailed);
                format!("Astra request to {label} failed: {error}")
            };
            anyhow!(redact_remote_stt_api_key(&message, &api_key))
        })?;

    let status = response.status();
    if !status.is_success() {
        let body = read_bounded(response, MAX_ERROR_BODY_BYTES)
            .await
            .unwrap_or_default();
        let message = parse_provider_error(&body, status);
        if let Some(code) = crate::llm_dispatch::limit_kind(&format!("{status} {}", String::from_utf8_lossy(&body))) {
            record_failure(code);
            bail!(crate::llm_dispatch::error_message(label, code));
        }
        record_failure(CliError::ApiFailed);
        bail!(redact_remote_stt_api_key(
            &format!("{label} Astra error: {message}"),
            &api_key
        ));
    }

    let body = read_bounded(response, MAX_RESPONSE_BYTES)
        .await
        .inspect_err(|_| record_failure(CliError::ApiFailed))
        .map_err(|error| anyhow!(redact_remote_stt_api_key(&error.to_string(), &api_key)))?;
    let json: Value = serde_json::from_slice(&body)
        .inspect_err(|_| record_failure(CliError::Protocol))
        .map_err(|_| anyhow!("{label} returned an invalid Astra response."))?;
    let parsed = match route {
        Route::OpenAi => parse_openai_response(&json),
        _ => parse_openrouter_response(&json),
    };
    parsed
        .inspect_err(|_| record_failure(CliError::ApiFailed))
        .map_err(|error| anyhow!(redact_remote_stt_api_key(&error.to_string(), &api_key)))
}

async fn read_bounded(mut response: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        bail!("Astra response exceeded the {max_bytes} byte limit.");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| anyhow!("Astra response could not be read: {error}"))?
    {
        if body.len() + chunk.len() > max_bytes {
            bail!("Astra response exceeded the {max_bytes} byte limit.");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn wav_base64(wav: &[u8]) -> String {
    BASE64_STANDARD.encode(wav)
}

/// Service tier requested by Fast mode (OpenAI and OpenRouter name it `priority`).
const FAST_SERVICE_TIER: &str = "priority";

/// OpenAI Responses API request body.
fn openai_payload(wav: &[u8], effort: &str, fast: bool, prompt: &str) -> Value {
    let mut body = json!({
        "model": ASTRA_MODEL,
        "instructions": prompt,
        "input": [{
            "role": "user",
            "content": [
                { "type": "input_text", "text": USER_INSTRUCTION },
                {
                    "type": "input_audio",
                    "audio_url": format!("data:audio/wav;base64,{}", wav_base64(wav)),
                },
            ],
        }],
        "reasoning": { "effort": effort },
        "store": false,
    });
    if fast {
        body["service_tier"] = json!(FAST_SERVICE_TIER);
    }
    body
}

/// OpenRouter Chat Completions request body.
fn openrouter_payload(wav: &[u8], effort: &str, fast: bool, prompt: &str) -> Value {
    let mut body = json!({
        "model": ROUTER_ASTRA_MODEL,
        "messages": [
            { "role": "system", "content": prompt },
            {
                "role": "user",
                "content": [
                    { "type": "text", "text": USER_INSTRUCTION },
                    {
                        "type": "input_audio",
                        "input_audio": { "data": wav_base64(wav), "format": "wav" },
                    },
                ],
            },
        ],
        "reasoning": { "effort": effort },
        "stream": false,
    });
    if fast {
        body["service_tier"] = json!(FAST_SERVICE_TIER);
    }
    body
}

/// Extracts the text of a completed Responses API answer.
fn parse_openai_response(json: &Value) -> Result<String> {
    if let Some(error) = json.get("error").filter(|error| !error.is_null()) {
        bail!("OpenAI Astra error: {}", provider_message(error));
    }
    match json.get("status").and_then(Value::as_str) {
        Some("completed") => {}
        Some("incomplete") => {
            let reason = json
                .pointer("/incomplete_details/reason")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            bail!("OpenAI returned an incomplete Astra transcript ({reason}).");
        }
        Some(other) => bail!("OpenAI Astra response has status '{other}'."),
        None => bail!("OpenAI returned an invalid Astra response."),
    }
    let output = json
        .get("output")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("OpenAI returned an invalid Astra response."))?;

    let mut parts = Vec::new();
    for item in output {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                let content = item
                    .get("content")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow!("OpenAI returned an invalid Astra response."))?;
                for part in content {
                    match part.get("type").and_then(Value::as_str) {
                        Some("output_text") => parts.push(
                            part.get("text")
                                .and_then(Value::as_str)
                                .ok_or_else(|| anyhow!("OpenAI returned an invalid Astra response."))?,
                        ),
                        Some("refusal") => bail!("OpenAI Astra refused to transcribe the audio."),
                        _ => {}
                    }
                }
            }
            Some("reasoning") => {}
            Some(other) => bail!("OpenAI Astra returned an unexpected '{other}' output."),
            None => bail!("OpenAI returned an invalid Astra response."),
        }
    }
    Ok(parts.concat().trim().to_string())
}

/// Extracts the text of a fully finished Chat Completions answer.
fn parse_openrouter_response(json: &Value) -> Result<String> {
    if let Some(error) = json.get("error").filter(|error| !error.is_null()) {
        bail!("OpenRouter Astra error: {}", provider_message(error));
    }
    let choice = json
        .pointer("/choices/0")
        .ok_or_else(|| anyhow!("OpenRouter returned an invalid Astra response."))?;
    if let Some(error) = choice.get("error").filter(|error| !error.is_null()) {
        bail!("OpenRouter Astra error: {}", provider_message(error));
    }
    match choice.get("finish_reason").and_then(Value::as_str) {
        Some("stop") => {}
        Some(reason) => bail!("OpenRouter returned an incomplete Astra transcript ({reason})."),
        None => bail!("OpenRouter returned an unfinished Astra transcript."),
    }
    let message = choice
        .get("message")
        .ok_or_else(|| anyhow!("OpenRouter returned an invalid Astra response."))?;
    if message
        .get("refusal")
        .is_some_and(|refusal| refusal.as_str().is_some_and(|text| !text.is_empty()))
    {
        bail!("OpenRouter Astra refused to transcribe the audio.");
    }
    let text = match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
        Some(_) => bail!("OpenRouter returned an invalid Astra response."),
    };
    Ok(text.trim().to_string())
}

fn provider_message(error: &Value) -> String {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .unwrap_or("unknown error");
    message.chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(preset: &str, model: &str) -> RemoteSttSettings {
        RemoteSttSettings {
            base_url: String::new(),
            provider_preset: preset.to_string(),
            allow_insecure_http: false,
            model_id: model.to_string(),
            debug_capture: false,
            debug_mode: crate::settings::RemoteSttDebugMode::Normal,
            unsafe_log_secrets: false,
        }
    }

    #[test]
    fn routes_accept_only_exact_preset_model_pairs() {
        assert_eq!(resolve_route(&settings("codex", ASTRA_MODEL)).unwrap(), Route::Codex);
        assert_eq!(resolve_route(&settings("openai", ASTRA_MODEL)).unwrap(), Route::OpenAi);
        assert_eq!(
            resolve_route(&settings("openrouter", ROUTER_ASTRA_MODEL)).unwrap(),
            Route::OpenRouter
        );
        assert!(resolve_route(&settings("codex", ROUTER_ASTRA_MODEL)).is_err());
        assert!(resolve_route(&settings("openai", ROUTER_ASTRA_MODEL)).is_err());
        assert!(resolve_route(&settings("openrouter", ASTRA_MODEL)).is_err());
        assert!(resolve_route(&settings("openai", "gpt-realtime-2.1")).is_err());
        assert!(resolve_route(&settings("groq", ASTRA_MODEL)).is_err());
    }

    #[test]
    fn only_the_valid_codex_route_gets_warm_sessions() {
        assert!(is_codex_route(&settings("codex", ASTRA_MODEL)));
        assert!(!is_codex_route(&settings("codex", ROUTER_ASTRA_MODEL)));
        assert!(!is_codex_route(&settings("openai", ASTRA_MODEL)));
        assert!(!is_codex_route(&settings("openrouter", ROUTER_ASTRA_MODEL)));
    }

    #[test]
    fn effort_must_be_a_known_level() {
        for effort in ["low", "medium", "high", "xhigh"] {
            assert_eq!(validate_effort(effort).unwrap(), effort);
        }
        for effort in ["", "minimal", "none", "LOW", " low"] {
            assert!(validate_effort(effort).is_err());
        }
    }

    #[test]
    fn duration_is_bounded_to_nineteen_and_a_half_minutes() {
        assert_eq!(MAX_AUDIO_SECS, 1170);
        let max = vec![0.0f32; MAX_AUDIO_SECS * SAMPLE_RATE];
        assert!(validate_duration(&max).is_ok());
        let over = vec![0.0f32; MAX_AUDIO_SECS * SAMPLE_RATE + 1];
        assert!(validate_duration(&over).is_err());
        assert_eq!(request_timeout(SAMPLE_RATE * 30), Duration::from_secs(BASE_TIMEOUT_SECS + 30));
    }

    #[test]
    fn longest_recording_fits_the_inline_audio_limit() {
        let wav_bytes = 44 + MAX_AUDIO_SECS * SAMPLE_RATE * 2;
        let data_url = "data:audio/wav;base64,".len() + wav_bytes.div_ceil(3) * 4;
        assert!(data_url < MAX_INLINE_AUDIO_BYTES, "{data_url} bytes");
    }

    #[test]
    fn openai_payload_uses_responses_audio_url_and_no_storage() {
        let body = openai_payload(b"RIFF", "high", false, "Custom Astra prompt");
        assert_eq!(body["model"], ASTRA_MODEL);
        assert_eq!(body["instructions"], "Custom Astra prompt");
        assert_eq!(body["store"], false);
        assert_eq!(body["reasoning"]["effort"], "high");
        let audio = &body["input"][0]["content"][1];
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["audio_url"], "data:audio/wav;base64,UklGRg==");
        assert!(body.get("service_tier").is_none());
    }

    #[test]
    fn fast_mode_adds_priority_service_tier_only_when_on() {
        let on = openai_payload(b"RIFF", "low", true, ASTRA_PROMPT);
        assert_eq!(on["service_tier"], "priority");
        assert!(openai_payload(b"RIFF", "low", false, ASTRA_PROMPT)
            .get("service_tier")
            .is_none());
        let on = openrouter_payload(b"RIFF", "low", true, ASTRA_PROMPT);
        assert_eq!(on["service_tier"], "priority");
        assert!(openrouter_payload(b"RIFF", "low", false, ASTRA_PROMPT)
            .get("service_tier")
            .is_none());
    }

    #[test]
    fn openrouter_payload_uses_system_prompt_and_inline_wav() {
        let body = openrouter_payload(b"RIFF", "xhigh", false, ASTRA_PROMPT);
        assert_eq!(body["model"], ROUTER_ASTRA_MODEL);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], ASTRA_PROMPT);
        assert_eq!(body["reasoning"]["effort"], "xhigh");
        let audio = &body["messages"][1]["content"][1];
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["input_audio"]["data"], "UklGRg==");
        assert_eq!(audio["input_audio"]["format"], "wav");
    }

    #[test]
    fn openai_parser_returns_completed_text_only() {
        let ok = json!({
            "status": "completed",
            "output": [
                { "type": "reasoning", "summary": [] },
                { "type": "message", "content": [
                    { "type": "output_text", "text": " Hello, " },
                    { "type": "output_text", "text": "world. " }
                ]}
            ]
        });
        assert_eq!(parse_openai_response(&ok).unwrap(), "Hello, world.");

        let empty = json!({ "status": "completed", "output": [] });
        assert_eq!(parse_openai_response(&empty).unwrap(), "");

        let incomplete = json!({
            "status": "incomplete",
            "incomplete_details": { "reason": "max_output_tokens" },
            "output": [{ "type": "message", "content": [{ "type": "output_text", "text": "Hel" }] }]
        });
        let error = parse_openai_response(&incomplete).unwrap_err().to_string();
        assert!(error.contains("max_output_tokens"));
        assert!(!error.contains("Hel"));

        let tool = json!({ "status": "completed", "output": [{ "type": "function_call" }] });
        assert!(parse_openai_response(&tool).is_err());

        let refusal = json!({
            "status": "completed",
            "output": [{ "type": "message", "content": [{ "type": "refusal", "refusal": "no" }] }]
        });
        assert!(parse_openai_response(&refusal).is_err());

        let failed = json!({ "status": "failed", "error": { "message": "bad audio" } });
        assert!(parse_openai_response(&failed).unwrap_err().to_string().contains("bad audio"));
    }

    #[test]
    fn openrouter_parser_requires_stop_finish_reason() {
        let ok = json!({
            "choices": [{ "finish_reason": "stop", "message": { "content": " Привет. " } }]
        });
        assert_eq!(parse_openrouter_response(&ok).unwrap(), "Привет.");

        let parts = json!({
            "choices": [{ "finish_reason": "stop", "message": { "content": [
                { "type": "text", "text": "A" }, { "type": "text", "text": "B" }
            ]}}]
        });
        assert_eq!(parse_openrouter_response(&parts).unwrap(), "AB");

        let truncated = json!({
            "choices": [{ "finish_reason": "length", "message": { "content": "Partial" } }]
        });
        assert!(parse_openrouter_response(&truncated).is_err());

        let unfinished = json!({ "choices": [{ "message": { "content": "Partial" } }] });
        assert!(parse_openrouter_response(&unfinished).is_err());

        let error = json!({ "error": { "message": "No endpoints found" } });
        assert!(parse_openrouter_response(&error)
            .unwrap_err()
            .to_string()
            .contains("No endpoints found"));

        let choice_error = json!({
            "choices": [{ "finish_reason": "error", "error": { "message": "upstream" }, "message": { "content": "" } }]
        });
        assert!(parse_openrouter_response(&choice_error).is_err());

        assert!(parse_openrouter_response(&json!({ "choices": [] })).is_err());
    }

    #[test]
    fn history_route_is_empty_outside_recording() {
        assert!(history_route().is_none());
    }

    #[tokio::test]
    async fn concurrent_astra_history_is_request_local() {
        let run = |label: &'static str| capture_history(async move {
            record(RequestRoute::new("api", label), None);
            tokio::task::yield_now().await;
            history_route().unwrap().provider
        });
        let (a, b) = tokio::join!(run("OpenAI"), run("OpenRouter"));
        assert_eq!(a, "OpenAI");
        assert_eq!(b, "OpenRouter");
        assert!(history_route().is_none());
    }

    #[test]
    fn paid_retry_requires_initial_and_current_consent() {
        let original = settings("codex", ASTRA_MODEL);
        for (initial, current) in [(true, false), (false, true), (true, true), (false, false)] {
            let candidate = api_fallback_with(&original, initial, |_| true);
            let retry = confirmed_fallback(candidate, || current);
            assert_eq!(retry.is_some(), initial && current);
        }
    }

    #[test]
    fn fallback_selection_respects_opt_in_and_key_priority() {
        let mut original = settings("codex", ASTRA_MODEL);
        original.debug_capture = true;
        // (enabled, openai key, openrouter key) -> (route, lookups)
        let cases = [
            (false, true, true, None, vec![]),
            (true, true, true, Some(Route::OpenAi), vec!["openai"]),
            (true, false, true, Some(Route::OpenRouter), vec!["openai", "openrouter"]),
            (true, false, false, None, vec!["openai", "openrouter"]),
        ];
        for (enabled, openai_key, openrouter_key, expected, expected_lookups) in cases {
            let mut lookups = Vec::new();
            let picked = api_fallback_with(&original, enabled, |candidate| {
                lookups.push(candidate.provider_preset.clone());
                match candidate.provider_preset.as_str() {
                    "openai" => openai_key,
                    "openrouter" => openrouter_key,
                    _ => false,
                }
            });
            assert_eq!(lookups, expected_lookups, "enabled={enabled}");
            assert_eq!(picked.as_ref().map(|(route, _)| *route), expected);
            if let Some((route, fallback)) = picked {
                let (preset, url, model) = match route {
                    Route::OpenAi => ("openai", REMOTE_STT_OPENAI_BASE_URL, ASTRA_MODEL),
                    _ => ("openrouter", LLM_OPENROUTER_BASE_URL, ROUTER_ASTRA_MODEL),
                };
                assert_eq!(fallback.provider_preset, preset);
                assert_eq!(fallback.base_url, url);
                assert_eq!(fallback.model_id, model);
                assert!(fallback.debug_capture, "other settings are carried over");
            }
            assert_eq!(original.provider_preset, "codex");
            assert_eq!(original.base_url, "");
            assert_eq!(original.model_id, ASTRA_MODEL);
        }
    }

    #[test]
    fn process_mode_follows_the_saved_settings() {
        use crate::settings::AstraCodexProcessMode as Mode;
        let mode_of = |mode: Option<Mode>, minutes: u32| {
            let mut app = crate::settings::get_default_settings();
            app.astra_codex_process_mode = mode;
            app.astra_codex_idle_timeout_minutes = minutes;
            codex_process_mode(&app)
        };
        assert_eq!(mode_of(None, 10), CodexProcessMode::OnPress);
        assert_eq!(mode_of(Some(Mode::OnPress), 10), CodexProcessMode::OnPress);
        assert_eq!(mode_of(Some(Mode::Always), 10), CodexProcessMode::Always);
        for (minutes, secs) in [(0, 60), (10, 600), (u32::MAX, 240 * 60)] {
            assert_eq!(
                mode_of(Some(Mode::IdleTimeout), minutes),
                CodexProcessMode::IdleTimeout(Duration::from_secs(secs)),
                "{minutes} minutes"
            );
        }
    }
}
