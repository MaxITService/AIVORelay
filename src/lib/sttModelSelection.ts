import type {
  AppSettings,
  LlmSttModel,
  ModelInfo,
  SttModelSelection as BindingSttModelSelection,
} from "@/bindings";
import { getGeminiLlmModel } from "./remoteApiModels";

export type SttWorkflow = "dictation" | "file" | "live";

export type SttModelSelection = BindingSttModelSelection;

export const STT_MODEL_IDS = {
  sonioxLive: "stt-rt-v6",
  deepgramLive: "nova-3",
  googleGeminiLive: "gemini-3.5-transcribe-live",
  vercelGeminiLive: "google/gemini-3.5-transcribe-live",
  googleGeminiBatch: "gemini-3.5-transcribe",
  vercelGeminiBatch: "google/gemini-3.5-transcribe",
  reson8Rumble2: "rumble-2",
  elevenlabsScribeV3Live: "scribe_v3_live",
  elevenlabsScribeV3: "scribe_v3",
  whisperLargeV3Turbo: "whisper-large-v3-turbo",
  astra: "gpt-6.3-astra",
  openRouterAstra: "openai/gpt-6.3-astra",
  geminiNeon: "gemini-4-neon",
  openRouterGeminiNeon: "google/gemini-4-neon",
  geminiHelium: "gemini-helium",
  openRouterGeminiHelium: "google/gemini-helium",
} as const;

export const isAstraSelection = (selection: SttModelSelection): boolean =>
  selection.provider === "remote_openai_compatible" &&
  ((selection.provider_preset === "codex" &&
    selection.model_id?.trim() === STT_MODEL_IDS.astra) ||
    (selection.provider_preset === "openai" &&
      selection.model_id?.trim() === STT_MODEL_IDS.astra) ||
    (selection.provider_preset === "openrouter" &&
      selection.model_id?.trim() === STT_MODEL_IDS.openRouterAstra));

/** Gemini 4 Neon / Gemini Helium on any of their routes. */
export const isGeminiLlmSelection = (selection: SttModelSelection): boolean =>
  selection.provider === "remote_openai_compatible" &&
  getGeminiLlmModel(selection.provider_preset, selection.model_id?.trim()) !== undefined;

/** The selected audio LLM, which transcribes under its own system prompt. */
export const getLlmSttModel = (selection: SttModelSelection): LlmSttModel | null => {
  if (isAstraSelection(selection)) return "astra";
  if (selection.provider !== "remote_openai_compatible") return null;
  return getGeminiLlmModel(selection.provider_preset, selection.model_id?.trim())?.rowId ?? null;
};

export const isLlmSttSelection = (selection: SttModelSelection): boolean =>
  getLlmSttModel(selection) !== null;

export const isGeminiLiveSelection = (
  selection: SttModelSelection,
): boolean =>
  selection.provider === "remote_openai_compatible" &&
  ((selection.provider_preset === "vercel" &&
    selection.model_id === STT_MODEL_IDS.vercelGeminiLive) ||
    (selection.provider_preset === "google" &&
      selection.model_id === STT_MODEL_IDS.googleGeminiLive));

export const isReson8Selection = (selection: SttModelSelection): boolean =>
  selection.provider === "remote_openai_compatible" &&
  selection.provider_preset === "reson8" &&
  selection.model_id === STT_MODEL_IDS.reson8Rumble2;

export const isElevenLabsLiveSelection = (
  selection: SttModelSelection,
): boolean =>
  selection.provider === "remote_openai_compatible" &&
  selection.provider_preset === "elevenlabs" &&
  selection.model_id === STT_MODEL_IDS.elevenlabsScribeV3Live;

export const isElevenLabsFileSelection = (
  selection: SttModelSelection,
): boolean =>
  selection.provider === "remote_openai_compatible" &&
  selection.provider_preset === "elevenlabs" &&
  selection.model_id === STT_MODEL_IDS.elevenlabsScribeV3;

