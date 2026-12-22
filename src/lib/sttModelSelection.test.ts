import { describe, expect, it } from "bun:test";
import type { SttModelSelection } from "./sttModelSelection";
import { ASTRA_ROUTES } from "./remoteApiModels";
import {
  globalSttSelection,
  isAstraSelection,
  isElevenLabsFileSelection,
  isElevenLabsLiveSelection,
  isElevenLabsSelection,
  isGeminiLlmSelection,
  legacyLiveSttSelection,
  STT_MODEL_IDS,
  sttCatalog,
  sttModelDropdownOptions,
  sttModelCapabilities,
  sttProviderId,
  sttSelectionKey,
  sttSupports,
} from "./sttModelSelection";

describe("workflow-specific STT model menus", () => {
  it("keeps Live Monitor limited to technically compatible live models", () => {
    const options = sttCatalog("live", []);

    expect(options.map(option => option.id)).toEqual([
      "soniox:stt-rt-v6",
      "deepgram:nova-3",
      "vercel:google/gemini-3.5-transcribe-live",
      "google:gemini-3.5-transcribe-live",
      "reson8:rumble-2",
      "elevenlabs:scribe_v3_live",
    ]);
    expect(options.every(option => option.capabilities.workflows.includes("live"))).toBe(true);
    expect(options.some(option => option.selection.provider === "local")).toBe(false);
  });

  it("keeps Transcribe File file-compatible and exposes route-specific Gemini controls", () => {
    const localModel = {
      id: "local-test-model",
      name: "Local Test Model",
    } as Parameters<typeof sttCatalog>[1][number];
    const optionIds = sttCatalog("file", [localModel]).map(option => option.id);

    expect(optionIds).toContain("local:local-test-model");
    expect(optionIds).toContain("soniox:stt-async-v6");
    expect(optionIds).toContain("vercel:google/gemini-3.5-transcribe");
    expect(optionIds).toContain("google:gemini-3.5-transcribe");
    expect(optionIds).toContain("elevenlabs:scribe_v3");
    expect(optionIds).not.toContain("elevenlabs:scribe_v3_live");
    expect(optionIds.some(id => id.includes("transcribe-live"))).toBe(false);

    const googleGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "google",
      model_id: "gemini-3.5-transcribe",
    };
    const vercelGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "vercel",
      model_id: "google/gemini-3.5-transcribe",
    };
    const liveGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "vercel",
      model_id: "google/gemini-3.5-transcribe-live",
    };

    expect(sttSupports(googleGemini, "diarization", "file")).toBe(true);
    expect(sttSupports(vercelGemini, "diarization", "file")).toBe(false);
    expect(sttSupports(liveGemini, "languageHints", "live")).toBe(true);
    expect(sttSupports(liveGemini, "vocabulary", "live")).toBe(true);
    expect(sttModelCapabilities(liveGemini).workflows).not.toContain("file");
  });

  it("keeps unprepared compatible models selectable and explains their warning", () => {
    const catalog = sttCatalog("file", []);
    const unprepared = catalog.find(option => option.id === "google:gemini-3.5-transcribe")!;
    const reason = "API key is missing";
    const options = sttModelDropdownOptions(
      catalog,
      new Map([[sttSelectionKey(unprepared.selection), reason]]),
    );

    expect(options).toHaveLength(catalog.length);
    expect(options.find(option => option.value === sttSelectionKey(unprepared.selection))).toEqual({
      value: sttSelectionKey(unprepared.selection),
      label: `⚠ ${unprepared.modelLabel}`,
      sortLabel: unprepared.modelLabel,
      className: "text-red-400",
      title: reason,
    });
    expect(
      options
        .find(option => option.value !== sttSelectionKey(unprepared.selection))
        ?.label.startsWith("⚠ "),
    ).toBe(false);
  });
});

