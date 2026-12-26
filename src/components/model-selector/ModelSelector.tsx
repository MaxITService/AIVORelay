import React, { useState, useRef, useEffect, useCallback, useMemo } from "react";
import { AlertTriangle } from "lucide-react";
import { useTranslation } from "react-i18next";
import i18n from "@/i18n";
import { listen } from "@tauri-apps/api/event";
import { commands, type ModelInfo, type RemoteSttSettings, type SttModelSelection } from "@/bindings";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { resolveRemoteApiSelection, type RemoteApiRow } from "@/lib/remoteApiModels";
import {
  buildOpenAiReadinessSelection,
  customSttUrlError,
  resolveActiveTranscriptionProfile,
  resolveRemoteSttProfileContext,
} from "@/lib/remoteSttProfileContext";
import { sessionToast as toast } from "@/lib/sessionToast";
import { openDefaultProfile } from "@/lib/transcriptionProfileNavigation";
import { sttSelectionKey } from "@/lib/sttModelSelection";
import type { ModelStateEvent } from "@/lib/types/events";
import { useNavigationStore } from "@/stores/navigationStore";
import { getTranslatedModelName } from "../../lib/utils/modelTranslation";
import { getRemoteApiDisplayLabel } from "../../lib/utils/remoteSttDisplay";
import ModelStatusButton from "./ModelStatusButton";
import ModelDropdown from "./ModelDropdown";
import DownloadProgressDisplay from "./DownloadProgressDisplay";
import { sampleDownload, type DownloadStats } from "./downloadStats";
import { isMoonshineStreamingModel } from "./nativeStreamingModel";
import { LANGUAGE_DETECTOR_ID } from "../settings/languageDetectorDownload";
import { useLanguageDetectorDownload } from "@/hooks/useLanguageDetectorDownload";
import { useSettings } from "../../hooks/useSettings";
import { useModelDeletions } from "../../hooks/useModelDeletions";
import { cancelModelDeletionBeforeSelection, requestModelDeletion } from "@/lib/modelDeletion";
import { usePresence } from "../../hooks/usePresence";
import {
  beginModelDownloadActivationIntent,
  cancelModelDownloadActivationIntent,
  consumeModelDownloadAutoActivation,
  invalidateModelDownloadActivationIntent,
  prepareModelDownloadAutoActivation,
} from "@/lib/modelDownloadActivation";

interface DownloadProgress {
  model_id: string;
  downloaded: number;
  total: number;
  percentage: number;
}

interface ModelDownloadFailedEvent {
  model_id: string;
  error: string;
}

type ModelStatus =
  | "ready"
  | "loading"
  | "error"
  | "unloaded"
  | "none";

type RemoteReadinessState =
  | { status: "idle" }
  | { status: "checking"; selectionKey: string }
  | { status: "ready"; selectionKey: string }
  | { status: "not_ready"; selectionKey: string; reason: string | null }
  | { status: "error"; selectionKey: string };


interface ModelSelectorProps {
  onError?: (error: string) => void;
  onInteraction?: () => void;
}

