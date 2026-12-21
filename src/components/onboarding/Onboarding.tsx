import { AppLanguageSelector } from "../settings/AppLanguageSelector";
import React, { useState, useEffect, useRef, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { type } from "@tauri-apps/plugin-os";
import { ArrowLeft, ArrowRight, Sparkles } from "lucide-react";
import { commands, type DownloadProgress, type ModelInfo } from "@/bindings";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  beginModelDownloadActivationIntent,
  cancelModelDownloadActivationIntent,
  consumeModelDownloadAutoActivation,
  invalidateModelDownloadActivationIntent,
  prepareModelDownloadAutoActivation,
} from "@/lib/modelDownloadActivation";
import ModelCard from "./ModelCard";
import HandyTextLogo from "../icons/HandyTextLogo";
import { useIsWorkspace } from "@/lib/uiTheme";
import { WorkspaceBar } from "../workspace/WorkspaceBar";
import { RemoteSttWizard } from "./RemoteSttWizard";
import AccessibilityOnboarding from "./AccessibilityOnboarding";
import MacPermissionsOnboarding from "./MacPermissionsOnboarding";
import { clearOnboardingProgress, readOnboardingProgress, resolveOnboardingProgress, saveOnboardingProgress } from "./onboardingProgress";
import { HandyShortcut } from "../settings/HandyShortcut";
import { MicrophoneSelector } from "../settings/MicrophoneSelector";
import { AiAssistTip } from "../shared/AiAssistTip";
import { useSettingsStore } from "@/stores/settingsStore";
import { getShortcutGuideMode } from "./shortcutGuide";
import { MODEL_CAPABILITY_LANGUAGES } from "@/lib/constants/languages";
import { readModelLanguagePreference, saveModelLanguagePreference, suggestedModelLanguages } from "./modelLanguages";
import { languageIdentity } from "@handy-computer/models";
import { recommendedModels } from "./modelRecommendations";
import { isSlowLocalDictation } from "./practiceTiming";
import { cancelModelDownloadAndWaitForWorker } from "./cancelModelDownload";

type WelcomeVariant = "local" | "remote";
type OnboardingMode = "permissions" | "select" | "local" | "welcome";
type DownloadAttempt = {
  dispatched: boolean;
  finished: boolean;
  cancelRequested: boolean;
  completion: Promise<Awaited<ReturnType<typeof commands.downloadModel>>> | null;
};

const readActiveProfileId = async () => {
  const result = await commands.getAppSettings();
  if (result.status === "error") throw result.error;
  return result.data.active_profile_id ?? "default";
};

const activateLocalModel = (modelId: string, profileId: string) =>
  profileId === "default"
    ? commands.setActiveModel(modelId)
    : commands.changeActiveProfileSttModelSelectionOverride({
        provider: "local", model_id: modelId, provider_preset: "",
      });

const ModelDownloadStatus = ({ modelId }: { modelId: string }) => {
  const { t } = useTranslation();
  const [percent, setPercent] = useState<number>();
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<DownloadProgress>("model-download-progress", ({ payload }) => {
      if (!active || payload.model_id !== modelId) return;
      setPercent(payload.total > 0
        ? Math.max(0, Math.min(100, Math.floor(payload.percentage)))
        : undefined);
    }).then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    }).catch((error) => console.warn("Could not listen for model download progress", error));
    return () => { active = false; unlisten?.(); };
  }, [modelId]);

  return (
    <label className="flex w-full max-w-sm flex-col gap-2">
      <span>{t("onboarding.welcome.modelDownloading")}{percent !== undefined && ` ${percent}%`}</span>
      <progress className="h-2 w-full accent-(--accent,#ff4d8d)" max={100} value={percent} />
    </label>
  );
};

interface OnboardingProps {
  onModelSelected: () => void;
  onRemoteSelected: () => void;
  /** Leaves the wizard; opens the given main-app section (General by default). */
  onSkipWizard: (section?: "models") => Promise<void>;
  showFullCatalog?: boolean;
  startWithPermissionStep?: boolean;
  onPermissionResolved?: () => void;
}

