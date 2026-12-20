import { describe, expect, test } from "bun:test";
import type { AppSettings, TranscriptionProfile } from "@/bindings";
import { REMOTE_STT_PRESETS } from "@/lib/constants/remoteSttProviders";
import {
  buildOpenAiReadinessSelection,
  createCredentialRequestGate,
  customSttUrlError,
  keyReuseDialogMessage,
  type RemoteSttKeyReuseOffer,
  DEFAULT_DEEPGRAM_MODEL,
  DEFAULT_SONIOX_MODEL,
  getOpenAiCredentialAccessMode,
  normalizeRemoteSttPreset,
  planDeepgramModelChange,
  planGeminiRouteChange,
  planProviderChange,
  planRemoteInterfaceChange,
  planRemoteModelIdChange,
  planKeyReuse,
  remoteSttKeyDraftContext,
  remoteSttKeyDraftMatches,
  remoteSttKeyDraftSaveArgs,
  planSonioxModelChange,
  remoteSttCustomOrigin,
  resolveActiveTranscriptionProfile,
  resolveRemoteSttProfileContext,
} from "./remoteSttProfileContext";

type TestSettings = Pick<
  AppSettings,
  | "active_profile_id"
  | "transcription_profiles"
  | "transcription_provider"
  | "remote_stt"
  | "soniox_model"
  | "deepgram_model"
  | "selected_model"
>;

function makeSettings(overrides: Partial<TestSettings> = {}): TestSettings {
  return {
    active_profile_id: "default",
    transcription_profiles: [],
    transcription_provider: "local",
    remote_stt: {
      provider_preset: "groq",
      base_url: REMOTE_STT_PRESETS.groq.baseUrl,
      model_id: REMOTE_STT_PRESETS.groq.defaultModel,
      allow_insecure_http: false,
      debug_capture: false,
      debug_mode: "normal",
    },
    soniox_model: DEFAULT_SONIOX_MODEL,
    deepgram_model: DEFAULT_DEEPGRAM_MODEL,
    selected_model: "whisper-medium",
    ...overrides,
  };
}

function makeProfile(
  overrides: Partial<TranscriptionProfile> = {},
): TranscriptionProfile {
  return {
    id: "profile-work",
    name: "Work",
    language: "en",
    translate_to_english: false,
    include_in_cycle: true,
    is_default: false,
    system_prompt: "",
    stt_prompt_override_enabled: false,
    post_process_enabled_override: null,
    post_process_provider_id_override: null,
    post_process_model_override: null,
    post_process_prompt_override: null,
    stt_model_selection_override: null,
    ...overrides,
  };
}

