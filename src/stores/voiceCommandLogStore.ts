import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import type { VoiceCommandResultPayload } from "@/command-confirm/CommandConfirmOverlay";

interface LogEntry extends VoiceCommandResultPayload {
  id: string;
}

export const useVoiceCommandLogStore = create<{
  entries: LogEntry[];
  clear: () => void;
}>((set) => ({
  entries: [],
  clear: () => {
    set({ entries: [] });
    if ("__AIVORELAY_RESUME_SECTION__" in window) void refreshLog(true);
  },
}));

let revision = 0;
async function refreshLog(clear = false) {
  const request = ++revision;
  try {
    const results = await invoke<string[]>("session_voice_results", { clear });
    if (request !== revision) return;
    const entries = results.map((result) => ({
      ...JSON.parse(result) as VoiceCommandResultPayload,
      id: crypto.randomUUID(),
    }));
    useVoiceCommandLogStore.setState({ entries });
  } catch (error) {
    console.error("Failed to refresh voice command history", error);
  }
}

export const listenForVoiceCommandResults = async () => {
  if ("__AIVORELAY_RESUME_SECTION__" in window) {
    const stop = await listen("session-voice-results-changed", () => void refreshLog());
    void refreshLog();
    return stop;
  }
  return listen<VoiceCommandResultPayload>("voice-command-result", ({ payload }) => {
    const entry = { ...payload, id: crypto.randomUUID() };
    useVoiceCommandLogStore.setState((state) => ({
      entries: [...state.entries, entry].slice(-100),
    }));
  });
};
