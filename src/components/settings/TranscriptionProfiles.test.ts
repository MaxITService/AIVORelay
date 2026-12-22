import { describe, expect, test } from "bun:test";
import type { ExtendedTranscriptionProfile } from "./ProfileSettingsForm";

import { cloneProfileSettings, llmPromptOverrideFromInput, profileSettingsPayload, profileUpdatePayload } from "./profileSettingsPayload";

const profile = (): ExtendedTranscriptionProfile => ({
  id: "saved", name: "Custom", language: "auto", translate_to_english: false,
  spoken_languages: ["ru", "en"], language_detection: "always", language_detection_window_secs: 5,
  push_to_talk: false, include_in_cycle: false, auto_shortcut_activation: false,
  preview_output_only_enabled: false, stt_prompt_override_enabled: false,
  astra_prompt_mode: "inherit", astra_prompt_id: null, astra_custom_prompt: "",
  gemini_neon_prompt: { mode: "preset", id: "neon_p", custom: "" },
  system_prompt: "", stt_model_selection_override: null,
  llm_post_process_enabled: false, llm_prompt_override: "", llm_model_override: "", llm_live_stream_insert: false,
  automatic_app_rules: ["editor.exe"], soniox_context_general_json: "",
  soniox_context_text: "", soniox_context_terms: ["AivoRelay"], soniox_language_hints_strict: null,
  gemini_language_code_override: "", gemini_custom_vocabulary_override: [], chinese_script: null,
  output_settings: { paste_method: null, clipboard_history_allowed: false,
    auto_submit: false, before_insert_key: "", before_insert_delay_ms: 0, check_active_window: null },
});

