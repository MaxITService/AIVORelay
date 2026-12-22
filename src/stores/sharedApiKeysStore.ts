import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";

import {
  commands,
  type KeyUse,
  type SharedApiKey,
  type SharedKeyProvider,
} from "@/bindings";
import { useSettingsStore } from "@/stores/settingsStore";

interface SharedApiKeysStore {
  /** Built-in providers with the names of their saved keys; null until loaded. */
  providers: SharedKeyProvider[] | null;
  failed: boolean;
  /** Changes whenever the list is read again; use it to repeat readiness checks. */
  version: number;
  refresh: () => Promise<void>;
}

let requestNumber = 0;

export const useSharedApiKeysStore = create<SharedApiKeysStore>()((set) => ({
  providers: null,
  failed: false,
  version: 0,
  refresh: async () => {
    const request = ++requestNumber;
    try {
      const result = await commands.sharedApiKeysList();
      if (result.status === "error") throw new Error(result.error);
      if (request !== requestNumber) return;
      set((state) => ({
        providers: result.data,
        failed: false,
        version: state.version + 1,
      }));
    } catch (error) {
      if (request !== requestNumber) return;
      console.error("Failed to read the saved API keys:", error);
      set((state) => ({ failed: true, version: state.version + 1 }));
    }
  },
}));

/** Settings that decide which saved key a kind of work takes. */
const keyChoiceSignature = (settings: unknown): string => {
  const value = settings as Record<string, any> | null;
  return JSON.stringify([
    value?.ai_replace_provider_id,
    value?.voice_command_provider_id,
    value?.tts?.soniox_key_source,
    value?.tts?.deepgram_key_source,
    value?.tts?.openai_key_source,
    value?.tts?.llm_preprocessing?.key_source,
    value?.tts?.llm_preprocessing?.own_key_providers,
  ]);
};

let started = false;

/** Reads the list once and keeps it fresh for the rest of the session. */
export function startSharedApiKeys() {
  if (started) return;
  started = true;
  const refresh = () => void useSharedApiKeysStore.getState().refresh();
  void listen("shared-api-keys-changed", refresh);
  let signature = keyChoiceSignature(useSettingsStore.getState().settings);
  useSettingsStore.subscribe((state) => {
    const next = keyChoiceSignature(state.settings);
    if (next === signature) return;
    signature = next;
    refresh();
  });
  refresh();
}

export const findSharedKeyProvider = (
  providers: SharedKeyProvider[] | null,
  providerId: string,
): SharedKeyProvider | undefined =>
  providers?.find((provider) => provider.id === providerId);

/** The saved key that `keyUse` takes now. */
export const findKeyInUse = (
  provider: SharedKeyProvider | undefined,
  keyUse: KeyUse,
): SharedApiKey | undefined =>
  provider?.keys.find((key) => key.uses.includes(keyUse));
