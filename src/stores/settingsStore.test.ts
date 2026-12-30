import { afterEach, beforeEach, expect, spyOn, test } from "bun:test";
import type { AppSettings } from "@/bindings";
import { sessionToast } from "@/lib/sessionToast";
import { LOW_MEMORY_OVERLAY_DESIGNS, useSettingsStore } from "./settingsStore";
import {
  DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG,
  RECORDING_OVERLAY_STYLE_SETTING_ENTRIES,
} from "@/overlay/recordingOverlayStyleConfig";

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const originalState = useSettingsStore.getState();
let invokeBackend: (command: string, args: Record<string, unknown>) => Promise<unknown>;
let errorLog: ReturnType<typeof spyOn>;

function deferred() {
  let resolve!: (value?: unknown) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

function settings(): AppSettings {
  return {
    active_profile_id: "profile-a",
    post_process_enabled: true,
    transcription_profiles: [
      { id: "profile-a", llm_post_process_enabled: false },
      { id: "profile-b", llm_post_process_enabled: true },
    ],
  } as AppSettings;
}

test("appearance is saved in one call and does not overwrite concurrent unrelated state", async () => {
  const backend = deferred();
  const started = deferred();
  const style = { ...DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG, widthPx: 320 };
  const appearance = Object.fromEntries(RECORDING_OVERLAY_STYLE_SETTING_ENTRIES(style));
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  invokeBackend = (command, args) => {
    calls.push({ command, args });
    started.resolve();
    return backend.promise;
  };
  const change = useSettingsStore.getState().applyRecordingOverlayStyle(style);
  await started.promise;
  expect(useSettingsStore.getState().isUpdating.recording_overlay_appearance).toBe(true);
  expect(useSettingsStore.getState().settings?.recording_overlay_width_px).toBeUndefined();
  useSettingsStore.getState().setSettings({ ...settings(), active_profile_id: "profile-b" });
  backend.resolve({ ...settings(), ...appearance });
  await change;
  expect(calls).toEqual([{ command: "apply_recording_overlay_appearance", args: { appearance } }]);
  expect(useSettingsStore.getState().settings?.active_profile_id).toBe("profile-b");
  expect(useSettingsStore.getState().settings?.recording_overlay_width_px).toBe(320);
  expect(useSettingsStore.getState().isUpdating.recording_overlay_appearance).toBe(false);
});

test("low-memory visibility and design are saved independently of the normal overlay", async () => {
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  invokeBackend = async (command, args) => { calls.push({ command, args }); };
  for (const design of LOW_MEMORY_OVERLAY_DESIGNS) {
    await useSettingsStore.getState().updateSetting("low_memory_overlay_design", design);
    expect(useSettingsStore.getState().settings?.low_memory_overlay_design).toBe(design);
  }
  await useSettingsStore.getState().updateSetting("low_memory_overlay_enabled", false);
  await useSettingsStore.getState().updateSetting("low_memory_overlay_in_normal_mode", true);
  await useSettingsStore.getState().updateSetting("low_memory_overlay_color", "#35c2ff");
  expect(calls).toEqual([
    ...LOW_MEMORY_OVERLAY_DESIGNS.map((design) => ({
      command: "change_low_memory_overlay_design_setting",
      args: { design },
    })),
    {
      command: "change_low_memory_overlay_enabled_setting",
      args: { enabled: false },
    },
    {
      command: "change_low_memory_overlay_in_normal_mode_setting",
      args: { enabled: true },
    },
    {
      command: "change_low_memory_overlay_color_setting",
      args: { color: "#35c2ff" },
    },
  ]);
  expect(useSettingsStore.getState().settings?.low_memory_overlay_enabled).toBe(false);
  expect(useSettingsStore.getState().settings?.recording_overlay_enabled).toBeUndefined();
  expect(useSettingsStore.getState().settings?.low_memory_overlay_design).toBe("constellation");
});

test("global Chinese script changes persist globally while a custom profile is active", async () => {
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  invokeBackend = async (command, args) => { calls.push({ command, args }); };
  await useSettingsStore.getState().updateSetting("chinese_script", "traditional");
  expect(calls).toEqual([{
    command: "change_chinese_script_setting",
    args: { script: "traditional", profileId: null },
  }]);
  expect(useSettingsStore.getState().settings?.chinese_script).toBe("traditional");
  expect(useSettingsStore.getState().settings?.active_profile_id).toBe("profile-a");
  expect(useSettingsStore.getState().settings?.transcription_profiles).toEqual(settings().transcription_profiles);
  expect(useSettingsStore.getState().isUpdating.chinese_script).toBe(false);
});

test("failed Chinese script save rolls back its preference and preserves concurrent unrelated state", async () => {
  const backend = deferred();
  const started = deferred();
  useSettingsStore.getState().setSettings({ ...settings(), chinese_script: "simplified" });
  invokeBackend = () => { started.resolve(); return backend.promise; };
  const change = useSettingsStore.getState().updateSetting("chinese_script", "traditional", { throwOnError: true });
  await started.promise;
  useSettingsStore.getState().setSettings({
    ...useSettingsStore.getState().settings!, active_profile_id: "profile-b",
  });
  backend.reject(new Error("disk full"));
  await expect(change).rejects.toThrow("disk full");
  expect(useSettingsStore.getState().settings?.chinese_script).toBe("simplified");
  expect(useSettingsStore.getState().settings?.active_profile_id).toBe("profile-b");
  expect(useSettingsStore.getState().isUpdating.chinese_script).toBe(false);
});

test("consecutive failed optimistic writes roll back to the last confirmed value", async () => {
  const firstBackend = deferred();
  const secondBackend = deferred();
  const firstStarted = deferred();
  const secondStarted = deferred();
  let calls = 0;
  useSettingsStore.getState().setSettings({ ...settings(), sidebar_width: 250 });
  invokeBackend = () => {
    calls += 1;
    if (calls === 1) { firstStarted.resolve(); return firstBackend.promise; }
    secondStarted.resolve();
    return secondBackend.promise;
  };

  const first = useSettingsStore.getState().updateSetting("sidebar_width", 300, { throwOnError: true });
  const second = useSettingsStore.getState().updateSetting("sidebar_width", 350, { throwOnError: true });
  await firstStarted.promise;
  expect(useSettingsStore.getState().settings?.sidebar_width).toBe(350);
  firstBackend.reject(new Error("first write failed"));
  await secondStarted.promise;
  expect(useSettingsStore.getState().settings?.sidebar_width).toBe(350);
  secondBackend.reject(new Error("second write failed"));
  await Promise.allSettled([first, second]);

  expect(useSettingsStore.getState().settings?.sidebar_width).toBe(250);
});

test("failed optimistic write rolls back to the previous successful queued value", async () => {
  const firstBackend = deferred();
  const secondBackend = deferred();
  const firstStarted = deferred();
  const secondStarted = deferred();
  let calls = 0;
  useSettingsStore.getState().setSettings({ ...settings(), sidebar_width: 250 });
  invokeBackend = () => {
    calls += 1;
    if (calls === 1) { firstStarted.resolve(); return firstBackend.promise; }
    secondStarted.resolve();
    return secondBackend.promise;
  };

  const first = useSettingsStore.getState().updateSetting("sidebar_width", 300, { throwOnError: true });
  const second = useSettingsStore.getState().updateSetting("sidebar_width", 350, { throwOnError: true });
  await firstStarted.promise;
  firstBackend.resolve();
  await secondStarted.promise;
  secondBackend.reject(new Error("second write failed"));
  await Promise.allSettled([first, second]);

  expect(useSettingsStore.getState().settings?.sidebar_width).toBe(300);
});

test("consecutive failed profile post-processing writes restore the last confirmed profile value", async () => {
  const firstBackend = deferred();
  const secondBackend = deferred();
  const firstStarted = deferred();
  const secondStarted = deferred();
  let calls = 0;
  invokeBackend = () => {
    calls += 1;
    if (calls === 1) { firstStarted.resolve(); return firstBackend.promise; }
    secondStarted.resolve();
    return secondBackend.promise;
  };

  const first = useSettingsStore.getState().updateSetting("post_process_enabled", true, { throwOnError: true });
  const second = useSettingsStore.getState().updateSetting("post_process_enabled", false, { throwOnError: true });
  await firstStarted.promise;
  firstBackend.reject(new Error("first write failed"));
  await secondStarted.promise;
  secondBackend.reject(new Error("second write failed"));
  await Promise.allSettled([first, second]);

  expect(useSettingsStore.getState().settings?.transcription_profiles?.[0]?.llm_post_process_enabled)
    .toBe(false);
});

test("failed profile write restores the previous successful queued value", async () => {
  const firstBackend = deferred();
  const secondBackend = deferred();
  const firstStarted = deferred();
  const secondStarted = deferred();
  let calls = 0;
  invokeBackend = () => {
    calls += 1;
    if (calls === 1) { firstStarted.resolve(); return firstBackend.promise; }
    secondStarted.resolve();
    return secondBackend.promise;
  };

  const first = useSettingsStore.getState().updateSetting("post_process_enabled", true, { throwOnError: true });
  const second = useSettingsStore.getState().updateSetting("post_process_enabled", false, { throwOnError: true });
  await firstStarted.promise;
  firstBackend.resolve();
  await secondStarted.promise;
  secondBackend.reject(new Error("second write failed"));
  await Promise.allSettled([first, second]);

  expect(useSettingsStore.getState().settings?.transcription_profiles?.[0]?.llm_post_process_enabled)
    .toBe(true);
});

test("failed appearance save rejects without partial frontend changes and releases its busy state", async () => {
  invokeBackend = async () => { throw new Error("disk full"); };
  const original = useSettingsStore.getState().settings;
  await expect(useSettingsStore.getState().applyRecordingOverlayStyle(DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG))
    .rejects.toThrow("disk full");
  expect(useSettingsStore.getState().settings).toEqual(original);
  expect(useSettingsStore.getState().isUpdating.recording_overlay_appearance).toBe(false);
});

test("appearance and mode edits cannot interleave with an active appearance save", async () => {
  const backend = deferred();
  const started = deferred();
  const calls: string[] = [];
  invokeBackend = (command) => { calls.push(command); started.resolve(); return backend.promise; };
  const change = useSettingsStore.getState().applyRecordingOverlayStyle(DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG);
  await started.promise;
  const rejected = useSettingsStore.getState().applyRecordingOverlayStyle(DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG);
  await expect(rejected).rejects.toThrow("already in progress");
  for (const [key, value] of [["recording_overlay_width_px", 300], ["recording_overlay_custom_enabled", false]] as const) {
    await expect(useSettingsStore.getState().updateSetting(key, value, { throwOnError: true }))
      .rejects.toThrow("Wait for the overlay appearance update");
  }
  backend.resolve({ ...settings(), ...Object.fromEntries(
    RECORDING_OVERLAY_STYLE_SETTING_ENTRIES(DEFAULT_RECORDING_OVERLAY_STYLE_CONFIG),
  ) });
  await change;
  expect(calls).toEqual(["apply_recording_overlay_appearance"]);
});

test("Remote STT edits share the ordered settings persistence queue", async () => {
  const firstBackend = deferred();
  const secondBackend = deferred();
  const firstStarted = deferred();
  const secondStarted = deferred();
  const calls: string[] = [];
  useSettingsStore.setState({ refreshSettings: async () => {} });
  invokeBackend = (command) => {
    if (command === "change_remote_stt_base_url_setting") {
      calls.push(command);
      firstStarted.resolve();
      return firstBackend.promise;
    }
    if (command === "change_remote_stt_model_id_setting") {
      calls.push(command);
      secondStarted.resolve();
      return secondBackend.promise;
    }
    return Promise.resolve(undefined);
  };

  const baseUrl = useSettingsStore.getState().updateRemoteSttBaseUrl("https://example.test");
  const modelId = useSettingsStore.getState().updateRemoteSttModelId("model-v2");
  await firstStarted.promise;
  expect(calls).toEqual(["change_remote_stt_base_url_setting"]);
  firstBackend.resolve({ status: "ok" });
  await secondStarted.promise;
  expect(calls).toEqual([
    "change_remote_stt_base_url_setting",
    "change_remote_stt_model_id_setting",
  ]);
  secondBackend.resolve({ status: "ok" });
  await Promise.all([baseUrl, modelId]);
});

test("Remote STT refresh cannot erase a queued profile edit", async () => {
  const saved = settings();
  invokeBackend = async (command) => {
    if (command === "get_app_settings") return structuredClone(saved);
    if (command === "change_post_process_enabled_setting") {
      saved.transcription_profiles[0]!.llm_post_process_enabled = true;
    }
  };
  const store = useSettingsStore.getState();
  await Promise.all([
    store.updateRemoteSttModelId("model-v2"),
    store.updateSetting("post_process_enabled", true),
  ]);
  expect(useSettingsStore.getState().settings?.transcription_profiles[0]?.llm_post_process_enabled).toBe(true);
});

test("refresh started before an edit cannot undo the saved value", async () => {
  const started = deferred();
  const oldSnapshot = deferred();
  let width = 250;
  invokeBackend = async (command) => {
    if (command === "change_sidebar_width_setting") width = 300;
    if (command === "get_app_settings") {
      if (width === 250) {
        started.resolve();
        return oldSnapshot.promise;
      }
      return { ...settings(), sidebar_width: width };
    }
  };
  const store = useSettingsStore.getState();
  const refresh = store.refreshSettings();
  await started.promise;
  await store.updateSetting("sidebar_width", 300);
  oldSnapshot.resolve({ ...settings(), sidebar_width: 250 });
  await refresh;
  expect(useSettingsStore.getState().settings?.sidebar_width).toBe(300);
});

test("stored retention periods load as the values the UI uses", async () => {
  for (const [stored, ui] of [
    ["days3", "days_3"],
    ["weeks2", "weeks_2"],
    ["months3", "months_3"],
    ["never", "never"],
    ["preserve_limit", "preserve_limit"],
  ]) {
    invokeBackend = async () => ({ ...settings(), recording_retention_period: stored });
    await useSettingsStore.getState().refreshSettings();
    expect(useSettingsStore.getState().settings?.recording_retention_period as string).toBe(ui);
  }
});

test("late refresh cannot replace a newer profile selection", async () => {
  const started = deferred();
  const oldSnapshot = deferred();
  let reads = 0;
  invokeBackend = async () => {
    if (++reads === 1) {
      started.resolve();
      return oldSnapshot.promise;
    }
    return { ...settings(), active_profile_id: "profile-b" };
  };
  const store = useSettingsStore.getState();
  const refresh = store.refreshSettings();
  await started.promise;
  await store.refreshSettings();
  oldSnapshot.resolve(settings());
  await refresh;
  expect(useSettingsStore.getState().settings?.active_profile_id).toBe("profile-b");
});

test("failed Remote STT writes reject once and skip settings refresh", async () => {
  let refreshCalls = 0;
  useSettingsStore.setState({ refreshSettings: async () => { refreshCalls += 1; } });
  invokeBackend = async () => { throw "disk full"; };

  await expect(useSettingsStore.getState().updateRemoteSttModelId("model-v2"))
    .rejects.toThrow("disk full");

  expect(refreshCalls).toBe(0);
  expect(errorLog).toHaveBeenCalledTimes(1);
});

beforeEach(() => {
  invokeBackend = async () => undefined;
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: { __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => invokeBackend(command, args) } },
  });
  useSettingsStore.setState({ settings: settings(), isUpdating: {} });
  errorLog = spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  errorLog.mockRestore();
  useSettingsStore.setState(originalState, true);
  if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow);
  else Reflect.deleteProperty(globalThis, "window");
});

