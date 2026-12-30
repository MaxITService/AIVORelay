import { afterAll, beforeAll, expect, spyOn, test } from "bun:test";
import { createInstance } from "i18next";
import en from "@/i18n/locales/en/translation.json";
import { sessionToast } from "@/lib/sessionToast";
import { elements, hookHost } from "@/test-utils/hookHost";

const i18n = createInstance();
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const commandsRun: string[] = [];
let countRemoved: (args: unknown) => Promise<number>;
const tauriInternals = {
  invoke: async (command: string, args?: unknown) => {
    commandsRun.push(command);
    if (command === "count_history_entries_removed_by_retention") return countRemoved(args);
    if (command === "get_history_entries") return { entries: [], has_more: false };
    if (command === "delete_all_history_entries") {
      throw JSON.stringify({
        deleted_count: 1, remaining_count: 2,
        failures: [{ file_name: "a.wav", reason: "file_in_use", processes: [] }],
      });
    }
    throw new Error(`Unexpected command ${command}`);
  },
};

let HistorySettings: typeof import("./HistorySettings").HistorySettings;
let HistoryConfigurationSection: typeof import("./HistorySettings").HistoryConfigurationSection;
let useSettingsStore: typeof import("@/stores/settingsStore").useSettingsStore;
let toastError: ReturnType<typeof spyOn>;
let consoleError: ReturnType<typeof spyOn>;

beforeAll(async () => {
  await i18n.init({ lng: "en", resources: { en: { translation: en } } });
  Object.defineProperty(globalThis, "window", {
    configurable: true, writable: true,
    value: { __TAURI_INTERNALS__: tauriInternals, __TAURI_OS_PLUGIN_INTERNALS__: { os_type: "windows" } },
  });
  ({ HistorySettings, HistoryConfigurationSection } = await import("./HistorySettings"));
  ({ useSettingsStore } = await import("@/stores/settingsStore"));
  toastError = spyOn(sessionToast, "error").mockImplementation((() => "") as never);
  consoleError = spyOn(console, "error").mockImplementation(() => {});
});

afterAll(() => {
  toastError?.mockRestore();
  consoleError?.mockRestore();
  if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow);
  else Reflect.deleteProperty(globalThis, "window");
});

const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));
const deletions = () => commandsRun.filter((command) => command === "delete_all_history_entries").length;

test("retrying a failed Delete All asks for confirmation again before deleting", async () => {
  const host = hookHost(HistorySettings as () => any, {}, i18n);
  const find = (prop: string) => elements(host.render()).find((element) => prop in element.props)!;
  const modal = () => find("onConfirm").props;
  const confirm = async () => {
    modal().onConfirm();
    modal().onClose();
    await settle();
  };

  find("onDeleteAll").props.onDeleteAll();
  expect(modal().isOpen).toBe(true);
  await confirm();
  expect(deletions()).toBe(1);
  expect(modal().isOpen).toBe(false);
  const retry = (toastError.mock.calls[0][1] as { action: { label: string; onClick: () => void } }).action;
  expect(retry.label).toBe(i18n.t("settings.history.deleteFailure.retryAction"));

  retry.onClick();
  await settle();
  // Recordings added since the first confirmation must not be deleted unasked.
  expect(deletions()).toBe(1);
  expect(modal().isOpen).toBe(true);

  await confirm();
  expect(deletions()).toBe(2);
});

const retentionSection = () => {
  const previous = useSettingsStore.getState();
  const applied: unknown[][] = [];
  useSettingsStore.setState({
    settings: { history_limit: 100, recording_retention_period: "preserve_limit" } as never,
    updateSetting: (async (...args: unknown[]) => { applied.push(args); }) as never,
  });
  const host = hookHost(HistoryConfigurationSection as () => any, {}, i18n);
  const find = (prop: string) =>
    elements(host.render()).filter((element) => prop in element.props).map((element) => element.props);
  return {
    applied,
    setLimit: (value: number) => find("onChange")[0].onChange(value),
    setPeriod: (value: string) => find("onChange")[1].onChange(value),
    modal: () => find("onConfirm")[0],
    restore: () => useSettingsStore.setState(previous, true),
  };
};

test("a retention change that deletes entries is applied only after confirmation", async () => {
  const section = retentionSection();
  try {
    const counted: unknown[] = [];
    countRemoved = async (args) => { counted.push(args); return 3; };

    section.setLimit(5);
    await settle();
    expect(section.modal().isOpen).toBe(true);
    expect(section.modal().message).toContain("3");
    section.modal().onClose();
    expect(section.modal().isOpen).toBe(false);
    expect(section.applied).toEqual([]);

    section.setPeriod("days_3");
    await settle();
    section.modal().onConfirm();
    section.modal().onClose();
    expect(section.applied).toEqual([["recording_retention_period", "days_3"]]);
    expect(counted).toEqual([{ limit: 5, period: null }, { limit: null, period: "days_3" }]);
  } finally {
    section.restore();
  }
});

test("a retention change that deletes nothing is applied without a dialog", async () => {
  const section = retentionSection();
  try {
    countRemoved = async () => 0;
    section.setLimit(200);
    await settle();
    expect(section.modal().isOpen).toBe(false);
    expect(section.applied).toEqual([["history_limit", 200]]);
  } finally {
    section.restore();
  }
});

test("a retention change is not applied when the entries cannot be counted", async () => {
  const section = retentionSection();
  try {
    countRemoved = async () => { throw "database is locked"; };
    section.setLimit(5);
    await settle();
    expect(section.modal().isOpen).toBe(false);
    expect(section.applied).toEqual([]);
    expect(toastError.mock.calls.at(-1)?.[0]).toBe(i18n.t("settings.history.retentionConfirm.checkError"));
  } finally {
    section.restore();
  }
});
