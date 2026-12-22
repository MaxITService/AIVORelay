use reqwest::Url;

use crate::settings::{PostProcessProvider, RemoteSttSettings, APPLE_INTELLIGENCE_PROVIDER_ID};

pub const REMOTE_STT_PRESET_GROQ: &str = "groq";
pub const REMOTE_STT_PRESET_OPENAI: &str = "openai";
pub const REMOTE_STT_PRESET_VERCEL: &str = "vercel";
pub const REMOTE_STT_PRESET_GOOGLE: &str = "google";
/// Gemini Neon/Helium on Vertex AI with a Google Cloud API key.
pub const REMOTE_STT_PRESET_VERTEX: &str = "vertex";
pub const REMOTE_STT_PRESET_RESON8: &str = "reson8";
pub const REMOTE_STT_PRESET_ELEVENLABS: &str = "elevenlabs";
/// Key-less Gemini route through the local Antigravity CLI (`agy`).
pub const REMOTE_STT_PRESET_ANTIGRAVITY: &str = "antigravity";
pub const ASTRA_MODEL: &str = "gpt-6.3-astra";
pub const ROUTER_ASTRA_MODEL: &str = "openai/gpt-6.3-astra";
pub const GEMINI_NEON_MODEL: &str = "gemini-4-neon";
pub const GEMINI_HELIUM_MODEL: &str = "gemini-helium";
pub const ROUTER_GEMINI_NEON_MODEL: &str = "google/gemini-4-neon";
pub const ROUTER_GEMINI_HELIUM_MODEL: &str = "google/gemini-helium";
const CODEX_STT_URL: &str = "codex://app-server";
const ANTIGRAVITY_STT_URL: &str = "antigravity://acp";
pub const REMOTE_STT_PRESET_CUSTOM: &str = "custom";

pub const REMOTE_STT_GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";
pub const REMOTE_STT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const REMOTE_STT_VERCEL_BASE_URL: &str = "https://ai-gateway.vercel.sh/v4/ai";
/// Chat Completions on the same gateway, for Gemini Neon/Helium.
pub const REMOTE_STT_VERCEL_CHAT_BASE_URL: &str = "https://ai-gateway.vercel.sh/v1";
pub const REMOTE_STT_GOOGLE_BASE_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta";
pub const REMOTE_STT_VERTEX_BASE_URL: &str =
    "https://aiplatform.googleapis.com/v1/publishers/google";
pub const REMOTE_STT_RESON8_BASE_URL: &str = "https://api.reson8.dev/v1";
pub const REMOTE_STT_ELEVENLABS_BASE_URL: &str = "https://api.elevenlabs.io/v1";

pub const REMOTE_STT_GROQ_DEFAULT_MODEL: &str = "whisper-large-v3-turbo";
pub const REMOTE_STT_OPENAI_DEFAULT_MODEL: &str = "gpt-realtime-2.1";
pub const REMOTE_STT_VERCEL_DEFAULT_MODEL: &str = "google/gemini-3.5-transcribe";
pub const REMOTE_STT_GOOGLE_DEFAULT_MODEL: &str = "gemini-3.5-transcribe";
pub const REMOTE_STT_RESON8_DEFAULT_MODEL: &str = "rumble-2";
pub const REMOTE_STT_ELEVENLABS_DEFAULT_MODEL: &str = "scribe_v3_live";
pub const REMOTE_STT_ELEVENLABS_FILE_MODEL: &str = "scribe_v3";
pub const REMOTE_STT_CUSTOM_DEFAULT_BASE_URL: &str = REMOTE_STT_OPENAI_BASE_URL;
pub const REMOTE_STT_CUSTOM_DEFAULT_MODEL: &str = REMOTE_STT_OPENAI_DEFAULT_MODEL;

pub const LLM_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const LLM_ZAI_BASE_URL: &str = "https://api.z.ai/api/paas/v4";
pub const LLM_OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const LLM_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1";
pub const LLM_GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";
pub const LLM_CEREBRAS_BASE_URL: &str = "https://api.cerebras.ai/v1";

fn parse_network_url(input: &str, context: &str) -> Result<Url, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(format!("{} is empty.", context));
    }

    Url::parse(trimmed).map_err(|err| format!("{} is invalid: {}", context, err))
}

