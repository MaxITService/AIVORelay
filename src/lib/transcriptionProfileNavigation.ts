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

/** Navigate to Models settings and focus Astra's system prompt editor (or Astra card if inactive). */
export const openAstraModelSettings = (): void => {
  navigateToSettingsAnchor({
    activateSection: () => useNavigationStore.getState().setSection("models"),
    targetId: "settings-astra-prompt",
    readyId: "settings-section-models",
    fallbackId: "settings-astra-stt",
    block: "center",
    updateHash: false,
  });
};