export const isElevenLabsSelection = (
  selection: SttModelSelection,
): boolean =>
  isElevenLabsLiveSelection(selection) || isElevenLabsFileSelection(selection);

const isGeminiBatchSelection = (selection: SttModelSelection): boolean =>
  selection.provider === "remote_openai_compatible" &&
  ((selection.provider_preset === "vercel" &&
    selection.model_id === STT_MODEL_IDS.vercelGeminiBatch) ||
    (selection.provider_preset === "google" &&
      selection.model_id === STT_MODEL_IDS.googleGeminiBatch));

export type SttCatalogOption = {
  id: string;
  providerId: string;
  providerLabel: string;
  modelLabel: string;
  selection: SttModelSelection;
  localModel?: ModelInfo;
  capabilities: SttModelCapabilities;
};

export type SttModelDropdownOption = {
  value: string;
  label: string;
  sortLabel: string;
  className?: string;
  title?: string;
};

export type SttModelCapabilities = {
  workflows: SttWorkflow[];
  diarization: SttWorkflow[];
  languageHints: SttWorkflow[];
  vocabulary: SttWorkflow[];
  chunking: SttWorkflow[];
  timestamps: SttWorkflow[];
};

const capabilities = (
  workflows: SttWorkflow[],
  overrides: Partial<Omit<SttModelCapabilities, "workflows">> = {},
): SttModelCapabilities => ({
  workflows,
  diarization: [],
  languageHints: [],
  vocabulary: [],
  chunking: [],
  timestamps: [],
  ...overrides,
});

const LOCAL_CAPABILITIES = capabilities(["dictation", "file"], {
  chunking: ["file"],
  timestamps: ["file"],
});
const SONIOX_CAPABILITIES = capabilities(["dictation", "file", "live"], {
  diarization: ["file", "live"],
  languageHints: ["dictation", "file"],
  timestamps: ["file"],
});
const DEEPGRAM_CAPABILITIES = capabilities(["dictation", "file", "live"], {
  diarization: ["file", "live"],
  languageHints: ["dictation", "file"],
  timestamps: ["file"],
});
const GEMINI_CAPABILITIES = capabilities(["dictation", "file"], {
  diarization: ["file"],
  languageHints: ["dictation", "file"],
  vocabulary: ["dictation", "file"],
  timestamps: ["file"],
});
const GEMINI_GATEWAY_CAPABILITIES = capabilities(["dictation", "file"], {
  languageHints: ["dictation", "file"],
  vocabulary: ["dictation", "file"],
  timestamps: ["file"],
});
const GEMINI_LIVE_CAPABILITIES = capabilities(["dictation", "live"], {
  languageHints: ["dictation", "live"],
  vocabulary: ["dictation", "live"],
});
const RESON8_CAPABILITIES = capabilities(["dictation", "file", "live"], {
  languageHints: ["dictation", "file", "live"],
});
const ELEVENLABS_LIVE_CAPABILITIES = capabilities(
  ["dictation", "file", "live"],
  {
    diarization: ["live"],
    languageHints: ["dictation", "file", "live"],
    vocabulary: ["dictation", "file", "live"],
    timestamps: ["file"],
  },
);
const ELEVENLABS_FILE_CAPABILITIES = capabilities(["dictation", "file"], {
  languageHints: ["dictation", "file"],
  vocabulary: ["dictation", "file"],
  timestamps: ["file"],
});
const GENERIC_REMOTE_CAPABILITIES = capabilities(["dictation", "file"], {
  languageHints: ["dictation", "file"],
});
const ASTRA_CAPABILITIES = capabilities(["dictation", "file"]);

const remoteSelection = (
  providerId: string,
  providerLabel: string,
  modelId: string,
  modelLabel: string,
  modelCapabilities: SttModelCapabilities = GENERIC_REMOTE_CAPABILITIES,
): SttCatalogOption => ({
  id: `${providerId}:${modelId}`,
  providerId,
  providerLabel,
  modelLabel,
  selection: {
    provider: "remote_openai_compatible",
    model_id: modelId,
    provider_preset: providerId,
  },
  capabilities: modelCapabilities,
});

