import type { LLMPrompt } from "@/bindings";

/** Built-in Astra prompt id; mirrors `ASTRA_DEFAULT_PROMPT_ID` in settings.rs. */
export const ASTRA_DEFAULT_PROMPT_ID = "astra_default_prompt";

export type AstraPromptMode = "inherit" | "preset" | "custom";

export interface ProfileAstraPromptConfig {
  astra_prompt_mode?: AstraPromptMode;
  astra_prompt_id?: string | null;
  astra_custom_prompt?: string;
}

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

/** Resolves the effective global Astra prompt (mirrors `resolve_astra_prompt` in settings.rs). */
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

/** Resolves a custom profile's Astra system prompt state and fallback status. */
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
