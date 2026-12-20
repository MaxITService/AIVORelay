import { invoke } from "@tauri-apps/api/core";
import type { TtsSettings } from "@/bindings";

export const isTtsProviderUnavailable = (provider: string) => provider === "edge";

export const ttsSelectionOption = (
  provider: string,
  label: string,
  unavailableMessage: string,
) => {
  const isDisabled = isTtsProviderUnavailable(provider);
  return {
    label: isDisabled ? `${label} — ${unavailableMessage}` : label,
    isDisabled,
  };
};

// Preview and file commands read persisted settings, which can differ from an
// optimistic edit. A queue can also continue after the settings page unmounts.
export const isSavedTtsProviderUnavailable = async (
  scope: "interactive" | "file",
) => {
  const { tts } = await invoke<{ tts: TtsSettings }>("get_app_settings");
  const synthesis =
    scope === "file" ? tts.file_synthesis : tts.interactive_synthesis;
  const active = synthesis?.models?.find(
    (model) => model.model_key === synthesis.active_model_key,
  );
  return isTtsProviderUnavailable(active?.config.provider ?? tts.provider ?? "");
};
