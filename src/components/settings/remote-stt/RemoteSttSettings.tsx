import React, { useEffect, useMemo, useRef, useState } from "react";
import { SttDetails } from "./SttDetails";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { RefreshCw } from "lucide-react";
import { sessionToast as toast } from "@/lib/sessionToast";
import {
  commands,
  type KeyLabel,
  type SttModelSelection,
  type TranscriptionProfile,
  type UpdateTranscriptionProfilePayload,
} from "@/bindings";
import { AstraCliSettings } from "../post-processing/CliStatusPanel";
import { CliProcessMode } from "../post-processing/CliProcessMode";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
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
import type { ExtendedTranscriptionProfile } from "../ProfileSettingsForm";
import { profileUpdatePayload } from "../profileSettingsPayload";
import {
  ProfileScopedSttSettingsNotice,
  type ProfileScopedSttFeature,
} from "../models/ProfileScopedSttSettingsNotice";

/** Built-in Astra prompt id; mirrors `ASTRA_DEFAULT_PROMPT_ID` in settings.rs. */
const ASTRA_DEFAULT_PROMPT_ID = "astra_default_prompt";
const REMOTE_STT_API_KEY_INPUT_ID = "remote-stt-api-key-input";

const fallbackPresets = ["openai", "openrouter"] as const;
type FallbackPreset = typeof fallbackPresets[number];

function AstraFallbackKeys({ editable }: { editable: boolean }) {
  const { t } = useTranslation();
  const prefix = "settings.advanced.remoteStt.astra.codexApiFallback";
  const [stored, setStored] = useState<Record<FallbackPreset, boolean>>();
  const [editing, setEditing] = useState<FallbackPreset>();
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let disposed = false;
    void commands.sttModelSelectionsReadiness(fallbackPresets.map(remotePreset =>
      buildOpenAiReadinessSelection({
        remotePreset,
        effectiveRemoteModelId: remotePreset === "openai"
          ? REMOTE_STT_PRESETS.codex.defaultModel
          : REMOTE_STT_PRESETS.openrouter.defaultModel,
      }),
    )).then(([openai, openrouter]) => {
      if (!disposed) setStored({ openai: openai.ready, openrouter: openrouter.ready });
    }).catch(() => { if (!disposed) setFailed(true); });
    return () => { disposed = true; };
  }, []);

  const reset = () => { setEditing(undefined); setDraft(""); };
  const save = async () => {
    if (!editable || !editing || !stored || !draft.trim() || saving) return;
    setSaving(true);
    try {
      const result = await commands.remoteSttSetApiKey(
        draft.trim(), `astra_fallback_${editing}`, "", null,
      );
      if (result.status === "error") throw new Error(result.error);
      setStored({ ...stored, [editing]: true });
      window.dispatchEvent(new Event("astra-fallback-key-change"));
      reset();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setSaving(false);
    }
  };

  const selected = fallbackPresets.find(preset => stored?.[preset]);
  return (
    <div className="mx-4 mb-3 space-y-2 rounded-lg border border-mid-gray/30 p-3 text-sm">
      <p className={selected ? "font-medium" : "text-amber-500"}>
        {failed ? t(prefix + ".failed") : !stored ? "…" : selected
          ? t(prefix + ".selected", { provider: REMOTE_STT_PRESETS[selected].label })
          : t(prefix + ".missing")}
      </p>
      <SttDetails label={t("settings.advanced.remoteStt.sections.keys")}>
      {stored && fallbackPresets.map(preset => (
        <div key={preset} className="space-y-2">
          <div className="flex items-center justify-between gap-2">
            <span>{REMOTE_STT_PRESETS[preset].label} · {t(stored[preset]
              ? "settings.advanced.remoteStt.apiKey.statusStored"
              : "settings.advanced.remoteStt.apiKey.statusMissing")}</span>
            {editable && !editing && (
              <Button size="sm" variant="secondary" onClick={() => setEditing(preset)}>
                {stored[preset] ? t("settings.advanced.remoteStt.apiKey.replace") : t(prefix + ".add")}
              </Button>
            )}
          </div>
          {editable && editing === preset && (
            <ApiKeyEditor value={draft} onChange={setDraft} loading={saving}
              placeholder={t("settings.advanced.remoteStt.astra.route." + preset)}
              onSave={save} onCancel={reset} showCancel hint={t(prefix + ".shared")} />
          )}
        </div>
      ))}
      </SttDetails>
      {!editable && <p className="text-xs text-text/70">{t(prefix + ".readonly")}</p>}
    </div>
  );
}

type AstraFallbackRouteValue =
  | { type: "codex_profile"; profile: string }
  | { type: "open_ai" }
  | { type: "open_router" };

type AstraFallbackStepValue = {
  route: AstraFallbackRouteValue;
  cooldown_hours: number;
};