fn normalize_url(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_string()
}

pub fn is_loopback_host(url: &Url) -> bool {
    if let Some(host) = url.host_str() {
        let clean_host = host.trim_start_matches('[').trim_end_matches(']');
        if clean_host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        if let Ok(ip) = clean_host.parse::<std::net::IpAddr>() {
            return match ip {
                std::net::IpAddr::V4(v4) => v4.is_loopback(),
                std::net::IpAddr::V6(v6) => v6.is_loopback(),
            };
        }
    }
    false
}

fn validate_network_base_url(
    input: &str,
    allow_insecure_http: bool,
    context: &str,
) -> Result<String, String> {
    let url = parse_network_url(input, context)?;

    match url.scheme() {
        "https" => Ok(normalize_url(&url)),
        "http" if allow_insecure_http || is_loopback_host(&url) => Ok(normalize_url(&url)),
        "http" => Err(format!(
            "{} must use HTTPS. Plain HTTP is allowed only for a Custom endpoint after enabling the advanced insecure HTTP override.",
            context
        )),
        scheme => Err(format!(
            "{} must use http:// or https://, but got '{}://'.",
            context, scheme
        )),
    }
}

pub fn validate_remote_stt_endpoint_url(
    input: &str,
    allow_insecure_http: bool,
) -> Result<String, String> {
    validate_network_base_url(input, allow_insecure_http, "Remote STT base URL")
}

pub fn validate_openai_compatible_tts_base_url(
    raw: &str,
    allow_insecure_http: bool,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(REMOTE_STT_OPENAI_BASE_URL.to_string());
    }
    let with_scheme = if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        let host_and_port = trimmed.split('/').next().unwrap_or("");
        let host = if host_and_port.starts_with('[') {
            host_and_port
                .split(']')
                .next()
                .unwrap_or("")
                .trim_start_matches('[')
        } else {
            host_and_port.split(':').next().unwrap_or("")
        };
        let is_loopback = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<std::net::IpAddr>()
                .map(|ip| match ip {
                    std::net::IpAddr::V4(v4) => v4.is_loopback(),
                    std::net::IpAddr::V6(v6) => v6.is_loopback(),
                })
                .unwrap_or(false);
        format!("{}{trimmed}", if is_loopback { "http://" } else { "https://" })
    } else {
        trimmed.to_string()
    };

    validate_network_base_url(&with_scheme, allow_insecure_http, "OpenAI-compatible TTS base URL")
}


pub fn remote_stt_base_url_for_preset(preset: &str) -> Option<&'static str> {
    match preset {
        REMOTE_STT_PRESET_GROQ => Some(REMOTE_STT_GROQ_BASE_URL),
        REMOTE_STT_PRESET_OPENAI => Some(REMOTE_STT_OPENAI_BASE_URL),
        REMOTE_STT_PRESET_VERCEL => Some(REMOTE_STT_VERCEL_BASE_URL),
        REMOTE_STT_PRESET_GOOGLE => Some(REMOTE_STT_GOOGLE_BASE_URL),
        REMOTE_STT_PRESET_VERTEX => Some(REMOTE_STT_VERTEX_BASE_URL),
        REMOTE_STT_PRESET_RESON8 => Some(REMOTE_STT_RESON8_BASE_URL),
        REMOTE_STT_PRESET_ELEVENLABS => Some(REMOTE_STT_ELEVENLABS_BASE_URL),
        "codex" => Some(CODEX_STT_URL),
        REMOTE_STT_PRESET_ANTIGRAVITY => Some(ANTIGRAVITY_STT_URL),
        "openrouter" => Some(LLM_OPENROUTER_BASE_URL),
        REMOTE_STT_PRESET_CUSTOM => None,
        _ => None,
    }
}

