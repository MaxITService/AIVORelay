import React, { useEffect, useState, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { X, Cloud, ExternalLink, ArrowRight } from "lucide-react";
import { sessionToast as toast } from "@/lib/sessionToast";
import { commands } from "@/bindings";
import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import { Select, type SelectOption } from "../ui/Select";
import { useSettings } from "../../hooks/useSettings";
import {
  remoteSttKeyDraftContext,
  remoteSttKeyDraftMatches,
  remoteSttKeyDraftSaveArgs,
  type RemoteSttKeyDraftContext,
} from "@/lib/remoteSttProfileContext";
import {
  REMOTE_STT_PRESETS,
  type RemoteSttPreset,
} from "../../lib/constants/remoteSttProviders";

interface RemoteSttWizardProps {
  isOpen: boolean;
  onClose: () => void;
  onComplete: () => void;
  /** Leaves the whole first-start wizard without closing this dialog first. */
  onSkipWizard?: () => void;
  /** Leaves the whole first-start wizard and opens the Models section. */
  onOpenModels?: () => void;
  skipDisabled?: boolean;
}

type EngineType = "openai" | "gemini" | "soniox" | "deepgram" | "elevenlabs";
const MORE_PROVIDERS_OPTION = "more-providers";

type GeminiWorkflow = "live" | "recorded";

const getGeminiModel = (
  preset: "vercel" | "google",
  workflow: GeminiWorkflow,
) => {
  if (workflow === "live") {
    return preset === "google"
      ? "gemini-3.5-transcribe-live"
      : "google/gemini-3.5-transcribe-live";
  }
  return REMOTE_STT_PRESETS[preset].defaultModel;
};

const resetConnectionState = (
  setConnectionStatus: React.Dispatch<
    React.SetStateAction<"idle" | "testing" | "success" | "error">
  >,
  setConnectionMessage: React.Dispatch<React.SetStateAction<string | null>>,
) => {
  setConnectionStatus("idle");
  setConnectionMessage(null);
};

export const RemoteSttWizard: React.FC<RemoteSttWizardProps> = ({
  isOpen,
  onClose,
  onComplete,
  onSkipWizard,
  onOpenModels,
  skipDisabled = false,
}) => {
  const { t } = useTranslation();
  const {
    settings,
    updateRemoteSttBaseUrl,
    updateRemoteSttModelId,
    setTranscriptionProvider,
  } = useSettings();

  const [engine, setEngine] = useState<EngineType>("openai");
  // "More providers" dropdown item: shows where to set them up instead of a form.
  const [showMoreProviders, setShowMoreProviders] = useState(false);
  const [geminiWorkflow, setGeminiWorkflow] =
    useState<GeminiWorkflow>("live");
  const [remotePreset, setRemotePreset] = useState<RemoteSttPreset>("groq");
  const [baseUrl, setBaseUrl] = useState<string>(
    REMOTE_STT_PRESETS.groq.baseUrl,
  );
  const [modelId, setModelId] = useState<string>(
    REMOTE_STT_PRESETS.groq.defaultModel,
  );
  const [customBaseUrl, setCustomBaseUrl] = useState("");
  const [customModelId, setCustomModelId] = useState("");
  const [allowInsecureHttp, setAllowInsecureHttp] = useState(false);
  const [apiKey, setApiKey] = useState("");
  const [keyName, setKeyName] = useState("");
  // Provider and server the typed key belongs to. The key is never saved or
  // tested for another one: changing either clears it.
  const [apiKeyContext, setApiKeyContext] =
    useState<RemoteSttKeyDraftContext | null>(null);
  const [apiKeyClearedByContextChange, setApiKeyClearedByContextChange] =
    useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const exitDisabled = skipDisabled || isSaving;
  const [connectionStatus, setConnectionStatus] = useState<
    "idle" | "testing" | "success" | "error"
  >("idle");
  const [connectionMessage, setConnectionMessage] = useState<string | null>(
    null,
  );

  const engineOptions = useMemo<SelectOption[]>(
    () => [
      {
        value: "openai",
        label: t("onboarding.remoteSttWizard.engineOptions.openai"),
      },
      {
        value: "gemini",
        label: t("onboarding.remoteSttWizard.engineOptions.gemini", "Gemini"),
      },
      {
        value: "elevenlabs",
        label: t(
          "onboarding.remoteSttWizard.engineOptions.elevenlabs",
          "ElevenLabs Scribe v3 Live",
        ),
      },
      {
        value: "soniox",
        label: t("onboarding.remoteSttWizard.engineOptions.soniox"),
      },
      {
        value: "deepgram",
        label: t("onboarding.remoteSttWizard.engineOptions.deepgram"),
      },
      ...(onOpenModels
        ? [
            {
              value: MORE_PROVIDERS_OPTION,
              label: t(
                "onboarding.remoteSttWizard.engineOptions.moreProviders",
                "More providers available in the app interface",
              ),
            },
          ]
        : []),
    ],
    [t, onOpenModels],
  );

  const isSoniox = engine === "soniox";
  const isDeepgram = engine === "deepgram";
  const isGemini = engine === "gemini";
  const isElevenLabs = engine === "elevenlabs";
  const savesApiKeyWithoutTest = isSoniox || isDeepgram || isElevenLabs;
  const isCustomRemotePreset = remotePreset === "custom";
  const hasRequiredRemoteUrl =
    isSoniox || isDeepgram || !isCustomRemotePreset || baseUrl.trim().length > 0;

  useEffect(() => {
    if (!apiKeyContext || isSoniox || isDeepgram) {
      return;
    }
    if (!remoteSttKeyDraftMatches(apiKeyContext, remotePreset, baseUrl)) {
      setApiKey("");
      setKeyName("");
      setApiKeyContext(null);
      setApiKeyClearedByContextChange(true);
    }
  }, [apiKeyContext, remotePreset, baseUrl, isSoniox, isDeepgram]);

  const clearApiKeyDraft = () => {
    setApiKey("");
    setKeyName("");
    setApiKeyContext(null);
    setApiKeyClearedByContextChange(false);
  };

  /** Context arguments for saving the typed key, or null after a change. */
  const apiKeySaveArgsOrError = () => {
    const args = remoteSttKeyDraftSaveArgs(apiKeyContext, remotePreset, baseUrl);
    if (!args) {
      throw new Error(
        t(
          "onboarding.remoteSttWizard.apiKeyContextChanged",
          "The provider or server changed after the API key was entered, so the key was not saved. Enter the key for the server now selected.",
        ),
      );
    }
    return args;
  };

  if (!isOpen) return null;

  const configureRemotePreset = (
    preset: RemoteSttPreset,
    nextModel: string,
  ) => {
    setRemotePreset(preset);
    setAllowInsecureHttp(false);
    setBaseUrl(REMOTE_STT_PRESETS[preset].baseUrl);
    setModelId(nextModel);
    resetConnectionState(setConnectionStatus, setConnectionMessage);
  };

  const handleEngineChange = (value: EngineType) => {
    setEngine(value);
    clearApiKeyDraft();
    if (value === "gemini") {
      configureRemotePreset(
        "vercel",
        getGeminiModel("vercel", geminiWorkflow),
      );
    } else if (value === "elevenlabs") {
      configureRemotePreset(
        "elevenlabs",
        REMOTE_STT_PRESETS.elevenlabs.defaultModel,
      );
    } else if (value === "openai") {
      configureRemotePreset(
        "groq",
        REMOTE_STT_PRESETS.groq.defaultModel,
      );
    } else {
      resetConnectionState(setConnectionStatus, setConnectionMessage);
    }
  };

  const saveWizardKey = (context: { providerPreset: string; baseUrl: string }) =>
    invoke("remote_stt_set_api_key", {
      apiKey: apiKey.trim(),
      keyName: keyName.trim() || null,
      providerPreset: context.providerPreset,
      baseUrl: context.baseUrl,
    });

  const handleSaveAndTest = async () => {
    if (!apiKey.trim()) return;
    if (!isSoniox && !isDeepgram && !baseUrl.trim()) return;

    setIsLoading(true);
    setIsSaving(true);
    setConnectionStatus("testing");
    setConnectionMessage(null);

    try {
      if (isSoniox || isDeepgram) {
        await saveWizardKey({ providerPreset: isSoniox ? "soniox" : "deepgram", baseUrl: "" });
        setConnectionStatus("success");
        setConnectionMessage(
          t("onboarding.remoteSttWizard.apiKeySaved", "API key saved."),
        );
      } else {
        await invoke("change_remote_stt_provider_preset_setting", {
          preset: remotePreset,
        });
        if (!isGemini && !isElevenLabs) {
          await invoke("change_remote_stt_allow_insecure_http_setting", {
            enabled: allowInsecureHttp,
          });
        }

        const keyContext = apiKeySaveArgsOrError();

        if (isCustomRemotePreset) {
          await updateRemoteSttBaseUrl(baseUrl.trim());
        }

        // Save model ID
        await updateRemoteSttModelId(modelId.trim());

        // Save API key for the provider and server it was typed for.
        await saveWizardKey(keyContext);

        if (isElevenLabs) {
          setConnectionStatus("success");
          setConnectionMessage(
            t("onboarding.remoteSttWizard.apiKeySaved", "API key saved."),
          );
        } else {
          // Test OpenAI-compatible and Gemini connections. ElevenLabs does not
          // expose a lightweight connection test in the wizard, so its key is saved only.
          // The remaining network check is read-only. Allow leaving while it runs.
          setIsSaving(false);
          const testResult = await commands.remoteSttTestConnection(
            keyContext.providerPreset,
            baseUrl.trim(),
          );
          if (testResult.status === "ok") {
            setConnectionStatus("success");
            setConnectionMessage(
              t("onboarding.remoteSttWizard.connectionSuccess"),
            );
          } else {
            setConnectionStatus("error");
            setConnectionMessage(
              t("onboarding.remoteSttWizard.connectionFailed", {
                error: testResult.error,
              }),
            );
          }
        }
      }
    } catch (error) {
      setConnectionStatus("error");
      setConnectionMessage(String(error));
      toast.error(String(error));
    } finally {
      setIsSaving(false);
      setIsLoading(false);
    }
  };

  const handleFinish = async () => {
    if (!hasRequiredRemoteUrl) {
      const message = t(
        "onboarding.remoteSttWizard.baseUrlRequired",
        "Enter a base URL before finishing setup.",
      );
      setConnectionStatus("error");
      setConnectionMessage(message);
      toast.error(message);
      return;
    }

    setIsSaving(true);
    setIsLoading(true);
    // If not tested yet, save settings first
    if (connectionStatus !== "success" && apiKey.trim()) {
      try {
        if (isSoniox || isDeepgram) {
          await saveWizardKey({ providerPreset: isSoniox ? "soniox" : "deepgram", baseUrl: "" });
        } else if (baseUrl.trim() || !isCustomRemotePreset) {
          const keyContext = apiKeySaveArgsOrError();
          await invoke("change_remote_stt_provider_preset_setting", {
            preset: remotePreset,
          });
          if (!isGemini && !isElevenLabs) {
            await invoke("change_remote_stt_allow_insecure_http_setting", {
              enabled: allowInsecureHttp,
            });
          }
          if (isCustomRemotePreset) {
            await updateRemoteSttBaseUrl(baseUrl.trim());
          }
          // Save model ID
          await updateRemoteSttModelId(modelId.trim());
          // Save API key for the provider and server it was typed for.
          await saveWizardKey(keyContext);
        }
      } catch (error) {
        toast.error(String(error));
        setConnectionStatus("error");
        setConnectionMessage(String(error));
        setIsSaving(false);
        setIsLoading(false);
        return;
      }
    }

    // Set the transcription provider based on engine selection
    try {
      await setTranscriptionProvider(
        isSoniox
          ? "remote_soniox"
          : isDeepgram
            ? "remote_deepgram"
            : "remote_openai_compatible",
      );
    } catch (error) {
      toast.error(String(error));
      return;
    } finally {
      setIsSaving(false);
      setIsLoading(false);
    }

    onComplete();
  };

  const canSave =
    !skipDisabled && !showMoreProviders && apiKey.trim().length > 0 &&
    hasRequiredRemoteUrl && (isSoniox || isDeepgram || modelId.trim().length > 0);

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto py-4"
      onClick={exitDisabled ? undefined : onClose}
    >
      {/* Backdrop */}
      <div className="fixed inset-0 bg-black/50" />

      {/* Modal */}
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="remote-wizard-title"
        className="relative z-10 w-full max-w-lg mx-4 my-auto bg-gradient-to-br from-[#1e1e1e] via-[#222222] to-[#1a1a1a] border border-purple-500/30 rounded-2xl shadow-2xl animate-in fade-in zoom-in-95 duration-200"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Close button */}
        <button
          autoFocus
          aria-label={t("common.close")}
          disabled={exitDisabled}
          onClick={onClose}
          className="absolute top-4 right-4 p-1.5 rounded-md text-text/60 hover:text-text hover:bg-mid-gray/20 transition-colors"
        >
          <X className="w-5 h-5" />
        </button>

        {/* Header */}
        <div className="p-6 pb-4 border-b border-mid-gray/20">
          <div className="flex items-center gap-3">
            <div className="p-2.5 rounded-xl bg-purple-500/20">
              <Cloud className="w-6 h-6 text-purple-400" />
            </div>
            <div>
              <h2 id="remote-wizard-title" className="text-xl font-semibold text-text">
                {t("onboarding.remoteSttWizard.title")}
              </h2>
              <p className="text-sm text-mid-gray mt-0.5">
                {t("onboarding.remoteSttWizard.subtitle")}
              </p>
            </div>
          </div>
        </div>

        {/* Content */}
        <div className="p-6 space-y-5">
          {/* Engine selector */}
          <div className="space-y-2">
            <label className="text-sm font-medium text-text/80">
              {t("onboarding.remoteSttWizard.engineLabel")}
            </label>
            <Select
              value={showMoreProviders ? MORE_PROVIDERS_OPTION : engine}
              disabled={isLoading}
              options={engineOptions}
              onChange={(value) => {
                if (!value) return;
                setShowMoreProviders(value === MORE_PROVIDERS_OPTION);
                if (value !== MORE_PROVIDERS_OPTION) {
                  handleEngineChange(value as EngineType);
                }
              }}
              isClearable={false}
            />
            <p className="rounded-lg border border-cyan-500/30 bg-cyan-500/10 px-3 py-2 text-xs text-cyan-100">
              {t("onboarding.remoteSttWizard.benchmarkHint")}{" "}
              <a
                href="https://benchmarks.cekura.ai/stt"
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 font-medium text-cyan-300 hover:text-cyan-200 transition-colors"
              >
                {t("onboarding.remoteSttWizard.benchmarkLink")}
                <ExternalLink className="w-3 h-3" />
              </a>
            </p>
            {onOpenModels && !showMoreProviders && (
              <p className="rounded-lg border border-yellow-500/30 bg-yellow-500/10 px-3 py-2 text-xs text-yellow-400">
                {t("onboarding.remoteSttWizard.moreProvidersHint")}{" "}
                <button
                  type="button"
                  onClick={onOpenModels}
                  disabled={exitDisabled}
                  className="inline-flex items-center gap-1 font-medium text-cyan-300 hover:text-cyan-200 hover:underline underline-offset-4 transition-colors disabled:cursor-wait disabled:opacity-60"
                >
                  {t("onboarding.remoteSttWizard.moreProvidersLink")}
                  <ArrowRight className="w-3 h-3" aria-hidden="true" />
                </button>
              </p>
            )}
          </div>

          {showMoreProviders ? (
            <div className="p-4 bg-purple-500/10 border border-purple-500/30 rounded-xl text-sm space-y-2">
              <p className="text-text/90">
                {t(
                  "onboarding.remoteSttWizard.moreProvidersSteps.intro",
                  "To set up another cloud provider:",
                )}
              </p>
              <ol className="list-decimal pl-5 space-y-1 text-text/80">
                <li>
                  {t(
                    "onboarding.remoteSttWizard.moreProvidersSteps.close",
                    "Close this wizard with the link below. The Models section opens.",
                  )}
                </li>
                <li>
                  {t(
                    "onboarding.remoteSttWizard.moreProvidersSteps.find",
                    "Scroll to the “Remote STT” block.",
                  )}
                </li>
                <li>
                  {t(
                    "onboarding.remoteSttWizard.moreProvidersSteps.choose",
                    "Pick a provider there (for example Reson8 or OpenAI Realtime), click “Choose a Model”, and enter its API key.",
                  )}
                </li>
              </ol>
              <button
                type="button"
                onClick={onOpenModels}
                disabled={exitDisabled}
                className="inline-flex items-center gap-1 font-medium text-cyan-300 hover:underline disabled:opacity-60"
              >
                {t("onboarding.remoteSttWizard.moreProvidersLink")}
                <ArrowRight className="w-3 h-3" aria-hidden="true" />
              </button>
            </div>
          ) : (
          <>
          {/* Info box */}
          {isGemini ? (
            <div className="p-4 bg-fuchsia-500/10 border border-fuchsia-400/30 rounded-xl text-sm space-y-2">
              <p className="text-text/90">
                {t(
                  "onboarding.remoteSttWizard.geminiInfo",
                  "Gemini 3.5 Transcribe supports low-latency live dictation and transcription after recording. Choose a connection route and enter the matching API key.",
                )}
              </p>
              <a
                href={
                  remotePreset === "google"
                    ? "https://aistudio.google.com/app/apikey"
                    : "https://vercel.com/ai-gateway"
                }
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1.5 text-fuchsia-300 hover:text-fuchsia-200 font-medium transition-colors"
              >
                {remotePreset === "google"
                  ? "Google AI Studio"
                  : "Vercel AI Gateway"}
                <ExternalLink className="w-3.5 h-3.5" />
              </a>
            </div>
          ) : isElevenLabs ? (
            <div className="p-4 bg-cyan-500/10 border border-cyan-400/30 rounded-xl text-sm space-y-2">
              <p className="text-text/90">
                {t(
                  "onboarding.remoteSttWizard.elevenlabsInfo",
                  "ElevenLabs Scribe v3 Live (scribe_v3_live) streams interim and finalized speech over WebSocket (plus speaker diarization in Live Monitor) and uses the scribe_v3 HTTP companion for completed recordings and file transcription.",
                )}
              </p>
              <p className="text-text/65 text-xs">
                {t(
                  "onboarding.remoteSttWizard.elevenlabsDetails",
                  "Uses https://api.elevenlabs.io/v1 with an isolated STT key (separate from TTS). Realtime sends Custom Words as keyterm_library; completed recordings and files send them as keyterms (up to 100 terms within ElevenLabs limits) and also apply them locally after transcription. Free-form STT prompts and English translation are not supported.",
                )}
              </p>
              <a
                href="https://elevenlabs.io/app/settings/api-keys"
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1.5 text-cyan-300 hover:text-cyan-200 font-medium transition-colors"
              >
                {t("settings.advanced.remoteStt.elevenlabs.apiKeysLink", "ElevenLabs API Keys")}
                <ExternalLink className="w-3.5 h-3.5" />
              </a>
            </div>
          ) : isSoniox ? (
            <>
              <div className="p-4 bg-purple-500/10 border border-purple-500/30 rounded-xl text-sm space-y-2">
                <p className="text-text/90">
                  {t("onboarding.remoteSttWizard.sonioxInfo")}
                </p>
                <a
                  href="https://soniox.com"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1.5 text-purple-400 hover:text-purple-300 font-medium transition-colors"
                >
                  soniox.com
                  <ExternalLink className="w-3.5 h-3.5" />
                </a>
              </div>
              <div className="p-3 bg-yellow-500/10 border border-yellow-500/30 rounded-lg text-sm text-yellow-400">
                {t("onboarding.remoteSttWizard.sonioxRealtimeWarning")}
              </div>
            </>
          ) : isDeepgram ? (
            <>
              <div className="p-4 bg-purple-500/10 border border-purple-500/30 rounded-xl text-sm space-y-2">
                <p className="text-text/90">
                  {t("onboarding.remoteSttWizard.deepgramInfo")}
                </p>
                <a
                  href="https://console.deepgram.com"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1.5 text-purple-400 hover:text-purple-300 font-medium transition-colors"
                >
                  console.deepgram.com
                  <ExternalLink className="w-3.5 h-3.5" />
                </a>
                <p className="text-text/60 text-xs">
                  {t("onboarding.remoteSttWizard.deepgramRecommendation")}
                </p>
              </div>
              <div className="p-3 bg-yellow-500/10 border border-yellow-500/30 rounded-lg text-sm text-yellow-400">
                {t("onboarding.remoteSttWizard.deepgramRealtimeWarning")}
              </div>
            </>
          ) : (
            <>
              <div className="p-4 bg-purple-500/10 border border-purple-500/30 rounded-xl text-sm space-y-2">
                {remotePreset === "groq" && (
                  <p className="text-text/90">
                    {t("onboarding.remoteSttWizard.recommendation")}
                  </p>
                )}
                {!isCustomRemotePreset && (
                <a
                  href={remotePreset === "openai" ? "https://platform.openai.com/api-keys" : "https://console.groq.com"}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1.5 text-purple-400 hover:text-purple-300 font-medium transition-colors"
                >
                  {remotePreset === "openai" ? "platform.openai.com" : "console.groq.com"}
                  <ExternalLink className="w-3.5 h-3.5" />
                </a>
                )}
                <p className="text-text/60 text-xs">
                  {t("onboarding.remoteSttWizard.freeTier")}
                </p>
              </div>
            </>
          )}

          {/* API Configuration section header */}
          <div className="border-t border-mid-gray/20 pt-4">
            <h3 className="text-sm font-semibold text-text/70 uppercase tracking-wide">
              {t("onboarding.remoteSttWizard.apiConfigHeader")}
            </h3>
          </div>

          {isGemini && (
            <>
              <div className="space-y-2">
                <label className="text-sm font-medium text-text/80">
                  {t(
                    "onboarding.remoteSttWizard.geminiWorkflow.label",
                    "Transcription workflow",
                  )}
                </label>
                <Select
                  value={geminiWorkflow}
                  disabled={isLoading}
                  options={[
                    {
                      value: "live",
                      label: t(
                        "onboarding.remoteSttWizard.geminiWorkflow.options.live",
                        "Live dictation · Recommended",
                      ),
                    },
                    {
                      value: "recorded",
                      label: t(
                        "onboarding.remoteSttWizard.geminiWorkflow.options.recorded",
                        "After recording",
                      ),
                    },
                  ]}
                  onChange={(value) => {
                    if (value !== "live" && value !== "recorded") return;
                    setGeminiWorkflow(value);
                    const preset =
                      remotePreset === "google" ? "google" : "vercel";
                    configureRemotePreset(
                      preset,
                      getGeminiModel(preset, value),
                    );
                  }}
                  isClearable={false}
                />
              </div>
              <div className="space-y-2">
                <label className="text-sm font-medium text-text/80">
                  {t(
                    "onboarding.remoteSttWizard.geminiRoute.label",
                    "Connection route",
                  )}
                </label>
                <Select
                  value={remotePreset === "google" ? "google" : "vercel"}
                  disabled={isLoading}
                  options={[
                    {
                      value: "vercel",
                      label: t(
                        "onboarding.remoteSttWizard.geminiRoute.options.vercel",
                        "Vercel AI Gateway · Recommended",
                      ),
                    },
                    {
                      value: "google",
                      label: t(
                        "onboarding.remoteSttWizard.geminiRoute.options.google",
                        "Google Gemini API · Experimental",
                      ),
                    },
                  ]}
                  onChange={(value) => {
                    if (value !== "vercel" && value !== "google") return;
                    clearApiKeyDraft();
                    configureRemotePreset(
                      value,
                      getGeminiModel(value, geminiWorkflow),
                    );
                  }}
                  isClearable={false}
                />
                <p className="text-xs text-mid-gray">
                  {remotePreset === "google"
                    ? t(
                        "onboarding.remoteSttWizard.geminiRoute.googleWarning",
                        "The direct Google route is experimental and requires a Google Gemini API key with billing configured outside AivoRelay.",
                      )
                    : t(
                        "onboarding.remoteSttWizard.geminiRoute.vercelHint",
                        "Use a dedicated Vercel AI Gateway key and configure a Spend Quota before sending speech.",
                      )}
                </p>
              </div>
            </>
          )}

          {/* OpenAI-specific fields */}
          {!isSoniox && !isDeepgram && !isGemini && !isElevenLabs && (
            <>
              <div className="space-y-2">
                <label className="text-sm font-medium text-text/80">
                  {t("onboarding.remoteSttWizard.providerPreset.label")}
                </label>
                <Select
                  value={remotePreset}
                  disabled={isLoading}
                  options={[
                    {
                      value: "groq",
                      label: t(
                        "onboarding.remoteSttWizard.providerPreset.options.groq",
                      ),
                    },
                    {
                      value: "openai",
                      label: t(
                        "onboarding.remoteSttWizard.providerPreset.options.openai",
                      ),
                    },
                    {
                      value: "custom",
                      label: t(
                        "onboarding.remoteSttWizard.providerPreset.options.custom",
                      ),
                    },
                  ]}
                  onChange={(value) => {
                    if (!value) return;
                    const preset = value as RemoteSttPreset;
                    const previousPreset = remotePreset;
                    const nextCustomBaseUrl =
                      previousPreset === "custom" ? baseUrl : customBaseUrl;
                    const nextCustomModelId =
                      previousPreset === "custom"
                        ? modelId
                        : customModelId || modelId;

                    if (previousPreset === "custom") {
                      setCustomBaseUrl(baseUrl);
                      setCustomModelId(modelId);
                    }

                    setRemotePreset(preset);
                    resetConnectionState(
                      setConnectionStatus,
                      setConnectionMessage,
                    );

                    if (preset !== "custom") {
                      setAllowInsecureHttp(false);
                      setBaseUrl(REMOTE_STT_PRESETS[preset].baseUrl);
                      setModelId(REMOTE_STT_PRESETS[preset].defaultModel);
                    } else {
                      setBaseUrl(nextCustomBaseUrl);
                      setModelId(nextCustomModelId);
                    }
                  }}
                  isClearable={false}
                />
              </div>

              {/* Base URL input */}
              <div className="space-y-2">
                <label htmlFor="wizard-base-url" className="text-sm font-medium text-text/80">
                  {t("onboarding.remoteSttWizard.baseUrl.label")}
                </label>
                <Input
                  id="wizard-base-url"
                  type="text"
                  value={baseUrl}
                  onChange={(e) => {
                    const nextValue = e.target.value;
                    setBaseUrl(nextValue);
                    if (isCustomRemotePreset) {
                      setCustomBaseUrl(nextValue);
                    }
                    resetConnectionState(
                      setConnectionStatus,
                      setConnectionMessage,
                    );
                  }}
                  placeholder="https://…"
                  disabled={isLoading}
                  readOnly={!isCustomRemotePreset}
                />
                <p className="text-xs text-mid-gray">
                  {t("onboarding.remoteSttWizard.baseUrl.hint")}
                </p>
              </div>

              {isCustomRemotePreset ? (
                <div className="space-y-2">
                  <label className="flex items-start gap-3 rounded-lg border border-mid-gray/20 bg-mid-gray/10 p-3 text-sm text-text/90">
                    <input
                      type="checkbox"
                      className="mt-1"
                      checked={allowInsecureHttp}
                      onChange={(event) => {
                        setAllowInsecureHttp(event.target.checked);
                        resetConnectionState(
                          setConnectionStatus,
                          setConnectionMessage,
                        );
                      }}
                      disabled={isLoading}
                    />
                    <span>
                      {t("onboarding.remoteSttWizard.customHttpOverride.label")}
                    </span>
                  </label>
                  {allowInsecureHttp ? (
                    <div className="rounded-lg border border-red-500/40 bg-red-500/10 p-3 text-sm text-red-200">
                      {t("onboarding.remoteSttWizard.customHttpOverride.warning")}
                    </div>
                  ) : null}
                </div>
              ) : null}

              {/* Model ID input */}
              <div className="space-y-2">
                <label htmlFor="wizard-model-id" className="text-sm font-medium text-text/80">
                  {t("onboarding.remoteSttWizard.modelId.label")}
                </label>
                <Input
                  id="wizard-model-id"
                  type="text"
                  value={modelId}
                  required
                  aria-invalid={!modelId.trim()}
                  onChange={(e) => {
                    const nextValue = e.target.value;
                    setModelId(nextValue);
                    if (isCustomRemotePreset) {
                      setCustomModelId(nextValue);
                    }
                    resetConnectionState(
                      setConnectionStatus,
                      setConnectionMessage,
                    );
                  }}
                  placeholder={isCustomRemotePreset ? undefined : REMOTE_STT_PRESETS[remotePreset].defaultModel}
                  disabled={isLoading}
                />
                <p className="text-xs text-mid-gray">
                  {t("onboarding.remoteSttWizard.modelId.hint")}
                </p>
              </div>
            </>
          )}

          <label className="block space-y-2 text-sm text-text/80">
            {t("settings.advanced.remoteStt.apiKey.name")}
            <Input
              value={keyName}
              maxLength={64}
              disabled={isLoading}
              autoComplete="off"
              placeholder={t("settings.advanced.remoteStt.apiKey.automatic")}
              onChange={(event) => {
                setKeyName(event.target.value);
                resetConnectionState(setConnectionStatus, setConnectionMessage);
              }}
            />
          </label>
          {/* API Key input */}
          <div className="space-y-2">
            <label htmlFor="wizard-api-key" className="text-sm font-medium text-text/80">
              {t("onboarding.remoteSttWizard.apiKey.label")}
            </label>
            <Input
              id="wizard-api-key"
              type="password"
              value={apiKey}
              onChange={(e) => {
                setApiKey(e.target.value);
                setApiKeyContext(
                  e.target.value
                    ? remoteSttKeyDraftContext(remotePreset, baseUrl)
                    : null,
                );
                setApiKeyClearedByContextChange(false);
                resetConnectionState(
                  setConnectionStatus,
                  setConnectionMessage,
                );
              }}
              placeholder={
                isDeepgram
                  ? "dg-..."
                  : isElevenLabs
                    ? t(
                        "onboarding.remoteSttWizard.elevenlabsApiKeyPlaceholder",
                        "Enter your ElevenLabs API key",
                      )
                    : isGemini && remotePreset === "google"
                      ? "AIza..."
                      : isGemini
                        ? t(
                            "onboarding.remoteSttWizard.geminiApiKeyPlaceholder",
                            "Paste your Vercel AI Gateway API key",
                          )
                        : isSoniox || isCustomRemotePreset
                          ? t("onboarding.remoteSttWizard.apiKey.label")
                          : remotePreset === "groq" ? "gsk_..." : "sk-..."
              }
              disabled={isLoading}
            />
            <p className="text-xs text-mid-gray">
              {t("onboarding.remoteSttWizard.apiKey.hint")}
            </p>
            {apiKeyClearedByContextChange && !apiKey && (
              <p className="text-xs text-amber-200">
                {t(
                  "onboarding.remoteSttWizard.apiKeyClearedOnContextChange",
                  "The API key was cleared because the provider or server changed. Enter the key for the server now selected.",
                )}
              </p>
            )}
            {isElevenLabs && settings?.elevenlabs_stt_zero_retention && (
              <p className="rounded-md border border-amber-400/35 bg-amber-400/10 p-2.5 text-xs text-amber-100">
                {t("settings.advanced.remoteStt.elevenlabs.zeroRetention.warning")}
              </p>
            )}
          </div>

          {/* Connection status */}
          {connectionMessage && (
            <div
              className={`p-3 rounded-lg text-sm ${
                connectionStatus === "success"
                  ? "bg-green-500/10 border border-green-500/30 text-green-400"
                  : "bg-red-500/10 border border-red-500/30 text-red-400"
              }`}
            >
              {connectionMessage}
            </div>
          )}
          </>
          )}
        </div>

        {/* Actions */}
        {!showMoreProviders && (
        <div className="p-6 pt-4 border-t border-mid-gray/20 flex flex-wrap items-center justify-between gap-3">
          <Button
            variant="secondary"
            onClick={handleSaveAndTest}
            disabled={!canSave || isLoading}
          >
            {connectionStatus === "testing"
              ? savesApiKeyWithoutTest
                ? t(
                    "onboarding.remoteSttWizard.savingApiKey",
                    "Saving API key...",
                  )
                : t("onboarding.remoteSttWizard.testing")
              : savesApiKeyWithoutTest
                ? t("onboarding.remoteSttWizard.saveApiKey")
                : t("onboarding.remoteSttWizard.testConnection")}
          </Button>

          <Button
            variant="primary"
            onClick={handleFinish}
            disabled={!canSave || isLoading}
          >
            {t("onboarding.remoteSttWizard.finishConfig")}
          </Button>
        </div>
        )}

        {/* Escape hatch: same action as the wizard-level skip button */}
        {onSkipWizard && (
          <div className="px-6 pb-6 -mt-3 flex justify-center">
            <button
              type="button"
              onClick={onSkipWizard}
              disabled={exitDisabled}
              className="inline-flex items-center gap-1.5 text-sm font-medium text-mid-gray underline-offset-4 transition-colors hover:text-text hover:underline disabled:cursor-wait disabled:opacity-60"
            >
              {t("onboarding.skipWizard", "Skip wizard and open main menu")}
              <ArrowRight className="w-4 h-4" aria-hidden="true" />
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
