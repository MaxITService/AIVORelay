import { describe, expect, it } from "bun:test";
import type { TFunction } from "i18next";
import {
  ASTRA_ROUTES,
  GEMINI_LLM_ROUTES,
  getGeminiLlmModel,
  getAstraRoute,
  getConfiguredCustomRemoteSttModelId,
  getRemoteApiRows,
  resolveRemoteApiRow,
  resolveRemoteApiSelection,
  type RemoteApiRowId,
} from "./remoteApiModels";

const t = ((key: string) => key) as unknown as TFunction;

const getRow = (id: RemoteApiRowId) => {
  const row = getRemoteApiRows(t).find((entry) => entry.id === id);
  if (!row) {
    throw new Error(`Missing remote API row fixture for ${id}`);
  }
  return row;
};

describe("getConfiguredCustomRemoteSttModelId", () => {
  it("returns the trimmed custom model id only when custom preset, base_url, and model_id are configured", () => {
    expect(
      getConfiguredCustomRemoteSttModelId({
        provider_preset: "custom",
        base_url: " https://example.com/v1 ",
        model_id: " my-custom-stt ",
      }),
    ).toBe("my-custom-stt");
  });

  it("returns null when global remote_stt is missing or using another preset", () => {
    expect(getConfiguredCustomRemoteSttModelId(undefined)).toBeNull();
    expect(getConfiguredCustomRemoteSttModelId(null)).toBeNull();
    expect(
      getConfiguredCustomRemoteSttModelId({
        provider_preset: "groq",
        base_url: "https://example.com/v1",
        model_id: "whisper-large-v3-turbo",
      }),
    ).toBeNull();
  });

  it("treats empty or whitespace-only base_url or model_id as unconfigured without inventing defaults", () => {
    expect(
      getConfiguredCustomRemoteSttModelId({
        provider_preset: "custom",
        base_url: "   ",
        model_id: "my-custom-stt",
      }),
    ).toBeNull();
    expect(
      getConfiguredCustomRemoteSttModelId({
        provider_preset: "custom",
        base_url: "https://example.com/v1",
        model_id: "",
      }),
    ).toBeNull();
    expect(
      getConfiguredCustomRemoteSttModelId({
        provider_preset: "custom",
        base_url: "https://example.com/v1",
        model_id: "   ",
      }),
    ).toBeNull();
  });
});

