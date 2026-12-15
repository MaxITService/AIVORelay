import { describe, expect, it } from "bun:test";
import type { LLMPrompt } from "@/bindings";
import {
  ASTRA_DEFAULT_PROMPT_ID,
  resolveGlobalAstraPrompt,
  resolveProfileAstraPromptState,
} from "./astraPrompt";

const prompts = (): LLMPrompt[] => [
  { id: ASTRA_DEFAULT_PROMPT_ID, name: "Default", prompt: "Built-in Astra prompt" },
  { id: "global_p", name: "Global Choice", prompt: "Global Astra prompt" },
  { id: "saved_p", name: "Meeting Notes", prompt: "Saved meeting prompt v1" },
];

describe("Astra profile prompt resolution", () => {
  it("inherits global Astra prompt by default and tracks global selection changes", () => {
    const list = prompts();
    const state = resolveProfileAstraPromptState({}, list, "global_p");
    expect(state.mode).toBe("inherit");
    expect(state.fallbackReason).toBeNull();
    expect(state.isOverrideActive).toBe(false);
    expect(state.globalPrompt?.id).toBe("global_p");
    expect(state.effectivePromptText).toBe("Global Astra prompt");

    const afterGlobalChange = resolveProfileAstraPromptState(
      { astra_prompt_mode: "inherit" },
      list,
      ASTRA_DEFAULT_PROMPT_ID,
    );
    expect(afterGlobalChange.effectivePromptText).toBe("Built-in Astra prompt");
  });

  it("resolves saved preset by stable ID and reflects edits and renames", () => {
    const list = prompts();
    const initial = resolveProfileAstraPromptState(
      { astra_prompt_mode: "preset", astra_prompt_id: "saved_p" },
      list,
      "global_p",
    );
    expect(initial.isOverrideActive).toBe(true);
    expect(initial.fallbackReason).toBeNull();
    expect(initial.selectedPreset?.name).toBe("Meeting Notes");
    expect(initial.effectivePromptText).toBe("Saved meeting prompt v1");

    list[2] = { id: "saved_p", name: "Renamed Meeting", prompt: "Saved meeting prompt v2" };
    const updated = resolveProfileAstraPromptState(
      { astra_prompt_mode: "preset", astra_prompt_id: "saved_p" },
      list,
      "global_p",
    );
    expect(updated.selectedPreset?.name).toBe("Renamed Meeting");
    expect(updated.effectivePromptText).toBe("Saved meeting prompt v2");
  });

  it("falls back safely to global when a preset is deleted, unset, or empty", () => {
    const list = prompts();

    const deleted = resolveProfileAstraPromptState(
      { astra_prompt_mode: "preset", astra_prompt_id: "removed_id" },
      list,
      "global_p",
    );
    expect(deleted.fallbackReason).toBe("missing_preset");
    expect(deleted.isOverrideActive).toBe(false);
    expect(deleted.selectedPreset).toBeNull();
    expect(deleted.effectivePromptText).toBe("Global Astra prompt");

    const unset = resolveProfileAstraPromptState(
      { astra_prompt_mode: "preset", astra_prompt_id: "   " },
      list,
      "global_p",
    );
    expect(unset.fallbackReason).toBe("missing_preset");
    expect(unset.effectivePromptText).toBe("Global Astra prompt");

    list[2] = { id: "saved_p", name: "Empty Preset", prompt: "  \n\t " };
    const empty = resolveProfileAstraPromptState(
      { astra_prompt_mode: "preset", astra_prompt_id: "saved_p" },
      list,
      "global_p",
    );
    expect(empty.fallbackReason).toBe("empty_preset");
    expect(empty.isOverrideActive).toBe(false);
    expect(empty.selectedPreset?.id).toBe("saved_p");
    expect(empty.effectivePromptText).toBe("Global Astra prompt");
  });

  it("supports profile-local custom text and falls back to global when blank", () => {
    const list = prompts();

    const custom = resolveProfileAstraPromptState(
      { astra_prompt_mode: "custom", astra_custom_prompt: "Custom Astra instructions" },
      list,
      "global_p",
    );
    expect(custom.mode).toBe("custom");
    expect(custom.fallbackReason).toBeNull();
    expect(custom.isOverrideActive).toBe(true);
    expect(custom.effectivePromptText).toBe("Custom Astra instructions");

    const blank = resolveProfileAstraPromptState(
      { astra_prompt_mode: "custom", astra_custom_prompt: "   \n " },
      list,
      "global_p",
    );
    expect(blank.fallbackReason).toBe("blank_custom");
    expect(blank.isOverrideActive).toBe(false);
    expect(blank.effectivePromptText).toBe("Global Astra prompt");
  });

  it("reports fallback to built-in default when global selection is missing or blank", () => {
    const list = prompts();
    const missing = resolveGlobalAstraPrompt(list, "deleted_global");
    expect(missing.fallbackToDefault).toBe(true);
    expect(missing.effectivePrompt?.id).toBe(ASTRA_DEFAULT_PROMPT_ID);

    list[1] = { id: "global_p", name: "Blank Global", prompt: "   " };
    const blank = resolveGlobalAstraPrompt(list, "global_p");
    expect(blank.fallbackToDefault).toBe(true);
    expect(blank.effectivePrompt?.id).toBe(ASTRA_DEFAULT_PROMPT_ID);
  });
});