describe("STT selection compatibility", () => {
  it("builds Dictation from the live and file catalogs without duplicate selections", () => {
    const localModel = {
      id: "local-test-model",
      name: "Local Test Model",
    } as Parameters<typeof sttCatalog>[1][number];
    const catalog = sttCatalog("dictation", [localModel]);
    const selectionKeys = catalog.map(option =>
      sttSelectionKey(option.selection),
    );

    expect(catalog[0].id).toBe("local:local-test-model");
    expect(catalog.map(option => option.id)).toContain("soniox:stt-rt-v6");
    expect(catalog.map(option => option.id)).toContain("soniox:stt-async-v6");
    expect(catalog.map(option => option.id)).toContain("deepgram:nova-3");
    expect(catalog.map(option => option.id)).toContain("elevenlabs:scribe_v3_live");
    expect(catalog.map(option => option.id)).toContain("elevenlabs:scribe_v3");
    expect(new Set(selectionKeys).size).toBe(selectionKeys.length);
  });

  it("restores the saved global provider and applies safe defaults for incomplete settings", () => {
    expect(globalSttSelection(undefined)).toEqual({
      provider: "local",
      model_id: "",
      provider_preset: "",
    });
    expect(
      globalSttSelection({
        transcription_provider: "remote_soniox",
        soniox_model: "stt-async-v6",
      } as Parameters<typeof globalSttSelection>[0]),
    ).toEqual({
      provider: "remote_soniox",
      model_id: "stt-async-v6",
      provider_preset: "",
    });
    expect(
      globalSttSelection({
        transcription_provider: "remote_openai_compatible",
        remote_stt: {},
      } as Parameters<typeof globalSttSelection>[0]),
    ).toEqual({
      provider: "remote_openai_compatible",
      model_id: "whisper-large-v3-turbo",
      provider_preset: "groq",
    });
    expect(
      globalSttSelection({
        transcription_provider: "remote_openai_compatible",
        remote_stt: { provider_preset: "elevenlabs", model_id: "" },
      } as Parameters<typeof globalSttSelection>[0]),
    ).toEqual({
      provider: "remote_openai_compatible",
      model_id: "scribe_v3_live",
      provider_preset: "elevenlabs",
    });
  });

  it("keeps a compatible legacy Gemini live selection without silently switching batch models to Soniox", () => {
    const liveSettings = {
      live_sound_transcription_provider: "remote_openai_compatible",
      remote_stt: {
        provider_preset: "google",
        model_id: "gemini-3.5-transcribe-live",
      },
    } as Parameters<typeof legacyLiveSttSelection>[0];
    const fileSettings = {
      live_sound_transcription_provider: "remote_openai_compatible",
      remote_stt: {
        provider_preset: "google",
        model_id: "gemini-3.5-transcribe",
      },
    } as Parameters<typeof legacyLiveSttSelection>[0];

    expect(legacyLiveSttSelection(liveSettings)).toEqual({
      provider: "remote_openai_compatible",
      model_id: "gemini-3.5-transcribe-live",
      provider_preset: "google",
    });
    expect(legacyLiveSttSelection(fileSettings)).toBeNull();
  });

  it("grants Gemini capabilities only to exact backend-supported preset and model pairs", () => {
    const googleGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "google",
      model_id: "gemini-3.5-transcribe",
    };
    const customGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "custom",
      model_id: "gemini-3.5-transcribe",
    };
    const suffixedLiveGemini: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "google",
      model_id: "gemini-3.5-transcribe-live-custom",
    };

    expect(sttSupports(googleGemini, "diarization", "file")).toBe(true);
    expect(sttSupports(googleGemini, "vocabulary", "dictation")).toBe(true);
    expect(sttSupports(customGemini, "diarization", "file")).toBe(false);
    expect(sttSupports(customGemini, "vocabulary", "dictation")).toBe(false);
    expect(sttSupports(customGemini, "languageHints", "file")).toBe(true);
    expect(sttModelCapabilities(suffixedLiveGemini).workflows).not.toContain("live");
  });

  it("exposes Reson8 rumble-2 across dictation, file, and live without custom endpoint leakage", () => {
    const reson8: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "reson8",
      model_id: "rumble-2",
    };
    const customRumble: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "custom",
      model_id: "rumble-2",
    };

    expect(sttModelCapabilities(reson8).workflows).toEqual(["dictation", "file", "live"]);
    expect(sttSupports(reson8, "languageHints", "live")).toBe(true);
    expect(sttSupports(reson8, "diarization", "file")).toBe(false);
    expect(sttSupports(reson8, "timestamps", "file")).toBe(false);
    expect(sttModelCapabilities(customRumble).workflows).not.toContain("live");
  });

  it("scopes ElevenLabs scribe_v3_live and explicit scribe_v3 capabilities and live eligibility", () => {
    const elevenLive: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "elevenlabs",
      model_id: STT_MODEL_IDS.elevenlabsScribeV3Live,
    };
    const elevenFile: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "elevenlabs",
      model_id: STT_MODEL_IDS.elevenlabsScribeV3,
    };
    const customEleven: SttModelSelection = {
      provider: "remote_openai_compatible",
      provider_preset: "custom",
      model_id: STT_MODEL_IDS.elevenlabsScribeV3Live,
    };

    expect(isElevenLabsLiveSelection(elevenLive)).toBe(true);
    expect(isElevenLabsFileSelection(elevenLive)).toBe(false);
    expect(isElevenLabsSelection(elevenLive)).toBe(true);
    expect(isElevenLabsLiveSelection(elevenFile)).toBe(false);
    expect(isElevenLabsFileSelection(elevenFile)).toBe(true);
    expect(isElevenLabsSelection(elevenFile)).toBe(true);
    expect(isElevenLabsSelection(customEleven)).toBe(false);
    expect(sttProviderId(elevenLive)).toBe("elevenlabs");

    expect(sttModelCapabilities(elevenLive)).toEqual({
      workflows: ["dictation", "file", "live"],
      diarization: ["live"],
      languageHints: ["dictation", "file", "live"],
      vocabulary: ["dictation", "file", "live"],
      chunking: [],
      timestamps: ["file"],
    });

    expect(sttModelCapabilities(elevenFile)).toEqual({
      workflows: ["dictation", "file"],
      diarization: [],
      languageHints: ["dictation", "file"],
      vocabulary: ["dictation", "file"],
      chunking: [],
      timestamps: ["file"],
    });
    expect(sttModelCapabilities(elevenFile).workflows).not.toContain("live");
    expect(sttModelCapabilities(customEleven).workflows).not.toContain("live");

    expect(
      legacyLiveSttSelection({
        live_sound_transcription_provider: "remote_openai_compatible",
        remote_stt: {
          provider_preset: "elevenlabs",
          model_id: "scribe_v3_live",
        },
      } as Parameters<typeof legacyLiveSttSelection>[0]),
    ).toEqual(elevenLive);

    expect(
      legacyLiveSttSelection({
        live_sound_transcription_provider: "remote_openai_compatible",
        remote_stt: {
          provider_preset: "elevenlabs",
          model_id: "scribe_v3",
        },
      } as Parameters<typeof legacyLiveSttSelection>[0]),
    ).toBeNull();
  });
});

