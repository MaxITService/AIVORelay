import type { TFunction } from "i18next";
import type { RemoteSttSettings, SttModelSelection } from "@/bindings";
import type { RemoteSttPreset } from "@/lib/constants/remoteSttProviders";

export type RemoteApiRowId =
  | "groq"
  | "gemini_transcribe"
  | "gemini_live"
  | "reson8"
  | "elevenlabs"
  | "openai_transcribe"
  | "astra"
  | "gemini_neon"
  | "gemini_helium"
  | "openai_live_transcribe"
  | "openai_realtime_whisper"
  | "openai_realtime2"
  | "openai_realtime2_1"
  | "openai_translate"
  | "openai_other"
  | "custom";

export type RemoteApiRow = {
  id: RemoteApiRowId;
  title: string;
  description: string;
  /** One line for the compact model menu; the card shows the full description. */
  shortDescription?: string;
  notRecommended?: boolean;
  preset: RemoteSttPreset;
  modelId?: string;
  iconClassName: string;
};

export const getRemoteApiRows = (t: TFunction): RemoteApiRow[] => [
  {
    id: "groq",
    title: t("modelSelector.remoteApiRows.groq.title"),
    description: t("modelSelector.remoteApiRows.groq.description"),
    preset: "groq",
    modelId: "whisper-large-v3-turbo",
    iconClassName: "text-sky-400",
  },
  {
    id: "gemini_transcribe",
    title: t("modelSelector.remoteApiRows.geminiTranscribe.title"),
    description: t("modelSelector.remoteApiRows.geminiTranscribe.description"),
    preset: "vercel",
    modelId: "google/gemini-3.5-transcribe",
    iconClassName: "text-amber-300",
  },
  {
    id: "gemini_live",
    title: t("modelSelector.remoteApiRows.geminiLive.title"),
    description: t("modelSelector.remoteApiRows.geminiLive.description"),
    preset: "vercel",
    modelId: "google/gemini-3.5-transcribe-live",
    iconClassName: "text-amber-400",
  },
  {
    id: "reson8",
    title: t("modelSelector.remoteApiRows.reson8.title"),
    description: t("modelSelector.remoteApiRows.reson8.description"),
    shortDescription: t("modelSelector.remoteApiRows.reson8.shortDescription", "Live dictation and files"),
    preset: "reson8",
    modelId: "rumble-2",
    iconClassName: "text-emerald-300",
  },
  {
    id: "elevenlabs",
    title: t(
      "modelSelector.remoteApiRows.elevenlabs.title",
      "Remote via ElevenLabs (Scribe v3 Live)",
    ),
    description: t(
      "modelSelector.remoteApiRows.elevenlabs.description",
      "Live dictation and Live Monitor use Scribe v3 Live. Files use Scribe v3 with SRT/VTT subtitles. Speaker separation is available in Live Monitor.",
    ),
    shortDescription: t("modelSelector.remoteApiRows.elevenlabs.shortDescription", "Live dictation and files, with subtitles"),
    preset: "elevenlabs",
    modelId: "scribe_v3_live",
    iconClassName: "text-fuchsia-300",
  },
  {
    id: "astra",
    title: t("modelSelector.remoteApiRows.astra.title", "Remote via GPT-6.3 Astra"),
    description: t("modelSelector.remoteApiRows.astra.description", "Prototype. Completed recordings and files only. Choose the route inside the card: Codex sign-in (no API key), OpenAI API key or OpenRouter API key."),
    shortDescription: t("modelSelector.remoteApiRows.astra.shortDescription", "Prototype. Recordings and files"),
    preset: "codex",
    modelId: "gpt-6.3-astra",
    iconClassName: "text-teal-300",
  },
  {
    id: "gemini_neon",
    title: t("modelSelector.remoteApiRows.geminiNeon.title", "Remote via Gemini 4 Neon"),
    description: t("modelSelector.remoteApiRows.geminiNeon.description", "Completed recordings and files only, up to 7 minutes. Choose the route inside the card: Antigravity sign-in (no API key), or a Google Gemini, Vertex AI (untested), Vercel AI Gateway or OpenRouter API key. The most accurate Gemini option and robust to heavy noise, about 4-5 s. Recommended for most dictation. Always runs at the lowest thinking level: the best choice for speed."),
    shortDescription: t("modelSelector.remoteApiRows.geminiNeon.shortDescription", "Most accurate Gemini, handles noise. About 4-5 s"),
    preset: "antigravity",
    modelId: "gemini-4-neon",
    iconClassName: "text-sky-300",
  },
  {
    id: "gemini_helium",
    title: t("modelSelector.remoteApiRows.geminiHelium.title", "Remote via Gemini Helium"),
    description: t("modelSelector.remoteApiRows.geminiHelium.description", "Completed recordings and files only, up to 7 minutes. Choose the route inside the card: Antigravity sign-in (no API key), or a Google Gemini, Vertex AI (untested), Vercel AI Gateway or OpenRouter API key. The fastest and cheapest (about 1.7 s), but may add words from background speech in very noisy audio. Recommended when speed or price matters most. Always runs at the lowest thinking level: the best choice for speed."),
    shortDescription: t("modelSelector.remoteApiRows.geminiHelium.shortDescription", "Fastest and cheapest Gemini. About 1.7 s"),
    preset: "antigravity",
    modelId: "gemini-helium",
    iconClassName: "text-cyan-300",
  },
  {
    id: "custom",
    title: t("modelSelector.remoteApiRows.custom.title"),
    description: t("modelSelector.remoteApiRows.custom.description"),
    preset: "custom",
    iconClassName: "text-slate-300",
  },
  {
    id: "openai_transcribe",
    title: t("modelSelector.remoteApiRows.openAiTranscribe.title"),
    description: t("modelSelector.remoteApiRows.openAiTranscribe.description"),
    preset: "openai",
    modelId: "gpt-transcribe",
    iconClassName: "text-emerald-400",
  },
  {
    id: "openai_live_transcribe",
    title: t("modelSelector.remoteApiRows.openAiLiveTranscribe.title"),
    description: t("modelSelector.remoteApiRows.openAiLiveTranscribe.description"),
    preset: "openai",
    modelId: "gpt-live-transcribe",
    iconClassName: "text-cyan-400",
  },
  {
    id: "openai_realtime_whisper",
    title: t("modelSelector.remoteApiRows.openAiRealtimeWhisper.title"),
    description: t("modelSelector.remoteApiRows.openAiRealtimeWhisper.description"),
    notRecommended: true,
    preset: "openai",
    modelId: "gpt-realtime-whisper",
    iconClassName: "text-emerald-400",
  },
  {
    id: "openai_realtime2",
    title: t("modelSelector.remoteApiRows.openAiRealtime2.title"),
    description: t("modelSelector.remoteApiRows.openAiRealtime2.description"),
    notRecommended: true,
    preset: "openai",
    modelId: "gpt-realtime-2",
    iconClassName: "text-blue-400",
  },
  {
    id: "openai_realtime2_1",
    title: t("modelSelector.remoteApiRows.openAiRealtime21.title"),
    description: t("modelSelector.remoteApiRows.openAiRealtime21.description"),
    notRecommended: true,
    preset: "openai",
    modelId: "gpt-realtime-2.1",
    iconClassName: "text-cyan-400",
  },
  {
    id: "openai_translate",
    title: t("modelSelector.remoteApiRows.openAiTranslate.title"),
    description: t("modelSelector.remoteApiRows.openAiTranslate.description"),
    notRecommended: true,
    preset: "openai",
    modelId: "gpt-realtime-translate",
    iconClassName: "text-violet-400",
  },
];