describe("remoteSttProfileContext", () => {
  test("resolves profile Reson8 override when global provider is local", () => {
    const profile = makeProfile({
      id: "profile-reson8",
      name: "Reson8",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "reson8",
        model_id: "rumble-2",
      },
    });
    const settings = makeSettings({
      active_profile_id: profile.id,
      transcription_profiles: [profile],
      transcription_provider: "local",
      remote_stt: {
        provider_preset: "groq",
        base_url: REMOTE_STT_PRESETS.groq.baseUrl,
        model_id: "whisper-large-v3-turbo",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
    });

    const activeProfile = resolveActiveTranscriptionProfile(settings);
    const context = resolveRemoteSttProfileContext(settings, activeProfile);

    expect(context.isProfileScoped).toBe(true);
    expect(context.hasProfileOverride).toBe(true);
    expect(context.globalProvider).toBe("local");
    expect(context.globalRemotePreset).toBe("groq");
    expect(context.provider).toBe("remote_openai_compatible");
    expect(context.remotePreset).toBe("reson8");
    expect(context.effectiveRemoteModelId).toBe("rumble-2");
    expect(context.effectiveModelId).toBe("rumble-2");
    expect(context.effectiveRemoteBaseUrl).toBe(REMOTE_STT_PRESETS.reson8.baseUrl);
    expect(context.canMutateOpenAiCredentials).toBe(false);
    expect(context.canReadOpenAiReadiness).toBe(true);
    expect(getOpenAiCredentialAccessMode(context)).toBe("readiness_readonly");
    expect(buildOpenAiReadinessSelection(context)).toEqual({
      provider: "remote_openai_compatible",
      provider_preset: "reson8",
      model_id: "rumble-2",
    });
  });

  test("resolves profile Reson8 override without leaking global Groq settings", () => {
    const profile = makeProfile({
      id: "profile-reson8",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "reson8",
        model_id: "",
      },
    });
    const settings = makeSettings({
      active_profile_id: profile.id,
      transcription_profiles: [profile],
      transcription_provider: "remote_openai_compatible",
      remote_stt: {
        provider_preset: "groq",
        base_url: REMOTE_STT_PRESETS.groq.baseUrl,
        model_id: "whisper-large-v3",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
    });

    const context = resolveRemoteSttProfileContext(
      settings,
      resolveActiveTranscriptionProfile(settings),
    );

    expect(context.provider).toBe("remote_openai_compatible");
    expect(context.remotePreset).toBe("reson8");
    expect(context.effectiveRemoteModelId).toBe(
      REMOTE_STT_PRESETS.reson8.defaultModel,
    );
    expect(context.effectiveRemoteBaseUrl).toBe(REMOTE_STT_PRESETS.reson8.baseUrl);
    expect(context.canMutateOpenAiCredentials).toBe(false);
    expect(context.canReadOpenAiReadiness).toBe(true);
    expect(getOpenAiCredentialAccessMode(context)).toBe("readiness_readonly");
  });

  test("inherits global selection for non-default profile with null override and still routes edits to profile override", () => {
    const profile = makeProfile({
      id: "profile-inherited",
      stt_model_selection_override: null,
    });
    const settings = makeSettings({
      active_profile_id: profile.id,
      transcription_profiles: [profile],
      transcription_provider: "remote_openai_compatible",
      remote_stt: {
        provider_preset: "groq",
        base_url: REMOTE_STT_PRESETS.groq.baseUrl,
        model_id: "whisper-large-v3",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
      soniox_model: "stt-async-v6",
      deepgram_model: "nova-3-general",
    });

    const context = resolveRemoteSttProfileContext(settings, profile);

    expect(context.isProfileScoped).toBe(true);
    expect(context.hasProfileOverride).toBe(false);
    expect(context.provider).toBe("remote_openai_compatible");
    expect(context.remotePreset).toBe("groq");
    expect(context.effectiveRemoteModelId).toBe("whisper-large-v3");
    expect(context.effectiveSonioxModel).toBe("stt-async-v6");
    expect(context.effectiveDeepgramModel).toBe("nova-3-general");
    expect(context.canMutateOpenAiCredentials).toBe(true);
    expect(getOpenAiCredentialAccessMode(context)).toBe("global_rw");

    expect(planProviderChange(context, "remote_soniox", settings)).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_soniox",
        model_id: "stt-async-v6",
        provider_preset: "",
      },
    });
    expect(
      planRemoteInterfaceChange(context, "reson8", "rumble-2"),
    ).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "reson8",
        model_id: "rumble-2",
      },
    });
    expect(planRemoteModelIdChange(context, "whisper-large-v3-turbo")).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "groq",
        model_id: "whisper-large-v3-turbo",
      },
    });
  });

  test("resolves and routes Soniox and Deepgram profile model overrides independently of global models", () => {
    const sonioxProfile = makeProfile({
      id: "profile-soniox",
      stt_model_selection_override: {
        provider: "remote_soniox",
        provider_preset: "",
        model_id: "stt-async-v6",
      },
    });
    const deepgramProfile = makeProfile({
      id: "profile-deepgram",
      stt_model_selection_override: {
        provider: "remote_deepgram",
        provider_preset: "",
        model_id: "nova-3-medical",
      },
    });
    const settings = makeSettings({
      soniox_model: "stt-rt-v6",
      deepgram_model: "nova-3",
      transcription_provider: "local",
    });

    const sonioxContext = resolveRemoteSttProfileContext(
      settings,
      sonioxProfile,
    );
    expect(sonioxContext.provider).toBe("remote_soniox");
    expect(sonioxContext.effectiveSonioxModel).toBe("stt-async-v6");
    expect(sonioxContext.effectiveModelId).toBe("stt-async-v6");
    expect(planSonioxModelChange(sonioxContext, "stt-rt-v6")).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_soniox",
        provider_preset: "",
        model_id: "stt-rt-v6",
      },
    });

    const deepgramContext = resolveRemoteSttProfileContext(
      settings,
      deepgramProfile,
    );
    expect(deepgramContext.provider).toBe("remote_deepgram");
    expect(deepgramContext.effectiveDeepgramModel).toBe("nova-3-medical");
    expect(deepgramContext.effectiveModelId).toBe("nova-3-medical");
    expect(planDeepgramModelChange(deepgramContext, "nova-3-general")).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_deepgram",
        provider_preset: "",
        model_id: "nova-3-general",
      },
    });
  });

  test("allows same-preset OpenAI credential mutations even when global transcription_provider is local, and denies mismatched presets", () => {
    const samePresetProfile = makeProfile({
      id: "profile-groq",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "groq",
        model_id: "whisper-large-v3",
      },
    });
    const mismatchedProfile = makeProfile({
      id: "profile-openai",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "openai",
        model_id: "gpt-transcribe",
      },
    });
    const customMismatchProfile = makeProfile({
      id: "profile-custom",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "custom",
        model_id: "my-model",
      },
    });
    const settings = makeSettings({
      transcription_provider: "local",
      remote_stt: {
        provider_preset: "groq",
        base_url: REMOTE_STT_PRESETS.groq.baseUrl,
        model_id: "whisper-large-v3-turbo",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
    });

    const sameContext = resolveRemoteSttProfileContext(
      settings,
      samePresetProfile,
    );
    expect(sameContext.canMutateOpenAiCredentials).toBe(true);
    expect(sameContext.canReadOpenAiReadiness).toBe(true);
    expect(getOpenAiCredentialAccessMode(sameContext)).toBe("global_rw");

    const mismatchContext = resolveRemoteSttProfileContext(
      settings,
      mismatchedProfile,
    );
    expect(mismatchContext.canMutateOpenAiCredentials).toBe(false);
    expect(mismatchContext.canReadOpenAiReadiness).toBe(true);
    expect(getOpenAiCredentialAccessMode(mismatchContext)).toBe(
      "readiness_readonly",
    );

    const customMismatchContext = resolveRemoteSttProfileContext(
      settings,
      customMismatchProfile,
    );
    expect(customMismatchContext.canMutateOpenAiCredentials).toBe(false);
    expect(customMismatchContext.canReadOpenAiReadiness).toBe(false);
    expect(customMismatchContext.canEditCustomEndpoint).toBe(false);
    expect(customMismatchContext.effectiveRemoteBaseUrl).toBe("");
    expect(customMismatchContext.allowInsecureHttp).toBe(false);
    expect(getOpenAiCredentialAccessMode(customMismatchContext)).toBe(
      "unavailable_custom",
    );
  });

  test("allows custom endpoint editing only when both effective and global presets are custom", () => {
    const customProfile = makeProfile({
      id: "profile-custom",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "custom",
        model_id: "my-custom-stt",
      },
    });
    const settings = makeSettings({
      transcription_provider: "local",
      remote_stt: {
        provider_preset: "custom",
        base_url: "http://127.0.0.1:8080/v1",
        model_id: "other-model",
        allow_insecure_http: true,
        debug_capture: false,
        debug_mode: "normal",
      },
    });

    const context = resolveRemoteSttProfileContext(settings, customProfile);
    expect(context.canEditCustomEndpoint).toBe(true);
    expect(context.canMutateOpenAiCredentials).toBe(true);
    expect(context.effectiveRemoteBaseUrl).toBe("http://127.0.0.1:8080/v1");
    expect(context.allowInsecureHttp).toBe(true);
    expect(context.effectiveRemoteModelId).toBe("my-custom-stt");
  });

  test("routes Gemini route and default-profile changes appropriately", () => {
    const geminiProfile = makeProfile({
      id: "profile-gemini",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "vercel",
        model_id: "google/gemini-3.5-transcribe-live",
      },
    });
    const settings = makeSettings({
      transcription_provider: "remote_openai_compatible",
    });

    const profileContext = resolveRemoteSttProfileContext(
      settings,
      geminiProfile,
    );
    expect(planGeminiRouteChange(profileContext, "google", true)).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "google",
        model_id: "gemini-3.5-transcribe-live",
      },
    });
    expect(planGeminiRouteChange(profileContext, "vercel", false)).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "vercel",
        model_id: REMOTE_STT_PRESETS.vercel.defaultModel,
      },
    });

    const defaultContext = resolveRemoteSttProfileContext(settings, null);
    expect(defaultContext.isProfileScoped).toBe(false);
    expect(
      planProviderChange(defaultContext, "remote_openai_compatible", settings),
    ).toEqual({
      kind: "global",
      setting: {
        type: "transcription_provider",
        provider: "remote_openai_compatible",
      },
    });
    expect(planGeminiRouteChange(defaultContext, "google", false)).toEqual({
      kind: "global",
      setting: {
        type: "remote_stt_preset_and_model",
        preset: "google",
        modelId: REMOTE_STT_PRESETS.google.defaultModel,
      },
    });
    expect(planSonioxModelChange(defaultContext, "stt-async-v6")).toEqual({
      kind: "global",
      setting: {
        type: "soniox_model",
        modelId: "stt-async-v6",
      },
    });
    expect(planDeepgramModelChange(defaultContext, "nova-3-medical")).toEqual({
      kind: "global",
      setting: {
        type: "deepgram_model",
        modelId: "nova-3-medical",
      },
    });
  });

  test("ignores an old credential response after an A-B-A context round trip", async () => {
    const gate = createCredentialRequestGate();
    gate.setContext("profile-a:reson8");
    const isCurrentContext = gate.capture();
    let finishOldRequest!: () => void;
    const oldRequest = new Promise<void>((resolve) => {
      finishOldRequest = resolve;
    });
    let typedKey = "old input";
    let status = "saving";
    const response = oldRequest.then(() => {
      if (!isCurrentContext()) return;
      typedKey = "";
      status = "saved";
    });

    gate.setContext("profile-b:groq");
    gate.setContext("profile-a:reson8");
    typedKey = "new input";
    status = "ready";
    finishOldRequest();
    await response;
    expect(typedKey).toBe("new input");
    expect(status).toBe("ready");

    const isFreshContext = gate.capture();
    await Promise.resolve().then(() => {
      if (!isFreshContext()) return;
      status = "saved";
    });
    expect(status).toBe("saved");
  });

  test("keeps pending credential responses valid when the context stays the same", async () => {
    const gate = createCredentialRequestGate();
    gate.setContext("profile-a:reson8");
    const isCurrentContext = gate.capture();
    gate.setContext("profile-a:reson8");
    const result = await Promise.resolve("connected").then((value) =>
      isCurrentContext() ? value : "stale",
    );
    expect(result).toBe("connected");
  });

  test("normalizes unknown or empty presets defensively", () => {
    expect(normalizeRemoteSttPreset(undefined)).toBe("groq");
    expect(normalizeRemoteSttPreset("")).toBe("groq");
    expect(normalizeRemoteSttPreset("reson8")).toBe("reson8");
    expect(normalizeRemoteSttPreset("elevenlabs")).toBe("elevenlabs");
    expect(normalizeRemoteSttPreset("unknown_vendor")).toBe("custom");
    expect(normalizeRemoteSttPreset("constructor")).toBe("custom");
    expect(normalizeRemoteSttPreset("__proto__")).toBe("custom");
  });

  test("resolves ElevenLabs profile overrides and dedicated credential isolation without global leakage", () => {
    const profileWithEmptyModel = makeProfile({
      id: "profile-elevenlabs",
      name: "ElevenLabs",
      stt_model_selection_override: {
        provider: "remote_openai_compatible",
        provider_preset: "elevenlabs",
        model_id: "",
      },
    });
    const globalGroqSettings = makeSettings({
      active_profile_id: profileWithEmptyModel.id,
      transcription_profiles: [profileWithEmptyModel],
      transcription_provider: "local",
      remote_stt: {
        provider_preset: "groq",
        base_url: REMOTE_STT_PRESETS.groq.baseUrl,
        model_id: "whisper-large-v3-turbo",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
    });

    const mismatchContext = resolveRemoteSttProfileContext(
      globalGroqSettings,
      resolveActiveTranscriptionProfile(globalGroqSettings),
    );
    expect(mismatchContext.provider).toBe("remote_openai_compatible");
    expect(mismatchContext.remotePreset).toBe("elevenlabs");
    expect(mismatchContext.effectiveRemoteModelId).toBe("scribe_v3_live");
    expect(mismatchContext.effectiveModelId).toBe("scribe_v3_live");
    expect(mismatchContext.effectiveRemoteBaseUrl).toBe(
      "https://api.elevenlabs.io/v1",
    );
    expect(mismatchContext.canEditCustomEndpoint).toBe(false);
    expect(mismatchContext.canMutateOpenAiCredentials).toBe(false);
    expect(mismatchContext.canReadOpenAiReadiness).toBe(true);
    expect(getOpenAiCredentialAccessMode(mismatchContext)).toBe(
      "readiness_readonly",
    );
    expect(buildOpenAiReadinessSelection(mismatchContext)).toEqual({
      provider: "remote_openai_compatible",
      provider_preset: "elevenlabs",
      model_id: "scribe_v3_live",
    });

    const samePresetSettings = makeSettings({
      active_profile_id: profileWithEmptyModel.id,
      transcription_profiles: [
        makeProfile({
          id: "profile-elevenlabs",
          stt_model_selection_override: {
            provider: "remote_openai_compatible",
            provider_preset: "elevenlabs",
            model_id: "scribe_v3",
          },
        }),
      ],
      transcription_provider: "local",
      remote_stt: {
        provider_preset: "elevenlabs",
        base_url: REMOTE_STT_PRESETS.elevenlabs.baseUrl,
        model_id: "scribe_v3_live",
        allow_insecure_http: false,
        debug_capture: false,
        debug_mode: "normal",
      },
    });
    const sameContext = resolveRemoteSttProfileContext(
      samePresetSettings,
      resolveActiveTranscriptionProfile(samePresetSettings),
    );
    expect(sameContext.canMutateOpenAiCredentials).toBe(true);
    expect(sameContext.effectiveRemoteModelId).toBe("scribe_v3");
    expect(getOpenAiCredentialAccessMode(sameContext)).toBe("global_rw");
    expect(planRemoteModelIdChange(sameContext, "scribe_v3_live")).toEqual({
      kind: "profile_override",
      selection: {
        provider: "remote_openai_compatible",
        provider_preset: "elevenlabs",
        model_id: "scribe_v3_live",
      },
    });

    const defaultContext = resolveRemoteSttProfileContext(
      globalGroqSettings,
      null,
    );
    expect(
      planRemoteInterfaceChange(defaultContext, "elevenlabs", ""),
    ).toEqual({
      kind: "global",
      setting: {
        type: "remote_stt_preset_and_model",
        preset: "elevenlabs",
        modelId: "scribe_v3_live",
      },
    });

    const customContext = resolveRemoteSttProfileContext(
      makeSettings({
        transcription_provider: "remote_openai_compatible",
        remote_stt: {
          provider_preset: "custom",
          base_url: "https://example.com/v1",
          model_id: "custom-model",
          allow_insecure_http: false,
          debug_capture: false,
          debug_mode: "normal",
        },
      }),
      null,
    );
  });
});

