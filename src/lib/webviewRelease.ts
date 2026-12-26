import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { hasPendingModelDownloadActivation } from "@/lib/modelDownloadActivation";
import { useBenchmarkStore } from "@/stores/benchmarkStore";
import { useNavigationStore } from "@/stores/navigationStore";
import { webviewSession } from "./webviewSession";
import { restoreSessionToasts, useSessionToastStore, type SessionToasts } from "@/stores/sessionToastStore";
import { readWindowState, restoreWindowState, snapshotWindowState } from "@/hooks/useWindowState";
import { settingsPersistenceSettled, useSettingsStore } from "@/stores/settingsStore";
import { useTranscribeBatchStore } from "@/stores/transcribeBatchStore";
import { useTranscribeFileStore } from "@/stores/transcribeFileStore";
import { useTtsBatchQueueStore } from "@/stores/ttsBatchQueueStore";
import { hasPageWork } from "@/hooks/useWebviewBusy";
import { hasActivePlayback } from "./pagePlayback";

interface Snapshot {
  session: typeof webviewSession;
  notices: SessionToasts;
  windowState: ReturnType<typeof snapshotWindowState>;
  file: Partial<ReturnType<typeof useTranscribeFileStore.getState>> | null;
  saveCompletedToHistory: boolean;
}

export async function restoreWebviewSession() {
  const snapshot = await invoke<string | null>("session_toasts", { snapshot: null });
  if (!snapshot) return;
  const saved = JSON.parse(snapshot) as Snapshot;
  Object.assign(webviewSession, saved.session);
  restoreSessionToasts(saved.notices);
  restoreWindowState(saved.windowState);
  // Merge the data back into the fresh store, keeping its actions. Only model
  // preferences belong in local storage, never the transcript or profile drafts.
  if (saved.file) useTranscribeFileStore.setState(saved.file);
  if (saved.saveCompletedToHistory) useTranscribeBatchStore.getState().setSaveCompletedToHistory(true);
}

export function saveWebviewSession() {
  const { toasts, showErrors, showWarnings } = useSessionToastStore.getState();
  const file = useTranscribeFileStore.getState();
  const snapshot: Snapshot = {
    session: webviewSession,
    notices: { toasts, showErrors, showWarnings },
    windowState: snapshotWindowState(),
    file: file.selectedFile ? file : null,
    saveCompletedToHistory: useTranscribeBatchStore.getState().saveCompletedToHistory,
  };
  return invoke("session_toasts", { snapshot: JSON.stringify(snapshot) });
}

type ReleaseStep = "pending" | "begin" | "finish";

export interface ReleaseEnvironment {
  step: (step: ReleaseStep) => Promise<boolean>;
  isBusy: () => boolean;
  /** Lets focused fields save their value. */
  commitFields: () => void;
  unmount: () => Promise<void>;
  reload: () => void;
  wait: (ms: number) => Promise<void>;
}

const GRACE_MS = 1000;
const BUSY_RETRY_MS = 2000;

let updateInstalling = false;
/** An update download runs in this page and dies with it. */
export const setUpdateInstalling = (installing: boolean): void => {
  updateInstalling = installing;
};

/** Work or drafts that exist only in this page. */
const isPageBusy = (): boolean => {
  const file = useTranscribeFileStore.getState();
  const benchmark = useBenchmarkStore.getState();
  return (
    updateInstalling ||
    hasPageWork() ||
    document.documentElement.hasAttribute("data-onboarding-active") ||
    hasPendingModelDownloadActivation() ||
    Object.values(useSettingsStore.getState().isUpdating).some(Boolean) ||
    readWindowState("profile-new-creating", false) ||
    readWindowState("transcribe-file-history-saving", false) ||
    file.isReapplyingSpeakerNames ||
    file.isTranscriptionCommandPending ||
    file.isCancellationCommandPending ||
    useTranscribeBatchStore.getState().running ||
    useTtsBatchQueueStore.getState().running ||
    benchmark.isRunning ||
    benchmark.isRecording ||
    benchmark.recordingStarting ||
    document.querySelector('[role="dialog"], [role="alertdialog"]') !== null ||
    hasActivePlayback()
  );
};

/**
 * Runs while the closed window should be unloaded: waits for the page's work,
 * unmounts it so every cleanup runs, then asks the backend to destroy the
 * window. Reopening before begin cancels it. Later opens wait for a new page.
 */
export async function releaseWhenIdle(env: ReleaseEnvironment): Promise<void> {
  while (await env.step("pending")) {
    env.commitFields();
    await env.wait(GRACE_MS);
    if (env.isBusy()) {
      await env.wait(BUSY_RETRY_MS);
      continue;
    }
    if (!(await env.step("begin"))) return;
    // Once begin succeeds, the backend queues any reopen until destruction.
    // If cleanup or the final IPC fails, recover the page while it still exists.
    let finished = false;
    try {
      await env.unmount();
      finished = await env.step("finish");
    } finally {
      if (!finished) env.reload();
    }
    return;
  }
}

/** Used only when the interface is unloaded with its window; otherwise idle. */
export function installWebviewRelease(unmountPage: () => void): void {
  const env: ReleaseEnvironment = {
    step: (step) => invoke<boolean>("main_window_release_step", {
      step,
      section: step === "begin" ? useNavigationStore.getState().currentSection : null,
    }),
    isBusy: isPageBusy,
    commitFields: () => {
      if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    },
    unmount: async () => {
      unmountPage();
      (await closingListener)();
      // Cleanups resume shortcuts and save drafts with their own commands.
      await env.wait(200);
      await settingsPersistenceSettled();
      await saveWebviewSession();
    },
    reload: () => window.location.reload(),
    wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  };

  let running = false;
  let requested = false;
  const run = async () => {
    requested = true;
    if (running) return;
    running = true;
    try {
      while (requested) {
        requested = false;
        await releaseWhenIdle(env);
      }
    } catch (error) {
      console.error("Failed to unload the interface:", error);
    } finally {
      running = false;
    }
  };

  const closingListener = listen("main-window-closing", () => void run());
  void closingListener.then(run).catch(console.error);
}
