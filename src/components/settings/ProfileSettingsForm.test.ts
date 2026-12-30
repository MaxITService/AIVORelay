import { afterAll, beforeAll, beforeEach, expect, spyOn, test } from "bun:test";
import { createInstance } from "i18next";
import en from "@/i18n/locales/en/translation.json";
import { sessionToast } from "@/lib/sessionToast";
import { elements, hookHost, textOf } from "@/test-utils/hookHost";
import type { ExtendedTranscriptionProfile, ProfileSettingsFormProps } from "./ProfileSettingsForm";

const i18n = createInstance();
const llm = "settings.transcriptionProfiles.llmPostProcessing";
const GLOBAL_PROMPT = "Global prompt";
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");

let ProfileSettingsForm: (props: ProfileSettingsFormProps) => any;
let toastError: ReturnType<typeof spyOn>;
let consoleError: ReturnType<typeof spyOn>;
let profileNumber = 0;

beforeAll(async () => {
  await i18n.init({ lng: "en", resources: { en: { translation: en } } });
  Object.defineProperty(globalThis, "window", {
    configurable: true, writable: true,
    value: { __TAURI_OS_PLUGIN_INTERNALS__: { os_type: "windows" } },
  });
  ProfileSettingsForm = (await import("./ProfileSettingsForm")).default as typeof ProfileSettingsForm;
});

beforeEach(() => {
  toastError?.mockRestore();
  consoleError?.mockRestore();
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

/** A saved profile with a custom LLM prompt and a backend that answers when told to. */
function openProfile() {
  // Prompt drafts are kept per profile id across mounts, so each test needs its own.
  const profile = {
    id: `prompt-reset-${++profileNumber}`, name: "Custom", language: "auto",
    llm_post_process_enabled: true, llm_prompt_override: "Saved prompt",
    push_to_talk: false, include_in_cycle: false, translate_to_english: false,
  } as ExtendedTranscriptionProfile;
  const saves: Array<{ prompt: unknown; succeed: () => void; fail: () => void }> = [];
  const host = hookHost(ProfileSettingsForm, {
    profile,
    scope: "saved",
    settings: null,
    onCommit: (patch) => new Promise<void>((succeed, reject) => {
      saves.push({
        prompt: patch.llm_prompt_override,
        succeed: () => succeed(),
        fail: () => reject(new Error("disk full")),
      });
    }),
    llmModelOptions: [], llmModelSortKey: "models", globalLlmModel: "model",
    onRefreshModels: () => {}, isFetchingModels: false,
    defaultLlmPrompt: GLOBAL_PROMPT, llmPromptSourceOptions: [],
    globalSonioxLanguageHintsStrict: false, globalGeminiLanguageCode: "auto",
    globalGeminiVocabulary: [], localSttModels: [],
    globalSttModelSelection: { provider: "local", provider_preset: "", model_id: "" },
    automaticAppProfilesEnabled: false,
  }, i18n);
  const prompt = () => elements(host.render()).find((element) =>
    element.type === "textarea" && element.props.placeholder === i18n.t(`${llm}.promptPlaceholder`))!;
  const resetButton = () => elements(host.render()).find((element) =>
    element.type === "button" && textOf(element).includes(i18n.t(`${llm}.resetToGlobal`)));

  return {
    saves,
    prompt,
    resetButton,
    edit(text: string) {
      prompt().props.onChange({ target: { value: text } });
      prompt().props.onBlur({ target: { value: text } });
    },
    reset() {
      resetButton()!.props.onClick();
    },
  };
}

test("resetting the profile prompt waits for the save in progress, then clears the override", async () => {
  const form = openProfile();
  form.edit("Edited prompt");
  await settle();
  form.reset();
  await settle();

  // A reset that skips the queue could be overwritten by the older save.
  expect(form.saves.map((save) => save.prompt)).toEqual(["Edited prompt"]);
  form.saves[0].succeed();
  await settle();
  expect(form.saves.map((save) => save.prompt)).toEqual(["Edited prompt", null]);
  form.saves[1].succeed();
  await settle();

  expect(form.prompt().props.value).toBe(GLOBAL_PROMPT);
  expect(form.resetButton()).toBeUndefined();
  expect(toastError).not.toHaveBeenCalled();
});

test("a failed prompt reset restores the saved prompt and reports the error", async () => {
  const form = openProfile();
  expect(form.prompt().props.value).toBe("Saved prompt");

  form.reset();
  await settle();
  expect(form.saves.map((save) => save.prompt)).toEqual([null]);
  expect(form.prompt().props.value).toBe(GLOBAL_PROMPT);
  form.saves[0].fail();
  await settle();

  expect(form.prompt().props.value).toBe("Saved prompt");
  expect(form.resetButton()).toBeDefined();
  expect(toastError).toHaveBeenCalledWith(
    i18n.t(`${llm}.promptSaveFailed`, "Could not save the profile LLM prompt."),
    { description: "disk full" },
  );
});