describe("Astra STT catalog and selection", () => {
  const astraSelections = [
    { provider: "remote_openai_compatible", provider_preset: "codex", model_id: "gpt-6.3-astra" },
    { provider: "remote_openai_compatible", provider_preset: "openai", model_id: "gpt-6.3-astra" },
    { provider: "remote_openai_compatible", provider_preset: "openrouter", model_id: "openai/gpt-6.3-astra" },
  ] as const satisfies readonly SttModelSelection[];
  const astraKeys = astraSelections.map(sttSelectionKey);

  it("lists the three exact pairs for dictation and file but not live", () => {
    for (const workflow of ["dictation", "file"] as const) {
      const keys = sttCatalog(workflow, []).map(option => sttSelectionKey(option.selection));
      for (const key of astraKeys) {
        expect(keys.filter(candidate => candidate === key)).toHaveLength(1);
      }
    }
    const liveKeys = sttCatalog("live", []).map(option => sttSelectionKey(option.selection));
    for (const key of astraKeys) {
      expect(liveKeys).not.toContain(key);
    }
  });

  it("builds the same selection for global settings and profile choices", () => {
    for (const selection of astraSelections) {
      expect(
        globalSttSelection({
          transcription_provider: "remote_openai_compatible",
          remote_stt: {
            provider_preset: selection.provider_preset,
            model_id: selection.model_id,
          },
        } as Parameters<typeof globalSttSelection>[0]),
      ).toEqual(selection);

      const option = sttCatalog("dictation", []).find(
        candidate => sttSelectionKey(candidate.selection) === sttSelectionKey(selection),
      );
      expect(option?.selection).toEqual(selection);
      expect(option?.modelLabel).toBe("GPT-6.3 Astra");
    }
  });

  it("offers profiles exactly the routes of the merged Astra model card", () => {
    expect(astraSelections.map(sttSelectionKey)).toEqual(
      ASTRA_ROUTES.map((route) =>
        sttSelectionKey({
          provider: "remote_openai_compatible",
          provider_preset: route.preset,
          model_id: route.modelId,
        }),
      ),
    );
  });

  it("supports only dictation and file with no live or optional capabilities", () => {
    for (const selection of astraSelections) {
      expect(sttModelCapabilities(selection)).toEqual({
        workflows: ["dictation", "file"],
        diarization: [],
        languageHints: [],
        vocabulary: [],
        chunking: [],
        timestamps: [],
      });
      expect(sttModelCapabilities(selection).workflows).not.toContain("live");
    }
  });

  it("identifies only the three exact Astra routes via isAstraSelection", () => {
    for (const selection of astraSelections) {
      expect(isAstraSelection(selection)).toBe(true);
    }
    expect(
      isAstraSelection({
        provider: "remote_openai_compatible",
        provider_preset: "openai",
        model_id: "whisper-1",
      }),
    ).toBe(false);
    expect(
      isAstraSelection({
        provider: "remote_openai_compatible",
        provider_preset: "groq",
        model_id: "gpt-6.3-astra",
      }),
    ).toBe(false);
    expect(
      isAstraSelection({
        provider: "remote_openai_compatible",
        provider_preset: "custom",
        model_id: "gpt-6.3-astra",
      }),
    ).toBe(false);
    expect(
      isAstraSelection({
        provider: "local",
        provider_preset: "",
        model_id: "gpt-6.3-astra",
      }),
    ).toBe(false);
  });
});

