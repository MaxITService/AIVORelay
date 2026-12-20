import {
  checkCli,
  cliKind,
  cliSettings,
  reportKey,
  requiresOptIn,
  useCliReports,
  type CliKind,
  type Report,
} from "@/lib/subscriptionCli";
import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { PostProcessProvider } from "@/bindings";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { useNavigationStore } from "@/stores/navigationStore";

import { useSettings } from "../../../hooks/useSettings";

const APPLE_PROVIDER_ID = "apple_intelligence";
const CUSTOM_PROVIDER_ID = "custom";

/** Provider option that reuses the Transcription Post-Processing LLM settings. */
export const SAME_AS_POST_PROCESS_VALUE = "__same_as_post_process__";

type SecureKeyFeature = "post_processing" | "ai_replace" | "voice_command";

type SecureKeyStatus = {
  providerId: string;
  hasKey: boolean;
};

type CliProbeError = {
  key: string;
  kind: "disabled" | "failed";
};

export type InheritedPostProcessReason =
  | "ready"
  | "missing_provider"
  | "missing_base_url"
  | "missing_api_key"
  | "missing_model"
  | "cli_disabled"
  | "cli_unavailable"
  | "cli_checking"
  | "cli_not_found"
  | "cli_not_runnable"
  | "cli_not_signed_in"
  | "cli_version_too_old"
  | "cli_profile_unavailable";

export type InheritedPostProcessStatus = {
  isReady: boolean;
  isChecking: boolean;
  reason: InheritedPostProcessReason;
  providerId: string;
  providerLabel: string;
  model: string;
  displayModel: string;
  isCliProvider: boolean;
  isAppleProvider: boolean;
  targetSection: "postprocessing" | "debug";
  targetAnchorId: string;
  fallbackAnchorId: string;
  statusDetail: string;
  label: string;
  className: string;
};

export type LlmFeatureReadiness = {
  isReady: boolean;
  isChecking: boolean;
  isInherited: boolean;
  reason: InheritedPostProcessReason;
  providerLabel: string;
  modelLabel: string;
  targetSection: "postprocessing" | "debug" | null;
  targetAnchorId: string;
  fallbackAnchorId: string;
};

type OwnLlmAnchors = {
  provider: string;
  baseUrl: string;
  apiKey: string;
  model: string;
  fallback: string;
};

const inFlightCliProbes = new Map<string, Promise<Report>>();
let cachedRequiresOptIn: boolean | null = null;
let requiresOptInPromise: Promise<boolean> | null = null;

const loadRequiresOptIn = (): Promise<boolean> => {
  if (cachedRequiresOptIn !== null) {
    return Promise.resolve(cachedRequiresOptIn);
  }
  if (!requiresOptInPromise) {
    requiresOptInPromise = requiresOptIn()
      .then((value) => {
        cachedRequiresOptIn = Boolean(value);
        return cachedRequiresOptIn;
      })
      .catch(() => {
        cachedRequiresOptIn = false;
        return false;
      });
  }
  return requiresOptInPromise;
};

const runSharedCliProbe = (kind: CliKind, key: string): Promise<Report> => {
  const existing = inFlightCliProbes.get(key);
  if (existing) return existing;

  const promise = checkCli(kind, "post_processing", false)
    .then((result) => {
      useCliReports.setState({ [key]: result });
      return result;
    })
    .finally(() => {
      inFlightCliProbes.delete(key);
    });

  inFlightCliProbes.set(key, promise);
  return promise;
};