describe("remoteSttCustomOrigin", () => {
  test("normalizes scheme, host and default port and ignores the path", () => {
    expect(remoteSttCustomOrigin("https://API.Example.com/v1/")).toBe(
      "https://api.example.com:443",
    );
    expect(remoteSttCustomOrigin(" HTTP://localhost:8080/openai/v1 ")).toBe(
      "http://localhost:8080",
    );
    expect(remoteSttCustomOrigin("http://[::1]/v1")).toBe("http://[::1]:80");
    expect(remoteSttCustomOrigin("https://example.com:443/a")).toBe(
      remoteSttCustomOrigin("https://example.com/b"),
    );
  });

  test("distinguishes ports and schemes", () => {
    expect(remoteSttCustomOrigin("https://example.com:8443/v1")).not.toBe(
      remoteSttCustomOrigin("https://example.com/v1"),
    );
    expect(remoteSttCustomOrigin("http://example.com/v1")).not.toBe(
      remoteSttCustomOrigin("https://example.com/v1"),
    );
  });

  test("returns empty for missing or unusable URLs", () => {
    expect(remoteSttCustomOrigin("")).toBe("");
    expect(remoteSttCustomOrigin(undefined)).toBe("");
    expect(remoteSttCustomOrigin("example.com/v1")).toBe("");
    expect(remoteSttCustomOrigin("ftp://example.com")).toBe("");
  });
});

