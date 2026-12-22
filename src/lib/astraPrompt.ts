import type { AppSettings, LLMPrompt, LlmSttModel, ProfileLlmSttPrompt } from "@/bindings";
import { GEMINI_LLM_MODEL_NAMES } from "./remoteApiModels";

/** Built-in Astra prompt id; mirrors `ASTRA_DEFAULT_PROMPT_ID` in settings.rs. */
export const ASTRA_DEFAULT_PROMPT_ID = "astra_default_prompt";

export type AstraPromptMode = "inherit" | "preset" | "custom";

export interface ProfileAstraPromptConfig {
  astra_prompt_mode?: AstraPromptMode;
  astra_prompt_id?: string | null;
  astra_custom_prompt?: string;
}

/** A profile's prompt choice for every audio LLM. */
export interface ProfileLlmSttPrompts extends ProfileAstraPromptConfig {
  gemini_neon_prompt?: ProfileLlmSttPrompt;
  gemini_helium_prompt?: ProfileLlmSttPrompt;
}

export const LLM_STT_MODEL_NAMES: Record<LlmSttModel, string> = {
  astra: "GPT-6.3 Astra",
  ...GEMINI_LLM_MODEL_NAMES,
};

/** The setting that stores each model's selected prompt. */
export const LLM_STT_SELECTED_PROMPT_SETTING = {
  astra: "astra_selected_prompt_id",
  gemini_neon: "gemini_neon_prompts",
  gemini_helium: "gemini_helium_prompts",
} as const satisfies Record<LlmSttModel, keyof AppSettings>;

const PROFILE_PROMPT_FIELD = {
  gemini_neon: "gemini_neon_prompt",
  gemini_helium: "gemini_helium_prompt",
} as const;

export interface LlmSttPrompts {
  prompts: LLMPrompt[];
  selectedId: string | null;
  defaultVersion: number | undefined;
}

const NO_PROMPTS: LLMPrompt[] = [];

/** The model's own saved prompts and selection; models never share them. */
export const getLlmSttPrompts = (
  settings: Partial<AppSettings> | null | undefined,
  model: LlmSttModel,
): LlmSttPrompts => {
  if (model === "astra") {
    return {
      prompts: settings?.astra_prompts ?? NO_PROMPTS,
      selectedId: settings?.astra_selected_prompt_id ?? null,
      defaultVersion: settings?.astra_default_prompt_version,
    };
  }
  const set = settings?.[LLM_STT_SELECTED_PROMPT_SETTING[model]];
  return {
    prompts: set?.prompts ?? NO_PROMPTS,
    selectedId: set?.selected_id ?? null,
    defaultVersion: set?.default_version,
  };
};

/** `updateSetting` arguments that select one of the model's saved prompts. */
export const selectLlmSttPromptUpdate = (
  settings: Partial<AppSettings> | null | undefined,
  model: LlmSttModel,
  promptId: string,
) => {
  const value =
    model === "astra"
      ? promptId
      : {
          prompts: NO_PROMPTS,
          ...settings?.[LLM_STT_SELECTED_PROMPT_SETTING[model]],
          selected_id: promptId,
        };
  return [LLM_STT_SELECTED_PROMPT_SETTING[model], value] as const;
};

/** The profile's prompt choice for one model. */
export const getProfileLlmSttPrompt = (
  profile: ProfileLlmSttPrompts,
  model: LlmSttModel,
): ProfileAstraPromptConfig => {
  if (model === "astra") {
    return {
      astra_prompt_mode: profile.astra_prompt_mode,
      astra_prompt_id: profile.astra_prompt_id,
      astra_custom_prompt: profile.astra_custom_prompt,
    };
  }
  const own = profile[PROFILE_PROMPT_FIELD[model]];
  return {
    astra_prompt_mode: own?.mode,
    astra_prompt_id: own?.id,
    astra_custom_prompt: own?.custom,
  };
};

/** Turns a changed choice for one model into a profile patch. */
export const profileLlmSttPromptPatch = (
  current: ProfileAstraPromptConfig,
  model: LlmSttModel,
  change: ProfileAstraPromptConfig,
): ProfileLlmSttPrompts => {
  if (model === "astra") return change;
  const next = { ...current, ...change };
  return {
    [PROFILE_PROMPT_FIELD[model]]: {
      mode: next.astra_prompt_mode ?? "inherit",
      id: next.astra_prompt_id ?? null,
      custom: next.astra_custom_prompt ?? "",
    },
  };
};

export type AstraPromptFallbackReason =
  | null
  | "missing_preset"
  | "empty_preset"
  | "blank_custom";

export interface ResolvedGlobalAstraPrompt {
  /** Prompt currently active globally (selected, else built-in default). */
  effectivePrompt: LLMPrompt | null;
  /** True when global selection points to a missing or blank prompt and falls back to built-in default. */
  fallbackToDefault: boolean;
}

