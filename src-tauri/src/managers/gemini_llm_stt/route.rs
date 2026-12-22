//! The API routes of Gemini Neon/Helium. `GeminiLlmFallbackRoute` names them;
//! direct transcription and the backup chain read everything else from here.

use crate::settings::GeminiLlmFallbackRoute;
use crate::url_security::{
    GEMINI_HELIUM_MODEL, GEMINI_NEON_MODEL, LLM_OPENROUTER_BASE_URL, REMOTE_STT_GOOGLE_BASE_URL,
    REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_PRESET_VERCEL, REMOTE_STT_PRESET_VERTEX,
    REMOTE_STT_VERCEL_CHAT_BASE_URL, REMOTE_STT_VERTEX_BASE_URL, ROUTER_GEMINI_HELIUM_MODEL,
    ROUTER_GEMINI_NEON_MODEL,
};

/// Request and response shape of a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wire {
    /// `generateContent`, with the key in `x-goog-api-key`.
    GenerateContent,
    /// OpenRouter Chat Completions, with a bearer key.
    ChatCompletions,
    /// Vercel AI Gateway Chat Completions, which takes the audio as a file part.
    VercelChat,
}

impl GeminiLlmFallbackRoute {
    /// In the order of the default backup chain.
    pub(super) const ALL: [Self; 4] =
        [Self::Google, Self::Vertex, Self::Vercel, Self::OpenRouter];

    pub(super) fn from_preset(preset: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|route| route.preset() == preset)
    }

    /// Remote STT preset, which also owns the saved API key.
    pub(super) fn preset(self) -> &'static str {
        match self {
            Self::Google => REMOTE_STT_PRESET_GOOGLE,
            Self::Vertex => REMOTE_STT_PRESET_VERTEX,
            Self::Vercel => REMOTE_STT_PRESET_VERCEL,
            Self::OpenRouter => "openrouter",
        }
    }

    pub(super) fn base_url(self) -> &'static str {
        match self {
            Self::Google => REMOTE_STT_GOOGLE_BASE_URL,
            Self::Vertex => REMOTE_STT_VERTEX_BASE_URL,
            Self::Vercel => REMOTE_STT_VERCEL_CHAT_BASE_URL,
            Self::OpenRouter => LLM_OPENROUTER_BASE_URL,
        }
    }

    /// Provider name in errors and history.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Vertex => "Vertex AI",
            Self::Vercel => "Vercel AI Gateway",
            Self::OpenRouter => "OpenRouter",
        }
    }

    pub(super) fn stage_label(self) -> &'static str {
        match self {
            Self::Google => "Google API",
            Self::Vertex => "Vertex AI API",
            Self::Vercel => "Vercel AI Gateway API",
            Self::OpenRouter => "OpenRouter API",
        }
    }

    pub(super) fn history_id(self) -> &'static str {
        match self {
            Self::Google => "api_gemini_google",
            Self::Vertex => "api_gemini_vertex",
            Self::Vercel => "api_gemini_vercel",
            Self::OpenRouter => "api_gemini_openrouter",
        }
    }

    /// Part of the cooldown id.
    pub(super) fn step_name(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Vertex => "vertex",
            Self::Vercel => "vercel",
            Self::OpenRouter => "openrouter",
        }
    }

    /// The serialized tag, which the fallback status reports.
    pub(super) fn status_kind(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Vertex => "vertex",
            Self::Vercel => "vercel",
            Self::OpenRouter => "open_router",
        }
    }

    /// The route's id of a Gemini model given by its Google id.
    pub(super) fn model_id(self, model: &str) -> Option<&str> {
        match (self.wire(), model) {
            (Wire::GenerateContent, _) => Some(model),
            // Both gateways name the models `google/...`.
            (_, GEMINI_NEON_MODEL) => Some(ROUTER_GEMINI_NEON_MODEL),
            (_, GEMINI_HELIUM_MODEL) => Some(ROUTER_GEMINI_HELIUM_MODEL),
            _ => None,
        }
    }

    pub(super) fn wire(self) -> Wire {
        match self {
            Self::Google | Self::Vertex => Wire::GenerateContent,
            Self::Vercel => Wire::VercelChat,
            Self::OpenRouter => Wire::ChatCompletions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::url_security::{is_gemini_llm_stt, remote_stt_base_url_for_preset};

    #[test]
    fn each_route_agrees_with_its_preset_and_serialized_tag() {
        for route in GeminiLlmFallbackRoute::ALL {
            assert_eq!(GeminiLlmFallbackRoute::from_preset(route.preset()), Some(route));
            // Vercel's preset endpoint serves Transcribe; this route has its own.
            let base_url = match route {
                GeminiLlmFallbackRoute::Vercel => Some(REMOTE_STT_VERCEL_CHAT_BASE_URL),
                _ => remote_stt_base_url_for_preset(route.preset()),
            };
            assert_eq!(base_url, Some(route.base_url()));
            assert_eq!(serde_json::to_value(route).unwrap()["type"], route.status_kind());
            for model in [GEMINI_NEON_MODEL, GEMINI_HELIUM_MODEL] {
                assert!(is_gemini_llm_stt(route.preset(), route.model_id(model).unwrap()));
            }
        }
        assert_eq!(GeminiLlmFallbackRoute::from_preset("antigravity"), None);
    }
}