describe("resolveRemoteApiSelection", () => {
  it("reactivates a saved Custom endpoint without resetting its URL or model", () => {
    expect(resolveRemoteApiSelection(getRow("custom"), {
      isCustomProfile: false,
      globalRemoteStt: {
        provider_preset: "custom",
        base_url: "https://example.com/v1",
        model_id: "my-whisper",
      },
    })).toEqual({ target: "global", preset: null, modelId: undefined });
  });

  it("changes models within a preset without first writing its default model", () => {
    expect(resolveRemoteApiSelection(getRow("openai_transcribe"), {
      isCustomProfile: false,
      globalRemoteStt: { provider_preset: "openai", model_id: "whisper-1" },
    })).toEqual({ target: "global", preset: null, modelId: "gpt-transcribe" });
  });

  it("preserves Default-profile global target behavior including custom without modelId", () => {
    const customRow = getRow("custom");
    const groqRow = getRow("groq");
    const geminiLiveRow = getRow("gemini_live");

    expect(
      resolveRemoteApiSelection(customRow, {
        isCustomProfile: false,
        currentEffectivePreset: "groq",
        globalRemoteStt: {
          provider_preset: "groq",
          base_url: "https://api.groq.com/openai/v1",
          model_id: "whisper-large-v3-turbo",
        },
      }),
    ).toEqual({
      target: "global",
      preset: "custom",
      modelId: undefined,
    });

    expect(
      resolveRemoteApiSelection(groqRow, {
        isCustomProfile: false,
        currentEffectivePreset: "custom",
      }),
    ).toEqual({
      target: "global",
      preset: "groq",
      modelId: "whisper-large-v3-turbo",
    });

    expect(
      resolveRemoteApiSelection(geminiLiveRow, {
        isCustomProfile: false,
        currentEffectivePreset: "google",
      }),
    ).toEqual({
      target: "global",
      preset: "google",
      modelId: "gemini-3.5-transcribe-live",
    });
  });

  it("blocks custom row selection under a custom profile when global Custom is unconfigured", () => {
    const customRow = getRow("custom");

    expect(
      resolveRemoteApiSelection(customRow, {
        isCustomProfile: true,
        currentEffectivePreset: "groq",
        globalRemoteStt: {
          provider_preset: "groq",
          base_url: "https://api.groq.com/openai/v1",
          model_id: "whisper-large-v3-turbo",
        },
      }),
    ).toEqual({
      target: "blocked",
      reason: "custom_unconfigured",
    });

    expect(
      resolveRemoteApiSelection(customRow, {
        isCustomProfile: true,
        currentEffectivePreset: "custom",
        globalRemoteStt: {
          provider_preset: "custom",
          base_url: "https://example.com/v1",
          model_id: "   ",
        },
      }),
    ).toEqual({
      target: "blocked",
      reason: "custom_unconfigured",
    });

    expect(
      resolveRemoteApiSelection(customRow, {
        isCustomProfile: true,
        currentEffectivePreset: "custom",
        globalRemoteStt: {
          provider_preset: "custom",
          base_url: "",
          model_id: "custom-model",
        },
      }),
    ).toEqual({
      target: "blocked",
      reason: "custom_unconfigured",
    });
  });

  it("selects a profile-scoped Custom override using the configured global endpoint and model", () => {
    const customRow = getRow("custom");

    expect(
      resolveRemoteApiSelection(customRow, {
        isCustomProfile: true,
        currentEffectivePreset: "groq",
        globalRemoteStt: {
          provider_preset: "custom",
          base_url: "http://127.0.0.1:8080/v1",
          model_id: " local-whisper-v3 ",
        },
      }),
    ).toEqual({
      target: "profile",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "custom",
        model_id: "local-whisper-v3",
      },
    });
  });

  it("resolves non-custom rows as profile overrides under a custom profile", () => {
    const reson8Row = getRow("reson8");
    const geminiLiveRow = getRow("gemini_live");

    expect(
      resolveRemoteApiSelection(reson8Row, {
        isCustomProfile: true,
        currentEffectivePreset: "groq",
        globalRemoteStt: {
          provider_preset: "groq",
          base_url: "https://api.groq.com/openai/v1",
          model_id: "whisper-large-v3-turbo",
        },
      }),
    ).toEqual({
      target: "profile",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "reson8",
        model_id: "rumble-2",
      },
    });

    expect(
      resolveRemoteApiSelection(geminiLiveRow, {
        isCustomProfile: true,
        currentEffectivePreset: "google",
      }),
    ).toEqual({
      target: "profile",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "google",
        model_id: "gemini-3.5-transcribe-live",
      },
    });

    // Keep resolveRemoteApiRow behavior intact for ModelSelector.
    expect(resolveRemoteApiRow(getRow("custom"), "groq")).toEqual({
      preset: "custom",
      modelId: undefined,
    });
  });

  it("exposes ElevenLabs Scribe v3 Live row and resolves global and profile targets", () => {
    const elevenLabsRow = getRow("elevenlabs");

    expect(elevenLabsRow.preset).toBe("elevenlabs");
    expect(elevenLabsRow.modelId).toBe("scribe_v3_live");
    expect(elevenLabsRow.notRecommended).toBeUndefined();

    expect(resolveRemoteApiRow(elevenLabsRow, "groq")).toEqual({
      preset: "elevenlabs",
      modelId: "scribe_v3_live",
    });

    expect(
      resolveRemoteApiSelection(elevenLabsRow, {
        isCustomProfile: false,
        currentEffectivePreset: "groq",
      }),
    ).toEqual({
      target: "global",
      preset: "elevenlabs",
      modelId: "scribe_v3_live",
    });

    expect(
      resolveRemoteApiSelection(elevenLabsRow, {
        isCustomProfile: true,
        currentEffectivePreset: "groq",
        globalRemoteStt: {
          provider_preset: "groq",
          base_url: "https://api.groq.com/openai/v1",
          model_id: "whisper-large-v3-turbo",
        },
      }),
    ).toEqual({
      target: "profile",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "elevenlabs",
        model_id: "scribe_v3_live",
      },
    });
  });
});