export interface ResolvedProfileAstraPromptState {
  mode: AstraPromptMode;
  /** Effective global prompt used on inheritance or fallback. */
  globalPrompt: LLMPrompt | null;
  /** Saved prompt matched by stable ID when `mode === "preset"`. */
  selectedPreset: LLMPrompt | null;
  /** Non-null when the profile's override cannot be used and runtime safely falls back to global. */
  fallbackReason: AstraPromptFallbackReason;
  /** True when the profile actively overrides the global Astra prompt. */
  isOverrideActive: boolean;
  /** Effective prompt text that runtime sends (null only when no prompts exist in settings). */
  effectivePromptText: string | null;
}

const isUsablePrompt = (prompt: LLMPrompt | undefined | null): prompt is LLMPrompt =>
  Boolean(prompt && prompt.prompt.trim().length > 0);

export const normalizeAstraPromptMode = (
  mode: string | null | undefined,
): AstraPromptMode => {
  if (mode === "preset" || mode === "custom") return mode;
  return "inherit";
};

export const normalizeAstraPromptId = (
  id: string | null | undefined,
): string | null => {
  const trimmed = id?.trim() ?? "";
  return trimmed.length > 0 ? trimmed : null;
};

/** Resolves a model's effective global prompt (mirrors `resolve_global_llm_stt_template` in settings.rs). */
export const resolveGlobalAstraPrompt = (
  astraPrompts: readonly LLMPrompt[],
  globalSelectedPromptId: string | null | undefined,
): ResolvedGlobalAstraPrompt => {
  const defaultPrompt = astraPrompts.find(
    (prompt) => prompt.id === ASTRA_DEFAULT_PROMPT_ID,
  );
  const selectedId = normalizeAstraPromptId(globalSelectedPromptId);
  if (selectedId) {
    const selected = astraPrompts.find((prompt) => prompt.id === selectedId);
    if (isUsablePrompt(selected)) {
      return { effectivePrompt: selected, fallbackToDefault: false };
    }
    return {
      effectivePrompt: isUsablePrompt(defaultPrompt) ? defaultPrompt : null,
      fallbackToDefault: selectedId !== ASTRA_DEFAULT_PROMPT_ID || !isUsablePrompt(defaultPrompt),
    };
  }
  return {
    effectivePrompt: isUsablePrompt(defaultPrompt) ? defaultPrompt : null,
    fallbackToDefault: false,
  };
};

/** Resolves a custom profile's system prompt state and fallback status for one model. */
export const resolveProfileAstraPromptState = (
  profile: ProfileAstraPromptConfig,
  astraPrompts: readonly LLMPrompt[],
  globalSelectedPromptId: string | null | undefined,
): ResolvedProfileAstraPromptState => {
  const mode = normalizeAstraPromptMode(profile.astra_prompt_mode);
  const { effectivePrompt: globalPrompt } = resolveGlobalAstraPrompt(
    astraPrompts,
    globalSelectedPromptId,
  );

  if (mode === "inherit") {
    return {
      mode,
      globalPrompt,
      selectedPreset: null,
      fallbackReason: null,
      isOverrideActive: false,
      effectivePromptText: globalPrompt?.prompt ?? null,
    };
  }

  if (mode === "preset") {
    const presetId = normalizeAstraPromptId(profile.astra_prompt_id);
    const selectedPreset = presetId
      ? (astraPrompts.find((prompt) => prompt.id === presetId) ?? null)
      : null;

    if (!selectedPreset) {
      return {
        mode,
        globalPrompt,
        selectedPreset: null,
        fallbackReason: "missing_preset",
        isOverrideActive: false,
        effectivePromptText: globalPrompt?.prompt ?? null,
      };
    }

    if (!isUsablePrompt(selectedPreset)) {
      return {
        mode,
        globalPrompt,
        selectedPreset,
        fallbackReason: "empty_preset",
        isOverrideActive: false,
        effectivePromptText: globalPrompt?.prompt ?? null,
      };
    }

    return {
      mode,
      globalPrompt,
      selectedPreset,
      fallbackReason: null,
      isOverrideActive: true,
      effectivePromptText: selectedPreset.prompt,
    };
  }

  const customText = profile.astra_custom_prompt ?? "";
  if (customText.trim().length === 0) {
    return {
      mode,
      globalPrompt,
      selectedPreset: null,
      fallbackReason: "blank_custom",
      isOverrideActive: false,
      effectivePromptText: globalPrompt?.prompt ?? null,
    };
  }

  return {
    mode,
    globalPrompt,
    selectedPreset: null,
    fallbackReason: null,
    isOverrideActive: true,
    effectivePromptText: customText,
  };
};