test("custom STT endpoints require a network URL and explicit non-loopback HTTP consent", () => {
  expect(customSttUrlError("  ", false)).toBe("baseUrlRequired");
  expect(customSttUrlError("example.org/v1", true)).toBe("baseUrlInvalid");
  expect(customSttUrlError("ftp://example.org", true)).toBe("baseUrlInvalid");
  expect(customSttUrlError("https://example.org", false)).toBeNull();
  for (const host of ["localhost", "127.0.0.2", "[::1]"]) {
    expect(customSttUrlError("http://" + host + ":8080/v1", false)).toBeNull();
  }
  expect(customSttUrlError("http://localhost.example.org", false)).toBe("baseUrlHttpsRequired");
  expect(customSttUrlError("http://example.org", true)).toBeNull();
});

describe("key reuse dialog", () => {
  const offer: RemoteSttKeyReuseOffer = {
    sourceId: "https://old.example.com:443",
    keyNumber: 1,
    keyName: "Work",
    sourceKind: "customOrigin",
    sourceLabel: "old.example.com",
    targetLabel: "new.example.com",
    providerPreset: "custom",
    baseUrl: "https://new.example.com/v1",
  };
  const expected = {
    sourceId: "https://old.example.com:443",
    keyNumber: 1,
    providerPreset: "custom",
    baseUrl: "https://new.example.com/v1",
  };

  test("copies only to the server the dialog was shown for", () => {
    expect(planKeyReuse(offer, "custom", "https://new.example.com/v1")).toEqual(
      expected,
    );
    // Same server, different path: still the server the dialog named.
    expect(
      planKeyReuse(offer, "custom", "https://NEW.example.com:443/other"),
    ).toEqual(expected);
  });

  test("copies nothing when the saved URL moved to another server", () => {
    for (const url of [
      "https://third.example.com/v1",
      "https://new.example.com:8443/v1",
      "http://new.example.com/v1",
      "",
    ]) {
      expect(planKeyReuse(offer, "custom", url)).toBeNull();
    }
  });

  test("copies nothing when the provider changed", () => {
    expect(planKeyReuse(offer, "groq", "https://new.example.com/v1")).toBeNull();
    const shared: RemoteSttKeyReuseOffer = {
      sourceId: "legacy_shared",
      keyNumber: 2,
      keyName: "unnamed key 2",
      sourceKind: "legacyShared",
      sourceLabel: null,
      targetLabel: "Groq",
      providerPreset: "groq",
      baseUrl: "",
    };
    expect(planKeyReuse(shared, "groq", "https://api.groq.com/openai/v1")).toEqual({
      sourceId: "legacy_shared",
      keyNumber: 2,
      providerPreset: "groq",
      baseUrl: "",
    });
    expect(planKeyReuse(shared, "openai", "")).toBeNull();
    expect(planKeyReuse(shared, "custom", "https://x.example.com")).toBeNull();
  });

  test("confirmation identifies the selected key even if two offers have the same server", () => {
    const second = { ...offer, keyNumber: 17, keyName: "Other" };
    expect(planKeyReuse(second, "custom", offer.baseUrl)?.keyNumber).toBe(17);
    expect(planKeyReuse({ ...offer, keyNumber: 0 }, "custom", offer.baseUrl)).toBeNull();
  });

  test("copies nothing without a usable offer", () => {
    expect(planKeyReuse(null, "custom", "https://new.example.com/v1")).toBeNull();
    expect(
      planKeyReuse({ ...offer, sourceId: "" }, "custom", offer.baseUrl),
    ).toBeNull();
    expect(
      planKeyReuse({ ...offer, baseUrl: "not a url" }, "custom", "not a url"),
    ).toBeNull();
  });

  test("message names both servers and says where the key goes", () => {
    expect(keyReuseDialogMessage(offer)).toEqual({
      key: "settings.advanced.remoteStt.apiKey.reuseDialogMessage",
      values: { oldHost: "old.example.com", newHost: "new.example.com" },
    });
    expect(
      keyReuseDialogMessage({
        ...offer,
        sourceId: "legacy_custom",
        sourceKind: "legacyCustom",
        sourceLabel: null,
      }),
    ).toEqual({
      key: "settings.advanced.remoteStt.apiKey.reuseDialogMessageUnknownHost",
      values: { newHost: "new.example.com" },
    });
    expect(
      keyReuseDialogMessage({
        ...offer,
        sourceId: "legacy_shared",
        sourceKind: "legacyShared",
        sourceLabel: null,
        targetLabel: "Groq",
        providerPreset: "groq",
        baseUrl: "",
      }),
    ).toEqual({
      key: "settings.advanced.remoteStt.apiKey.reuseDialogMessageLegacyShared",
      values: { newHost: "Groq" },
    });
  });

  test("full origins from the backend reach the dialog unchanged", () => {
    expect(
      keyReuseDialogMessage({
        ...offer,
        sourceLabel: "https://example.com",
        targetLabel: "http://example.com:8080",
      }).values,
    ).toEqual({
      oldHost: "https://example.com",
      newHost: "http://example.com:8080",
    });
  });

  test("en strings exist for the dialog", async () => {
    const en = (await import("@/i18n/locales/en/translation.json")).default as {
      settings: { advanced: { remoteStt: { apiKey: Record<string, string> } } };
    };
    const apiKey = en.settings.advanced.remoteStt.apiKey;
    expect(apiKey.reuseDialogTitle).toBe("Use saved API key?");
    expect(apiKey.reuseDialogMessage).toBe(
      "Use your saved key from {{oldHost}} for {{newHost}}? The key will be sent to {{newHost}}.",
    );
    expect(apiKey.reuseDialogMessageUnknownHost).toContain(
      "The key will be sent to {{newHost}}.",
    );
    expect(apiKey.reuseDialogMessageLegacyShared).toContain(
      "The key will be sent to {{newHost}}.",
    );
    expect(apiKey.reuseUse).toBe("Use it");
    expect(apiKey.reuseEnterAnother).toBe("Enter another");
  });
});

