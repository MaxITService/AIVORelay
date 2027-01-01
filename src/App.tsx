import { limitsUrlForMessage } from "@/lib/providerLimits";
import { openUrl } from "@tauri-apps/plugin-opener";
import { listenForVoiceCommandResults } from "./stores/voiceCommandLogStore";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { sessionToast as toast } from "@/lib/sessionToast";
import "./App.css";
import AccessibilityPermissions from "./components/AccessibilityPermissions";
import Footer from "./components/footer";
import Onboarding from "./components/onboarding";
import { clearOnboardingProgress, readOnboardingProgress } from "./components/onboarding/onboardingProgress";
import { Sidebar, SidebarSection, SECTIONS_CONFIG } from "./components/Sidebar";
import { QuickHelp } from "./components/settings";
import { SectionStage } from "./components/stage/SectionStage";
import { StageTitleContext } from "./components/stage/StageTitleContext";
import { SECTION_STAGE } from "./components/stage/sectionFamily";
import { HotkeySidebar } from "./components/hotkey-sidebar";
import { RenderCrashBoundary } from "./components/RenderCrashBoundary";
import { MissingModelDialog } from "./components/MissingModelDialog";
import { useSettings } from "./hooks/useSettings";
import { useLlmSttPromptUpdateNotice } from "@/hooks/useLlmSttPromptUpdateNotice";
import { useSonioxV5RetirementNotice } from "./hooks/useSonioxV5RetirementNotice";
import { commands, type MissingModelSelectionNotice } from "@/bindings";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { type } from "@tauri-apps/plugin-os";
import { useNavigationStore } from "./stores/navigationStore";
import { useIsMulticolor, useIsWorkspace } from "./lib/uiTheme";
import { useWorkspaceZoom } from "./lib/workspaceZoom";
import { WorkspaceBar } from "./components/workspace/WorkspaceBar";
import { OPEN_FIRST_START_WIZARD_EVENT } from "./constants/appEvents";
import type { ModelStateEvent } from "./lib/types/events";
import type { WindowsMicrophonePermissionStatus } from "./lib/types/windowsPermissions";
import { queueIncomingAudio, shouldRouteAudioDrop } from "./components/settings/transcribe-file/incomingAudio";
import { LANGUAGE_DETECTOR_ID } from "./components/settings/languageDetectorDownload";
import { navigateToSettingsAnchor } from "./lib/anchorNavigation";
import { webviewSession } from "./lib/webviewSession";
import { listenUiRequest } from "./lib/uiRequests";
import { getTranscriptionProfileAnchorId } from "./lib/transcriptionProfileNavigation";
import { writeWindowState } from "./hooks/useWindowState";

type RecordingErrorPayload = {
  error_type: "microphone_permission_denied" | "no_input_device" | "unknown";
  detail: string;
};

type RemoteSttErrorPayload =
  | string
  | {
      message?: string;
      messageKey?: string;
      retryAction?: {
        command?: string;
        label?: string;
      };
    };

type ModelDownloadProgressPayload = {
  model_id: string;
};

type OnDemandModelDownloadPayload = ModelDownloadProgressPayload & {
  model_name?: string;
};

type LocalizedErrorPayload = {
  key?: string | null;
  value?: string | null;
  message: string;
};

type TtsBackgroundStatePayload = {
  operation_id?: number | string;
  operationId?: number | string;
  kind?: string | null;
  phase?: string;
  message?: string | null;
};

type OpenSettingsSectionPayload = {
  section: string;
  targetId?: string | null;
  readyId?: string | null;
  fallbackId?: string | null;
};

const renderSettingsContent = (section: SidebarSection) => {
  const ActiveComponent =
    SECTIONS_CONFIG[section]?.component || SECTIONS_CONFIG.general.component;
  return (
    <div
      id={`settings-section-${section}`}
      tabIndex={-1}
      className="w-full outline-none"
    >
      <RenderCrashBoundary key={section} section={section}>
        <ActiveComponent />
      </RenderCrashBoundary>
    </div>
  );
};

// The section remembered by an unloaded interface may come from another version.
if (!Object.prototype.hasOwnProperty.call(SECTIONS_CONFIG, useNavigationStore.getState().currentSection)) {
  useNavigationStore.setState({ currentSection: "general", sectionHistory: ["general"] });
}