test("two failed provider switches restore the last saved provider", async () => {
  useSettingsStore.getState().setSettings({
    ...settings(), active_profile_id: "default", transcription_provider: "local",
  });
  const calls: unknown[] = [];
  invokeBackend = async (command, args) => {
    if (command === "change_transcription_provider_setting") calls.push(args.provider);
    throw "disk full";
  };
  const store = useSettingsStore.getState();
  const results = await Promise.allSettled([
    store.setTranscriptionProvider("remote_soniox"),
    store.setTranscriptionProvider("remote_deepgram"),
  ]);
  expect(results.map((result) => result.status)).toEqual(["rejected", "rejected"]);
  expect(calls).toEqual(["remote_soniox", "remote_deepgram"]);
  expect(useSettingsStore.getState().settings?.transcription_provider).toBe("local");
});

test("queued post-processing change stays attached to its original profile", async () => {
  const blocker = deferred();
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  invokeBackend = async (command, args) => {
    calls.push({ command, args });
    if (command === "change_sidebar_width_setting") await blocker.promise;
  };
  const first = useSettingsStore.getState().updateSetting("sidebar_width", 300);
  const change = useSettingsStore.getState().updateSetting("post_process_enabled", true);
  useSettingsStore.getState().setSettings({
    ...useSettingsStore.getState().settings!, active_profile_id: "profile-b",
  });
  blocker.resolve();
  await Promise.all([first, change]);
  expect(calls.find((call) => call.command === "change_post_process_enabled_setting")?.args)
    .toEqual({ enabled: true, profileId: "profile-a" });
  expect(useSettingsStore.getState().settings?.active_profile_id).toBe("profile-b");
});

