//! Basic speech-to-text through the Gemini audio LLMs (4 Neon and Helium).
//!
//! Completed recordings and files only. Two routes per model:
//! - `google`: Gemini API `generateContent` with the user's Google key.
//! - `openrouter`: OpenRouter Chat Completions with the user's OpenRouter key.

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tauri::AppHandle;

use super::astra_stt::{
    chat_audio_payload, parse_chat_completion, read_bounded, request_timeout, wav_base64,
    MAX_ERROR_BODY_BYTES, MAX_RESPONSE_BYTES, USER_INSTRUCTION,
};
use super::provider_error::{parse_provider_error, parse_provider_error_value};
use super::remote_stt::{record_astra_remote_stt_debug, redact_remote_stt_api_key};
use super::remote_stt_keys::get_remote_stt_api_key_for_request;
use crate::audio_toolkit::encode_wav_bytes;
use crate::settings::RemoteSttSettings;
use crate::url_security::{
    is_gemini_llm_stt, LLM_OPENROUTER_BASE_URL, REMOTE_STT_GOOGLE_BASE_URL,
    REMOTE_STT_PRESET_GOOGLE,
};

const SAMPLE_RATE: usize = 16_000;
/// Google caps an inline request at 20 MB; base64 16 kHz mono WAV reaches that
/// shortly after seven minutes. Both routes use the same limit.
pub(crate) const MAX_AUDIO_SECS: usize = 7 * 60;
/// Human-readable form of `MAX_AUDIO_SECS` for error messages.
pub(crate) const MAX_AUDIO_LABEL: &str = "7 minutes";
/// Model family used in error messages.
const NAME: &str = "Gemini";
const OPENROUTER_REASONING_EFFORT: &str = "low";

fn validate_duration(audio_samples: &[f32]) -> Result<()> {
    if audio_samples.len() > MAX_AUDIO_SECS * SAMPLE_RATE {
        bail!("Gemini Neon/Helium accept recordings up to {MAX_AUDIO_LABEL}.");
    }
    Ok(())
}

/// Gemini API `generateContent` request body.
fn google_payload(wav: &[u8], prompt: &str) -> Value {
    json!({
        "systemInstruction": { "parts": [{ "text": prompt }] },
        "contents": [{
            "role": "user",
            "parts": [
                { "text": USER_INSTRUCTION },
                { "inlineData": { "mimeType": "audio/wav", "data": wav_base64(wav) } },
            ],
        }],
    })
}