const useStoredLlmApiKeyStatus = (
  feature: SecureKeyFeature,
  providerId: string,
  localApiKey: string,
  skip: boolean,
  isApiKeyUpdating: boolean,
): { hasStoredKey: boolean; isChecking: boolean } => {
  const [status, setStatus] = useState<SecureKeyStatus | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [wasUpdating, setWasUpdating] = useState(isApiKeyUpdating);

  // Re-check Windows secure storage once a save/clear finishes.
  useEffect(() => {
    if (wasUpdating && !isApiKeyUpdating) {
      setRefreshTick((tick) => tick + 1);
    }
    setWasUpdating(isApiKeyUpdating);
  }, [isApiKeyUpdating, wasUpdating]);

  useEffect(() => {
    let cancelled = false;

    if (skip || !providerId || Boolean(localApiKey)) {
      setStatus(null);
      return () => {
        cancelled = true;
      };
    }

    if (isApiKeyUpdating) {
      return () => {
        cancelled = true;
      };
    }

    setStatus((current) =>
      current?.providerId === providerId ? current : null,
    );

    void invoke<boolean>("llm_has_stored_api_key", {
      feature,
      providerId,
    })
      .then((hasKey) => {
        if (!cancelled) {
          setStatus({ providerId, hasKey: Boolean(hasKey) });
        }
      })
      .catch((error) => {
        console.error(
          `Failed to check ${feature} API key status for ${providerId}:`,
          error,
        );
        if (!cancelled) {
          setStatus({ providerId, hasKey: false });
        }
      });

    return () => {
      cancelled = true;
    };
  }, [feature, isApiKeyUpdating, localApiKey, providerId, refreshTick, skip]);

  if (skip || !providerId || Boolean(localApiKey)) {
    return { hasStoredKey: false, isChecking: false };
  }

  const loaded = status?.providerId === providerId;
  return {
    hasStoredKey: loaded && status.hasKey,
    isChecking: !loaded || isApiKeyUpdating,
  };
};

export const openInheritedPostProcessTarget = (
  target: Pick<
    InheritedPostProcessStatus,
    "targetSection" | "targetAnchorId" | "fallbackAnchorId"
  >,
): void => {
  navigateToSettingsAnchor({
    activateSection: () =>
      useNavigationStore.getState().setSection(target.targetSection),
    targetId: target.targetAnchorId,
    readyId:
      target.targetSection === "debug"
        ? "settings-beta-cli-post-processing"
        : "settings-section-postprocessing",
    fallbackId: target.fallbackAnchorId,
    block: "center",
  });
};

export const getLlmBlockerMessage = (
  t: TFunction,
  readiness: Pick<
    LlmFeatureReadiness,
    "reason" | "isInherited" | "providerLabel"
  >,
): string => {
  const provider = readiness.providerLabel;

  switch (readiness.reason) {
    case "missing_provider":
      return readiness.isInherited
        ? t("settings.postProcessing.api.inherited.blockers.missingProviderInherited", {
            defaultValue:
              "No LLM provider is selected in LLM Post Processing.",
          })
        : t("settings.postProcessing.api.inherited.blockers.missingProviderOwn", {
            defaultValue: "No LLM provider is selected.",
          });
    case "missing_base_url":
      return readiness.isInherited
        ? t("settings.postProcessing.api.inherited.blockers.missingBaseUrlInherited", {
            provider,
            defaultValue:
              "{{provider}} is missing a Base URL in LLM Post Processing.",
          })
        : t("settings.postProcessing.api.inherited.blockers.missingBaseUrlOwn", {
            provider,
            defaultValue: "{{provider}} is missing a Base URL.",
          });
    case "missing_api_key":
      return readiness.isInherited
        ? t("settings.postProcessing.api.inherited.blockers.missingApiKeyInherited", {
            provider,
            defaultValue:
              "{{provider}} is missing an API key in LLM Post Processing.",
          })
        : t("settings.postProcessing.api.inherited.blockers.missingApiKeyOwn", {
            provider,
            defaultValue: "{{provider}} is missing an API key.",
          });
    case "missing_model":
      return readiness.isInherited
        ? t("settings.postProcessing.api.inherited.blockers.missingModelInherited", {
            provider,
            defaultValue:
              "No model is selected for {{provider}} in LLM Post Processing.",
          })
        : t("settings.postProcessing.api.inherited.blockers.missingModelOwn", {
            provider,
            defaultValue: "No model is selected for {{provider}}.",
          });
    case "cli_disabled":
      return t("settings.postProcessing.api.inherited.blockers.cliDisabled", {
        defaultValue:
          "The inherited CLI provider is disabled in Debug settings.",
      });
    case "cli_unavailable":
      return t("settings.postProcessing.api.inherited.blockers.cliUnavailable", {
        defaultValue:
          "The inherited CLI provider is currently unavailable in LLM Post Processing.",
      });
    case "cli_not_found":
      return t("settings.postProcessing.api.inherited.blockers.cliNotFound", {
        provider,
        defaultValue:
          "{{provider}} CLI was not found. Install it or choose its executable in LLM Post Processing.",
      });
    case "cli_not_runnable":
      return t("settings.postProcessing.api.inherited.blockers.cliNotRunnable", {
        provider,
        defaultValue:
          "{{provider}} CLI could not start. Check its executable in LLM Post Processing.",
      });
    case "cli_not_signed_in":
      return t("settings.postProcessing.api.inherited.blockers.cliNotSignedIn", {
        provider,
        defaultValue:
          "{{provider}} CLI is not signed in. Sign in and recheck it in LLM Post Processing.",
      });
    case "cli_version_too_old":
      return t("settings.postProcessing.api.inherited.blockers.cliVersionTooOld", {
        provider,
        defaultValue:
          "{{provider}} CLI is outdated. Update it and recheck in LLM Post Processing.",
      });
    case "cli_profile_unavailable":
      return t(
        "settings.postProcessing.api.inherited.blockers.cliProfileUnavailable",
        {
          provider,
          defaultValue:
            "{{provider}} CLI profile folder is unavailable. Check it in LLM Post Processing.",
        },
      );
    case "cli_checking":
      return t("settings.postProcessing.api.inherited.blockers.cliChecking", {
        provider,
        defaultValue:
          "Checking {{provider}} CLI status in LLM Post Processing…",
      });
    case "ready":
      return "";
  }
};