describe("profile clone and command payload", () => {
  test("JSON serialization retains explicit off, empty overrides, zero delays and per-field inheritance", () => {
    const payload = JSON.parse(JSON.stringify(profileSettingsPayload(profile())));
    expect(payload).toEqual({
      language: "auto", translateToEnglish: false, pushToTalk: false, includeInCycle: false,
      spokenLanguages: ["ru", "en"], languageDetection: "always", languageDetectionWindowSecs: 5,
      autoShortcutActivation: false, previewOutputOnlyEnabled: false, sttPromptOverrideEnabled: false,
      astraPromptMode: "inherit", astraPromptId: null, astraCustomPrompt: "",
      geminiNeonPrompt: { mode: "preset", id: "neon_p", custom: "" }, geminiHeliumPrompt: { mode: "inherit", id: null, custom: "" },
      automaticAppRules: ["editor.exe"], systemPrompt: "", sttModelSelectionOverride: null,
      llmSettings: { enabled: false, promptOverride: "", modelOverride: "", liveStreamInsert: false },
      sonioxContextGeneralJson: "", sonioxContextText: "", sonioxContextTerms: ["AivoRelay"],
      sonioxLanguageHintsStrict: null, geminiLanguageCodeOverride: "",
      geminiCustomVocabularyOverride: [], chineseScript: null,
      outputSettings: { paste_method: null, clipboard_history_allowed: false,
        auto_submit: false, before_insert_key: "", before_insert_delay_ms: 0, check_active_window: null },
    });
  });

  test("duplicate edits do not mutate the saved profile or its nested settings", () => {
    const source = { ...profile(), stt_model_selection_override: {
      provider: "local" as const, provider_preset: "", model_id: "model-a",
    }, gemini_custom_vocabulary_override: ["Original"] };
    const copy = cloneProfileSettings(source);
    expect(copy).not.toHaveProperty("id");
    expect(copy).not.toHaveProperty("name");
    expect(profileSettingsPayload({ ...source, ...copy })).toEqual(profileSettingsPayload(source));
    copy.automatic_app_rules!.push("browser.exe");
    copy.spoken_languages!.push("de");
    copy.soniox_context_terms!.push("Copy");
    copy.gemini_custom_vocabulary_override!.push("Copy");
    copy.stt_model_selection_override!.model_id = "model-b";
    copy.output_settings!.auto_submit = true;
    copy.gemini_neon_prompt!.id = "other";
    expect(source).toEqual({ ...profile(), stt_model_selection_override: {
      provider: "local", provider_preset: "", model_id: "model-a",
    }, gemini_custom_vocabulary_override: ["Original"] });
  });

  test("a blank profile LLM prompt is saved as inherited, not as an empty custom prompt", () => {
    for (const blank of ["", "  ", "\n\t "]) expect(llmPromptOverrideFromInput(blank)).toBeNull();
    expect(llmPromptOverrideFromInput(null)).toBeNull();
    expect(llmPromptOverrideFromInput("  Fix grammar.\n")).toBe("  Fix grammar.\n");
  });

  test("Default clone and payload retain nullable STT/LLM inheritance", () => {
    const source = { ...profile(), id: "default", llm_prompt_override: null, llm_model_override: null };
    const copy = { ...source, ...cloneProfileSettings(source), id: "new", name: "Default copy", include_in_cycle: true };
    const payload = JSON.parse(JSON.stringify(profileSettingsPayload(copy)));
    expect(payload.sttModelSelectionOverride).toBeNull();
    expect(payload.llmSettings).toEqual({ enabled: false, promptOverride: null, modelOverride: null, liveStreamInsert: false });
    expect(payload.sonioxLanguageHintsStrict).toBeNull();
    expect(payload.outputSettings).toEqual(source.output_settings);
    expect(payload.includeInCycle).toBe(true);
  });

  test("Preview toggle update keeps the profile's model and Gemini overrides", () => {
    const override = { provider: "local" as const, provider_preset: "", model_id: "model-a" };
    const source = { ...profile(), stt_model_selection_override: override,
      gemini_language_code_override: "de", gemini_custom_vocabulary_override: ["AivoRelay"] };
    const payload = profileUpdatePayload(source, { preview_output_only_enabled: true });
    const { chineseScript: _c, outputSettings: _o, ...expected } = profileSettingsPayload(source);
    expect(payload).toEqual({ id: "saved", name: "Custom", ...expected, previewOutputOnlyEnabled: true });
    expect(source.preview_output_only_enabled).toBe(false);
  });

  test("live LLM answer insertion is sent with the profile's LLM settings", () => {
    const payload = profileUpdatePayload(profile(), { llm_live_stream_insert: true });
    expect(payload.llmSettings).toEqual({ enabled: false, promptOverride: "", modelOverride: "", liveStreamInsert: true });
    // Without a value the command keeps the stored choice instead of turning it off.
    const { llm_live_stream_insert: _live, ...withoutLive } = profile();
    const inherited = JSON.parse(JSON.stringify(profileSettingsPayload(withoutLive as ExtendedTranscriptionProfile)));
    expect(inherited.llmSettings.liveStreamInsert).toBeNull();
  });

  test("Astra prompt modes survive payload updates, cloning, and reset to inherit", () => {
    const presetProfile: ExtendedTranscriptionProfile = {
      ...profile(),
      stt_prompt_override_enabled: true,
      system_prompt: "Whisper hint",
      astra_prompt_mode: "preset",
      astra_prompt_id: "astra_prompt_7",
      astra_custom_prompt: "Saved draft",
    };
    const cloned = cloneProfileSettings(presetProfile);
    expect(cloned.astra_prompt_mode).toBe("preset");
    expect(cloned.astra_prompt_id).toBe("astra_prompt_7");
    expect(cloned.astra_custom_prompt).toBe("Saved draft");

    // Editing an unrelated field keeps both generic STT and Astra prompt overrides intact.
    const updatePayload = profileUpdatePayload(presetProfile, { push_to_talk: true });
    expect(updatePayload.sttPromptOverrideEnabled).toBe(true);
    expect(updatePayload.systemPrompt).toBe("Whisper hint");
    expect(updatePayload.astraPromptMode).toBe("preset");
    expect(updatePayload.astraPromptId).toBe("astra_prompt_7");
    expect(updatePayload.astraCustomPrompt).toBe("Saved draft");

    // Resetting back to global clears Astra override without touching generic STT prompt.
    const resetPayload = profileUpdatePayload(presetProfile, {
      astra_prompt_mode: "inherit",
      astra_prompt_id: null,
      astra_custom_prompt: "",
    });
    expect(resetPayload.astraPromptMode).toBe("inherit");
    expect(resetPayload.astraPromptId).toBeNull();
    expect(resetPayload.astraCustomPrompt).toBe("");
    expect(resetPayload.sttPromptOverrideEnabled).toBe(true);
    expect(resetPayload.systemPrompt).toBe("Whisper hint");
  });
});
