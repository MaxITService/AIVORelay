import type { CustomPromptVariable } from "@/stores/settingsStore";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";

export const CUSTOM_PROMPT_VARIABLES_ANCHOR_ID = "settings-custom-prompt-variables";

/** Must stay in sync with `RESERVED_PROMPT_VARIABLE_NAMES` in `src-tauri/src/settings.rs`. */
export const RESERVED_PROMPT_VARIABLE_NAMES = [
  "output",
  "custom_words",
  "instruction",
  "selection",
  "current_app",
  "short_prev_transcript",
  "language",
  "profile_name",
  "time_local",
  "date_iso",
  "translate_to_english",
  "stable_context",
  "editable_tail",
  "new_chunk",
  "current_preview",
  "deterministic_notes",
] as const;

export const PROMPT_VARIABLE_NAME_PATTERN = /^[A-Za-z_][A-Za-z0-9_]*$/;

export type PromptVariableValidationError =
  | "empty"
  | "invalid_chars"
  | "reserved"
  | "duplicate";

export type PromptVariableValidationResult =
  | { valid: true; normalized: string }
  | { valid: false; reason: PromptVariableValidationError; normalized: string };

export const isReservedPromptVariableName = (name: string): boolean => {
  const lower = name.toLowerCase();
  return RESERVED_PROMPT_VARIABLE_NAMES.some((reserved) => reserved === lower);
};

export const validatePromptVariableName = (
  rawName: string,
  existing: readonly CustomPromptVariable[],
  ignoreId?: string,
): PromptVariableValidationResult => {
  const normalized = rawName.trim();
  if (!normalized) {
    return { valid: false, reason: "empty", normalized };
  }
  if (!PROMPT_VARIABLE_NAME_PATTERN.test(normalized)) {
    return { valid: false, reason: "invalid_chars", normalized };
  }
  if (isReservedPromptVariableName(normalized)) {
    return { valid: false, reason: "reserved", normalized };
  }
  const lower = normalized.toLowerCase();
  if (
    existing.some(
      (item) =>
        item.id !== ignoreId && item.name.trim().toLowerCase() === lower,
    )
  ) {
    return { valid: false, reason: "duplicate", normalized };
  }
  return { valid: true, normalized };
};

export const formatPromptVariablePlaceholder = (name: string): string =>
  `\${${name}}`;

export const openCustomPromptVariablesSection = (): void => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("postprocessing"),
    targetId: CUSTOM_PROMPT_VARIABLES_ANCHOR_ID,
    readyId: "settings-postprocess-prompts",
    fallbackId: CUSTOM_PROMPT_VARIABLES_ANCHOR_ID,
    block: "center",
    updateHash: false,
  });
};