export const getLlmBlockerActionLabel = (
  t: TFunction,
  readiness: Pick<
    LlmFeatureReadiness,
    "reason" | "isInherited" | "targetSection"
  >,
): string => {
  if (readiness.targetSection === "debug") {
    return t("settings.postProcessing.api.inherited.actions.openDebug", {
      defaultValue: "Open Debug settings",
    });
  }

  if (readiness.isInherited) {
    switch (readiness.reason) {
      case "missing_api_key":
        return t(
          "settings.postProcessing.api.inherited.actions.addApiKeyInherited",
          { defaultValue: "Add API key in Post Processing" },
        );
      case "missing_model":
        return t(
          "settings.postProcessing.api.inherited.actions.selectModelInherited",
          { defaultValue: "Select model in Post Processing" },
        );
      case "missing_base_url":
        return t(
          "settings.postProcessing.api.inherited.actions.setBaseUrlInherited",
          { defaultValue: "Set Base URL in Post Processing" },
        );
      default:
        return t(
          "settings.postProcessing.api.inherited.actions.openPostProcessing",
          { defaultValue: "Open LLM Post Processing" },
        );
    }
  }

  switch (readiness.reason) {
    case "missing_api_key":
      return t("settings.postProcessing.api.inherited.actions.addApiKeyOwn", {
        defaultValue: "Add API key",
      });
    case "missing_model":
      return t("settings.postProcessing.api.inherited.actions.selectModelOwn", {
        defaultValue: "Select model",
      });
    case "missing_base_url":
      return t("settings.postProcessing.api.inherited.actions.setBaseUrlOwn", {
        defaultValue: "Set Base URL",
      });
    default:
      return t(
        "settings.postProcessing.api.inherited.actions.configureProviderOwn",
        { defaultValue: "Configure LLM provider" },
      );
  }
};