describe("Astra remote API row", () => {
  const astraPairs = [
    ["codex", "gpt-6.3-astra"],
    ["openai", "gpt-6.3-astra"],
    ["openrouter", "openai/gpt-6.3-astra"],
  ] as const;

  it("is a single merged row instead of one row per route", () => {
    const ids = getRemoteApiRows(t).map((row) => row.id as string);
    expect(ids.filter((id) => id.startsWith("astra"))).toEqual(["astra"]);
  });

  it("keeps ASTRA_ROUTES identical to the backend preset/model pairs", () => {
    expect(ASTRA_ROUTES.map((route) => [route.preset, route.modelId])).toEqual(
      astraPairs.map((pair) => [...pair]),
    );
    expect(getAstraRoute("openrouter")?.modelId).toBe("openai/gpt-6.3-astra");
    expect(getAstraRoute("groq")).toBeUndefined();
    expect(getAstraRoute(undefined)).toBeUndefined();
  });

  it("resolves to the exact pair of the current route and defaults to Codex", () => {
    const row = getRow("astra");
    for (const [preset, modelId] of astraPairs) {
      expect(resolveRemoteApiRow(row, preset)).toEqual({ preset, modelId });
    }
    for (const other of ["groq", "vercel", "custom", "", null, undefined]) {
      expect(resolveRemoteApiRow(row, other)).toEqual({
        preset: "codex",
        modelId: "gpt-6.3-astra",
      });
    }
  });

  it("targets global settings with the exact pair for the Default profile", () => {
    for (const [preset, modelId] of astraPairs) {
      expect(
        resolveRemoteApiSelection(getRow("astra"), {
          isCustomProfile: false,
          currentEffectivePreset: preset,
        }),
      ).toEqual({ target: "global", preset, modelId });
    }
  });

  it("targets a profile selection with the exact pair for custom profiles", () => {
    for (const [preset, modelId] of astraPairs) {
      expect(
        resolveRemoteApiSelection(getRow("astra"), {
          isCustomProfile: true,
          currentEffectivePreset: preset,
        }),
      ).toEqual({
        target: "profile",
        selection: {
          provider: "remote_openai_compatible",
          provider_preset: preset,
          model_id: modelId,
        },
      });
    }
  });
});

describe("Gemini audio LLM remote API rows", () => {
  const rows = [
    ["gemini_neon", "gemini-4-neon", "google/gemini-4-neon"],
    ["gemini_helium", "gemini-helium", "google/gemini-helium"],
  ] as const;

  it("places one merged row per model right after Astra", () => {
    const ids = getRemoteApiRows(t).map((row) => row.id as string);
    const astraIndex = ids.indexOf("astra");
    expect(ids.slice(astraIndex + 1, astraIndex + 3)).toEqual([
      "gemini_neon",
      "gemini_helium",
    ]);
  });

  it("keeps the routes identical to the backend preset/model pairs", () => {
    for (const [rowId, googleModel, openRouterModel] of rows) {
      expect(
        GEMINI_LLM_ROUTES[rowId].map((route) => [route.preset, route.modelId]),
      ).toEqual([
        ["antigravity", googleModel],
        ["google", googleModel],
        ["vertex", googleModel],
        ["vercel", openRouterModel],
        ["openrouter", openRouterModel],
      ]);
      expect(getGeminiLlmModel("antigravity", googleModel)?.route).toBe("antigravity");
      expect(getGeminiLlmModel("antigravity", openRouterModel)).toBeUndefined();
      expect(getGeminiLlmModel("google", googleModel)?.rowId).toBe(rowId);
      expect(getGeminiLlmModel("openrouter", openRouterModel)?.rowId).toBe(rowId);
      expect(getGeminiLlmModel("openrouter", googleModel)).toBeUndefined();
      expect(getGeminiLlmModel("google", openRouterModel)).toBeUndefined();
      expect(getGeminiLlmModel("vertex", googleModel)?.route).toBe("vertex");
      expect(getGeminiLlmModel("vertex", openRouterModel)).toBeUndefined();
      expect(getGeminiLlmModel("vercel", openRouterModel)?.route).toBe("vercel");
      expect(getGeminiLlmModel("vercel", googleModel)).toBeUndefined();
    }
    expect(getGeminiLlmModel("google", "gemini-3.5-transcribe")).toBeUndefined();
    expect(getGeminiLlmModel("vercel", "google/gemini-3.5-transcribe")).toBeUndefined();
    expect(getGeminiLlmModel("openrouter", "openai/gpt-6.3-astra")).toBeUndefined();
    expect(getGeminiLlmModel(undefined, undefined)).toBeUndefined();
  });

  it("keeps the current route and defaults to Antigravity", () => {
    for (const [rowId, googleModel, openRouterModel] of rows) {
      const row = getRow(rowId);
      expect(resolveRemoteApiRow(row, "openrouter")).toEqual({
        preset: "openrouter",
        modelId: openRouterModel,
      });
      expect(resolveRemoteApiRow(row, "google")).toEqual({
        preset: "google",
        modelId: googleModel,
      });
      expect(resolveRemoteApiRow(row, "vertex")).toEqual({
        preset: "vertex",
        modelId: googleModel,
      });
      expect(resolveRemoteApiRow(row, "vercel")).toEqual({
        preset: "vercel",
        modelId: openRouterModel,
      });
      for (const other of ["antigravity", "codex", "openai", "", null, undefined]) {
        expect(resolveRemoteApiRow(row, other)).toEqual({
          preset: "antigravity",
          modelId: googleModel,
        });
      }
    }
  });
});
