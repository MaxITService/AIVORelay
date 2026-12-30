import { afterAll, beforeAll, expect, spyOn, test } from "bun:test";
import { createInstance } from "i18next";
import { renderToStaticMarkup } from "react-dom/server";
import { I18nextProvider } from "react-i18next";
import de from "@/i18n/locales/de/translation.json";
import en from "@/i18n/locales/en/translation.json";
import ru from "@/i18n/locales/ru/translation.json";
import zh from "@/i18n/locales/zh/translation.json";
import { useBenchmarkStore } from "@/stores/benchmarkStore";

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
// Static rendering reads the store's initial state, so seed that object.
const initialState = useBenchmarkStore.getInitialState();
const { clips, results } = initialState;

let BenchmarkSettings: typeof import("./BenchmarkSettings").BenchmarkSettings;
let consoleError: ReturnType<typeof spyOn>;

beforeAll(async () => {
  // Static rendering warns about every layout effect; keep other errors visible.
  const report = console.error;
  consoleError = spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    if (!String(args[0]).includes("useLayoutEffect does nothing on the server")) report(...args);
  });
  Object.defineProperty(globalThis, "window", {
    configurable: true, writable: true,
    value: { __TAURI_OS_PLUGIN_INTERNALS__: { os_type: "windows" } },
  });
  ({ BenchmarkSettings } = await import("./BenchmarkSettings"));
  Object.assign(initialState, {
    clips: [{
      id: "clip", name: "First clip", durationSeconds: 2.5,
      sampleCount: 40_000, deviceName: "Microphone", recordedAtMs: 0,
    }],
    results: [{
      id: "run", clipId: "clip", clipName: "First clip", timestampMs: 0,
      label: "Run", profileName: null, providerLabel: "Local", modelLabel: "Model",
      isLive: false, text: "hello", rawText: null, llmPostProcessed: false,
      error: null, durationMs: 1234, clipDurationSeconds: 3.5,
      processedDurationSeconds: 3.5, settingsText: "",
    }],
  });
});

afterAll(() => {
  consoleError?.mockRestore();
  Object.assign(initialState, { clips, results });
  if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow);
  else Reflect.deleteProperty(globalThis, "window");
});

test.each([
  ["en", en, "2.5 sec", "3.5 sec", "1.23 sec"],
  ["ru", ru, "2,5 с", "3,5 с", "1,23 с"],
  ["de", de, "2,5 Sek.", "3,5 Sek.", "1,23 Sek."],
  ["zh", zh, "2.5秒", "3.5秒", "1.23秒"],
])("%s shows clip and run durations with its own seconds unit", async (lng, translation, saved, badge, run) => {
  const i18n = createInstance();
  await i18n.init({ lng, resources: { [lng]: { translation } } });

  const html = renderToStaticMarkup(
    <I18nextProvider i18n={i18n}><BenchmarkSettings /></I18nextProvider>,
  );
  const markup = html.replaceAll("<!-- -->", "").replace(/[\u00a0\u202f]/g, " ");

  expect(markup).toContain(`>${saved}</span>`);
  expect(markup).toContain(`>First clip · ${badge}</span>`);
  expect(markup).toContain(`>${run}</span>`);
});