function App() {
  const isMulticolor = useIsMulticolor();
  const isWorkspace = useIsWorkspace();
  useWorkspaceZoom(isWorkspace);
  useEffect(() => {
    const unlisten = listenForVoiceCommandResults();
    return () => { void unlisten.then((stop) => stop()).catch(console.error); };
  }, []);
  const { t } = useTranslation();
  const resumed = useRef(webviewSession.startupComplete).current;
  const [showOnboarding, setShowOnboarding] = useState<boolean | null>(resumed ? false : null);
  const [onboardingFromDebug, setOnboardingFromDebug] = useState(false);
  const [missingModelDialog, setMissingModelDialog] = useState<
    (MissingModelSelectionNotice & { replacement_model: string }) | null
  >(null);
  const [onboardingStartsWithPermissions, setOnboardingStartsWithPermissions] =
    useState(false);
  const {
    currentSection,
    setSection: setCurrentSection,
    goBack,
    goForward,
    openHelpSearch,
  } = useNavigationStore();
  const { refreshSettings, refreshAudioDevices } = useSettings();
  useSonioxV5RetirementNotice(!resumed && showOnboarding === false, refreshSettings);
  useLlmSttPromptUpdateNotice(!resumed && showOnboarding === false);
  const notifiedModelDownloadStarts = useRef(new Set<string>());
  const onDemandModelDownloads = useRef(new Set<string>());
  const settingsScrollRef = useRef<HTMLDivElement>(null);
  const settingsScrollPositions = useRef<Partial<Record<SidebarSection, number>>>({});
  const pendingScrollRestore = useRef<number | null>(null);

  useEffect(() => {
    if (showOnboarding !== false) return;
    let disposed = false;
    const unlisten = getCurrentWebviewWindow().onDragDropEvent((event) => {
      if (disposed || event.payload.type !== "drop") return;
      const section = useNavigationStore.getState().currentSection;
      if (!shouldRouteAudioDrop(section, event.payload.paths)) return;
      queueIncomingAudio(event.payload.paths);
      setCurrentSection("transcribeFile");
    });
    return () => {
      disposed = true;
      void unlisten.then((stop) => stop()).catch(console.error);
    };
  }, [showOnboarding, setCurrentSection]);

  useLayoutEffect(() => {
    return useNavigationStore.subscribe((state, previousState) => {
      if (
        state.currentSection !== previousState.currentSection &&
        settingsScrollRef.current
      ) {
        settingsScrollPositions.current[previousState.currentSection] =
          pendingScrollRestore.current ?? settingsScrollRef.current.scrollTop;
      }
    });
  }, []);

  useLayoutEffect(() => {
    const scrollContainer = settingsScrollRef.current;
    if (!scrollContainer) return;

    const navigation = useNavigationStore.getState();
    if (
      currentSection === "help" &&
      (navigation.pendingHelpAnchor || navigation.pendingHelpSearchQuery)
    ) {
      scrollContainer.scrollTop = 0;
      return;
    }

    const savedPosition = settingsScrollPositions.current[currentSection] ?? 0;
    scrollContainer.scrollTop = savedPosition;
    if (scrollContainer.scrollTop >= savedPosition - 1) return;

    // Some sections grow after loading; restore again once their content arrives.
    pendingScrollRestore.current = savedPosition;
    const restore = () => {
      const target = pendingScrollRestore.current;
      if (target === null) return;
      scrollContainer.scrollTop = target;
      if (scrollContainer.scrollTop >= target - 1) {
        pendingScrollRestore.current = null;
      }
    };
    const observer = new ResizeObserver(restore);
    if (scrollContainer.firstElementChild) {
      observer.observe(scrollContainer.firstElementChild);
    }
    return () => {
      observer.disconnect();
      pendingScrollRestore.current = null;
    };
  }, [currentSection, showOnboarding]);

  // Classic scrollbars consume layout space. Reserve a matching gutter on the
  // opposite edge while onboarding is visible so its content stays centered in
  // the physical window. Overlay scrollbars ignore scrollbar-gutter.
  useLayoutEffect(() => {
    const attribute = "data-onboarding-active";
    document.documentElement.toggleAttribute(attribute, showOnboarding === true);
    return () => document.documentElement.removeAttribute(attribute);
  }, [showOnboarding]);

  const cancelPendingScrollRestore = () => {
    if (pendingScrollRestore.current === null) return;
    pendingScrollRestore.current = null;
    if (settingsScrollRef.current) {
      settingsScrollPositions.current[currentSection] = settingsScrollRef.current.scrollTop;
    }
  };

  useEffect(() => {
    // Consume after onboarding; the backend retains startup notices until this point.
    if (showOnboarding !== false) return;
    void commands.takeMissingModelSelectionNotice()
      .then((notice) => {
        if (!notice) return;
        const { missing_model: model, replacement_model: replacement } = notice;
        if (replacement && !notice.auto_switched) {
          setMissingModelDialog({ ...notice, replacement_model: replacement });
          return;
        }
        if (replacement) {
          // A warning is kept in Session Notices, so it stays readable if the app started hidden.
          toast.warning(t("models.autoSwitched", {
            defaultValue: "Model {{model}} is not available in this version. Switched to {{replacement}}.",
            model,
            replacement,
          }), {
            duration: 10000,
            action: {
              label: t("models.autoSwitchTurnOff", "Ask me next time"),
              onClick: () => void commands.setAutoSwitchUnavailableModel(false),
            },
          });
          return;
        }
        toast.warning(t("models.missingSelection", {
          defaultValue: "Previously selected model {{model}} is no longer available.",
          model,
        }), {
          duration: 15000,
          description: t("models.chooseReplacement", {
            defaultValue: "Choose another model to continue.",
          }),
          action: {
            label: t("sidebar.models", "Models"),
            onClick: () => setCurrentSection("models"),
          },
        });
      })
      .catch((error) => console.error("Failed to check missing model notice:", error));
  }, [showOnboarding, setCurrentSection, t]);

  useEffect(() => {
    if (showOnboarding !== false) return;

    const isNavigationButton = (event: MouseEvent) =>
      event.button === 3 || event.button === 4;
    const preventBrowserNavigation = (event: MouseEvent) => {
      if (isNavigationButton(event)) event.preventDefault();
    };
    const navigateSectionHistory = (event: MouseEvent) => {
      if (!isNavigationButton(event)) return;
      event.preventDefault();
      if (event.button === 3) goBack();
      else goForward();
    };

    window.addEventListener("mousedown", preventBrowserNavigation, true);
    window.addEventListener("mouseup", navigateSectionHistory, true);
    return () => {
      window.removeEventListener("mousedown", preventBrowserNavigation, true);
      window.removeEventListener("mouseup", navigateSectionHistory, true);
    };
  }, [goBack, goForward, showOnboarding]);

  useEffect(() => {
    if (!resumed) void checkOnboardingStatus();
  }, [resumed]);

  useEffect(() => {
    if (showOnboarding === false && "__AIVORELAY_RESUME_SECTION__" in window) {
      webviewSession.startupComplete = true;
    }
  }, [showOnboarding]);

  useEffect(() => {
    let disposed = false;

    void invoke<boolean>("take_settings_store_reset_notice")
      .then((settingsWereReset) => {
        if (!disposed && settingsWereReset) {
          toast.error(t("errors.settingsResetTitle"), {
            duration: 10000,
            description: t("errors.settingsResetDescription"),
          });
        }
      })
      .catch((error) => {
        console.error("Failed to check settings recovery notice:", error);
      });

    return () => {
      disposed = true;
    };
  }, [t]);

  useEffect(() => {
    const handleOpenFirstStartWizard = () => {
      setOnboardingFromDebug(true);
      setOnboardingStartsWithPermissions(false);
      setShowOnboarding(true);
    };

    window.addEventListener(
      OPEN_FIRST_START_WIZARD_EVENT,
      handleOpenFirstStartWizard,
    );

    return () => {
      window.removeEventListener(
        OPEN_FIRST_START_WIZARD_EVENT,
        handleOpenFirstStartWizard,
      );
    };
  }, []);

  useEffect(() => {
    const ERROR_TOAST_DURATION_MS = 8000;

    const unlistenRemote = listen<RemoteSttErrorPayload>(
      "remote-stt-error",
      (event) => {
        const fallbackMessage =
          typeof event.payload === "string"
            ? event.payload
            : event.payload.message ||
              t("overlay.errors.unknown.title", "Transcription failed");
        const message =
          typeof event.payload === "object" && event.payload?.messageKey
            ? t(event.payload.messageKey, fallbackMessage)
            : fallbackMessage;
        const retryAction =
          typeof event.payload === "object" && event.payload?.retryAction
            ? event.payload.retryAction
            : null;

        const limitsUrl = limitsUrlForMessage(message);
        toast.error(message, {
          duration: ERROR_TOAST_DURATION_MS,
          cancel: limitsUrl ? {
            label: t("settings.history.postProcess.checkLimits"), onClick: () => void openUrl(limitsUrl),
          } : undefined,
          action: retryAction
            ? {
                label: t("common.retry", "Retry"),
                onClick: () => {
                  void invoke(
                    retryAction.command || "retry_last_remote_transcription",
                  );
                },
              }
            : undefined,
        });
      },
    );
    const formatLocalizedError = (payload: LocalizedErrorPayload) =>
      payload.key
        ? t(payload.key, {
            value: payload.value ?? undefined,
            defaultValue: payload.message,
          })
        : payload.message;
    const unlistenScreenshot = listen<LocalizedErrorPayload>(
      "screenshot-error",
      (event) => {
        toast.error(formatLocalizedError(event.payload), {
          duration: ERROR_TOAST_DURATION_MS,
        });
      },
    );
    const unlistenTts = listen<string>("tts-error", (event) => {
      toast.error(event.payload, { duration: ERROR_TOAST_DURATION_MS });
    });
    const unlistenTtsHistory = listen<string>(
      "tts-history-error",
      (event) => {
        toast.error(
          t("textToSpeech.history.errors.capture", {
            error: event.payload,
          }),
          { duration: ERROR_TOAST_DURATION_MS },
        );
      },
    );
    const unlistenTtsBackground = listen<TtsBackgroundStatePayload>(
      "tts://state",
      (event) => {
        const state = event.payload;
        const operationId = state.operation_id ?? state.operationId;
        if (
          state.kind === "file_conversion" &&
          state.phase === "error" &&
          Number(operationId) === 0 &&
          state.message
        ) {
          toast.error(state.message, { duration: ERROR_TOAST_DURATION_MS });
        }
      },
    );
    const unlistenVoiceCommand = listen<LocalizedErrorPayload>(
      "voice-command-error",
      (event) => {
        toast.error(formatLocalizedError(event.payload), {
          duration: ERROR_TOAST_DURATION_MS,
        });
      },
    );
    const unlistenRecording = listenUiRequest<RecordingErrorPayload>(
      "recording-error",
      ({ error_type, detail }) => {
        if (error_type === "no_input_device") {
          toast.error(t("errors.noInputDeviceTitle"), {
            duration: ERROR_TOAST_DURATION_MS,
            description: t("errors.noInputDevice"),
          });
          return;
        }

        if (error_type === "microphone_permission_denied") {
          toast.error(t("errors.microphonePermissionDeniedTitle"), {
            id: "microphone-permission-denied",
            duration: ERROR_TOAST_DURATION_MS,
            description: t("errors.microphonePermissionDenied"),
            action: {
              label: t("onboarding.permissions.openSettings"),
              onClick: async () => {
                try {
                  const result = await commands.openMicrophonePrivacySettings();
                  if (result.status === "error") throw result.error;
                } catch (error) {
                  console.error("Failed to open microphone privacy settings:", error);
                  toast.error(t("onboarding.permissions.errors.openSettingsFailed"));
                }
              },
            },
          });
          return;
        }

        toast.error(detail, { duration: ERROR_TOAST_DURATION_MS });
      },
    );
    const unlistenPaste = listen<string | null>("paste-error", ({ payload }) => {
      if (payload === "elevatedClipboardCopy") {
        toast.warning(t("errors.elevatedClipboardTitle"), {
          duration: ERROR_TOAST_DURATION_MS,
          description: t("errors.elevatedClipboardCopied"),
        });
        return;
      }
      toast.error(t("errors.pasteFailedTitle"), {
        duration: ERROR_TOAST_DURATION_MS,
        description: t(payload === "elevationBlocked" ? "errors.elevationBlocked" : "errors.pasteFailed"),
      });
    });
    const unlistenRepaste = listen<string>("repaste-error", ({ payload }) => {
      // Known cases send a locale key, technical failures send their own text.
      toast.error(t("errors.repasteFailedTitle"), {
        duration: ERROR_TOAST_DURATION_MS,
        description: payload.startsWith("errors.") ? t(payload) : payload,
      });
    });
    const showLiveWindowNotice = (payload: { state: string }) => {
      const id = "live-window-output";
      if (payload.state === "resumed" || payload.state === "previewed") {
        toast.dismiss(id);
      } else if (["paused", "waiting", "history", "earlyOpenFailed", "busy"].includes(payload.state)) {
        // A finished remainder waits without a time limit, so its toast stays until the wait ends.
        const waiting = payload.state === "waiting";
        toast.info(t(`profileOutput.liveWindowNotices.${payload.state}`), {
          id,
          description: t(`profileOutput.liveWindowNotices.${payload.state}Help`),
          duration: waiting ? Infinity : 6000,
          action: waiting ? {
            label: t("profileOutput.liveWindowNotices.openPreview"),
            onClick: () => { void commands.showPendingLiveOutputPreview(); },
          } : undefined,
          cancel: waiting ? {
            label: t("profileOutput.liveWindowNotices.discard"),
            onClick: () => { void commands.discardPendingLiveOutput(); },
          } : undefined,
        });
      }
    };
    let needLiveSnapshot = "__AIVORELAY_RESUME_SECTION__" in window;
    const unlistenLiveWindow = listen<{ state: string }>("live-window-output-state", ({ payload }) => {
      needLiveSnapshot = false;
      showLiveWindowNotice(payload);
    });
    if (needLiveSnapshot) {
      void unlistenLiveWindow.then(async () => {
        if (!needLiveSnapshot) return;
        const waiting = await invoke<boolean>("has_waiting_live_output");
        if (needLiveSnapshot && waiting) showLiveWindowNotice({ state: "waiting" });
      }).catch(console.error);
    }
    const openModelDownloads = (detector: boolean) => navigateToSettingsAnchor({
      activateSection: () => useNavigationStore.getState().setSection("models"),
      targetId: detector ? "settings-language-detector-download" : "settings-section-models",
    });
    const unlistenOpenModelDownloads = listenUiRequest<{ detector: boolean }>("open-model-downloads", ({ detector }) => {
      openModelDownloads(detector);
    });
    const unlistenOpenElevenLabsSettings = listenUiRequest("open-elevenlabs-stt-settings", () => {
      navigateToSettingsAnchor({
        activateSection: () => useNavigationStore.getState().setSection("models"),
        targetId: "settings-elevenlabs-zero-retention",
        readyId: "settings-api-keys",
        fallbackId: "settings-elevenlabs-stt",
        block: "nearest",
      });
    });
    const unlistenOpenSettingsSection = listenUiRequest<OpenSettingsSectionPayload>(
      "open-settings-section",
      (payload) => {
        const rawSection = payload?.section;
        if (
          typeof rawSection !== "string" ||
          !Object.prototype.hasOwnProperty.call(SECTIONS_CONFIG, rawSection)
        ) {
          return;
        }
        const section = rawSection as SidebarSection;
        const sectionAnchorId = `settings-section-${section}`;
        navigateToSettingsAnchor({
          activateSection: () => setCurrentSection(section),
          targetId: payload.targetId || sectionAnchorId,
          readyId: payload.readyId || sectionAnchorId,
          fallbackId: payload.fallbackId || sectionAnchorId,
        });
      },
    );
    const unlistenRecordingBlockedByDetector = listen<{ downloading: boolean }>("recording-blocked-language-detector", ({ payload }) => {
      toast.warning(t(payload.downloading ? "settings.spokenLanguage.blockedDownloadingTitle" : "settings.spokenLanguage.blockedMissingTitle"), {
        id: "recording-blocked-language-detector",
        duration: 8000,
        description: t(payload.downloading ? "settings.spokenLanguage.blockedDownloadingDescription" : "settings.spokenLanguage.blockedMissingDescription"),
        action: { label: t("sidebar.models"), onClick: () => openModelDownloads(true) },
      });
    });
    const unlistenRecordingBlockedByDownload = listen<OnDemandModelDownloadPayload>(
      "recording-blocked-model-downloading",
      (event) => {
        toast.warning(t("modelSelector.recordingBlockedDownloadTitle"), {
          id: "recording-blocked-model-downloading",
          duration: 8000,
          description: t("modelSelector.recordingBlockedDownloadDescription", {
            model: event.payload.model_name || event.payload.model_id,
          }),
          action: {
            label: t("sidebar.models"),
            onClick: () => openModelDownloads(false),
          },
        });
      },
    );
    const unlistenModelState = listen<ModelStateEvent>(
      "model-state-changed",
      (event) => {
        if (event.payload.event_type !== "loading_failed") {
          return;
        }

        toast.error(
          t("errors.modelLoadFailed", {
            model:
              event.payload.model_name || t("errors.modelLoadFailedUnknown"),
          }),
          {
            id: "model-load-failure",
            duration: ERROR_TOAST_DURATION_MS,
            description: event.payload.error,
            retainActive: false,
            recordHistory: false,
          },
        );
      },
    );
    const unlistenModelLoadSettingsRestored = listen<string>(
      "model-load-failed-settings-restored",
      ({ payload }) => {
        void refreshSettings();
        toast.warning(t("errors.modelLoadFailedSettingsRestored"), {
          id: "model-load-failure",
          duration: ERROR_TOAST_DURATION_MS,
          description: payload,
          retainActive: false,
          recordHistory: false,
        });
      },
    );
    const unlistenPreviewDisabled = listen<string>(
      "preview-disabled-by-direct-output",
      ({ payload }) => {
        void refreshSettings();
        toast.info(t("modelSelector.nativeLiveOutput.previewDisabledTitle"), {
          description: t(
            "modelSelector.nativeLiveOutput.previewDisabledDescription",
            { model: payload },
          ),
        });
      },
    );
    const unlistenModelDownloadFailed = listen<{
      model_id: string;
      error: string;
    }>("model-download-failed", (event) => {
      notifiedModelDownloadStarts.current.delete(event.payload.model_id);
      onDemandModelDownloads.current.delete(event.payload.model_id);
      toast.error(
        t("errors.modelDownloadFailed", {
          model:
            event.payload.model_id === LANGUAGE_DETECTOR_ID ? t("settings.spokenLanguage.detectorModel") : event.payload.model_id || t("errors.modelDownloadFailedUnknown"),
        }),
        {
          duration: ERROR_TOAST_DURATION_MS,
          description: event.payload.error,
        },
      );
    });
    const unlistenOnDemandModelDownload = listen<OnDemandModelDownloadPayload>(
      "model-download-on-demand",
      (event) => {
        const modelId = event.payload.model_id;
        onDemandModelDownloads.current.add(modelId);
        notifiedModelDownloadStarts.current.add(modelId);
        toast(t("modelSelector.onDemandDownloadTitle"), {
          duration: 8000,
          description: t("modelSelector.onDemandDownloadDescription", {
            model: event.payload.model_name || modelId,
          }),
        });
      },
    );
    const unlistenModelDownloadProgress = listen<ModelDownloadProgressPayload>(
      "model-download-progress",
      (event) => {
        const modelId = event.payload.model_id;
        // The detector downloads beside a model and never becomes the active one.
        if (
          !modelId ||
          modelId === LANGUAGE_DETECTOR_ID ||
          notifiedModelDownloadStarts.current.has(modelId)
        ) {
          return;
        }

        notifiedModelDownloadStarts.current.add(modelId);
        toast(t("modelSelector.downloadActivationNoticeTitle"), {
          duration: 6000,
          description: t("modelSelector.downloadActivationNoticeDescription"),
        });
      },
    );
    const unlistenModelDownloadCancelled = listen<string>(
      "model-download-cancelled",
      (event) => {
        notifiedModelDownloadStarts.current.delete(event.payload);
        onDemandModelDownloads.current.delete(event.payload);
      },
    );
    const unlistenModelDownloadComplete = listen<string>(
      "model-download-complete",
      (event) => {
        notifiedModelDownloadStarts.current.delete(event.payload);
        onDemandModelDownloads.current.delete(event.payload);
      },
    );

    const unlistenAuthFailed = listen("connector-auth-failed", () => {
      toast.warning(t("errors.connectorAuthFailedTitle"), { duration: 5000 });
    });

    return () => {
      unlistenRemote.then((unlisten) => unlisten());
      unlistenScreenshot.then((unlisten) => unlisten());
      unlistenTts.then((unlisten) => unlisten());
      unlistenTtsHistory.then((unlisten) => unlisten());
      unlistenTtsBackground.then((unlisten) => unlisten());
      unlistenVoiceCommand.then((unlisten) => unlisten());
      unlistenRecording();
      unlistenPaste.then((unlisten) => unlisten());
      unlistenRepaste.then((unlisten) => unlisten());
      needLiveSnapshot = false;
      unlistenLiveWindow.then((unlisten) => unlisten());
      unlistenRecordingBlockedByDownload.then((unlisten) => unlisten());
      unlistenRecordingBlockedByDetector.then((unlisten) => unlisten());
      unlistenOpenModelDownloads();
      unlistenOpenElevenLabsSettings();
      unlistenOpenSettingsSection();
      unlistenModelState.then((unlisten) => unlisten());
      unlistenModelLoadSettingsRestored.then((unlisten) => unlisten());
      unlistenModelDownloadFailed.then((unlisten) => unlisten());
      unlistenOnDemandModelDownload.then((unlisten) => unlisten());
      unlistenModelDownloadProgress.then((unlisten) => unlisten());
      unlistenModelDownloadCancelled.then((unlisten) => unlisten());
      unlistenModelDownloadComplete.then((unlisten) => unlisten());
      unlistenAuthFailed.then((unlisten) => unlisten());
    };
  }, [setCurrentSection, t]);

  // Keep profile-scoped tray language changes and their settings links in sync.
  useEffect(() => {
    const changed = listen("profile-language-changed", () => { void refreshSettings(); });
    const failed = listen<string>("profile-language-change-failed", (event) => {
      toast.error(t("errors.profileLanguageChangeFailed"), { description: event.payload });
    });
    const configure = listenUiRequest<{ profileId: string; gemini: boolean }>("open-profile-languages", async ({ profileId: id, gemini }) => {
      await refreshSettings();
      writeWindowState(`profile-${id}-language-detection`, true);
      const anchor = getTranscriptionProfileAnchorId(id);
      navigateToSettingsAnchor({
        activateSection: () => setCurrentSection("general"),
        targetId: `profile-${gemini ? "gemini-language" : "language"}-${id}`,
        readyId: anchor,
        expandId: anchor,
        fallbackId: anchor,
      });
    });
    return () => {
      void changed.then(stop => stop());
      void failed.then(stop => stop());
      configure();
    };
  }, [refreshSettings, setCurrentSection, t]);

  // Sync soniox_live_preview_enabled when the active profile changes (e.g. via shortcut)
  useEffect(() => {
    const unlisten = listen("active-profile-changed", async () => {
      try {
        const result = await commands.getAppSettings();
        if (result.status === "ok") {
          const s = result.data as any;
          const id = s?.active_profile_id ?? "default";
          const previewEnabled =
            id === "default"
              ? Boolean(s?.preview_output_only_enabled ?? false)
              : Boolean(
                  (s?.transcription_profiles ?? []).find(
                    (p: any) => p.id === id,
                  )?.preview_output_only_enabled ?? false,
                );
          await commands.changeSonioxLivePreviewEnabledSetting(previewEnabled);
        }
      } catch (e) {
        console.error("Failed to sync preview setting after profile change", e);
      }
      refreshSettings();
    });
    return () => {
      unlisten.then((u) => u());
    };
  }, [refreshSettings]);

  useEffect(() => {
    const unlisten = listen("audio-input-state-changed", async () => {
      await Promise.all([refreshSettings(), refreshAudioDevices()]);
    });

    return () => {
      unlisten.then((u) => u());
    };
  }, [refreshAudioDevices, refreshSettings]);

  // The section family colours everything, including menus and dialogs that are
  // portalled to <body>, so it lives on the root element.
  useLayoutEffect(() => {
    document.documentElement.dataset.family = showOnboarding
      ? "voice"
      : SECTION_STAGE[currentSection].family;
  }, [currentSection, showOnboarding]);

  const checkOnboardingStatus = async () => {
    try {
      const currentPlatform = type();
      const [settingsResult, modelResult] = await Promise.all([
        commands.getAppSettings(),
        commands.hasAnyModelsAvailable(),
      ]);

      if (
        settingsResult.status === "ok" &&
        Boolean((settingsResult.data as any).first_start_wizard_skipped)
      ) {
        clearOnboardingProgress();
        setOnboardingStartsWithPermissions(false);
        setShowOnboarding(false);
        return;
      }

      const resumingOnboarding = readOnboardingProgress() !== null;
      if (!resumingOnboarding && settingsResult.status === "ok") {
        const provider = String(settingsResult.data.transcription_provider);
        if (
          provider === "remote_openai_compatible" ||
          provider === "remote_soniox" ||
          provider === "remote_deepgram"
        ) {
          setOnboardingStartsWithPermissions(false);
          setShowOnboarding(false);
          return;
        }
      }

      if (!resumingOnboarding && modelResult.status === "ok" && modelResult.data) {
        setOnboardingStartsWithPermissions(false);
        setShowOnboarding(false);
        return;
      }

      // A denied microphone no longer forces the wizard: the app works
      // without recording, and MicrophoneAccessNotice reminds the user in
      // Speech / Microphone settings. It only puts the permission step first
      // when the wizard is shown anyway.
      let windowsMicPermissionDenied = false;

      if (currentPlatform === "windows") {
        try {
          const permissionStatus =
            await invoke<WindowsMicrophonePermissionStatus>(
              "get_windows_microphone_permission_status",
            );
          windowsMicPermissionDenied =
            permissionStatus.supported &&
            permissionStatus.overall_access === "denied";
        } catch (permissionError) {
          console.warn(
            "Failed to check Windows microphone permissions:",
            permissionError,
          );
        }
      }

      setOnboardingStartsWithPermissions(windowsMicPermissionDenied);
      setShowOnboarding(true);
    } catch (error) {
      console.error("Failed to check onboarding status:", error);
      setOnboardingStartsWithPermissions(false);
      setShowOnboarding(true);
    }
  };

  const handleModelSelected = () => {
    // Transition to main app - user has started a download
    setOnboardingFromDebug(false);
    setOnboardingStartsWithPermissions(false);
    setShowOnboarding(false);
  };

  const handleRemoteSelected = () => {
    setOnboardingFromDebug(false);
    setOnboardingStartsWithPermissions(false);
    setShowOnboarding(false);
    setCurrentSection("general");
    refreshSettings();
  };

  const handleSkipFirstStartWizard = async (
    section: SidebarSection = "general",
  ) => {
    try {
      await invoke("change_first_start_wizard_skipped_setting", {
        skipped: true,
      });
      if (!onboardingFromDebug) clearOnboardingProgress();
      setOnboardingFromDebug(false);
      setOnboardingStartsWithPermissions(false);
      setCurrentSection(section);
      setShowOnboarding(false);
      await refreshSettings();
    } catch (error) {
      console.error("Failed to skip the first-start wizard:", error);
      toast.error(
        t(
          "onboarding.errors.skipWizard",
          "Could not skip the wizard. Please try again.",
        ),
      );
    }
  };

  const handlePermissionResolved = () => {
    setOnboardingStartsWithPermissions(false);
  };

  if (showOnboarding) {
    return (
      <Onboarding
        onModelSelected={handleModelSelected}
        onRemoteSelected={handleRemoteSelected}
        onSkipWizard={handleSkipFirstStartWizard}
        showFullCatalog={onboardingFromDebug}
        startWithPermissionStep={onboardingStartsWithPermissions}
        onPermissionResolved={handlePermissionResolved}
      />
    );
  }

  return (
    <div className={`h-screen flex flex-col overflow-hidden bg-(--well,#121212) ${isWorkspace ? "relay-shell" : ""}`}>
      {/* Main content area that takes remaining space */}
      <div className="min-h-0 flex-1 flex overflow-hidden">
        <Sidebar
          activeSection={currentSection}
          onSectionChange={setCurrentSection}
          onSearchHelp={openHelpSearch}
        />
        <div className={isWorkspace ? "relay-main min-w-0 min-h-0 flex-1 flex flex-col" : "contents"}>
        {isWorkspace && (
          <WorkspaceBar title={t(SECTIONS_CONFIG[currentSection].labelKey)} />
        )}
        {/* Scrollable content area */}
        <div className="scroll-fade min-h-0 flex-1 flex flex-col overflow-hidden bg-gradient-to-br from-[#121212] via-[#161616] to-[#0f0f0f] multi:bg-(--ground) multi:bg-none">
          <div
            data-settings-viewport
            ref={settingsScrollRef}
            className="scroll-fade__viewport min-h-0 flex-1 overflow-y-auto"
            onScroll={(event) => {
              if (pendingScrollRestore.current !== null) return;
              settingsScrollPositions.current[currentSection] = event.currentTarget.scrollTop;
            }}
            onWheel={cancelPendingScrollRestore}
            onPointerDown={cancelPendingScrollRestore}
            onTouchStart={cancelPendingScrollRestore}
            onKeyDown={cancelPendingScrollRestore}
          >
            {isMulticolor && <SectionStage section={currentSection} />}
            <div className={`flex flex-col items-center p-6 gap-5 max-w-3xl mx-auto min-h-full ${isWorkspace ? "relay-content" : ""}`}>
              <AccessibilityPermissions />
              {!isMulticolor && <QuickHelp activeSection={currentSection} />}
              <StageTitleContext.Provider
                value={
                  isMulticolor
                    ? t(SECTIONS_CONFIG[currentSection].labelKey)
                    : null
                }
              >
                {renderSettingsContent(currentSection)}
              </StageTitleContext.Provider>
            </div>
          </div>
        </div>
        </div>
      </div>
      {missingModelDialog && (
        <MissingModelDialog
          missingModel={missingModelDialog.missing_model}
          replacementModel={missingModelDialog.replacement_model}
          onConfirm={(alwaysSwitch) => {
            if (alwaysSwitch) void commands.setAutoSwitchUnavailableModel(true);
            setMissingModelDialog(null);
          }}
        />
      )}
      {/* Fixed footer at bottom */}
      <Footer />
      {/* Hotkey sidebar on the right edge */}
      <HotkeySidebar />
    </div>
  );
}

export default App;
