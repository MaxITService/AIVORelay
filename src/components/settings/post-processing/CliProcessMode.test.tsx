import { beforeAll, expect, test } from "bun:test";
import { createInstance } from "i18next";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { I18nextProvider } from "react-i18next";
import type { AppSettings } from "@/bindings";
import en from "@/i18n/locales/en/translation.json";
import type { CliOptions } from "@/lib/subscriptionCli";
import { useSettingsStore } from "@/stores/settingsStore";
import { LlmConfigSection } from "../PostProcessingSettingsApi/LlmConfigSection";
import { CliProcessMode } from "./CliProcessMode";

const i18n = createInstance();
const cli = en.settings.postProcessing.cli;

beforeAll(async () => {
  await i18n.init({ lng: "en", resources: { en: { translation: en } } });
});

function render(component: ReactNode) {
  return renderToStaticMarkup(<I18nextProvider i18n={i18n}>{component}</I18nextProvider>);
}

function attributes(html: string, selector: string, attribute: string) {
  const values: Array<string | null> = [];
  new HTMLRewriter().on(selector, {
    element(element) { values.push(element.getAttribute(attribute)); },
  }).transform(html);
  return values;
}

function expectInactiveMode(html: string, tooltip: string, minutes: string) {
  const group = '[role="group"][aria-disabled="true"][tabindex="0"]';
  const tooltipIds = attributes(html, `${group} [role="tooltip"]`, "id");
  expect(tooltipIds).toHaveLength(2);
  expect(tooltipIds.every(Boolean)).toBe(true);
  expect(attributes(html, group, "aria-describedby")).toEqual(tooltipIds);
  expect(html.split(tooltip)).toHaveLength(3);
  expect(attributes(html, `${group} input[role="combobox"][disabled]`, "role")).toEqual(["combobox"]);
  expect(attributes(html, `${group} input[type="number"][disabled]`, "value")).toEqual([minutes]);
}

test("inactive dictation mode explains why both saved controls are disabled", () => {
  const html = render(<CliProcessMode astra mode="idle_timeout" minutes="23" inactiveReason="stt" />);

  expectInactiveMode(html, cli.inactiveCodexStt, "23");
});

test("post-processing restores the saved Codex mode and timeout after switching providers", () => {
  const codex: CliOptions = {
    process_mode: "idle_timeout", idle_timeout_minutes: 37,
    path: null, profile: null, api_fallback: null,
  };
  const providers = [
    { value: "cli_codex", label: "Codex" },
    { value: "cli_claude", label: "Claude" },
  ];
  const renderProvider = (provider: (typeof providers)[number]) => render(<LlmConfigSection
    title="LLM post-processing" description="" apiKeyFeature="post_processing"
    state={{ selectedProviderId: provider.value, selectedProvider: { id: provider.value },
      providerOptions: providers, model: "default", modelOptions: [] }}
  />);

  // Server rendering reads Zustand's initial snapshot and Tauri's OS metadata.
  const snapshot = useSettingsStore.getInitialState();
  const previousSettings = snapshot.settings;
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    configurable: true, value: { __TAURI_OS_PLUGIN_INTERNALS__: { os_type: "windows" } },
  });
  snapshot.settings = {
    post_process_enabled: true,
    post_process_cli: { codex, claude: { ...codex, process_mode: "always" } },
  } as AppSettings;
  try {
    const active = renderProvider(providers[0]);
    const inactive = renderProvider(providers[1]);
    const restored = renderProvider(providers[0]);

    expectInactiveMode(inactive, cli.inactiveCodexPost, "37");
    expect(inactive).toContain(cli.modeAlways);
    expect(attributes(inactive, 'input[role="combobox"][disabled]', "role")).toEqual(["combobox"]);
    for (const html of [active, restored]) {
      expect(html).toContain(cli.modeIdleTimeout.replace("{{minutes}}", "37"));
      expect(html).not.toContain(cli.inactiveCodexPost);
      expect(attributes(html, 'input[role="combobox"][disabled]', "role")).toEqual([]);
      expect(attributes(html, 'input[type="number"]:not([disabled])', "value")).toEqual(["37"]);
    }
  } finally {
    snapshot.settings = previousSettings;
    if (previousWindow) Object.defineProperty(globalThis, "window", previousWindow);
    else Reflect.deleteProperty(globalThis, "window");
  }
});