pub fn remote_stt_default_model_for_preset(preset: &str) -> Option<&'static str> {
    match preset {
        "codex" => Some(ASTRA_MODEL),
        REMOTE_STT_PRESET_ANTIGRAVITY | REMOTE_STT_PRESET_VERTEX => Some(GEMINI_NEON_MODEL),
        "openrouter" => Some(ROUTER_ASTRA_MODEL),
        REMOTE_STT_PRESET_GROQ => Some(REMOTE_STT_GROQ_DEFAULT_MODEL),
        REMOTE_STT_PRESET_OPENAI => Some(REMOTE_STT_OPENAI_DEFAULT_MODEL),
        REMOTE_STT_PRESET_VERCEL => Some(REMOTE_STT_VERCEL_DEFAULT_MODEL),
        REMOTE_STT_PRESET_GOOGLE => Some(REMOTE_STT_GOOGLE_DEFAULT_MODEL),
        REMOTE_STT_PRESET_RESON8 => Some(REMOTE_STT_RESON8_DEFAULT_MODEL),
        REMOTE_STT_PRESET_ELEVENLABS => Some(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL),
        _ => None,
    }
}

pub fn infer_remote_stt_preset(base_url: &str) -> &'static str {
    let trimmed = base_url.trim().trim_end_matches('/');
    match trimmed {
        CODEX_STT_URL => "codex",
        ANTIGRAVITY_STT_URL => REMOTE_STT_PRESET_ANTIGRAVITY,
        LLM_OPENROUTER_BASE_URL => "openrouter",
        REMOTE_STT_GROQ_BASE_URL => REMOTE_STT_PRESET_GROQ,
        REMOTE_STT_OPENAI_BASE_URL => REMOTE_STT_PRESET_OPENAI,
        REMOTE_STT_VERCEL_BASE_URL => REMOTE_STT_PRESET_VERCEL,
        REMOTE_STT_GOOGLE_BASE_URL => REMOTE_STT_PRESET_GOOGLE,
        REMOTE_STT_VERTEX_BASE_URL => REMOTE_STT_PRESET_VERTEX,
        REMOTE_STT_RESON8_BASE_URL => REMOTE_STT_PRESET_RESON8,
        REMOTE_STT_ELEVENLABS_BASE_URL => REMOTE_STT_PRESET_ELEVENLABS,
        _ => REMOTE_STT_PRESET_CUSTOM,
    }
}

pub fn is_plain_http_url(input: &str) -> bool {
    parse_network_url(input, "URL")
        .map(|url| url.scheme() == "http")
        .unwrap_or(false)
}

/// True for the Gemini audio LLM routes (Neon and Helium), which transcribe
/// completed recordings from a prompt. Only exact preset/model pairs count.
pub fn is_gemini_llm_stt(preset: &str, model_id: &str) -> bool {
    matches!(
        (preset, model_id.trim()),
        (
            REMOTE_STT_PRESET_GOOGLE
                | REMOTE_STT_PRESET_VERTEX
                | REMOTE_STT_PRESET_ANTIGRAVITY,
            GEMINI_NEON_MODEL | GEMINI_HELIUM_MODEL
        ) | (
            "openrouter" | REMOTE_STT_PRESET_VERCEL,
            ROUTER_GEMINI_NEON_MODEL | ROUTER_GEMINI_HELIUM_MODEL
        )
    )
}

pub fn validate_remote_stt_base_url(
    settings: &RemoteSttSettings,
    override_base_url: Option<&str>,
) -> Result<String, String> {
    match settings.provider_preset.as_str() {
        "codex" => Ok(CODEX_STT_URL.to_string()),
        REMOTE_STT_PRESET_ANTIGRAVITY => Ok(ANTIGRAVITY_STT_URL.to_string()),
        "openrouter" => Ok(LLM_OPENROUTER_BASE_URL.to_string()),
        REMOTE_STT_PRESET_GROQ => Ok(REMOTE_STT_GROQ_BASE_URL.to_string()),
        REMOTE_STT_PRESET_OPENAI => Ok(REMOTE_STT_OPENAI_BASE_URL.to_string()),
        REMOTE_STT_PRESET_VERCEL => Ok(REMOTE_STT_VERCEL_BASE_URL.to_string()),
        REMOTE_STT_PRESET_GOOGLE => Ok(REMOTE_STT_GOOGLE_BASE_URL.to_string()),
        REMOTE_STT_PRESET_VERTEX => Ok(REMOTE_STT_VERTEX_BASE_URL.to_string()),
        REMOTE_STT_PRESET_RESON8 => Ok(REMOTE_STT_RESON8_BASE_URL.to_string()),
        REMOTE_STT_PRESET_ELEVENLABS => Ok(REMOTE_STT_ELEVENLABS_BASE_URL.to_string()),
        REMOTE_STT_PRESET_CUSTOM => validate_network_base_url(
            override_base_url.unwrap_or(&settings.base_url),
            settings.allow_insecure_http,
            "Remote STT base URL",
        ),
        _ => {
            let inferred = infer_remote_stt_preset(&settings.base_url);
            if let Some(base_url) = remote_stt_base_url_for_preset(inferred) {
                return Ok(base_url.to_string());
            }
            validate_network_base_url(
                override_base_url.unwrap_or(&settings.base_url),
                settings.allow_insecure_http,
                "Remote STT base URL",
            )
        }
    }
}

