import type { LlmSttModel } from "@/bindings";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";
import { useSettingsStore } from "@/stores/settingsStore";

const PROFILE_ANCHOR_PREFIX = "transcription-profile-";

export const getTranscriptionProfileAnchorId = (profileId: string): string =>
  `${PROFILE_ANCHOR_PREFIX}${encodeURIComponent(profileId)}`;

export const openDefaultProfileOutputSettings = (): void => {
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("general"),
    targetId: "profile-output-default",
    readyId: getTranscriptionProfileAnchorId("default"),
    expandId: getTranscriptionProfileAnchorId("default"),
    fallbackId: getTranscriptionProfileAnchorId("default"),
  });
};

export const openDefaultProfile = (): void => openTranscriptionProfile("default");

export const openActiveTranscriptionProfile = (): void =>
  openTranscriptionProfile(useSettingsStore.getState().settings?.active_profile_id || "default");

const openTranscriptionProfile = (profileId: string): void => {
  const anchorId = getTranscriptionProfileAnchorId(profileId);

  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection("general"),
    targetId: anchorId,
    block: "center",
  });
};

/** Navigate to the User Interface section and scroll to the Live Preview settings anchor. */
export const openLivePreviewSettings = (): void => {
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("userInterface"),
    targetId: "live-preview-settings",
    updateHash: false,
  });
};

export const getLlmSttPromptAnchorId = (model: LlmSttModel): string =>
  `settings-llm-stt-prompt-${model}`;

/** The collapsed "Edit system prompts" block inside that anchor. */
export const getLlmSttPromptEditorId = (model: LlmSttModel): string =>
  `${getLlmSttPromptAnchorId(model)}-editor`;

/** Navigate to Models settings and focus the model's system prompt editor (or its card if inactive). */
export const openLlmSttPromptSettings = (model: LlmSttModel): void => {
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("models"),
    targetId: getLlmSttPromptAnchorId(model),
    readyId: "settings-section-models",
    expandId: getLlmSttPromptEditorId(model),
    fallbackId: `settings-${model.replace("_", "-")}-stt`,
    block: "center",
    updateHash: false,
  });
};
