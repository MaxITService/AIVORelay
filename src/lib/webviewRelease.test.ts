import { expect, test } from "bun:test";
import { hasPageWork, trackPageWork } from "@/hooks/useWebviewBusy";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { readWindowState, writeWindowState } from "@/hooks/useWindowState";
import { useTranscribeFileStore } from "@/stores/transcribeFileStore";
import { webviewSession } from "./webviewSession";
import { restoreSessionToasts, useSessionToastStore } from "@/stores/sessionToastStore";
import { listenUiRequest } from "./uiRequests";
import { releaseWhenIdle, restoreWebviewSession, saveWebviewSession, type ReleaseEnvironment } from "./webviewRelease";

function harness(options: { answers: boolean[]; busy?: boolean[] }) {
  const log: string[] = [];
  const answers = [...options.answers];
  const busy = [...(options.busy ?? [])];
  const env: ReleaseEnvironment = {
    step: async (step) => {
      log.push(step);
      return answers.shift() ?? false;
    },
    isBusy: () => busy.shift() ?? false,
    commitFields: () => log.push("commit"),
    unmount: async () => void log.push("unmount"),
    reload: () => log.push("reload"),
    wait: async () => {},
  };
  return { env, log };
}

test("an idle page is unmounted before its window is destroyed", async () => {
  const { env, log } = harness({ answers: [true, true, true] });
  await releaseWhenIdle(env);
  expect(log).toEqual(["pending", "commit", "begin", "unmount", "finish"]);
});

test("nothing happens while the window is in use", async () => {
  const { env, log } = harness({ answers: [false] });
  await releaseWhenIdle(env);
  expect(log).toEqual(["pending"]);
});

test("running work delays the unload until it ends", async () => {
  const { env, log } = harness({ answers: [true, true, true, true, true], busy: [true, true, false] });
  await releaseWhenIdle(env);
  expect(log.filter((entry) => entry === "pending")).toHaveLength(3);
  expect(log.slice(-3)).toEqual(["begin", "unmount", "finish"]);
});

test("reopening during running work keeps the page", async () => {
  const { env, log } = harness({ answers: [true, false], busy: [true] });
  await releaseWhenIdle(env);
  expect(log).not.toContain("unmount");
});

test("reopening before the unmount keeps the page", async () => {
  const { env, log } = harness({ answers: [true, false] });
  await releaseWhenIdle(env);
  expect(log).toEqual(["pending", "commit", "begin"]);
});

test("a rejected finish reloads the unmounted page", async () => {
  const { env, log } = harness({ answers: [true, true, false] });
  await releaseWhenIdle(env);
  expect(log).toEqual(["pending", "commit", "begin", "unmount", "finish", "reload"]);
});

test("a failed cleanup never leaves an empty frame", async () => {
  const { env, log } = harness({ answers: [true, true] });
  env.unmount = async () => { throw new Error("cleanup failed"); };
  await expect(releaseWhenIdle(env)).rejects.toThrow("cleanup failed");
  expect(log).toEqual(["pending", "commit", "begin", "reload"]);
});

test("overlapping saves keep the page until both settle, even after a failure", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    configurable: true, value: { __AIVORELAY_RESUME_SECTION__: "general" },
  });
  try {
    let finish!: () => void;
    const slow = trackPageWork(new Promise<void>(resolve => { finish = resolve; }));
    await expect(trackPageWork(Promise.reject(new Error("failed")))).rejects.toThrow("failed");
    expect(hasPageWork()).toBe(true);
    finish();
    await slow;
    expect(hasPageWork()).toBe(false);
  } finally {
    if (original) Object.defineProperty(globalThis, "window", original);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

test("StrictMode cleanup before listen resolves leaves one request consumer", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { crypto, __AIVORELAY_RESUME_SECTION__: "general" },
  });
  try {
    let calls = 0;
    const received: string[] = [];
    mockIPC(() => ++calls === 1 ? '"queued"' : null, { shouldMockEvents: true });
    const mount = () => listenUiRequest<string>("open-settings-section", value => received.push(value));
    mount()();
    const stop = mount();
    await emit("open-settings-section", "live");
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(calls).toBe(1);
    expect(received).toEqual(["live", "queued"]);
    stop();
    await new Promise(resolve => setTimeout(resolve, 0));
  } finally {
    if (original) Object.defineProperty(globalThis, "window", original);
    else Reflect.deleteProperty(globalThis, "window");
  }
});

test("reopening restores startup decisions and notice history before the first new toast", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: { crypto } });
  const initialSession = { ...webviewSession };
  const initialToasts = useSessionToastStore.getState();
  try {
    let saved: unknown;
    mockIPC((_cmd, args) => {
      const { snapshot } = args as { snapshot: string | null };
      if (snapshot !== null) saved = snapshot;
      return saved;
    });
    webviewSession.startupComplete = true;
    webviewSession.updateAvailable = false;
    webviewSession.shownShortcutRepairs = [42];
    restoreSessionToasts({ toasts: [], showErrors: true, showWarnings: false });
    initialToasts.addToast({ level: "warning", message: "first" });
    writeWindowState("profile-new-name", "Draft");
    writeWindowState("transcription-profiles-expanded", new Set(["default"]));
    useTranscribeFileStore.getState().setSelectedFile({
      name: "test.wav", path: "test.wav", size: 12, audioUrl: null, previewAssetPath: null,
    });
    useTranscribeFileStore.getState().setTranscriptionResult("Unsaved transcript");
    await saveWebviewSession();
    writeWindowState("profile-new-name", "");
    writeWindowState("transcription-profiles-expanded", new Set());
    useTranscribeFileStore.getState().setTranscriptionResult("");
    Object.assign(webviewSession, initialSession);
    useSessionToastStore.setState(initialToasts);
    await restoreWebviewSession();
    expect(readWindowState("profile-new-name", "")).toBe("Draft");
    expect(readWindowState("transcription-profiles-expanded", new Set())).toEqual(new Set(["default"]));
    expect(useTranscribeFileStore.getState().transcriptionResult).toBe("Unsaved transcript");
    expect(webviewSession).toEqual({ startupComplete: true, updateAvailable: false, shownShortcutRepairs: [42] });
    initialToasts.addToast({ level: "error", message: "second" });
    expect(useSessionToastStore.getState().toasts.map(t => [t.id, t.message]))
      .toEqual([[1, "first"], [2, "second"]]);
  } finally {
    Object.assign(webviewSession, initialSession);
    restoreSessionToasts(initialToasts);
    writeWindowState("profile-new-name", "");
    useTranscribeFileStore.getState().setSelectedFile(null);
    if (original) Object.defineProperty(globalThis, "window", original);
    else Reflect.deleteProperty(globalThis, "window");
  }
});