test("failed profile write rolls back its target without changing the newly active profile", async () => {
  const backend = deferred();
  const started = deferred();
  invokeBackend = () => { started.resolve(); return backend.promise; };
  const change = useSettingsStore.getState().updateSetting("post_process_enabled", true);
  useSettingsStore.getState().setSettings({
    ...useSettingsStore.getState().settings!, active_profile_id: "profile-b",
  });
  await started.promise;
  backend.reject(new Error("disk full"));
  await change;
  const current = useSettingsStore.getState().settings!;
  expect(current.transcription_profiles!.map((profile) => profile.llm_post_process_enabled))
    .toEqual([false, true]);
  expect(current.active_profile_id).toBe("profile-b");
  expect(current.post_process_enabled).toBe(true);
  expect(useSettingsStore.getState().isUpdating.post_process_enabled).toBe(false);
});

test("rollback of a deleted profile does not change default-profile settings", async () => {
  const backend = deferred();
  const started = deferred();
  invokeBackend = () => { started.resolve(); return backend.promise; };
  const change = useSettingsStore.getState().updateSetting("post_process_enabled", true);
  useSettingsStore.getState().setSettings({
    ...useSettingsStore.getState().settings!,
    active_profile_id: "default",
    transcription_profiles: [],
  });
  await started.promise;
  backend.reject(new Error("profile removed"));
  await change;
  expect(useSettingsStore.getState().settings?.post_process_enabled).toBe(true);
  expect(useSettingsStore.getState().settings?.transcription_profiles).toEqual([]);
});