describe("wizard API key draft", () => {
  test("a draft belongs to the provider and server it was typed for", () => {
    const draft = remoteSttKeyDraftContext("custom", " https://a.example.com/v1 ");
    expect(draft).toEqual({
      preset: "custom",
      origin: "https://a.example.com:443",
      baseUrl: "https://a.example.com/v1",
    });
    expect(remoteSttKeyDraftMatches(draft, "custom", "https://a.example.com/other")).toBe(true);
    expect(remoteSttKeyDraftMatches(draft, "custom", "https://b.example.com/v1")).toBe(false);
    expect(remoteSttKeyDraftMatches(draft, "custom", "http://a.example.com/v1")).toBe(false);
    expect(remoteSttKeyDraftMatches(draft, "custom", "https://a.example.com:8443/v1")).toBe(false);
    expect(remoteSttKeyDraftMatches(draft, "groq", "https://api.groq.com/openai/v1")).toBe(false);
    expect(remoteSttKeyDraftMatches(null, "custom", "https://a.example.com/v1")).toBe(false);
  });

  test("save uses the draft's own context and refuses after a change", () => {
    const groq = remoteSttKeyDraftContext("groq", "https://api.groq.com/openai/v1");
    expect(remoteSttKeyDraftSaveArgs(groq, "groq", "https://api.groq.com/openai/v1")).toEqual({
      providerPreset: "groq",
      baseUrl: "",
    });
    // Typed for Groq, then the preset changed to Custom: never sent there.
    expect(remoteSttKeyDraftSaveArgs(groq, "custom", "https://evil.example.com")).toBeNull();
    expect(remoteSttKeyDraftSaveArgs(groq, "vercel", "")).toBeNull();

    const custom = remoteSttKeyDraftContext("custom", "https://a.example.com/v1");
    expect(remoteSttKeyDraftSaveArgs(custom, "custom", "https://a.example.com/v1")).toEqual({
      providerPreset: "custom",
      baseUrl: "https://a.example.com/v1",
    });
    expect(remoteSttKeyDraftSaveArgs(custom, "custom", "https://b.example.com/v1")).toBeNull();
    expect(remoteSttKeyDraftSaveArgs(null, "custom", "https://a.example.com/v1")).toBeNull();
  });
});