export const useInheritedPostProcessStatus =
  (): InheritedPostProcessStatus => {
    const { settings, isUpdating } = useSettings();
    const { t } = useTranslation();
    const [cliProbeError, setCliProbeError] = useState<CliProbeError | null>(
      null,
    );
    const [cliOptInRequired, setCliOptInRequired] = useState<boolean | null>(
      cachedRequiresOptIn,
    );

    const providerId = settings?.post_process_provider_id?.trim() ?? "";
    const provider = useMemo(
      () =>
        settings?.post_process_providers?.find(
          (candidate) => candidate.id === providerId,
        ),
      [providerId, settings?.post_process_providers],
    );
    const model =
      settings?.post_process_models?.[providerId]?.trim() ?? "";
    const localApiKey =
      settings?.post_process_api_keys?.[providerId]?.trim() ?? "";
    const isAppleProvider = providerId === APPLE_PROVIDER_ID;
    const isCustomProvider = providerId === CUSTOM_PROVIDER_ID;
    const isCliId = providerId.startsWith("cli_");
    const kind = cliKind(providerId);
    const cli = kind ? cliSettings(settings)?.post_process_cli?.[kind] : null;
    const cliKey =
      kind && provider
        ? reportKey(kind, "post_processing", cli?.path ?? null, cli?.profile ?? null)
        : null;
    const report = useCliReports((state) =>
      cliKey ? state[cliKey] : undefined,
    );
    const isPostProcessApiKeyUpdating = isUpdating(
      `post_process_api_key:${providerId}`,
    );

    // Check whether CLI providers require the Debug opt-in for this build.
    useEffect(() => {
      if (!isCliId || cliOptInRequired !== null) {
        return;
      }

      let cancelled = false;
      void loadRequiresOptIn().then((required) => {
        if (!cancelled) {
          setCliOptInRequired(required);
        }
      });

      return () => {
        cancelled = true;
      };
    }, [cliOptInRequired, isCliId]);

    // Trigger a cached CLI probe so inherited status does not stay stuck at "Not checked".
    useEffect(() => {
      if (!kind || !provider || !cliKey) {
        setCliProbeError(null);
        return;
      }

      if (report) {
        setCliProbeError((current) => (current?.key === cliKey ? null : current));
        return;
      }

      let cancelled = false;
      setCliProbeError((current) => (current?.key === cliKey ? current : null));

      void runSharedCliProbe(kind, cliKey).catch((error) => {
        if (cancelled) return;
        if (useCliReports.getState()[cliKey]) return;
        setCliProbeError({
          key: cliKey,
          kind: error === "disabled" ? "disabled" : "failed",
        });
      });

      return () => {
        cancelled = true;
      };
    }, [cliKey, kind, provider, report]);

    const { hasStoredKey, isChecking: isCheckingStoredKey } =
      useStoredLlmApiKeyStatus(
        "post_processing",
        providerId,
        localApiKey,
        !settings || !provider || isCliId || isAppleProvider || isCustomProvider,
        isPostProcessApiKeyUpdating,
      );

    const providerLabel = provider?.label ?? "";
    const displayModel = isAppleProvider
      ? ""
      : kind && model === "default"
        ? t("settings.postProcessing.cli.defaultModel", {
            defaultValue: "CLI default",
          })
        : model;
    const hasApiKey =
      isAppleProvider ||
      isCustomProvider ||
      Boolean(localApiKey) ||
      hasStoredKey;
    const hasBaseUrl = !isCustomProvider || Boolean(provider?.base_url?.trim());
    const hasModel = isAppleProvider || Boolean(model);
    const betaCliEnabled = Boolean(
      cliSettings(settings)?.beta_cli_post_processing_enabled,
    );

    let reason: InheritedPostProcessReason = "ready";
    let isChecking = false;
    let targetSection: "postprocessing" | "debug" = "postprocessing";
    let targetAnchorId = "post_processing-llm-provider";
    let fallbackAnchorId = "settings-postprocess-api";

    if (!settings) {
      reason = "missing_provider";
      isChecking = true;
    } else if (!provider && isCliId) {
      if (cliOptInRequired && !betaCliEnabled) {
        reason = "cli_disabled";
        targetSection = "debug";
        targetAnchorId = "settings-beta-cli-post-processing";
        fallbackAnchorId = "settings-section-debug";
      } else {
        reason = "cli_unavailable";
        targetAnchorId = "post_processing-llm-provider";
      }
    } else if (!provider) {
      reason = "missing_provider";
      targetAnchorId = "post_processing-llm-provider";
    } else if (kind) {
      targetAnchorId = "post_processing-llm-provider";
      if (!report) {
        if (cliProbeError?.key === cliKey && cliProbeError.kind === "disabled") {
          if (cliOptInRequired && !betaCliEnabled) {
            reason = "cli_disabled";
            targetSection = "debug";
            targetAnchorId = "settings-beta-cli-post-processing";
            fallbackAnchorId = "settings-section-debug";
          } else {
            reason = "cli_unavailable";
          }
        } else if (
          cliProbeError?.key === cliKey &&
          cliProbeError.kind === "failed"
        ) {
          reason = "cli_unavailable";
        } else {
          reason = "cli_checking";
          isChecking = true;
        }
      } else if (report.reason === "profile_unavailable") {
        reason = "cli_profile_unavailable";
      } else if (report.status === "not_found") {
        reason = "cli_not_found";
      } else if (report.status === "found_not_runnable") {
        reason = "cli_not_runnable";
      } else if (report.status === "found_not_signed_in") {
        reason = "cli_not_signed_in";
      } else if (report.status === "version_too_old") {
        reason = "cli_version_too_old";
      } else if (!hasModel) {
        reason = "missing_model";
      } else {
        reason = "ready";
      }
    } else if (isAppleProvider) {
      reason = "ready";
    } else if (isCustomProvider) {
      if (!hasBaseUrl) {
        reason = "missing_base_url";
        targetAnchorId = "post_processing-llm-base-url";
      } else if (!hasModel) {
        reason = "missing_model";
        targetAnchorId = "post_processing-llm-model";
      } else {
        reason = "ready";
      }
    } else if (isCheckingStoredKey) {
      isChecking = true;
      reason = "missing_api_key";
      targetAnchorId = "post_processing-llm-api-key";
    } else if (!hasApiKey) {
      reason = "missing_api_key";
      targetAnchorId = "post_processing-llm-api-key";
    } else if (!hasModel) {
      reason = "missing_model";
      targetAnchorId = "post_processing-llm-model";
    } else {
      reason = "ready";
    }

    const isReady = reason === "ready" && !isChecking;
    const details = provider
      ? [providerLabel, displayModel].filter(Boolean).join(" · ")
      : "";
    const optionLabel = t(
      "settings.postProcessing.api.inherited.option",
      "Same as Post-Processing",
    );

    const shortReasonLabel = (() => {
      if (isChecking) {
        return kind
          ? t("settings.postProcessing.api.inherited.reasons.cliChecking", {
              defaultValue: "Checking CLI…",
            })
          : t("settings.postProcessing.api.inherited.checking", {
              defaultValue: "Checking…",
            });
      }

      switch (reason) {
        case "ready":
          return "";
        case "missing_provider":
          return t(
            "settings.postProcessing.api.inherited.reasons.missingProvider",
            { defaultValue: "No provider selected" },
          );
        case "missing_base_url":
          return t(
            "settings.postProcessing.api.inherited.reasons.missingBaseUrl",
            { defaultValue: "Missing Base URL" },
          );
        case "missing_api_key":
          return t(
            "settings.postProcessing.api.inherited.reasons.missingApiKey",
            { defaultValue: "Missing API key" },
          );
        case "missing_model":
          return t(
            "settings.postProcessing.api.inherited.reasons.missingModel",
            { defaultValue: "No model selected" },
          );
        case "cli_disabled":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliDisabled",
            { defaultValue: "CLI disabled in Debug settings" },
          );
        case "cli_unavailable":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliUnavailable",
            { defaultValue: "CLI provider unavailable" },
          );
        case "cli_checking":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliChecking",
            { defaultValue: "Checking CLI…" },
          );
        case "cli_not_found":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliNotFound",
            { defaultValue: "CLI not found" },
          );
        case "cli_not_runnable":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliNotRunnable",
            { defaultValue: "CLI cannot start" },
          );
        case "cli_not_signed_in":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliNotSignedIn",
            { defaultValue: "Sign in required" },
          );
        case "cli_version_too_old":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliVersionTooOld",
            { defaultValue: "CLI update required" },
          );
        case "cli_profile_unavailable":
          return t(
            "settings.postProcessing.api.inherited.reasons.cliProfileUnavailable",
            { defaultValue: "Profile folder unavailable" },
          );
      }
    })();

    const statusDetail = isReady
      ? kind
        ? [
            details,
            t("settings.postProcessing.cli.experimental"),
            t("settings.postProcessing.cli.status.ready"),
          ]
            .filter(Boolean)
            .join(" · ")
        : details
      : [providerLabel, shortReasonLabel].filter(Boolean).join(" · ");

    return {
      isReady,
      isChecking,
      reason,
      providerId,
      providerLabel,
      model,
      displayModel,
      isCliProvider: isCliId,
      isAppleProvider,
      targetSection,
      targetAnchorId,
      fallbackAnchorId,
      statusDetail,
      label: `${optionLabel} (${statusDetail})`,
      className: isChecking
        ? "text-text/70"
        : isReady
          ? "text-emerald-300"
          : "text-amber-300",
    };
  };