describe("Gemini audio LLM STT catalog and selection", () => {
  const geminiSelections = [
    { provider: "remote_openai_compatible", provider_preset: "antigravity", model_id: "gemini-4-neon" },
    { provider: "remote_openai_compatible", provider_preset: "google", model_id: "gemini-4-neon" },
    { provider: "remote_openai_compatible", provider_preset: "vertex", model_id: "gemini-4-neon" },
    { provider: "remote_openai_compatible", provider_preset: "vercel", model_id: "google/gemini-4-neon" },
    { provider: "remote_openai_compatible", provider_preset: "openrouter", model_id: "google/gemini-4-neon" },
    { provider: "remote_openai_compatible", provider_preset: "antigravity", model_id: "gemini-helium" },
    { provider: "remote_openai_compatible", provider_preset: "google", model_id: "gemini-helium" },
    { provider: "remote_openai_compatible", provider_preset: "vertex", model_id: "gemini-helium" },
    { provider: "remote_openai_compatible", provider_preset: "vercel", model_id: "google/gemini-helium" },
    { provider: "remote_openai_compatible", provider_preset: "openrouter", model_id: "google/gemini-helium" },
  ] as const satisfies readonly SttModelSelection[];

  it("lists the ten exact pairs for dictation and file but not live", () => {
    for (const selection of geminiSelections) {
      const key = sttSelectionKey(selection);
      for (const workflow of ["dictation", "file"] as const) {
        const keys = sttCatalog(workflow, []).map(option => sttSelectionKey(option.selection));
        expect(keys.filter(candidate => candidate === key)).toHaveLength(1);
      }
      expect(sttCatalog("live", []).map(option => sttSelectionKey(option.selection))).not.toContain(key);
      expect(sttModelCapabilities(selection)).toEqual({
        workflows: ["dictation", "file"],
        diarization: [],
        languageHints: [],
        vocabulary: [],
        chunking: [],
        timestamps: [],
      });
    }
  });

  it("is not mistaken for Astra or Gemini Transcribe", () => {
    for (const selection of geminiSelections) {
      expect(isGeminiLlmSelection(selection)).toBe(true);
      expect(isAstraSelection(selection)).toBe(false);
    }
    expect(
      isGeminiLlmSelection({
        provider: "remote_openai_compatible",
        provider_preset: "google",
        model_id: "gemini-3.5-transcribe",
      }),
    ).toBe(false);
    expect(
      isGeminiLlmSelection({
        provider: "remote_openai_compatible",
        provider_preset: "vercel",
        model_id: "google/gemini-3.5-transcribe",
      }),
    ).toBe(false);
    expect(
      isGeminiLlmSelection({
        provider: "remote_openai_compatible",
        provider_preset: "openrouter",
        model_id: "openai/gpt-6.3-astra",
      }),
    ).toBe(false);
  });
});