test("rejected shared shortcut edits restore confirmed settings and propagate one error", async () => {
  const store = useSettingsStore.getState();
  store.setSettings({ ...settings(), allow_shared_profile_shortcuts: true, push_to_talk: true, auto_shortcut_activation: false });
  let calls = 0;
  invokeBackend = async () => { calls++; throw "shared_shortcut_conflict"; };
  for (const key of ["allow_shared_profile_shortcuts", "push_to_talk", "auto_shortcut_activation"] as const) {
    const before = useSettingsStore.getState().settings?.[key];
    await expect(store.updateSetting(key, !before, { throwOnError: true })).rejects.toBeDefined();
    expect(useSettingsStore.getState().settings?.[key]).toBe(before);
  }
  await expect(store.resetBinding("transcribe_default")).rejects.toThrow("shared_shortcut_conflict");
  expect(calls).toBe(4);
});

test("failed saves of sensitive settings show the error and restore the value still in use", async () => {
  const toastError = spyOn(sessionToast, "error").mockImplementation(() => "toast");
  try {
    const store = useSettingsStore.getState();
    store.setSettings({
      ...settings(), voice_command_auto_run: true, elevenlabs_stt_zero_retention: false, history_limit: 50,
    });
    invokeBackend = async () => { throw "disk full"; };
    await store.updateSetting("voice_command_auto_run", false);
    await store.updateSetting("elevenlabs_stt_zero_retention", true);
    await store.updateSetting("history_limit", 5);
    const current = useSettingsStore.getState().settings;
    expect(current?.voice_command_auto_run).toBe(true);
    expect(current?.elevenlabs_stt_zero_retention).toBe(false);
    expect(current?.history_limit).toBe(50);
    expect(toastError.mock.calls).toEqual([["disk full"], ["disk full"], ["disk full"]]);

    // Callers that ask for the error display it themselves.
    await expect(store.updateSetting("history_limit", 5, { throwOnError: true })).rejects.toBeDefined();
    expect(toastError).toHaveBeenCalledTimes(3);
  } finally {
    toastError.mockRestore();
  }
});