export type AstraRouteId = "codex" | "openai" | "openrouter";

/** The exact preset/model pairs the Astra backend accepts (`resolve_route`). */
export const ASTRA_ROUTES: readonly {
  id: AstraRouteId;
  preset: RemoteSttPreset;
  modelId: string;
}[] = [
  { id: "codex", preset: "codex", modelId: "gpt-6.3-astra" },
  { id: "openai", preset: "openai", modelId: "gpt-6.3-astra" },
  { id: "openrouter", preset: "openrouter", modelId: "openai/gpt-6.3-astra" },
];

export const getAstraRoute = (preset?: string | null) =>
  ASTRA_ROUTES.find((route) => route.preset === preset);

export type GeminiLlmRowId = Extract<RemoteApiRowId, "gemini_neon" | "gemini_helium">;
export type GeminiLlmRouteId =
  | "antigravity"
  | "google"
  | "vertex"
  | "vercel"
  | "openrouter";

type GeminiLlmRoute = {
  id: GeminiLlmRouteId;
  preset: RemoteSttPreset;
  modelId: string;
};

/** Routes of the Gemini audio LLM rows; the first one is the default. */
export const GEMINI_LLM_ROUTES: Record<GeminiLlmRowId, readonly GeminiLlmRoute[]> = {
  gemini_neon: [
    { id: "antigravity", preset: "antigravity", modelId: "gemini-4-neon" },
    { id: "google", preset: "google", modelId: "gemini-4-neon" },
    { id: "vertex", preset: "vertex", modelId: "gemini-4-neon" },
    { id: "vercel", preset: "vercel", modelId: "google/gemini-4-neon" },
    { id: "openrouter", preset: "openrouter", modelId: "google/gemini-4-neon" },
  ],
  gemini_helium: [
    { id: "antigravity", preset: "antigravity", modelId: "gemini-helium" },
    { id: "google", preset: "google", modelId: "gemini-helium" },
    { id: "vertex", preset: "vertex", modelId: "gemini-helium" },
    { id: "vercel", preset: "vercel", modelId: "google/gemini-helium" },
    { id: "openrouter", preset: "openrouter", modelId: "google/gemini-helium" },
  ],
};