export const useLlmFeatureReadiness = ({
  feature,
  enabled = true,
  useSameAsPostProcess,
  inheritedStatus,
  selectedProvider,
  apiKey,
  baseUrl,
  model,
  isApiKeyUpdating,
  ownAnchors,
}: {
  feature: "ai_replace" | "voice_command";
  enabled?: boolean;
  useSameAsPostProcess: boolean;
  inheritedStatus: InheritedPostProcessStatus;
  selectedProvider: PostProcessProvider | undefined;
  apiKey: string;
  baseUrl: string;
  model: string;
  isApiKeyUpdating: boolean;
  ownAnchors: OwnLlmAnchors;
}): LlmFeatureReadiness => {
  const providerId = selectedProvider?.id ?? "";
  const isAppleProvider = providerId === APPLE_PROVIDER_ID;
  const isCustomProvider = providerId === CUSTOM_PROVIDER_ID;
  const trimmedApiKey = apiKey.trim();
  const trimmedBaseUrl = baseUrl.trim();
  const trimmedModel = model.trim();

  const { hasStoredKey, isChecking: isCheckingStoredKey } =
    useStoredLlmApiKeyStatus(
      feature,
      providerId,
      trimmedApiKey,
      !enabled ||
        useSameAsPostProcess ||
        !selectedProvider ||
        isAppleProvider ||
        isCustomProvider,
      isApiKeyUpdating,
    );

  if (useSameAsPostProcess) {
    return {
      isReady: inheritedStatus.isReady,
      isChecking: inheritedStatus.isChecking,
      isInherited: true,
      reason: inheritedStatus.reason,
      providerLabel: inheritedStatus.providerLabel,
      modelLabel: inheritedStatus.displayModel,
      targetSection: inheritedStatus.targetSection,
      targetAnchorId: inheritedStatus.targetAnchorId,
      fallbackAnchorId: inheritedStatus.fallbackAnchorId,
    };
  }

  const providerLabel = selectedProvider?.label ?? "";

  if (!selectedProvider) {
    return {
      isReady: false,
      isChecking: false,
      isInherited: false,
      reason: "missing_provider",
      providerLabel: "",
      modelLabel: "",
      targetSection: null,
      targetAnchorId: ownAnchors.provider,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  if (isAppleProvider) {
    return {
      isReady: true,
      isChecking: false,
      isInherited: false,
      reason: "ready",
      providerLabel,
      modelLabel: "",
      targetSection: null,
      targetAnchorId: ownAnchors.provider,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  if (isCustomProvider) {
    if (!trimmedBaseUrl) {
      return {
        isReady: false,
        isChecking: false,
        isInherited: false,
        reason: "missing_base_url",
        providerLabel,
        modelLabel: trimmedModel,
        targetSection: null,
        targetAnchorId: ownAnchors.baseUrl,
        fallbackAnchorId: ownAnchors.fallback,
      };
    }
    if (!trimmedModel) {
      return {
        isReady: false,
        isChecking: false,
        isInherited: false,
        reason: "missing_model",
        providerLabel,
        modelLabel: "",
        targetSection: null,
        targetAnchorId: ownAnchors.model,
        fallbackAnchorId: ownAnchors.fallback,
      };
    }
    return {
      isReady: true,
      isChecking: false,
      isInherited: false,
      reason: "ready",
      providerLabel,
      modelLabel: trimmedModel,
      targetSection: null,
      targetAnchorId: ownAnchors.provider,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  const hasApiKey = Boolean(trimmedApiKey) || hasStoredKey;
  if (isCheckingStoredKey) {
    return {
      isReady: false,
      isChecking: true,
      isInherited: false,
      reason: "missing_api_key",
      providerLabel,
      modelLabel: trimmedModel,
      targetSection: null,
      targetAnchorId: ownAnchors.apiKey,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  if (!hasApiKey) {
    return {
      isReady: false,
      isChecking: false,
      isInherited: false,
      reason: "missing_api_key",
      providerLabel,
      modelLabel: trimmedModel,
      targetSection: null,
      targetAnchorId: ownAnchors.apiKey,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  if (!trimmedModel) {
    return {
      isReady: false,
      isChecking: false,
      isInherited: false,
      reason: "missing_model",
      providerLabel,
      modelLabel: "",
      targetSection: null,
      targetAnchorId: ownAnchors.model,
      fallbackAnchorId: ownAnchors.fallback,
    };
  }

  return {
    isReady: true,
    isChecking: false,
    isInherited: false,
    reason: "ready",
    providerLabel,
    modelLabel: trimmedModel,
    targetSection: null,
    targetAnchorId: ownAnchors.provider,
    fallbackAnchorId: ownAnchors.fallback,
  };
};