const Onboarding: React.FC<OnboardingProps> = ({
  onModelSelected,
  onRemoteSelected,
  onSkipWizard,
  showFullCatalog = false,
  startWithPermissionStep = false,
  onPermissionResolved,
}) => {
  const { t } = useTranslation();
  const settings = useSettingsStore((state) => state.settings);
  const refreshSettings = useSettingsStore((state) => state.refreshSettings);
  const refreshAudioDevices = useSettingsStore((state) => state.refreshAudioDevices);
  const setTranscriptionProvider = useSettingsStore((state) => state.setTranscriptionProvider);
  const shortcutMode = getShortcutGuideMode(settings);
  const isWindows = type() === "windows";
  const isMacOS = type() === "macos";
  const isWorkspace = useIsWorkspace();
  const [savedProgress] = useState(() => showFullCatalog ? null : readOnboardingProgress());
  const needsPermissions = (startWithPermissionStep && isWindows) || isMacOS;
  const initialProgress = resolveOnboardingProgress(savedProgress, needsPermissions);
  const [availableModels, setAvailableModels] = useState<ModelInfo[]>([]);
  const [downloading, setDownloading] = useState(false);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [activationSkipped, setActivationSkipped] = useState(false);
  const downloadAttempt = useRef<DownloadAttempt | null>(null);
  const [downloadingModelId, setDownloadingModelId] = useState<string | null>(
    null,
  );
  const [error, setError] = useState<string | null>(null);
  const [silentMicrophone, setSilentMicrophone] = useState(false);
  const [slowLocalModel, setSlowLocalModel] = useState(false);
  const [mode, setMode] = useState<OnboardingMode>(
    initialProgress.mode,
  );
  const [selectedModelId, setSelectedModelId] = useState<string | null>(savedProgress?.step === "local" ? savedProgress.modelId : null);
  const [welcomeVariant, setWelcomeVariant] = useState<WelcomeVariant>(initialProgress.welcomeVariant);
  const [showRemoteWizard, setShowRemoteWizard] = useState(initialProgress.showRemoteWizard);
  const [isSkipping, setIsSkipping] = useState(false);
  const [selectingLocal, setSelectingLocal] = useState(false);
  const [storedModelLanguages] = useState(readModelLanguagePreference);
  const [modelLanguages, setModelLanguages] = useState<string[]>(() =>
    storedModelLanguages ?? suggestedModelLanguages(typeof navigator === "undefined" ? [] : navigator.languages),
  );
  const modelLanguagesEdited = useRef(storedModelLanguages !== null);
  const changeModelLanguages = (next: string[]) => {
    modelLanguagesEdited.current = true;
    setModelLanguages(next);
    saveModelLanguagePreference(next);
  };
  const recommendations = useMemo(() => recommendedModels(availableModels, modelLanguages), [availableModels, modelLanguages]);

  useEffect(() => {
    if (mode !== "welcome") return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<{ timestampMs: number }>("microphone-digital-silence", ({ payload }) => {
      const age = Date.now() - payload.timestampMs;
      if (active && age >= 0 && age < 2000 && document.activeElement?.id === "onboarding-practice") {
        setSilentMicrophone(true);
      }
    }).then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    }).catch((error) => console.warn("Could not listen for microphone diagnostics", error));
    return () => { active = false; unlisten?.(); };
  }, [mode]);

  useEffect(() => {
    if (silentMicrophone) void refreshAudioDevices();
  }, [silentMicrophone, refreshAudioDevices]);

  useEffect(() => {
    if (mode !== "welcome") return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<{ timestampMs: number; audioSeconds: number; waitSeconds: number }>("local-dictation-timing", ({ payload }) => {
      const age = Date.now() - payload.timestampMs;
      if (active && age >= 0 && age < 2000 && document.activeElement?.id === "onboarding-practice") {
        setSlowLocalModel(isSlowLocalDictation(payload.audioSeconds, payload.waitSeconds));
      }
    }).then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    }).catch((error) => console.warn("Could not listen for local dictation timing", error));
    return () => { active = false; unlisten?.(); };
  }, [mode]);

  useEffect(() => {
    let active = true;
    void invoke<string[]>("get_system_preferred_languages").then((locales) => {
      const suggestions = suggestedModelLanguages(locales);
      if (active && !modelLanguagesEdited.current && suggestions.length > 0) setModelLanguages(suggestions);
    }).catch((error) => console.warn("Could not read system language suggestions", error));
    return () => { active = false; };
  }, []);

  useEffect(() => {
    if (showFullCatalog || mode === "permissions") return;
    if (showRemoteWizard) saveOnboardingProgress({ step: "remote" });
    else if (mode === "welcome" && welcomeVariant === "remote") saveOnboardingProgress({ step: "remote_ready" });
    else if (mode === "local" || mode === "welcome") saveOnboardingProgress({ step: "local", modelId: selectedModelId });
    else saveOnboardingProgress({ step: "select" });
  }, [mode, showFullCatalog, showRemoteWizard, welcomeVariant, selectedModelId]);

  useEffect(() => {
    loadModels();
  }, [showFullCatalog]);

  useEffect(() => {
    if (!isWindows) return;
    if (startWithPermissionStep && isWindows) {
      setMode("permissions");
    } else if (mode === "permissions") {
      setMode("select");
    }
  }, [isWindows, mode, startWithPermissionStep]);

  const loadModels = async () => {
    try {
      const result = await commands.getAvailableModels();
      if (result.status === "ok") {
        // First-run onboarding shows only downloadable models.
        // Debug re-run mode shows the full catalog.
        setAvailableModels(
          showFullCatalog
            ? result.data
            : result.data.filter((m) => !m.is_downloaded || m.id === selectedModelId),
        );
      } else {
        setError(t("onboarding.errors.loadModels"));
      }
    } catch (err) {
      console.error("Failed to load models:", err);
      setError(t("onboarding.errors.loadModels"));
    }
  };

  const handleModelSelection = async (model: ModelInfo) => {
    setSelectedModelId(model.id);
    setActivationSkipped(false);
    setError(null);
    if (model.is_downloaded) {
      setSelectingLocal(true);
      try {
        invalidateModelDownloadActivationIntent();
        const profileId = await readActiveProfileId();
        const result = await activateLocalModel(model.id, profileId);
        if (result.status === "ok") {
          await refreshSettings();
          setWelcomeVariant("local");
          setMode("welcome");
          return;
        }
        setError(t("onboarding.errors.selectModel", { error: result.error }));
      } catch (err) {
        setError(t("onboarding.errors.selectModel", { error: String(err) }));
      } finally {
        setSelectingLocal(false);
      }
      return;
    }

    const attempt: DownloadAttempt = {
      dispatched: false,
      finished: false,
      cancelRequested: false,
      completion: null,
    };
    downloadAttempt.current = attempt;
    setDownloading(true);
    setCancelRequested(false);
    setDownloadingModelId(model.id);

    // Start download in background, show welcome screen
    setWelcomeVariant("local");
    setMode("welcome");

    try {
      await beginModelDownloadActivationIntent(model.id);
      if (downloadAttempt.current !== attempt) return;
      attempt.dispatched = true;
      attempt.completion = commands.downloadModel(model.id);
      const result = await attempt.completion;
      if (downloadAttempt.current !== attempt) return;
      if (result.status === "error") throw result.error;
      // The worker has finished. Cancellation no longer applies during activation.
      attempt.finished = true;
      setDownloadingModelId(null);
      const models = await commands.getAvailableModels();
      if (downloadAttempt.current !== attempt) return;
      if (models.status === "error") throw models.error;
      const downloaded = models.data.find((candidate) => candidate.id === model.id && candidate.is_downloaded);
      if (!downloaded) {
        cancelModelDownloadActivationIntent(model.id);
        setMode("local");
        return;
      }
      setAvailableModels((current) => current.map((item) => item.id === model.id ? downloaded : item));
      // The footer is not mounted during onboarding. Respect the same activation guards.
      const recording = await commands.isRecording();
      if (downloadAttempt.current !== attempt) return;
      if (recording) {
        cancelModelDownloadActivationIntent(model.id);
        setActivationSkipped(true);
        return;
      }
      const profileId = await readActiveProfileId();
      if (downloadAttempt.current !== attempt) return;
      const activation = await prepareModelDownloadAutoActivation(model.id, profileId);
      if (downloadAttempt.current !== attempt) return;
      if (activation === null || !consumeModelDownloadAutoActivation(model.id, activation)) {
        setActivationSkipped(true);
        return;
      }
      const selected = await activateLocalModel(model.id, profileId);
      if (selected.status === "error") throw selected.error;
      // The user may already be in the main window by the time activation finishes.
      await refreshSettings();
    } catch (err) {
      if (downloadAttempt.current !== attempt) return;
      cancelModelDownloadActivationIntent(model.id);
      console.error("Model setup failed:", err);
      setError(t(attempt.finished ? "onboarding.errors.selectModel" : "onboarding.errors.downloadModel", { error: String(err) }));
      setMode("local");
    } finally {
      if (downloadAttempt.current === attempt) {
        downloadAttempt.current = null;
        setDownloading(false);
        setCancelRequested(false);
        setDownloadingModelId(null);
      }
    }
  };

  const handleCancelDownload = async () => {
    const attempt = downloadAttempt.current;
    if (!downloadingModelId || !attempt || attempt.finished || attempt.cancelRequested) return;

    if (!attempt.dispatched) {
      downloadAttempt.current = null;
      invalidateModelDownloadActivationIntent();
      setDownloading(false);
      setCancelRequested(false);
      setDownloadingModelId(null);
      setSelectedModelId(null);
      setMode("local");
      return;
    }

    attempt.cancelRequested = true;
    setCancelRequested(true);
    try {
      await cancelModelDownloadAndWaitForWorker(
        () => commands.cancelDownload(downloadingModelId),
        attempt.completion ?? Promise.resolve(),
      );
      if (downloadAttempt.current !== attempt || attempt.finished) return;
    } catch (err) {
      if (downloadAttempt.current === attempt && !attempt.finished) {
        attempt.cancelRequested = false;
        setCancelRequested(false);
        setError(String(err));
      }
      return;
    }

    // The backend acknowledges cancellation before its worker has necessarily
    // stopped using the partial file. Keep this attempt active until the
    // original download command settles; its finally block releases the UI.
    await attempt.completion?.then(() => undefined, () => undefined);
  };

  const getRecommendedBadge = (model: ModelInfo): boolean => {
    return recommendations.has(model.id);
  };

  const handleSelectLocal = async () => {
    setSelectingLocal(true);
    try {
      if ((await readActiveProfileId()) === "default") {
        await setTranscriptionProvider("local");
      }
      setMode("local");
    } catch (err) {
      console.error("Failed to select local mode:", err);
      setError(t("onboarding.errors.selectLocal"));
    } finally {
      setSelectingLocal(false);
    }
  };

  const handleSelectRemote = () => {
    // RemoteSttWizard switches providers only when setup is finished.
    setShowRemoteWizard(true);
  };

  const handleRemoteWizardComplete = () => {
    setShowRemoteWizard(false);
    setWelcomeVariant("remote");
    setMode("welcome");
  };

  const handleRemoteWizardClose = () => {
    setShowRemoteWizard(false);
  };

  const handleBackToModeSelect = () => {
    setError(null);
    setMode("select");
  };

  const handlePermissionsComplete = () => {
    onPermissionResolved?.();
    const restored = resolveOnboardingProgress(savedProgress, false);
    setMode(restored.mode);
    setShowRemoteWizard(restored.showRemoteWizard);
  };

  const handleGetStarted = () => {
    if (!showFullCatalog) clearOnboardingProgress();
    if (welcomeVariant === "remote") {
      onRemoteSelected();
    } else {
      onModelSelected();
    }
  };

  const handleSkipWizard = async (section?: "models") => {
    if (isSkipping) return;
    setIsSkipping(true);
    try {
      await onSkipWizard(section);
    } finally {
      setIsSkipping(false);
    }
  };

  const getSubtitle = () => {
    if (mode === "welcome") return null;
    if (mode === "permissions") {
      if (isMacOS) return t("onboarding.macPermissions.subtitle", "Allow microphone and Accessibility access for dictation.");
      return t(
        "onboarding.permissions.subtitle",
        "Windows microphone access is needed before recording can work.",
      );
    }
    if (mode === "select") return t("onboarding.mode.subtitle");
    return t("onboarding.subtitle");
  };

  return (
    <div className="relay-setup h-screen w-full flex flex-col inset-0 bg-gradient-to-br multi:bg-(--ground) from-[#121212] via-[#161616] to-[#0f0f0f] multi:bg-none">
      {/* Kept outside the scrolling area so the exit stays reachable on every step */}
      <div className={`flex w-full shrink-0 px-8 pt-8 ${isWorkspace ? "setup-bar flex-wrap items-center justify-between gap-3" : "justify-center"}`}>
        <button
          type="button"
          onClick={() => void handleSkipWizard()}
          disabled={isSkipping || selectingLocal || showRemoteWizard}
          className="setup-skip group relative inline-flex items-center gap-2 overflow-hidden rounded-full multi:rounded-lg border border-fuchsia-300/40 multi:border-(--line) bg-gradient-to-r multi:bg-(--raised) from-[#ff4d8d] via-[#b14cff] to-[#6d5dfc] px-6 multi:px-5 py-3 multi:py-2.5 text-sm font-semibold multi:font-medium text-white multi:text-(--ink) shadow-[0_0_30px_rgba(177,76,255,0.35)] transition-all multi:transition-colors duration-200 focus-visible:outline-none focus-visible:ring-2 hover:-translate-y-0.5 hover:shadow-[0_0_38px_rgba(255,77,141,0.5)] focus-visible:ring-[#ff8fba] disabled:cursor-wait disabled:opacity-60 multi:focus-visible:ring-(--accent)/60 focus-visible:ring-offset-2 focus-visible:ring-offset-[#121212] multi:hover:border-(--line-strong) multi:hover:bg-(--lifted) multi:bg-none multi:shadow-none multi:hover:translate-y-0 multi:hover:shadow-none"
        >
          <span className="absolute inset-0 translate-x-[-120%] bg-gradient-to-r from-transparent via-white/25 to-transparent transition-transform duration-700 group-hover:translate-x-[120%] multi:hidden" />
          <Sparkles className="relative h-4 w-4 multi:text-(--accent)" aria-hidden="true" />
          <span className="relative">
            {t(
              "onboarding.skipWizard",
              "Skip wizard and open main menu",
            )}
          </span>
          <ArrowRight
            className="relative h-4 w-4 transition-transform group-hover:translate-x-1"
            aria-hidden="true"
          />
        </button>
        {isWorkspace && <WorkspaceBar />}
      </div>

      <div className="flex-1 min-h-0 flex flex-col gap-6 overflow-y-auto p-8 pt-6">
        <div className="flex flex-col items-center gap-3 shrink-0">
          <HandyTextLogo size="lg" />
          {mode === "select" && <AppLanguageSelector grouped />}
          {getSubtitle() && (
            <p className="text-(--ink-3,#a0a0a0) max-w-md font-medium mx-auto text-center">
              {getSubtitle()}
            </p>
          )}
        </div>

        <div className="max-w-[600px] w-full mx-auto text-center flex-1 flex flex-col min-h-0">
          {error && (
            <div className="bg-[#ff453a]/10 border border-[#ff453a]/30 rounded-xl p-4 mb-4 shrink-0 backdrop-blur-sm">
              <p className="text-[#ff453a] text-sm font-medium">{error}</p>
            </div>
          )}

          <div className="flex flex-col gap-4 ">
            {mode === "permissions" ? (
              isMacOS ? (
                <MacPermissionsOnboarding onComplete={handlePermissionsComplete} />
              ) : (
                <AccessibilityOnboarding onComplete={handlePermissionsComplete} />
              )
            ) : mode === "welcome" ? (
              <div className="flex flex-col items-center gap-6 mt-4">
                <h2 className="text-2xl font-bold text-(--ink,#f5f5f5)">
                  {t("onboarding.welcome.title")}
                </h2>

                {/* Status message */}
                <div className="flex w-full justify-center text-(--ink-3,#a0a0a0) text-sm">
                  {welcomeVariant === "remote"
                    ? t("onboarding.welcome.providerReady")
                    : downloadingModelId
                      ? <ModelDownloadStatus key={downloadingModelId} modelId={downloadingModelId} />
                      : downloading
                        ? t("overlay.loadingModel")
                        : activationSkipped
                          ? t("onboarding.welcome.activationSkipped")
                          : t("onboarding.welcome.modelReady", "Your model is ready.")}
                </div>

                {welcomeVariant === "local" && downloadingModelId && (
                  <button
                    className="px-5 py-2 rounded-lg border border-(--line-strong,#4a4a4a) text-(--ink-2,#d0d0d0) text-sm hover:border-(--accent,#ff4d8d) hover:text-white transition-colors"
                    onClick={() => void handleCancelDownload()}
                    disabled={cancelRequested}
                    type="button"
                  >
                    {t("common.cancel")}
                  </button>
                )}

                {/* Shortcut selector */}
                <div className="w-full text-left space-y-2">
                  <p className="text-sm text-(--ink-3,#a0a0a0)">
                    {t("onboarding.welcome.shortcutChoose", "Choose your dictation shortcut:")}
                  </p>
                  <HandyShortcut
                    shortcutId="transcribe"
                    descriptionMode="inline"
                  />
                  {shortcutMode && (
                    <p className="text-sm text-(--ink-2,#d0d0d0)" aria-live="polite">
                      {shortcutMode === "auto"
                        ? t("onboarding.welcome.shortcutAuto", "Tap the shortcut to start and tap again to stop, or hold it while speaking and release to stop.")
                        : shortcutMode === "hold"
                          ? t("onboarding.welcome.shortcutHold", "Hold the shortcut while speaking, then release it to finish.")
                          : t("onboarding.welcome.shortcutToggle", "Press the shortcut to start speaking, then press it again to finish.")}
                    </p>
                  )}
                  {settings?.automatic_app_profiles_enabled && (
                    <p className="text-xs text-(--ink-3,#a0a0a0)">{t("onboarding.welcome.shortcutProfiles", "Other application profiles may use a different shortcut mode.")}</p>
                  )}
                </div>

                <div className="w-full text-left space-y-2">
                  <label htmlFor="onboarding-practice" className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t("onboarding.welcome.practiceTitle", "Try dictation here")}
                  </label>
                  <p className="text-sm text-(--ink-3,#a0a0a0)">
                    {downloading
                      ? t("onboarding.welcome.practiceDownloading", "Once the model finishes downloading, click the field and try your shortcut. You can also continue now.")
                      : t("onboarding.welcome.practiceHint", "Click the field, use your shortcut, and say a few words. This step is optional.")}
                  </p>
                  <textarea
                    id="onboarding-practice"
                    rows={3}
                    onFocus={() => { setSilentMicrophone(false); setSlowLocalModel(false); }}
                    onChange={() => setSilentMicrophone(false)}
                    className="w-full resize-y rounded-lg border border-(--line-strong,#4a4a4a) bg-(--raised,#202020) p-3 text-sm text-(--ink,#f5f5f5) focus:border-(--accent,#ff4d8d) focus:outline-none"
                    placeholder={t("onboarding.welcome.practicePlaceholder", "Your words can appear here…")}
                  />
                  {silentMicrophone && (
                    <div className="space-y-2">
                      <p role="status" className="text-sm text-amber-300">
                        {t("onboarding.welcome.silentMicrophone", "The microphone sent silence. Check its mute switch, selected device, and input channel.")}
                      </p>
                      <MicrophoneSelector />
                    </div>
                  )}
                  {slowLocalModel && (
                    <p role="status" className="text-sm text-amber-300">
                      {t("onboarding.welcome.slowLocalModel", "This local model took a while to transcribe. After setup, consider a faster local model.")}
                    </p>
                  )}
                  <p className="text-xs text-(--ink-3,#a0a0a0)">
                    {t("onboarding.welcome.practiceOutput", "The result follows your current output settings; preview-only or clipboard modes may show it elsewhere.")}
                  </p>
                </div>

                {/* Settings note */}
                <p className="text-xs text-(--ink-4,#6b6b6b) max-w-md">
                  {t("onboarding.welcome.settingsNote")}
                </p>

                {/* Get Started button */}
                <button
                  className="px-8 py-3 rounded-xl bg-(--accent-fill,#ff4d8d) hover:bg-(--accent-fill-hover,#ff3377) text-white font-semibold transition-colors multi:text-(--on-fill)"
                  onClick={handleGetStarted}
                >
                  {t("onboarding.welcome.getStarted")}
                </button>
              </div>
            ) : mode === "select" ? (
              <div className="flex flex-col gap-4">
                <button
                  className="glass-panel-interactive flex justify-between items-center gap-4 rounded-xl p-5 text-left group"
                  onClick={handleSelectLocal}
                  disabled={isSkipping || selectingLocal || showRemoteWizard}
                >
                  <div>
                    <h3 className="text-lg font-semibold text-(--ink,#f5f5f5) group-hover:text-(--accent,#ff4d8d) transition-colors">
                      {t("onboarding.mode.local.title")}
                    </h3>
                    <p className="text-(--ink-3,#a0a0a0) text-sm mt-1">
                      {t("onboarding.mode.local.description")}
                    </p>
                  </div>
                  <div className="w-10 h-10 shrink-0 rounded-full bg-(--accent-fill,#9b5de5) flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity">
                    <svg
                      className="w-5 h-5 text-white"
                      fill="none"
                      stroke="currentColor"
                      viewBox="0 0 24 24"
                    >
                      <path
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        strokeWidth={2}
                        d="M9 5l7 7-7 7"
                      />
                    </svg>
                  </div>
                </button>
                <button
                  className="glass-panel-interactive flex justify-between items-center gap-4 rounded-xl p-5 text-left group"
                  onClick={handleSelectRemote}
                  disabled={isSkipping || selectingLocal || showRemoteWizard}
                >
                  <div>
                    <h3 className="text-lg font-semibold text-(--ink,#f5f5f5) group-hover:text-(--accent,#ff4d8d) transition-colors">
                      {t("onboarding.mode.remote.title")}
                    </h3>
                    <p className="text-(--ink-3,#a0a0a0) text-sm mt-1">
                      {t("onboarding.mode.remote.description")}
                    </p>
                    <p className="text-(--ink-3,#a0a0a0) text-sm mt-1">
                      {t("onboarding.mode.remote.astraRecommendation")}
                    </p>
                  </div>
                  {(
                    <div className="w-10 h-10 shrink-0 rounded-full bg-(--accent-fill,#9b5de5) flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity">
                      <svg
                        className="w-5 h-5 text-white"
                        fill="none"
                        stroke="currentColor"
                        viewBox="0 0 24 24"
                      >
                        <path
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          strokeWidth={2}
                          d="M9 5l7 7-7 7"
                        />
                      </svg>
                    </div>
                  )}
                </button>
                <p className="text-xs text-(--ink-4,#6b6b6b) mt-2">
                  {t("onboarding.mode.changeProviderLater")}
                </p>
                <AiAssistTip className="mt-4 text-left" />
              </div>
            ) : (
              <>
                <button
                  type="button"
                  onClick={handleBackToModeSelect}
                  disabled={downloading || selectingLocal || isSkipping}
                  className="self-start inline-flex items-center gap-1 text-sm text-(--ink-3,#a0a0a0) hover:text-white transition-colors disabled:opacity-50 disabled:cursor-not-allowed"
                >
                  <ArrowLeft className="h-4 w-4" aria-hidden="true" />
                  {t("onboarding.mode.back", "Back to Local / Remote choice")}
                </button>
                {savedProgress?.step === "local" && (
                  <p className="text-sm text-(--ink-3,#b8b8b8)">{t("onboarding.resumeLocal", "Choose a model to continue. An interrupted download can be resumed.")}</p>
                )}
                <div className="w-full space-y-2 text-left">
                  <label htmlFor="onboarding-model-language" className="text-sm font-medium text-(--ink,#f5f5f5)">
                    {t("onboarding.modelLanguages.title", "Languages to compare")}
                  </label>
                  <p className="text-xs text-(--ink-3,#a0a0a0)">{t("onboarding.modelLanguages.hint", "Suggestions use your system or interface languages. Add or remove languages to compare models; this does not change your dictation settings.")}</p>
                  <select
                    id="onboarding-model-language"
                    value=""
                    onChange={(event) => {
                      const code = languageIdentity(event.target.value);
                      if (code) {
                        changeModelLanguages(modelLanguages.includes(code) ? modelLanguages : [...modelLanguages, code]);
                      }
                    }}
                    className="w-full rounded-lg border border-(--line-strong,#4a4a4a) bg-(--raised,#202020) p-2 text-sm text-(--ink,#f5f5f5)"
                  >
                    <option value="">{t("onboarding.modelLanguages.add", "Add a language…")}</option>
                    {MODEL_CAPABILITY_LANGUAGES.filter((language) => !modelLanguages.includes(languageIdentity(language.value))).map((language) => (
                      <option key={language.value} value={language.value}>{language.label}</option>
                    ))}
                  </select>
                  <div className="flex flex-wrap gap-2">
                    {modelLanguages.map((code) => (
                      <button key={code} type="button" onClick={() => changeModelLanguages(modelLanguages.filter((item) => item !== code))} className="rounded-full border border-(--line-strong,#4a4a4a) px-3 py-1 text-xs text-(--ink-2,#d0d0d0) hover:border-(--accent,#ff4d8d)" aria-label={t("onboarding.modelLanguages.remove", { defaultValue: "Remove {{language}}", language: MODEL_CAPABILITY_LANGUAGES.find((item) => languageIdentity(item.value) === code)?.label ?? code })}>
                        {MODEL_CAPABILITY_LANGUAGES.find((item) => languageIdentity(item.value) === code)?.label ?? code} ×
                      </button>
                    ))}
                  </div>
                  {modelLanguages.length > 0 && recommendations.size === 0 && (
                    <p className="text-xs text-(--ink-3,#a0a0a0)">{t("onboarding.modelLanguages.noRecommendations", "No measured recommendation is available for all chosen languages. You can still choose from the models below.")}</p>
                  )}
                  {modelLanguages.length > 0 && (
                    <p className="text-xs text-(--ink-3,#a0a0a0)">{t("onboarding.modelLanguages.benchmarkNote", "Grades use FLEURS benchmark data for the catalog's default model files. Real-world accuracy can differ.")}</p>
                  )}
                </div>
                {availableModels
                  .filter((model) => getRecommendedBadge(model))
                  .map((model) => (
                    <ModelCard
                      key={model.id}
                      model={model}
                      variant="featured"
                      recommendationRole={recommendations.get(model.id)}
                      modelLanguages={modelLanguages}
                      disabled={downloading || selectingLocal || isSkipping}
                      onSelect={handleModelSelection}
                    />
                  ))}

                {availableModels
                  .filter((model) => !getRecommendedBadge(model))
                  .sort((a, b) => Number(a.size_mb) - Number(b.size_mb))
                  .map((model) => (
                    <ModelCard
                      key={model.id}
                      model={model}
                      modelLanguages={modelLanguages}
                      disabled={downloading || selectingLocal || isSkipping}
                      onSelect={handleModelSelection}
                    />
                  ))}
              </>
            )}
          </div>
        </div>
      </div>
      {/* Remote STT Configuration Wizard */}
      <RemoteSttWizard
        isOpen={showRemoteWizard}
        onClose={handleRemoteWizardClose}
        onComplete={handleRemoteWizardComplete}
        onSkipWizard={() => void handleSkipWizard()}
        onOpenModels={() => void handleSkipWizard("models")}
        skipDisabled={isSkipping}
      />
    </div>
  );
};

export default Onboarding;
