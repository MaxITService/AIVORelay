import { useWebviewBusy } from "@/hooks/useWebviewBusy";
import { t as uiText } from "i18next";
import { useState, useEffect, useMemo, useRef } from "react";
import { useSettings } from "@/hooks/useSettings";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { type as getOsType } from "@tauri-apps/plugin-os";
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Info,
  Loader2,
} from "lucide-react";
import { VoiceCommand, commands, ExecutionPolicy } from "@/bindings";
import { HandyShortcut } from "../HandyShortcut";
import { CommittedNumberInput } from "../text-to-speech/CommittedNumberInput";
import { useVoiceCommandLogStore } from "@/stores/voiceCommandLogStore";
import { ExtendedThinkingSection } from "../ExtendedThinkingSection";
import { ProviderSelect } from "../PostProcessingSettingsApi/ProviderSelect";
import { BaseUrlField } from "../PostProcessingSettingsApi/BaseUrlField";
import { ApiKeyField } from "../PostProcessingSettingsApi/ApiKeyField";
import { ApiKeyPicker } from "../SharedApiKeys";
import { ModelSelect } from "../PostProcessingSettingsApi/ModelSelect";
import { ModelRefreshButton } from "../PostProcessingSettingsApi/ModelRefreshButton";
import { TellMeMore } from "../../ui/TellMeMore";
import { Collapse } from "../../ui/Collapse";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { useVoiceCommandProviderState } from "./useVoiceCommandProviderState";
import {
  getLlmBlockerActionLabel,
  getLlmBlockerMessage,
  openInheritedPostProcessTarget,
  useLlmFeatureReadiness,
} from "../post-processing/useInheritedPostProcessStatus";
import { PromptVariableChips } from "../post-processing/PromptVariableChips";
import { navigateToSettingsAnchor } from "@/lib/anchorNavigation";
import { COLLAPSE_MAX_DURATION_MS, prefersReducedMotion } from "@/lib/motion";
import { getShortcutAnchorId } from "@/lib/shortcutAnchors";
import { formatKeyCombination, type OSType } from "@/lib/utils/keyboard";
import { sessionToast as toast } from "@/lib/sessionToast";
import "./VoiceCommandSettings.css";

const VOICE_COMMAND_OWN_LLM_ANCHORS = {
  provider: "voice_command-llm-provider",
  baseUrl: "voice_command-llm-base-url",
  apiKey: "voice_command-llm-api-key",
  model: "voice_command-llm-model",
  fallback: "settings-voice-command-llm-api",
};

const detectOsType = (): OSType => {
  try {
    const detected = getOsType();
    return detected === "macos" ||
      detected === "windows" ||
      detected === "linux"
      ? detected
      : "unknown";
  } catch {
    return "unknown";
  }
};

const DEFAULT_VOICE_COMMAND_SYSTEM_PROMPT = `You are a Windows command generator. The user will describe what they want to do, and you must generate a SINGLE PowerShell one-liner command that accomplishes it.

Rules:
1. Return ONLY the command, nothing else - no explanations, no markdown, no code blocks
2. The command must be a valid PowerShell one-liner that can run directly
3. Use Start-Process for launching applications
4. Use common Windows paths and commands
5. If the request is unclear or dangerous (like deleting system files), return: UNSAFE_REQUEST
6. Keep commands simple and safe

Example inputs and outputs:
- "open notepad" → Start-Process notepad
- "open chrome" → Start-Process chrome
- "lock the computer" → rundll32.exe user32.dll,LockWorkStation
- "open word and excel" → Start-Process winword; Start-Process excel
- "show my documents folder" → Start-Process explorer -ArgumentList "$env:USERPROFILE\\Documents"`;

// Execution policy options for dropdown
const EXECUTION_POLICY_OPTIONS = [
  { value: "default", get label() { return uiText("uiText.Default_system_policy_b5a17f0"); } },
  { value: "bypass", get label() { return uiText("uiText.Bypass_recommended_0ed921b"); } },
  { value: "unrestricted", get label() { return uiText("uiText.Unrestricted_5c30ad5"); } },
  { value: "remote_signed", get label() { return uiText("uiText.RemoteSigned_8d54235"); } },
];

interface VoiceCommandCardProps {
  command: VoiceCommand;
  onUpdate: (updated: VoiceCommand) => void;
  onDelete: () => void;
}