test("failed AI Replace and Voice Command key and model saves reject and keep cached models", async () => {
  const store = useSettingsStore.getState();
  store.setPostProcessModelOptions("custom", ["model-a"]);
  const commands: string[] = [];
  invokeBackend = async (command) => { commands.push(command); throw "disk full"; };
  for (const save of [
    store.updateAiReplaceApiKey, store.updateAiReplaceModel,
    store.updateVoiceCommandApiKey, store.updateVoiceCommandModel,
  ]) {
    await expect(save("custom", "draft-value")).rejects.toThrow("disk full");
  }
  expect(commands).toEqual([
    "change_ai_replace_api_key_setting", "change_ai_replace_model_setting",
    "change_voice_command_api_key_setting", "change_voice_command_model_setting",
  ]);
  expect(useSettingsStore.getState().postProcessModelOptions.custom).toEqual(["model-a"]);
  expect(Object.values(useSettingsStore.getState().isUpdating)).not.toContain(true);
  expect(JSON.stringify(errorLog.mock.calls.map((call: unknown[]) => call.map(String)))).not.toContain("draft-value");
});

test("failed post-processing key and model saves reject and keep cached models", async () => {
  const store = useSettingsStore.getState();
  store.setPostProcessModelOptions("custom", ["model-a"]);
  const commands: string[] = [];
  invokeBackend = async (command) => { commands.push(command); throw "disk full"; };
  for (const save of [store.updatePostProcessApiKey, store.updatePostProcessModel]) {
    await expect(save("custom", "draft-value")).rejects.toThrow("disk full");
  }
  expect(commands).toEqual(["change_post_process_api_key_setting", "change_post_process_model_setting"]);
  expect(useSettingsStore.getState().postProcessModelOptions.custom).toEqual(["model-a"]);
  expect(Object.values(useSettingsStore.getState().isUpdating)).not.toContain(true);
  expect(JSON.stringify(errorLog.mock.calls.map((call: unknown[]) => call.map(String)))).not.toContain("draft-value");
});

test("failed LLM provider switches reject and restore the saved provider", async () => {
  const store = useSettingsStore.getState();
  const saved = {
    post_process_provider_id: "openai", ai_replace_provider_id: null, voice_command_provider_id: "groq",
  };
  store.setSettings({ ...settings(), ...saved });
  invokeBackend = async () => { throw "disk full"; };
  for (const select of [
    store.setPostProcessProvider, store.setAiReplaceProvider, store.setVoiceCommandProvider,
  ]) {
    await expect(select("custom")).rejects.toThrow("disk full");
  }
  expect(useSettingsStore.getState().settings).toMatchObject(saved);
  expect(Object.values(useSettingsStore.getState().isUpdating)).not.toContain(true);
});
