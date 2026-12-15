import type { ModelReasoningStatus } from "../../bindings";

export interface ExtendedThinkingView {
  /** Toggle position; a locked toggle looks on without touching the saved setting. */
  checked: boolean;
  locked: boolean;
  showBudget: boolean;
  /** "mandatory": model always reasons; "providerDefault": provider decides. */
  note: "mandatory" | "providerDefault" | null;
  /** Effort sent while reasoning is off, for the locked toggle. */
  effort: string | null;
  showLearnedNotice: boolean;
}

/// What the Extended Thinking section shows for the saved preference and the
/// backend's view of the selected model. Never changes the saved preference.
export function describeExtendedThinking(
  savedEnabled: boolean,
  status: ModelReasoningStatus | null,
): ExtendedThinkingView {
  if (!status) {
    return {
      checked: savedEnabled,
      locked: false,
      showBudget: savedEnabled,
      note: null,
      effort: null,
      showLearnedNotice: false,
    };
  }
  const effort =
    status.effectiveEffort && status.effectiveEffort !== "none"
      ? status.effectiveEffort
      : null;
  const locked = status.mandatory;
  const providerControlled = !savedEnabled && status.effectiveEffort === null;
  return {
    checked: locked || savedEnabled,
    locked,
    showBudget: savedEnabled,
    note: providerControlled
      ? "providerDefault"
      : locked && !savedEnabled
        ? "mandatory"
        : null,
    effort: locked && !savedEnabled ? effort : null,
    showLearnedNotice: status.learned,
  };
}
