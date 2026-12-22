import { GEMINI_LLM_ROUTE_NAMES, getGeminiLlmModel } from "../remoteApiModels";

interface RemoteSttDisplaySettings {
  provider_preset?: string | null;
  base_url?: string | null;
  model_id?: string | null;
}

const getHostname = (baseUrl?: string | null) => {
  const value = baseUrl?.trim();
  if (!value) {
    return "";
  }

  try {
    return new URL(value).hostname;
  } catch {
    return value.replace(/^https?:\/\//i, "").replace(/\/.*$/, "");
  }
};

export const getRemoteApiDisplayLabel = (
  remoteStt?: RemoteSttDisplaySettings | null,
) => {
  const preset = remoteStt?.provider_preset?.trim();
  const modelId = remoteStt?.model_id?.trim();

  if (preset === "groq") {
    return "Groq";
  }

  if (preset === "codex") {
    return "Codex: GPT-6.3 Astra";
  }

  const geminiLlm = getGeminiLlmModel(preset, modelId);
  if (geminiLlm) {
    return `${GEMINI_LLM_ROUTE_NAMES[geminiLlm.route]}: ${geminiLlm.name}`;
  }

  if (preset === "openrouter") {
    if (modelId && modelId !== "openai/gpt-6.3-astra") {
      return `OpenRouter: ${modelId}`;
    }
    return "OpenRouter: GPT-6.3 Astra";
  }

  if (preset === "openai") {
    if (modelId === "gpt-6.3-astra") {
      return "OpenAI: GPT-6.3 Astra";
    }
    if (modelId === "gpt-transcribe") {
      return "OpenAI gpt-transcribe";
    }
    if (modelId === "gpt-live-transcribe") {
      return "OpenAI gpt-live-transcribe";
    }
    if (modelId === "gpt-realtime-whisper") {
      return "OpenAI gpt-realtime-whisper · Legacy";
    }
    if (modelId === "gpt-realtime-translate") {
      return "OpenAI gpt-realtime-translate";
    }
    if (modelId === "gpt-realtime-2.1") {
      return "OpenAI gpt-realtime-2.1 STT Hack - Not actually realtime";
    }
    if (modelId === "gpt-realtime-2") {
      return "OpenAI gpt-realtime-2 STT Hack - Not actually realtime";
    }
    return modelId ? `OpenAI ${modelId}` : "OpenAI Realtime";
  }

  if (preset === "vercel") {
    if (
      modelId === "google/gemini-3.5-transcribe-live" ||
      modelId === "gemini-3.5-transcribe-live"
    ) {
      return "Vercel: Gemini 3.5 Transcribe Live";
    }
    return "Vercel: Gemini 3.5 Transcribe";
  }

  if (preset === "google") {
    if (
      modelId === "gemini-3.5-transcribe-live" ||
      modelId === "google/gemini-3.5-transcribe-live"
    ) {
      return "Google: Gemini 3.5 Transcribe Live";
    }
    return "Google: Gemini 3.5 Transcribe";
  }

  if (preset === "reson8") {
    return "Reson8: rumble-2";
  }

  if (preset === "elevenlabs") {
    const normalizedModelId = modelId?.toLowerCase();
    if (normalizedModelId === "scribe_v3") {
      return "ElevenLabs: Scribe v3";
    }
    if (!normalizedModelId || normalizedModelId === "scribe_v3_live") {
      return "ElevenLabs: Scribe v3 Live";
    }
    return `ElevenLabs: ${modelId}`;
  }

  if (preset === "custom") {
    return getHostname(remoteStt?.base_url) || "Custom API";
  }

  return "Remote API";
};