function VoiceCommandCard({
  command,
  onUpdate,
  onDelete,
}: VoiceCommandCardProps) {
  const { t } = useTranslation();
  const [isEditing, setIsEditing] = useState(false);
  useWebviewBusy(isEditing);
  const [isExecutionOpen, setIsExecutionOpen] = useState(false);
  const [editName, setEditName] = useState(command.name);
  const [editPhrase, setEditPhrase] = useState(command.trigger_phrase);
  const [editScript, setEditScript] = useState(command.script);
  const [editThreshold, setEditThreshold] = useState(
    command.similarity_threshold ?? 0.75,
  );
  // Execution options
  const [editSilent, setEditSilent] = useState(command.silent ?? true);
  const [editNoProfile, setEditNoProfile] = useState(
    command.no_profile ?? false,
  );
  const [editUsePwsh, setEditUsePwsh] = useState(command.use_pwsh ?? false);
  const [editExecutionPolicy, setEditExecutionPolicy] =
    useState<ExecutionPolicy | null>(command.execution_policy ?? null);
  const [editWorkingDirectory, setEditWorkingDirectory] = useState(
    command.working_directory ?? "",
  );

  const handleSave = () => {
    onUpdate({
      ...command,
      name: editName,
      trigger_phrase: editPhrase,
      script: editScript,
      similarity_threshold: editThreshold,
      silent: editSilent,
      no_profile: editNoProfile,
      use_pwsh: editUsePwsh,
      execution_policy: editExecutionPolicy,
      working_directory: editWorkingDirectory || null,
    });
    setIsEditing(false);
  };

  const handleCancel = () => {
    setEditName(command.name);
    setEditPhrase(command.trigger_phrase);
    setEditScript(command.script);
    setEditThreshold(command.similarity_threshold ?? 0.75);
    setEditSilent(command.silent ?? true);
    setEditNoProfile(command.no_profile ?? false);
    setEditUsePwsh(command.use_pwsh ?? false);
    setEditExecutionPolicy(command.execution_policy ?? null);
    setEditWorkingDirectory(command.working_directory ?? "");
    setIsEditing(false);
  };

  if (isEditing) {
    return (
      <div className="voice-command-card editing">
        <div className="voice-command-field">
          <label>{t("voiceCommands.card.name", "Name")}</label>
          <input
            type="text"
            value={editName}
            onChange={(e) => setEditName(e.target.value)}
            placeholder={uiText("uiText.Lock_Computer_8532b96")}
          />
        </div>
        <div className="voice-command-field">
          <label>
            {t("voiceCommands.card.triggerPhrase", "Trigger Phrase")}
          </label>
          <input
            type="text"
            value={editPhrase}
            onChange={(e) => setEditPhrase(e.target.value)}
            placeholder={uiText("uiText.lock_computer_389092e")}
          />
        </div>
        <div className="voice-command-field">
          <label>{t("voiceCommands.card.script", "Script/Command")}</label>
          <input
            type="text"
            value={editScript}
            onChange={(e) => setEditScript(e.target.value)}
            placeholder="rundll32.exe user32.dll,LockWorkStation"
            className="mono"
          />
        </div>
        <div className="voice-command-field">
          <label>
            {t("voiceCommands.card.matchThreshold", "Match Threshold")}:{" "}
            {Math.round(editThreshold * 100)}%
          </label>
          <input
            type="range"
            min="0.5"
            max="1"
            step="0.05"
            value={editThreshold}
            onChange={(e) => setEditThreshold(parseFloat(e.target.value))}
          />
        </div>

        {/* Execution Options Section */}
        <div className="voice-command-execution-section">
          <button
            type="button"
            className="execution-toggle"
            onClick={() => setIsExecutionOpen(!isExecutionOpen)}
          >
            <span>
              {isExecutionOpen ? "▾" : "▸"}{" "}
              {t("voiceCommands.card.executionOptions", "Execution options")}
            </span>
          </button>

          <Collapse open={isExecutionOpen}>
            <div className="execution-options-content">
              <div className="execution-option-row">
                <span>
                  {t("voiceCommands.silentExecution", "Silent execution")}
                </span>
                <label className="toggle-switch small">
                  <input
                    type="checkbox"
                    checked={editSilent}
                    onChange={(e) => setEditSilent(e.target.checked)}
                  />
                  <span className="slider"></span>
                </label>
              </div>
              <div className="execution-option-row">
                <span>
                  {t("voiceCommands.skipProfile", "Skip profile loading")}
                </span>
                <label className="toggle-switch small">
                  <input
                    type="checkbox"
                    checked={editNoProfile}
                    onChange={(e) => setEditNoProfile(e.target.checked)}
                  />
                  <span className="slider"></span>
                </label>
              </div>
              <div className="execution-option-row">
                <span>
                  {t("voiceCommands.usePwsh", "Use PowerShell 7 (pwsh)")}
                </span>
                <label className="toggle-switch small">
                  <input
                    type="checkbox"
                    checked={editUsePwsh}
                    onChange={(e) => setEditUsePwsh(e.target.checked)}
                  />
                  <span className="slider"></span>
                </label>
              </div>
              <div className="execution-option-row">
                <span>
                  {t("voiceCommands.executionPolicy", "Execution Policy")}
                </span>
                <select
                  className="execution-policy-select-small"
                  value={editExecutionPolicy ?? "inherit"}
                  onChange={(e) =>
                    setEditExecutionPolicy(
                      e.target.value === "inherit" ? null : e.target.value as ExecutionPolicy,
                    )
                  }
                >
                  <option value="inherit">
                    {t(
                      "voiceCommands.inheritFromDefaults",
                      "Inherit from defaults",
                    )}
                  </option>
                  {EXECUTION_POLICY_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
              <div className="execution-option-row column">
                <span>
                  {t("voiceCommands.workingDirectory", "Working Directory")}
                </span>
                <input
                  type="text"
                  value={editWorkingDirectory}
                  onChange={(e) => setEditWorkingDirectory(e.target.value)}
                  placeholder={t(
                    "voiceCommands.workingDirectoryPlaceholder",
                    "Optional, for this command",
                  )}
                  className="working-directory-input"
                />
              </div>
            </div>
          </Collapse>
        </div>

        <div className="voice-command-actions">
          <button className="btn-cancel" onClick={handleCancel}>
            {t("common.cancel", "Cancel")}
          </button>
          <button className="btn-save" onClick={handleSave}>
            {t("common.save", "Save")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className={`voice-command-card ${!command.enabled ? "disabled" : ""}`}>
      <div className="voice-command-header">
        <span className="voice-command-name">{command.name}</span>
        <div className="voice-command-controls">
          <label className="toggle-switch small">
            <input
              type="checkbox"
              checked={command.enabled}
              onChange={(e) =>
                onUpdate({ ...command, enabled: e.target.checked })
              }
            />
            <span className="slider"></span>
          </label>
          <button className="btn-edit" onClick={() => setIsEditing(true)}>
            {"✏️"}
          </button>
          <button className="btn-delete" onClick={onDelete}>
            {"🗑️"}
          </button>
        </div>
      </div>
      <div className="voice-command-phrase">"{command.trigger_phrase}"</div>
      <div className="voice-command-script">{command.script}</div>
    </div>
  );
}

export default function VoiceCommandSettings() {
  const { t } = useTranslation();
  const { settings, updateSetting, refreshSettings, isUpdating } = useSettings();
  const voiceCommandProviderState = useVoiceCommandProviderState();
  const executionLog = useVoiceCommandLogStore((state) => state.entries);
  const clearExecutionLog = useVoiceCommandLogStore((state) => state.clear);
  const logEndRef = useRef<HTMLDivElement>(null);
  const mockInFlight = useRef(false);
  const mockResetTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const expandScrollTimer = useRef<number | null>(null);
  const [mockInput, setMockInput] = useState("");
  const [mockStatus, setMockStatus] = useState<{
    type: "success" | "error" | "loading";
    message: string;
  } | null>(null);
  const [isLlmSettingsOpen, setIsLlmSettingsOpen] = useState(false);
  useWebviewBusy(mockStatus?.type === "loading");
  const [isFuzzyMatchingOpen, setIsFuzzyMatchingOpen] = useState(false);
  const osType = useMemo(detectOsType, []);

  const voiceCommandsEnabled = Boolean(settings?.voice_command_enabled);
  const llmFallbackEnabled = settings?.voice_command_llm_fallback ?? true;
  const llmReadiness = useLlmFeatureReadiness({
    feature: "voice_command",
    enabled: voiceCommandsEnabled && llmFallbackEnabled,
    useSameAsPostProcess: voiceCommandProviderState.useSameAsPostProcess,
    inheritedStatus: voiceCommandProviderState.inheritedPostProcessStatus,
    selectedProvider: voiceCommandProviderState.selectedProvider,
    baseUrl: voiceCommandProviderState.baseUrl,
    model: voiceCommandProviderState.model,
    isApiKeyUpdating: voiceCommandProviderState.isApiKeyUpdating,
    ownAnchors: VOICE_COMMAND_OWN_LLM_ANCHORS,
  });

  // Get voice command defaults with fallbacks
  const defaults = settings?.voice_command_defaults ?? {
    silent: true,
    no_profile: false,
    use_pwsh: false,
    execution_policy: "bypass",
  };

  // Auto-scroll to bottom when new entries are added
  useEffect(() => {
    logEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [executionLog]);

  useEffect(() => {
    return () => {
      if (expandScrollTimer.current !== null) {
        window.clearTimeout(expandScrollTimer.current);
      }
    };
  }, []);

  if (!settings) return null;

  const handleAddCommand = () => {
    // New commands inherit execution options from global defaults
    const newCommand: VoiceCommand = {
      id: `vc_${Date.now()}`,
      name: "New Command",
      trigger_phrase: "",
      script: "",
      similarity_threshold: settings.voice_command_default_threshold || 0.75,
      enabled: true,
      // Inherit execution options from defaults
      silent: defaults.silent,
      no_profile: defaults.no_profile,
      use_pwsh: defaults.use_pwsh,
      execution_policy: null, // null = inherit from defaults at execution time
      working_directory: null,
    };
    updateSetting("voice_commands", [
      ...(settings.voice_commands || []),
      newCommand,
    ]);
  };

  const handleUpdateCommand = (index: number, updated: VoiceCommand) => {
    const commands = [...(settings.voice_commands || [])];
    commands[index] = updated;
    updateSetting("voice_commands", commands);
  };

  const handleDeleteCommand = (index: number) => {
    const commands = [...(settings.voice_commands || [])];
    commands.splice(index, 1);
    updateSetting("voice_commands", commands);
  };

  const handleClearLog = () => {
    clearExecutionLog();
  };

  const handleCopyLog = () => {
    const logText = executionLog
      .map((entry) => {
        const time = new Date(entry.timestamp).toLocaleTimeString();
        const status = entry.isError
          ? "ERROR"
          : entry.wasOpenedInWindow
            ? "OPENED"
            : "STARTED";
        return `[${time}] [${status}] ${entry.command}\n${entry.output || "(no output)"}`;
      })
      .join("\n\n");
    navigator.clipboard.writeText(logText);
  };

  const formatTime = (timestamp: number) => {
    return new Date(timestamp).toLocaleTimeString();
  };

  const handleMockTest = async () => {
    if (mockInFlight.current) return;
    if (!mockInput.trim()) {
      setMockStatus({ type: "error", get message() { return uiText("uiText.Please_enter_mock_text_5aabb3d"); } });
      return;
    }

    mockInFlight.current = true;
    if (mockResetTimer.current) clearTimeout(mockResetTimer.current);
    setMockStatus({ type: "loading", get message() { return uiText("uiText.Processing_272bc02"); } });

    try {
      const result = await commands.testVoiceCommandMock(mockInput.trim());
      if (result.status === "ok") {
        setMockStatus({ type: "success", message: result.data });
        // Clear after showing result
        mockResetTimer.current = setTimeout(() => setMockStatus(null), 3000);
      } else {
        setMockStatus({
          type: "error",
          message: result.error || "Test failed",
        });
      }
    } catch (err) {
      setMockStatus({ type: "error", message: String(err) });
    } finally {
      mockInFlight.current = false;
    }
  };

  const modelDescription = voiceCommandProviderState.isAppleProvider
    ? t("settings.postProcessing.api.model.descriptionApple")
    : voiceCommandProviderState.isCustomProvider
      ? t("settings.postProcessing.api.model.descriptionCustom")
      : t("settings.postProcessing.api.model.descriptionDefault");

  const modelPlaceholder = voiceCommandProviderState.isAppleProvider
    ? t("settings.postProcessing.api.model.placeholderApple")
    : voiceCommandProviderState.modelOptions.length > 0
      ? t("settings.postProcessing.api.model.placeholderWithOptions")
    : t("settings.postProcessing.api.model.placeholderNoOptions");

  const allowInsecureHttp = Boolean(
    (voiceCommandProviderState.selectedProvider as any)?.allow_insecure_http ??
      false,
  );

  const handleCustomHttpOverrideChange = async (enabled: boolean) => {
    try {
      await invoke("change_post_process_custom_http_override_setting", {
        enabled,
      });
      await refreshSettings();
    } catch (error) {
      toast.error(String(error));
    }
  };

  const scrollToLocalAnchor = (targetId: string, fallbackId?: string) => {
    navigateToSettingsAnchor({
      activateSection: () => {},
      targetId,
      fallbackId,
      block: "center",
      updateHash: false,
    });
  };

  const handleOpenLlmTarget = () => {
    if (llmReadiness.targetSection) {
      openInheritedPostProcessTarget({
        targetSection: llmReadiness.targetSection,
        targetAnchorId: llmReadiness.targetAnchorId,
        fallbackAnchorId: llmReadiness.fallbackAnchorId,
      });
      return;
    }

    const needsExpand = !isLlmSettingsOpen;
    if (needsExpand) {
      setIsLlmSettingsOpen(true);
    }

    if (expandScrollTimer.current !== null) {
      window.clearTimeout(expandScrollTimer.current);
      expandScrollTimer.current = null;
    }

    const scrollNow = () => {
      scrollToLocalAnchor(
        llmReadiness.targetAnchorId,
        llmReadiness.fallbackAnchorId,
      );
    };

    if (needsExpand) {
      expandScrollTimer.current = window.setTimeout(
        () => {
          expandScrollTimer.current = null;
          scrollNow();
        },
        prefersReducedMotion() ? 0 : COLLAPSE_MAX_DURATION_MS,
      );
    } else {
      scrollNow();
    }
  };

  const rawShortcut =
    settings.bindings?.voice_command?.current_binding?.trim() ?? "";
  const shortcutLabel = rawShortcut
    ? formatKeyCombination(rawShortcut, osType)
    : "";
  const hasShortcut = Boolean(rawShortcut);
  const enabledCommandsCount = (settings.voice_commands || []).filter(
    (cmd) =>
      cmd.enabled &&
      cmd.trigger_phrase.trim().length > 0 &&
      cmd.script.trim().length > 0,
  ).length;
  const nothingToRun = enabledCommandsCount === 0 && !llmFallbackEnabled;
  const hasLlmBlocker =
    llmFallbackEnabled && !llmReadiness.isReady && !llmReadiness.isChecking;
  const isCheckingLlm =
    llmFallbackEnabled && !llmReadiness.isReady && llmReadiness.isChecking;
  const isReady =
    voiceCommandsEnabled &&
    hasShortcut &&
    !nothingToRun &&
    (!llmFallbackEnabled || llmReadiness.isReady);
  const isCheckingOnly =
    voiceCommandsEnabled && hasShortcut && !nothingToRun && isCheckingLlm;
  const isPartialReady =
    voiceCommandsEnabled &&
    hasShortcut &&
    enabledCommandsCount > 0 &&
    hasLlmBlocker;

  const readySummary = (() => {
    if (!llmFallbackEnabled) {
      return t("voiceCommands.statusBanner.readyCommandsOnly", {
        shortcut: shortcutLabel,
        count: enabledCommandsCount,
        defaultValue:
          "Press {{shortcut}}: matches active voice commands ({{count}}), with LLM fallback off.",
      });
    }

    if (enabledCommandsCount === 0) {
      return llmReadiness.modelLabel
        ? t("voiceCommands.statusBanner.readyFallbackOnlyModel", {
            shortcut: shortcutLabel,
            provider: llmReadiness.providerLabel,
            model: llmReadiness.modelLabel,
            defaultValue:
              "Press {{shortcut}}: no predefined commands are enabled; spoken requests go to {{provider}} ({{model}}).",
          })
        : t("voiceCommands.statusBanner.readyFallbackOnlyProvider", {
            shortcut: shortcutLabel,
            provider: llmReadiness.providerLabel,
            defaultValue:
              "Press {{shortcut}}: no predefined commands are enabled; spoken requests go to {{provider}}.",
          });
    }

    return llmReadiness.modelLabel
      ? t("voiceCommands.statusBanner.readyWithFallbackModel", {
          shortcut: shortcutLabel,
          count: enabledCommandsCount,
          provider: llmReadiness.providerLabel,
          model: llmReadiness.modelLabel,
          defaultValue:
            "Press {{shortcut}}: matches active voice commands ({{count}}); if none match, falls back to {{provider}} ({{model}}).",
        })
      : t("voiceCommands.statusBanner.readyWithFallbackProvider", {
          shortcut: shortcutLabel,
          count: enabledCommandsCount,
          provider: llmReadiness.providerLabel,
          defaultValue:
            "Press {{shortcut}}: matches active voice commands ({{count}}); if none match, falls back to {{provider}}.",
        });
  })();

  const checkingMessage =
    llmReadiness.reason === "cli_checking"
      ? getLlmBlockerMessage(t, llmReadiness)
      : t("settings.postProcessing.api.inherited.blockers.checkingLlm", {
          defaultValue: "Checking LLM configuration…",
        });

  return (
    <div className="voice-command-settings">
      <div className="setting-section-header">
        <h3>{t("voiceCommands.title", "Voice Command Center")}</h3>
        <p className="setting-description">
          {t(
            "voiceCommands.description",
            "Define trigger phrases that execute scripts. If no match is found, an LLM can suggest a PowerShell command.",
          )}
        </p>
      </div>

      {/* Dynamic Readiness Status Banner */}
      <div
        role="status"
        className={`mb-4 rounded-lg border px-4 py-3 text-sm ${
          !voiceCommandsEnabled || isCheckingOnly
            ? "border-mid-gray/30 bg-mid-gray/10 text-text/80"
            : isReady
              ? "border-emerald-500/30 bg-emerald-500/10 text-emerald-100"
              : "border-amber-500/30 bg-amber-500/10 text-amber-100"
        }`}
      >
        <div className="flex items-start gap-3">
          {!voiceCommandsEnabled ? (
            <Info
              className="w-4 h-4 mt-0.5 shrink-0 text-text/60"
              aria-hidden="true"
            />
          ) : isReady ? (
            <CheckCircle2
              className="w-4 h-4 mt-0.5 shrink-0 text-emerald-300"
              aria-hidden="true"
            />
          ) : isCheckingOnly ? (
            <Loader2
              className="w-4 h-4 mt-0.5 shrink-0 animate-spin text-text/70"
              aria-hidden="true"
            />
          ) : (
            <AlertTriangle
              className="w-4 h-4 mt-0.5 shrink-0 text-amber-300"
              aria-hidden="true"
            />
          )}

          <div className="min-w-0 flex-1 space-y-2">
            <div className="font-semibold">
              {!voiceCommandsEnabled
                ? t("voiceCommands.statusBanner.disabledTitle", {
                    defaultValue: "Voice Commands disabled",
                  })
                : isReady
                  ? t("voiceCommands.statusBanner.readyTitle", {
                      defaultValue: "Ready",
                    })
                  : isCheckingOnly
                    ? t("voiceCommands.statusBanner.checkingTitle", {
                        defaultValue: "Checking status",
                      })
                    : isPartialReady
                      ? t("voiceCommands.statusBanner.partialTitle", {
                          defaultValue: "LLM fallback needs setup",
                        })
                      : t("voiceCommands.statusBanner.blockedTitle", {
                          defaultValue: "Setup needed",
                        })}
            </div>

            {!voiceCommandsEnabled ? (
              <p className="text-xs text-text/70 leading-relaxed">
                {t("voiceCommands.statusBanner.disabledBody", {
                  defaultValue:
                    "Voice Commands is turned off. Enable it below to run predefined scripts or AI-generated PowerShell commands by voice.",
                })}
              </p>
            ) : isReady ? (
              <p className="text-xs text-emerald-100/90 leading-relaxed">
                {readySummary}
              </p>
            ) : isCheckingOnly ? (
              <p className="text-xs text-text/70 leading-relaxed">
                {checkingMessage}
              </p>
            ) : (
              <div className="space-y-2">
                {isPartialReady && (
                  <p className="text-xs text-amber-100/85 leading-relaxed">
                    {t("voiceCommands.statusBanner.partialCommandsReady", {
                      shortcut: shortcutLabel,
                      count: enabledCommandsCount,
                      defaultValue:
                        "Press {{shortcut}}: active voice commands ({{count}}) will still run, but LLM fallback cannot generate commands yet.",
                    })}
                  </p>
                )}

                {!hasShortcut && (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-100/90">
                    <span>
                      {t("voiceCommands.statusBanner.missingShortcut", {
                        defaultValue:
                          "No shortcut is assigned for Voice Commands.",
                      })}
                    </span>
                    <button
                      type="button"
                      onClick={() =>
                        scrollToLocalAnchor(
                          getShortcutAnchorId("voice_command"),
                        )
                      }
                      className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer shrink-0"
                    >
                      <span>
                        {t("voiceCommands.statusBanner.assignShortcut", {
                          defaultValue: "Assign shortcut",
                        })}
                      </span>
                      <ArrowRight className="w-3 h-3" aria-hidden="true" />
                    </button>
                  </div>
                )}

                {nothingToRun && (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-100/90">
                    <span>
                      {t("voiceCommands.statusBanner.nothingToRun", {
                        defaultValue:
                          "No predefined commands are enabled and LLM fallback is off — pressing the shortcut will do nothing.",
                      })}
                    </span>
                    <div className="flex flex-wrap items-center gap-2 shrink-0">
                      <button
                        type="button"
                        onClick={() =>
                          scrollToLocalAnchor("settings-voice-command-presets")
                        }
                        className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer"
                      >
                        <span>
                          {t("voiceCommands.statusBanner.addCommand", {
                            defaultValue: "Add a command",
                          })}
                        </span>
                        <ArrowRight className="w-3 h-3" aria-hidden="true" />
                      </button>
                      <button
                        type="button"
                        onClick={() =>
                          scrollToLocalAnchor(
                            "settings-voice-command-llm-fallback",
                          )
                        }
                        className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer"
                      >
                        <span>
                          {t("voiceCommands.statusBanner.enableFallback", {
                            defaultValue: "Enable LLM fallback",
                          })}
                        </span>
                        <ArrowRight className="w-3 h-3" aria-hidden="true" />
                      </button>
                    </div>
                  </div>
                )}

                {hasLlmBlocker && (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-amber-100/90">
                    <span>{getLlmBlockerMessage(t, llmReadiness)}</span>
                    <button
                      type="button"
                      onClick={handleOpenLlmTarget}
                      className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-200 hover:bg-amber-500/25 hover:text-white transition-colors cursor-pointer shrink-0"
                    >
                      <span>{getLlmBlockerActionLabel(t, llmReadiness)}</span>
                      <ArrowRight className="w-3 h-3" aria-hidden="true" />
                    </button>
                  </div>
                )}

                {!hasShortcut && isCheckingLlm && (
                  <p className="text-xs text-amber-100/75 leading-relaxed">
                    {checkingMessage}
                  </p>
                )}
              </div>
            )}
          </div>
        </div>
      </div>

      <div className="setting-row">
        <div className="setting-label">
          <span id="settings-voice-command-enabled" tabIndex={-1}>{t("voiceCommands.enabled", "Enable Voice Commands")}</span>
        </div>
        <label className="toggle-switch">
          <input
            type="checkbox"
            checked={settings.voice_command_enabled || false}
            onChange={(e) =>
              updateSetting("voice_command_enabled", e.target.checked)
            }
          />
          <span className="slider"></span>
        </label>
      </div>

      {settings.voice_command_enabled && (
        <>
          <div className="shortcut-row">
            <HandyShortcut
              shortcutId="voice_command"
              descriptionMode="tooltip"
              grouped={false}
            />
          </div>

          <div className="setting-row">
            <div className="setting-label">
              <span>{t("voiceCommands.pushToTalk", "Push To Talk")}</span>
              <span className="setting-sublabel">
                {t(
                  "voiceCommands.pushToTalkDesc",
                  "When ON: hold key to record. When OFF: tap once to start, tap again to stop.",
                )}
              </span>
            </div>
            <label className="toggle-switch">
              <input
                type="checkbox"
                checked={settings.voice_command_push_to_talk ?? true}
                onChange={(e) =>
                  updateSetting("voice_command_push_to_talk", e.target.checked)
                }
              />
              <span className="slider"></span>
            </label>
          </div>

          <div className="setting-row">
            <div className="setting-label">
              <span id="settings-voice-command-llm-fallback" tabIndex={-1}>{t("voiceCommands.llmFallback", "LLM Fallback")}</span>
              <span className="setting-sublabel">
                {t(
                  "voiceCommands.llmFallbackDesc",
                  "Use AI to generate commands when no predefined match is found",
                )}
              </span>
            </div>
            <label className="toggle-switch">
              <input
                type="checkbox"
                checked={settings.voice_command_llm_fallback ?? true}
                onChange={(e) =>
                  updateSetting("voice_command_llm_fallback", e.target.checked)
                }
              />
              <span className="slider"></span>
            </label>
          </div>

          {(settings.voice_command_llm_fallback ?? true) && (
            <div className="setting-row system-prompt-row">
              <div className="setting-label">
                <span>
                  {t("voiceCommands.systemPrompt", "LLM System Prompt")}
                </span>
                <span className="setting-sublabel">
                  {t(
                    "voiceCommands.systemPromptDesc",
                    "Instructions for the AI when generating PowerShell commands",
                  )}
                </span>
              </div>
              <div className="system-prompt-container">
                <textarea
                  className="system-prompt-textarea"
                  value={settings.voice_command_system_prompt || ""}
                  onChange={(e) =>
                    updateSetting("voice_command_system_prompt", e.target.value)
                  }
                  placeholder={uiText("uiText.You_are_a_Windows_command_5fbc427")}
                  rows={8}
                />
                <button
                  className="btn-reset-prompt"
                  onClick={() =>
                    updateSetting(
                      "voice_command_system_prompt",
                      DEFAULT_VOICE_COMMAND_SYSTEM_PROMPT,
                    )
                  }
                  title={t("voiceCommands.resetPrompt", "Reset to default")}
                >
                  {"↺"}
                </button>
              </div>
              <PromptVariableChips showManageLink={true} className="mt-2" />
            </div>
          )}

          {(settings.voice_command_llm_fallback ?? true) && (
            <div
              id="settings-voice-command-llm-api"
              tabIndex={-1}
              className="llm-api-section"
            >
              <button
                type="button"
                className="llm-api-toggle"
                onClick={() => setIsLlmSettingsOpen((prev) => !prev)}
                aria-expanded={isLlmSettingsOpen}
                data-settings-search-reveal-for="settings-voice-command-llm-api"
              >
                <div className="llm-api-toggle-text">
                  <span className="llm-api-title">
                    {t("voiceCommands.llmApi.title", "LLM API Settings")}
                  </span>
                  <span className="llm-api-sublabel">
                    {t(
                      "voiceCommands.llmApi.description",
                      "Configure the provider, API key, and model used for voice command generation.",
                    )}
                  </span>
                </div>
                <span className="llm-api-toggle-icon">
                  {isLlmSettingsOpen ? "-" : "+"}
                </span>
              </button>

              <Collapse open={isLlmSettingsOpen}>
                <div className="llm-api-content">
                  <div
                    id="voice_command-llm-provider"
                    tabIndex={-1}
                    className="setting-row llm-api-row llm-api-row-provider"
                  >
                    <div className="setting-label">
                      <span>
                        {t("settings.postProcessing.api.provider.title")}
                      </span>
                      <span className="setting-sublabel">
                        {t("settings.postProcessing.api.provider.description")}
                      </span>
                    </div>
                    <div className="llm-api-control">
                      <ProviderSelect
                        options={voiceCommandProviderState.providerOptions}
                        value={voiceCommandProviderState.selectedProviderId}
                        onChange={
                          voiceCommandProviderState.handleProviderSelect
                        }
                      />
                    </div>
                  </div>

                  {voiceCommandProviderState.useSameAsPostProcess ? (
                    <div
                      className={`llm-api-note ${
                        voiceCommandProviderState.inheritedPostProcessStatus
                          .isReady
                          ? "llm-api-note-ready"
                          : "llm-api-note-not-set"
                      }`}
                    >
                      <button
                        type="button"
                        className="underline text-left cursor-pointer hover:opacity-90"
                        onClick={() =>
                          openInheritedPostProcessTarget(
                            voiceCommandProviderState.inheritedPostProcessStatus,
                          )
                        }
                      >
                        {
                          voiceCommandProviderState.inheritedPostProcessStatus
                            .label
                        }
                      </button>
                    </div>
                  ) : (
                    <>
                      {voiceCommandProviderState.isAppleProvider ? (
                        <div className="llm-api-apple-note">
                          <div className="llm-api-apple-title">
                            {t(
                              "settings.postProcessing.api.appleIntelligence.title",
                            )}
                          </div>
                          <div>
                            {t(
                              "settings.postProcessing.api.appleIntelligence.description",
                            )}
                          </div>
                          <div className="llm-api-apple-requirements">
                            {t(
                              "settings.postProcessing.api.appleIntelligence.requirements",
                            )}
                          </div>
                        </div>
                      ) : (
                        <div className="setting-row llm-api-row">
                          <div className="llm-api-control w-full">
                            {voiceCommandProviderState.isCustomProvider ? (
                              <div className="space-y-4">
                                <div
                                  id="voice_command-llm-base-url"
                                  tabIndex={-1}
                                  className="setting-row llm-api-row"
                                >
                                  <div className="setting-label">
                                    <span>
                                      {t("settings.postProcessing.api.baseUrl.title")}
                                    </span>
                                    <span className="setting-sublabel">
                                      {t("settings.postProcessing.api.baseUrl.description")}
                                    </span>
                                  </div>
                                  <div className="llm-api-control">
                                    <BaseUrlField
                                      value={voiceCommandProviderState.baseUrl}
                                      onBlur={
                                        voiceCommandProviderState.handleBaseUrlChange
                                      }
                                      placeholder={t(
                                        "settings.postProcessing.api.baseUrl.placeholder",
                                      )}
                                      disabled={
                                        voiceCommandProviderState.isBaseUrlUpdating
                                      }
                                      className="min-w-[380px]"
                                    />
                                  </div>
                                </div>

                                <ToggleSwitch
                                  checked={allowInsecureHttp}
                                  onChange={(enabled) =>
                                    void handleCustomHttpOverrideChange(enabled)
                                  }
                                  isUpdating={isUpdating("post_process_custom_http_override")}
                                  label={t(
                                    "settings.postProcessing.api.customHttpOverride.title",
                                  )}
                                  description={t(
                                    "settings.postProcessing.api.customHttpOverride.description",
                                  )}
                                  descriptionMode="tooltip"
                                  grouped={false}
                                />

                                {allowInsecureHttp ? (
                                  <div className="rounded-lg border border-red-500/40 bg-red-500/10 p-3">
                                    <p className="text-sm text-red-200">
                                      {t(
                                        "settings.postProcessing.api.customHttpOverride.warning",
                                      )}
                                    </p>
                                  </div>
                                ) : null}
                              </div>
                            ) : null}

                            <div
                              id="voice_command-llm-api-key"
                              tabIndex={-1}
                              className="setting-row llm-api-row llm-api-row-api-key"
                            >
                              <div className="setting-label">
                                <span>
                                  {t("settings.postProcessing.api.apiKey.title")}
                                </span>
                                <span className="setting-sublabel">
                                  {t(
                                    "settings.postProcessing.api.apiKey.description",
                                  )}
                                </span>
                              </div>
                              <div className="llm-api-control">
                                {voiceCommandProviderState.isCustomProvider ? (
                                  <ApiKeyField
                                    onBlur={
                                      voiceCommandProviderState.handleApiKeyChange
                                    }
                                    placeholder={t(
                                      "settings.postProcessing.api.apiKey.placeholder",
                                    )}
                                    disabled={
                                      voiceCommandProviderState.isApiKeyUpdating
                                    }
                                    secureStorage={{
                                      feature: "voice_command",
                                      providerId: "custom",
                                    }}
                                  />
                                ) : voiceCommandProviderState.selectedProvider
                                    ?.id ? (
                                  <ApiKeyPicker
                                    providerId={
                                      voiceCommandProviderState.selectedProvider
                                        .id
                                    }
                                    keyUse="voice_command"
                                    placeholder={t(
                                      "settings.postProcessing.api.apiKey.placeholder",
                                    )}
                                    className="w-full"
                                  />
                                ) : null}
                              </div>
                            </div>
                          </div>
                        </div>
                      )}

                      <div
                        id="voice_command-llm-model"
                        tabIndex={-1}
                        className="setting-row llm-api-row"
                      >
                        <div className="setting-label">
                          <span>
                            {t("settings.postProcessing.api.model.title")}
                          </span>
                          <span className="setting-sublabel">
                            {modelDescription}
                          </span>
                        </div>
                        <div className="llm-api-model-row">
                          <ModelSelect
                            sortKey={`voice-command-models:${voiceCommandProviderState.selectedProviderId}`}
                            value={voiceCommandProviderState.model}
                            options={voiceCommandProviderState.modelOptions}
                            disabled={voiceCommandProviderState.isModelUpdating}
                            isLoading={
                              voiceCommandProviderState.isFetchingModels
                            }
                            placeholder={modelPlaceholder}
                            onSelect={
                              voiceCommandProviderState.handleModelSelect
                            }
                            onCreate={
                              voiceCommandProviderState.handleModelCreate
                            }
                            onBlur={() => {}}
                            className="llm-api-model-select"
                          />
                          <ModelRefreshButton
                            providerId={voiceCommandProviderState.selectedProvider?.id || ""}
                            onClick={
                              voiceCommandProviderState.handleRefreshModels
                            }
                            isFetching={voiceCommandProviderState.isFetchingModels}
                            disabled={voiceCommandProviderState.isAppleProvider}
                            className="llm-api-refresh"
                          />
                        </div>
                      </div>
                    </>
                  )}

                  <div className="llm-api-extended">
                    <ExtendedThinkingSection
                      settingPrefix="voice_command"
                      grouped={false}
                      providerId={voiceCommandProviderState.selectedProvider?.id}
                      model={voiceCommandProviderState.model}
                    />
                  </div>
                </div>
              </Collapse>
            </div>
          )}

          <div className="voice-commands-list">
            <div className="list-header">
              <h4 id="settings-voice-command-presets" tabIndex={-1}>
                {t("voiceCommands.predefinedCommands", "Predefined Commands")}
              </h4>
              <button className="btn-add" onClick={handleAddCommand}>
                + {t("voiceCommands.addCommand", "Add Command")}
              </button>
            </div>

            {(settings.voice_commands || []).length === 0 ? (
              <div className="empty-state">
                <p>
                  {t(
                    "voiceCommands.noCommands",
                    "No commands defined yet. Add one to get started!",
                  )}
                </p>
                <p className="hint">
                  {t(
                    "voiceCommands.hint",
                    'Example: "lock computer" → rundll32.exe user32.dll,LockWorkStation',
                  )}
                </p>
              </div>
            ) : (
              (settings.voice_commands || []).map((cmd, index) => (
                <VoiceCommandCard
                  key={cmd.id}
                  command={cmd}
                  onUpdate={(updated) => handleUpdateCommand(index, updated)}
                  onDelete={() => handleDeleteCommand(index)}
                />
              ))
            )}
          </div>

          {/* Execution Settings Section */}
          <div className="execution-settings-section">
            <div className="section-divider">
              <span>
                {t("voiceCommands.executionDefaults", "Execution Defaults")}
              </span>
            </div>
            <p className="execution-defaults-description">
              {t(
                "voiceCommands.executionDefaultsDesc",
                "Default options for new commands and LLM fallback. Commands are executed via PowerShell.",
              )}
            </p>

            <div className="setting-row">
              <div className="setting-label">
                <span>
                  {t("voiceCommands.silentExecution", "Silent execution")}
                </span>
                <span className="setting-sublabel">
                  {t(
                    "voiceCommands.silentExecutionDesc",
                    "Hidden window, non-interactive, output captured",
                  )}
                </span>
              </div>
              <label className="toggle-switch">
                <input
                  type="checkbox"
                  checked={defaults.silent}
                  onChange={(e) =>
                    updateSetting("voice_command_defaults", {
                      ...defaults,
                      silent: e.target.checked,
                    })
                  }
                />
                <span className="slider"></span>
              </label>
            </div>

            <div className="setting-row">
              <div className="setting-label">
                <span>
                  {t("voiceCommands.skipProfile", "Skip profile loading")}
                </span>
                <span className="setting-sublabel">
                  {t(
                    "voiceCommands.skipProfileDesc",
                    "Disable to get the same experience as in terminal",
                  )}
                </span>
              </div>
              <label className="toggle-switch">
                <input
                  type="checkbox"
                  checked={defaults.no_profile}
                  onChange={(e) =>
                    updateSetting("voice_command_defaults", {
                      ...defaults,
                      no_profile: e.target.checked,
                    })
                  }
                />
                <span className="slider"></span>
              </label>
            </div>

            <div className="setting-row">
              <div className="setting-label">
                <span>
                  {t("voiceCommands.usePwsh", "Use PowerShell 7 (pwsh)")}
                </span>
                <span className="setting-sublabel">
                  {t(
                    "voiceCommands.usePwshDesc",
                    "Use modern PowerShell Core instead of Windows PowerShell 5.1",
                  )}
                </span>
              </div>
              <label className="toggle-switch">
                <input
                  type="checkbox"
                  checked={defaults.use_pwsh}
                  onChange={(e) =>
                    updateSetting("voice_command_defaults", {
                      ...defaults,
                      use_pwsh: e.target.checked,
                    })
                  }
                />
                <span className="slider"></span>
              </label>
            </div>

            <div className="setting-row">
              <div className="setting-label">
                <span>
                  {t("voiceCommands.executionPolicy", "Execution Policy")}
                </span>
                <span className="setting-sublabel">
                  {t(
                    "voiceCommands.executionPolicyDesc",
                    "Controls script execution permissions",
                  )}
                </span>
              </div>
              <select
                className="execution-policy-select"
                value={defaults.execution_policy}
                onChange={(e) =>
                  updateSetting("voice_command_defaults", {
                    ...defaults,
                    execution_policy: e.target.value as ExecutionPolicy,
                  })
                }
              >
                {EXECUTION_POLICY_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          </div>

          <div className="setting-row">
            <div className="setting-label">
              <span>
                {t("voiceCommands.defaultThreshold", "Default Match Threshold")}
              </span>
              <span className="setting-sublabel">
                {Math.round(
                  (settings.voice_command_default_threshold || 0.75) * 100,
                )}
                %
              </span>
            </div>
            <input
              type="range"
              min="0.5"
              max="1"
              step="0.05"
              value={settings.voice_command_default_threshold || 0.75}
              onChange={(e) =>
                updateSetting(
                  "voice_command_default_threshold",
                  parseFloat(e.target.value),
                )
              }
              className="threshold-slider"
            />
          </div>

          <div className="setting-row">
            <div className="setting-label">
              <span>
                {t(
                  "voiceCommands.minPhraseCompleteness",
                  "Minimum Phrase Completeness",
                )}
              </span>
              <span className="setting-sublabel">
                {Math.round(
                  ((settings as any).voice_command_min_phrase_completeness ??
                    0.75) * 100,
                )}
                %
              </span>
              <span className="setting-sublabel">
                {t(
                  "voiceCommands.minPhraseCompletenessDesc",
                  "How much of the trigger phrase you must say. At 75%, saying 'open' does not run 'open browser'. At 0%, part of a phrase is enough, unless it fits several commands equally well.",
                )}
              </span>
            </div>
            <input
              type="range"
              min="0"
              max="1"
              step="0.05"
              value={
                (settings as any).voice_command_min_phrase_completeness ?? 0.75
              }
              onChange={(e) =>
                updateSetting(
                  "voice_command_min_phrase_completeness" as any,
                  parseFloat(e.target.value),
                )
              }
              className="threshold-slider"
            />
          </div>

          {/* Fuzzy Matching Settings */}
          <div className="fuzzy-matching-section">
            <button
              type="button"
              className="fuzzy-matching-toggle"
              onClick={() => setIsFuzzyMatchingOpen((prev) => !prev)}
              aria-expanded={isFuzzyMatchingOpen}
            >
              <div className="fuzzy-matching-toggle-text">
                <span className="fuzzy-matching-title">
                  {t(
                    "voiceCommands.fuzzyMatching.title",
                    "Fuzzy Matching Settings",
                  )}
                </span>
                <span className="fuzzy-matching-sublabel">
                  {t(
                    "voiceCommands.fuzzyMatching.toggleDesc",
                    "Handle typos, mishearings, and similar-sounding words",
                  )}
                </span>
              </div>
              <span className="fuzzy-matching-toggle-icon">
                {isFuzzyMatchingOpen ? "−" : "+"}
              </span>
            </button>

            <Collapse open={isFuzzyMatchingOpen}>
              <div className="fuzzy-matching-content">
                <TellMeMore
                  title={t(
                    "voiceCommands.fuzzyMatching.tellMeMore",
                    "Tell me more: Fuzzy Matching",
                  )}
                >
                  <p className="mb-3">
                    {t(
                      "voiceCommands.fuzzyMatching.description",
                      "Fuzzy matching helps recognize voice commands even with slight variations, typos, or pronunciation differences.",
                    )}
                  </p>
                  <p className="mb-3">
                    <strong>
                      {t(
                        "voiceCommands.fuzzyMatching.levenshteinTitle",
                        "Character-level matching (Levenshtein):",
                      )}
                    </strong>{" "}
                    {t(
                      "voiceCommands.fuzzyMatching.levenshteinDesc",
                      "Handles typos and misheard letters. For example, 'srart' matches 'start' because only one letter is different.",
                    )}
                  </p>
                  <p className="mb-3">
                    <strong>
                      {t(
                        "voiceCommands.fuzzyMatching.phoneticTitle",
                        "Phonetic matching (Soundex):",
                      )}
                    </strong>{" "}
                    {t(
                      "voiceCommands.fuzzyMatching.phoneticDesc",
                      "Matches words that sound similar. For example, 'edge' and 'etch' have the same phonetic code.",
                    )}
                  </p>
                  <p className="text-text/70">
                    {t(
                      "voiceCommands.fuzzyMatching.tip",
                      "Tip: If commands aren't matching, try lowering the thresholds. If too many false matches occur, raise them.",
                    )}
                  </p>
                </TellMeMore>

                <div className="setting-row">
                  <div className="setting-label">
                    <span>
                      {t(
                        "voiceCommands.fuzzyMatching.useLevenshtein",
                        "Character-level matching",
                      )}
                    </span>
                    <span className="setting-sublabel">
                      {t(
                        "voiceCommands.fuzzyMatching.useLevenshteinDesc",
                        "Handles typos and transcription errors",
                      )}
                    </span>
                  </div>
                  <label className="toggle-switch">
                    <input
                      type="checkbox"
                      checked={settings.voice_command_use_levenshtein ?? true}
                      onChange={(e) =>
                        updateSetting(
                          "voice_command_use_levenshtein",
                          e.target.checked,
                        )
                      }
                    />
                    <span className="slider"></span>
                  </label>
                </div>

                {(settings.voice_command_use_levenshtein ?? true) && (
                  <div className="setting-row sub-setting">
                    <div className="setting-label">
                      <span>
                        {t(
                          "voiceCommands.fuzzyMatching.levenshteinThreshold",
                          "Character tolerance",
                        )}
                      </span>
                      <span className="setting-sublabel">
                        {Math.round(
                          (settings.voice_command_levenshtein_threshold ??
                            0.3) * 100,
                        )}
                        %
                      </span>
                    </div>
                    <input
                      type="range"
                      min="0.1"
                      max="0.5"
                      step="0.05"
                      value={
                        settings.voice_command_levenshtein_threshold ?? 0.3
                      }
                      onChange={(e) =>
                        updateSetting(
                          "voice_command_levenshtein_threshold",
                          parseFloat(e.target.value),
                        )
                      }
                      className="threshold-slider"
                    />
                  </div>
                )}

                <div className="setting-row">
                  <div className="setting-label">
                    <span>
                      {t(
                        "voiceCommands.fuzzyMatching.usePhonetic",
                        "Phonetic matching",
                      )}
                    </span>
                    <span className="setting-sublabel">
                      {t(
                        "voiceCommands.fuzzyMatching.usePhoneticDesc",
                        "Match similar-sounding words",
                      )}
                    </span>
                  </div>
                  <label className="toggle-switch">
                    <input
                      type="checkbox"
                      checked={settings.voice_command_use_phonetic ?? true}
                      onChange={(e) =>
                        updateSetting(
                          "voice_command_use_phonetic",
                          e.target.checked,
                        )
                      }
                    />
                    <span className="slider"></span>
                  </label>
                </div>

                {(settings.voice_command_use_phonetic ?? true) && (
                  <div
                    role="note"
                    className="mx-4 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm text-amber-100"
                  >
                    {t(
                      "voiceCommands.fuzzyMatching.phoneticWarning",
                      "Soundex is designed for English words and is used only when both words contain ASCII letters. Other scripts use exact and character-level matching. Similarity percentages are heuristic scores, not recognition probabilities.",
                    )}
                  </div>
                )}

                {(settings.voice_command_use_phonetic ?? true) && (
                  <div className="setting-row sub-setting">
                    <div className="setting-label">
                      <span>
                        {t(
                          "voiceCommands.fuzzyMatching.phoneticBoost",
                          "Phonetic boost factor",
                        )}
                      </span>
                      <span className="setting-sublabel">
                        {Math.round(
                          (settings.voice_command_phonetic_boost ?? 0.5) * 100,
                        )}
                        %
                      </span>
                    </div>
                    <input
                      type="range"
                      min="0.3"
                      max="0.8"
                      step="0.05"
                      value={settings.voice_command_phonetic_boost ?? 0.5}
                      onChange={(e) =>
                        updateSetting(
                          "voice_command_phonetic_boost",
                          parseFloat(e.target.value),
                        )
                      }
                      className="threshold-slider"
                    />
                  </div>
                )}

                <div className="setting-row">
                  <div className="setting-label">
                    <span>
                      {t(
                        "voiceCommands.fuzzyMatching.wordSimilarityThreshold",
                        "Word match strictness",
                      )}
                    </span>
                    <span className="setting-sublabel">
                      {Math.round(
                        (settings.voice_command_word_similarity_threshold ??
                          0.7) * 100,
                      )}
                      %
                    </span>
                  </div>
                  <input
                    type="range"
                    min="0.5"
                    max="0.9"
                    step="0.05"
                    value={
                      settings.voice_command_word_similarity_threshold ?? 0.7
                    }
                    onChange={(e) =>
                      updateSetting(
                        "voice_command_word_similarity_threshold",
                        parseFloat(e.target.value),
                      )
                    }
                    className="threshold-slider"
                  />
                </div>
              </div>
            </Collapse>
          </div>

          <div className="setting-row">
            <div className="setting-label">
              <span>{t("voiceCommands.autoRun", "Auto Run")}</span>
              <span className="setting-sublabel">
                {t(
                  "voiceCommands.autoRunDescription",
                  "Auto-execute predefined commands after countdown",
                )}
              </span>
            </div>
            <div className="auto-run-controls">
              <CommittedNumberInput
                min={1}
                max={10}
                value={settings.voice_command_auto_run_seconds || 4}
                onCommit={(seconds) =>
                  updateSetting("voice_command_auto_run_seconds", seconds)
                }
                disabled={!settings.voice_command_auto_run}
                className="auto-run-seconds-input"
              />
              <span className="auto-run-seconds-label">
                {t("voiceCommands.seconds", "sec")}
              </span>
              <label className="toggle-switch">
                <input
                  type="checkbox"
                  checked={settings.voice_command_auto_run || false}
                  onChange={(e) =>
                    updateSetting("voice_command_auto_run", e.target.checked)
                  }
                />
                <span className="slider"></span>
              </label>
            </div>
          </div>

          {/* Execution Log Section */}
          <div className="execution-log-section">
            <div className="log-header">
              <h4 id="settings-voice-command-log" tabIndex={-1}>{t("voiceCommands.executionLog", "Execution Log")}</h4>
              <div className="log-actions">
                <button
                  className="btn-log-action"
                  onClick={handleCopyLog}
                  disabled={executionLog.length === 0}
                  title={t("voiceCommands.copyLog", "Copy log to clipboard")}
                >
                  📋 {t("voiceCommands.copy", "Copy")}
                </button>
                <button
                  className="btn-log-action"
                  onClick={handleClearLog}
                  disabled={executionLog.length === 0}
                  title={t("voiceCommands.clearLog", "Clear log")}
                >
                  {"🗑️ "}{t("voiceCommands.clear", "Clear")}
                </button>
              </div>
            </div>

            <div className="execution-log-container">
              {executionLog.length === 0 ? (
                <div className="log-empty">
                  {t(
                    "voiceCommands.noLogEntries",
                    "No commands executed yet. Run a command to see output here.",
                  )}
                </div>
              ) : (
                executionLog.map((entry) => (
                  <div
                    key={entry.id}
                    className={`log-entry ${entry.isError ? "error" : "success"}`}
                  >
                    <div className="log-entry-header">
                      <span className="log-time">
                        {formatTime(entry.timestamp)}
                      </span>
                      <div className="log-entry-actions">
                        <button
                          className="btn-copy-entry"
                          onClick={() => {
                            const text = `${entry.command}${entry.output ? `\n${entry.output}` : ""}`;
                            navigator.clipboard.writeText(text);
                          }}
                          title={t("voiceCommands.copyEntry", "Copy command")}
                        >
                          📋
                        </button>
                        <span
                          className={`log-status ${entry.isError ? "error" : entry.wasOpenedInWindow ? "opened" : "success"}`}
                        >
                          {entry.isError
                            ? "ERROR"
                            : entry.wasOpenedInWindow
                              ? "OPENED"
                              : "STARTED"}
                        </span>
                      </div>
                    </div>
                    <div className="log-command">{entry.command}</div>
                    {entry.spokenText && (
                      <div className="log-spoken">"{entry.spokenText}"</div>
                    )}
                    {entry.output && (
                      <div className="log-output">{entry.output}</div>
                    )}
                  </div>
                ))
              )}
              <div ref={logEndRef} />
            </div>
          </div>
          {/* Mock Testing Section */}
          <div className="mock-testing-section">
            <div className="section-divider">
              <span>{t("voiceCommands.mockTesting", "Mock Testing")}</span>
            </div>
            <p className="mock-description">
              {t(
                "voiceCommands.mockTestingDesc",
                "Test voice commands without speaking. Type text below and it will be processed as if spoken.",
              )}
            </p>
            <div className="mock-input-container">
              <input
                type="text"
                className="mock-input"
                value={mockInput}
                onChange={(e) => setMockInput(e.target.value)}
                placeholder={t(
                  "voiceCommands.mockPlaceholder",
                  "e.g., open notepad",
                )}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    handleMockTest();
                  }
                }}
              />
              <button
                className="btn-mock-test"
                onClick={handleMockTest}
                disabled={mockStatus?.type === "loading"}
              >
                {mockStatus?.type === "loading" ? uiText("uiText.Testing_15ccc83") : uiText("uiText.Test_7c29dc3")}
              </button>
            </div>
            {mockStatus && (
              <div className={`mock-status ${mockStatus.type}`}>
                {mockStatus.message}
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}