export const sttSelectionKey = (selection: SttModelSelection): string =>
  `${selection.provider}|${selection.provider_preset ?? ""}|${selection.model_id ?? ""}`;

export const sttModelDropdownOptions = (
  options: SttCatalogOption[],
  readiness: ReadonlyMap<string, string | null>,
): SttModelDropdownOption[] =>
  options.map((option) => {
    const problem = readiness.get(sttSelectionKey(option.selection));
    return {
      value: sttSelectionKey(option.selection),
      label: `${problem ? "⚠ " : ""}${option.modelLabel}`,
      sortLabel: option.modelLabel,
      className: problem ? "text-red-400" : undefined,
      title: problem || undefined,
    };
  });

export const sttProviderId = (selection: SttModelSelection): string => {
  if (selection.provider === "local") return "local";
  if (selection.provider === "remote_soniox") return "soniox";
  if (selection.provider === "remote_deepgram") return "deepgram";
  return selection.provider_preset || "custom";
};

export const sttModelCapabilities = (
  selection: SttModelSelection,
): SttModelCapabilities => {
  if (selection.provider === "local") return LOCAL_CAPABILITIES;
  if (selection.provider === "remote_soniox") return SONIOX_CAPABILITIES;
  if (selection.provider === "remote_deepgram") return DEEPGRAM_CAPABILITIES;

  if (isLlmSttSelection(selection)) {
    return ASTRA_CAPABILITIES;
  }
  if (isGeminiLiveSelection(selection)) {
    return GEMINI_LIVE_CAPABILITIES;
  }
  if (isReson8Selection(selection)) {
    return RESON8_CAPABILITIES;
  }
  if (isElevenLabsLiveSelection(selection)) {
    return ELEVENLABS_LIVE_CAPABILITIES;
  }
  if (isElevenLabsFileSelection(selection)) {
    return ELEVENLABS_FILE_CAPABILITIES;
  }
  if (isGeminiBatchSelection(selection)) {
    return selection.provider_preset === "google"
      ? GEMINI_CAPABILITIES
      : GEMINI_GATEWAY_CAPABILITIES;
  }
  return GENERIC_REMOTE_CAPABILITIES;
};

export const sttSupports = (
  selection: SttModelSelection,
  capability: Exclude<keyof SttModelCapabilities, "workflows">,
  workflow: SttWorkflow,
): boolean => sttModelCapabilities(selection)[capability].includes(workflow);

export const globalSttSelection = (
  settings: AppSettings | null | undefined,
): SttModelSelection => {
  const provider = settings?.transcription_provider ?? "local";
  if (provider === "remote_soniox") {
    return {
      provider,
      model_id: settings?.soniox_model || STT_MODEL_IDS.sonioxLive,
      provider_preset: "",
    };
  }
  if (provider === "remote_deepgram") {
    return {
      provider,
      model_id: settings?.deepgram_model || STT_MODEL_IDS.deepgramLive,
      provider_preset: "",
    };
  }
  if (provider === "remote_openai_compatible") {
    const preset = settings?.remote_stt?.provider_preset || "groq";
    const defaultModelId =
      preset === "elevenlabs"
        ? STT_MODEL_IDS.elevenlabsScribeV3Live
        : STT_MODEL_IDS.whisperLargeV3Turbo;
    return {
      provider,
      model_id: settings?.remote_stt?.model_id || defaultModelId,
      provider_preset: preset,
    };
  }
  return {
    provider: "local",
    model_id: settings?.selected_model || "",
    provider_preset: "",
  };
};

