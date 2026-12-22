import { t as uiText } from "i18next";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { SttAudioCompression } from "./SttAudioCompression";
import { SttDetails } from "./SttDetails";
import { LlmSttPromptUpdate } from "./LlmSttPromptUpdate";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { KeyRound, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react";
import { sessionToast as toast } from "@/lib/sessionToast";
import {
  commands,
  type KeyLabel,
  type LlmSttModel,
  type SttModelSelection,
  type TranscriptionProfile,
  type UpdateTranscriptionProfilePayload,
} from "@/bindings";
import { SttCliSettings } from "../post-processing/CliStatusPanel";
import { CliProcessMode } from "../post-processing/CliProcessMode";
import {
  navigateToSettingsAnchor,
  navigateToSettingsSearchTarget,
} from "@/lib/anchorNavigation";
import { getTranscriptionProfileAnchorId } from "@/lib/transcriptionProfileNavigation";
import {
  buildOpenAiReadinessSelection,
  createCredentialRequestGate,
  keyReuseDialogMessage,
  remoteSttKeyDraftContext,
  remoteSttKeyDraftSaveArgs,
  type RemoteSttKeyDraftContext,
  type RemoteSttKeyReuseOffer,
  getOpenAiCredentialAccessMode,
  planDeepgramModelChange,
  planGeminiRouteChange,
  planProviderChange,
  planRemoteInterfaceChange,
  planRemoteModelIdChange,
  planKeyReuse,
  planSonioxModelChange,
  remoteSttCustomOrigin,
  resolveActiveTranscriptionProfile,
  resolveRemoteSttProfileContext,
} from "@/lib/remoteSttProfileContext";
import { useNavigationStore } from "@/stores/navigationStore";
import { useSettings } from "../../../hooks/useSettings";
import {
  REMOTE_STT_ELEVENLABS_DEFAULT_MODEL,
  REMOTE_STT_ELEVENLABS_FILE_MODEL,
  REMOTE_STT_PRESETS,
  type RemoteSttPreset,
} from "../../../lib/constants/remoteSttProviders";
import { LANGUAGES } from "../../../lib/constants/languages";
import {
  parseAndNormalizeSonioxLanguageHints,
  SONIOX_LANGUAGE_HINTS_MAX_COUNT,
} from "../../../lib/constants/sonioxLanguages";
import { ApiKeyEditor, StoredApiKeyDisplay } from "../ApiKeyControls";
import { Button } from "../../ui/Button";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { Input } from "../../ui/Input";
import { Select, type SelectOption } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";
import { Textarea } from "../../ui/Textarea";
import { TextFileActions } from "../../ui/TextFileActions";
import { PromptEditor } from "../PromptEditor";
import { TellMeMore } from "../../ui/TellMeMore";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { GeminiEarlyFinalizationSettings } from "./GeminiEarlyFinalizationSettings";
import { getModelPromptInfo } from "../TranscriptionSystemPrompt";
import {
  GEMINI_LLM_MODEL_NAMES,
  GEMINI_LLM_ROUTE_NAMES,
  GEMINI_LLM_ROUTES,
  getGeminiLlmModel,
  type GeminiLlmRouteId,
  type GeminiLlmRowId,
} from "@/lib/remoteApiModels";
import type { ExtendedTranscriptionProfile } from "../ProfileSettingsForm";
import { profileUpdatePayload } from "../profileSettingsPayload";
import {
  ASTRA_DEFAULT_PROMPT_ID,
  LLM_STT_MODEL_NAMES,
  LLM_STT_SELECTED_PROMPT_SETTING,
  getLlmSttPrompts,
  selectLlmSttPromptUpdate,
} from "@/lib/astraPrompt";
import { useSettingsStore } from "@/stores/settingsStore";
import { getLlmSttPromptAnchorId, getLlmSttPromptEditorId } from "@/lib/transcriptionProfileNavigation";
import {
  ProfileScopedSttSettingsNotice,
  type ProfileScopedSttFeature,
} from "../models/ProfileScopedSttSettingsNotice";

const REMOTE_STT_API_KEY_INPUT_ID = "remote-stt-api-key-input";

type FallbackPreset = "openai" | "google" | "vertex" | "vercel" | "openrouter";
type FallbackApiRouteType = "open_ai" | "google" | "vertex" | "vercel" | "open_router";

const ASTRA_FALLBACK_KEYS_PREFIX = "settings.advanced.remoteStt.astra.codexApiFallback";
const ASTRA_FALLBACK_RULES_PREFIX = "settings.advanced.remoteStt.astra.fallbackRules";

type FallbackApi = {
  route: FallbackApiRouteType;
  preset: FallbackPreset;
  model: string;
  placeholderKey: string;
};

/** The two fallback chains. Gemini strings override the Astra ones where they differ. */
const FALLBACK_FAMILIES = {
  astra: {
    keysPrefix: ASTRA_FALLBACK_KEYS_PREFIX,
    rulesPrefix: ASTRA_FALLBACK_RULES_PREFIX,
    keyTarget: "astra_fallback_",
    primaryKind: "primary_codex",
    codexProfiles: true,
    api: [
      { route: "open_ai", preset: "openai", model: REMOTE_STT_PRESETS.codex.defaultModel, placeholderKey: "settings.advanced.remoteStt.astra.route.openai" },
      { route: "open_router", preset: "openrouter", model: REMOTE_STT_PRESETS.openrouter.defaultModel, placeholderKey: "settings.advanced.remoteStt.astra.route.openrouter" },
    ] as FallbackApi[],
    defaultChain: [] as FallbackApiRouteType[],
    chainField: "astra_fallback_chain",
    apiEnabledField: "astra_codex_api_fallback",
    primaryHoursField: "astra_codex_fallback_cooldown_hours",
    chainTimeoutField: "astra_fallback_chain_timeout_minutes",
    chainCommand: "change_astra_fallback_chain_setting",
    statusCommand: "get_astra_fallback_status",
  },
  gemini: {
    keysPrefix: "settings.advanced.remoteStt.geminiLlm.apiFallback",
    rulesPrefix: "settings.advanced.remoteStt.geminiLlm.fallbackRules",
    keyTarget: "gemini_fallback_",
    primaryKind: "primary_antigravity",
    codexProfiles: false,
    api: [
      { route: "google", preset: "google", model: "gemini-4-neon", placeholderKey: "settings.advanced.remoteStt.geminiLlm.route.google" },
      { route: "vertex", preset: "vertex", model: "gemini-4-neon", placeholderKey: "settings.advanced.remoteStt.geminiLlm.route.vertex" },
      { route: "vercel", preset: "vercel", model: "google/gemini-4-neon", placeholderKey: "settings.advanced.remoteStt.geminiLlm.route.vercel" },
      { route: "open_router", preset: "openrouter", model: "google/gemini-4-neon", placeholderKey: "settings.advanced.remoteStt.astra.route.openrouter" },
    ] as FallbackApi[],
    // Mirrors the backend: an unsaved chain means Google, Vertex AI, Vercel, then OpenRouter.
    defaultChain: ["google", "vertex", "vercel", "open_router"] as FallbackApiRouteType[],
    chainField: "gemini_llm_fallback_chain",
    apiEnabledField: "gemini_llm_antigravity_api_fallback",
    primaryHoursField: "gemini_llm_antigravity_fallback_cooldown_hours",
    chainTimeoutField: "gemini_llm_fallback_chain_timeout_minutes",
    chainCommand: "change_gemini_llm_fallback_chain_setting",
    statusCommand: "get_gemini_llm_fallback_status",
  },
} as const;

type FallbackFamilyId = keyof typeof FALLBACK_FAMILIES;

/** A saved key of a fallback provider; `slot` is null for its main key. */
type FallbackKey = { target: string; slot: number | null; label: KeyLabel };

const FALLBACK_KEY_CHANGE_EVENT = "astra-fallback-key-change";

const keyLabelName = (label: KeyLabel) => label.name || `unnamed key ${label.number}`;

/** Saved keys of a chain's providers, refreshed whenever one of them changes. */
function useFallbackKeys(familyId: FallbackFamilyId) {
  const [keys, setKeys] = useState<FallbackKey[]>();
  const [failed, setFailed] = useState(false);
  const refresh = useCallback(async () => {
    const family = FALLBACK_FAMILIES[familyId];
    try {
      setKeys(await invoke<FallbackKey[]>("fallback_keys_list", {
        targets: family.api.map(entry => family.keyTarget + entry.preset),
      }));
      setFailed(false);
    } catch {
      setKeys(undefined);
      setFailed(true);
    }
  }, [familyId]);
  useEffect(() => {
    void refresh();
    const onChange = () => void refresh();
    window.addEventListener(FALLBACK_KEY_CHANGE_EVENT, onChange);
    return () => window.removeEventListener(FALLBACK_KEY_CHANGE_EVENT, onChange);
  }, [refresh]);
  return { keys, failed, refresh };
}

function FallbackKeys({ editable, family: familyId }: { editable: boolean; family: FallbackFamilyId }) {
  const { t } = useTranslation();
  const { refreshSettings } = useSettings();
  const family = FALLBACK_FAMILIES[familyId];
  const text = (key: string, options?: Record<string, unknown>) =>
    String(t([family.keysPrefix + key, ASTRA_FALLBACK_KEYS_PREFIX + key], options as any));
  const { keys, failed } = useFallbackKeys(familyId);
  // `replace` is the key being replaced; without it a key is added: the main
  // one if the provider has none, an additional one otherwise. A new key has
  // no `preset` until the user picks its provider.
  const [editing, setEditing] = useState<{ preset?: FallbackPreset; replace?: FallbackKey }>();
  const keyInputId = `fallback-key-${familyId}`;
  const [draft, setDraft] = useState("");
  const [nameDraft, setNameDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [removing, setRemoving] = useState<FallbackKey | null>(null);

  const keysOf = (preset: FallbackPreset) =>
    keys?.filter(key => key.target === family.keyTarget + preset) ?? [];
  const mainKeyOf = (preset: FallbackPreset) => keysOf(preset).find(key => key.slot === null);

  const focusKeyInput = () => window.requestAnimationFrame(() => document.getElementById(keyInputId)?.focus());
  const startReplacing = (preset: FallbackPreset, replace: FallbackKey) => {
    setEditing({ preset, replace });
    setDraft("");
    setNameDraft(replace.label.name);
    focusKeyInput();
  };
  const reset = () => { setEditing(undefined); setDraft(""); setNameDraft(""); };
  const run = async (action: () => Promise<unknown>) => {
    if (!editable || saving) return false;
    setSaving(true);
    try {
      await action();
      return true;
    } catch (error) {
      toast.error(String(error));
      return false;
    } finally {
      setSaving(false);
      window.dispatchEvent(new Event(FALLBACK_KEY_CHANGE_EVENT));
    }
  };

  const save = async () => {
    if (!editing?.preset || !keys || !draft.trim()) return;
    const { preset, replace } = editing;
    const target = family.keyTarget + preset;
    const isMain = replace ? replace.slot === null : !mainKeyOf(preset);
    const saved = await run(async () => {
      if (isMain) {
        const result = await commands.remoteSttSetApiKey(draft.trim(), target, "", nameDraft.trim() || null);
        if (result.status === "error") throw new Error(result.error);
      } else {
        await invoke("fallback_key_save_extra", {
          target,
          slot: replace?.slot ?? null,
          expected: replace?.label.number ?? null,
          apiKey: draft.trim(),
          name: nameDraft.trim() || null,
        });
      }
    });
    if (saved) reset();
  };
  const rename = (key: FallbackKey, name: string) => run(() => invoke("fallback_key_rename", {
    target: key.target, slot: key.slot, expected: key.label.number, name: name.trim(),
  }));
  const remove = (key: FallbackKey) => run(async () => {
    await invoke("fallback_key_remove_extra", {
      target: key.target, slot: key.slot, expected: key.label.number,
    });
    // The routes that used this key are gone from the chains too.
    await refreshSettings();
  });

  const editor = (preset: FallbackPreset, placeholderKey: string) => (
    <div className="space-y-2">
      <Input value={nameDraft} onChange={event => setNameDraft(event.target.value)}
        aria-label={t("settings.advanced.remoteStt.apiKey.name")}
        placeholder={t("settings.advanced.remoteStt.apiKey.name")}
        autoComplete="off" maxLength={64} disabled={saving} className="w-full" />
      <ApiKeyEditor inputId={keyInputId} value={draft} onChange={setDraft} loading={saving}
        placeholder={t(placeholderKey)} onSave={() => void save()} onCancel={reset} showCancel
        hint={text(editing?.replace ? (editing.replace.slot === null ? ".shared" : ".extraHint")
          : mainKeyOf(preset) ? ".extraHint" : ".shared")} />
    </div>
  );

  const adding = editing !== undefined && !editing.replace;
  const addingTo = adding ? family.api.find(entry => entry.preset === editing.preset) : undefined;
  const rows = family.api.flatMap(entry => keysOf(entry.preset).map(key => ({ ...entry, key })));
  return (
    <div className="mx-4 mb-3 rounded-lg border border-mid-gray/30 text-sm divide-y divide-mid-gray/20">
      <div className="flex items-center gap-3 px-3 py-2">
        <KeyRound className="h-4 w-4 shrink-0 text-text/60" aria-hidden="true" />
        <div className="min-w-0 flex-1">
          <p className="font-medium">{text(".keysTitle")}</p>
          {(failed || (keys && rows.length === 0)) && (
            <p className="text-xs text-amber-500">{text(failed ? ".failed" : ".missing")}</p>
          )}
          {!editable && <p className="text-xs text-text/70">{text(".readonly")}</p>}
        </div>
        {editable && !editing && (
          <Button size="sm" variant="secondary" disabled={saving || !keys} onClick={() => setEditing({})}
            className="inline-flex shrink-0 items-center gap-1.5">
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            {text(".add")}
          </Button>
        )}
        {editable && adding && !addingTo && (
          <Button size="sm" variant="ghost" className="shrink-0" onClick={reset}>{t("common.cancel")}</Button>
        )}
      </div>
      {editable && adding && (
        <div className="space-y-3 p-3">
          <div className="flex flex-wrap items-center gap-2" role="group" aria-label={text(".chooseProvider")}>
            <span className="text-text/70">{text(".chooseProvider")}</span>
            {family.api.map(({ preset }) => (
              <button key={preset} type="button" disabled={saving} aria-pressed={editing.preset === preset}
                onClick={() => { setEditing({ preset }); focusKeyInput(); }}
                className={`cursor-pointer rounded-full border px-3 py-1 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${
                  editing.preset === preset
                    ? "border-(--accent,#9b5de5) bg-(--accent,#9b5de5)/20 text-text"
                    : "border-mid-gray/40 text-text/70 hover:border-mid-gray hover:text-text"
                }`}>
                {REMOTE_STT_PRESETS[preset].label}
              </button>
            ))}
          </div>
          {addingTo && editor(addingTo.preset, addingTo.placeholderKey)}
        </div>
      )}
      {rows.map(({ preset, placeholderKey, key }) => {
        const badge = (
          <span className="mr-2 inline-block rounded-full bg-mid-gray/20 px-2 py-0.5 text-xs text-text/70">
            {REMOTE_STT_PRESETS[preset].label}
          </span>
        );
        const replacing = editing?.replace?.target === key.target && editing.replace.slot === key.slot;
        return (
          <div key={`${key.target}:${key.slot}:${key.label.number}:${key.label.name}`} className="px-3 py-1.5">
            {!editable ? <p>{badge}{keyLabelName(key.label)}</p> : replacing ? (
              <div className="space-y-2 py-1.5">
                <p>{badge}{keyLabelName(key.label)}</p>
                {editor(preset, placeholderKey)}
              </div>
            ) : (
              <KeyNameLine
                prefix={badge}
                label={key.label}
                busy={saving || editing !== undefined}
                iconOnly
                onRename={name => rename(key, name)}
                actions={(
                  <>
                    <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.replace")} icon={RefreshCw}
                      disabled={saving || editing !== undefined} onClick={() => startReplacing(preset, key)} />
                    {key.slot !== null ? (
                      <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.delete")} icon={Trash2}
                        disabled={saving || editing !== undefined} onClick={() => setRemoving(key)} />
                    ) : <span className="w-6.5" aria-hidden="true" />}
                  </>
                )}
              />
            )}
          </div>
        );
      })}
      <ConfirmationModal
        isOpen={removing !== null}
        variant="danger"
        title={t("settings.advanced.remoteStt.apiKey.removeTitle")}
        message={removing ? text(".removeExtraMessage", { name: keyLabelName(removing.label) }) : ""}
        confirmText={t("settings.advanced.remoteStt.apiKey.delete")}
        cancelText={t("common.cancel")}
        onClose={() => setRemoving(null)}
        onConfirm={() => { if (removing) void remove(removing); }}
      />
    </div>
  );
}

type AstraFallbackRouteValue =
  | { type: "codex_profile"; profile: string }
  | { type: FallbackApiRouteType };

type AstraFallbackStepValue = {
  route: AstraFallbackRouteValue;
  /** Slot of an additional key of the provider; empty means its main key. */
  key?: number | null;
  cooldown_hours: number;
};

type AstraFallbackStatusValue = {
  step_id: string;
  kind: "primary_codex" | "primary_antigravity" | "codex_profile" | FallbackApiRouteType;
  key: number | null;
  available: boolean;
  remaining_ms: number | null;
  reason: string | null;
};

const MAX_ASTRA_FALLBACK_ROUTES = 12;

const normalizeFallbackProfile = (profile: string) => {
  const normalized = profile.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  return navigator.platform.toLowerCase().includes("win")
    ? normalized.toLowerCase()
    : normalized;
};

const fallbackStepKey = ({ route, key }: Pick<AstraFallbackStepValue, "route" | "key">) =>
  route.type === "codex_profile"
    ? `codex_profile:${normalizeFallbackProfile(route.profile)}`
    : key == null ? route.type : `${route.type}#${key}`;

const fallbackRouteLabel = (route: AstraFallbackRouteValue, text: (key: string) => string, keyName = "") => {
  if (route.type === "codex_profile") {
    const segments = route.profile.replace(/[\\/]+$/, "").split(/[\\/]/);
    const profileName = segments[segments.length - 1] || route.profile;
    return `${text(".codexProfile")} · ${profileName}`;
  }
  return text(`.${route.type}`) + (keyName && ` · ${keyName}`);
};

const clampFallbackHours = (value: string, fallback = 5) => {
  if (!value.trim()) return fallback;
  const parsed = Number(value);
  return Number.isFinite(parsed)
    ? Math.max(0, Math.min(720, Math.trunc(parsed)))
    : fallback;
};

const formatFallbackRemaining = (milliseconds: number) => {
  const totalSeconds = Math.ceil(milliseconds / 1_000);
  const days = Math.floor(totalSeconds / 86_400);
  const hours = Math.floor((totalSeconds % 86_400) / 3_600);
  const minutes = Math.floor((totalSeconds % 3_600) / 60);
  const seconds = totalSeconds % 60;
  const clock = [hours, minutes, seconds].map(value => String(value).padStart(2, "0")).join(":");
  return days > 0 ? `${days}d ${clock}` : clock;
};

function FallbackRules({ family: familyId }: { family: FallbackFamilyId }) {
  const { t } = useTranslation();
  const { settings, refreshSettings, updateSetting } = useSettings();
  const family = FALLBACK_FAMILIES[familyId];
  const text = (key: string, options?: Record<string, unknown>) =>
    String(t([family.rulesPrefix + key, ASTRA_FALLBACK_RULES_PREFIX + key], options as any));
  const isApiKind = (kind: string) => family.api.some(entry => entry.route === kind);
  const settingsValue = settings as any;
  const primaryProfileSelection = settingsValue?.post_process_cli?.codex?.profile ?? null;
  const primaryCliPath = settingsValue?.post_process_cli?.codex?.path ?? null;
  const explicitChain = Array.isArray(settingsValue?.[family.chainField])
    ? settingsValue[family.chainField] as AstraFallbackStepValue[]
    : null;
  const apiFallbackEnabled = settingsValue?.[family.apiEnabledField] ?? false;
  const globalCooldownHours = Number(settingsValue?.[family.primaryHoursField] ?? 5);
  const globalChainTimeoutMinutes = Number(settingsValue?.[family.chainTimeoutField] ?? 0);
  const { keys: apiKeys, failed: apiKeysCheckFailed, refresh: refreshApiKeys } = useFallbackKeys(familyId);
  const [profiles, setProfiles] = useState<string[]>([]);
  const [profilesReady, setProfilesReady] = useState(false);
  const [statuses, setStatuses] = useState<AstraFallbackStatusValue[]>([]);
  const [statusesLoaded, setStatusesLoaded] = useState(false);
  const [rulesOpen, setRulesOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const statusRequestSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const [primaryHoursDraft, setPrimaryHoursDraft] = useState(String(globalCooldownHours));
  const [chainTimeoutDraft, setChainTimeoutDraft] = useState(String(globalChainTimeoutMinutes));
  const [stepHoursDrafts, setStepHoursDrafts] = useState<Record<string, string>>({});

  useEffect(() => {
    const refresh = () => {
      if (!savingRef.current) {
        void fetchLatestStatuses();
      }
    };
    window.addEventListener(FALLBACK_KEY_CHANGE_EVENT, refresh);
    return () => window.removeEventListener(FALLBACK_KEY_CHANGE_EVENT, refresh);
  }, []);

  useEffect(() => {
    if (!family.codexProfiles) {
      setProfilesReady(true);
      return;
    }
    let disposed = false;
    setProfilesReady(false);
    void invoke<string[]>("get_astra_codex_fallback_profiles").then(value => {
      if (!disposed) setProfiles(value);
    }).catch(() => {
      if (!disposed) setProfiles([]);
    }).finally(() => {
      if (!disposed) setProfilesReady(true);
    });
    return () => { disposed = true; };
  }, [primaryProfileSelection, primaryCliPath]);

  const fetchLatestStatuses = async () => {
    const seq = ++statusRequestSeqRef.current;
    try {
      const value = await invoke<AstraFallbackStatusValue[]>(family.statusCommand);
      if (mountedRef.current && statusRequestSeqRef.current === seq) {
        setStatuses(value);
        setStatusesLoaded(true);
      }
    } catch {
      if (mountedRef.current && statusRequestSeqRef.current === seq) {
        setStatuses([]);
        setStatusesLoaded(true);
      }
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    void fetchLatestStatuses();
    const timer = window.setInterval(() => {
      if (!savingRef.current) {
        void fetchLatestStatuses();
      }
    }, 1_000);
    return () => {
      mountedRef.current = false;
      window.clearInterval(timer);
    };
  }, []);

  useEffect(() => {
    if (!savingRef.current) {
      void fetchLatestStatuses();
    }
  }, [apiFallbackEnabled]);

  useEffect(() => setPrimaryHoursDraft(String(globalCooldownHours)), [globalCooldownHours]);
  useEffect(() => setChainTimeoutDraft(String(globalChainTimeoutMinutes)), [globalChainTimeoutMinutes]);

  const visibleChain: AstraFallbackStepValue[] = explicitChain
    ?? family.defaultChain.map(type => ({ route: { type }, cooldown_hours: 5 }));
  const usedRoutes = new Set(visibleChain.map(fallbackStepKey));
  const availableProfiles = profiles.filter(profile => !usedRoutes.has(fallbackStepKey({
    route: { type: "codex_profile", profile },
  })));
  const savedKeysOf = (type: string) => {
    const preset = family.api.find(entry => entry.route === type)?.preset;
    return (preset && apiKeys?.filter(entry => entry.target === family.keyTarget + preset)) || [];
  };
  // The key's name is shown when it has one or the provider has several keys.
  const stepLabel = ({ route, key = null }: Pick<AstraFallbackStepValue, "route" | "key">) => {
    const saved = savedKeysOf(route.type);
    const label = saved.find(entry => entry.slot === key)?.label;
    return fallbackRouteLabel(route, text,
      label && (saved.length > 1 ? keyLabelName(label) : label.name));
  };
  // One route per saved key; the main one is offered even before a key is saved.
  const apiRouteChoices = family.api.flatMap(({ route: type }) => [
    null,
    ...savedKeysOf(type).flatMap(entry => entry.slot === null ? [] : [entry.slot]),
  ].map(key => ({ route: { type } as AstraFallbackRouteValue, key })));
  const chainReady = Boolean(settings) && profilesReady;
  const chainAtLimit = visibleChain.length >= MAX_ASTRA_FALLBACK_ROUTES;

  const saveChain = async (chain: AstraFallbackStepValue[]) => {
    if (saving || !chainReady) return;
    savingRef.current = true;
    setSaving(true);
    // Invalidate any in-flight poll and clear stale rows before mutating the chain.
    statusRequestSeqRef.current += 1;
    setStatuses([]);
    try {
      await invoke(family.chainCommand, { chain });
      await refreshSettings();
      await fetchLatestStatuses();
      setStepHoursDrafts({});
    } catch (error) {
      setStepHoursDrafts({});
      await fetchLatestStatuses();
      toast.error(String(error));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const savePrimaryCooldown = async () => {
    const hours = clampFallbackHours(primaryHoursDraft, globalCooldownHours);
    setPrimaryHoursDraft(String(hours));
    if (hours === globalCooldownHours) return;
    try {
      await updateSetting(
        family.primaryHoursField as any,
        hours as any,
        { throwOnError: true },
      );
    } catch (error) {
      toast.error(String(error));
      setPrimaryHoursDraft(String(globalCooldownHours));
    }
  };

  const saveChainTimeout = async () => {
    const parsed = Number(chainTimeoutDraft.trim());
    const minutes = Number.isFinite(parsed)
      ? Math.max(0, Math.min(720, Math.trunc(parsed)))
      : globalChainTimeoutMinutes;
    setChainTimeoutDraft(String(minutes));
    if (minutes === globalChainTimeoutMinutes) return;
    try {
      await updateSetting(
        family.chainTimeoutField as any,
        minutes as any,
        { throwOnError: true },
      );
    } catch (error) {
      toast.error(String(error));
      setChainTimeoutDraft(String(globalChainTimeoutMinutes));
    }
  };

  const addRoute = (choice: string) => {
    if (chainAtLimit) return;
    if (choice.startsWith("profile:")) {
      const profile = availableProfiles[Number(choice.slice("profile:".length))];
      if (!profile) return;
      const step: AstraFallbackStepValue = {
        route: { type: "codex_profile", profile },
        cooldown_hours: 5,
      };
      const firstApi = visibleChain.findIndex(entry => isApiKind(entry.route.type));
      const next = [...visibleChain];
      next.splice(firstApi < 0 ? next.length : firstApi, 0, step);
      void saveChain(next);
    } else {
      const step = apiRouteChoices.find(entry => fallbackStepKey(entry) === choice);
      if (step && !usedRoutes.has(choice)) {
        void saveChain([...visibleChain, { ...step, cooldown_hours: 5 }]);
      }
    }
  };

  const updateStepHours = (index: number, step: AstraFallbackStepValue, value: string) => {
    const key = fallbackStepKey(step);
    const hours = clampFallbackHours(value, step.cooldown_hours);
    setStepHoursDrafts(current => ({ ...current, [key]: String(hours) }));
    if (hours !== step.cooldown_hours) {
      void saveChain(visibleChain.map((entry, currentIndex) => currentIndex === index
        ? { ...entry, cooldown_hours: hours }
        : entry));
    }
  };

  const resetCooldown = async (status: AstraFallbackStatusValue) => {
    try {
      await invoke("reset_astra_fallback_cooldown", { stepId: status.step_id });
      await fetchLatestStatuses();
    } catch (error) {
      toast.error(String(error));
    }
  };

  const unavailableSummary = (status: AstraFallbackStatusValue) => {
    const isApi = isApiKind(status.kind);
    if (isApi && status.reason === "disabled") return text(".unavailableApiDisabled");
    if (isApi && status.reason === "not_found") return text(".unavailableMissingApiKey");
    if (status.reason === "found_not_signed_in") return text(".unavailableNotSignedIn");
    if (status.reason === "profile_unavailable") return text(".unavailableProfileMissing");
    return text(".unavailable");
  };

  const statusSummary = (status: AstraFallbackStatusValue | undefined) => {
    if (!status) return text(".checking");
    const remaining = status.remaining_ms ?? 0;
    if (!status.available) {
      const reasonText = unavailableSummary(status);
      return remaining > 0
        ? `${reasonText} · ${text(".remaining", { time: formatFallbackRemaining(remaining) })}`
        : reasonText;
    }
    if (remaining > 0) {
      return text(".remaining", { time: formatFallbackRemaining(remaining) });
    }
    return text(".available");
  };
  const primaryStatus = statuses.find(status => status.kind === family.primaryKind);
  const codexProfileStatuses = statuses.filter(status => status.kind === "codex_profile");
  const resolveStepStatus = (step: AstraFallbackStepValue, index: number) => {
    if (step.route.type !== "codex_profile") {
      return statuses.find(status => status.kind === step.route.type
        && status.key === (step.key ?? null));
    }
    const codexIndex = visibleChain
      .slice(0, index)
      .filter(candidate => candidate.route.type === "codex_profile").length;
    return codexProfileStatuses[codexIndex];
  };
  const stepStates = visibleChain.map((step, index) => ({
    step,
    label: stepLabel(step),
    status: resolveStepStatus(step, index),
  }));
  const savedApiRouteLabels = apiRouteChoices
    .filter(({ route, key }) => savedKeysOf(route.type).some(entry => entry.slot === key))
    .map(stepLabel);

  const renderFallbackStatusBanner = () => {
    const openRulesButton = (
      <button
        type="button"
        className="font-medium underline decoration-current/60 underline-offset-2 hover:decoration-current"
        onClick={() => setRulesOpen(true)}
      >
        {text(".summary.link")}
      </button>
    );

    if (visibleChain.length === 0) {
      if (apiFallbackEnabled) {
        if (apiKeys === undefined && !apiKeysCheckFailed) {
          return (
            <p role="status" className="mx-4 mb-1 text-xs text-text/70">
              {text(".summary.checking")}
            </p>
          );
        }
        if (savedApiRouteLabels.length > 0) {
          const routes = savedApiRouteLabels.join(", ");
          return (
            <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
              {text(".summary.notActiveAddSavedKeyBefore", { routes })}{" "}
              {openRulesButton}{" "}
              {text(".summary.notActiveAddSavedKeyAfter", { routes })}
            </p>
          );
        }
        return (
          <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
            {text(".summary.notReadyNeedKeyAndRouteBefore")}{" "}
            {openRulesButton}{" "}
            {text(".summary.notReadyNeedKeyAndRouteAfter")}
          </p>
        );
      }
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-text/70">
          {text(".summary.noneConfiguredBefore")}{" "}
          {openRulesButton}{" "}
          {text(".summary.noneConfiguredAfter")}
        </p>
      );
    }

    if (!statusesLoaded || saving || stepStates.some(item => !item.status)) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-text/70">
          {text(".summary.checking")}
        </p>
      );
    }

    const availableSteps = stepStates.filter(item => item.status?.available);
    const readyNowSteps = availableSteps.filter(item => (item.status?.remaining_ms ?? 0) === 0);
    const pausedSteps = availableSteps.filter(item => (item.status?.remaining_ms ?? 0) > 0);

    if (readyNowSteps.length > 0) {
      const primaryRemaining = primaryStatus?.remaining_ms ?? 0;
      if (primaryRemaining > 0) {
        const [firstStep, ...restSteps] = readyNowSteps;
        return (
          <p role="status" className="mx-4 mb-1 text-xs font-medium text-emerald-400">
            {restSteps.length === 0
              ? text(".summary.primaryPausedDirect", {
                  time: formatFallbackRemaining(primaryRemaining),
                  firstRoute: firstStep.label,
                })
              : text(".summary.primaryPausedDirectChain", {
                  time: formatFallbackRemaining(primaryRemaining),
                  firstRoute: firstStep.label,
                  nextRoutes: restSteps.map(item => item.label).join(" → "),
                })}
          </p>
        );
      }
      return (
        <p role="status" className="mx-4 mb-1 text-xs font-medium text-emerald-400">
          {text(".summary.ready", {
            routes: readyNowSteps.map(item => item.label).join(" → "),
          })}
        </p>
      );
    }

    if (pausedSteps.length > 0) {
      const nextRemaining = Math.min(
        ...pausedSteps.map(item => item.status?.remaining_ms ?? Number.MAX_SAFE_INTEGER),
      );
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
          {text(".summary.allPausedBefore", {
            time: formatFallbackRemaining(nextRemaining),
          })}{" "}
          {openRulesButton}{" "}
          {text(".summary.allPausedAfter")}
        </p>
      );
    }

    const disabledApiSteps = stepStates.filter(
      item => isApiKind(item.step.route.type) && item.status?.reason === "disabled",
    );
    if (disabledApiSteps.length > 0) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
          {text(".summary.notActiveToggleOff", {
            routes: disabledApiSteps.map(item => item.label).join(", "),
          })}
        </p>
      );
    }

    const missingKeyApiSteps = stepStates.filter(
      item => isApiKind(item.step.route.type) && item.status?.reason === "not_found",
    );
    if (missingKeyApiSteps.length > 0) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
          {text(".summary.notReadyMissingKey", {
            routes: missingKeyApiSteps.map(item => item.label).join(", "),
          })}
        </p>
      );
    }

    return (
      <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
        {text(".summary.notReadyUnavailableBefore")}{" "}
        {openRulesButton}{" "}
        {text(".summary.notReadyUnavailableAfter")}
      </p>
    );
  };

  // The number field sits inside the sentence, where the translation puts {{input}}.
  const [primaryHoursBefore, primaryHoursAfter] = text(".primaryCooldown", { input: "|" }).split("|");
  const [chainTimeoutBefore, chainTimeoutAfter] = text(".chainTimeoutMinutes", { input: "|" }).split("|");
  const [stepHoursBefore, stepHoursAfter] = text(".cooldownHours", { input: "|" }).split("|");

  return (
    <>
      {renderFallbackStatusBanner()}
      <SttDetails label={text(".title")} open={rulesOpen} onToggle={setRulesOpen}>
      <div className="mx-4 mb-3 space-y-3 rounded-lg border border-mid-gray/30 p-3 text-sm">
        <p className="text-xs text-text/70 whitespace-pre-line">{text(".description")}</p>
        {apiKeysCheckFailed && (
          <p role="status" className="flex flex-wrap items-center gap-2 text-xs text-amber-500">
            {text(".keyCheckFailed")}
            <Button size="sm" variant="ghost" onClick={() => void refreshApiKeys()}>
              {text(".retry")}
            </Button>
          </p>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <label className="flex flex-wrap items-center gap-2">
            <span>{primaryHoursBefore}</span>
            <Input type="number" min={0} max={720} step={1} className="w-24"
              value={primaryHoursDraft} onChange={event => setPrimaryHoursDraft(event.target.value)}
              onBlur={() => void savePrimaryCooldown()} />
            <span>{primaryHoursAfter}</span>
          </label>
          <span className="text-xs text-text/70">{statusSummary(primaryStatus)}</span>
          {(primaryStatus?.remaining_ms ?? 0) > 0 && (
            <Button size="sm" variant="ghost" disabled={saving} onClick={() => primaryStatus && void resetCooldown(primaryStatus)}>
              {text(".tryNow")}
            </Button>
          )}
        </div>

        <div className="space-y-1">
          <label className="flex flex-wrap items-center gap-2">
            <span>{chainTimeoutBefore}</span>
            <Input type="number" min={0} max={720} step={1} className="w-24"
              disabled={!settings} value={chainTimeoutDraft}
              onChange={event => setChainTimeoutDraft(event.target.value)}
              onBlur={() => void saveChainTimeout()} />
            <span>{chainTimeoutAfter}</span>
          </label>
          <p className="text-xs text-text/70">{text(".chainTimeoutHelp")}</p>
        </div>

        <ol className="space-y-2">
          <li className="flex flex-wrap items-center gap-2 rounded-md bg-mid-gray/5 px-2 py-2">
            <span className="font-medium">1. {text(".primary")}</span>
            <span className="text-xs text-text/70">{statusSummary(primaryStatus)}</span>
          </li>
          {visibleChain.map((step, index) => {
            const routeStatus = resolveStepStatus(step, index);
            const routeKey = fallbackStepKey(step);
            const hours = stepHoursDrafts[routeKey] ?? String(step.cooldown_hours);
            return (
              <li key={routeKey} className="flex flex-wrap items-center gap-2 rounded-md bg-mid-gray/5 px-2 py-2">
                <span className="min-w-36 flex-1 font-medium" title={step.route.type === "codex_profile" ? step.route.profile : undefined}>
                  {index + 2}. {stepLabel(step)}
                </span>
                <span className="text-xs text-text/70">{statusSummary(routeStatus)}</span>
                {(routeStatus?.remaining_ms ?? 0) > 0 && (
                  <Button size="sm" variant="ghost" disabled={saving}
                    onClick={() => routeStatus && void resetCooldown(routeStatus)}>
                    {text(".tryNow")}
                  </Button>
                )}
                <label className="flex flex-wrap items-center gap-1 text-xs">
                  <span>{stepHoursBefore}</span>
                  <Input type="number" min={0} max={720} step={1} className="w-20"
                    disabled={saving || !chainReady} value={hours}
                    onChange={event => setStepHoursDrafts(current => ({ ...current, [routeKey]: event.target.value }))}
                    onBlur={event => updateStepHours(index, step, event.target.value)} />
                  <span>{stepHoursAfter}</span>
                </label>
                <Button size="sm" variant="ghost" disabled={saving || index === 0}
                  aria-label={text(".moveUp")}
                  onClick={() => void saveChain(visibleChain.map((entry, currentIndex) =>
                    currentIndex === index - 1 ? visibleChain[index] : currentIndex === index ? visibleChain[index - 1] : entry))}>
                  ↑
                </Button>
                <Button size="sm" variant="ghost" disabled={saving || index === visibleChain.length - 1}
                  aria-label={text(".moveDown")}
                  onClick={() => void saveChain(visibleChain.map((entry, currentIndex) =>
                    currentIndex === index ? visibleChain[index + 1] : currentIndex === index + 1 ? visibleChain[index] : entry))}>
                  ↓
                </Button>
                <Button size="sm" variant="ghost" disabled={saving}
                  aria-label={text(".remove")}
                  onClick={() => void saveChain(visibleChain.filter((_, currentIndex) => currentIndex !== index))}>
                  ×
                </Button>
              </li>
            );
          })}
        </ol>

        <label className="block max-w-xl">
          <span className="sr-only">{text(".add")}</span>
          <select className="w-full rounded border border-mid-gray/40 bg-background p-2 text-sm"
            disabled={saving || !chainReady || chainAtLimit} value="" onChange={event => addRoute(event.target.value)}>
            <option value="">{chainAtLimit ? text(".limitReached") : chainReady ? text(".add") : text(".checking")}</option>
            {availableProfiles.map((profile, index) => {
              const segments = profile.replace(/[\\/]+$/, "").split(/[\\/]/);
              const profileName = segments[segments.length - 1] || profile;
              return <option key={profile} value={`profile:${index}`} title={profile}>
                {text(".codexProfile")} · {profileName}
              </option>;
            })}
            {apiRouteChoices.map(entry => {
              const value = fallbackStepKey(entry);
              return !usedRoutes.has(value)
                && <option key={value} value={value}>{stepLabel(entry)}</option>;
            })}
          </select>
        </label>
      </div>
    </SttDetails>
    </>
  );
}

interface RemoteSttSettingsProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
  hideProviderSelector?: boolean;
  hideRemoteInterfaceSelector?: boolean;
}

