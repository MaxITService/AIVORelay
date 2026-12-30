import { afterAll, beforeAll, expect, spyOn, test } from "bun:test";
import { createInstance } from "i18next";
import en from "@/i18n/locales/en/translation.json";
import { sessionToast } from "@/lib/sessionToast";
import { elements, hookHost } from "@/test-utils/hookHost";

const i18n = createInstance();
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const commandsRun: string[] = [];
const tauriInternals = {
  invoke: async (command: string) => {
    commandsRun.push(command);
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
let toastError: ReturnType<typeof spyOn>;
let consoleError: ReturnType<typeof spyOn>;

beforeAll(async () => {
  await i18n.init({ lng: "en", resources: { en: { translation: en } } });
  Object.defineProperty(globalThis, "window", {
    configurable: true, writable: true,
    value: { __TAURI_INTERNALS__: tauriInternals, __TAURI_OS_PLUGIN_INTERNALS__: { os_type: "windows" } },
  });
  ({ HistorySettings } = await import("./HistorySettings"));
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