type AstraFallbackStatusValue = {
  step_id: string;
  kind: "primary_codex" | "codex_profile" | "open_ai" | "open_router";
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

const fallbackRouteKey = (route: AstraFallbackRouteValue) =>
  route.type === "codex_profile"
    ? `codex_profile:${normalizeFallbackProfile(route.profile)}`
    : route.type;

const fallbackRouteLabel = (route: AstraFallbackRouteValue, t: (key: string) => string) => {
  if (route.type === "codex_profile") {
    const segments = route.profile.replace(/[\\/]+$/, "").split(/[\\/]/);
    const profileName = segments[segments.length - 1] || route.profile;
    return `${t("settings.advanced.remoteStt.astra.fallbackRules.codexProfile")} · ${profileName}`;
  }
  return t(`settings.advanced.remoteStt.astra.fallbackRules.${route.type}`);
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

function AstraFallbackRules() {
  const { t } = useTranslation();
  const { settings, refreshSettings, updateSetting } = useSettings();
  const prefix = "settings.advanced.remoteStt.astra.fallbackRules";
  const settingsValue = settings as any;
  const primaryProfileSelection = settingsValue?.post_process_cli?.codex?.profile ?? null;
  const primaryCliPath = settingsValue?.post_process_cli?.codex?.path ?? null;
  const explicitChain = Array.isArray(settingsValue?.astra_fallback_chain)
    ? settingsValue.astra_fallback_chain as AstraFallbackStepValue[]
    : null;
  const apiFallbackEnabled = settingsValue?.astra_codex_api_fallback ?? false;
  const globalCooldownHours = Number(settingsValue?.astra_codex_fallback_cooldown_hours ?? 5);
  const globalChainTimeoutMinutes = Number(settingsValue?.astra_fallback_chain_timeout_minutes ?? 0);
  const [apiKeys, setApiKeys] = useState<Record<FallbackPreset, boolean>>();
  const [apiKeysCheckFailed, setApiKeysCheckFailed] = useState(false);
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

  const refreshApiKeys = async () => {
    try {
      const [openai, openrouter] = await commands.sttModelSelectionsReadiness(
        fallbackPresets.map(remotePreset => buildOpenAiReadinessSelection({
          remotePreset,
          effectiveRemoteModelId: remotePreset === "openai"
            ? REMOTE_STT_PRESETS.codex.defaultModel
            : REMOTE_STT_PRESETS.openrouter.defaultModel,
        })),
      );
      setApiKeys({ openai: openai.ready, openrouter: openrouter.ready });
      setApiKeysCheckFailed(false);
    } catch {
      setApiKeys(undefined);
      setApiKeysCheckFailed(true);
    }
  };

  useEffect(() => {
    void refreshApiKeys();
    const refresh = () => {
      void refreshApiKeys();
      if (!savingRef.current) {
        void fetchLatestStatuses();
      }
    };
    window.addEventListener("astra-fallback-key-change", refresh);
    return () => window.removeEventListener("astra-fallback-key-change", refresh);
  }, []);

  useEffect(() => {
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
      const value = await invoke<AstraFallbackStatusValue[]>("get_astra_fallback_status");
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

  const visibleChain = explicitChain ?? [];
  const usedRoutes = new Set(visibleChain.map(step => fallbackRouteKey(step.route)));
  const availableProfiles = profiles.filter(profile => !usedRoutes.has(fallbackRouteKey({
    type: "codex_profile",
    profile,
  })));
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
      await invoke("change_astra_fallback_chain_setting", { chain });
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
        "astra_codex_fallback_cooldown_hours" as any,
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
        "astra_fallback_chain_timeout_minutes" as any,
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
      const firstApi = visibleChain.findIndex(entry => entry.route.type === "open_ai" || entry.route.type === "open_router");
      const next = [...visibleChain];
      next.splice(firstApi < 0 ? next.length : firstApi, 0, step);
      void saveChain(next);
    } else if (choice === "open_ai" || choice === "open_router") {
      const route: AstraFallbackRouteValue = choice === "open_ai"
        ? { type: "open_ai" }
        : { type: "open_router" };
      if (!usedRoutes.has(fallbackRouteKey(route))) {
        void saveChain([...visibleChain, { route, cooldown_hours: 5 }]);
      }
    }
  };

  const updateStepHours = (index: number, step: AstraFallbackStepValue, value: string) => {
    const key = fallbackRouteKey(step.route);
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
    const isApi = status.kind === "open_ai" || status.kind === "open_router";
    if (isApi && status.reason === "disabled") return t(prefix + ".unavailableApiDisabled");
    if (isApi && status.reason === "not_found") return t(prefix + ".unavailableMissingApiKey");
    if (status.reason === "found_not_signed_in") return t(prefix + ".unavailableNotSignedIn");
    if (status.reason === "profile_unavailable") return t(prefix + ".unavailableProfileMissing");
    return t(prefix + ".unavailable");
  };

  const statusSummary = (status: AstraFallbackStatusValue | undefined) => {
    if (!status) return t(prefix + ".checking");
    const remaining = status.remaining_ms ?? 0;
    if (!status.available) {
      const reasonText = unavailableSummary(status);
      return remaining > 0
        ? `${reasonText} · ${t(prefix + ".remaining", { time: formatFallbackRemaining(remaining) })}`
        : reasonText;
    }
    if (remaining > 0) {
      return t(prefix + ".remaining", { time: formatFallbackRemaining(remaining) });
    }
    return t(prefix + ".available");
  };
  const primaryStatus = statuses.find(status => status.kind === "primary_codex");
  const openAiStatus = statuses.find(
    status => status.step_id === "api-openai" || status.kind === "open_ai",
  );
  const openRouterStatus = statuses.find(
    status => status.step_id === "api-openrouter" || status.kind === "open_router",
  );
  const codexProfileStatuses = statuses.filter(status => status.kind === "codex_profile");
  const resolveStepStatus = (step: AstraFallbackStepValue, index: number) => {
    if (step.route.type === "open_ai") return openAiStatus;
    if (step.route.type === "open_router") return openRouterStatus;
    const codexIndex = visibleChain
      .slice(0, index)
      .filter(candidate => candidate.route.type === "codex_profile").length;
    return codexProfileStatuses[codexIndex];
  };
  const stepStates = visibleChain.map((step, index) => ({
    step,
    label: fallbackRouteLabel(step.route, key => String(t(key))),
    status: resolveStepStatus(step, index),
  }));
  const savedApiRouteLabels = [
    apiKeys?.openai ? String(t(prefix + ".open_ai")) : null,
    apiKeys?.openrouter ? String(t(prefix + ".open_router")) : null,
  ].filter((label): label is string => Boolean(label));

  const renderFallbackStatusBanner = () => {
    const openRulesButton = (
      <button
        type="button"
        className="font-medium underline decoration-current/60 underline-offset-2 hover:decoration-current"
        onClick={() => setRulesOpen(true)}
      >
        {t(prefix + ".title")}
      </button>
    );

    if (visibleChain.length === 0) {
      if (apiFallbackEnabled) {
        if (apiKeys === undefined && !apiKeysCheckFailed) {
          return (
            <p role="status" className="mx-4 mb-1 text-xs text-text/70">
              {t(prefix + ".summary.checking")}
            </p>
          );
        }
        if (savedApiRouteLabels.length > 0) {
          const routes = savedApiRouteLabels.join(", ");
          return (
            <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
              {t(prefix + ".summary.notActiveAddSavedKeyBefore", { routes })}{" "}
              {openRulesButton}{" "}
              {t(prefix + ".summary.notActiveAddSavedKeyAfter", { routes })}
            </p>
          );
        }
        return (
          <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
            {t(prefix + ".summary.notReadyNeedKeyAndRouteBefore")}{" "}
            {openRulesButton}{" "}
            {t(prefix + ".summary.notReadyNeedKeyAndRouteAfter")}
          </p>
        );
      }
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-text/70">
          {t(prefix + ".summary.noneConfiguredBefore")}{" "}
          {openRulesButton}{" "}
          {t(prefix + ".summary.noneConfiguredAfter")}
        </p>
      );
    }

    if (!statusesLoaded || saving || stepStates.some(item => !item.status)) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-text/70">
          {t(prefix + ".summary.checking")}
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
              ? t(prefix + ".summary.primaryPausedDirect", {
                  time: formatFallbackRemaining(primaryRemaining),
                  firstRoute: firstStep.label,
                })
              : t(prefix + ".summary.primaryPausedDirectChain", {
                  time: formatFallbackRemaining(primaryRemaining),
                  firstRoute: firstStep.label,
                  nextRoutes: restSteps.map(item => item.label).join(" → "),
                })}
          </p>
        );
      }
      return (
        <p role="status" className="mx-4 mb-1 text-xs font-medium text-emerald-400">
          {t(prefix + ".summary.ready", {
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
          {t(prefix + ".summary.allPausedBefore", {
            time: formatFallbackRemaining(nextRemaining),
          })}{" "}
          {openRulesButton}{" "}
          {t(prefix + ".summary.allPausedAfter")}
        </p>
      );
    }

    const disabledApiSteps = stepStates.filter(
      item =>
        (item.step.route.type === "open_ai" || item.step.route.type === "open_router")
        && item.status?.reason === "disabled",
    );
    if (disabledApiSteps.length > 0) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
          {t(prefix + ".summary.notActiveToggleOff", {
            routes: disabledApiSteps.map(item => item.label).join(", "),
          })}
        </p>
      );
    }

    const missingKeyApiSteps = stepStates.filter(
      item =>
        (item.step.route.type === "open_ai" || item.step.route.type === "open_router")
        && item.status?.reason === "not_found",
    );
    if (missingKeyApiSteps.length > 0) {
      return (
        <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
          {t(prefix + ".summary.notReadyMissingKey", {
            routes: missingKeyApiSteps.map(item => item.label).join(", "),
          })}
        </p>
      );
    }

    return (
      <p role="status" className="mx-4 mb-1 text-xs text-amber-500">
        {t(prefix + ".summary.notReadyUnavailableBefore")}{" "}
        {openRulesButton}{" "}
        {t(prefix + ".summary.notReadyUnavailableAfter")}
      </p>
    );
  };

  return (
    <>
      {renderFallbackStatusBanner()}
      <SttDetails label={t(prefix + ".title")} open={rulesOpen} onToggle={setRulesOpen}>
      <div className="mx-4 mb-3 space-y-3 rounded-lg border border-mid-gray/30 p-3 text-sm">
        <p className="text-xs text-text/70">{t(prefix + ".description")}</p>
        {apiKeysCheckFailed && (
          <p role="status" className="flex flex-wrap items-center gap-2 text-xs text-amber-500">
            {t(prefix + ".keyCheckFailed")}
            <Button size="sm" variant="ghost" onClick={() => void refreshApiKeys()}>
              {t(prefix + ".retry")}
            </Button>
          </p>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <label className="flex items-center gap-2">
            <span>{t(prefix + ".primaryCooldown")}</span>
            <Input type="number" min={0} max={720} step={1} className="w-24"
              value={primaryHoursDraft} onChange={event => setPrimaryHoursDraft(event.target.value)}
              onBlur={() => void savePrimaryCooldown()} />
          </label>
          <span className="text-xs text-text/70">{statusSummary(primaryStatus)}</span>
          {(primaryStatus?.remaining_ms ?? 0) > 0 && (
            <Button size="sm" variant="ghost" disabled={saving} onClick={() => primaryStatus && void resetCooldown(primaryStatus)}>
              {t(prefix + ".tryNow")}
            </Button>
          )}
        </div>

        <div className="space-y-1">
          <label className="flex flex-wrap items-center gap-2">
            <span>{t(prefix + ".chainTimeoutMinutes")}</span>
            <Input type="number" min={0} max={720} step={1} className="w-24"
              disabled={!settings} value={chainTimeoutDraft}
              onChange={event => setChainTimeoutDraft(event.target.value)}
              onBlur={() => void saveChainTimeout()} />
          </label>
          <p className="text-xs text-text/70">{t(prefix + ".chainTimeoutHelp")}</p>
        </div>

        <ol className="space-y-2">
          <li className="flex flex-wrap items-center gap-2 rounded-md bg-mid-gray/5 px-2 py-2">
            <span className="font-medium">1. {t(prefix + ".primary")}</span>
            <span className="text-xs text-text/70">{statusSummary(primaryStatus)}</span>
          </li>
          {visibleChain.map((step, index) => {
            const routeStatus = resolveStepStatus(step, index);
            const routeKey = fallbackRouteKey(step.route);
            const hours = stepHoursDrafts[routeKey] ?? String(step.cooldown_hours);
            return (
              <li key={routeKey} className="flex flex-wrap items-center gap-2 rounded-md bg-mid-gray/5 px-2 py-2">
                <span className="min-w-36 flex-1 font-medium" title={step.route.type === "codex_profile" ? step.route.profile : undefined}>
                  {index + 2}. {fallbackRouteLabel(step.route, key => String(t(key)))}
                </span>
                <span className="text-xs text-text/70">{statusSummary(routeStatus)}</span>
                {(routeStatus?.remaining_ms ?? 0) > 0 && (
                  <Button size="sm" variant="ghost" disabled={saving}
                    onClick={() => routeStatus && void resetCooldown(routeStatus)}>
                    {t(prefix + ".tryNow")}
                  </Button>
                )}
                <label className="flex items-center gap-1 text-xs">
                  <span>{t(prefix + ".cooldownHours")}</span>
                  <Input type="number" min={0} max={720} step={1} className="w-20"
                    disabled={saving || !chainReady} value={hours}
                    onChange={event => setStepHoursDrafts(current => ({ ...current, [routeKey]: event.target.value }))}
                    onBlur={event => updateStepHours(index, step, event.target.value)} />
                </label>
                <Button size="sm" variant="ghost" disabled={saving || index === 0}
                  aria-label={t(prefix + ".moveUp")}
                  onClick={() => void saveChain(visibleChain.map((entry, currentIndex) =>
                    currentIndex === index - 1 ? visibleChain[index] : currentIndex === index ? visibleChain[index - 1] : entry))}>
                  ↑
                </Button>
                <Button size="sm" variant="ghost" disabled={saving || index === visibleChain.length - 1}
                  aria-label={t(prefix + ".moveDown")}
                  onClick={() => void saveChain(visibleChain.map((entry, currentIndex) =>
                    currentIndex === index ? visibleChain[index + 1] : currentIndex === index + 1 ? visibleChain[index] : entry))}>
                  ↓
                </Button>
                <Button size="sm" variant="ghost" disabled={saving}
                  aria-label={t(prefix + ".remove")}
                  onClick={() => void saveChain(visibleChain.filter((_, currentIndex) => currentIndex !== index))}>
                  ×
                </Button>
              </li>
            );
          })}
        </ol>

        <label className="block max-w-xl">
          <span className="sr-only">{t(prefix + ".add")}</span>
          <select className="w-full rounded border border-mid-gray/40 bg-background p-2 text-sm"
            disabled={saving || !chainReady || chainAtLimit} value="" onChange={event => addRoute(event.target.value)}>
            <option value="">{chainAtLimit ? t(prefix + ".limitReached") : chainReady ? t(prefix + ".add") : t(prefix + ".checking")}</option>
            {availableProfiles.map((profile, index) => {
              const segments = profile.replace(/[\\/]+$/, "").split(/[\\/]/);
              const profileName = segments[segments.length - 1] || profile;
              return <option key={profile} value={`profile:${index}`} title={profile}>
                {t(prefix + ".codexProfile")} · {profileName}
              </option>;
            })}
            {!usedRoutes.has("open_ai") && <option value="open_ai">{t(prefix + ".open_ai")}</option>}
            {!usedRoutes.has("open_router") && <option value="open_router">{t(prefix + ".open_router")}</option>}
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

/**
 * One saved key: its name as plain text with a Rename button. Rename swaps the
 * text for an input (Enter saves, Escape cancels). `actions` are extra buttons.
 */
const KeyNameLine: React.FC<{
  prefix: string;
  label: KeyLabel;
  busy: boolean;
  onRename: (name: string) => Promise<boolean>;
  actions?: React.ReactNode;
}> = ({ prefix, label, busy, onRename, actions }) => {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(label.name);
  const shownName = label.name || `unnamed key ${label.number}`;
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
          {actions}
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => setEditing(true)}>
            {t("settings.advanced.remoteStt.apiKey.rename")}
          </Button>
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
  const astraPrompts = settings?.astra_prompts ?? [];
  const astraSelectedPromptId =
    settings?.astra_selected_prompt_id ?? ASTRA_DEFAULT_PROMPT_ID;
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
  const currentRemoteInterface: RemoteSttInterfaceId =
    remotePreset === "groq"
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
  const isCodexPreset = isRemoteOpenAiProvider && remotePreset === "codex";
  const geminiModelDisplayName =
    currentRemoteInterface === "gemini_live"
      ? "Gemini 3.5 Transcribe Live"
      : "Gemini 3.5 Transcribe";
  const remoteApiKeyTitle =
    remotePreset === "vercel"
      ? "Vercel AI Gateway API Key"
      : remotePreset === "google"
        ? "Google Gemini API Key"
    : currentRemoteInterface === "reson8"
      ? "Reson8 API Key"
    : currentRemoteInterface === "elevenlabs"
      ? t(
          "settings.advanced.remoteStt.elevenlabs.apiKeyTitle",
          "ElevenLabs STT API Key",
        )
    : currentRemoteInterface === "astra_openrouter"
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
    : currentRemoteInterface === "reson8"
      ? "Stored separately for Reson8 in Windows Credential Manager."
    : currentRemoteInterface === "elevenlabs"
      ? t(
          "settings.advanced.remoteStt.elevenlabs.apiKeyDescription",
          "Stored separately for ElevenLabs STT, independently of ElevenLabs TTS keys.",
        )
    : currentRemoteInterface === "astra_openrouter"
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
  const displayName = (label: KeyLabel) => label.name || `unnamed key ${label.number}`;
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
          label: "Google Gemini 3.5 Transcribe · File / post-recording",
        },
        {
          value: "gemini_live",
          label: "Google Gemini 3.5 Transcribe Live · Live (Realtime)",
        },
        {
          value: "reson8",
          label: "Reson8 rumble-2 · Live (final chunks) & file",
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
          label: "Codex sign-in GPT-6.3 Astra · File / post-recording (prototype)",
        },
        {
          value: "astra_openai",
          label: "OpenAI GPT-6.3 Astra · File / post-recording (prototype)",
        },
        {
          value: "astra_openrouter",
          label: "OpenRouter GPT-6.3 Astra · File / post-recording (prototype)",
        },
        {
          value: "openai_transcribe",
          label: "OpenAI gpt-transcribe · File / post-recording",
        },
        {
          value: "openai_live_transcribe",
          label: "OpenAI gpt-live-transcribe · Live",
        },
        {
          value: "openai_realtime_whisper",
          label: "OpenAI gpt-realtime-whisper · Legacy",
        },
        {
          value: "openai_realtime_agent_legacy",
          label: "OpenAI gpt-realtime-2 · Legacy STT Hack",
        },
        {
          value: "openai_realtime_agent",
          label: "OpenAI gpt-realtime-2.1 · STT Hack (latest)",
        },
        {
          value: "openai_realtime_translate",
          label: "OpenAI gpt-realtime-translate",
        },
        {
          value: "custom",
          label: "Custom",
        },
      ],
    [currentRemoteInterface, effectiveRemoteModelId, t],
  );

  const remoteInterfaceHint = useMemo(() => {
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
      { value: "minimal", label: "minimal - fastest, ~1.5s chunks" },
      { value: "low", label: "low - quick, ~3s chunks" },
      { value: "medium", label: "medium - balanced, ~5s chunks" },
      { value: "high", label: "high - more context, ~7s chunks" },
      { value: "xhigh", label: "xhigh - most context, ~10s chunks" },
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
    const nextPreset: RemoteSttPreset =
      interfaceId === "groq"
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
    const nextModel =
      interfaceId === "groq"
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
      toast.success("Realtime 2 STT prompt saved.");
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
      toast.success("Active profile now overrides the Realtime 2 STT prompt.");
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
        toast.success("Profile Realtime 2 STT prompt reset to default.");
      } else {
        const result = await commands.changeTranscriptionPromptSetting(
          effectiveRealtimePromptModelId,
          REALTIME_AGENT_PROMPT_TEMPLATE,
        );
        if (result.status === "error") throw new Error(result.error);
        setRealtimeAgentPromptDraft(REALTIME_AGENT_PROMPT_TEMPLATE);
        toast.success("Global Realtime 2 STT prompt reset to default.");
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

  const selectAstraPrompt = async (promptId: string) => {
    try {
      await updateSetting("astra_selected_prompt_id", promptId, { throwOnError: true });
    } catch (error) {
      toast.error(String(error));
    }
  };

  const handleAstraCodexIdleTimeoutBlur = () => {
    const parsed = Number.parseInt(astraCodexIdleTimeoutInput, 10);
    if (Number.isNaN(parsed)) {
      setAstraCodexIdleTimeoutInput(String(astraCodexIdleTimeoutMinutes));
      return;
    }
    const minutes = Math.min(240, Math.max(1, parsed));
    setAstraCodexIdleTimeoutInput(String(minutes));
    if (minutes !== astraCodexIdleTimeoutMinutes) {
      void updateSetting(
        "astra_codex_idle_timeout_minutes" as any,
        minutes as any,
        { throwOnError: true },
      ).catch((error) => toast.error(String(error)));
    }
  };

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

  const testConnectionBaseUrl = isCodexPreset
    ? REMOTE_STT_PRESETS.codex.baseUrl
    : (canEditCustomEndpoint ? baseUrlInput : effectiveRemoteBaseUrl).trim();

  const handleTestConnection = async () => {
    if (!canEditCredentials) return;
    if (!testConnectionBaseUrl || (!hasApiKey && !isCodexPreset)) return;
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
    if (currentRemoteInterface.startsWith("astra_")) {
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
                  title="Remote STT Interface"
                  description="Choose the exact cloud interface AivoRelay should use for this remote provider."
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

              {currentRemoteInterface.startsWith("astra_") && (
                <SettingContainer
                  title={t("settings.advanced.remoteStt.astra.route.title", "GPT-6.3 Astra route")}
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

              {currentRemoteInterface.startsWith("astra_") && (
                <SettingContainer
                  title="Astra thinking level"
                  description="How long GPT-6.3 Astra may think before it returns the transcript. Shared by the Codex sign-in, OpenAI, and OpenRouter Astra routes. Higher levels usually add latency to every recording and use more of your Codex usage allowance or API credit. Low is the default and the lowest-latency choice; raise it only if transcripts need more careful handling. Applies from the next transcription."
                  descriptionMode={descriptionMode}
                  grouped={grouped}
                  layout="stacked"
                >
                  <Select
                    value={String(
                      (settings as any)?.astra_reasoning_effort ?? "low",
                    )}
                    options={[
                      { value: "low", label: "Low (default, fastest)" },
                      { value: "medium", label: "Medium" },
                      { value: "high", label: "High (slower)" },
                      { value: "xhigh", label: "Extra high (slowest)" },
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

              {currentRemoteInterface === "astra_codex" && (
                <ToggleSwitch
                  label={t(
                    "settings.advanced.remoteStt.astra.codexApiFallback.title",
                    "Fall back to API key",
                  )}
                  description={t(
                    "settings.advanced.remoteStt.astra.codexApiFallback.description",
                    "Enables explicitly selected API routes in Fallback routing rules. A selected API route may process recordings while Codex is paused, which can incur API charges.",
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

              {currentRemoteInterface === "astra_codex" && <AstraFallbackRules />}

              {isCodexPreset && astraCodexApiFallback && (
                <AstraFallbackKeys key={credentialContextKey}
                  editable={canEditCredentials && remoteContext.globalRemotePreset === "codex"} />
              )}

              {currentRemoteInterface.startsWith("astra_") && (
                <div id="settings-astra-prompt" tabIndex={-1}>
                  <PromptEditor
                    collapseInstructions
                    title={t("settings.advanced.remoteStt.astra.prompt.title", "Astra system prompt")}
                    description={t(
                      "settings.advanced.remoteStt.astra.prompt.description",
                      "The instructions GPT-6.3 Astra receives with every recording. The selected prompt is used by the Codex sign-in, OpenAI, and OpenRouter routes. The built-in prompt can be edited but not deleted.",
                    )}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    prompts={astraPrompts}
                    selectedId={astraSelectedPromptId}
                    selectDisabled={isUpdating("astra_selected_prompt_id")}
                    sortKey="astra-prompts"
                    fileName="astra-prompt.txt"
                    instructionsPlaceholder={t(
                      "settings.advanced.remoteStt.astra.prompt.placeholder",
                      "Write the instructions GPT-6.3 Astra should follow when transcribing audio.",
                    )}
                    tip={t(
                      "settings.advanced.remoteStt.astra.prompt.tip",
                      "Tip: The prompt replaces the default Astra instructions as written; the audio is sent separately. Keep the request to return only the transcript, or the model may add commentary to the text.",
                    )}
                    createSeedText={
                      astraPrompts.find((p) => p.id === ASTRA_DEFAULT_PROMPT_ID)?.prompt ?? ""
                    }
                    canDelete={(promptId) => promptId !== ASTRA_DEFAULT_PROMPT_ID}
                    onSelect={selectAstraPrompt}
                    onCreate={async (name, text) => {
                      const result = await commands.addAstraPrompt(name, text);
                      if (result.status === "error") {
                        toast.error(result.error);
                        return false;
                      }
                      await refreshSettings();
                      await selectAstraPrompt(result.data.id);
                      return true;
                    }}
                    onUpdate={async (promptId, name, text) => {
                      const result = await commands.updateAstraPrompt(promptId, name, text);
                      if (result.status === "error") toast.error(result.error);
                      await refreshSettings();
                    }}
                    onDelete={async (promptId) => {
                      const result = await commands.deleteAstraPrompt(promptId);
                      if (result.status === "error") toast.error(result.error);
                      await refreshSettings();
                    }}
                  />
                </div>
              )}

              {!isCodexPreset && (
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
                    description="The transcription model is Google's Gemini on both routes. This setting only chooses whether AivoRelay connects directly to Google or sends the request through Vercel AI Gateway for transport, authentication, and billing."
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                    layout="stacked"
                  >
                    <Select
                      value={remotePreset === "google" ? "google" : "vercel"}
                      options={[
                        {
                          value: "vercel",
                          label: "Vercel AI Gateway · Recommended",
                        },
                        {
                          value: "google",
                          label: "Google Gemini API · Experimental direct route",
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
                        Experimental direct Google connection · use at your own risk
                      </p>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.connection")}>
                      <p className="mt-1">
                        AivoRelay has not yet verified this route against a paid
                        Google account. Google now offers Spend Caps, but
                        AivoRelay cannot create or enforce one for you.
                      </p>
                      <p className="mt-1">
                        You must configure the correct billing account, one
                        Google Cloud project, and the Gemini API service outside
                        AivoRelay. This requires admin-level access such as Billing
                        Account Administrator, Project Owner, or Google's
                        documented Costs Manager + Project Editor combination.
                        Cloud Billing Spend Caps are still Preview, monthly only,
                        and not instantaneous. Requests already in progress finish,
                        and any overage caused by reporting delay is billed normally.
                      </p>
                      <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
                        <a
                          href="https://aistudio.google.com/app/apikey"
                          target="_blank"
                          rel="noreferrer"
                          className="text-red-200 hover:underline"
                        >
                          Google AI Studio API keys
                        </a>
                        <a
                          href="https://docs.cloud.google.com/billing/docs/how-to/budgets-spend-caps"
                          target="_blank"
                          rel="noreferrer"
                          className="text-red-200 hover:underline"
                        >
                          Google Spend Cap setup and limitations
                        </a>
                      </div>
                      </SttDetails>
                    </div>
                  ) : (
                    <div className="mx-4 rounded-lg border border-emerald-400/25 bg-emerald-400/5 p-3 text-xs text-text/80">
                      <p className="font-medium text-emerald-200">
                        Recommended for testing
                      </p>
                      <p className="mt-2 text-amber-100">
                        Privacy: Hobby and Trial Pro teams are opted in to
                        Vercel's optional AI model training program by default.
                        Before sending speech, open Team Settings → Data
                        Preferences and turn off “Improve models with my data” if
                        you do not want your content used or shared for model
                        improvement.
                      </p>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.connection")}>
                      <p className="mt-1">
                        Vercel is the gateway, not the model provider. It forwards
                        these requests and Gemini-specific options to Google's
                        Gemini 3.5 Transcribe model.
                      </p>
                      <p className="mt-1">
                        Create a dedicated Vercel AI Gateway key, enable its Spend
                        Quota, and use prepaid Gateway credits. The request that
                        crosses a quota may still finish; later requests are
                        rejected. Keep automatic top-ups and BYOK fallback off if
                        you want the test bounded by that balance and quota.
                      </p>
                      <div className="mt-2 flex flex-wrap gap-x-3 gap-y-1">
                        <a
                          href="https://vercel.com/ai-gateway"
                          target="_blank"
                          rel="noreferrer"
                          className="text-emerald-200 hover:underline"
                        >
                          Open Vercel AI Gateway
                        </a>
                        <a
                          href="https://vercel.com/changelog/updates-to-terms-of-service-march-2026"
                          target="_blank"
                          rel="noreferrer"
                          className="text-amber-100 hover:underline"
                        >
                          Vercel data-training defaults
                        </a>
                      </div>
                      </SttDetails>
                    </div>
                  )}

                  <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                  <div className="mx-4 rounded-lg border border-amber-300/20 bg-amber-300/5 p-3 text-xs text-text/75">
                    {currentRemoteInterface === "gemini_live" ? (
                      <>
                        Gemini 3.5 Transcribe Live streams microphone audio and
                        returns interim and final text with low latency. A session
                        can run for up to 10 minutes. Known language choices use
                        Google's documented locale codes; unsupported or
                        ambiguous choices fall back to automatic detection. The
                        model does not accept AivoRelay's free-form STT prompt, so
                        that prompt is not uploaded. {remotePreset === "vercel" && (
                          <>
                            After you stop, finalization may keep appending the
                            last words in the background. You can start the next
                            recording immediately; its recording overlay replaces
                            Finalizing while the previous session finishes.
                          </>
                        )}
                      </>
                    ) : (
                      <>
                        Gemini 3.5 Transcribe processes completed recordings and
                        audio files; it is not live transcription. {remotePreset === "google" ? (
                          <>
                            Google Direct requires the complete inline JSON
                            request to remain under 20 MB. After WAV preparation
                            and base64 encoding, the practical audio limit is
                            about 7 minutes 47 seconds. AivoRelay checks the exact
                            serialized request and does not send it when it is too
                            large.
                          </>
                        ) : (
                          <>
                            Text output supports audio up to 60 minutes; SRT/VTT
                            timestamps support up to 30 minutes.
                          </>
                        )}{" "}Known language choices use
                        Google's documented locale codes; unsupported or
                        ambiguous choices fall back to automatic detection. The
                        dedicated API does not accept AivoRelay's free-form STT
                        prompt, so that prompt is not uploaded.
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
                    Reson8 · rumble-2
                  </p>
                  <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                  <p className="mt-1">
                    {t(
                      "modelSelector.remoteApiRows.reson8.description",
                      "Live dictation and Live Monitor stream interim previews and finalized speech chunks over WebSocket. Also supports prerecorded file transcription.",
                    )}
                  </p>
                  <p className="mt-1 text-text/65">
                    Uses Reson8&apos;s native WebSocket realtime and prerecorded
                    HTTP endpoints with <code>Authorization: ApiKey</code>.
                    Optional language selection sends the ISO language hint when
                    configured; free-form STT prompts, translation, and SRT/VTT
                    subtitle timestamps are not supported.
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
                        ⚠️ Legacy model: gpt-realtime-whisper
                      </p>
                      <p className="mt-1">
                        Kept for compatibility only. For new live transcription
                        setups, OpenAI recommends gpt-live-transcribe.
                      </p>
                      <a
                        href="https://developers.openai.com/cookbook/examples/migrating_from_whisper_to_gpt_transcribe"
                        target="_blank"
                        rel="noreferrer"
                        className="mt-2 inline-block text-red-300 hover:underline"
                      >
                        OpenAI migration guide
                      </a>
                    </div>
                  )}

                  {currentRemoteInterface === "openai_live_transcribe" && (
                    <SettingContainer
                      title="Realtime transcription keywords"
                      description="Optional vocabulary hints for gpt-live-transcribe. Enter one product name, acronym, or literal term per line. Invalid lines are removed and reported when you leave the field."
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
                          ⚠️ Invalid lines will be removed when you leave this
                          field: {invalidOpenAiRealtimeKeywords.join(", ")}
                        </p>
                      )}
                    </SettingContainer>
                  )}

                  <SettingContainer
                    title="Realtime transcription delay"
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
                    label="Wait for the complete recording"
                    description={`Record the whole utterance first, then send it to ${effectiveRemoteModelId} for a final transcript instead of showing live deltas.`}
                    descriptionMode={descriptionMode}
                    grouped={grouped}
                  />

                  <div className="mx-4 rounded-lg border border-emerald-400/20 bg-emerald-400/5 p-3 text-xs text-text/80">
                    <p className="font-medium text-text">
                      Uses OpenAI Realtime transcription sessions.
                    </p>
                    <p className="mt-1">
                      Live mode sends audio continuously, then commits the buffer
                      in small chunks so text can appear before recording stops.
                      OpenAI accepts delay as named values, not exact seconds; the
                      seconds shown above are AivoRelay's approximate chunk timing.
                      Use higher delay if words are being split or corrected too
                      aggressively.
                    </p>
                    <p className="mt-1">
                      Flatten mode keeps the same model, but behaves like
                      post-recording STT: record everything first, commit once,
                      then wait for the final transcript.
                    </p>
                    <p className="mt-1">
                      {currentRemoteInterface === "openai_live_transcribe"
                        ? "The active global or profile STT prompt is sent as transcription context."
                        : "This legacy model receives language and delay but does not receive the STT prompt."}
                    </p>
                    <p className="mt-2">
                      <a
                        href="https://developers.openai.com/api/docs/guides/transcription"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        OpenAI transcription model guide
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
                    Uses the file transcription API.
                  </p>
                  <p className="mt-1">
                    AivoRelay records the complete utterance before uploading it.
                    The active global or profile STT prompt and language hint are
                    sent as transcription context. For live partial text, select
                    gpt-live-transcribe.
                  </p>
                  <p className="mt-2">
                    <a
                      href="https://developers.openai.com/api/docs/guides/speech-to-text"
                      target="_blank"
                      rel="noreferrer"
                      className="text-accent hover:underline"
                    >
                      OpenAI file transcription guide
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
                        How to configure: OpenAI key here, language/prompt in
                        profiles.
                      </p>
                      <p className="mt-1">
                        This mode uses the active transcription profile's
                        language, Translate to English setting, and STT prompt.
                        If no profile is active, it uses the global language,
                        global Translate to English toggle, and global/model STT
                        prompt.
                      </p>
                      <p className="mt-1">
                        The prompt is meaningful here: AivoRelay sends it as
                        Realtime instructions, so use it for vocabulary,
                        spelling, punctuation, and "output transcript only"
                        behavior.
                      </p>
                      <div className="mt-3 rounded-lg border border-blue-400/20 bg-black/20 p-3">
                        <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                          <div>
                            <p className="font-medium text-text">
                              Realtime voice-agent STT prompt
                            </p>
                            <p className="mt-0.5 text-[11px] text-text/60">
                              Source: {realtimeAgentPromptSource} | Language:{" "}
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
                                Use Profile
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
                              Starter
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={isSavingRealtimeAgentPrompt}
                              onClick={() => void handleResetRealtimeAgentPrompt()}
                            >
                              Reset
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
                              Save
                            </Button>
                          </div>
                        </div>
                        <SttDetails label={t("settings.advanced.remoteStt.sections.prompt")}>
                        <Textarea
                          value={realtimeAgentPromptDraft}
                          onChange={(event) =>
                            setRealtimeAgentPromptDraft(event.target.value)
                          }
                          placeholder="Add names, vocabulary, formatting rules, or output-language instructions. Variables: ${language}, ${translate_to_english}."
                          className="min-h-[120px] w-full resize-y border-blue-400/20 bg-[#151515] text-sm"
                        />
                        <TextFileActions
                          className="mt-2"
                          value={realtimeAgentPromptDraft}
                          defaultFileName="realtime-agent-prompt.txt"
                          disabled={isSavingRealtimeAgentPrompt}
                          onOpen={setRealtimeAgentPromptDraft}
                        />
                        </SttDetails>
                        {!realtimeAgentPromptDraft.trim() && (
                          <div className="mt-2 rounded-md border border-amber-400/40 bg-amber-400/10 p-2 text-[11px] text-amber-100">
                            Empty prompt means "use the built-in default".
                            AivoRelay will still send the fixed transcript-only
                            guardrails plus the default Realtime voice-agent STT prompt,
                            profile/global language, and Translate to English
                            settings.
                          </div>
                        )}
                        <p className="mt-2 text-[11px] text-text/60">
                          Variables supported here:{" "}
                          <span className="font-mono">${"{language}"}</span>{" "}
                          and{" "}
                          <span className="font-mono">
                            ${"{translate_to_english}"}
                          </span>
                          . For Follow OS Input Language, AivoRelay resolves the
                          real language when recording starts. The base
                          instruction still forces transcript-only output.
                        </p>
                        <details className="mt-3">
                          <summary className="cursor-pointer text-blue-300">
                            Full instruction preview
                          </summary>
                          <Textarea
                            value={realtimeAgentInstructionPreview}
                            readOnly
                            className="mt-2 min-h-[150px] w-full resize-y border-blue-400/20 bg-[#101010] text-xs font-mono text-text/80"
                          />
                        </details>
                      </div>
                      <details className="mt-2">
                        <summary className="cursor-pointer text-blue-300">
                          What this mode actually does
                        </summary>
                        <ul className="mt-2 list-disc space-y-1 pl-5">
                          <li>
                            This is not the normal OpenAI transcription
                            endpoint. It is a voice-agent Realtime model used as
                            STT.
                          </li>
                          <li>
                            AivoRelay opens a Realtime WebSocket for
                            <span className="font-mono">
                              {" "}
                              {effectiveRemoteModelId.trim() || "gpt-realtime-2.1"}
                            </span>,
                            sends 24 kHz PCM audio, asks for text-only output,
                            and collects text deltas as the transcript.
                          </li>
                          <li>
                            Translation to English is prompt-driven through the
                            same Realtime agent path.
                          </li>
                          <li>
                            Base URL must stay as OpenAI. Custom URLs still use
                            the classic OpenAI-compatible path instead.
                          </li>
                        </ul>
                      </details>
                    </>
                  ) : (
                    <>
                      <div className="mb-3 rounded-lg border border-red-500/50 bg-red-500/15 p-3 text-red-100">
                        <p className="font-semibold uppercase tracking-wide">
                          Important output language warning
                        </p>
                        <p className="mt-1">
                          This model can listen to multilingual speech, but the
                          translation endpoint still needs an output language
                          target. For same-language STT, that target must match
                          what you are speaking.
                        </p>
                        <p className="mt-1">
                          If you leave language on Auto, AivoRelay does not use
                          speech auto-detection to pick the output target.
                          Auto follows the current OS keyboard/input language
                          because OpenAI requires a target language for this
                          endpoint.
                        </p>
                      </div>
                      <p className="font-medium text-text">
                        How to configure: OpenAI key here, language in
                        profiles.
                      </p>
                      <div className="mt-3 rounded-lg border border-violet-300/25 bg-black/20 p-3">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div>
                            <p className="font-medium text-text">
                              Output target
                            </p>
                            <p className="mt-0.5 text-[11px] text-text/60">
                              Source: {realtimeLanguageSettingSource}
                            </p>
                          </div>
                          <span className="rounded-md border border-violet-300/25 bg-violet-300/10 px-2 py-1 text-xs font-medium text-violet-100">
                            {realtimeTranslateOutputTarget}
                          </span>
                        </div>
                        <p className="mt-2 text-[11px] text-text/65">
                          Change this in the active transcription profile. If
                          the Default profile is active, change the global
                          language and Translate to English settings. This model
                          card only selects the OpenAI gpt-realtime-translate
                          interface and stores the OpenAI key.
                        </p>
                      </div>
                      <SttDetails label={t("settings.advanced.remoteStt.sections.info")}>
                      <p className="mt-1">
                        This mode uses the active transcription profile's
                        language as the output target and its Translate to
                        English setting. If no profile is active, it uses the
                        global language and global Translate to English toggle.
                      </p>
                      <p className="mt-1">
                        For same-language STT, set Translate to English OFF and
                        choose the spoken language in the profile/global
                        language setting. Auto follows the current OS input
                        language for this model only.
                      </p>
                      </SttDetails>
                      <details className="mt-2">
                        <summary className="cursor-pointer text-blue-300">
                          What this mode actually does
                        </summary>
                        <ul className="mt-2 list-disc space-y-1 pl-5">
                          <li>
                            AivoRelay opens the Realtime translation endpoint
                            with
                            <span className="font-mono">
                              {" "}
                              gpt-realtime-translate
                            </span>.
                          </li>
                          <li>
                            With Translate to English OFF, AivoRelay sets the
                            output target to the language you selected in the
                            profile/global language setting. The incoming speech
                            can still be multilingual; the selected language is
                            the text/audio output target. If that language is
                            Auto, AivoRelay resolves it from the current OS
                            input language and reads transcript events.
                          </li>
                          <li>
                            With Translate to English ON, AivoRelay targets
                            English instead.
                          </li>
                          <li>
                            OpenAI exposes target-language configuration here,
                            not free-form prompt instructions, so profile/global
                            STT prompts do not apply to this mode.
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
                  title="Groq Model"
                  description="Choose the Groq OpenAI-compatible transcription model."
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
                    className="text-xs text-accent hover:underline"
                  >
                    {t("settings.advanced.soniox.languageHints.supportedLanguagesLink")}
                  </a>
                  <span className="text-xs text-mid-gray/40">·</span>
                  <a
                    href="https://soniox.com/docs/stt/concepts/language-hints"
                    target="_blank"
                    rel="noreferrer"
                    className="text-xs text-accent hover:underline"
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
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.liveApi")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/audio-keep-alive"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.keepalive")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/finalize"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.finalize")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/close-stream"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.closeStream")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/endpointing"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.endpointing")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/interim-results"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.interimResults")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/smart-format"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.smartFormat")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/model"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
                      >
                        {t("settings.advanced.deepgram.tellMeMore.docs.modelOptions")}
                      </a>
                    </li>
                    <li>
                      <a
                        href="https://developers.deepgram.com/docs/stt-troubleshooting-websocket-data-and-net-errors"
                        target="_blank"
                        rel="noreferrer"
                        className="text-accent hover:underline"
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

          {isCodexPreset ? (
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
                  <AstraCliSettings />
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
          ) : (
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
                  name: displayName(removing.label), target: removing.target,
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