type RemoteSttInterfaceId =
  | "groq"
  | "gemini_transcribe"
  | "gemini_live"
  | "reson8"
  | "elevenlabs"
  | "astra_codex"
  | "astra_openai"
  | "astra_openrouter"
  | `${GeminiLlmRowId}_${GeminiLlmRouteId}`
  | "openai_transcribe"
  | "openai_live_transcribe"
  | "openai_realtime_whisper"
  | "openai_realtime_agent_legacy"
  | "openai_realtime_agent"
  | "openai_realtime_translate"
  | "openai_other"
  | "custom";

const REALTIME_AGENT_PROMPT_TEMPLATE =
  "Additional context for speech-to-text transcription. Current language setting: ${language}. Translate to English: ${translate_to_english}. Preserve the speaker's language unless translation is enabled. Use context to create proper punctuation and fix recognition errors only when the intended words are recoverable from audio and context. If speech is not recoverable because of microphone noise, speech defects, or background noise, use [⚠️inaudible⚠️] instead of guessing. The user may provide custom words that are rare in the language; try to recognize them properly. Make sure to properly recognize names, product names, and vocabulary exactly when recognizable.";

const SONIOX_DEFAULT_REALTIME_MODEL = "stt-rt-v6";
const SONIOX_DEFAULT_ASYNC_MODEL = "stt-async-v6";
const SONIOX_ASYNC_MODEL_MAX_CHARS = 32;
const SONIOX_DEPRECATED_REALTIME_MODEL = "stt-rt-v5";

// Mirrors SonioxRealtimeManager::model_supports_endpoint_sensitivity.
const sonioxModelSupportsEndpointSensitivity = (model: string) => {
  const version = /^stt-rt-v(\d+)$/.exec(model.trim())?.[1];
  return version !== undefined && Number(version) >= 5;
};

type PersistentHintInputProps = React.ComponentProps<typeof Input> & {
  hint: React.ReactNode;
  hintClassName?: string;
  inputPaddingClassName?: string;
};

const PersistentHintInput: React.FC<PersistentHintInputProps> = ({
  className = "",
  disabled,
  hint,
  hintClassName = "",
  inputPaddingClassName = "pr-28",
  ...props
}) => (
  <div className="relative">
    <Input
      {...props}
      disabled={disabled}
      className={`w-full ${inputPaddingClassName} ${className}`}
    />
    <span
      aria-hidden="true"
      className={`pointer-events-none absolute right-3 top-1/2 -translate-y-1/2 select-none text-xs font-medium ${
        disabled ? "text-mid-gray/25" : "text-mid-gray/45"
      } ${hintClassName}`}
    >
      {hint}
    </span>
  </div>
);

const KeyIconButton: React.FC<{
  label: string; icon: typeof Pencil; disabled: boolean; onClick: () => void;
}> = ({ label, icon: Icon, disabled, onClick }) => (
  <button type="button" title={label} aria-label={label} disabled={disabled} onClick={onClick}
    className="cursor-pointer rounded-md p-1.5 text-text/60 transition-colors hover:bg-mid-gray/20 hover:text-text disabled:cursor-not-allowed disabled:opacity-40">
    <Icon className="h-3.5 w-3.5" aria-hidden="true" />
  </button>
);

/**
 * One saved key: its name as plain text with a Rename button. Rename swaps the
 * text for an input (Enter saves, Escape cancels). `actions` are extra buttons.
 */
const KeyNameLine: React.FC<{
  prefix: React.ReactNode;
  label: KeyLabel;
  busy: boolean;
  onRename: (name: string) => Promise<boolean>;
  actions?: React.ReactNode;
  iconOnly?: boolean;
}> = ({ prefix, label, busy, onRename, actions, iconOnly }) => {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(label.name);
  const shownName = keyLabelName(label);
  const cancel = () => {
    setDraft(label.name);
    setEditing(false);
  };
  return (
    <div className="flex flex-wrap items-center gap-2 text-sm">
      {editing ? (
        <form
          className="flex min-w-0 flex-1 items-center gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            void onRename(draft).then((renamed) => renamed && setEditing(false));
          }}
        >
          <Input
            autoFocus
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                cancel();
              }
            }}
            aria-label={t("settings.advanced.remoteStt.apiKey.name")}
            placeholder={`unnamed key ${label.number}`}
            autoComplete="off"
            maxLength={64}
            disabled={busy}
            className="min-w-0 flex-1"
          />
          <Button type="submit" variant="secondary" size="sm" disabled={busy}>
            {t("settings.advanced.remoteStt.apiKey.save")}
          </Button>
          <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={cancel}>
            {t("settings.advanced.remoteStt.apiKey.cancel")}
          </Button>
        </form>
      ) : (
        <>
          <span className="min-w-0 flex-1 break-words">
            {prefix}
            {shownName}
          </span>
          {!iconOnly && actions}
          {iconOnly ? (
            <KeyIconButton label={t("settings.advanced.remoteStt.apiKey.rename")} icon={Pencil}
              disabled={busy} onClick={() => setEditing(true)} />
          ) : (
            <Button variant="ghost" size="sm" disabled={busy} onClick={() => setEditing(true)}>
              {t("settings.advanced.remoteStt.apiKey.rename")}
            </Button>
          )}
          {iconOnly && actions}
        </>
      )}
    </div>
  );
};

const resolveRealtimeAgentPrompt = (prompt?: string | null) =>
  prompt?.trim() ? prompt : REALTIME_AGENT_PROMPT_TEMPLATE;

const applyRealtimeAgentPromptVars = (
  template: string,
  language: string,
  translateToEnglish: boolean,
) =>
  template
    .split("${language}")
    .join(language || "auto")
    .split("${translate_to_english}")
    .join(String(translateToEnglish));

const getLanguageLabel = (value: string) => {
  const normalized = value || "auto";
  const option = LANGUAGES.find((language) => language.value === normalized);
  return option ? `${option.label} (${normalized})` : normalized;
};

const buildProfileUpdatePayload = (
  profile: TranscriptionProfile,
  overrides: Partial<{
    systemPrompt: string;
    sttPromptOverrideEnabled: boolean;
  }>,
): UpdateTranscriptionProfilePayload => profileUpdatePayload(profile as ExtendedTranscriptionProfile, {
  system_prompt: overrides.systemPrompt ?? profile.system_prompt,
  stt_prompt_override_enabled: overrides.sttPromptOverrideEnabled ?? profile.stt_prompt_override_enabled,
});