/// Extracts the text of a fully finished `generateContent` answer.
fn parse_google_response(json: &Value) -> Result<String> {
    if json.get("error").is_some_and(|error| !error.is_null()) {
        bail!(
            "Google Gemini error: {}",
            parse_provider_error_value(json, "unknown error")
        );
    }
    if let Some(reason) = json
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        bail!("Google blocked the transcription request ({reason}).");
    }
    let candidate = json
        .pointer("/candidates/0")
        .ok_or_else(|| anyhow!("Google returned an invalid Gemini response."))?;
    match candidate.get("finishReason").and_then(Value::as_str) {
        Some("STOP") => {}
        Some(reason) => bail!("Google returned an incomplete Gemini transcript ({reason})."),
        None => bail!("Google returned an unfinished Gemini transcript."),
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

pub(crate) async fn transcribe(
    client: &reqwest::Client,
    app_handle: &AppHandle,
    settings: &RemoteSttSettings,
    audio_samples: &[f32],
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

    let wav = encode_wav_bytes(audio_samples)
        .map_err(|error| anyhow!("Failed to encode audio for Gemini: {error}"))?;
    let key = get_remote_stt_api_key_for_request(settings)?.value;
    let google = settings.provider_preset == REMOTE_STT_PRESET_GOOGLE;
    let label = if google { "Google" } else { "OpenRouter" };
    let request = if google {
        client
            .post(format!(
                "{REMOTE_STT_GOOGLE_BASE_URL}/models/{model}:generateContent"
            ))
            .header("x-goog-api-key", &key)
            .json(&google_payload(&wav, prompt))
    } else {
        client
            .post(format!("{LLM_OPENROUTER_BASE_URL}/chat/completions"))
            .headers(crate::llm_client::openrouter_attribution_headers())
            .bearer_auth(&key)
            .json(&chat_audio_payload(
                model,
                &wav,
                OPENROUTER_REASONING_EFFORT,
                prompt,
            ))
    };
    record_astra_remote_stt_debug(
        app_handle,
        settings,
        format!(
            "Gemini request (route: {label}; model: {model}; audio: {:.1}s).",
            audio_samples.len() as f64 / SAMPLE_RATE as f64,
        ),
        false,
    );

    let result = async {
        let response = request
            .timeout(request_timeout(audio_samples.len()))
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    anyhow!("Gemini request to {label} timed out.")
                } else {
                    anyhow!("Gemini request to {label} failed: {error}")
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            let body = read_bounded(response, MAX_ERROR_BODY_BYTES, NAME)
                .await
                .unwrap_or_default();
            bail!(
                "{label} Gemini error: {}",
                parse_provider_error(&body, status)
            );
        }
        let body = read_bounded(response, MAX_RESPONSE_BYTES, NAME).await?;
        let json: Value = serde_json::from_slice(&body)
            .map_err(|_| anyhow!("{label} returned an invalid Gemini response."))?;
        if google {
            parse_google_response(&json)
        } else {
            parse_chat_completion(&json, NAME)
        }
    }
    .await;

    result.map_err(|error| {
        let message = redact_remote_stt_api_key(&error.to_string(), &key);
        record_astra_remote_stt_debug(app_handle, settings, message.clone(), true);
        anyhow!(message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_carry_the_prompt_and_wav() {
        let google = google_payload(b"wav", "PROMPT");
        assert_eq!(google["systemInstruction"]["parts"][0]["text"], "PROMPT");
        let parts = &google["contents"][0]["parts"];
        assert_eq!(parts[0]["text"], USER_INSTRUCTION);
        assert_eq!(parts[1]["inlineData"]["mimeType"], "audio/wav");
        assert_eq!(parts[1]["inlineData"]["data"], wav_base64(b"wav"));

        let router = chat_audio_payload(
            crate::url_security::ROUTER_GEMINI_NEON_MODEL,
            b"wav",
            OPENROUTER_REASONING_EFFORT,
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
    fn google_response_skips_thoughts_and_reports_problems() {
        let ok = json!({ "candidates": [{
            "finishReason": "STOP",
            "content": { "parts": [
                { "text": "thinking", "thought": true },
                { "text": "Hello " },
                { "text": "world." },
            ] },
        }] });
        assert_eq!(parse_google_response(&ok).unwrap(), "Hello world.");

        let blocked = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        assert!(parse_google_response(&blocked)
            .unwrap_err()
            .to_string()
            .contains("SAFETY"));

        let truncated = json!({ "candidates": [{ "finishReason": "MAX_TOKENS" }] });
        assert!(parse_google_response(&truncated)
            .unwrap_err()
            .to_string()
            .contains("MAX_TOKENS"));
    }

    #[test]
    fn openrouter_response_returns_content() {
        let ok = json!({ "choices": [{
            "finish_reason": "stop",
            "message": { "content": " Hello. " },
        }] });
        assert_eq!(parse_chat_completion(&ok, NAME).unwrap(), "Hello.");
    }

    #[test]
    fn audio_longer_than_the_limit_is_rejected() {
        assert!(validate_duration(&vec![0.0; MAX_AUDIO_SECS * SAMPLE_RATE]).is_ok());
        assert!(validate_duration(&vec![0.0; MAX_AUDIO_SECS * SAMPLE_RATE + 1]).is_err());
    }
}