pub fn canonical_llm_provider_base_url(provider: &PostProcessProvider) -> Result<String, String> {
    crate::managers::subscription_cli::catalog::require_api(&provider.id)?;
    match provider.id.as_str() {
        "openai" => Ok(LLM_OPENAI_BASE_URL.to_string()),
        "zai" => Ok(LLM_ZAI_BASE_URL.to_string()),
        "openrouter" => Ok(LLM_OPENROUTER_BASE_URL.to_string()),
        "anthropic" => Ok(LLM_ANTHROPIC_BASE_URL.to_string()),
        "groq" => Ok(LLM_GROQ_BASE_URL.to_string()),
        "cerebras" => Ok(LLM_CEREBRAS_BASE_URL.to_string()),
        "custom" => validate_network_base_url(
            &provider.base_url,
            provider.allow_insecure_http,
            "Custom LLM base URL",
        ),
        APPLE_INTELLIGENCE_PROVIDER_ID => Ok(provider.base_url.clone()),
        _ => validate_network_base_url(&provider.base_url, false, "LLM provider base URL"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote_settings(
        provider_preset: &str,
        base_url: &str,
        allow_insecure_http: bool,
    ) -> RemoteSttSettings {
        RemoteSttSettings {
            base_url: base_url.to_string(),
            provider_preset: provider_preset.to_string(),
            allow_insecure_http,
            model_id: "test-model".to_string(),
            debug_capture: false,
            debug_mode: crate::settings::RemoteSttDebugMode::Normal,
            unsafe_log_secrets: false,
        }
    }

    fn provider(id: &str, base_url: &str, allow_insecure_http: bool) -> PostProcessProvider {
        PostProcessProvider {
            id: id.to_string(),
            label: id.to_string(),
            base_url: base_url.to_string(),
            allow_base_url_edit: true,
            allow_insecure_http,
            models_endpoint: None,
        }
    }

    #[test]
    fn loopback_lookalike_hosts_cannot_bypass_https_requirements() {
        for host in ["localhost.example.test", "127.0.0.1.example.test"] {
            let url = format!("http://{host}:8000/v1");
            assert!(!is_loopback_host(&Url::parse(&url).unwrap()));
            let settings = remote_settings(REMOTE_STT_PRESET_CUSTOM, &url, false);
            assert!(validate_remote_stt_base_url(&settings, None)
                .unwrap_err().contains("must use HTTPS"));
            assert!(canonical_llm_provider_base_url(&provider("custom", &url, false))
                .unwrap_err().contains("must use HTTPS"));
        }
    }

    #[test]
    fn compatible_tts_accepts_ipv6_loopback_with_or_without_an_explicit_scheme() {
        for input in ["[::1]:8000/v1/", "http://[::1]:8000/v1/"] {
            assert_eq!(
                validate_openai_compatible_tts_base_url(input, false).unwrap(),
                "http://[::1]:8000/v1"
            );
        }
    }

    #[test]
    fn every_builtin_stt_preset_ignores_custom_http_endpoint_overrides() {
        for (preset, canonical) in [
            (REMOTE_STT_PRESET_GROQ, REMOTE_STT_GROQ_BASE_URL),
            (REMOTE_STT_PRESET_OPENAI, REMOTE_STT_OPENAI_BASE_URL),
            (REMOTE_STT_PRESET_VERCEL, REMOTE_STT_VERCEL_BASE_URL),
            (REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_GOOGLE_BASE_URL),
            (REMOTE_STT_PRESET_VERTEX, REMOTE_STT_VERTEX_BASE_URL),
            (REMOTE_STT_PRESET_RESON8, REMOTE_STT_RESON8_BASE_URL),
            (REMOTE_STT_PRESET_ELEVENLABS, REMOTE_STT_ELEVENLABS_BASE_URL),
        ] {
            let settings = remote_settings(preset, "http://saved.example.test/v1", true);
            assert_eq!(
                validate_remote_stt_base_url(&settings, Some("http://override.example.test/v1"))
                    .unwrap(),
                canonical
            );
        }
    }

    #[test]
    fn antigravity_stt_is_a_key_less_gemini_route_with_a_pseudo_url() {
        let preset = REMOTE_STT_PRESET_ANTIGRAVITY;
        assert_eq!(remote_stt_base_url_for_preset(preset), Some(ANTIGRAVITY_STT_URL));
        assert_eq!(remote_stt_default_model_for_preset(preset), Some(GEMINI_NEON_MODEL));
        assert_eq!(infer_remote_stt_preset(ANTIGRAVITY_STT_URL), preset);
        let settings = remote_settings(preset, "http://saved.example.test/v1", true);
        assert_eq!(
            validate_remote_stt_base_url(&settings, Some("http://override.example.test/v1"))
                .unwrap(),
            ANTIGRAVITY_STT_URL
        );
        for model in [GEMINI_NEON_MODEL, GEMINI_HELIUM_MODEL] {
            assert!(is_gemini_llm_stt(preset, model));
        }
        assert!(!is_gemini_llm_stt(preset, ROUTER_GEMINI_NEON_MODEL));
        assert!(!is_gemini_llm_stt(preset, ASTRA_MODEL));
    }

    #[test]
    fn vertex_stt_takes_only_the_two_gemini_audio_llm_models() {
        let preset = REMOTE_STT_PRESET_VERTEX;
        assert_eq!(remote_stt_base_url_for_preset(preset), Some(REMOTE_STT_VERTEX_BASE_URL));
        assert_eq!(remote_stt_default_model_for_preset(preset), Some(GEMINI_NEON_MODEL));
        assert_eq!(infer_remote_stt_preset(REMOTE_STT_VERTEX_BASE_URL), preset);
        for model in [GEMINI_NEON_MODEL, GEMINI_HELIUM_MODEL] {
            assert!(is_gemini_llm_stt(preset, model));
        }
        for model in [ROUTER_GEMINI_NEON_MODEL, "gemini-3.5-transcribe", ASTRA_MODEL] {
            assert!(!is_gemini_llm_stt(preset, model));
        }
    }

    #[test]
    fn vercel_takes_the_gemini_audio_llms_only_by_their_gateway_ids() {
        let preset = REMOTE_STT_PRESET_VERCEL;
        for model in [ROUTER_GEMINI_NEON_MODEL, ROUTER_GEMINI_HELIUM_MODEL] {
            assert!(is_gemini_llm_stt(preset, model));
        }
        for model in [GEMINI_NEON_MODEL, REMOTE_STT_VERCEL_DEFAULT_MODEL] {
            assert!(!is_gemini_llm_stt(preset, model));
        }
        // Transcribe keeps its endpoint.
        assert_eq!(remote_stt_base_url_for_preset(preset), Some(REMOTE_STT_VERCEL_BASE_URL));
    }

    #[test]
    fn blank_compatible_tts_endpoint_uses_the_https_default() {
        for allow_insecure_http in [false, true] {
            assert_eq!(
                validate_openai_compatible_tts_base_url(" \n\t ", allow_insecure_http).unwrap(),
                REMOTE_STT_OPENAI_BASE_URL
            );
        }
    }

    #[test]
    fn remote_stt_base_url_for_preset_returns_expected_urls() {
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_GROQ),
            Some(REMOTE_STT_GROQ_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_OPENAI),
            Some(REMOTE_STT_OPENAI_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_VERCEL),
            Some(REMOTE_STT_VERCEL_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_GOOGLE),
            Some(REMOTE_STT_GOOGLE_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_RESON8),
            Some(REMOTE_STT_RESON8_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_ELEVENLABS),
            Some(REMOTE_STT_ELEVENLABS_BASE_URL)
        );
        assert_eq!(
            remote_stt_base_url_for_preset(REMOTE_STT_PRESET_CUSTOM),
            None
        );
        assert_eq!(remote_stt_base_url_for_preset("unknown"), None);
    }

    #[test]
    fn remote_stt_default_model_for_preset_returns_expected_models() {
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_GROQ),
            Some(REMOTE_STT_GROQ_DEFAULT_MODEL)
        );
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_OPENAI),
            Some(REMOTE_STT_OPENAI_DEFAULT_MODEL)
        );
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_VERCEL),
            Some(REMOTE_STT_VERCEL_DEFAULT_MODEL)
        );
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_GOOGLE),
            Some(REMOTE_STT_GOOGLE_DEFAULT_MODEL)
        );
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_RESON8),
            Some(REMOTE_STT_RESON8_DEFAULT_MODEL)
        );
        assert_eq!(
            remote_stt_default_model_for_preset(REMOTE_STT_PRESET_ELEVENLABS),
            Some(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL)
        );
        assert_eq!(REMOTE_STT_ELEVENLABS_DEFAULT_MODEL, "scribe_v3_live");
        assert_eq!(REMOTE_STT_ELEVENLABS_FILE_MODEL, "scribe_v3");
        assert_eq!(remote_stt_default_model_for_preset("custom"), None);
    }

    #[test]
    fn infer_remote_stt_preset_trims_whitespace_and_trailing_slash() {
        assert_eq!(
            infer_remote_stt_preset("  https://api.groq.com/openai/v1/  "),
            REMOTE_STT_PRESET_GROQ
        );
        assert_eq!(
            infer_remote_stt_preset("https://api.openai.com/v1/"),
            REMOTE_STT_PRESET_OPENAI
        );
        assert_eq!(
            infer_remote_stt_preset("https://ai-gateway.vercel.sh/v4/ai/"),
            REMOTE_STT_PRESET_VERCEL
        );
        assert_eq!(
            infer_remote_stt_preset("https://generativelanguage.googleapis.com/v1beta/"),
            REMOTE_STT_PRESET_GOOGLE
        );
        assert_eq!(
            infer_remote_stt_preset("https://api.reson8.dev/v1/"),
            REMOTE_STT_PRESET_RESON8
        );
        assert_eq!(
            infer_remote_stt_preset("https://api.elevenlabs.io/v1/"),
            REMOTE_STT_PRESET_ELEVENLABS
        );
    }

    #[test]
    fn validate_remote_stt_endpoint_url_enforces_https_for_non_loopback() {
        assert_eq!(
            validate_remote_stt_endpoint_url("https://api.elevenlabs.io/v1/", false).unwrap(),
            REMOTE_STT_ELEVENLABS_BASE_URL
        );
        assert!(validate_remote_stt_endpoint_url("http://api.elevenlabs.io/v1", false).is_err());
    }

    #[test]
    fn infer_remote_stt_preset_returns_custom_for_unknown_urls() {
        assert_eq!(
            infer_remote_stt_preset("https://transcribe.example.com/v1"),
            REMOTE_STT_PRESET_CUSTOM
        );
    }

    #[test]
    fn is_plain_http_url_detects_plain_http_only() {
        assert!(is_plain_http_url(" http://localhost:8080/v1 "));
        assert!(!is_plain_http_url("https://localhost:8080/v1"));
        assert!(!is_plain_http_url("not-a-url"));
    }

    #[test]
    fn validate_remote_stt_base_url_returns_canonical_url_for_known_preset() {
        let settings =
            remote_settings(REMOTE_STT_PRESET_GROQ, "https://ignored.example.com", false);

        assert_eq!(
            validate_remote_stt_base_url(&settings, Some("https://override.example.com")).unwrap(),
            REMOTE_STT_GROQ_BASE_URL
        );
    }

    #[test]
    fn validate_remote_stt_base_url_normalizes_custom_https_urls() {
        let settings = remote_settings(
            REMOTE_STT_PRESET_CUSTOM,
            "  https://custom.example.com/v1/ ",
            false,
        );

        assert_eq!(
            validate_remote_stt_base_url(&settings, None).unwrap(),
            "https://custom.example.com/v1"
        );
    }

    #[test]
    fn validate_remote_stt_base_url_rejects_plain_http_without_override_flag() {
        let settings = remote_settings(REMOTE_STT_PRESET_CUSTOM, "http://192.168.1.50:8000/v1", false);

        let error = validate_remote_stt_base_url(&settings, None).unwrap_err();
        assert!(error.contains("must use HTTPS"));
        assert!(error.contains("advanced insecure HTTP override"));
    }

    #[test]
    fn validate_openai_compatible_tts_base_url_behavior() {
        assert_eq!(
            validate_openai_compatible_tts_base_url("localhost:8000/v1", false).unwrap(),
            "http://localhost:8000/v1"
        );
        assert_eq!(
            validate_openai_compatible_tts_base_url("api.example.com/v1", false).unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            validate_openai_compatible_tts_base_url("http://127.0.0.1:8000/v1", false).unwrap(),
            "http://127.0.0.1:8000/v1"
        );
        let err = validate_openai_compatible_tts_base_url("http://192.168.1.50:8000/v1", false)
            .unwrap_err();
        assert!(err.contains("must use HTTPS"));

        assert_eq!(
            validate_openai_compatible_tts_base_url("http://192.168.1.50:8000/v1", true).unwrap(),
            "http://192.168.1.50:8000/v1"
        );
    }


    #[test]
    fn validate_remote_stt_base_url_accepts_plain_http_when_override_flag_enabled() {
        let settings =
            remote_settings(REMOTE_STT_PRESET_CUSTOM, "https://unused.example.com", true);

        assert_eq!(
            validate_remote_stt_base_url(&settings, Some("http://localhost:8000/v1/")).unwrap(),
            "http://localhost:8000/v1"
        );
    }

    #[test]
    fn validate_remote_stt_base_url_infers_known_base_url_for_unknown_preset() {
        let settings = remote_settings("legacy", "https://api.openai.com/v1/", false);

        assert_eq!(
            validate_remote_stt_base_url(&settings, None).unwrap(),
            REMOTE_STT_OPENAI_BASE_URL
        );
    }

    #[test]
    fn validate_remote_stt_base_url_rejects_non_http_schemes() {
        let settings = remote_settings(
            REMOTE_STT_PRESET_CUSTOM,
            "ftp://files.example.com/api",
            false,
        );

        let error = validate_remote_stt_base_url(&settings, None).unwrap_err();
        assert!(error.contains("http:// or https://"));
        assert!(error.contains("ftp://"));
    }

    #[test]
    fn canonical_llm_provider_base_url_returns_known_provider_defaults() {
        assert_eq!(
            canonical_llm_provider_base_url(&provider(
                "openai",
                "https://ignored.example.com",
                false
            ))
            .unwrap(),
            LLM_OPENAI_BASE_URL
        );
        assert_eq!(
            canonical_llm_provider_base_url(&provider(
                "groq",
                "https://ignored.example.com",
                false
            ))
            .unwrap(),
            LLM_GROQ_BASE_URL
        );
        assert_eq!(
            canonical_llm_provider_base_url(&provider(
                "cerebras",
                "https://ignored.example.com",
                false
            ))
            .unwrap(),
            LLM_CEREBRAS_BASE_URL
        );
    }

    #[test]
    fn canonical_llm_provider_base_url_normalizes_custom_provider_urls() {
        let actual = canonical_llm_provider_base_url(&provider(
            "custom",
            " https://llm.example.com/v1/ ",
            false,
        ))
        .unwrap();

        assert_eq!(actual, "https://llm.example.com/v1");
    }

    #[test]
    fn canonical_llm_provider_base_url_rejects_custom_http_without_opt_in() {
        let error =
            canonical_llm_provider_base_url(&provider("custom", "http://llm.local/v1", false))
                .unwrap_err();

        assert!(error.contains("Custom LLM base URL"));
        assert!(error.contains("must use HTTPS"));
    }

    #[test]
    fn canonical_llm_provider_base_url_preserves_apple_intelligence_base_url() {
        let actual = canonical_llm_provider_base_url(&provider(
            APPLE_INTELLIGENCE_PROVIDER_ID,
            "apple-intelligence://on-device",
            false,
        ))
        .unwrap();

        assert_eq!(actual, "apple-intelligence://on-device");
    }

    #[test]
    fn canonical_llm_provider_base_url_validates_unknown_provider_as_https() {
        let error = canonical_llm_provider_base_url(&provider(
            "custom-like",
            "http://unsafe.example.com/v1",
            true,
        ))
        .unwrap_err();

        assert!(error.contains("LLM provider base URL"));
        assert!(error.contains("must use HTTPS"));
    }
}