/** Short route names for labels that combine a route with a model name. */
export const GEMINI_LLM_ROUTE_NAMES: Record<GeminiLlmRouteId, string> = {
  antigravity: "Antigravity",
  google: "Google",
  vertex: "Vertex AI",
  vercel: "Vercel",
  openrouter: "OpenRouter",
};

export const GEMINI_LLM_MODEL_NAMES: Record<GeminiLlmRowId, string> = {
  gemini_neon: "Gemini 4 Neon",
  gemini_helium: "Gemini Helium",
};

export const isGeminiLlmRowId = (id: string): id is GeminiLlmRowId =>
  id === "gemini_neon" || id === "gemini_helium";

/** The Gemini audio LLM served by this exact preset and model, if any. */
export const getGeminiLlmModel = (
  preset?: string | null,
  modelId?: string | null,
): { rowId: GeminiLlmRowId; route: GeminiLlmRouteId; name: string } | undefined => {
  for (const rowId of ["gemini_neon", "gemini_helium"] as const) {
    const route = GEMINI_LLM_ROUTES[rowId].find(
      (entry) => entry.preset === preset && entry.modelId === modelId,
    );
    if (route) {
      return { rowId, route: route.id, name: GEMINI_LLM_MODEL_NAMES[rowId] };
    }
  }
  return undefined;
};

export const resolveRemoteApiRow = (
  row: RemoteApiRow,
  currentPreset?: string | null,
): { preset: RemoteApiRow["preset"]; modelId?: string } => {
  if (row.id === "astra") {
    const route = getAstraRoute(currentPreset) ?? ASTRA_ROUTES[0];
    return { preset: route.preset, modelId: route.modelId };
  }
  if (isGeminiLlmRowId(row.id)) {
    const routes = GEMINI_LLM_ROUTES[row.id];
    const route = routes.find((entry) => entry.preset === currentPreset) ?? routes[0];
    return { preset: route.preset, modelId: route.modelId };
  }
  const isGeminiRow =
    row.id === "gemini_transcribe" || row.id === "gemini_live";
  const preset =
    isGeminiRow && (currentPreset === "vercel" || currentPreset === "google")
      ? currentPreset
      : row.preset;
  const modelId = isGeminiRow
    ? row.id === "gemini_live"
      ? preset === "google"
        ? "gemini-3.5-transcribe-live"
        : "google/gemini-3.5-transcribe-live"
      : preset === "google"
        ? "gemini-3.5-transcribe"
        : "google/gemini-3.5-transcribe"
    : row.modelId;
  return { preset, modelId };
};

export type RemoteApiGlobalCustomSettings = Pick<
  Partial<RemoteSttSettings>,
  "provider_preset" | "base_url" | "model_id"
>;

export type RemoteApiSelectionPlan =
  | {
      target: "global";
      // Reapplying a preset resets the endpoint, HTTP preference and model.
      preset: RemoteApiRow["preset"] | null;
      modelId?: string;
    }
  | {
      target: "profile";
      selection: SttModelSelection;
    }
  | {
      target: "blocked";
      reason: "custom_unconfigured";
    };

export const getConfiguredCustomRemoteSttModelId = (
  globalRemoteStt?: RemoteApiGlobalCustomSettings | null,
): string | null => {
  if (globalRemoteStt?.provider_preset?.trim() !== "custom") {
    return null;
  }
  const baseUrl = globalRemoteStt.base_url?.trim();
  const modelId = globalRemoteStt.model_id?.trim();
  if (!baseUrl || !modelId) {
    return null;
  }
  return modelId;
};

export const resolveRemoteApiSelection = (
  row: RemoteApiRow,
  {
    isCustomProfile,
    currentEffectivePreset,
    globalRemoteStt,
  }: {
    isCustomProfile: boolean;
    currentEffectivePreset?: string | null;
    globalRemoteStt?: RemoteApiGlobalCustomSettings | null;
  },
): RemoteApiSelectionPlan => {
  const { preset, modelId } = resolveRemoteApiRow(row, currentEffectivePreset);
  if (!isCustomProfile) {
    return {
      target: "global",
      preset: globalRemoteStt?.provider_preset === preset ? null : preset,
      modelId,
    };
  }

  if (row.id === "custom") {
    const customModelId = getConfiguredCustomRemoteSttModelId(globalRemoteStt);
    if (!customModelId) {
      return { target: "blocked", reason: "custom_unconfigured" };
    }
    return {
      target: "profile",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "custom",
        model_id: customModelId,
      },
    };
  }

  const profileModelId = modelId?.trim();
  if (!profileModelId) {
    return { target: "blocked", reason: "custom_unconfigured" };
  }

  return {
    target: "profile",
    selection: {
      provider: "remote_openai_compatible",
      provider_preset: preset,
      model_id: profileModelId,
    },
  };
};