export const legacyLiveSttSelection = (
  settings: AppSettings | null | undefined,
): SttModelSelection | null => {
  if (!settings) return null;
  const liveProvider =
    settings.live_sound_transcription_provider ?? "remote_soniox";
  if (liveProvider === "remote_deepgram") {
    return {
      provider: "remote_deepgram",
      model_id: settings?.deepgram_model || STT_MODEL_IDS.deepgramLive,
      provider_preset: "",
    };
  }
  if (liveProvider === "remote_openai_compatible") {
    const preset = settings?.remote_stt?.provider_preset || "";
    const modelId = settings?.remote_stt?.model_id || "";
    const selection: SttModelSelection = {
      provider: "remote_openai_compatible",
      model_id: modelId,
      provider_preset: preset,
    };
    return isGeminiLiveSelection(selection) ||
      isReson8Selection(selection) ||
      isElevenLabsLiveSelection(selection)
      ? selection
      : null;
  }
  if (liveProvider === "remote_soniox" || liveProvider === "system") {
    return {
      provider: "remote_soniox",
      model_id: settings?.soniox_model || STT_MODEL_IDS.sonioxLive,
      provider_preset: "",
    };
  }
  return null;
};

export const sttCatalog = (
  workflow: SttWorkflow,
  localModels: ModelInfo[],
): SttCatalogOption[] => {
  const localOptions =
    workflow !== "live"
      ? localModels.map((model) => ({
          id: `local:${model.id}`,
          providerId: "local",
          providerLabel: "Local",
          modelLabel: model.name || model.id,
          selection: {
            provider: "local" as const,
            model_id: model.id,
            provider_preset: "",
          },
          localModel: model,
          capabilities: LOCAL_CAPABILITIES,
        }))
      : [];

  const liveOptions: SttCatalogOption[] = [
      {
        id: `soniox:${STT_MODEL_IDS.sonioxLive}`,
        providerId: "soniox",
        providerLabel: "Soniox",
        modelLabel: "STT RT v6",
        selection: {
          provider: "remote_soniox",
          model_id: STT_MODEL_IDS.sonioxLive,
          provider_preset: "",
        },
        capabilities: SONIOX_CAPABILITIES,
      },
      {
        id: `deepgram:${STT_MODEL_IDS.deepgramLive}`,
        providerId: "deepgram",
        providerLabel: "Deepgram",
        modelLabel: "Nova 3",
        selection: {
          provider: "remote_deepgram",
          model_id: STT_MODEL_IDS.deepgramLive,
          provider_preset: "",
        },
        capabilities: DEEPGRAM_CAPABILITIES,
      },
      remoteSelection(
        "vercel",
        "Vercel",
        STT_MODEL_IDS.vercelGeminiLive,
        "Gemini 3.5 Transcribe Live",
        GEMINI_LIVE_CAPABILITIES,
      ),
      remoteSelection(
        "google",
        "Google",
        STT_MODEL_IDS.googleGeminiLive,
        "Gemini 3.5 Transcribe Live",
        GEMINI_LIVE_CAPABILITIES,
      ),
      remoteSelection(
        "reson8",
        "Reson8",
        STT_MODEL_IDS.reson8Rumble2,
        "Rumble 2 (Final chunks only)",
        RESON8_CAPABILITIES,
      ),
      remoteSelection(
        "elevenlabs",
        "ElevenLabs",
        STT_MODEL_IDS.elevenlabsScribeV3Live,
        "Scribe v3 Live",
        ELEVENLABS_LIVE_CAPABILITIES,
      ),
    ];

  if (workflow === "live") {
    return liveOptions;
  }

  const fileOptions: SttCatalogOption[] = [
    {
      id: "soniox:stt-async-v6",
      providerId: "soniox",
      providerLabel: "Soniox",
      modelLabel: "STT Async v6",
      selection: {
        provider: "remote_soniox",
        model_id: "stt-async-v6",
        provider_preset: "",
      },
      capabilities: SONIOX_CAPABILITIES,
    },
    {
      id: `deepgram:${STT_MODEL_IDS.deepgramLive}`,
      providerId: "deepgram",
      providerLabel: "Deepgram",
      modelLabel: "Nova 3",
      selection: {
        provider: "remote_deepgram",
        model_id: STT_MODEL_IDS.deepgramLive,
        provider_preset: "",
      },
      capabilities: DEEPGRAM_CAPABILITIES,
    },
    remoteSelection(
      "vercel",
      "Vercel",
      STT_MODEL_IDS.vercelGeminiBatch,
      "Gemini 3.5 Transcribe",
      GEMINI_GATEWAY_CAPABILITIES,
    ),
    remoteSelection(
      "google",
      "Google",
      STT_MODEL_IDS.googleGeminiBatch,
      "Gemini 3.5 Transcribe",
      GEMINI_CAPABILITIES,
    ),
    remoteSelection(
      "reson8",
      "Reson8",
      STT_MODEL_IDS.reson8Rumble2,
      "Rumble 2",
      RESON8_CAPABILITIES,
    ),
    remoteSelection(
      "elevenlabs",
      "ElevenLabs",
      STT_MODEL_IDS.elevenlabsScribeV3,
      "Scribe v3",
      ELEVENLABS_FILE_CAPABILITIES,
    ),
    remoteSelection("openai", "OpenAI", "gpt-transcribe", "GPT Transcribe"),
    remoteSelection("codex", "Codex", STT_MODEL_IDS.astra, "GPT-6.3 Astra", ASTRA_CAPABILITIES),
    remoteSelection("openai", "OpenAI", STT_MODEL_IDS.astra, "GPT-6.3 Astra", ASTRA_CAPABILITIES),
    remoteSelection("openrouter", "OpenRouter", STT_MODEL_IDS.openRouterAstra, "GPT-6.3 Astra", ASTRA_CAPABILITIES),
    remoteSelection("antigravity", "Antigravity", STT_MODEL_IDS.geminiNeon, "Gemini 4 Neon", ASTRA_CAPABILITIES),
    remoteSelection("google", "Google", STT_MODEL_IDS.geminiNeon, "Gemini 4 Neon", ASTRA_CAPABILITIES),
    remoteSelection("vertex", "Vertex AI", STT_MODEL_IDS.geminiNeon, "Gemini 4 Neon", ASTRA_CAPABILITIES),
    remoteSelection("vercel", "Vercel", STT_MODEL_IDS.openRouterGeminiNeon, "Gemini 4 Neon", ASTRA_CAPABILITIES),
    remoteSelection("openrouter", "OpenRouter", STT_MODEL_IDS.openRouterGeminiNeon, "Gemini 4 Neon", ASTRA_CAPABILITIES),
    remoteSelection("antigravity", "Antigravity", STT_MODEL_IDS.geminiHelium, "Gemini Helium", ASTRA_CAPABILITIES),
    remoteSelection("google", "Google", STT_MODEL_IDS.geminiHelium, "Gemini Helium", ASTRA_CAPABILITIES),
    remoteSelection("vertex", "Vertex AI", STT_MODEL_IDS.geminiHelium, "Gemini Helium", ASTRA_CAPABILITIES),
    remoteSelection("vercel", "Vercel", STT_MODEL_IDS.openRouterGeminiHelium, "Gemini Helium", ASTRA_CAPABILITIES),
    remoteSelection("openrouter", "OpenRouter", STT_MODEL_IDS.openRouterGeminiHelium, "Gemini Helium", ASTRA_CAPABILITIES),
    remoteSelection(
      "groq",
      "Groq",
      STT_MODEL_IDS.whisperLargeV3Turbo,
      "Whisper Large v3 Turbo",
    ),
  ];

  if (workflow === "file") {
    return [...localOptions, ...fileOptions];
  }

  const remoteOptions = [...liveOptions, ...fileOptions].filter(
    (option, index, options) =>
      options.findIndex(
        (candidate) =>
          sttSelectionKey(candidate.selection) ===
          sttSelectionKey(option.selection),
      ) === index,
  );
  return [...localOptions, ...remoteOptions];
};