export const RemoteSttSettings: React.FC<RemoteSttSettingsProps> = ({
  descriptionMode = "tooltip",
  grouped = false,
  hideProviderSelector = false,
  hideRemoteInterfaceSelector = false,
}) => {
  const { t } = useTranslation();
  const {
    settings,
    isUpdating,
    updateSetting,
    refreshSettings,
    setTranscriptionProvider,
    updateRemoteSttBaseUrl,
    updateRemoteSttModelId,
    updateRemoteSttDebugCapture,
    updateRemoteSttDebugMode,
  } = useSettings();

  const remoteSettings = settings?.remote_stt;
  const activeProfileId = settings?.active_profile_id ?? "default";
  const activeProfile = useMemo<TranscriptionProfile | null>(
    () => resolveActiveTranscriptionProfile(settings),
    [settings],
  );
  const remoteContext = useMemo(
    () => resolveRemoteSttProfileContext(settings, activeProfile),
    [settings, activeProfile],
  );
  const {
    isProfileScoped,
    provider,
    remotePreset,
    effectiveRemoteModelId,
    effectiveSonioxModel: sonioxModel,
    effectiveDeepgramModel: deepgramModel,
    effectiveRemoteBaseUrl,
    allowInsecureHttp: remoteAllowInsecureHttp,
    canMutateOpenAiCredentials,
    canEditCustomEndpoint,
  } = remoteContext;
  const openAiCredentialAccessMode =
    getOpenAiCredentialAccessMode(remoteContext);
  const sonioxTimeout = Number((settings as any)?.soniox_timeout_seconds ?? 30);
  const sonioxLiveEnabled = Boolean(
    (settings as any)?.soniox_live_enabled ?? true,
  );
  const sonioxOptimizeDeliveryPreconnectEnabled = Boolean(
    (settings as any)?.soniox_optimize_delivery_preconnect_enabled ?? false,
  );
  const sonioxLanguageHints = ((settings as any)?.soniox_language_hints ??
    ["en"]) as string[];
  const sonioxUseProfileLanguageHintOnly = Boolean(
    (settings as any)?.soniox_use_profile_language_hint_only ?? false,
  );
  const sonioxLanguageHintsStrict = Boolean(
    (settings as any)?.soniox_language_hints_strict ?? false,
  );
  const sonioxEnableEndpointDetection = Boolean(
    (settings as any)?.soniox_enable_endpoint_detection ?? true,
  );
  const sonioxMaxEndpointDelayMs = Number(
    (settings as any)?.soniox_max_endpoint_delay_ms ?? 2000,
  );
  const sonioxEndpointSensitivity = Number(
    (settings as any)?.soniox_endpoint_sensitivity ?? 0,
  );
  const sonioxEnableLanguageIdentification = Boolean(
    (settings as any)?.soniox_enable_language_identification ?? true,
  );
  const sonioxKeepaliveSeconds = Number(
    (settings as any)?.soniox_keepalive_interval_seconds ?? 10,
  );
  const sonioxLiveFinalizeTimeoutMs = Number(
    (settings as any)?.soniox_live_finalize_timeout_ms ?? 500,
  );
  const sonioxLiveInstantStop = Boolean(
    (settings as any)?.soniox_live_instant_stop ?? false,
  );
  const deepgramTimeout = Number(
    (settings as any)?.deepgram_timeout_seconds ?? 3600,
  );
  const deepgramLiveEnabled = Boolean(
    (settings as any)?.deepgram_live_enabled ?? true,
  );
  const deepgramKeepaliveSeconds = Number(
    (settings as any)?.deepgram_keepalive_interval_seconds ?? 5,
  );
  const deepgramLiveFinalizeTimeoutMs = Number(
    (settings as any)?.deepgram_live_finalize_timeout_ms ?? 1200,
  );
  const deepgramLiveInstantStop = Boolean(
    (settings as any)?.deepgram_live_instant_stop ?? false,
  );
  const deepgramInterimResults = Boolean(
    (settings as any)?.deepgram_interim_results ?? true,
  );
  const deepgramSmartFormat = Boolean(
    (settings as any)?.deepgram_smart_format ?? true,
  );
  const astraCodexProcessMode: string =
    (settings as any)?.astra_codex_process_mode ?? "on_press";
  const astraCodexIdleTimeoutMinutes = Number(
    (settings as any)?.astra_codex_idle_timeout_minutes ?? 10,
  );
  const astraFastMode = Boolean((settings as any)?.astra_fast_mode ?? false);
  const astraCodexApiFallback = Boolean(
    (settings as any)?.astra_codex_api_fallback ?? false,
  );
  const geminiProcessMode: string =
    (settings as any)?.gemini_llm_antigravity_process_mode ?? "on_press";
  const geminiIdleTimeoutMinutes = Number(
    (settings as any)?.gemini_llm_antigravity_idle_timeout_minutes ?? 10,
  );
  const geminiApiFallback = Boolean(
    (settings as any)?.gemini_llm_antigravity_api_fallback ?? false,
  );
  const elevenLabsNoVerbatim = Boolean(
    (settings as any)?.elevenlabs_stt_no_verbatim ?? false,
  );
  const elevenLabsNumbersAsDigits = Boolean(
    (settings as any)?.elevenlabs_stt_numbers_as_digits ?? false,
  );
  const elevenLabsTagAudioEvents = Boolean(
    (settings as any)?.elevenlabs_stt_tag_audio_events ?? false,
  );
  const elevenLabsZeroRetention =
    settings?.elevenlabs_stt_zero_retention ?? false;
  const deepgramEndpointingEnabled = Boolean(
    (settings as any)?.deepgram_endpointing_enabled ?? true,
  );
  const deepgramEndpointingMs = Number(
    (settings as any)?.deepgram_endpointing_ms ?? 400,
  );
  const openAiRealtimeWhisperDelay = String(
    (settings as any)?.openai_realtime_whisper_delay ?? "low",
  );
  const openAiRealtimeWhisperKeywords = String(
    (settings as any)?.openai_realtime_whisper_keywords ?? "",
  );
  const openAiRealtimeWhisperFlattenEnabled = Boolean(
    (settings as any)?.openai_realtime_whisper_flatten_enabled ?? false,
  );
  const isRemoteOpenAiProvider = provider === "remote_openai_compatible";
  const isSonioxProvider = provider === "remote_soniox";
  const isDeepgramProvider = provider === "remote_deepgram";
  const isCloudProvider =
    isRemoteOpenAiProvider || isSonioxProvider || isDeepgramProvider;
  const canEditCredentials =
    isSonioxProvider || isDeepgramProvider || canMutateOpenAiCredentials;
  // Custom API keys are saved per server, so a new server origin is a new
  // credential context: results for the previous server must not apply to it.
  const customKeyOrigin =
    isRemoteOpenAiProvider && remotePreset === "custom"
      ? remoteSttCustomOrigin(effectiveRemoteBaseUrl)
      : "";
  const credentialContextKey = `${activeProfileId}|${provider}|${
    isRemoteOpenAiProvider ? remotePreset : ""
  }|${isRemoteOpenAiProvider ? remoteContext.globalRemotePreset : ""}|${customKeyOrigin}`;
  const credentialRequestGateRef = useRef(createCredentialRequestGate());
  credentialRequestGateRef.current.setContext(credentialContextKey);
  const keyStatusRequestIdRef = useRef(0);
  const trimmedSonioxModel = sonioxModel.trim();
  const isKnownSonioxPreset =
    trimmedSonioxModel === SONIOX_DEFAULT_REALTIME_MODEL ||
    trimmedSonioxModel === SONIOX_DEFAULT_ASYNC_MODEL;
  const derivedSonioxModelMode = isKnownSonioxPreset
    ? trimmedSonioxModel
    : "custom";
  const isSonioxRealtimeModel = trimmedSonioxModel.startsWith("stt-rt");
  const showSonioxRealtimeModelUpgrade =
    trimmedSonioxModel === SONIOX_DEPRECATED_REALTIME_MODEL;
  const isSonioxAsyncModel = trimmedSonioxModel.startsWith("stt-async");
  const geminiLlm = getGeminiLlmModel(remotePreset, effectiveRemoteModelId);
  const currentRemoteInterface: RemoteSttInterfaceId =
    geminiLlm
      ? `${geminiLlm.rowId}_${geminiLlm.route}`
    : remotePreset === "groq"
      ? "groq"
      : remotePreset === "vercel" || remotePreset === "google"
        ? (effectiveRemoteModelId === "google/gemini-3.5-transcribe-live" ||
           effectiveRemoteModelId === "gemini-3.5-transcribe-live"
          ? "gemini_live"
          : "gemini_transcribe")
      : remotePreset === "reson8"
        ? "reson8"
      : remotePreset === "elevenlabs"
        ? "elevenlabs"
      : remotePreset === "codex"
        ? "astra_codex"
      : remotePreset === "openrouter"
        ? "astra_openrouter"
      : remotePreset === "custom"
        ? "custom"
        : effectiveRemoteModelId === "gpt-6.3-astra"
          ? "astra_openai"
        : effectiveRemoteModelId === "gpt-transcribe"
          ? "openai_transcribe"
        : effectiveRemoteModelId === "gpt-live-transcribe"
          ? "openai_live_transcribe"
        : effectiveRemoteModelId === "gpt-realtime-whisper"
          ? "openai_realtime_whisper"
        : effectiveRemoteModelId === "gpt-realtime-2"
          ? "openai_realtime_agent_legacy"
        : effectiveRemoteModelId === "gpt-realtime-translate"
          ? "openai_realtime_translate"
        : effectiveRemoteModelId === "gpt-realtime-2.1"
          ? "openai_realtime_agent"
          : "openai_other";
  const isAstraInterface = currentRemoteInterface.startsWith("astra_");
  const llmSttModel: LlmSttModel | null = isAstraInterface ? "astra" : (geminiLlm?.rowId ?? null);
  const isCodexPreset = isRemoteOpenAiProvider && remotePreset === "codex";
  const isAntigravityPreset =
    isRemoteOpenAiProvider && remotePreset === "antigravity";
  // Routes that run a signed-in local CLI: no API key and no server address.
  const isCliSignInPreset = isCodexPreset || isAntigravityPreset;
  const geminiModelDisplayName =
    currentRemoteInterface === "gemini_live"
      ? "Gemini 3.5 Transcribe Live"
      : "Gemini 3.5 Transcribe";
  const remoteApiKeyTitle =
    remotePreset === "vercel"
      ? "Vercel AI Gateway API Key"
      : remotePreset === "google"
        ? "Google Gemini API Key"
    : remotePreset === "vertex"
      ? "Vertex AI API Key"
    : currentRemoteInterface === "reson8"
      ? "Reson8 API Key"
    : currentRemoteInterface === "elevenlabs"
      ? t(
          "settings.advanced.remoteStt.elevenlabs.apiKeyTitle",
          "ElevenLabs STT API Key",
        )
    : remotePreset === "openrouter"
      ? "OpenRouter API Key"
    : currentRemoteInterface === "groq"
      ? "Groq API Key"
      : currentRemoteInterface === "custom"
        ? "Custom Remote API Key"
        : "OpenAI API Key";
  const remoteApiKeyDescription =
    remotePreset === "vercel"
      ? "Stored separately for Vercel AI Gateway in Windows Credential Manager."
      : remotePreset === "google"
        ? "Stored separately for Google Gemini API in Windows Credential Manager."
    : remotePreset === "vertex"
      ? "Stored separately for Vertex AI in Windows Credential Manager."
    : currentRemoteInterface === "reson8"
      ? "Stored separately for Reson8 in Windows Credential Manager."
    : currentRemoteInterface === "elevenlabs"
      ? t(
          "settings.advanced.remoteStt.elevenlabs.apiKeyDescription",
          "Stored separately for ElevenLabs STT, independently of ElevenLabs TTS keys.",
        )
    : remotePreset === "openrouter"
      ? "Stored separately for OpenRouter speech-to-text in Windows Credential Manager."
    : currentRemoteInterface === "groq"
      ? "Stored separately for Groq in Windows Credential Manager."
      : currentRemoteInterface === "custom"
        ? "Stored separately for the Custom remote endpoint in Windows Credential Manager."
        : "Stored separately for OpenAI in Windows Credential Manager.";
  const activeProfileUsesSttPrompt = Boolean(
    activeProfile?.stt_prompt_override_enabled,
  );
  const effectiveRealtimePromptModelId =
    effectiveRemoteModelId.trim() || "gpt-realtime-2.1";
  const globalRealtimeAgentPrompt =
    settings?.transcription_prompts?.[effectiveRealtimePromptModelId] ?? "";
  const storedRealtimeAgentPrompt = activeProfileUsesSttPrompt
    ? activeProfile?.system_prompt ?? ""
    : globalRealtimeAgentPrompt;
  const effectiveRealtimeAgentPrompt = resolveRealtimeAgentPrompt(
    storedRealtimeAgentPrompt,
  );
  const realtimeAgentPromptSource = activeProfileUsesSttPrompt
    ? `Profile: ${activeProfile?.name ?? activeProfileId}`
    : "Global model prompt";
  const [realtimeAgentPromptDraft, setRealtimeAgentPromptDraft] = useState(
    effectiveRealtimeAgentPrompt,
  );
  const [isSavingRealtimeAgentPrompt, setIsSavingRealtimeAgentPrompt] =
    useState(false);
  const realtimeAgentPromptDirty =
    realtimeAgentPromptDraft !== effectiveRealtimeAgentPrompt;
  const effectiveRealtimeAgentLanguage =
    activeProfile?.language ?? settings?.selected_language ?? "auto";
  const effectiveRealtimeAgentTranslateToEnglish =
    activeProfile?.translate_to_english ?? Boolean(settings?.translate_to_english);
  const realtimeLanguageSettingSource = activeProfile
    ? `Active profile: ${activeProfile.name}`
    : "Global language settings";
  const realtimeTranslateOutputTarget = effectiveRealtimeAgentTranslateToEnglish
    ? "English (en)"
    : effectiveRealtimeAgentLanguage === "auto"
      ? "OS input language at recording time (Auto)"
      : effectiveRealtimeAgentLanguage === "os_input"
        ? "OS input language at recording time"
        : getLanguageLabel(effectiveRealtimeAgentLanguage);
  const realtimeAgentLanguageForPreview =
    effectiveRealtimeAgentLanguage === "os_input"
      ? "OS input language at recording time"
      : effectiveRealtimeAgentLanguage;
  const resolvedRealtimeAgentPromptPreview = useMemo(
    () =>
      applyRealtimeAgentPromptVars(
        realtimeAgentPromptDraft,
        realtimeAgentLanguageForPreview,
        effectiveRealtimeAgentTranslateToEnglish,
      ),
    [
      realtimeAgentPromptDraft,
      realtimeAgentLanguageForPreview,
      effectiveRealtimeAgentTranslateToEnglish,
    ],
  );
  const realtimeAgentInstructionPreview = useMemo(() => {
    const task = effectiveRealtimeAgentTranslateToEnglish
      ? "Translate the user's spoken audio into English."
      : "Transcribe the user's spoken audio in the original language.";
    const languageHint =
      realtimeAgentLanguageForPreview.trim() &&
      realtimeAgentLanguageForPreview !== "auto"
        ? `\nLanguage hint: ${realtimeAgentLanguageForPreview}.`
        : "";
    const promptHint = resolvedRealtimeAgentPromptPreview.trim()
      ? `\nAdditional STT instructions/context: ${resolvedRealtimeAgentPromptPreview.trim()}`
      : "";

    return (
      "You are being used as a speech-to-text engine inside AivoRelay STT application. " +
      `${task} Output ONLY the final transcript text. Do not answer the speaker, ` +
      "summarize, explain, add labels, add Markdown, or mention that you are an AI. " +
      `If a word is unclear, use [⚠️inaudible⚠️].${languageHint}${promptHint}`
    );
  }, [
    effectiveRealtimeAgentTranslateToEnglish,
    realtimeAgentLanguageForPreview,
    resolvedRealtimeAgentPromptPreview,
  ]);

  const [baseUrlInput, setBaseUrlInput] = useState(
    effectiveRemoteBaseUrl,
  );
  const [openAiRealtimeWhisperKeywordsInput, setOpenAiRealtimeWhisperKeywordsInput] =
    useState(openAiRealtimeWhisperKeywords);
  const [modelIdInput, setModelIdInput] = useState(effectiveRemoteModelId);
  const [customModelId, setCustomModelId] = useState(
    remotePreset === "custom" ? effectiveRemoteModelId : "",
  );
  const [sonioxModelMode, setSonioxModelMode] = useState(derivedSonioxModelMode);
  const [customSonioxModelInput, setCustomSonioxModelInput] = useState<string>(
    isKnownSonioxPreset ? "" : sonioxModel,
  );
  const [sonioxTimeoutInput, setSonioxTimeoutInput] = useState(
    String(sonioxTimeout),
  );
  const [astraCodexIdleTimeoutInput, setAstraCodexIdleTimeoutInput] = useState(
    String(astraCodexIdleTimeoutMinutes),
  );
  const [geminiIdleTimeoutInput, setGeminiIdleTimeoutInput] = useState(
    String(geminiIdleTimeoutMinutes),
  );
  const [sonioxLanguageHintsInput, setSonioxLanguageHintsInput] = useState(
    sonioxLanguageHints.join(", "),
  );
  const [sonioxMaxEndpointDelayMsInput, setSonioxMaxEndpointDelayMsInput] =
    useState(String(sonioxMaxEndpointDelayMs));
  const [sonioxEndpointSensitivityInput, setSonioxEndpointSensitivityInput] =
    useState(String(sonioxEndpointSensitivity));
  const [sonioxKeepaliveSecondsInput, setSonioxKeepaliveSecondsInput] =
    useState(String(sonioxKeepaliveSeconds));
  const [sonioxLiveFinalizeTimeoutInput, setSonioxLiveFinalizeTimeoutInput] =
    useState(String(sonioxLiveFinalizeTimeoutMs));
  const [deepgramModelInput, setDeepgramModelInput] = useState(deepgramModel);
  const [deepgramTimeoutInput, setDeepgramTimeoutInput] = useState(
    String(deepgramTimeout),
  );
  const [deepgramKeepaliveSecondsInput, setDeepgramKeepaliveSecondsInput] =
    useState(String(deepgramKeepaliveSeconds));
  const [deepgramLiveFinalizeTimeoutInput, setDeepgramLiveFinalizeTimeoutInput] =
    useState(String(deepgramLiveFinalizeTimeoutMs));
  const [deepgramEndpointingMsInput, setDeepgramEndpointingMsInput] = useState(
    String(deepgramEndpointingMs),
  );
  const openAiRealtimeWhisperKeywordLines = useMemo(
    () =>
      openAiRealtimeWhisperKeywordsInput
        .split(/\r?\n/)
        .map((keyword) => keyword.trim())
        .filter((keyword) => keyword.length > 0),
    [openAiRealtimeWhisperKeywordsInput],
  );
  const invalidOpenAiRealtimeKeywords = useMemo(
    () =>
      openAiRealtimeWhisperKeywordLines.filter((keyword) =>
        /[<>\r\n]/.test(keyword),
      ),
    [openAiRealtimeWhisperKeywordLines],
  );
  const parsedSonioxLanguageHintsInput = useMemo(
    () => parseAndNormalizeSonioxLanguageHints(sonioxLanguageHintsInput),
    [sonioxLanguageHintsInput],
  );
  const sonioxLanguageHintCount =
    parsedSonioxLanguageHintsInput.normalized.length;
  const sonioxLanguageHintsOverLimit =
    sonioxLanguageHintCount > SONIOX_LANGUAGE_HINTS_MAX_COUNT;
  const customSonioxModelIsAsync = customSonioxModelInput
    .trim()
    .toLowerCase()
    .startsWith("stt-async");
  const customSonioxModelLength = customSonioxModelInput.trim().length;

  const [apiKeyInput, setApiKeyInput] = useState("");
  const [hasApiKey, setHasApiKey] = useState(false);
  const keyPreset = isSonioxProvider ? "soniox" : isDeepgramProvider ? "deepgram" : remotePreset;
  const keyUrl = keyPreset === "custom" ? effectiveRemoteBaseUrl : "";
  const draftUrl = canEditCustomEndpoint ? baseUrlInput : keyUrl;
  const [keyDraft, setKeyDraft] = useState<RemoteSttKeyDraftContext | null>(null);
  const [newKeyName, setNewKeyName] = useState("");
  const [offers, setOffers] = useState<RemoteSttKeyReuseOffer[]>([]);
  const [reuseOpen, setReuseOpen] = useState(true);
  const [sourceIndex, setSourceIndex] = useState(0);
  const customKeyReuseOffer = offers[sourceIndex] ?? null;
  type KeyRow = { preset: string; url: string; target: string; label: KeyLabel };
  const [keyRows, setKeyRows] = useState<KeyRow[]>([]);
  const [removing, setRemoving] = useState<KeyRow | null>(null);
  const [keyRefresh, setKeyRefresh] = useState(0);
  const reloadKeys = () => setKeyRefresh((revision) => revision + 1);
  const keyTarget = isSonioxProvider ? "Soniox" : isDeepgramProvider ? "Deepgram"
    : remotePreset === "custom" ? customKeyOrigin : REMOTE_STT_PRESETS[remotePreset].label;
  const activeKey = keyRows.find((row) => row.preset === keyPreset && row.url === keyUrl);
  const oldKeys = keyRows.filter((row) => row.preset.startsWith("legacy_"));
  // ConfirmationModal calls onConfirm and then onClose; this flag keeps the
  // confirm path from also being treated as "Enter another".
  const customKeyReuseConfirmedRef = useRef(false);
  const [apiKeyLoading, setApiKeyLoading] = useState(false);
  const [isEditingKey, setIsEditingKey] = useState(false);
  const [hasKeyStatusLoaded, setHasKeyStatusLoaded] = useState(false);
  const [isUpgradingSonioxModel, setIsUpgradingSonioxModel] = useState(false);
  const sonioxRealtimeControlsEnabled =
    sonioxModelMode === "custom" || isSonioxRealtimeModel;
  const sonioxEndpointSensitivityEnabled =
    sonioxRealtimeControlsEnabled &&
    sonioxModelSupportsEndpointSensitivity(trimmedSonioxModel);

  const [debugLines, setDebugLines] = useState<string[]>([]);
  const [connectionStatus, setConnectionStatus] = useState<
    "idle" | "checking" | "success" | "error"
  >("idle");
  const [connectionMessage, setConnectionMessage] = useState<string | null>(
    null,
  );

  const debugCapture = remoteSettings?.debug_capture ?? false;
  const debugMode = remoteSettings?.debug_mode ?? "normal";
  const debugCap = debugMode === "verbose" ? 300 : 50;

  useEffect(() => {
    setBaseUrlInput(effectiveRemoteBaseUrl);
  }, [effectiveRemoteBaseUrl]);

  useEffect(() => {
    setRealtimeAgentPromptDraft(effectiveRealtimeAgentPrompt);
  }, [effectiveRealtimeAgentPrompt]);

  useEffect(() => {
    setOpenAiRealtimeWhisperKeywordsInput(openAiRealtimeWhisperKeywords);
  }, [openAiRealtimeWhisperKeywords]);

  useEffect(() => {
    setModelIdInput(effectiveRemoteModelId);
  }, [effectiveRemoteModelId]);

  useEffect(() => {
    if (remotePreset === "custom") {
      setCustomModelId(effectiveRemoteModelId);
    }
  }, [remotePreset, effectiveRemoteModelId]);

  useEffect(() => {
    setSonioxModelMode(derivedSonioxModelMode);
    setCustomSonioxModelInput(isKnownSonioxPreset ? "" : sonioxModel);
  }, [sonioxModel, isKnownSonioxPreset, derivedSonioxModelMode]);

  useEffect(() => {
    setSonioxTimeoutInput(String(sonioxTimeout));
  }, [sonioxTimeout]);

  useEffect(() => {
    setAstraCodexIdleTimeoutInput(String(astraCodexIdleTimeoutMinutes));
  }, [astraCodexIdleTimeoutMinutes]);

  useEffect(() => {
    setGeminiIdleTimeoutInput(String(geminiIdleTimeoutMinutes));
  }, [geminiIdleTimeoutMinutes]);

  useEffect(() => {
    setSonioxLanguageHintsInput(sonioxLanguageHints.join(", "));
  }, [sonioxLanguageHints]);

  useEffect(() => {
    setSonioxMaxEndpointDelayMsInput(String(sonioxMaxEndpointDelayMs));
  }, [sonioxMaxEndpointDelayMs]);

  useEffect(() => {
    setSonioxEndpointSensitivityInput(String(sonioxEndpointSensitivity));
  }, [sonioxEndpointSensitivity]);

  useEffect(() => {
    setSonioxKeepaliveSecondsInput(String(sonioxKeepaliveSeconds));
  }, [sonioxKeepaliveSeconds]);

  useEffect(() => {
    setSonioxLiveFinalizeTimeoutInput(String(sonioxLiveFinalizeTimeoutMs));
  }, [sonioxLiveFinalizeTimeoutMs]);

  useEffect(() => {
    setDeepgramModelInput(deepgramModel);
  }, [deepgramModel]);

  useEffect(() => {
    setDeepgramTimeoutInput(String(deepgramTimeout));
  }, [deepgramTimeout]);

  useEffect(() => {
    setDeepgramKeepaliveSecondsInput(String(deepgramKeepaliveSeconds));
  }, [deepgramKeepaliveSeconds]);

  useEffect(() => {
    setDeepgramLiveFinalizeTimeoutInput(String(deepgramLiveFinalizeTimeoutMs));
  }, [deepgramLiveFinalizeTimeoutMs]);

  useEffect(() => {
    setDeepgramEndpointingMsInput(String(deepgramEndpointingMs));
  }, [deepgramEndpointingMs]);

  useEffect(() => {
    setApiKeyInput("");
    setNewKeyName("");
    setKeyDraft(null);
    setRemoving(null);
    setReuseOpen(true);
    setKeyRows([]);
    setIsEditingKey(false);
    setApiKeyLoading(false);
    setHasApiKey(false);
    setOffers([]);
    setHasKeyStatusLoaded(false);
    setConnectionStatus("idle");
    setConnectionMessage(null);
  }, [credentialContextKey]);

  useEffect(() => {
    if (!isCloudProvider || !canEditCredentials) return;
    let cancelled = false;
    const load = async () => {
      const rows: KeyRow[] = [];
      const targets = [
        { preset: "legacy_custom", url: "", target: t("settings.advanced.remoteStt.apiKey.oldCustom") },
        { preset: "legacy_shared", url: "", target: t("settings.advanced.remoteStt.apiKey.oldShared") },
      ];
      if (keyPreset !== "custom" || customKeyOrigin) {
        targets.unshift({ preset: keyPreset, url: keyUrl, target: keyTarget });
      }
      for (const target of targets) {
        const result = await commands.remoteSttKeyLabel(target.preset, target.url, null, null);
        if (cancelled) return;
        if (result.status === "error") {
          toast.error(result.error);
        } else if (result.data) {
          rows.push({ ...target, label: result.data });
        }
      }
      setKeyRows(rows);
    };
    void load().catch((error) => { if (!cancelled) toast.error(String(error)); });
    return () => { cancelled = true; };
  }, [credentialContextKey, keyRefresh, keyTarget, keyUrl, keyPreset, canEditCredentials, isCloudProvider, customKeyOrigin, t]);

  useEffect(() => {
    keyStatusRequestIdRef.current += 1;
    const requestId = keyStatusRequestIdRef.current;
    const isCurrentContext = credentialRequestGateRef.current.capture();
    let cancelled = false;

    const isStale = () =>
      cancelled ||
      keyStatusRequestIdRef.current !== requestId ||
      !isCurrentContext();

    if (!isCloudProvider) {
      setHasApiKey(false);
      setHasKeyStatusLoaded(true);
      return () => {
        cancelled = true;
      };
    }

    if (
      isRemoteOpenAiProvider &&
      openAiCredentialAccessMode === "unavailable_custom"
    ) {
      setHasApiKey(false);
      setHasKeyStatusLoaded(true);
      return () => {
        cancelled = true;
      };
    }

    setHasKeyStatusLoaded(false);

    const loadApiKeyStatus = async () => {
      try {
        if (isDeepgramProvider) {
          const hasDeepgramKey = await invoke<boolean>("deepgram_has_api_key");
          if (isStale()) return;
          setHasApiKey(Boolean(hasDeepgramKey));
        } else if (isSonioxProvider) {
          const result = await commands.sonioxHasApiKey();
          if (isStale()) return;
          if (result.status === "ok") {
            setHasApiKey(result.data);
          }
        } else if (openAiCredentialAccessMode === "readiness_readonly") {
          const readiness = await commands.sttModelSelectionsReadiness([
            buildOpenAiReadinessSelection({
              remotePreset,
              effectiveRemoteModelId,
            }),
          ]);
          if (isStale()) return;
          setHasApiKey(Boolean(readiness?.[0]?.ready));
        } else {
          const result = await commands.remoteSttHasApiKey();
          if (isStale()) return;
          if (result.status === "ok") {
            setHasApiKey(result.data);
            if (
              !result.data &&
              (remotePreset !== "custom" || canEditCustomEndpoint)
            ) {
              // A key saved for another Custom server, or one saved before
              // keys were kept per provider, is only offered, never used,
              // until the user explicitly agrees.
              const offeredForPreset = remotePreset;
              const offeredForBaseUrl =
                remotePreset === "custom" ? effectiveRemoteBaseUrl : "";
              const result = await commands.remoteSttKeyReuseOffer();
              if (isStale()) return;
              if (result.status === "error") throw new Error(result.error);
              setSourceIndex(0);
              setOffers(result.data.map((offer) => ({
                ...offer,
                // Display the very same destination the backend will check on confirmation.
                targetLabel: keyTarget,
                providerPreset: offeredForPreset,
                baseUrl: offeredForBaseUrl,
              })));
            }
          }
        }
      } catch (error) {
        if (!isStale()) {
          toast.error(String(error));
        }
      } finally {
        if (!isStale()) {
          setHasKeyStatusLoaded(true);
        }
      }
    };

    void loadApiKeyStatus();

    return () => {
      cancelled = true;
    };
  }, [
    canEditCustomEndpoint,
    keyRefresh,
    keyTarget,
    credentialContextKey,
    effectiveRemoteModelId,
    isCloudProvider,
    isDeepgramProvider,
    isRemoteOpenAiProvider,
    isSonioxProvider,
    openAiCredentialAccessMode,
    remotePreset,
  ]);

  useEffect(() => {
    if (!hasKeyStatusLoaded) {
      return;
    }
    if (!hasApiKey) {
      setIsEditingKey(true);
    } else {
      setIsEditingKey(false);
    }
  }, [hasApiKey, hasKeyStatusLoaded]);

  useEffect(() => {
    setConnectionStatus("idle");
    setConnectionMessage(null);
  }, [baseUrlInput, hasApiKey, provider, remotePreset, effectiveRemoteModelId]);

  useEffect(() => {
    if (!isRemoteOpenAiProvider) {
      setDebugLines([]);
      return;
    }

    const loadDebugDump = async () => {
      try {
        const result = await commands.remoteSttGetDebugDump();
        if (result.status === "ok") {
          setDebugLines(result.data.slice(-debugCap));
        }
      } catch (error) {
        console.error("Failed to load remote debug log:", error);
      }
    };

    loadDebugDump();
  }, [isRemoteOpenAiProvider, debugCap]);

  useEffect(() => {
    if (!isRemoteOpenAiProvider) {
      return;
    }

    const unlistenPromise = listen<string>("remote-stt-debug-line", (event) => {
      setDebugLines((prev) => {
        const next = [...prev, event.payload];
        if (next.length > debugCap) {
          return next.slice(-debugCap);
        }
        return next;
      });
    });

    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, [isRemoteOpenAiProvider, debugCap]);

  useEffect(() => {
    if (!debugCapture) {
      setDebugLines([]);
    }
  }, [debugCapture]);

  const providerOptions = useMemo<SelectOption[]>(() => {
    return [
      {
        value: "local",
        label: t("settings.advanced.transcriptionProvider.options.local"),
      },
      {
        value: "remote_openai_compatible",
        label: t("settings.advanced.transcriptionProvider.options.remote"),
      },
      {
        value: "remote_soniox",
        label: t("settings.advanced.transcriptionProvider.options.soniox"),
      },
      {
        value: "remote_deepgram",
        label: t(
          "settings.advanced.transcriptionProvider.options.deepgram",
          "Remote (Deepgram Cloud API)",
        ),
      },
    ];
  }, [t]);

  const deepgramModelOptions = useMemo<SelectOption[]>(() => {
    const options: SelectOption[] = [
      {
        value: "nova-3",
        label: "nova-3",
      },
      {
        value: "nova-3-general",
        label: "nova-3-general",
      },
      {
        value: "nova-3-medical",
        label: "nova-3-medical",
      },
    ];
    const current = deepgramModelInput.trim();
    if (current && !options.some((option) => option.value === current)) {
      options.push({
        value: current,
        label: current,
      });
    }
    return options;
  }, [deepgramModelInput]);

  const sonioxModelOptions = useMemo<SelectOption[]>(
    () => [
      {
        value: SONIOX_DEFAULT_REALTIME_MODEL,
        label: t(
          "settings.advanced.soniox.model.options.realtime",
          "stt-rt-v6 - Real-time",
        ),
      },
      {
        value: SONIOX_DEFAULT_ASYNC_MODEL,
        label: t(
          "settings.advanced.soniox.model.options.async",
          "stt-async-v6 - Async",
        ),
      },
      {
        value: "custom",
        label: t("settings.advanced.soniox.model.options.custom", "Custom"),
      },
    ],
    [t],
  );

  const remoteInterfaceOptions = useMemo<SelectOption[]>(
    () =>
      [
        ...(currentRemoteInterface === "openai_other"
          ? [{ value: "openai_other", label: `OpenAI ${effectiveRemoteModelId}`.trim() }]
          : []),
        {
          value: "groq",
          label: "Groq",
        },
        {
          value: "gemini_transcribe",
          get label() { return uiText("uiText.Google_Gemini_35_Transcribe_File_76a4aad"); },
        },
        {
          value: "gemini_live",
          get label() { return uiText("uiText.Google_Gemini_35_Transcribe_Live_01d43a4"); },
        },
        {
          value: "reson8",
          get label() { return uiText("uiText.Reson8_rumble2_Live_final_chunks_84b5546"); },
        },
        {
          value: "elevenlabs",
          label: t(
            "settings.advanced.remoteStt.elevenlabs.interfaceLabel",
            "ElevenLabs Scribe v3 · Live (scribe_v3_live) & File (scribe_v3)",
          ),
        },
        {
          value: "astra_codex",
          get label() { return uiText("uiText.Codex_signin_GPT63_Astra_File_3fc141c"); },
        },
        {
          value: "astra_openai",
          get label() { return uiText("uiText.OpenAI_GPT63_Astra_File_postrecording_cc2af7b"); },
        },
        {
          value: "astra_openrouter",
          get label() { return uiText("uiText.OpenRouter_GPT63_Astra_File_postrecording_c9bc3ea"); },
        },
        ...(["gemini_neon", "gemini_helium"] as const).flatMap((rowId) =>
          GEMINI_LLM_ROUTES[rowId].map((route) => ({
            value: `${rowId}_${route.id}`,
            label: t(
              "settings.advanced.remoteStt.geminiLlm.interfaceLabel",
              "{{provider}} {{model}} · File / post-recording",
              {
                provider: GEMINI_LLM_ROUTE_NAMES[route.id],
                model: GEMINI_LLM_MODEL_NAMES[rowId],
              },
            ),
          })),
        ),
        {
          value: "openai_transcribe",
          get label() { return uiText("uiText.OpenAI_gpttranscribe_File_postrecording_92d4f40"); },
        },
        {
          value: "openai_live_transcribe",
          get label() { return uiText("uiText.OpenAI_gptlivetranscribe_Live_8884ed2"); },
        },
        {
          value: "openai_realtime_whisper",
          get label() { return uiText("uiText.OpenAI_gptrealtimewhisper_Legacy_d387e48"); },
        },
        {
          value: "openai_realtime_agent_legacy",
          get label() { return uiText("uiText.OpenAI_gptrealtime2_Legacy_STT_Hack_3bf7105"); },
        },
        {
          value: "openai_realtime_agent",
          get label() { return uiText("uiText.OpenAI_gptrealtime21_STT_Hack_latest_745e86a"); },
        },
        {
          value: "openai_realtime_translate",
          label: "OpenAI gpt-realtime-translate",
        },
        {
          value: "custom",
          get label() { return uiText("uiText.Custom_081ae3f"); },
        },
      ],
    [currentRemoteInterface, effectiveRemoteModelId, t],
  );

  const remoteInterfaceHint = useMemo(() => {
    const geminiNeonHint = t(
      "settings.advanced.remoteStt.geminiLlm.neonHint",
      "Completed recordings and files only, up to 7 minutes. Gemini 4 Neon is the most accurate Gemini option and robust to heavy noise, about 4-5 s. Recommended for most dictation. Always runs at the lowest thinking level: the best choice for speed.",
    );
    const geminiHeliumHint = t(
      "settings.advanced.remoteStt.geminiLlm.heliumHint",
      "Completed recordings and files only, up to 7 minutes. Gemini Helium is the fastest and cheapest (about 1.7 s), but may add words from background speech in very noisy audio. Recommended when speed or price matters most. Always runs at the lowest thinking level: the best choice for speed.",
    );
    const hints: Record<RemoteSttInterfaceId, string> = {
      openai_other: t("modelSelector.remoteModeDescription"),
      groq: "Classic OpenAI-compatible /audio/transcriptions endpoint.",
      gemini_transcribe:
        "Dedicated Gemini 3.5 Transcribe API for completed recordings and audio files. Vercel AI Gateway is the default route.",
      gemini_live:
        "Low-latency streaming via Gemini 3.5 Transcribe Live. Vercel AI Gateway is the default route.",
      reson8:
        "Reson8 Rumble-2 streams interim previews and finalized live chunks over WebSocket and also transcribes completed files.",
      elevenlabs: t(
        "settings.advanced.remoteStt.elevenlabs.interfaceHint",
        "ElevenLabs Scribe v3 Live (scribe_v3_live) streams interim and finalized speech over WebSocket (plus Live Monitor diarization) and uses the scribe_v3 HTTP companion for completed recordings and files; scribe_v3 uses completed-recording and file HTTP transcription only.",
      ),
      astra_codex:
        "Prototype. GPT-6.3 Astra through your ChatGPT sign-in in the Codex CLI. Completed recordings and files only; no API key.",
      astra_openai:
        "Prototype. GPT-6.3 Astra through the OpenAI API. Completed recordings and files only.",
      astra_openrouter:
        "Prototype. GPT-6.3 Astra through OpenRouter. Completed recordings and files only.",
      gemini_neon_antigravity: geminiNeonHint,
      gemini_neon_google: geminiNeonHint,
      gemini_neon_vertex: geminiNeonHint,
      gemini_neon_vercel: geminiNeonHint,
      gemini_neon_openrouter: geminiNeonHint,
      gemini_helium_antigravity: geminiHeliumHint,
      gemini_helium_google: geminiHeliumHint,
      gemini_helium_vertex: geminiHeliumHint,
      gemini_helium_vercel: geminiHeliumHint,
      gemini_helium_openrouter: geminiHeliumHint,
      openai_transcribe:
        "Recommended for completed recordings, file transcription, and batch workloads.",
      openai_live_transcribe:
        "Recommended for low-latency microphone and other live audio streams.",
      openai_realtime_whisper:
        "Legacy Realtime transcription model. Existing integrations can keep using it.",
      openai_realtime_agent_legacy:
        "Legacy system prompt hack forcing gpt-realtime-2 into an exact STT mode. Higher latency, higher token cost, and higher hallucination risk than gpt-transcribe.",
      openai_realtime_agent:
        "Latest system prompt hack forcing gpt-realtime-2.1 into an exact STT mode. Higher latency, higher token cost, and higher hallucination risk than gpt-transcribe.",
      openai_realtime_translate:
        "Runs the dedicated Realtime translation model so output language matches spoken language across supported languages.",
      custom:
        "Use your own self-hosted or proxy OpenAI-compatible STT endpoint.",
    };
    return hints[currentRemoteInterface] ?? "";
  }, [currentRemoteInterface, t]);

  const showOpenAiRealtimeNotes =
    currentRemoteInterface === "openai_realtime_agent_legacy" ||
    currentRemoteInterface === "openai_realtime_agent" ||
    currentRemoteInterface === "openai_realtime_translate";

  const openAiRealtimeWhisperDelayOptions = useMemo<SelectOption[]>(
    () => [
      { value: "minimal", get label() { return uiText("uiText.minimal_fastest_15s_chunks_502e078"); } },
      { value: "low", get label() { return uiText("uiText.low_quick_3s_chunks_844735d"); } },
      { value: "medium", get label() { return uiText("uiText.medium_balanced_5s_chunks_339fad7"); } },
      { value: "high", get label() { return uiText("uiText.high_more_context_7s_chunks_ff0f2f7"); } },
      { value: "xhigh", get label() { return uiText("uiText.xhigh_most_context_10s_chunks_2551d61"); } },
    ],
    [],
  );

  const groqModelOptions = useMemo<SelectOption[]>(() => {
    const options: SelectOption[] = [
      {
        value: "whisper-large-v3-turbo",
        label: "whisper-large-v3-turbo",
      },
      {
        value: "whisper-large-v3",
        label: "whisper-large-v3",
      },
    ];
    const current = modelIdInput.trim();
    if (current && !options.some((option) => option.value === current)) {
      options.push({
        value: current,
        label: current,
      });
    }
    return options;
  }, [modelIdInput]);

  const elevenlabsModelOptions = useMemo<SelectOption[]>(() => {
    const options: SelectOption[] = [
      {
        value: REMOTE_STT_ELEVENLABS_DEFAULT_MODEL,
        label: t(
          "settings.advanced.remoteStt.elevenlabs.modelLiveOption",
          "scribe_v3_live — Realtime WebSocket + scribe_v3 file companion (Recommended)",
        ),
      },
      {
        value: REMOTE_STT_ELEVENLABS_FILE_MODEL,
        label: t(
          "settings.advanced.remoteStt.elevenlabs.modelFileOption",
          "scribe_v3 — Completed recording & file HTTP only (no live streaming)",
        ),
      },
    ];
    const current = modelIdInput.trim();
    if (current && !options.some((option) => option.value === current)) {
      options.push({
        value: current,
        label: current,
      });
    }
    return options;
  }, [modelIdInput, t]);

  const handleOpenDefaultProfile = () => {
    navigateToSettingsAnchor({
      activateSection: () =>
        useNavigationStore.getState().setSection("general"),
      targetId: getTranscriptionProfileAnchorId("default"),
      block: "center",
    });
  };

  const handleOpenCustomWords = () => {
    navigateToSettingsSearchTarget(
      () => useNavigationStore.getState().setSection("textReplacement"),
      "textReplacement",
      "custom-words-settings",
    );
  };

  const saveProfileModelSelection = async (selection: SttModelSelection) => {
    const result =
      await commands.changeActiveProfileSttModelSelectionOverride(selection);
    if (result.status === "error") {
      throw new Error(result.error);
    }
    await refreshSettings();
  };

  const handleProviderChange = (value: string | null) => {
    if (!value) return;
    const plan = planProviderChange(
      remoteContext,
      value as Parameters<typeof planProviderChange>[1],
      settings,
    );
    if (plan.kind === "profile_override") {
      void saveProfileModelSelection(plan.selection).catch((error) => {
        toast.error(String(error));
      });
      return;
    }
    void setTranscriptionProvider(value).catch((error) => {
      toast.error(String(error));
    });
  };

  const handleRemoteInterfaceSelect = async (interfaceId: RemoteSttInterfaceId) => {
    if (interfaceId === "openai_other") return;
    const isGeminiInterface =
      interfaceId === "gemini_transcribe" || interfaceId === "gemini_live";
    const geminiLlmRoute = (["gemini_neon", "gemini_helium"] as const)
      .flatMap((rowId) =>
        GEMINI_LLM_ROUTES[rowId].map((route) => ({
          ...route,
          interfaceId: `${rowId}_${route.id}`,
        })),
      )
      .find((route) => route.interfaceId === interfaceId);
    const nextPreset: RemoteSttPreset = geminiLlmRoute
      ? geminiLlmRoute.preset
      : interfaceId === "groq"
        ? "groq"
        : isGeminiInterface
          ? remotePreset === "google" || remotePreset === "vercel"
            ? remotePreset
            : "vercel"
        : interfaceId === "reson8"
          ? "reson8"
        : interfaceId === "elevenlabs"
          ? "elevenlabs"
        : interfaceId === "astra_codex"
          ? "codex"
        : interfaceId === "astra_openrouter"
          ? "openrouter"
        : interfaceId === "custom"
          ? "custom"
          : "openai";
    const nextModel = geminiLlmRoute
      ? geminiLlmRoute.modelId
      : interfaceId === "groq"
        ? REMOTE_STT_PRESETS.groq.defaultModel
        : interfaceId === "reson8"
          ? REMOTE_STT_PRESETS.reson8.defaultModel
        : interfaceId === "elevenlabs"
          ? REMOTE_STT_PRESETS.elevenlabs.defaultModel
        : interfaceId === "astra_codex" || interfaceId === "astra_openai"
          ? REMOTE_STT_PRESETS.codex.defaultModel
        : interfaceId === "astra_openrouter"
          ? REMOTE_STT_PRESETS.openrouter.defaultModel
        : interfaceId === "gemini_transcribe"
          ? nextPreset === "google"
            ? REMOTE_STT_PRESETS.google.defaultModel
            : REMOTE_STT_PRESETS.vercel.defaultModel
        : interfaceId === "gemini_live"
          ? nextPreset === "google"
            ? "gemini-3.5-transcribe-live"
            : "google/gemini-3.5-transcribe-live"
        : interfaceId === "openai_transcribe"
          ? "gpt-transcribe"
        : interfaceId === "openai_live_transcribe"
          ? "gpt-live-transcribe"
        : interfaceId === "openai_realtime_whisper"
          ? "gpt-realtime-whisper"
        : interfaceId === "openai_realtime_agent_legacy"
          ? "gpt-realtime-2"
        : interfaceId === "openai_realtime_translate"
          ? "gpt-realtime-translate"
          : interfaceId === "openai_realtime_agent"
            ? "gpt-realtime-2.1"
          : remotePreset === "custom"
            ? customModelId.trim() || modelIdInput.trim()
            : REMOTE_STT_PRESETS.custom.defaultModel;

    try {
      if (remotePreset === "custom") {
        setCustomModelId(modelIdInput.trim());
      }

      const plan = planRemoteInterfaceChange(
        remoteContext,
        nextPreset,
        nextModel,
      );
      if (plan.kind === "profile_override") {
        await saveProfileModelSelection(plan.selection);
        setModelIdInput(plan.selection.model_id ?? "");
        return;
      }

      if (nextPreset !== remotePreset) {
        await invoke("change_remote_stt_provider_preset_setting", {
          preset: nextPreset,
        });
      }

      if (nextModel && (nextPreset !== remotePreset || nextModel !== (remoteSettings?.model_id ?? ""))) {
        await updateRemoteSttModelId(nextModel);
        setModelIdInput(nextModel);
      }

      await refreshSettings();
    } catch (error) {
      setModelIdInput(effectiveRemoteModelId);
      toast.error(String(error));
    }
  };

  const handleGeminiRouteChange = async (value: string | null) => {
    if (value !== "vercel" && value !== "google") return;
    const isGeminiLive = currentRemoteInterface === "gemini_live";
    const plan = planGeminiRouteChange(remoteContext, value, isGeminiLive);
    try {
      setApiKeyInput("");
      setHasApiKey(false);
      setHasKeyStatusLoaded(false);
      if (plan.kind === "profile_override") {
        await saveProfileModelSelection(plan.selection);
        setModelIdInput(plan.selection.model_id ?? "");
        return;
      }
      const result = await commands.changeRemoteSttProviderPresetSetting(value);
      if (result.status === "error") {
        throw new Error(result.error);
      }
      const nextModel = isGeminiLive
        ? (value === "vercel" ? "google/gemini-3.5-transcribe-live" : "gemini-3.5-transcribe-live")
        : REMOTE_STT_PRESETS[value].defaultModel;
      if (
        currentRemoteInterface === "gemini_transcribe" ||
        currentRemoteInterface === "gemini_live"
      ) {
        await updateRemoteSttModelId(nextModel);
      }
      setModelIdInput(nextModel);
      await refreshSettings();
    } catch (error) {
      setModelIdInput(effectiveRemoteModelId);
      toast.error(String(error));
    }
  };

  const handleRemoteHttpOverrideChange = async (enabled: boolean) => {
    if (!canEditCustomEndpoint) return;
    try {
      await invoke("change_remote_stt_allow_insecure_http_setting", { enabled });
      await refreshSettings();
    } catch (error) {
      toast.error(String(error));
    }
  };

  const handleBaseUrlBlur = async () => {
    if (!canEditCustomEndpoint) return;
    const trimmed = baseUrlInput.trim();
    if (trimmed !== (remoteSettings?.base_url ?? "")) {
      try {
        await updateRemoteSttBaseUrl(trimmed);
      } catch (error) {
        toast.error(String(error));
        setBaseUrlInput(remoteSettings?.base_url ?? "");
      }
    }
  };

  const handleModelIdBlur = () => {
    const trimmed = modelIdInput.trim();
    if (!trimmed || (isProfileScoped && remotePreset === "custom" && !canEditCustomEndpoint)) {
      setModelIdInput(effectiveRemoteModelId);
      if (remotePreset === "custom") {
        setCustomModelId(effectiveRemoteModelId);
      }
      return;
    }
    if (isProfileScoped) {
      if (remotePreset === "custom") {
        setCustomModelId(trimmed);
      }
      if (trimmed !== effectiveRemoteModelId) {
        const plan = planRemoteModelIdChange(remoteContext, trimmed);
        if (plan.kind === "profile_override") {
          void saveProfileModelSelection(plan.selection).catch((error) => {
            setModelIdInput(effectiveRemoteModelId);
            if (remotePreset === "custom") {
              setCustomModelId(effectiveRemoteModelId);
            }
            toast.error(String(error));
          });
        }
      }
      return;
    }

    if (remotePreset === "custom") {
      setCustomModelId(trimmed);
    }
    if (trimmed !== (remoteSettings?.model_id ?? "")) {
      void updateRemoteSttModelId(trimmed).catch((error) => {
        setModelIdInput((current) => current.trim() === trimmed ? effectiveRemoteModelId : current);
        if (remotePreset === "custom") {
          setCustomModelId((current) => current === trimmed ? effectiveRemoteModelId : current);
        }
        toast.error(String(error));
      });
    }
  };

  const handleGroqModelChange = (value: string | null) => {
    if (!value) return;
    setModelIdInput(value);
    if (isProfileScoped) {
      if (value !== effectiveRemoteModelId) {
        const plan = planRemoteModelIdChange(remoteContext, value);
        if (plan.kind === "profile_override") {
          void saveProfileModelSelection(plan.selection).catch((error) => {
            setModelIdInput(effectiveRemoteModelId);
            toast.error(String(error));
          });
        }
      }
      return;
    }
    if (value !== (remoteSettings?.model_id ?? "")) {
      void updateRemoteSttModelId(value).catch((error) => {
        setModelIdInput((current) => current === value ? effectiveRemoteModelId : current);
        toast.error(String(error));
      });
    }
  };

  const handleOpenAiRealtimeWhisperDelayChange = (value: string | null) => {
    if (!value) return;
    void updateSetting("openai_realtime_whisper_delay" as any, value as any);
  };

  const handleOpenAiRealtimeWhisperKeywordsBlur = () => {
    const normalizedKeywords = openAiRealtimeWhisperKeywordLines
      .filter((keyword) => !/[<>\r\n]/.test(keyword))
      .join("\n");

    if (invalidOpenAiRealtimeKeywords.length > 0) {
      toast.warning(
        `Ignored invalid OpenAI keywords: ${invalidOpenAiRealtimeKeywords.join(", ")}`,
      );
    }

    setOpenAiRealtimeWhisperKeywordsInput(normalizedKeywords);
    if (normalizedKeywords !== openAiRealtimeWhisperKeywords) {
      void updateSetting(
        "openai_realtime_whisper_keywords" as any,
        normalizedKeywords as any,
      );
    }
  };

  const handleSaveRealtimeAgentPrompt = async () => {
    setIsSavingRealtimeAgentPrompt(true);
    try {
      if (activeProfileUsesSttPrompt && activeProfile) {
        const result = await commands.updateTranscriptionProfile(
          buildProfileUpdatePayload(activeProfile, {
            systemPrompt: realtimeAgentPromptDraft,
            sttPromptOverrideEnabled: true,
          }),
        );
        if (result.status === "error") throw new Error(result.error);
      } else {
        const result = await commands.changeTranscriptionPromptSetting(
          effectiveRealtimePromptModelId,
          realtimeAgentPromptDraft,
        );
        if (result.status === "error") throw new Error(result.error);
      }
      await refreshSettings();
      toast.success(uiText("uiText.Realtime_2_STT_prompt_saved_ca25280"));
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsSavingRealtimeAgentPrompt(false);
    }
  };

  const handleUseProfileRealtimeAgentPrompt = async () => {
    if (!activeProfile) return;
    setIsSavingRealtimeAgentPrompt(true);
    try {
      const result = await commands.updateTranscriptionProfile(
        buildProfileUpdatePayload(activeProfile, {
          systemPrompt: realtimeAgentPromptDraft,
          sttPromptOverrideEnabled: true,
        }),
      );
      if (result.status === "error") throw new Error(result.error);
      await refreshSettings();
      toast.success(uiText("uiText.Active_profile_now_overrides_the_716f1c1"));
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsSavingRealtimeAgentPrompt(false);
    }
  };

  const handleResetRealtimeAgentPrompt = async () => {
    setIsSavingRealtimeAgentPrompt(true);
    try {
      if (activeProfileUsesSttPrompt && activeProfile) {
        const result = await commands.updateTranscriptionProfile(
          buildProfileUpdatePayload(activeProfile, {
            systemPrompt: REALTIME_AGENT_PROMPT_TEMPLATE,
            sttPromptOverrideEnabled: true,
          }),
        );
        if (result.status === "error") throw new Error(result.error);
        setRealtimeAgentPromptDraft(REALTIME_AGENT_PROMPT_TEMPLATE);
        toast.success(uiText("uiText.Profile_Realtime_2_STT_prompt_f46479a"));
      } else {
        const result = await commands.changeTranscriptionPromptSetting(
          effectiveRealtimePromptModelId,
          REALTIME_AGENT_PROMPT_TEMPLATE,
        );
        if (result.status === "error") throw new Error(result.error);
        setRealtimeAgentPromptDraft(REALTIME_AGENT_PROMPT_TEMPLATE);
        toast.success(uiText("uiText.Global_Realtime_2_STT_prompt_dd21cae"));
      }
      await refreshSettings();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsSavingRealtimeAgentPrompt(false);
    }
  };

  const handleSonioxModelChange = (value: string | null) => {
    const nextMode = value || SONIOX_DEFAULT_REALTIME_MODEL;
    setSonioxModelMode(nextMode);
    if (nextMode === "custom") {
      setCustomSonioxModelInput((current) => current || sonioxModel);
      return;
    }

    const nextModel = nextMode;
    if (nextModel !== sonioxModel) {
      const plan = planSonioxModelChange(remoteContext, nextModel);
      if (plan.kind === "profile_override") {
        void saveProfileModelSelection(plan.selection).catch((error) => {
          setSonioxModelMode(derivedSonioxModelMode);
          toast.error(String(error));
        });
        return;
      }
      void updateSetting("soniox_model" as any, nextModel as any);
    }
  };

  const handleCustomSonioxModelBlur = () => {
    const trimmed = customSonioxModelInput.trim();
    if (!trimmed) {
      setCustomSonioxModelInput(sonioxModelMode === "custom" ? sonioxModel : "");
      return;
    }
    if (
      trimmed.toLowerCase().startsWith("stt-async") &&
      trimmed.length > SONIOX_ASYNC_MODEL_MAX_CHARS
    ) {
      toast.error(
        t("settings.advanced.soniox.model.asyncModelTooLong", {
          limit: SONIOX_ASYNC_MODEL_MAX_CHARS,
          defaultValue:
            "Soniox async model ids must not exceed {{limit}} characters.",
        }),
      );
      return;
    }
    if (trimmed !== sonioxModel) {
      const plan = planSonioxModelChange(remoteContext, trimmed);
      if (plan.kind === "profile_override") {
        void saveProfileModelSelection(plan.selection).catch((error) => {
          setCustomSonioxModelInput(isKnownSonioxPreset ? "" : sonioxModel);
          toast.error(String(error));
        });
        return;
      }
      void updateSetting("soniox_model" as any, trimmed as any);
    }
  };

  const handleUpgradeSonioxRealtimeModel = async () => {
    setIsUpgradingSonioxModel(true);
    setSonioxModelMode(SONIOX_DEFAULT_REALTIME_MODEL);
    setCustomSonioxModelInput("");

    try {
      const plan = planSonioxModelChange(
        remoteContext,
        SONIOX_DEFAULT_REALTIME_MODEL,
      );
      if (plan.kind === "profile_override") {
        await saveProfileModelSelection(plan.selection);
      } else {
        const result = await commands.changeSonioxModelSetting(
          SONIOX_DEFAULT_REALTIME_MODEL,
        );
        if (result.status === "error") {
          throw new Error(result.error);
        }
        await refreshSettings();
      }
      toast.success(
        t(
          "settings.advanced.soniox.model.upgradeSuccess",
          "Soniox realtime model updated to stt-rt-v6.",
        ),
      );
    } catch (error) {
      setSonioxModelMode(derivedSonioxModelMode);
      if (!isKnownSonioxPreset) {
        setCustomSonioxModelInput(sonioxModel);
      }
      const message = error instanceof Error ? error.message : String(error);
      toast.error(
        t("settings.advanced.soniox.model.upgradeFailed", {
          error: message,
          defaultValue: "Failed to update Soniox realtime model: {{error}}",
        }),
      );
    } finally {
      setIsUpgradingSonioxModel(false);
    }
  };

  const selectLlmSttPrompt = async (model: LlmSttModel, promptId: string) => {
    try {
      const current = useSettingsStore.getState().settings;
      const [key, value] = selectLlmSttPromptUpdate(current, model, promptId);
      await updateSetting(key, value, { throwOnError: true });
    } catch (error) {
      toast.error(String(error));
    }
  };

  const commitCliIdleTimeout = (
    input: string,
    current: number,
    setInput: (value: string) => void,
    field: string,
  ) => {
    const parsed = Number.parseInt(input, 10);
    if (Number.isNaN(parsed)) {
      setInput(String(current));
      return;
    }
    const minutes = Math.min(240, Math.max(1, parsed));
    setInput(String(minutes));
    if (minutes !== current) {
      void updateSetting(
        field as any,
        minutes as any,
        { throwOnError: true },
      ).catch((error) => toast.error(String(error)));
    }
  };

  const handleAstraCodexIdleTimeoutBlur = () => commitCliIdleTimeout(
    astraCodexIdleTimeoutInput,
    astraCodexIdleTimeoutMinutes,
    setAstraCodexIdleTimeoutInput,
    "astra_codex_idle_timeout_minutes",
  );

  const handleSonioxTimeoutBlur = () => {
    const parsed = Number.parseInt(sonioxTimeoutInput, 10);
    if (Number.isNaN(parsed)) {
      setSonioxTimeoutInput(String(sonioxTimeout));
      return;
    }
    if (parsed !== sonioxTimeout) {
      void updateSetting("soniox_timeout_seconds" as any, parsed as any);
    }
  };

  const handleSonioxLanguageHintsBlur = () => {
    const parsed = parsedSonioxLanguageHintsInput;
    const current = parseAndNormalizeSonioxLanguageHints(
      sonioxLanguageHints.join(","),
    );

    if (parsed.normalized.length > SONIOX_LANGUAGE_HINTS_MAX_COUNT) {
      toast.error(
        t("settings.advanced.soniox.languageHints.tooMany", {
          count: parsed.normalized.length,
          limit: SONIOX_LANGUAGE_HINTS_MAX_COUNT,
          defaultValue:
            "Soniox accepts at most {{limit}} language hints; {{count}} were entered.",
        }),
      );
      return;
    }

    if (parsed.rejected.length > 0) {
      toast.warning(
        `Ignored unsupported Soniox language hints: ${parsed.rejected.join(", ")}`,
      );
      setSonioxLanguageHintsInput(parsed.normalized.join(", "));
    }

    if (
      JSON.stringify(parsed.normalized) !== JSON.stringify(current.normalized) ||
      current.rejected.length > 0
    ) {
      void updateSetting(
        "soniox_language_hints" as any,
        parsed.normalized as any,
      );
    }
  };

  const handleSonioxMaxEndpointDelayBlur = () => {
    const parsed = Number.parseInt(sonioxMaxEndpointDelayMsInput, 10);
    if (Number.isNaN(parsed)) {
      setSonioxMaxEndpointDelayMsInput(String(sonioxMaxEndpointDelayMs));
      return;
    }
    if (parsed !== sonioxMaxEndpointDelayMs) {
      void updateSetting("soniox_max_endpoint_delay_ms" as any, parsed as any);
    }
  };

  const handleSonioxEndpointSensitivityBlur = () => {
    const parsed = Number.parseFloat(sonioxEndpointSensitivityInput);
    if (!Number.isFinite(parsed)) {
      setSonioxEndpointSensitivityInput(String(sonioxEndpointSensitivity));
      return;
    }

    if (parsed < -1 || parsed > 1) {
      toast.warning(
        t(
          "settings.advanced.soniox.endpointSensitivity.outOfRange",
          "Soniox endpoint sensitivity must be between -1.0 and 1.0.",
        ),
      );
      setSonioxEndpointSensitivityInput(String(sonioxEndpointSensitivity));
      return;
    }

    if (parsed !== sonioxEndpointSensitivity) {
      void updateSetting("soniox_endpoint_sensitivity" as any, parsed as any);
    }
  };

  const handleSonioxKeepaliveBlur = () => {
    const parsed = Number.parseInt(sonioxKeepaliveSecondsInput, 10);
    if (Number.isNaN(parsed)) {
      setSonioxKeepaliveSecondsInput(String(sonioxKeepaliveSeconds));
      return;
    }
    if (parsed !== sonioxKeepaliveSeconds) {
      void updateSetting("soniox_keepalive_interval_seconds" as any, parsed as any);
    }
  };

  const handleSonioxLiveFinalizeTimeoutBlur = () => {
    const parsed = Number.parseInt(sonioxLiveFinalizeTimeoutInput, 10);
    if (Number.isNaN(parsed)) {
      setSonioxLiveFinalizeTimeoutInput(String(sonioxLiveFinalizeTimeoutMs));
      return;
    }
    if (parsed !== sonioxLiveFinalizeTimeoutMs) {
      void updateSetting("soniox_live_finalize_timeout_ms" as any, parsed as any);
    }
  };

  const handleResetSonioxDefaults = async () => {
    try {
      await invoke("reset_soniox_settings_to_defaults");
      await refreshSettings();
      toast.success(t("settings.advanced.soniox.reset.success"));
    } catch (error) {
      toast.error(
        t("settings.advanced.soniox.reset.failed", { error: String(error) }),
      );
    }
  };

  const handleDeepgramModelChange = (value: string | null) => {
    if (!value) return;
    setDeepgramModelInput(value);
    if (value !== deepgramModel) {
      const plan = planDeepgramModelChange(remoteContext, value);
      if (plan.kind === "profile_override") {
        void saveProfileModelSelection(plan.selection).catch((error) => {
          setDeepgramModelInput(deepgramModel);
          toast.error(String(error));
        });
        return;
      }
      void updateSetting("deepgram_model" as any, value as any);
    }
  };

  const handleDeepgramTimeoutBlur = () => {
    const parsed = Number.parseInt(deepgramTimeoutInput, 10);
    if (Number.isNaN(parsed)) {
      setDeepgramTimeoutInput(String(deepgramTimeout));
      return;
    }
    if (parsed !== deepgramTimeout) {
      void updateSetting("deepgram_timeout_seconds" as any, parsed as any);
    }
  };

  const handleDeepgramKeepaliveBlur = () => {
    const parsed = Number.parseInt(deepgramKeepaliveSecondsInput, 10);
    if (Number.isNaN(parsed)) {
      setDeepgramKeepaliveSecondsInput(String(deepgramKeepaliveSeconds));
      return;
    }
    if (parsed !== deepgramKeepaliveSeconds) {
      void updateSetting(
        "deepgram_keepalive_interval_seconds" as any,
        parsed as any,
      );
    }
  };

  const handleDeepgramLiveFinalizeTimeoutBlur = () => {
    const parsed = Number.parseInt(deepgramLiveFinalizeTimeoutInput, 10);
    if (Number.isNaN(parsed)) {
      setDeepgramLiveFinalizeTimeoutInput(String(deepgramLiveFinalizeTimeoutMs));
      return;
    }
    if (parsed !== deepgramLiveFinalizeTimeoutMs) {
      void updateSetting("deepgram_live_finalize_timeout_ms" as any, parsed as any);
    }
  };

  const handleDeepgramEndpointingMsBlur = () => {
    const parsed = Number.parseInt(deepgramEndpointingMsInput, 10);
    if (Number.isNaN(parsed)) {
      setDeepgramEndpointingMsInput(String(deepgramEndpointingMs));
      return;
    }
    if (parsed !== deepgramEndpointingMs) {
      void updateSetting("deepgram_endpointing_ms" as any, parsed as any);
    }
  };

  const handleResetDeepgramDefaults = async () => {
    try {
      await invoke("reset_deepgram_settings_to_defaults");
      await refreshSettings();
      toast.success(
        t("settings.advanced.deepgram.reset.success", "Deepgram settings were reset to defaults."),
      );
    } catch (error) {
      toast.error(
        t("settings.advanced.deepgram.reset.failed", {
          error: String(error),
          defaultValue: `Failed to reset Deepgram settings: ${String(error)}`,
        }),
      );
    }
  };

  const handleSaveApiKey = async () => {
    const trimmedKey = apiKeyInput.trim();
    if (!canEditCredentials || !trimmedKey) return;
    const isCurrentContext = credentialRequestGateRef.current.capture();
    setApiKeyLoading(true);
    try {
      const context = remoteSttKeyDraftSaveArgs(keyDraft, keyPreset, draftUrl);
      if (!context) throw new Error(t("onboarding.remoteSttWizard.apiKeyContextChanged"));
      const result = await commands.remoteSttSetApiKey(
        trimmedKey, context.providerPreset, context.baseUrl, newKeyName.trim() || null,
      );
      if (!isCurrentContext()) return;
      if (result.status === "error") throw new Error(result.error);
      setApiKeyInput("");
      setNewKeyName("");
      setHasApiKey(true);
      setOffers([]);
      setIsEditingKey(false);
      reloadKeys();
      setConnectionStatus("idle");
      setConnectionMessage(null);
    } catch (error) {
      if (isCurrentContext()) {
        toast.error(String(error));
      }
    } finally {
      if (isCurrentContext()) {
        setApiKeyLoading(false);
      }
    }
  };

  const focusRemoteSttApiKeyInput = () => {
    window.requestAnimationFrame(() => {
      document.getElementById(REMOTE_STT_API_KEY_INPUT_ID)?.focus();
    });
  };

  const handleUseSavedCustomKey = async (offer: RemoteSttKeyReuseOffer | null) => {
    // Close the dialog first: one confirmation sends at most one copy request.
    setReuseOpen(false);
    if (!canEditCredentials) return;
    if (remotePreset === "custom" && !canEditCustomEndpoint) return;
    // Use the key only for the provider and server the dialog named; if the
    // settings moved meanwhile, nothing is copied (the backend checks again).
    const reuse = planKeyReuse(offer, remotePreset, draftUrl);
    if (!reuse) {
      focusRemoteSttApiKeyInput();
      return;
    }
    const isCurrentContext = credentialRequestGateRef.current.capture();
    setApiKeyLoading(true);
    try {
      // The backend copies the key between slots; it never reaches the UI.
      const result = await commands.remoteSttReuseSavedApiKey(
        reuse.sourceId, reuse.keyNumber, reuse.providerPreset, reuse.baseUrl,
      );
      if (result.status === "error") throw new Error(result.error);
      if (!isCurrentContext()) return;
      setApiKeyInput("");
      setHasApiKey(true);
      setNewKeyName("");
      reloadKeys();
      setIsEditingKey(false);
      setConnectionStatus("idle");
      setConnectionMessage(null);
    } catch (error) {
      if (isCurrentContext()) {
        toast.error(String(error));
        focusRemoteSttApiKeyInput();
      }
    } finally {
      if (isCurrentContext()) {
        setApiKeyLoading(false);
      }
    }
  };

  const handleConfirmCustomKeyReuse = () => {
    customKeyReuseConfirmedRef.current = true;
    void handleUseSavedCustomKey(customKeyReuseOffer);
  };

  // "Enter another", Escape, the close button and a backdrop click all land
  // here: nothing is copied and the key input gets focus.
  const handleCloseCustomKeyReuseDialog = () => {
    if (customKeyReuseConfirmedRef.current) {
      customKeyReuseConfirmedRef.current = false;
      return;
    }
    setReuseOpen(false);
    focusRemoteSttApiKeyInput();
  };

  const customKeyReuseMessage = customKeyReuseOffer
    ? keyReuseDialogMessage(customKeyReuseOffer)
    : null;

  const changeKey = async (row: KeyRow, name: string | null): Promise<boolean> => {
    const current = credentialRequestGateRef.current.capture();
    setApiKeyLoading(true);
    try {
      const result = name === null
        ? await commands.remoteSttClearApiKey(row.preset, row.url, row.label.number)
        : await commands.remoteSttKeyLabel(row.preset, row.url, row.label.number, name.trim());
      if (!current()) return false;
      if (result.status === "error") throw new Error(result.error);
      setReuseOpen(false);
      setOffers([]);
      reloadKeys();
      return true;
    } catch (error) {
      if (current()) {
        toast.error(String(error));
        reloadKeys();
      }
      return false;
    } finally {
      if (current()) setApiKeyLoading(false);
    }
  };

  const handleStartReplaceKey = () => {
    if (!canEditCredentials) return;
    setApiKeyInput("");
    setNewKeyName("");
    setIsEditingKey(true);
  };

  const handleCancelReplaceKey = () => {
    setApiKeyInput("");
    setIsEditingKey(false);
  };

  const testConnectionBaseUrl = isCliSignInPreset
    ? REMOTE_STT_PRESETS[remotePreset].baseUrl
    : (canEditCustomEndpoint ? baseUrlInput : effectiveRemoteBaseUrl).trim();

  const handleTestConnection = async () => {
    if (!canEditCredentials) return;
    if (!testConnectionBaseUrl || (!hasApiKey && !isCliSignInPreset)) return;
    const isCurrentContext = credentialRequestGateRef.current.capture();

    setConnectionStatus("checking");
    setConnectionMessage(null);
    try {
      const result = await commands.remoteSttTestConnection(
        remotePreset,
        testConnectionBaseUrl,
      );
      if (!isCurrentContext()) return;
      if (result.status === "ok") {
        setConnectionStatus("success");
        setConnectionMessage(
          t("settings.advanced.remoteStt.connection.success"),
        );
      } else {
        setConnectionStatus("error");
        setConnectionMessage(
          t("settings.advanced.remoteStt.connection.failed", {
            error: result.error,
          }),
        );
      }
    } catch (error) {
      if (!isCurrentContext()) return;
      setConnectionStatus("error");
      setConnectionMessage(
        t("settings.advanced.remoteStt.connection.failed", {
          error: String(error),
        }),
      );
    }
  };

  const handleClearDebug = async () => {
    try {
      await commands.remoteSttClearDebug();
    } catch (error) {
      console.error("Failed to clear remote debug log:", error);
    } finally {
      setDebugLines([]);
    }
  };

  const showRemoteFields = isCloudProvider;
  const showOpenAiFields = isRemoteOpenAiProvider;
  const showSonioxFields = isSonioxProvider;
  const showDeepgramFields = isDeepgramProvider;
  const profileScopedFeatures = useMemo<ProfileScopedSttFeature[]>(() => {
    if (isSonioxProvider) {
      return [
        "language",
        "strictLanguageHint",
        "contextJson",
        "contextText",
        "contextTerms",
      ];
    }
    if (isDeepgramProvider) {
      return ["language"];
    }
    if (!isRemoteOpenAiProvider) {
      return [];
    }
    if (
      currentRemoteInterface === "gemini_transcribe" ||
      currentRemoteInterface === "gemini_live"
    ) {
      return ["geminiLanguage", "customVocabulary"];
    }
    if (currentRemoteInterface === "reson8") {
      return ["language"];
    }
    if (currentRemoteInterface === "elevenlabs") {
      return ["language"];
    }
    if (currentRemoteInterface === "openai_realtime_translate") {
      return ["language", "translateToEnglish"];
    }
    if (llmSttModel) {
      return ["systemPrompt"];
    }
    const modelId = effectiveRemoteModelId;
    const supportsPrompt = getModelPromptInfo(
      modelId,
      undefined,
      false,
    ).supportsPrompt;
    const isTranscriptionOnlyModel = [
      "gpt-transcribe",
      "gpt-live-transcribe",
      "gpt-realtime-whisper",
    ].includes(modelId.toLowerCase());
    return [
      "language",
      ...(!isTranscriptionOnlyModel ? ["translateToEnglish" as const] : []),
      ...(supportsPrompt ? ["systemPrompt" as const] : []),
    ];
  }, [
    currentRemoteInterface,
    effectiveRemoteModelId,
    isDeepgramProvider,
    llmSttModel,
    isRemoteOpenAiProvider,
    isSonioxProvider,
  ]);
  const canTestConnection =
    isRemoteOpenAiProvider &&
    currentRemoteInterface !== "reson8" &&
    currentRemoteInterface !== "elevenlabs" &&
    canEditCredentials &&
    testConnectionBaseUrl.length > 0 &&
    hasKeyStatusLoaded &&
    hasApiKey &&
    !apiKeyLoading;

  return (
    <div className="space-y-2">
      {!hideProviderSelector && (
        <SettingContainer
          title={t("settings.advanced.transcriptionProvider.title")}
          description={t("settings.advanced.transcriptionProvider.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
        >
          <div className="flex flex-col gap-2 min-w-[220px]">
            <Select
              value={provider}
              options={providerOptions}
              onChange={(value) => handleProviderChange(value)}
              placeholder={t("settings.advanced.transcriptionProvider.placeholder")}
              isClearable={false}
            />
          </div>
        </SettingContainer>
      )}

      {showRemoteFields && (
        <ProfileScopedSttSettingsNotice
          features={profileScopedFeatures}
          className="mx-4"
        />
      )}

      {showRemoteFields && (
        <>
          {showOpenAiFields && (
            <>
              {!hideRemoteInterfaceSelector && (
                <SettingContainer
                  title={uiText("uiText.Remote_STT_Interface_6a24b6a")}
                  description={uiText("uiText.Choose_the_exact_cloud_interface_c329723")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <div className="flex flex-col gap-2">
                    <Select
                      value={currentRemoteInterface}
                      options={remoteInterfaceOptions}
                      onChange={(value) =>
                        value &&
                        void handleRemoteInterfaceSelect(
                          value as RemoteSttInterfaceId,
                        )
                      }
                      isClearable={false}
                      className="w-full"
                    />
                    <p className="text-xs text-text/60">
                      {remoteInterfaceHint}
                    </p>
                  </div>
                </SettingContainer>
              )}

              {geminiLlm && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.geminiLlm.route.title", "How to connect to {{model}}: Antigravity sign-in or API key", { model: geminiLlm.name })}
                  description={t(
                    "settings.advanced.remoteStt.geminiLlm.route.description",
                    "Choose how AivoRelay reaches {{model}}: through your Antigravity sign-in (no API key), or with a Google Gemini, Vertex AI, Vercel AI Gateway or OpenRouter API key. Keys are stored per provider; the Vercel key is the one Gemini 3.5 Transcribe uses.",
                    { model: geminiLlm.name },
                  )}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Select
                    value={geminiLlm.route}
                    options={[
                      {
                        value: "antigravity",
                        label: t("settings.advanced.remoteStt.geminiLlm.route.antigravity", "Antigravity sign-in (no API key)"),
                      },
                      {
                        value: "google",
                        label: t("settings.advanced.remoteStt.geminiLlm.route.google", "Google Gemini API key"),
                      },
                      {
                        value: "vertex",
                        label: t("settings.advanced.remoteStt.geminiLlm.route.vertex", "Vertex AI (Google Cloud API key, untested)"),
                      },
                      {
                        value: "vercel",
                        label: t("settings.advanced.remoteStt.geminiLlm.route.vercel", "Vercel AI Gateway API key"),
                      },
                      {
                        value: "openrouter",
                        label: t("settings.advanced.remoteStt.astra.route.openrouter", "OpenRouter API key"),
                      },
                    ]}
                    onChange={(value) =>
                      value &&
                      void handleRemoteInterfaceSelect(
                        `${geminiLlm.rowId}_${value}` as RemoteSttInterfaceId,
                      )
                    }
                    isClearable={false}
                    className="w-full"
                  />
                </SettingContainer>
              )}

              {currentRemoteInterface.startsWith("astra_") && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.astra.route.title", "How to connect to Astra: ChatGPT sign-in or API key")}
                  description={t(
                    "settings.advanced.remoteStt.astra.route.description",
                    "Choose how AivoRelay reaches GPT-6.3 Astra: through your ChatGPT sign-in in the Codex CLI (no API key), with your OpenAI API key, or with your OpenRouter API key. Each route keeps its own credentials.",
                  )}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Select
                    value={currentRemoteInterface.slice("astra_".length)}
                    options={[
                      {
                        value: "codex",
                        label: t("settings.advanced.remoteStt.astra.route.codex", "Codex sign-in (ChatGPT account, no API key)"),
                      },
                      {
                        value: "openai",
                        label: t("settings.advanced.remoteStt.astra.route.openai", "OpenAI API key"),
                      },
                      {
                        value: "openrouter",
                        label: t("settings.advanced.remoteStt.astra.route.openrouter", "OpenRouter API key"),
                      },
                    ]}
                    onChange={(value) =>
                      value &&
                      void handleRemoteInterfaceSelect(
                        `astra_${value}` as RemoteSttInterfaceId,
                      )
                    }
                    isClearable={false}
                    className="w-full"
                  />
                </SettingContainer>
              )}

              {isAntigravityPreset && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.antigravity.title", "Antigravity sign-in")}
                  description={t(
                    "settings.advanced.remoteStt.antigravity.description",
                    "{{model}} uses your sign-in in the Antigravity CLI (agy). No API key is stored.",
                    { model: geminiLlm?.name ?? "Gemini" },
                  )}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <div className="flex flex-col gap-2 rounded-lg border border-mid-gray/30 bg-mid-gray/5 p-3 text-xs text-text/80">
                    {canEditCredentials && remoteContext.globalProvider === "remote_openai_compatible" &&
                      remoteContext.globalRemotePreset === "antigravity" ? (
                      <SttCliSettings key="gemini_stt" surface="gemini_stt" />
                    ) : (
                      <button type="button" onClick={handleOpenDefaultProfile}
                        className="text-left text-amber-100 underline underline-offset-2 hover:text-white">
                        {t(
                          "settings.advanced.remoteStt.antigravity.checkInDefault",
                          "Select Antigravity in the Default profile to check sign-in.",
                        )}
                      </button>
                    )}
                  </div>
                </SettingContainer>
              )}

              {geminiLlm?.route === "antigravity" && (
                <SttDetails label={t("settings.advanced.remoteStt.sections.processAntigravity")}>
                <CliProcessMode
                  gemini grouped={grouped} descriptionMode={descriptionMode}
                  mode={geminiProcessMode} minutes={geminiIdleTimeoutInput}
                  disabled={isUpdating("gemini_llm_antigravity_process_mode")}
                  onMode={(value) => void updateSetting("gemini_llm_antigravity_process_mode" as any, value as any,
                    { throwOnError: true }).catch((error) => toast.error(String(error)))}
                  onMinutes={setGeminiIdleTimeoutInput}
                  onBlur={() => commitCliIdleTimeout(
                    geminiIdleTimeoutInput,
                    geminiIdleTimeoutMinutes,
                    setGeminiIdleTimeoutInput,
                    "gemini_llm_antigravity_idle_timeout_minutes",
                  )}
                />
                </SttDetails>
              )}

              {isCodexPreset && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.codex.title", "Codex sign-in")}
                  description={t(
                    "settings.advanced.remoteStt.codex.description",
                    "GPT-6.3 Astra uses your ChatGPT sign-in through the Codex CLI. No API key is stored.",
                  )}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <div className="flex flex-col gap-2 rounded-lg border border-mid-gray/30 bg-mid-gray/5 p-3 text-xs text-text/80">
                    {canEditCredentials && remoteContext.globalProvider === "remote_openai_compatible" &&
                      remoteContext.globalRemotePreset === "codex" ? (
                      <SttCliSettings key="astra" surface="astra" />
                    ) : (
                      <button type="button" onClick={handleOpenDefaultProfile}
                        className="text-left text-amber-100 underline underline-offset-2 hover:text-white">
                        {t(
                          "settings.advanced.remoteStt.codex.checkInDefault",
                          "Select Codex in the Default profile to check sign-in.",
                        )}
                      </button>
                    )}
                  </div>
                </SettingContainer>
              )}

              {currentRemoteInterface === "astra_codex" && (
                <SttDetails label={t("settings.advanced.remoteStt.sections.process")}>
                <CliProcessMode
                  astra grouped={grouped} descriptionMode={descriptionMode}
                  mode={astraCodexProcessMode} minutes={astraCodexIdleTimeoutInput}
                  disabled={isUpdating("astra_codex_process_mode")}
                  onMode={(value) => void updateSetting("astra_codex_process_mode" as any, value as any,
                    { throwOnError: true }).catch((error) => toast.error(String(error)))}
                  onMinutes={setAstraCodexIdleTimeoutInput}
                  onBlur={handleAstraCodexIdleTimeoutBlur}
                />
                </SttDetails>
              )}

              {currentRemoteInterface.startsWith("astra_") && (
                <SettingContainer
                  title={uiText("uiText.Astra_thinking_level_b8164fb")}
                  description={uiText("uiText.How_long_GPT63_Astra_may_8da6c31")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Select
                    value={String(
                      (settings as any)?.astra_reasoning_effort ?? "low",
                    )}
                    options={[
                      { value: "low", get label() { return uiText("uiText.Low_default_fastest_f9ade9b"); } },
                      { value: "medium", get label() { return uiText("uiText.Medium_d404968"); } },
                      { value: "high", get label() { return uiText("uiText.High_slower_c0915a2"); } },
                      { value: "xhigh", get label() { return uiText("uiText.Extra_high_slowest_afd670c"); } },
                    ]}
                    onChange={(value) =>
                      value &&
                      void invoke("change_astra_reasoning_effort_setting", {
                        effort: value,
                      })
                        .then(() => refreshSettings())
                        .catch((error) => toast.error(String(error)))
                    }
                    isClearable={false}
                    className="w-full"
                  />
                  <p className="mt-2 text-xs text-text/60">
                    {t(
                      "settings.advanced.remoteStt.astra.thinkingHint",
                      "Recommended: Low. It is the fastest and enough for ordinary dictation. Higher levels are slower and mainly help with very noisy recordings.",
                    )}
                  </p>
                </SettingContainer>
              )}

              {currentRemoteInterface.startsWith("astra_") && (
                <ToggleSwitch
                  label={t(
                    "settings.advanced.remoteStt.astra.fastMode.title",
                    "Fast mode",
                  )}
                  description={t(
                    "settings.advanced.remoteStt.astra.fastMode.description",
                    "About 2x faster responses. Uses more of your ChatGPT limits (Codex) or costs more per request (API).",
                  )}
                  checked={astraFastMode}
                  onChange={(enabled) =>
                    void updateSetting(
                      "astra_fast_mode" as any,
                      enabled as any,
                      { throwOnError: true },
                    ).catch((error) => toast.error(String(error)))
                  }
                  isUpdating={isUpdating("astra_fast_mode")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                />
              )}

              {(currentRemoteInterface.startsWith("astra_") ||
                geminiLlm ||
                currentRemoteInterface === "gemini_transcribe") && (
                <SttAudioCompression
                  antigravity={geminiLlm?.route === "antigravity"}
                  codex={currentRemoteInterface === "astra_codex"}
                  grouped={grouped}
                  descriptionMode={descriptionMode}
                />
              )}

              {currentRemoteInterface === "astra_codex" && (
                <ToggleSwitch
                  label={t(
                    "settings.advanced.remoteStt.astra.codexApiFallback.title",
                    "If Codex fails for some reason, send audio to API for transcription",
                  )}
                  description={t(
                    "settings.advanced.remoteStt.astra.codexApiFallback.description",
                    "Lets AivoRelay use the API routes you add to the list of what to try if Codex fails. If Codex fails or is on pause, the recording goes to such a route, and that can cost money. Without an added route, your saved API keys are never used for this.",
                  )}
                  checked={astraCodexApiFallback}
                  onChange={(enabled) =>
                    void updateSetting(
                      "astra_codex_api_fallback" as any,
                      enabled as any,
                      { throwOnError: true },
                    ).catch((error) => toast.error(String(error)))
                  }
                  isUpdating={isUpdating("astra_codex_api_fallback")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                />
              )}

              {currentRemoteInterface === "astra_codex" && <FallbackRules family="astra" />}

              {isCodexPreset && astraCodexApiFallback && (
                <FallbackKeys key={credentialContextKey} family="astra"
                  editable={canEditCredentials && remoteContext.globalRemotePreset === "codex"} />
              )}

              {geminiLlm?.route === "antigravity" && (
                <ToggleSwitch
                  label={t("settings.advanced.remoteStt.geminiLlm.apiFallback.title")}
                  description={t("settings.advanced.remoteStt.geminiLlm.apiFallback.description")}
                  checked={geminiApiFallback}
                  onChange={(enabled) =>
                    void updateSetting(
                      "gemini_llm_antigravity_api_fallback" as any,
                      enabled as any,
                      { throwOnError: true },
                    ).catch((error) => toast.error(String(error)))
                  }
                  isUpdating={isUpdating("gemini_llm_antigravity_api_fallback")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                />
              )}

              {geminiLlm?.route === "antigravity" && <FallbackRules family="gemini" />}

              {isAntigravityPreset && geminiApiFallback && (
                <FallbackKeys key={credentialContextKey} family="gemini"
                  editable={canEditCredentials && remoteContext.globalRemotePreset === "antigravity"} />
              )}

              {llmSttModel && (
                <div key={llmSttModel} id={getLlmSttPromptAnchorId(llmSttModel)} tabIndex={-1}>
                  <LlmSttPromptUpdate model={llmSttModel} />
                  <SttDetails id={getLlmSttPromptEditorId(llmSttModel)}
                    label={t("settings.advanced.remoteStt.sections.prompt")}>
                  <PromptEditor
                    title={`${t("settings.advanced.remoteStt.astra.prompt.title", "LLM STT system prompt")} · ${LLM_STT_MODEL_NAMES[llmSttModel]}`}
                    description={t(
                      "settings.advanced.remoteStt.astra.prompt.description",
                      "The instructions the audio model receives with every recording. These prompts belong to this model only and apply on all its routes. The built-in prompt can be edited but not deleted.",
                    )}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    prompts={getLlmSttPrompts(settings, llmSttModel).prompts}
                    selectedId={getLlmSttPrompts(settings, llmSttModel).selectedId ?? ASTRA_DEFAULT_PROMPT_ID}
                    selectDisabled={isUpdating(LLM_STT_SELECTED_PROMPT_SETTING[llmSttModel])}
                    sortKey="astra-prompts"
                    fileName={`${llmSttModel}-prompt.txt`}
                    instructionsPlaceholder={t(
                      "settings.advanced.remoteStt.astra.prompt.placeholder",
                      "Write the instructions the model should follow when transcribing audio.",
                    )}
                    tip={
                      <>
                        {t(
                          "settings.advanced.remoteStt.astra.prompt.tip",
                          "Tip: The prompt replaces the default instructions as written; the audio is sent separately. Keep the request to return only the transcript, or the model may add commentary to the text.",
                        )}{" "}
                        {t(
                          "settings.advanced.remoteStt.astra.prompt.variables",
                          "Variables: ${language} → “Language: Russian.” (empty for Auto; keyboard-layout language is resolved), ${custom_words} → “Vocabulary: word1, word2.” (empty if Custom Words is off or empty), ${current_app} → “Current application: [window title].” (empty if unknown).",
                        )}{" "}
                        <button
                          type="button"
                          className="cursor-pointer underline underline-offset-2 hover:text-white"
                          onClick={handleOpenCustomWords}
                        >
                          {t(
                            "settings.advanced.remoteStt.astra.prompt.openCustomWords",
                            "Open Custom Words",
                          )}
                        </button>
                      </>
                    }
                    createSeedText={
                      getLlmSttPrompts(settings, llmSttModel).prompts.find(
                        (p) => p.id === ASTRA_DEFAULT_PROMPT_ID,
                      )?.prompt ?? ""
                    }
                    canDelete={(promptId) => promptId !== ASTRA_DEFAULT_PROMPT_ID}
                    onSelect={(promptId) => selectLlmSttPrompt(llmSttModel, promptId)}
                    onCreate={async (name, text) => {
                      const result = await commands.addLlmSttPrompt(llmSttModel, name, text);
                      if (result.status === "error") {
                        toast.error(result.error);
                        return false;
                      }
                      await refreshSettings();
                      await selectLlmSttPrompt(llmSttModel, result.data.id);
                      return true;
                    }}
                    onUpdate={async (promptId, name, text) => {
                      const result = await commands.updateLlmSttPrompt(llmSttModel, promptId, name, text);
                      if (result.status === "error") toast.error(result.error);
                      await refreshSettings();
                    }}
                    onDelete={async (promptId) => {
                      const result = await commands.deleteLlmSttPrompt(llmSttModel, promptId);
                      if (result.status === "error") toast.error(result.error);
                      await refreshSettings();
                    }}
                  />
                  </SttDetails>
                </div>
              )}

              {!isCliSignInPreset && (
              <SttDetails label={t("settings.advanced.remoteStt.baseUrl.title")} inline={remotePreset === "custom"}>
              <SettingContainer
                title={t("settings.advanced.remoteStt.baseUrl.title")}
                description={t("settings.advanced.remoteStt.baseUrl.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <Input
                  type="text"
                  value={baseUrlInput}
                  onChange={(event) => {
                    const url = event.target.value;
                    if (apiKeyInput && !remoteSttKeyDraftSaveArgs(keyDraft, keyPreset, url)) {
                      setApiKeyInput("");
                      setNewKeyName("");
                      setKeyDraft(null);
                      toast.error(t("onboarding.remoteSttWizard.apiKeyContextChanged"));
                    }
                    setBaseUrlInput(url);
                  }}
                  onBlur={() => void handleBaseUrlBlur()}
                  placeholder={t("settings.advanced.remoteStt.baseUrl.placeholder")}
                  className="w-full"
                  disabled={!canEditCustomEndpoint}
                />
              </SettingContainer>
              </SttDetails>
              )}

              {isProfileScoped &&
                remotePreset === "custom" &&
                !canEditCustomEndpoint && (
                  <div className="mx-4 rounded-lg border border-amber-400/35 bg-amber-400/10 p-3 text-xs text-amber-100">
                    <p>
                      {t(
                        "modelSelector.profileRemoteCustomGuard",
                        "Custom endpoint URL and HTTP settings are shared globally and can only be edited when the Default profile uses the Custom preset.",
                      )}
                    </p>
                    <button
                      type="button"
                      onClick={handleOpenDefaultProfile}
                      className="mt-2 inline-flex font-medium text-amber-200 underline decoration-amber-300/70 underline-offset-2 transition-colors hover:text-white"
                    >
                      {t("modelSelector.openDefaultProfile", "Open Default profile")}
                    </button>
                  </div>
                )}

              {(currentRemoteInterface === "gemini_transcribe" ||
                currentRemoteInterface === "gemini_live") && (
                <>
                  <SettingContainer
                    title={`${geminiModelDisplayName} connection route`}
                    description={uiText("uiText.The_transcription_model_is_Googles_14851bf")}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    layout="stacked"
                  >
                    <Select
                      value={remotePreset === "google" ? "google" : "vercel"}
                      options={[
                        {
                          value: "vercel",
                          get label() { return uiText("uiText.Vercel_AI_Gateway_Recommended_072f5d4"); },
                        },
                        {
                          value: "google",
                          get label() { return uiText("uiText.Google_Gemini_API_Experimental_direct_d51ed64"); },
                        },
                      ]}
                      onChange={(value) => void handleGeminiRouteChange(value)}
                      isClearable={false}
                      className="w-full"
                    />
                  </SettingContainer>

                  {remotePreset === "google" ? (
                    <div className="mx-4 rounded-lg border border-red-500/45 bg-red-500/10 p-3 text-xs text-red-100">
                      <p className="font-semibold text-red-300">
                        {uiText("uiText.Experimental_direct_Google_connection_use_a7219ba")}
                      </p>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.connection")}>
                      <p className="mt-1">
                        {uiText("uiText.AivoRelay_has_not_yet_verified_5b278af")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.You_must_configure_the_correct_e08fc6a")}
                      </p>
                      <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
                        <a
                          href="https://aistudio.google.com/app/apikey"
                          target="_blank"
                          rel="noreferrer"
                          className="text-red-200 hover:underline"
                        >
                          {uiText("uiText.Google_AI_Studio_API_keys_3e4cb43")}
                        </a>
                        <a
                          href="https://docs.cloud.google.com/billing/docs/how-to/budgets-spend-caps"
                          target="_blank"
                          rel="noreferrer"
                          className="text-red-200 hover:underline"
                        >
                          {uiText("uiText.Google_Spend_Cap_setup_and_4d95ea7")}
                        </a>
                      </div>
                      </SttDetails>
                    </div>
                  ) : (
                    <div className="mx-4 rounded-lg border border-emerald-400/25 bg-emerald-400/5 p-3 text-xs text-text/80">
                      <p className="font-medium text-emerald-200">
                        {uiText("uiText.Recommended_for_testing_60c0f34")}
                      </p>
                      <p className="mt-2 text-amber-100">
                        {uiText("uiText.Privacy_Hobby_and_Trial_Pro_a757286")}
                      </p>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.connection")}>
                      <p className="mt-1">
                        {uiText("uiText.Vercel_is_the_gateway_not_977afa7")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.Create_a_dedicated_Vercel_AI_fe7756f")}
                      </p>
                      <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
                        <a
                          href="https://vercel.com/ai-gateway"
                          target="_blank"
                          rel="noreferrer"
                          className="text-emerald-200 hover:underline"
                        >
                          {uiText("uiText.Open_Vercel_AI_Gateway_bbeb2da")}
                        </a>
                        <a
                          href="https://vercel.com/changelog/updates-to-terms-of-service-march-2026"
                          target="_blank"
                          rel="noreferrer"
                          className="text-amber-100 hover:underline"
                        >
                          {uiText("uiText.Vercel_datatraining_defaults_6306318")}
                        </a>
                      </div>
                      </SttDetails>
                    </div>
                  )}

                  <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                  <div className="mx-4 rounded-lg border border-amber-300/20 bg-amber-300/5 p-3 text-xs text-text/75">
                    {currentRemoteInterface === "gemini_live" ? (
                      <>
                        {uiText("uiText.Gemini_35_Transcribe_Live_streams_0e93f54")} {remotePreset === "vercel" && (
                          <>
                            {uiText("uiText.After_you_stop_finalization_may_df71168")}
                          </>
                        )}
                      </>
                    ) : (
                      <>
                        {uiText("uiText.Gemini_35_Transcribe_processes_completed_a185470")} {remotePreset === "google" ? (
                          <>
                            {uiText("uiText.Google_Direct_requires_the_complete_409681d")}
                          </>
                        ) : (
                          <>
                            {uiText("uiText.Text_output_supports_audio_up_7113ac0")}
                          </>
                        )}{" "}{uiText("uiText.Known_language_choices_use_Googles_7530b91")}
                      </>
                    )}
                  </div>
                  </SttDetails>
                  <SettingContainer
                    title={t("settings.gemini.dictationMode.title", "Dictation transcription mode")}
                    description={t("settings.gemini.dictationMode.description", "Used by ordinary Transcribe shortcuts. Transcribe File keeps its own mode.")}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    layout="stacked"
                  >
                    <Select
                      value={String((settings as any)?.gemini_dictation_mode ?? (settings as any)?.gemini_file_mode ?? "smart")}
                      options={[
                        {
                          value: "smart",
                          label: t("settings.gemini.mode.smart", "Smart"),
                        },
                        { value: "verbatim", label: t("settings.gemini.mode.verbatim", "Verbatim") },
                      ]}
                      onChange={value => value && void invoke("change_gemini_dictation_mode_setting", { mode: value }).then(() => refreshSettings())}
                      isClearable={false}
                      className="w-full"
                    />
                  </SettingContainer>
                  {currentRemoteInterface === "gemini_live" && (
                    <>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.advanced")}>
                      <GeminiEarlyFinalizationSettings />
                      <SettingContainer
                        title={t("settings.gemini.liveMode.initialTitle", "Initial mode for AivoRelay Live Monitor")}
                        description={t("settings.gemini.liveMode.initialDescription", "Live Monitor is AivoRelay's continuous transcription workspace, not a Gemini model or API mode. This setting is used only as the initial Smart or Verbatim choice when Live Monitor creates its own Gemini settings for the first time. It does not affect ordinary dictation or Transcribe File. After initialization, Live Monitor keeps an independent value; change it in Live Monitor's Session settings.")}
                        descriptionMode={descriptionMode}
                        grouped={grouped}
                        layout="stacked"
                      >
                        <Select
                          value={String((settings as any)?.gemini_live_mode ?? "smart")}
                          options={[
                            { value: "smart", label: t("settings.gemini.mode.smart", "Smart") },
                            { value: "verbatim", label: t("settings.gemini.mode.verbatim", "Verbatim") },
                          ]}
                          onChange={value => value && void updateSetting("gemini_live_mode" as any, value as any)}
                          isClearable={false}
                          className="w-full"
                        />
                      </SettingContainer>
                      </SttDetails>
                      <div className="mx-4 rounded-lg border border-amber-400/35 bg-amber-400/10 p-3 text-xs text-amber-100">
                        {t(
                          "settings.gemini.liveLimitWarning",
                          "Gemini Live supports sessions up to 10 minutes. AivoRelay automatically finalizes at 9:50 to preserve the transcript.",
                        )}
                      </div>
                    </>
                  )}
                </>
              )}

              {currentRemoteInterface === "reson8" && (
                <div className="mx-4 rounded-lg border border-emerald-400/25 bg-emerald-400/5 p-3 text-xs text-text/80">
                  <p className="font-medium text-emerald-200">
                    {uiText("uiText.Reson8_rumble2_9486e75")}
                  </p>
                  <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                  <p className="mt-1">
                    {t(
                      "modelSelector.remoteApiRows.reson8.description",
                      "Live dictation and Live Monitor stream interim previews and finalized speech chunks over WebSocket. Also supports prerecorded file transcription.",
                    )}
                  </p>
                  <p className="mt-1 text-text/65">
                    {uiText("uiText.Uses_Reson8aposs_native_WebSocket_realtime_59fdb4c")} <code>Authorization: ApiKey</code>{uiText("uiText.Optional_language_selection_sends_the_f00eaa0")}
                  </p>
                  </SttDetails>
                </div>
              )}

              {currentRemoteInterface === "elevenlabs" && (
                <>
                  <SettingContainer
                    title={t(
                      "settings.advanced.remoteStt.elevenlabs.modelTitle",
                      "ElevenLabs STT Model",
                    )}
                    description={t(
                      "settings.advanced.remoteStt.elevenlabs.modelDescription",
                      "Select scribe_v3_live for realtime dictation and Live Monitor with automatic scribe_v3 file companion, or scribe_v3 for completed-recording and file HTTP transcription only.",
                    )}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    layout="stacked"
                  >
                    <Select
                      value={
                        modelIdInput.trim() ||
                        REMOTE_STT_ELEVENLABS_DEFAULT_MODEL
                      }
                      options={elevenlabsModelOptions}
                      onChange={handleGroqModelChange}
                      isClearable={false}
                      className="w-full"
                    />
                  </SettingContainer>
                  {(modelIdInput.trim() || effectiveRemoteModelId.trim()) ===
                    REMOTE_STT_ELEVENLABS_FILE_MODEL && (
                    <div className="mx-4 rounded-lg border border-amber-400/35 bg-amber-400/10 p-3 text-xs text-amber-100">
                      {t(
                        "settings.advanced.remoteStt.elevenlabs.scribeV3FileOnlyNotice",
                        "scribe_v3 supports completed dictation recordings and file transcription (Text, SRT, VTT with word timestamps) only — live streaming, interim preview, and Live Monitor are not supported on scribe_v3.",
                      )}
                    </div>
                  )}
                  <SttDetails label={t("settings.advanced.remoteStt.sections.advanced")}>
                  <ToggleSwitch
                    label={t(
                      "settings.advanced.remoteStt.elevenlabs.noVerbatim.title",
                      "No filler words",
                    )}
                    description={t(
                      "settings.advanced.remoteStt.elevenlabs.noVerbatim.description",
                      "Removes filler words, false starts and non-speech sounds (no_verbatim). Applies to live dictation, completed recordings and files.",
                    )}
                    checked={elevenLabsNoVerbatim}
                    onChange={(enabled) =>
                      void updateSetting("elevenlabs_stt_no_verbatim" as any, enabled as any)
                    }
                    isUpdating={isUpdating("elevenlabs_stt_no_verbatim")}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />
                  <ToggleSwitch
                    label={t(
                      "settings.advanced.remoteStt.elevenlabs.numbersAsDigits.title",
                      "Numbers as digits",
                    )}
                    description={t(
                      "settings.advanced.remoteStt.elevenlabs.numbersAsDigits.description",
                      "Writes numbers as digits (numbers_format=digits). The realtime API has no such option, so it applies to completed recordings and files only.",
                    )}
                    checked={elevenLabsNumbersAsDigits}
                    onChange={(enabled) =>
                      void updateSetting("elevenlabs_stt_numbers_as_digits" as any, enabled as any)
                    }
                    isUpdating={isUpdating("elevenlabs_stt_numbers_as_digits")}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />
                  <ToggleSwitch
                    label={t(
                      "settings.advanced.remoteStt.elevenlabs.tagAudioEvents.title",
                      "Tag sounds like (laughter)",
                    )}
                    description={t(
                      "settings.advanced.remoteStt.elevenlabs.tagAudioEvents.description",
                      "Adds tags for non-speech sounds such as (laughter) to the text (tag_audio_events). Applies to completed recordings and files only.",
                    )}
                    checked={elevenLabsTagAudioEvents}
                    onChange={(enabled) =>
                      void updateSetting("elevenlabs_stt_tag_audio_events" as any, enabled as any)
                    }
                    isUpdating={isUpdating("elevenlabs_stt_tag_audio_events")}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />
                  </SttDetails>
                  <ToggleSwitch
                    id="settings-elevenlabs-zero-retention"
                    label={t(
                      "settings.advanced.remoteStt.elevenlabs.zeroRetention.title",
                      "Don't let ElevenLabs keep data",
                    )}
                    description={
                      <span className="font-medium text-red-300">
                        {t("settings.advanced.remoteStt.elevenlabs.zeroRetention.warning")}
                      </span>
                    }
                    checked={elevenLabsZeroRetention}
                    onChange={(enabled) =>
                      void updateSetting("elevenlabs_stt_zero_retention" as any, enabled as any)
                    }
                    isUpdating={isUpdating("elevenlabs_stt_zero_retention")}
                    descriptionMode="inline"
                    grouped={grouped}
                  />
                  <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                  <div className="mx-4 rounded-lg border border-cyan-400/25 bg-cyan-400/5 p-3 text-xs text-text/80">
                    <p className="font-medium text-cyan-200">
                      {t(
                        "settings.advanced.remoteStt.elevenlabs.infoTitle",
                        "ElevenLabs · Scribe v3 Live (scribe_v3_live) & Scribe v3 (scribe_v3)",
                      )}
                    </p>
                    <p className="mt-1">
                      {t(
                        "modelSelector.remoteApiRows.elevenlabs.description",
                        "Realtime streaming (scribe_v3_live) with interim preview and live speaker diarization; file transcription and completed recordings use the scribe_v3 HTTP companion.",
                      )}
                    </p>
                    <p className="mt-1 text-text/65">
                      {t(
                        "settings.advanced.remoteStt.elevenlabs.infoDetails",
                        "When scribe_v3_live is selected, live dictation and Live Monitor stream over ElevenLabs Realtime WebSocket (xi-api-key, 16 kHz PCM), while completed-recording fallback and Transcribe File explicitly use the scribe_v3 HTTP companion (POST /v1/speech-to-text) with word-level timestamps for Text, SRT, and VTT. Selecting scribe_v3 directly uses completed-recording and file HTTP transcription only (never live). Active profile/global language hints are supported. Realtime sends Custom Words as keyterm_library; completed recordings and files send them as keyterms (up to 100 terms within ElevenLabs limits) and also apply them locally after transcription. Free-form STT prompts and Translate to English are not supported.",
                      )}
                    </p>
                    <p className="mt-2">
                      <a
                        href="https://elevenlabs.io/app/settings/api-keys"
                        target="_blank"
                        rel="noreferrer"
                        className="text-cyan-300 hover:underline"
                      >
                        {t(
                          "settings.advanced.remoteStt.elevenlabs.apiKeysLink",
                          "ElevenLabs API Keys",
                        )}
                      </a>
                    </p>
                  </div>
                  </SttDetails>
                </>
              )}

              {(currentRemoteInterface === "openai_live_transcribe" ||
                currentRemoteInterface === "openai_realtime_whisper") && (
                <>
                  {currentRemoteInterface === "openai_realtime_whisper" && (
                    <div className="mx-4 rounded-lg border border-red-500/50 bg-red-500/10 p-3 text-xs text-red-100">
                      <p className="font-semibold text-red-300">
                        {uiText("uiText.Legacy_model_gptrealtimewhisper_e55bac1")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.Kept_for_compatibility_only_For_e889c25")}
                      </p>
                      <a
                        href="https://developers.openai.com/cookbook/examples/migrating_from_whisper_to_gpt_transcribe"
                        target="_blank"
                        rel="noreferrer"
                        className="mt-2 inline-block text-red-300 hover:underline"
                      >
                        {uiText("uiText.OpenAI_migration_guide_5f614bf")}
                      </a>
                    </div>
                  )}

                  {currentRemoteInterface === "openai_live_transcribe" && (
                    <SettingContainer
                      title={uiText("uiText.Realtime_transcription_keywords_c6c44fa")}
                      description={uiText("uiText.Optional_vocabulary_hints_for_gptlivetranscri_701f9b9")}
                      descriptionMode={descriptionMode}
                      grouped={grouped}
                      layout="stacked"
                    >
                      <SttDetails label={t("settings.advanced.remoteStt.sections.keywords")}>
                      <Textarea
                        value={openAiRealtimeWhisperKeywordsInput}
                        onChange={(event) =>
                          setOpenAiRealtimeWhisperKeywordsInput(event.target.value)
                        }
                        onBlur={handleOpenAiRealtimeWhisperKeywordsBlur}
                        placeholder={"AivoRelay\nDeepgram\nAC-42"}
                        className="w-full min-h-[120px]"
                      />
                      <TextFileActions
                        className="mt-2"
                        value={openAiRealtimeWhisperKeywordsInput}
                        defaultFileName="openai-realtime-keywords.txt"
                        validate={(text) => {
                          const invalid = text
                            .split(/\r?\n/)
                            .map((keyword) => keyword.trim())
                            .filter((keyword) => /[<>]/.test(keyword));
                          return invalid.length > 0
                            ? `Invalid keywords: ${invalid.join(", ")}`
                            : null;
                        }}
                        onOpen={async (text) => {
                          const normalizedKeywords = text
                            .split(/\r?\n/)
                            .map((keyword) => keyword.trim())
                            .filter((keyword) => keyword.length > 0)
                            .join("\n");
                          setOpenAiRealtimeWhisperKeywordsInput(normalizedKeywords);
                          if (normalizedKeywords !== openAiRealtimeWhisperKeywords) {
                            await updateSetting(
                              "openai_realtime_whisper_keywords" as any,
                              normalizedKeywords as any,
                            );
                          }
                        }}
                      />
                      </SttDetails>
                      {invalidOpenAiRealtimeKeywords.length > 0 && (
                        <p className="mt-2 text-xs text-red-300">
                          {uiText("uiText.Invalid_lines_will_be_removed_ca44ca5")} {invalidOpenAiRealtimeKeywords.join(", ")}
                        </p>
                      )}
                    </SettingContainer>
                  )}

                  <SettingContainer
                    title={uiText("uiText.Realtime_transcription_delay_4debd1f")}
                    description={`Controls how much audio context ${effectiveRemoteModelId} gets before AivoRelay asks for a transcript chunk. Faster settings show text sooner; slower settings provide more context.`}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    layout="stacked"
                  >
                    <Select
                      value={openAiRealtimeWhisperDelay}
                      options={openAiRealtimeWhisperDelayOptions}
                      onChange={handleOpenAiRealtimeWhisperDelayChange}
                      isClearable={false}
                      className="w-full"
                    />
                  </SettingContainer>

                  <SttDetails label={t("settings.advanced.remoteStt.sections.advanced")}>
                  <ToggleSwitch
                    checked={openAiRealtimeWhisperFlattenEnabled}
                    onChange={(enabled) =>
                      void updateSetting(
                        "openai_realtime_whisper_flatten_enabled" as any,
                        enabled as any,
                      )
                    }
                    isUpdating={isUpdating(
                      "openai_realtime_whisper_flatten_enabled" as any,
                    )}
                    label={uiText("uiText.Wait_for_the_complete_recording_83923c0")}
                    description={`Record the whole utterance first, then send it to ${effectiveRemoteModelId} for a final transcript instead of showing live deltas.`}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />

                  <div className="mx-4 rounded-lg border border-emerald-400/20 bg-emerald-400/5 p-3 text-xs text-text/80">
                    <p className="font-medium text-text">
                      {uiText("uiText.Uses_OpenAI_Realtime_transcription_sessions_774e9c8")}
                    </p>
                    <p className="mt-1">
                      {uiText("uiText.Live_mode_sends_audio_continuously_3d49fc0")}
                    </p>
                    <p className="mt-1">
                      {uiText("uiText.Flatten_mode_keeps_the_same_688b3bc")}
                    </p>
                    <p className="mt-1">
                      {currentRemoteInterface === "openai_live_transcribe"
                        ? uiText("uiText.The_active_global_or_profile_73790d4")
                        : uiText("uiText.This_legacy_model_receives_language_61edeb5")}
                    </p>
                    <p className="mt-2">
                      <a
                        href="https://developers.openai.com/api/docs/guides/transcription"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {uiText("uiText.OpenAI_transcription_model_guide_9feb5c9")}
                      </a>
                    </p>
                  </div>
                  </SttDetails>
                </>
              )}

              {currentRemoteInterface === "openai_transcribe" && (
                <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                <div className="mx-4 rounded-lg border border-emerald-400/20 bg-emerald-400/5 p-3 text-xs text-text/80">
                  <p className="font-medium text-text">
                    {uiText("uiText.Uses_the_file_transcription_API_7047150")}
                  </p>
                  <p className="mt-1">
                    {uiText("uiText.AivoRelay_records_the_complete_utterance_9dc5916")}
                  </p>
                  <p className="mt-2">
                    <a
                      href="https://developers.openai.com/api/docs/guides/speech-to-text"
                      target="_blank"
                      rel="noreferrer"
                      className="multi:text-(--accent) hover:underline"
                    >
                      {uiText("uiText.OpenAI_file_transcription_guide_6137bb2")}
                    </a>
                  </p>
                </div>
                </SttDetails>
              )}

              {showOpenAiRealtimeNotes && (
                <div className="mx-4 rounded-lg border border-blue-400/20 bg-blue-400/5 p-3 text-xs text-text/80">
                  {(
                    currentRemoteInterface === "openai_realtime_agent" ||
                    currentRemoteInterface === "openai_realtime_agent_legacy"
                  ) ? (
                    <>
                      <p className="font-medium text-text">
                        {uiText("uiText.How_to_configure_OpenAI_key_00aff18")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.This_mode_uses_the_active_ce455d5")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.The_prompt_is_meaningful_here_12d28b7")}
                      </p>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.prompt")}>
                      <div className="mt-3 rounded-lg border border-blue-400/20 bg-black/20 p-3">
                        <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                          <div>
                            <p className="font-medium text-text">
                              {uiText("uiText.Realtime_voiceagent_STT_prompt_50b2587")}
                            </p>
                            <p className="mt-0.5 text-[11px] text-text/60">
                              {uiText("uiText.Source_922acd2")} {realtimeAgentPromptSource} {uiText("uiText.Language_088283b")}{" "}
                              {getLanguageLabel(effectiveRealtimeAgentLanguage)}
                            </p>
                          </div>
                          <div className="flex flex-wrap gap-2">
                            {activeProfile && !activeProfileUsesSttPrompt && (
                              <Button
                                variant="ghost"
                                size="sm"
                                disabled={isSavingRealtimeAgentPrompt}
                                onClick={() =>
                                  void handleUseProfileRealtimeAgentPrompt()
                                }
                              >
                                {uiText("uiText.Use_Profile_8d864a6")}
                              </Button>
                            )}
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={isSavingRealtimeAgentPrompt}
                              onClick={() =>
                                setRealtimeAgentPromptDraft(
                                  REALTIME_AGENT_PROMPT_TEMPLATE,
                                )
                              }
                            >
                              {uiText("uiText.Starter_438226d")}
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={isSavingRealtimeAgentPrompt}
                              onClick={() => void handleResetRealtimeAgentPrompt()}
                            >
                              {uiText("uiText.Reset_44c57ab")}
                            </Button>
                            <Button
                              variant="secondary"
                              size="sm"
                              disabled={
                                isSavingRealtimeAgentPrompt ||
                                !realtimeAgentPromptDirty
                              }
                              onClick={() => void handleSaveRealtimeAgentPrompt()}
                            >
                              {uiText("uiText.Save_efc007a")}
                            </Button>
                          </div>
                        </div>
                        <Textarea
                          value={realtimeAgentPromptDraft}
                          onChange={(event) =>
                            setRealtimeAgentPromptDraft(event.target.value)
                          }
                          placeholder={uiText("uiText.Add_names_vocabulary_formatting_rules_8a881db")}
                          className="min-h-[120px] w-full resize-y border-blue-400/20 bg-(--well,#151515) text-sm"
                        />
                        <TextFileActions
                          className="mt-2"
                          value={realtimeAgentPromptDraft}
                          defaultFileName="realtime-agent-prompt.txt"
                          disabled={isSavingRealtimeAgentPrompt}
                          onOpen={setRealtimeAgentPromptDraft}
                        />
                        {!realtimeAgentPromptDraft.trim() && (
                          <div className="mt-2 rounded-md border border-amber-400/40 bg-amber-400/10 p-2 text-[11px] text-amber-100">
                            {uiText("uiText.Empty_prompt_means_use_the_758bfe2")}
                          </div>
                        )}
                        <p className="mt-2 text-[11px] text-text/60">
                          {uiText("uiText.Variables_supported_here_731ebd6")}{" "}
                          <span className="font-mono">${"{language}"}</span>{" "}
                          {uiText("uiText.and_cffa50a")}{" "}
                          <span className="font-mono">
                            ${"{translate_to_english}"}
                          </span>
                          {uiText("uiText.For_Follow_OS_Input_Language_f26659b")}
                        </p>
                        <details className="mt-3">
                          <summary className="cursor-pointer text-blue-300">
                            {uiText("uiText.Full_instruction_preview_d716807")}
                          </summary>
                          <Textarea
                            value={realtimeAgentInstructionPreview}
                            readOnly
                            className="mt-2 min-h-[150px] w-full resize-y border-blue-400/20 bg-(--well,#101010) text-xs font-mono text-text/80"
                          />
                        </details>
                      </div>
                      </SttDetails>
                      <details className="mt-2">
                        <summary className="cursor-pointer text-blue-300">
                          {uiText("uiText.What_this_mode_actually_does_ee9d64c")}
                        </summary>
                        <ul className="mt-2 list-disc space-y-1 pl-5">
                          <li>
                            {uiText("uiText.This_is_not_the_normal_6769602")}
                          </li>
                          <li>
                            {uiText("uiText.AivoRelay_opens_a_Realtime_WebSocket_a7dd5b4")}
                            <span className="font-mono">
                              {" "}
                              {effectiveRemoteModelId.trim() || "gpt-realtime-2.1"}
                            </span>{uiText("uiText.sends_24_kHz_PCM_audio_2105cd4")}
                          </li>
                          <li>
                            {uiText("uiText.Translation_to_English_is_promptdriven_ab97c40")}
                          </li>
                          <li>
                            {uiText("uiText.Base_URL_must_stay_as_cc6fb76")}
                          </li>
                        </ul>
                      </details>
                    </>
                  ) : (
                    <>
                      <div className="mb-3 rounded-lg border border-red-500/50 bg-red-500/15 p-3 text-red-100">
                        <p className="font-semibold uppercase tracking-wide multi:normal-case multi:tracking-[inherit]">
                          {uiText("uiText.Important_output_language_warning_42a2205")}
                        </p>
                        <p className="mt-1">
                          {uiText("uiText.This_model_can_listen_to_1470232")}
                        </p>
                        <p className="mt-1">
                          {uiText("uiText.If_you_leave_language_on_732b8ca")}
                        </p>
                      </div>
                      <p className="font-medium text-text">
                        {uiText("uiText.How_to_configure_OpenAI_key_d4e1407")}
                      </p>
                      <div className="mt-3 rounded-lg border border-violet-300/25 bg-black/20 p-3">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div>
                            <p className="font-medium text-text">
                              {uiText("uiText.Output_target_58fd1e5")}
                            </p>
                            <p className="mt-0.5 text-[11px] text-text/60">
                              {uiText("uiText.Source_922acd2")} {realtimeLanguageSettingSource}
                            </p>
                          </div>
                          <span className="rounded-md border border-violet-300/25 bg-violet-300/10 px-2 py-1 text-xs font-medium text-violet-100">
                            {realtimeTranslateOutputTarget}
                          </span>
                        </div>
                        <p className="mt-2 text-[11px] text-text/65">
                          {uiText("uiText.Change_this_in_the_active_a44863f")}
                        </p>
                      </div>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                      <p className="mt-1">
                        {uiText("uiText.This_mode_uses_the_active_b8c4e65")}
                      </p>
                      <p className="mt-1">
                        {uiText("uiText.For_samelanguage_STT_set_Translate_f65c08e")}
                      </p>
                      </SttDetails>
                      <details className="mt-2">
                        <summary className="cursor-pointer text-blue-300">
                          {uiText("uiText.What_this_mode_actually_does_ee9d64c")}
                        </summary>
                        <ul className="mt-2 list-disc space-y-1 pl-5">
                          <li>
                            {uiText("uiText.AivoRelay_opens_the_Realtime_translation_25ff0a7")}
                            <span className="font-mono">
                              {" "}
                              gpt-realtime-translate
                            </span>.
                          </li>
                          <li>
                            {uiText("uiText.With_Translate_to_English_OFF_c93639b")}
                          </li>
                          <li>
                            {uiText("uiText.With_Translate_to_English_ON_64627c0")}
                          </li>
                          <li>
                            {uiText("uiText.OpenAI_exposes_targetlanguage_configuration_h_66ae8a9")}
                          </li>
                        </ul>
                      </details>
                    </>
                  )}
                </div>
              )}

              {remotePreset === "custom" ? (
                <>
                  <ToggleSwitch
                    checked={remoteAllowInsecureHttp}
                    onChange={(enabled) =>
                      void handleRemoteHttpOverrideChange(enabled)
                    }
                    disabled={!canEditCustomEndpoint}
                    isUpdating={false}
                    label={t("settings.advanced.remoteStt.customHttpOverride.title")}
                    description={t(
                      "settings.advanced.remoteStt.customHttpOverride.description",
                    )}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />

                  {remoteAllowInsecureHttp ? (
                    <div className="mx-4 rounded-lg border border-red-500/40 bg-red-500/10 p-3 text-sm text-red-200">
                      {t("settings.advanced.remoteStt.customHttpOverride.warning")}
                    </div>
                  ) : null}
                </>
              ) : null}

              {currentRemoteInterface === "groq" && (
                <SettingContainer
                  title={uiText("uiText.Groq_Model_f656faa")}
                  description={uiText("uiText.Choose_the_Groq_OpenAIcompatible_transcriptio_f0453fa")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Select
                    value={modelIdInput}
                    options={groqModelOptions}
                    onChange={handleGroqModelChange}
                    isClearable={false}
                    className="w-full"
                  />
                </SettingContainer>
              )}

              {currentRemoteInterface === "custom" && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.modelId.title")}
                  description={t("settings.advanced.remoteStt.modelId.description")}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Input
                    type="text"
                    value={modelIdInput}
                    required
                    aria-invalid={!modelIdInput.trim()}
                    onChange={(event) => {
                      const nextValue = event.target.value;
                      setModelIdInput(nextValue);
                      setCustomModelId(nextValue);
                    }}
                    onBlur={handleModelIdBlur}
                    placeholder={t("settings.advanced.remoteStt.modelId.placeholder")}
                    className="w-full"
                    disabled={isProfileScoped && !canEditCustomEndpoint}
                  />
                </SettingContainer>
              )}
            </>
          )}

          {showSonioxFields && (
            <>
              <div className="p-3 bg-yellow-500/10 border border-yellow-500/30 rounded-lg text-sm text-yellow-400 mx-4 mt-2">
                {t("onboarding.remoteSttWizard.sonioxRealtimeWarning")}
              </div>
              <SttDetails label={t("settings.advanced.remoteStt.sections.help")}>
              <TellMeMore
                title={t("settings.advanced.soniox.tellMeMore.title")}
              >
                <div className="space-y-3">
                  <p>
                    <strong>{t("settings.advanced.soniox.tellMeMore.headline")}</strong>
                  </p>
                  <p>{t("settings.advanced.soniox.tellMeMore.liveFlow")}</p>
                  <p>{t("settings.advanced.soniox.tellMeMore.stopFlow")}</p>
                  <div>
                    <p className="mb-1 font-medium">
                      {t("settings.advanced.soniox.tellMeMore.userStory.title")}
                    </p>
                    <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                      <li>{t("settings.advanced.soniox.tellMeMore.userStory.item1")}</li>
                      <li>{t("settings.advanced.soniox.tellMeMore.userStory.item2")}</li>
                      <li>{t("settings.advanced.soniox.tellMeMore.userStory.item3")}</li>
                    </ul>
                  </div>
                  <p className="text-text/80">
                    {t("settings.advanced.soniox.tellMeMore.tip")}
                  </p>
                </div>
              </TellMeMore>

              <SettingContainer
                title={t("settings.advanced.soniox.reset.title")}
                description={t("settings.advanced.soniox.reset.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              >
                <Button variant="secondary" size="sm" onClick={handleResetSonioxDefaults}>
                  {t("settings.advanced.soniox.reset.button")}
                </Button>
              </SettingContainer>

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.soniox.tellMeMore.parametersTitle")}
                >
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {["model", "live", "timeout"].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.soniox.tellMeMore.parameters.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>
              </SttDetails>

              <SettingContainer
                title={t("settings.advanced.soniox.model.title")}
                description={t("settings.advanced.soniox.model.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <Select
                  value={sonioxModelMode}
                  options={sonioxModelOptions}
                  onChange={handleSonioxModelChange}
                  placeholder={t("settings.advanced.soniox.model.placeholder")}
                  isClearable={false}
                  className="w-full"
                />
              </SettingContainer>

              {showSonioxRealtimeModelUpgrade && (
                <div className="mx-4 rounded border border-cyan-500/30 bg-cyan-500/10 p-3 text-sm text-cyan-100">
                  <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                    <div className="min-w-0">
                      <p className="font-medium">
                        {t(
                          "settings.advanced.soniox.model.upgradeTitle",
                          "Soniox real-time v6 is available",
                        )}
                      </p>
                      <p className="mt-1 text-cyan-200/90">
                        {t("settings.advanced.soniox.model.upgradeDescription", {
                          currentModel: trimmedSonioxModel || sonioxModel,
                          targetModel: SONIOX_DEFAULT_REALTIME_MODEL,
                          defaultValue:
                            "You are using {{currentModel}}. Click here to switch this field to {{targetModel}} and apply it.",
                        })}
                      </p>
                    </div>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={handleUpgradeSonioxRealtimeModel}
                      disabled={
                        isUpgradingSonioxModel || isUpdating("soniox_model")
                      }
                      className="inline-flex shrink-0 items-center justify-center gap-2 whitespace-nowrap"
                    >
                      <RefreshCw
                        className={`h-3.5 w-3.5 ${
                          isUpgradingSonioxModel ? "animate-spin" : ""
                        }`}
                      />
                      {t(
                        "settings.advanced.soniox.model.upgradeButton",
                        "Update to stt-rt-v6",
                      )}
                    </Button>
                  </div>
                </div>
              )}

              {sonioxModelMode === "custom" && (
                <SettingContainer
                  title={t(
                    "settings.advanced.soniox.model.customTitle",
                    "Custom model id",
                  )}
                  description={t(
                    "settings.advanced.soniox.model.customDescription",
                    "Enter the exact Soniox model id. Models starting with stt-rt use the real-time path; models starting with stt-async use the async file/job path.",
                  )}
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <PersistentHintInput
                    type="text"
                    value={customSonioxModelInput}
                    onChange={(event) =>
                      setCustomSonioxModelInput(event.target.value)
                    }
                    onBlur={handleCustomSonioxModelBlur}
                    placeholder="stt-rt-v6"
                    maxLength={
                      customSonioxModelIsAsync
                        ? SONIOX_ASYNC_MODEL_MAX_CHARS
                        : undefined
                    }
                    hint={
                      customSonioxModelIsAsync
                        ? `${customSonioxModelLength}/${SONIOX_ASYNC_MODEL_MAX_CHARS}`
                        : "stt-rt-v6"
                    }
                    hintClassName={
                      customSonioxModelIsAsync &&
                      customSonioxModelLength >
                        SONIOX_ASYNC_MODEL_MAX_CHARS
                        ? "text-red-400"
                        : ""
                    }
                  />
                </SettingContainer>
              )}

              {isSonioxAsyncModel && sonioxModelMode !== "custom" && (
                <div className="mx-4 rounded border border-cyan-500/30 bg-cyan-500/10 p-3 text-sm text-cyan-200">
                  {t(
                    "settings.advanced.soniox.model.asyncNotice",
                    "Soniox async models upload the finished recording as a file, create a transcription job, poll until it completes, then fetch the transcript. That makes them naturally slower for short dictation than one-request providers such as Groq Whisper Turbo. AivoRelay can reduce polling overhead, but it cannot turn the Soniox async file/job pipeline into an instant request.",
                  )}
                </div>
              )}

              <ToggleSwitch
                label={t("settings.advanced.soniox.live.title")}
                description={t("settings.advanced.soniox.live.description")}
                checked={sonioxLiveEnabled}
                onChange={(enabled) =>
                  void updateSetting("soniox_live_enabled" as any, enabled as any)
                }
                isUpdating={isUpdating("soniox_live_enabled")}
                disabled={!sonioxRealtimeControlsEnabled}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              {!sonioxRealtimeControlsEnabled && (
                <p className="text-xs text-text/60">
                  {t("settings.advanced.soniox.live.realtimeOnly")}
                </p>
              )}

              <SttDetails label={t("settings.advanced.remoteStt.sections.advanced")}>
              <SettingContainer
                title={t("settings.advanced.soniox.timeout.title")}
                description={t("settings.advanced.soniox.timeout.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <PersistentHintInput
                  type="number"
                  value={sonioxTimeoutInput}
                  onChange={(event) => setSonioxTimeoutInput(event.target.value)}
                  onBlur={handleSonioxTimeoutBlur}
                  min={10}
                  max={300}
                  hint="30"
                  hintClassName="right-8"
                  inputPaddingClassName="pr-20"
                />
              </SettingContainer>

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.soniox.tellMeMore.realtimeBehavior.title")}
                >
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {[
                      "tokenDraft",
                      "tokenFinal",
                      "manualFinalize",
                      "finMarker",
                      "keepalive",
                      "silenceRule",
                    ].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.soniox.tellMeMore.realtimeBehavior.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <ToggleSwitch
                label={t("settings.advanced.soniox.optimizeDeliveryPreconnect.title")}
                description={t(
                  "settings.advanced.soniox.optimizeDeliveryPreconnect.description",
                )}
                checked={sonioxOptimizeDeliveryPreconnectEnabled}
                onChange={(enabled) =>
                  void updateSetting(
                    "soniox_optimize_delivery_preconnect_enabled" as any,
                    enabled as any,
                  )
                }
                isUpdating={isUpdating(
                  "soniox_optimize_delivery_preconnect_enabled",
                )}
                disabled={!sonioxRealtimeControlsEnabled || sonioxLiveEnabled}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.soniox.tellMeMore.matrix.title")}
                >
                  <div className="space-y-2 text-sm text-text/90">
                    {["live", "languageHints"].map((id) => (
                      <div
                        key={id}
                        className="rounded border border-mid-gray/25 bg-mid-gray/10 p-2"
                      >
                        <p className="font-medium">
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.title`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.whenToUseLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.whenToUse`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.tradeoffLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.tradeoff`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.recommendedLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.recommended`)}
                        </p>
                      </div>
                    ))}
                  </div>
                </TellMeMore>
              </div>

              <ToggleSwitch
                label={t("settings.advanced.soniox.profileLanguageHintOnly.title")}
                description={t(
                  "settings.advanced.soniox.profileLanguageHintOnly.description",
                )}
                checked={sonioxUseProfileLanguageHintOnly}
                onChange={(enabled) =>
                  void updateSetting(
                    "soniox_use_profile_language_hint_only" as any,
                    enabled as any,
                  )
                }
                isUpdating={isUpdating("soniox_use_profile_language_hint_only")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.soniox.tellMeMore.parametersTitle")}
                >
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {[
                      "languageHints",
                      "profileLanguageHintOnly",
                      "strict",
                      "languageIdentification",
                    ].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.soniox.tellMeMore.parameters.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <SettingContainer
                title={t("settings.advanced.soniox.languageHints.title")}
                description={t("settings.advanced.soniox.languageHints.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={sonioxUseProfileLanguageHintOnly}
              >
                <div className="mb-2 flex justify-end gap-2">
                  <a
                    href="https://soniox.com/docs/stt/concepts/supported-languages"
                    target="_blank"
                    rel="noreferrer"
                    className="text-xs multi:text-(--accent) hover:underline"
                  >
                    {t("settings.advanced.soniox.languageHints.supportedLanguagesLink")}
                  </a>
                  <span className="text-xs text-mid-gray/40">·</span>
                  <a
                    href="https://soniox.com/docs/stt/concepts/language-hints"
                    target="_blank"
                    rel="noreferrer"
                    className="text-xs multi:text-(--accent) hover:underline"
                  >
                    {t("settings.advanced.soniox.languageHints.languageHintsDocsLink", "Language hints docs")}
                  </a>
                </div>
                <PersistentHintInput
                  type="text"
                  value={sonioxLanguageHintsInput}
                  onChange={(event) =>
                    setSonioxLanguageHintsInput(event.target.value)
                  }
                  onBlur={handleSonioxLanguageHintsBlur}
                  placeholder={t("settings.advanced.soniox.languageHints.placeholder")}
                  disabled={sonioxUseProfileLanguageHintOnly}
                  hint={`${sonioxLanguageHintCount}/${SONIOX_LANGUAGE_HINTS_MAX_COUNT}`}
                  hintClassName={
                    sonioxLanguageHintsOverLimit ? "text-red-400" : ""
                  }
                  inputPaddingClassName="pr-20"
                  aria-invalid={sonioxLanguageHintsOverLimit}
                />
              </SettingContainer>

              <ToggleSwitch
                label={t("settings.advanced.soniox.languageHintsStrict.title")}
                description={t(
                  "settings.advanced.soniox.languageHintsStrict.description",
                )}
                checked={sonioxLanguageHintsStrict}
                onChange={(enabled) =>
                  void updateSetting(
                    "soniox_language_hints_strict" as any,
                    enabled as any,
                  )
                }
                isUpdating={isUpdating("soniox_language_hints_strict")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <ToggleSwitch
                label={t("settings.advanced.soniox.endpointDetection.title")}
                description={t(
                  "settings.advanced.soniox.endpointDetection.description",
                )}
                checked={sonioxEnableEndpointDetection}
                onChange={(enabled) =>
                  void updateSetting(
                    "soniox_enable_endpoint_detection" as any,
                    enabled as any,
                  )
                }
                isUpdating={isUpdating("soniox_enable_endpoint_detection")}
                disabled={!sonioxRealtimeControlsEnabled}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.soniox.tellMeMore.matrix.title")}
                >
                  <div className="space-y-2 text-sm text-text/90">
                    {["endpointDetection", "finalizeTimeout", "instantStop"].map((id) => (
                      <div
                        key={id}
                        className="rounded border border-mid-gray/25 bg-mid-gray/10 p-2"
                      >
                        <p className="font-medium">
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.title`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.whenToUseLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.whenToUse`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.tradeoffLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.tradeoff`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.soniox.tellMeMore.matrix.recommendedLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.soniox.tellMeMore.matrix.items.${id}.recommended`)}
                        </p>
                      </div>
                    ))}
                  </div>
                  <ul className="list-disc space-y-1 pl-5 mt-3 text-sm text-text/90">
                    {[
                      "endpoint",
                      "endpointSensitivity",
                      "keepalive",
                      "finalizeTimeout",
                      "instantStop",
                    ].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.soniox.tellMeMore.parameters.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <SettingContainer
                title={t("settings.advanced.soniox.maxEndpointDelay.title")}
                description={t("settings.advanced.soniox.maxEndpointDelay.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={!sonioxRealtimeControlsEnabled}
              >
                <PersistentHintInput
                  type="number"
                  value={sonioxMaxEndpointDelayMsInput}
                  onChange={(event) =>
                    setSonioxMaxEndpointDelayMsInput(event.target.value)
                  }
                  onBlur={handleSonioxMaxEndpointDelayBlur}
                  min={500}
                  max={3000}
                  disabled={!sonioxRealtimeControlsEnabled}
                  hint="2000"
                  hintClassName="right-8"
                  inputPaddingClassName="pr-20"
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.soniox.endpointSensitivity.title")}
                description={t(
                  "settings.advanced.soniox.endpointSensitivity.description",
                )}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={!sonioxEndpointSensitivityEnabled}
              >
                <PersistentHintInput
                  type="number"
                  value={sonioxEndpointSensitivityInput}
                  onChange={(event) =>
                    setSonioxEndpointSensitivityInput(event.target.value)
                  }
                  onBlur={handleSonioxEndpointSensitivityBlur}
                  min={-1}
                  max={1}
                  step={0.1}
                  disabled={!sonioxEndpointSensitivityEnabled}
                  hint="0.0"
                  hintClassName="right-8"
                  inputPaddingClassName="pr-20"
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.soniox.keepalive.title")}
                description={t("settings.advanced.soniox.keepalive.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={!sonioxRealtimeControlsEnabled}
              >
                <PersistentHintInput
                  type="number"
                  value={sonioxKeepaliveSecondsInput}
                  onChange={(event) =>
                    setSonioxKeepaliveSecondsInput(event.target.value)
                  }
                  onBlur={handleSonioxKeepaliveBlur}
                  min={5}
                  max={20}
                  disabled={!sonioxRealtimeControlsEnabled}
                  hint="10"
                  hintClassName="right-8"
                  inputPaddingClassName="pr-20"
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.soniox.finalizeTimeout.title")}
                description={t("settings.advanced.soniox.finalizeTimeout.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={!sonioxRealtimeControlsEnabled}
              >
                <PersistentHintInput
                  type="number"
                  value={sonioxLiveFinalizeTimeoutInput}
                  onChange={(event) =>
                    setSonioxLiveFinalizeTimeoutInput(event.target.value)
                  }
                  onBlur={handleSonioxLiveFinalizeTimeoutBlur}
                  min={100}
                  max={20000}
                  disabled={!sonioxRealtimeControlsEnabled}
                  hint="500"
                  hintClassName="right-8"
                  inputPaddingClassName="pr-20"
                />
              </SettingContainer>

              <ToggleSwitch
                label={t("settings.advanced.soniox.instantStop.title")}
                description={t("settings.advanced.soniox.instantStop.description")}
                checked={sonioxLiveInstantStop}
                onChange={(enabled) =>
                  void updateSetting("soniox_live_instant_stop" as any, enabled as any)
                }
                isUpdating={isUpdating("soniox_live_instant_stop")}
                disabled={!sonioxRealtimeControlsEnabled}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <ToggleSwitch
                label={t("settings.advanced.soniox.languageIdentification.title")}
                description={t(
                  "settings.advanced.soniox.languageIdentification.description",
                )}
                checked={sonioxEnableLanguageIdentification}
                onChange={(enabled) =>
                  void updateSetting(
                    "soniox_enable_language_identification" as any,
                    enabled as any,
                  )
                }
                isUpdating={isUpdating("soniox_enable_language_identification")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />
              </SttDetails>

            </>
          )}

          {showDeepgramFields && (
            <>
              <div className="p-3 bg-cyan-500/10 border border-cyan-500/30 rounded-lg text-sm text-cyan-300 mx-4 mt-2">
                {t("settings.advanced.deepgram.banner")}
              </div>

              <SttDetails label={t("settings.advanced.remoteStt.sections.help")}>
              <TellMeMore title={t("settings.advanced.deepgram.tellMeMore.title")}>
                <div className="space-y-3">
                  <p>
                    <strong>{t("settings.advanced.deepgram.tellMeMore.headline")}</strong>
                  </p>
                  <p>{t("settings.advanced.deepgram.tellMeMore.liveFlow")}</p>
                  <p>{t("settings.advanced.deepgram.tellMeMore.stopFlow")}</p>
                  <p className="text-text/80">
                    {t("settings.advanced.deepgram.tellMeMore.tip")}
                  </p>
                </div>
              </TellMeMore>

              <SettingContainer
                title={t("settings.advanced.deepgram.reset.title")}
                description={t("settings.advanced.deepgram.reset.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              >
                <Button variant="secondary" size="sm" onClick={handleResetDeepgramDefaults}>
                  {t("settings.advanced.deepgram.reset.button")}
                </Button>
              </SettingContainer>

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.deepgram.tellMeMore.parametersTitle")}
                >
                  <div className="space-y-2 mb-3 text-sm text-text/90">
                    <div className="rounded border border-mid-gray/25 bg-mid-gray/10 p-2">
                      <p className="font-medium">
                        {t("settings.advanced.deepgram.tellMeMore.matrix.items.model.title")}
                      </p>
                      <p>
                        <strong>
                          {t("settings.advanced.deepgram.tellMeMore.matrix.whenToUseLabel")}
                        </strong>{" "}
                        {t("settings.advanced.deepgram.tellMeMore.matrix.items.model.whenToUse")}
                      </p>
                      <p>
                        <strong>
                          {t("settings.advanced.deepgram.tellMeMore.matrix.tradeoffLabel")}
                        </strong>{" "}
                        {t("settings.advanced.deepgram.tellMeMore.matrix.items.model.tradeoff")}
                      </p>
                      <p>
                        <strong>
                          {t("settings.advanced.deepgram.tellMeMore.matrix.recommendedLabel")}
                        </strong>{" "}
                        {t("settings.advanced.deepgram.tellMeMore.matrix.items.model.recommended")}
                      </p>
                    </div>
                  </div>
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {["model", "timeout", "apiKey"].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.deepgram.tellMeMore.parameters.${id}`)}
                      </li>
                    ))}
                  </ul>
                  <p className="mt-3 mb-1 font-medium">
                    {t("settings.advanced.deepgram.tellMeMore.docs.title")}
                  </p>
                  <ul className="list-disc space-y-1 pl-5 text-sm">
                    <li>
                      <a
                        href="https://developers.deepgram.com/reference/speech-to-text/listen-streaming"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.liveApi")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/audio-keep-alive"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.keepalive")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/finalize"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.finalize")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/close-stream"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.closeStream")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/endpointing"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.endpointing")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/interim-results"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.interimResults")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/smart-format"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.smartFormat")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/model"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.modelOptions")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/stt-troubleshooting-websocket-data-and-net-errors"
                        target="_blank"
                        rel="noreferrer"
                        className="multi:text-(--accent) hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.troubleshooting")}
                      </a>
                    </li>
                  </ul>
                </TellMeMore>
              </div>
              </SttDetails>

              <SettingContainer
                title={t("settings.advanced.deepgram.model.title")}
                description={t("settings.advanced.deepgram.model.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              >
                <Select
                  value={deepgramModelInput}
                  options={deepgramModelOptions}
                  onChange={handleDeepgramModelChange}
                  isClearable={false}
                />
              </SettingContainer>

              <ToggleSwitch
                label={t("settings.advanced.deepgram.live.title")}
                description={t("settings.advanced.deepgram.live.description")}
                checked={deepgramLiveEnabled}
                onChange={(enabled) =>
                  void updateSetting("deepgram_live_enabled" as any, enabled as any)
                }
                isUpdating={isUpdating("deepgram_live_enabled")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <SttDetails label={t("settings.advanced.remoteStt.sections.advanced")}>
              <SettingContainer
                title={t("settings.advanced.deepgram.timeout.title")}
                description={t("settings.advanced.deepgram.timeout.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <Input
                  type="number"
                  value={deepgramTimeoutInput}
                  onChange={(event) => setDeepgramTimeoutInput(event.target.value)}
                  onBlur={handleDeepgramTimeoutBlur}
                  min={10}
                  max={3600}
                  className="w-full"
                />
              </SettingContainer>

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.deepgram.tellMeMore.controlMessages.title")}
                >
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {[
                      "keepalive",
                      "finalize",
                      "closeStream",
                      "fromFinalize",
                      "metadata",
                      "netTimeout",
                    ].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.deepgram.tellMeMore.controlMessages.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.deepgram.tellMeMore.transcriptTiming.title")}
                >
                  <ul className="list-disc space-y-1 pl-5 text-sm text-text/90">
                    {["interimVsFinal", "speechFinal", "concatRule"].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.deepgram.tellMeMore.transcriptTiming.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <ToggleSwitch
                label={t("settings.advanced.deepgram.interim.title")}
                description={t("settings.advanced.deepgram.interim.description")}
                checked={deepgramInterimResults}
                onChange={(enabled) =>
                  void updateSetting("deepgram_interim_results" as any, enabled as any)
                }
                isUpdating={isUpdating("deepgram_interim_results")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <ToggleSwitch
                label={t("settings.advanced.deepgram.smartFormat.title")}
                description={t("settings.advanced.deepgram.smartFormat.description")}
                checked={deepgramSmartFormat}
                onChange={(enabled) =>
                  void updateSetting("deepgram_smart_format" as any, enabled as any)
                }
                isUpdating={isUpdating("deepgram_smart_format")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <ToggleSwitch
                label={t("settings.advanced.deepgram.endpointing.title")}
                description={t("settings.advanced.deepgram.endpointing.description")}
                checked={deepgramEndpointingEnabled}
                onChange={(enabled) =>
                  void updateSetting("deepgram_endpointing_enabled" as any, enabled as any)
                }
                isUpdating={isUpdating("deepgram_endpointing_enabled")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <div className="px-4 pt-3">
                <TellMeMore
                  title={t("settings.advanced.deepgram.tellMeMore.matrix.title")}
                >
                  <div className="space-y-2 text-sm text-text/90">
                    {[
                      "live",
                      "interim",
                      "endpointing",
                      "endpointingMs",
                      "keepalive",
                      "finalizeTimeout",
                      "instantStop",
                    ].map((id) => (
                      <div
                        key={id}
                        className="rounded border border-mid-gray/25 bg-mid-gray/10 p-2"
                      >
                        <p className="font-medium">
                          {t(`settings.advanced.deepgram.tellMeMore.matrix.items.${id}.title`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.deepgram.tellMeMore.matrix.whenToUseLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.deepgram.tellMeMore.matrix.items.${id}.whenToUse`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.deepgram.tellMeMore.matrix.tradeoffLabel")}
                          </strong>{" "}
                          {t(`settings.advanced.deepgram.tellMeMore.matrix.items.${id}.tradeoff`)}
                        </p>
                        <p>
                          <strong>
                            {t("settings.advanced.deepgram.tellMeMore.matrix.recommendedLabel")}
                          </strong>{" "}
                          {t(
                            `settings.advanced.deepgram.tellMeMore.matrix.items.${id}.recommended`,
                          )}
                        </p>
                      </div>
                    ))}
                  </div>
                  <ul className="list-disc space-y-1 pl-5 mt-3 text-sm text-text/90">
                    {[
                      "live",
                      "interim",
                      "smartFormat",
                      "endpointing",
                      "endpointingMs",
                      "keepalive",
                      "finalizeTimeout",
                      "instantStop",
                    ].map((id) => (
                      <li key={id}>
                        {t(`settings.advanced.deepgram.tellMeMore.parameters.${id}`)}
                      </li>
                    ))}
                  </ul>
                </TellMeMore>
              </div>

              <SettingContainer
                title={t("settings.advanced.deepgram.endpointingMs.title")}
                description={t("settings.advanced.deepgram.endpointingMs.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
                disabled={!deepgramEndpointingEnabled}
              >
                <Input
                  type="number"
                  value={deepgramEndpointingMsInput}
                  onChange={(event) => setDeepgramEndpointingMsInput(event.target.value)}
                  onBlur={handleDeepgramEndpointingMsBlur}
                  min={10}
                  max={5000}
                  className="w-full"
                  disabled={!deepgramEndpointingEnabled}
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.deepgram.keepalive.title")}
                description={t("settings.advanced.deepgram.keepalive.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <Input
                  type="number"
                  value={deepgramKeepaliveSecondsInput}
                  onChange={(event) => setDeepgramKeepaliveSecondsInput(event.target.value)}
                  onBlur={handleDeepgramKeepaliveBlur}
                  min={3}
                  max={5}
                  className="w-full"
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.deepgram.finalizeTimeout.title")}
                description={t("settings.advanced.deepgram.finalizeTimeout.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <Input
                  type="number"
                  value={deepgramLiveFinalizeTimeoutInput}
                  onChange={(event) =>
                    setDeepgramLiveFinalizeTimeoutInput(event.target.value)
                  }
                  onBlur={handleDeepgramLiveFinalizeTimeoutBlur}
                  min={100}
                  max={20000}
                  className="w-full"
                />
              </SettingContainer>

              <ToggleSwitch
                label={t("settings.advanced.deepgram.instantStop.title")}
                description={t("settings.advanced.deepgram.instantStop.description")}
                checked={deepgramLiveInstantStop}
                onChange={(enabled) =>
                  void updateSetting("deepgram_live_instant_stop" as any, enabled as any)
                }
                isUpdating={isUpdating("deepgram_live_instant_stop")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />
              </SttDetails>
            </>
          )}

          {!isCliSignInPreset && (
          <SettingContainer
            title={
              isSonioxProvider
                ? t("settings.advanced.soniox.apiKey.title")
                : isDeepgramProvider
                  ? t("settings.advanced.deepgram.apiKey.title")
                : remoteApiKeyTitle
            }
            description={
              isSonioxProvider
                ? t("settings.advanced.soniox.apiKey.description")
                : isDeepgramProvider
                  ? t("settings.advanced.deepgram.apiKey.description")
                : remoteApiKeyDescription
            }
            descriptionMode={descriptionMode}
            grouped={grouped}
            layout="stacked"
          >
            <div className="flex flex-col gap-3 rounded-lg border border-mid-gray/30 bg-mid-gray/5 p-3">
              {geminiLlm?.route === "vertex" && (
                <>
                  <p className="text-xs text-text/60">
                    {t("settings.advanced.remoteStt.geminiLlm.vertex.keyHint", "Needs a Google Cloud API key with Vertex AI access.")}{" "}
                    <a
                      href="https://console.cloud.google.com/apis/credentials"
                      target="_blank"
                      rel="noreferrer"
                      className="underline underline-offset-2 hover:text-text"
                    >
                      {t("settings.advanced.remoteStt.geminiLlm.vertex.keyLink", "Create it in the Google Cloud console")}
                    </a>
                  </p>
                  <div className="rounded-md border border-amber-400/35 bg-amber-400/10 p-2.5 text-xs text-amber-100">
                    {t("settings.advanced.remoteStt.geminiLlm.vertex.untested", "Not tested with a real Vertex AI key yet. Use at your own risk.")}
                  </div>
                </>
              )}
              {geminiLlm?.route === "vercel" && (
                <p className="text-xs text-text/60">
                  {t("settings.advanced.remoteStt.geminiLlm.vercel.keyHint", "Needs purchased AI Gateway credits: Vercel does not offer this model on the free tier.")}
                </p>
              )}
              {isRemoteOpenAiProvider && !canMutateOpenAiCredentials && (
                <div className="rounded-md border border-amber-400/35 bg-amber-400/10 p-2.5 text-xs text-amber-100">
                  <p>
                    {t("modelSelector.profileRemoteCredentialsGuard", {
                      provider: REMOTE_STT_PRESETS[remotePreset].label,
                      defaultValue:
                        "Read-only in this profile: OpenAI-compatible credentials and connection tests follow the Default profile's active preset. Open the Default profile to edit or test {{provider}} credentials.",
                    })}
                  </p>
                  <button
                    type="button"
                    onClick={handleOpenDefaultProfile}
                    className="mt-1.5 inline-flex font-medium text-amber-200 underline decoration-amber-300/70 underline-offset-2 transition-colors hover:text-white"
                  >
                    {t("modelSelector.openDefaultProfile", "Open Default profile")}
                  </button>
                </div>
              )}

              <ConfirmationModal
                isOpen={!!removing}
                variant="danger"
                title={t("settings.advanced.remoteStt.apiKey.removeTitle")}
                message={removing ? t(removing.preset.startsWith("legacy_")
                  ? "settings.advanced.remoteStt.apiKey.removeOldMessage"
                  : "settings.advanced.remoteStt.apiKey.removeMessage", {
                  name: keyLabelName(removing.label), target: removing.target,
                }) : ""}
                confirmText={removing?.preset.startsWith("legacy_")
                  ? t("settings.advanced.remoteStt.apiKey.delete")
                  : t("settings.advanced.remoteStt.apiKey.clear")}
                cancelText={t("common.cancel")}
                onClose={() => setRemoving(null)}
                onConfirm={() => { if (removing) void changeKey(removing, null); }}
              />
              {canEditCredentials && !isSonioxProvider && !isDeepgramProvider && oldKeys.length > 0 && (
                <SttDetails label={t("settings.advanced.remoteStt.sections.keys")}>
                <div className="space-y-1 rounded-md border border-mid-gray/30 p-3">
                  {oldKeys.map((row) => {
                    const offer = hasApiKey
                      ? null
                      : offers.find((candidate) => candidate.sourceId === row.preset) ?? null;
                    return (
                      <KeyNameLine
                        key={row.preset + row.label.number + row.label.name}
                        prefix={t("settings.advanced.remoteStt.apiKey.oldKey")}
                        label={row.label}
                        busy={apiKeyLoading}
                        onRename={(name) => changeKey(row, name)}
                        actions={
                          <>
                            {offer && (
                              <Button
                                variant="secondary"
                                size="sm"
                                disabled={apiKeyLoading}
                                onClick={() => void handleUseSavedCustomKey(offer)}
                              >
                                {t("settings.advanced.remoteStt.apiKey.useHere")}
                              </Button>
                            )}
                            <Button variant="ghost" size="sm" disabled={apiKeyLoading} onClick={() => setRemoving(row)}>
                              {t("settings.advanced.remoteStt.apiKey.delete")}
                            </Button>
                          </>
                        }
                      />
                    );
                  })}
                </div>
                </SttDetails>
              )}
              {canEditCredentials && hasApiKey && !isEditingKey && activeKey && (
                <div className="space-y-1">
                  <KeyNameLine
                    key={activeKey.preset + activeKey.label.number + activeKey.label.name}
                    prefix={`${activeKey.target} · `}
                    label={activeKey.label}
                    busy={apiKeyLoading}
                    onRename={(name) => changeKey(activeKey, name)}
                  />
                  <p className="text-xs text-text/60">{t("settings.advanced.remoteStt.apiKey.sharedName")}</p>
                </div>
              )}
              {hasApiKey && !isEditingKey ? (
                <StoredApiKeyDisplay
                  disabled={!canEditCredentials}
                  loading={apiKeyLoading}
                  onDelete={() => activeKey && setRemoving(activeKey)}
                  deleteDisabled={!activeKey}
                  onReplace={handleStartReplaceKey}
                />
              ) : (
                <>
                <ConfirmationModal
                  isOpen={
                    isRemoteOpenAiProvider &&
                    canEditCredentials &&
                    !hasApiKey &&
                    reuseOpen && customKeyReuseMessage !== null
                  }
                  onConfirm={handleConfirmCustomKeyReuse}
                  onClose={handleCloseCustomKeyReuseDialog}
                  title={t(
                    "settings.advanced.remoteStt.apiKey.reuseDialogTitle",
                    "Use saved API key?",
                  )}
                  message={customKeyReuseMessage && (
                    <>
                      <select
                        className="mb-3 block w-full rounded-md border border-mid-gray/40 bg-background p-2 text-text"
                        aria-label={t("settings.advanced.remoteStt.apiKey.name")}
                        value={sourceIndex}
                        onChange={(event) => setSourceIndex(Number(event.target.value))}
                      >
                        {offers.map((offer, index) => (
                          <option key={offer.sourceId} value={index}>
                            {offer.keyName} · {offer.sourceLabel ?? t(offer.sourceKind === "legacyCustom"
                              ? "settings.advanced.remoteStt.apiKey.oldCustom"
                              : "settings.advanced.remoteStt.apiKey.oldShared")}
                          </option>
                        ))}
                      </select>
                      {t(customKeyReuseMessage.key, customKeyReuseMessage.values)}
                    </>
                  )}
                  confirmText={t(
                    "settings.advanced.remoteStt.apiKey.reuseUse",
                    "Use it",
                  )}
                  cancelText={t(
                    "settings.advanced.remoteStt.apiKey.reuseEnterAnother",
                    "Enter another",
                  )}
                />
                {offers.length > 0 && !hasApiKey && !reuseOpen && (
                  <Button variant="secondary" size="sm" disabled={apiKeyLoading}
                    onClick={() => setReuseOpen(true)}>
                    {t("settings.advanced.remoteStt.apiKey.choose")}
                  </Button>
                )}
                <label className="block space-y-1 text-sm">
                  {t("settings.advanced.remoteStt.apiKey.name")}
                  <Input
                    value={newKeyName}
                    onChange={(event) => setNewKeyName(event.target.value)}
                    maxLength={64}
                    disabled={apiKeyLoading || !canEditCredentials}
                    autoComplete="off"
                    placeholder={t("settings.advanced.remoteStt.apiKey.automatic")}
                    className="block w-full"
                  />
                </label>
                <ApiKeyEditor
                  inputId={REMOTE_STT_API_KEY_INPUT_ID}
                  disabled={!canEditCredentials}
                  loading={apiKeyLoading}
                  value={apiKeyInput}
                  onChange={(value) => {
                    setApiKeyInput(value);
                    setKeyDraft(value ? remoteSttKeyDraftContext(keyPreset, draftUrl) : null);
                  }}
                  onSave={handleSaveApiKey}
                  onCancel={handleCancelReplaceKey}
                  placeholder={
                    isSonioxProvider
                      ? t("settings.advanced.soniox.apiKey.placeholder")
                      : isDeepgramProvider
                        ? t("settings.advanced.deepgram.apiKey.placeholder")
                        : currentRemoteInterface === "elevenlabs"
                          ? t(
                              "settings.advanced.remoteStt.elevenlabs.apiKeyPlaceholder",
                              "Enter your ElevenLabs API key",
                            )
                          : keyPreset === "google" || keyPreset === "vertex"
                            ? "AIza... / AQ...."
                            : t("settings.advanced.remoteStt.apiKey.placeholder")
                  }
                  showCancel={hasApiKey}
                  hint={
                    hasApiKey
                      ? t("settings.advanced.remoteStt.apiKey.replaceHint")
                      : t("settings.advanced.remoteStt.apiKey.statusMissing")
                  }
                />
                </>
              )}

              {isRemoteOpenAiProvider &&
                currentRemoteInterface === "elevenlabs" &&
                elevenLabsZeroRetention && (
                  <p className="rounded-md border border-amber-400/35 bg-amber-400/10 p-2.5 text-xs text-amber-100">
                    {t("settings.advanced.remoteStt.elevenlabs.zeroRetention.warning")}
                  </p>
                )}

              <div className="flex flex-col gap-2">
                {showOpenAiFields &&
                  currentRemoteInterface !== "reson8" &&
                  currentRemoteInterface !== "elevenlabs" && (
                  <>
                    <div className="flex items-center gap-2">
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={handleTestConnection}
                        disabled={
                          !canTestConnection || connectionStatus === "checking"
                        }
                      >
                        {connectionStatus === "checking"
                          ? t("settings.advanced.remoteStt.connection.testing")
                          : t("settings.advanced.remoteStt.connection.test")}
                      </Button>
                    </div>
                    {connectionMessage && (
                      <span
                        className={`text-xs ${
                          connectionStatus === "success"
                            ? "text-green-400"
                            : "text-red-400"
                        }`}
                      >
                        {connectionMessage}
                      </span>
                    )}
                  </>
                )}
              </div>
            </div>
          </SettingContainer>
          )}

          {showOpenAiFields && (
            <SttDetails label={debugCapture ? t("settings.advanced.remoteStt.sections.recording", { mode: t("settings.advanced.remoteStt.debug.mode.options." + debugMode) }) : t("settings.advanced.remoteStt.sections.debug")}>
              <ToggleSwitch
                checked={debugCapture}
                onChange={(enabled) => updateRemoteSttDebugCapture(enabled)}
                isUpdating={isUpdating("remote_stt_debug_capture")}
                label={t("settings.advanced.remoteStt.debug.capture.title")}
                description={t(
                  "settings.advanced.remoteStt.debug.capture.description",
                )}
                descriptionMode={descriptionMode}
                grouped={grouped}
              />

              <SettingContainer
                title={t("settings.advanced.remoteStt.debug.mode.title")}
                description={t("settings.advanced.remoteStt.debug.mode.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
              >
                <Select
                  value={debugMode}
                  options={[
                    {
                      value: "normal",
                      label: t(
                        "settings.advanced.remoteStt.debug.mode.options.normal",
                      ),
                    },
                    {
                      value: "verbose",
                      label: t(
                        "settings.advanced.remoteStt.debug.mode.options.verbose",
                      ),
                    },
                  ]}
                  onChange={(value) => value && updateRemoteSttDebugMode(value)}
                  isClearable={false}
                  disabled={!debugCapture}
                />
              </SettingContainer>

              <SettingContainer
                title={t("settings.advanced.remoteStt.debug.output.title")}
                description={t("settings.advanced.remoteStt.debug.output.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                layout="stacked"
              >
                <div className="flex flex-col gap-2">
                  <Textarea
                    value={
                      debugLines.length > 0
                        ? debugLines.join("\n")
                        : t("settings.advanced.remoteStt.debug.output.empty")
                    }
                    readOnly
                    className="min-h-[160px] max-h-[300px] overflow-y-auto font-mono text-xs"
                  />
                  <div className="flex justify-end">
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={handleClearDebug}
                      disabled={debugLines.length === 0}
                    >
                      {t("settings.advanced.remoteStt.debug.output.clear")}
                    </Button>
                  </div>
                </div>
              </SettingContainer>
            </SttDetails>
          )}
        </>
      )}
    </div>
  );
};