const ModelSelector: React.FC<ModelSelectorProps> = ({
  onError,
  onInteraction,
}) => {
  const { t } = useTranslation();
  const detectorDownload = useLanguageDetectorDownload();
  const { settings, getSetting, setTranscriptionProvider, refreshSettings } = useSettings();
  const modelDeletions = useModelDeletions();
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [currentModelId, setCurrentModelId] = useState<string>("");
  const [modelStatus, setModelStatus] = useState<ModelStatus>("unloaded");
  const [modelError, setModelError] = useState<string | null>(null);
  const [modelDownloadProgress, setModelDownloadProgress] = useState<
    Map<string, DownloadProgress>
  >(new Map());
  const [showModelDropdown, setShowModelDropdown] = useState(false);
  const modelDropdownPresence = usePresence(showModelDropdown);
  const [downloadStats, setDownloadStats] = useState<
    Map<string, DownloadStats>
  >(new Map());
  const [extractingModels, setExtractingModels] = useState<Set<string>>(
    new Set(),
  );
  const [remoteReadiness, setRemoteReadiness] = useState<RemoteReadinessState>({
    status: "idle",
  });
  const readinessRequestSeqRef = useRef(0);
  const currentSection = useNavigationStore((state) => state.currentSection);

  const activeProfileId = settings?.active_profile_id ?? "default";
  const activeProfile = useMemo(
    () => resolveActiveTranscriptionProfile(settings),
    [settings],
  );
  const remoteProfileContext = useMemo(
    () => resolveRemoteSttProfileContext(settings, activeProfile),
    [settings, activeProfile],
  );
  const profileModelSelection = activeProfile?.stt_model_selection_override;
  const profileModelSelectionKey = profileModelSelection
    ? sttSelectionKey(profileModelSelection)
    : null;
  const transcriptionProvider = String(
    profileModelSelection?.provider ?? getSetting("transcription_provider") ?? "local",
  );
  const globalRemoteStt = getSetting("remote_stt") as RemoteSttSettings | undefined;
  const remoteStt = profileModelSelection?.provider === "remote_openai_compatible"
    ? {
        ...globalRemoteStt,
        provider_preset: profileModelSelection.provider_preset || globalRemoteStt?.provider_preset,
        model_id: profileModelSelection.model_id || globalRemoteStt?.model_id,
      } as RemoteSttSettings
    : globalRemoteStt;
  const effectiveModelId = profileModelSelection?.provider === "local"
    ? profileModelSelection.model_id || getSetting("selected_model") || currentModelId
    : getSetting("selected_model") || currentModelId;
  const displayModelStatus = effectiveModelId !== currentModelId &&
    (modelStatus === "ready" || modelStatus === "loading")
    ? "unloaded"
    : modelStatus;
  const remoteApiDisplayLabel = getRemoteApiDisplayLabel(remoteStt);
  const isRemoteProvider =
    transcriptionProvider === "remote_openai_compatible" ||
    transcriptionProvider === "remote_soniox" ||
    transcriptionProvider === "remote_deepgram";

  const activeRemoteSelection = useMemo<SttModelSelection | null>(() => {
    if (!isRemoteProvider) return null;
    if (transcriptionProvider === "remote_soniox") {
      return {
        provider: "remote_soniox",
        model_id: remoteProfileContext.effectiveSonioxModel,
        provider_preset: "",
      };
    }
    if (transcriptionProvider === "remote_deepgram") {
      return {
        provider: "remote_deepgram",
        model_id: remoteProfileContext.effectiveDeepgramModel,
        provider_preset: "",
      };
    }
    return buildOpenAiReadinessSelection({
      remotePreset: remoteProfileContext.remotePreset,
      effectiveRemoteModelId: remoteProfileContext.effectiveRemoteModelId,
    });
  }, [
    isRemoteProvider,
    transcriptionProvider,
    remoteProfileContext.effectiveSonioxModel,
    remoteProfileContext.effectiveDeepgramModel,
    remoteProfileContext.remotePreset,
    remoteProfileContext.effectiveRemoteModelId,
  ]);
  const activeRemoteSelectionKey = activeRemoteSelection
    ? sttSelectionKey(activeRemoteSelection)
    : null;

  const dropdownRef = useRef<HTMLDivElement>(null);

  const refreshRemoteReadiness = useCallback(async () => {
    const requestSeq = ++readinessRequestSeqRef.current;
    if (!activeRemoteSelection || !activeRemoteSelectionKey) {
      setRemoteReadiness({ status: "idle" });
      return;
    }

    // Avoid falsely flashing amber while checking a newly selected remote provider.
    setRemoteReadiness((previous) =>
      "selectionKey" in previous && previous.selectionKey === activeRemoteSelectionKey
        ? previous
        : { status: "checking", selectionKey: activeRemoteSelectionKey },
    );

    try {
      const results = await commands.sttModelSelectionsReadiness([
        activeRemoteSelection,
      ]);
      if (readinessRequestSeqRef.current !== requestSeq) return;
      const entry = results[0];
      if (!entry) {
        setRemoteReadiness({
          status: "error",
          selectionKey: activeRemoteSelectionKey,
        });
        return;
      }
      if (entry.ready) {
        setRemoteReadiness({
          status: "ready",
          selectionKey: activeRemoteSelectionKey,
        });
      } else {
        setRemoteReadiness({
          status: "not_ready",
          selectionKey: activeRemoteSelectionKey,
          reason: entry.reason ?? null,
        });
      }
    } catch (error) {
      if (readinessRequestSeqRef.current !== requestSeq) return;
      console.warn("Failed to check active remote STT readiness:", error);
      setRemoteReadiness({
        status: "error",
        selectionKey: activeRemoteSelectionKey,
      });
    }
  }, [activeRemoteSelection, activeRemoteSelectionKey]);

  useEffect(() => {
    void refreshRemoteReadiness();
    return () => {
      readinessRequestSeqRef.current += 1;
    };
  }, [
    refreshRemoteReadiness,
    activeProfileId,
    globalRemoteStt?.provider_preset,
    globalRemoteStt?.base_url,
    globalRemoteStt?.allow_insecure_http,
    globalRemoteStt?.model_id,
    settings?.post_process_cli?.codex?.path,
    settings?.post_process_cli?.codex?.profile,
    currentSection,
  ]);

  useEffect(() => {
    if (!isRemoteProvider) return;
    const handleRefresh = () => {
      void refreshRemoteReadiness();
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        void refreshRemoteReadiness();
      }
    };
    window.addEventListener("astra-fallback-key-change", handleRefresh);
    window.addEventListener("focus", handleRefresh);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      window.removeEventListener("astra-fallback-key-change", handleRefresh);
      window.removeEventListener("focus", handleRefresh);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [isRemoteProvider, refreshRemoteReadiness]);

  useEffect(() => {
    if (downloadStats.size === 0) return;
    const timer = window.setInterval(() => {
      const now = Date.now();
      setDownloadStats((previous) => new Map(
        Array.from(previous, ([id, stats]) => [id, sampleDownload(stats, stats.latestDownloaded, now)]),
      ));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [downloadStats.size]);

  useEffect(() => {
    if (modelDeletions.change?.status !== "failed") return;
    void loadModels();
    void loadCurrentModel();
    setModelError(modelDeletions.change.error);
  }, [modelDeletions.revision]);

  useEffect(() => {
    setModelError(null);
    loadCurrentModel();
  }, [activeProfileId, profileModelSelectionKey]);

  useEffect(() => {
    loadModels();
    loadCurrentModel();

    // Listen for model state changes
    const modelStateUnlisten = listen<ModelStateEvent>(
      "model-state-changed",
      (event) => {
        const { event_type, model_id, model_name, error } = event.payload;

        switch (event_type) {
          case "loading_started":
            setModelStatus("loading");
            setModelError(null);
            break;
          case "selection_changed":
            setModelStatus("unloaded");
            setModelError(null);
            if (model_id) setCurrentModelId(model_id);
            break;
          case "loading_completed":
            setModelStatus("ready");
            setModelError(null);
            if (model_id) setCurrentModelId(model_id);
            break;
          case "loading_failed":
            setModelStatus("error");
            setModelError(error || i18n.t("modelSelector.errors.loadModel"));
            break;
          case "unloaded":
            setModelStatus("unloaded");
            setModelError(null);
            break;
        }
      },
    );

    // Listen for model download progress
    const downloadProgressUnlisten = listen<DownloadProgress>(
      "model-download-progress",
      (event) => {
        const progress = event.payload;
        const now = Date.now();
        setDownloadStats((prev) => {
          const newStats = new Map(prev);
          newStats.set(progress.model_id, sampleDownload(prev.get(progress.model_id), progress.downloaded, now));
          return newStats;
        });
        if (progress.model_id === LANGUAGE_DETECTOR_ID) return;
        setModelDownloadProgress((prev) => {
          const newMap = new Map(prev);
          newMap.set(progress.model_id, progress);
          return newMap;
        });
      },
    );

    // Listen for model download completion
    const downloadCompleteUnlisten = listen<string>(
      "model-download-complete",
      (event) => {
        const modelId = event.payload;
        setDownloadStats((prev) => {
          const newStats = new Map(prev);
          newStats.delete(modelId);
          return newStats;
        });
        if (modelId === LANGUAGE_DETECTOR_ID) return;
        setModelDownloadProgress((prev) => {
          const newMap = new Map(prev);
          newMap.delete(modelId);
          return newMap;
        });
        loadModels(); // Refresh models list

        // Only the latest requested download may auto-select, and only while
        // the user's model/provider selection remains unchanged.
        setTimeout(async () => {
          const settingsResult = await commands.getAppSettings();
          if (settingsResult.status === "error") {
            cancelModelDownloadActivationIntent(modelId);
            return;
          }
          const isRecording = await commands.isRecording();
          if (isRecording) {
            cancelModelDownloadActivationIntent(modelId);
            return; // Skip auto-switch if recording in progress
          }
          const activationGeneration = await prepareModelDownloadAutoActivation(
            modelId,
            settingsResult.data.active_profile_id ?? "default",
          );
          if (activationGeneration === null) {
            return;
          }
          if (
            !consumeModelDownloadAutoActivation(modelId, activationGeneration)
          ) {
            return;
          }
          setModelError(null);
          setShowModelDropdown(false);
          const result = (settingsResult.data.active_profile_id ?? "default") === "default"
            ? await commands.setActiveModel(modelId)
            : await commands.changeActiveProfileSttModelSelectionOverride({
                provider: "local",
                model_id: modelId,
                provider_preset: "",
              });
          if (result.status === "error") {
            setModelError(result.error);
            setModelStatus("error");
            onError?.(result.error);
          } else {
            await refreshSettings();
          }
        }, 500);
      },
    );

    // Listen for model download cancellation
    const downloadCancelledUnlisten = listen<string>(
      "model-download-cancelled",
      (event) => {
        const modelId = event.payload;
        cancelModelDownloadActivationIntent(modelId);
        setModelDownloadProgress((prev) => {
          const newMap = new Map(prev);
          newMap.delete(modelId);
          return newMap;
        });
        setDownloadStats((prev) => {
          const newStats = new Map(prev);
          newStats.delete(modelId);
          return newStats;
        });
        // The detector downloads beside a model; its end says nothing about the model.
        if (modelId === LANGUAGE_DETECTOR_ID) return;
        // A cancelled extraction emits only model-download-cancelled.
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        loadModels(); // Refresh models list to show "Download" button again
      },
    );

    // Listen for extraction events
    const extractionStartedUnlisten = listen<string>(
      "model-extraction-started",
      (event) => {
        const modelId = event.payload;
        setExtractingModels((prev) => new Set(prev).add(modelId));
      },
    );

    const extractionCompletedUnlisten = listen<string>(
      "model-extraction-completed",
      (event) => {
        const modelId = event.payload;
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(modelId);
          return next;
        });
        loadModels(); // Completion event performs the single auto-activation.
      },
    );

    const extractionFailedUnlisten = listen<{
      model_id: string;
      error: string;
    }>("model-extraction-failed", (event) => {
      const modelId = event.payload.model_id;
      setExtractingModels((prev) => {
        const next = new Set(prev);
        next.delete(modelId);
        return next;
      });
      setModelError(i18n.t("modelSelector.errors.extractModel", { error: event.payload.error }));
      setModelStatus("error");
    });

    const downloadFailedUnlisten = listen<ModelDownloadFailedEvent>(
      "model-download-failed",
      (event) => {
        const { model_id, error } = event.payload;
        cancelModelDownloadActivationIntent(model_id);
        setModelDownloadProgress((prev) => {
          const newMap = new Map(prev);
          newMap.delete(model_id);
          return newMap;
        });
        setDownloadStats((prev) => {
          const newStats = new Map(prev);
          newStats.delete(model_id);
          return newStats;
        });
        setExtractingModels((prev) => {
          const next = new Set(prev);
          next.delete(model_id);
          return next;
        });
        if (model_id === LANGUAGE_DETECTOR_ID) return;
        setModelError(error);
        setModelStatus("error");
        loadModels();
      },
    );

    // Listen for model deletion (e.g. from Models settings page)
    const modelDeletedUnlisten = listen<string>("model-deleted", () => {
      loadModels();
      loadCurrentModel();
    });

    // Click outside to close dropdown
    const handleClickOutside = (event: MouseEvent) => {
      if (
        dropdownRef.current &&
        !dropdownRef.current.contains(event.target as Node)
      ) {
        setShowModelDropdown(false);
      }
    };

    document.addEventListener("mousedown", handleClickOutside);

    return () => {
      document.removeEventListener("mousedown", handleClickOutside);
      modelStateUnlisten.then((fn) => fn());
      downloadProgressUnlisten.then((fn) => fn());
      downloadCompleteUnlisten.then((fn) => fn());
      downloadCancelledUnlisten.then((fn) => fn());
      extractionStartedUnlisten.then((fn) => fn());
      extractionCompletedUnlisten.then((fn) => fn());
      extractionFailedUnlisten.then((fn) => fn());
      downloadFailedUnlisten.then((fn) => fn());
      modelDeletedUnlisten.then((fn) => fn());
    };
  }, []);

  // Escape closes the dropdown and returns focus to the status button.
  useEffect(() => {
    if (!showModelDropdown) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      const container = dropdownRef.current;
      const focusWasInside =
        !!container && container.contains(document.activeElement);
      setShowModelDropdown(false);
      if (focusWasInside) container.querySelector("button")?.focus();
    };
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [showModelDropdown]);

  const loadModels = async () => {
    try {
      const result = await commands.getAvailableModels();
      if (result.status === "ok") {
        setModels(result.data);
      }
    } catch (err) {
      console.error("Failed to load models:", err);
    }
  };

  const loadCurrentModel = async () => {
    try {
      const result = await commands.getCurrentModel();
      if (result.status === "ok") {
        const current = result.data;
        setCurrentModelId(current);

        if (current) {
          // Check if model is actually loaded
          const statusResult = await commands.getTranscriptionModelStatus();
          if (statusResult.status === "ok") {
            const transcriptionStatus = statusResult.data;
            if (transcriptionStatus === current) {
              setModelStatus("ready");
            } else {
              setModelStatus("unloaded");
            }
          }
        } else {
          setModelStatus("none");
        }
      }
    } catch (err) {
      console.error("Failed to load current model:", err);
      setModelStatus("error");
      setModelError(i18n.t("modelSelector.errors.checkStatus"));
    }
  };

  const setActiveProfileModelSelection = useCallback(async (selection: SttModelSelection) => {
    if (activeProfileId === "default") return false;
    const result = await commands.changeActiveProfileSttModelSelectionOverride(selection);
    if (result.status === "error") throw new Error(result.error);
    await refreshSettings();
    setModelError(null);
    setModelStatus("unloaded");
    return true;
  }, [activeProfileId, refreshSettings]);

  const handleModelSelect = async (modelId: string) => {
    try {
      await cancelModelDeletionBeforeSelection(modelId);
      invalidateModelDownloadActivationIntent();
      setShowModelDropdown(false);
      if (await setActiveProfileModelSelection({
        provider: "local",
        model_id: modelId,
        provider_preset: "",
      })) return;
      // If we're in remote mode and selecting a local model, switch to local provider first
      if (isRemoteProvider) {
        await setTranscriptionProvider("local");
      }
      setCurrentModelId(modelId); // Set optimistically so loading text shows correct model
      setModelError(null);
      setShowModelDropdown(false);
      const result = await commands.setActiveModel(modelId);
      if (result.status === "error") {
        const errorMsg = result.error;
        setModelError(errorMsg);
        setModelStatus("error");
        onError?.(errorMsg);
      } else {
        await refreshSettings();
      }
    } catch (err) {
      const errorMsg = `${err}`;
      setModelError(errorMsg);
      setModelStatus("error");
      onError?.(errorMsg);
    }
  };

  const handleModelDownload = async (modelId: string) => {
    try {
      // Custom profiles switch after download; Default keeps global selection behavior.
      if (activeProfileId === "default" && isRemoteProvider) {
        await setTranscriptionProvider("local");
      }
      setModelError(null);
      await beginModelDownloadActivationIntent(modelId);
      const result = await commands.downloadModel(modelId);
      if (result.status === "error") {
        cancelModelDownloadActivationIntent(modelId);
        const errorMsg = result.error;
        setModelError(errorMsg);
        setModelStatus("error");
        onError?.(errorMsg);
      }
    } catch (err) {
      cancelModelDownloadActivationIntent(modelId);
      const errorMsg = `${err}`;
      setModelError(errorMsg);
      setModelStatus("error");
      onError?.(errorMsg);
    }
  };

  const getCurrentModel = () => {
    return models.find((m) => m.id === effectiveModelId);
  };

  const currentModel = getCurrentModel();
  const currentModelSupportsNativeStreaming =
    !isRemoteProvider &&
    currentModel?.engine_type === "TranscribeCpp" &&
    Boolean(currentModel.supports_streaming);
  const currentModelIsMoonshineStreaming =
    isMoonshineStreamingModel(currentModel);
  const livePreviewEnabled = Boolean(
    getSetting("soniox_live_preview_enabled") ||
      getSetting("preview_output_only_enabled"),
  );
  const nativeLiveOutputEnabled = Boolean(
    !currentModelIsMoonshineStreaming &&
      currentModel?.id &&
      (
        (getSetting("native_streaming_live_output_models") ?? []) as string[]
      ).includes(currentModel.id),
  );
  let nativeStreamingTitle: string | undefined;
  if (currentModelSupportsNativeStreaming) {
    if (livePreviewEnabled) {
      nativeStreamingTitle = t(
        "modelSelector.nativeStreamingActiveTooltip",
        "Native streaming available. Live Preview Window is enabled.",
      );
    } else if (currentModelIsMoonshineStreaming) {
      nativeStreamingTitle = t(
        "modelSelector.moonshineStreamingPreviewOnlyTooltip",
        "Native streaming is available through Live Preview. Text is inserted after recording stops.",
      );
    } else if (nativeLiveOutputEnabled) {
      nativeStreamingTitle = t(
        "modelSelector.nativeStreamingLiveOutputActiveTooltip",
        "Native streaming active. Live final output is enabled.",
      );
    } else {
      nativeStreamingTitle = t(
        "modelSelector.nativeStreamingCurrentlyOff",
        "Streaming available · Currently off (either enable Live Preview or Live final output)",
      );
    }
  }

  const getModelDisplayText = (): string => {
    if (transcriptionProvider === "remote_openai_compatible") {
      return remoteApiDisplayLabel;
    }
    if (transcriptionProvider === "remote_soniox") {
      return t("modelSelector.remoteSonioxActive");
    }
    if (transcriptionProvider === "remote_deepgram") {
      return t("modelSelector.remoteDeepgramActive", "Remote Deepgram");
    }

    if (extractingModels.size > 0) {
      if (extractingModels.size === 1) {
        const [modelId] = Array.from(extractingModels);
        const model = models.find((m) => m.id === modelId);
        const modelName = model
          ? getTranslatedModelName(model, t)
          : t("modelSelector.extractingGeneric").replace("...", "");
        return t("modelSelector.extracting", { modelName });
      } else {
        return t("modelSelector.extractingMultiple", {
          count: extractingModels.size,
        });
      }
    }

    if (modelDownloadProgress.size > 0) {
      if (modelDownloadProgress.size === 1) {
        const [progress] = Array.from(modelDownloadProgress.values());
        const percentage = Math.max(
          0,
          Math.min(100, Math.round(progress.percentage)),
        );
        return t("modelSelector.downloading", { percentage });
      } else {
        return t("modelSelector.downloadingMultiple", {
          count: modelDownloadProgress.size,
        });
      }
    }

    switch (displayModelStatus) {
      case "ready":
        return currentModel
          ? getTranslatedModelName(currentModel, t)
          : t("modelSelector.modelReady");
      case "loading":
        return currentModel
          ? t("modelSelector.loading", {
              modelName: getTranslatedModelName(currentModel, t),
            })
          : t("modelSelector.loadingGeneric");
      case "error":
        return modelError || t("modelSelector.modelError");
      case "unloaded":
        return currentModel
          ? getTranslatedModelName(currentModel, t)
          : t("modelSelector.modelUnloaded");
      case "none":
        return t("modelSelector.noModelDownloadRequired");
      default:
        return currentModel
          ? getTranslatedModelName(currentModel, t)
          : t("modelSelector.modelUnloaded");
    }
  };

  const handleRemoteApiSelect = async (row: RemoteApiRow) => {
    try {
      invalidateModelDownloadActivationIntent();
      setShowModelDropdown(false);
      const plan = resolveRemoteApiSelection(row, {
        isCustomProfile: activeProfileId !== "default",
        currentEffectivePreset: remoteStt?.provider_preset,
        globalRemoteStt,
      });
      if (plan.target === "blocked") {
        toast.info(t("modelSelector.profileRemoteCustomGuard"), {
          action: { label: t("modelSelector.openDefaultProfile"), onClick: openDefaultProfile },
        });
        return;
      }
      if (plan.target === "profile") {
        await setActiveProfileModelSelection(plan.selection);
        return;
      }
      const { preset, modelId } = plan;
      if (preset) {
        const result = await commands.changeRemoteSttProviderPresetSetting(preset);
        if (result.status === "error") throw new Error(result.error);
      }
      if (modelId) {
        const result = await commands.changeRemoteSttModelIdSetting(modelId);
        if (result.status === "error") throw new Error(result.error);
      }
      await setTranscriptionProvider("remote_openai_compatible");
      await refreshSettings();
      setModelError(null);
      setModelStatus("ready");
    } catch (err) {
      const errorMsg = `${err}`;
      setModelError(errorMsg);
      setModelStatus("error");
      onError?.(errorMsg);
    }
  };

  const handleRemoteProviderSelect = useCallback(
    async (provider: string) => {
      try {
        invalidateModelDownloadActivationIntent();
        setShowModelDropdown(false);
        if (await setActiveProfileModelSelection({
          provider: provider as SttModelSelection["provider"],
          model_id: provider === "remote_soniox"
            ? profileModelSelection?.provider === "remote_soniox"
              ? profileModelSelection.model_id
              : getSetting("soniox_model") || "stt-rt-v6"
            : profileModelSelection?.provider === "remote_deepgram"
              ? profileModelSelection.model_id
              : getSetting("deepgram_model") || "nova-3",
          provider_preset: "",
        })) return;
        await setTranscriptionProvider(provider);
        setModelError(null);
        setModelStatus("ready");
      } catch (err) {
        const errorMsg = t("modelSelector.errors.switchRemoteProvider", { error: String(err) });
        setModelError(errorMsg);
        setModelStatus("error");
        onError?.(errorMsg);
      }
    },
    [onError, setTranscriptionProvider, t, setActiveProfileModelSelection, profileModelSelection, getSetting],
  );

  const handleModelDelete = async (modelId: string) => {
    await requestModelDeletion(modelId);
    setModelError(null);
  };

  // Transfer events do not change which model is loaded. Keep its status
  // when auto-activation is skipped, including during an active recording.
  const transferStatus = extractingModels.size > 0
    ? "extracting"
    : modelDownloadProgress.size > 0 ? "downloading" : null;
  const allDownloadProgress = new Map(modelDownloadProgress);
  if (detectorDownload.status?.progress) {
    allDownloadProgress.set(LANGUAGE_DETECTOR_ID, detectorDownload.status.progress);
  }

  const openRemoteApiKeysSettings = useCallback(() => {
    setShowModelDropdown(false);
    onInteraction?.();
    navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("models"),
      targetId: "settings-api-keys",
      readyId: "settings-section-models",
      fallbackId: "settings-section-models",
      block: "start",
    });
  }, [onInteraction]);

  const displayText = getModelDisplayText();
  const isRemoteNotReady =
    isRemoteProvider &&
    modelStatus !== "error" &&
    remoteReadiness.status === "not_ready" &&
    remoteReadiness.selectionKey === activeRemoteSelectionKey;

  const remoteNotReadyReason = useMemo(() => {
    if (!isRemoteNotReady || remoteReadiness.status !== "not_ready") {
      return "";
    }
    if (
      remoteProfileContext.provider === "remote_openai_compatible" &&
      remoteProfileContext.remotePreset === "custom" &&
      remoteProfileContext.canEditCustomEndpoint &&
      customSttUrlError(
        remoteProfileContext.effectiveRemoteBaseUrl,
        remoteProfileContext.allowInsecureHttp,
      )
    ) {
      return t("modelSelector.remoteSetupNeededCustomUrl", {
        defaultValue:
          "Custom API URL is missing or invalid. Configure it in Models.",
      });
    }
    if (
      remoteProfileContext.remotePreset === "antigravity" &&
      remoteReadiness.reason === "Antigravity CLI (agy) was not found."
    ) {
      return t("modelSelector.remoteSetupNeededAntigravity", {
        defaultValue:
          "Antigravity CLI (agy) was not found. Configure it in Models.",
      });
    }
    if (remoteReadiness.reason === "API key is not configured in Models.") {
      if (
        remoteProfileContext.provider === "remote_openai_compatible" &&
        remoteProfileContext.remotePreset === "codex"
      ) {
        return t("modelSelector.remoteSetupNeededCodex", {
          defaultValue:
            "Codex CLI is not configured or signed in. Configure it in Models.",
        });
      }
      return t("settings.sttModelSelector.missingApiKey", {
        defaultValue: "API key is not configured in Models.",
      });
    }
    return (
      remoteReadiness.reason ||
      t("modelSelector.remoteSetupNeededGeneric", {
        defaultValue:
          "Remote provider setup is incomplete. Configure it in Models.",
      })
    );
  }, [isRemoteNotReady, remoteProfileContext, remoteReadiness, t]);

  const remoteNotReadyTooltip = isRemoteNotReady
    ? t("modelSelector.remoteNotReadyTooltip", {
        defaultValue: "{{model}} — {{reason}}",
        model: displayText,
        reason: remoteNotReadyReason,
      })
    : undefined;
  const remoteNotReadyActionTooltip = isRemoteNotReady
    ? t("modelSelector.remoteSetupActionTooltip", {
        defaultValue:
          "{{reason}}\nClick to configure in Models > Remote API.",
        reason: remoteNotReadyReason,
      })
    : undefined;

  const handleStatusButtonClick = () => {
    onInteraction?.();
    const willOpen = !showModelDropdown;
    setShowModelDropdown(willOpen);
    if (willOpen && isRemoteProvider) {
      void refreshRemoteReadiness();
    }
  };

  return (
    <>
      {/* Model Status and Switcher */}
      <div className="relative flex min-w-0 items-center gap-2" ref={dropdownRef}>
        {isRemoteNotReady ? (
          <button
            type="button"
            onClick={handleStatusButtonClick}
            className="flex min-w-0 items-center gap-2 text-amber-300 transition-colors hover:text-amber-200"
            title={remoteNotReadyTooltip}
          >
            <div className="w-2 h-2 rounded-full bg-amber-400 shrink-0" />
            <span className="max-w-40 sm:max-w-56 md:max-w-72 truncate">{displayText}</span>
            <svg
              className={`w-3 h-3 shrink-0 transition-transform ${showModelDropdown ? "rotate-180" : ""}`}
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={2}
                d="M19 9l-7 7-7-7"
              />
            </svg>
          </button>
        ) : (
          <ModelStatusButton
            status={
              isRemoteProvider
                ? modelStatus === "error" ? "error" : "ready"
                : transferStatus ?? displayModelStatus
            }
            displayText={displayText}
            nativeStreaming={currentModelSupportsNativeStreaming}
            nativeStreamingTitle={nativeStreamingTitle}
            isDropdownOpen={showModelDropdown}
            onClick={handleStatusButtonClick}
            disabled={false}
            isRemote={isRemoteProvider && modelStatus !== "error"}
            remoteProvider={isRemoteProvider ? transcriptionProvider : undefined}
          />
        )}

        {isRemoteNotReady && (
          <button
            type="button"
            onClick={openRemoteApiKeysSettings}
            title={remoteNotReadyActionTooltip}
            className="inline-flex shrink-0 items-center gap-1 rounded border border-amber-500/35 bg-amber-500/10 px-1.5 py-0.5 text-[10px] font-medium text-amber-300 transition-colors hover:border-amber-400/50 hover:bg-amber-500/20 hover:text-amber-200 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-amber-400/70"
          >
            <AlertTriangle className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span>
              {t("modelSelector.remoteSetupNeeded", {
                defaultValue: "Setup needed",
              })}
            </span>
          </button>
        )}

        {/* Model Dropdown */}
        {modelDropdownPresence.isMounted && (
          <ModelDropdown
            presenceState={modelDropdownPresence.state}
            onProfileNavigate={() => setShowModelDropdown(false)}
            models={models}
            currentModelId={effectiveModelId}
            downloadProgress={allDownloadProgress}
            modelDeletions={modelDeletions}
            onModelSelect={handleModelSelect}
            onModelDownload={handleModelDownload}
            onModelDownloadCancel={async (modelId) => {
              try {
                await commands.cancelDownload(modelId);
              } catch (err) {
                onError?.(`${err}`);
              }
            }}
            onModelDelete={handleModelDelete}
            onError={onError}
            currentProvider={transcriptionProvider}
            remoteStt={remoteStt}
            onRemoteApiSelect={handleRemoteApiSelect}
            onRemoteProviderSelect={handleRemoteProviderSelect}
          />
        )}
      </div>

      {/* Download Progress Bar for Models */}
      <DownloadProgressDisplay
        downloadProgress={allDownloadProgress}
        downloadStats={downloadStats}
        modelNames={new Map(models.map((model) => [model.id, getTranslatedModelName(model, t)]))}
      />
    </>
  );
};

export default ModelSelector;
