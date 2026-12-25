import { t as uiText } from "i18next";
import React, { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation, Trans } from "react-i18next";
import { Globe, Info, ExternalLink, Eye, EyeOff, Copy, AlertTriangle, Download, RefreshCw, ArrowRight, CheckCircle2 } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { downloadDir } from "@tauri-apps/api/path";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { TellMeMore } from "../../ui/TellMeMore";
import { commands, type ConnectorStatus } from "@/bindings";
import { useSettings } from "../../../hooks/useSettings";
import { HandyShortcut } from "../HandyShortcut";
import { Input } from "../../ui/Input";
import { Select } from "../../ui/Select";
import { SettingContainer } from "../../ui/SettingContainer";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { Textarea } from "../../ui/Textarea";
import { ToggleSwitch } from "../../ui/ToggleSwitch";
import { ConfirmationModal } from "../../ui/ConfirmationModal";
import { ConnectorStatusIndicator } from "./ConnectorStatus";
import { scrollAndFocusAnchor } from "@/lib/anchorNavigation";
import { COLLAPSE_MAX_DURATION_MS, prefersReducedMotion } from "@/lib/motion";

// Preset sites for auto-open dropdown (matches extension manifest)
const AUTO_OPEN_SITES = [
  { value: "https://chatgpt.com", label: "ChatGPT" },
  { value: "https://claude.ai", label: "Claude" },
  { value: "https://www.perplexity.ai", label: "Perplexity" },
  { value: "https://gemini.google.com", label: "Gemini" },
  { value: "https://grok.com", label: "Grok" },
  { value: "https://aistudio.google.com", label: "Google AI Studio" },
];

const MIN_CONNECTOR_PASSWORD_LEN = 64;
const EXTENSION_REPO_URL = "https://github.com/MaxITService/AIVORelay-relay";
const EXTENSION_DOWNLOAD_URL = "https://github.com/MaxITService/AIVORelay-relay/archive/refs/heads/main.zip";
const EXPORT_PATH_STORAGE_KEY = "aivorelay.connectorExportPath";
const EXPORTED_EXTENSION_FOLDER_NAME = "AivoRelay Connector";
const COMPATIBLE_CONNECTOR_VERSION = "1.0.6";
const AXUM_VERSION = "0.8.8";
const SCREENSHOT_TIMEOUT_MIN_SECONDS = 1;
const SCREENSHOT_TIMEOUT_MAX_SECONDS = 60;
const SCREENSHOT_QUICK_TAP_MIN_MS = 100;
const SCREENSHOT_QUICK_TAP_MAX_MS = 2000;

const clampScreenshotTimeout = (value: number) =>
  Math.min(
    SCREENSHOT_TIMEOUT_MAX_SECONDS,
    Math.max(SCREENSHOT_TIMEOUT_MIN_SECONDS, Math.trunc(value)),
  );

const clampScreenshotQuickTap = (value: number) =>
  Math.min(
    SCREENSHOT_QUICK_TAP_MAX_MS,
    Math.max(SCREENSHOT_QUICK_TAP_MIN_MS, Math.trunc(value)),
  );

type ExportBundledExtensionResult = {
  exportPath: string;
  extensionId: string;
  configuredOrigin: string;
  generatedPassword: string;
  reusedExistingId: boolean;
  replacedExistingExport: boolean;
};

const isAllowedConnectorPassword = (value: string) => {
  const trimmed = value.trim();
  return trimmed.length >= MIN_CONNECTOR_PASSWORD_LEN;
};

// Default screenshot folder for Windows
const getDefaultScreenshotFolder = () => {
  // This matches the Rust default: ShareX default folder
  return "%USERPROFILE%\\Documents\\ShareX\\Screenshots";
};

const normalizeWindowsPath = (value: string) =>
  value.trim().replace(/\//g, "\\").replace(/[\\]+$/, "").toLowerCase();

const resolveConnectorExportDir = (value: string) => {
  const trimmed = value.trim();
  if (!trimmed) {
    return "";
  }

  const normalized = trimmed.replace(/\//g, "\\").replace(/[\\]+$/, "");
  const pathParts = normalized.split("\\");
  const lastSegment = pathParts[pathParts.length - 1]?.toLowerCase();
  if (lastSegment === EXPORTED_EXTENSION_FOLDER_NAME.toLowerCase()) {
    return normalized;
  }

  return `${normalized}\\${EXPORTED_EXTENSION_FOLDER_NAME}`;
};

export const BrowserConnectorSettings: React.FC = () => {
  const { t } = useTranslation();
  const { settings, updateSetting, isUpdating, refreshSettings } = useSettings();
  const supportsScreenshotCapture = getOsType() === "windows";
  const normalizeCorsValue = (value?: string | null) => value ?? "";

  const [portInput, setPortInput] = useState(String(settings?.connector_port ?? 38243));
  const [portError, setPortError] = useState<string | null>(null);
  const [passwordInput, setPasswordInput] = useState(settings?.connector_password ?? "");
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [corsInput, setCorsInput] = useState(normalizeCorsValue(settings?.connector_cors));
  const [showPassword, setShowPassword] = useState(false);
  const [corsError, setCorsError] = useState<string | null>(null);
  const [showCopiedTooltip, setShowCopiedTooltip] = useState(false);
  const [isExportingExtension, setIsExportingExtension] = useState(false);
  const [exportPathInput, setExportPathInput] = useState("");
  const [generateNewExtensionId, setGenerateNewExtensionId] = useState(false);
  const [extensionExportStatus, setExtensionExportStatus] = useState<{
    type: "success" | "error";
    message: string;
  } | null>(null);
  const [connectorStatus, setConnectorStatus] = useState<ConnectorStatus | null>(null);
  const [connectorRestartNotice, setConnectorRestartNotice] = useState<string | null>(null);
  const [isRotatingPassword, setIsRotatingPassword] = useState(false);
  const [passwordRotationStatus, setPasswordRotationStatus] = useState<{
    type: "success" | "error";
    message: string;
  } | null>(null);

  // Warning modal states for risky features
  const [showEnableWarning, setShowEnableWarning] = useState<
    "send_to_extension" | "send_to_extension_with_selection" | "send_screenshot_to_extension" | null
  >(null);

  // Screenshot settings local state
  const [screenshotCommandInput, setScreenshotCommandInput] = useState(
    settings?.screenshot_capture_command ?? '& "C:\\Program Files\\ShareX\\ShareX.exe" -RectangleRegion'
  );
  const [screenshotFolderInput, setScreenshotFolderInput] = useState(
    settings?.screenshot_folder ?? getDefaultScreenshotFolder()
  );
  const [screenshotTimeoutInput, setScreenshotTimeoutInput] = useState(
    String(clampScreenshotTimeout(settings?.screenshot_timeout_seconds ?? 5))
  );
  const [screenshotQuickTapInput, setScreenshotQuickTapInput] = useState(
    String(clampScreenshotQuickTap(settings?.screenshot_quick_tap_threshold_ms ?? 500))
  );
  const screenshotTimeoutEditingRef = useRef(false);
  const screenshotQuickTapEditingRef = useRef(false);
  const installGuideRef = useRef<HTMLDivElement>(null);
  const installGuideTimerRef = useRef<number | null>(null);
  
  // Textarea prompt local states (to prevent focus loss on each keystroke)
  const [selectionSystemPromptInput, setSelectionSystemPromptInput] = useState(
    settings?.send_to_extension_with_selection_system_prompt ?? ""
  );
  const [selectionUserPromptInput, setSelectionUserPromptInput] = useState(
    settings?.send_to_extension_with_selection_user_prompt ?? ""
  );
  const [selectionNoVoicePromptInput, setSelectionNoVoicePromptInput] = useState(
    settings?.send_to_extension_with_selection_no_voice_system_prompt ?? ""
  );
  const [screenshotNoVoicePromptInput, setScreenshotNoVoicePromptInput] = useState(
    settings?.screenshot_no_voice_default_prompt ?? ""
  );
  
  const [captureMethod, setCaptureMethod] = useState(
    (settings as any)?.screenshot_capture_method ?? "native"
  );
  const [nativeRegionCaptureMode, setNativeRegionCaptureMode] = useState(
    (settings as any)?.native_region_capture_mode ?? "live_desktop"
  );

  useEffect(() => {
    setPortInput(String(settings?.connector_port ?? 38243));
    setPortError(null); // Clear error when port updates successfully
  }, [settings?.connector_port]);

  useEffect(() => {
    setPasswordInput(settings?.connector_password ?? "");
    setPasswordError(null);
  }, [settings?.connector_password]);

  useEffect(() => {
    setCorsInput(normalizeCorsValue(settings?.connector_cors));
  }, [settings?.connector_cors]);
    setCorsError(null);

  useEffect(() => {
    let isMounted = true;

    const initializeExportPath = async () => {
      try {
        const storedPath = window.localStorage.getItem(EXPORT_PATH_STORAGE_KEY);
        if (storedPath) {
          if (isMounted) {
            setExportPathInput(storedPath);
          }
          return;
        }
      } catch {
        // Ignore localStorage access issues.
      }

      try {
        const downloadsPath = await downloadDir();
        if (isMounted && downloadsPath) {
          setExportPathInput(downloadsPath);
        }
      } catch {
        // Ignore path resolution issues and keep the field empty.
      }
    };

    void initializeExportPath();

    return () => {
      isMounted = false;
    };
  }, []);

  useEffect(() => {
    return () => {
      if (installGuideTimerRef.current !== null) {
        window.clearTimeout(installGuideTimerRef.current);
      }
    };
  }, []);

  const scrollToElementById = useCallback(
    (elementId: string, block: ScrollLogicalPosition = "center") => {
      const target = document.getElementById(elementId);
      if (target) {
        scrollAndFocusAnchor(target, block);
      }
    },
    [],
  );

  const openInstallGuideAndScrollTo = useCallback((targetId?: string) => {
    if (installGuideTimerRef.current !== null) {
      window.clearTimeout(installGuideTimerRef.current);
      installGuideTimerRef.current = null;
    }

    const wrapper = installGuideRef.current;
    if (!wrapper) {
      return;
    }

    const isAlreadyOpen = Boolean(
      wrapper.querySelector('.app-collapse[data-state="open"]'),
    );

    if (isAlreadyOpen) {
      const target =
        (targetId ? document.getElementById(targetId) : null) ?? wrapper;
      scrollAndFocusAnchor(target, "center");
      return;
    }

    // Open TellMeMore disclosure so controls inside Collapse mount before scrolling
    const toggleButton = wrapper.querySelector<HTMLButtonElement>(
      ":scope > div > button",
    );
    toggleButton?.click();

    const delayMs = prefersReducedMotion() ? 50 : COLLAPSE_MAX_DURATION_MS;
    installGuideTimerRef.current = window.setTimeout(() => {
      installGuideTimerRef.current = null;
      const target =
        (targetId ? document.getElementById(targetId) : null) ?? wrapper;
      scrollAndFocusAnchor(target, "center");
    }, delayMs);
  }, []);

  const fetchConnectorStatus = useCallback(async () => {
    try {
      const status = await commands.connectorGetStatus();
      setConnectorStatus(status);

      if (status.server_running) {
        setConnectorRestartNotice(null);
      }
    } catch {
      setConnectorStatus(null);
    }
  }, []);

  useEffect(() => {
    void fetchConnectorStatus();
    const interval = window.setInterval(fetchConnectorStatus, 5000);

    const statusUnlisten = listen("extension-status-changed", () => {
      void fetchConnectorStatus();
    });
    const errorUnlisten = listen("connector-server-error", () => {
      void fetchConnectorStatus();
    });
    const delayedRestartUnlisten = listen("connector-restart-delayed", () => {
      setConnectorRestartNotice(t("settings.browserConnector.status.restartDelayed"));
      void fetchConnectorStatus();
    });

    return () => {
      window.clearInterval(interval);
      void statusUnlisten.then((fn) => fn());
      void errorUnlisten.then((fn) => fn());
      void delayedRestartUnlisten.then((fn) => fn());
    };
  }, [fetchConnectorStatus, t]);

  useEffect(() => {
    if (!(settings?.connector_enabled ?? false)) {
      setConnectorRestartNotice(null);
    }
  }, [settings?.connector_enabled]);

  // Screenshot settings sync with settings
  useEffect(() => {
    setScreenshotCommandInput(
      settings?.screenshot_capture_command ?? '& "C:\\Program Files\\ShareX\\ShareX.exe" -RectangleRegion'
    );
  }, [settings?.screenshot_capture_command]);

  useEffect(() => {
    setScreenshotFolderInput(settings?.screenshot_folder ?? getDefaultScreenshotFolder());
  }, [settings?.screenshot_folder]);

  useEffect(() => {
    if (!screenshotTimeoutEditingRef.current) {
      setScreenshotTimeoutInput(
        String(clampScreenshotTimeout(settings?.screenshot_timeout_seconds ?? 5))
      );
    }
  }, [settings?.screenshot_timeout_seconds]);

  useEffect(() => {
    if (!screenshotQuickTapEditingRef.current) {
      setScreenshotQuickTapInput(
        String(
          clampScreenshotQuickTap(settings?.screenshot_quick_tap_threshold_ms ?? 500)
        )
      );
    }
  }, [settings?.screenshot_quick_tap_threshold_ms]);

  // Sync prompt textarea local states with settings
  useEffect(() => {
    setSelectionSystemPromptInput(settings?.send_to_extension_with_selection_system_prompt ?? "");
  }, [settings?.send_to_extension_with_selection_system_prompt]);

  useEffect(() => {
    setSelectionUserPromptInput(settings?.send_to_extension_with_selection_user_prompt ?? "");
  }, [settings?.send_to_extension_with_selection_user_prompt]);

  useEffect(() => {
    setSelectionNoVoicePromptInput(settings?.send_to_extension_with_selection_no_voice_system_prompt ?? "");
  }, [settings?.send_to_extension_with_selection_no_voice_system_prompt]);

  useEffect(() => {
    setScreenshotNoVoicePromptInput(settings?.screenshot_no_voice_default_prompt ?? "");
  }, [settings?.screenshot_no_voice_default_prompt]);

  useEffect(() => {
    setCaptureMethod((settings as any)?.screenshot_capture_method ?? "native");
  }, [(settings as any)?.screenshot_capture_method]);

  useEffect(() => {
    setNativeRegionCaptureMode(
      (settings as any)?.native_region_capture_mode ?? "live_desktop"
    );
  }, [(settings as any)?.native_region_capture_mode]);


  const handlePortBlur = async () => {
    const port = parseInt(portInput.trim(), 10);
    const MIN_PORT = 1024;
    
    // Validate port range
    if (isNaN(port) || port < MIN_PORT || port > 65535) {
      setPortError(t("settings.browserConnector.connection.port.errorRange", { min: MIN_PORT }));
      return;
    }
    
    if (port === settings?.connector_port) {
      setPortError(null);
      return;
    }
    
    setPortError(null);
    try {
      const result = await commands.changeConnectorPortSetting(port);
      if (result.status === "error") {
        setPortError(result.error);
        // Revert input to current working port
        setPortInput(String(settings?.connector_port ?? 38243));
      } else {
        // Refresh settings to ensure the store is in sync
        await refreshSettings();
      }
    } catch (error) {
      setPortError(String(error));
      setPortInput(String(settings?.connector_port ?? 38243));
    }
  };

  const handlePasswordBlur = () => {
    const trimmed = passwordInput.trim();
    if (trimmed.length === 0) {
      setPasswordError(t("settings.browserConnector.connection.password.errorEmpty"));
      return;
    }
    if (!isAllowedConnectorPassword(trimmed)) {
      setPasswordError(
        t("settings.browserConnector.connection.password.errorMinLength", {
          min: MIN_CONNECTOR_PASSWORD_LEN,
        })
      );
      return;
    }

    setPasswordError(null);
    if (trimmed !== (settings?.connector_password ?? "")) {
      void updateSetting("connector_password", trimmed);
    }
  };

  const handleCorsBlur = async () => {
    const trimmed = corsInput.trim();
    if (trimmed === normalizeCorsValue(settings?.connector_cors)) {
      setCorsError(null);
      return;
    }

    setCorsError(null);
    try {
      const result = await commands.changeConnectorCorsSetting(trimmed);
      if (result.status === "error") {
        setCorsError(result.error);
      } else {
        await refreshSettings();
      }
    } catch (error) {
      setCorsError(String(error));
    }
  };

  const handleAllowAnyCorsChange = (enabled: boolean) => {
    void updateSetting("connector_allow_any_cors", enabled);
  };

  const handleBrowseExportPath = async () => {
    const selectedDirectory = await open({
      directory: true,
      multiple: false,
      title: t("settings.browserConnector.tellMeMore.getExtension.actions.selectFolderTitle"),
    });

    if (typeof selectedDirectory !== "string" || selectedDirectory.trim().length === 0) {
      return null;
    }

    setExportPathInput(selectedDirectory);
    try {
      window.localStorage.setItem(EXPORT_PATH_STORAGE_KEY, selectedDirectory);
    } catch {
      // Ignore localStorage access issues.
    }

    return selectedDirectory;
  };

  const handleExportExtension = async () => {
    setExtensionExportStatus(null);

    let targetDirectory = exportPathInput.trim();
    if (!targetDirectory) {
      const selectedDirectory = await handleBrowseExportPath();
      if (typeof selectedDirectory !== "string" || selectedDirectory.trim().length === 0) {
        return;
      }
      targetDirectory = selectedDirectory.trim();
    }

    setIsExportingExtension(true);

    try {
      const targetExportDir = resolveConnectorExportDir(targetDirectory);
      const hasKnownPreviousExtractionForTarget =
        !!targetExportDir &&
        !!lastExportDir &&
        normalizeWindowsPath(lastExportDir) === normalizeWindowsPath(targetExportDir);
      const effectiveFreshStartForExport = hasKnownPreviousExtractionForTarget ? generateNewExtensionId : true;

      const result = await invoke<ExportBundledExtensionResult>("connector_export_bundled_extension", {
        destinationDir: targetDirectory,
        generateNewId: effectiveFreshStartForExport,
      });

      await refreshSettings();
      await fetchConnectorStatus();

      const successMessage = effectiveFreshStartForExport
        ? t("settings.browserConnector.tellMeMore.getExtension.actions.exportSuccessWithNewId", {
            path: result.exportPath,
            origin: result.configuredOrigin,
          })
        : result.reusedExistingId
          ? t("settings.browserConnector.tellMeMore.getExtension.actions.exportSuccessReusedId", {
              path: result.exportPath,
              origin: result.configuredOrigin,
            })
          : t("settings.browserConnector.tellMeMore.getExtension.actions.exportSuccess", {
              path: result.exportPath,
              origin: result.configuredOrigin,
            });

      setExtensionExportStatus({
        type: "success",
        message: successMessage,
      });
    } catch (error) {
      setExtensionExportStatus({
        type: "error",
        message: String(error),
      });
    } finally {
      setIsExportingExtension(false);
    }
  };

  const handleEnabledChange = (enabled: boolean) => {
    void updateSetting("connector_enabled", enabled);
  };

  const handleEncryptionChange = (enabled: boolean) => {
    void updateSetting("connector_encryption_enabled", enabled);
  };

  const handleCopyPassword = () => {
    void navigator.clipboard.writeText(passwordInput);
    setShowCopiedTooltip(true);
    setTimeout(() => setShowCopiedTooltip(false), 1500);
  };

  const handleRotatePasswordNow = async () => {
    setPasswordRotationStatus(null);
    setIsRotatingPassword(true);

    try {
      const result = await commands.rotateConnectorPasswordNow();
      if (result.status === "error") {
        setPasswordRotationStatus({ type: "error", message: result.error });
        return;
      }

      await refreshSettings();
      await fetchConnectorStatus();
      setPasswordRotationStatus({
        type: "success",
        message: t("settings.browserConnector.connection.password.rotate.success"),
      });
    } catch (error) {
      setPasswordRotationStatus({
        type: "error",
        message: String(error),
      });
    } finally {
      setIsRotatingPassword(false);
    }
  };

  const isConnectorOnline = connectorStatus?.server_running === true && connectorStatus.status === "online";
  const showPasswordRotationWakeHint =
    isRotatingPassword || passwordRotationStatus?.type === "error";
  const lastExportDir = String((settings as any)?.connector_last_export_dir ?? "").trim();
  const resolvedExportDir = resolveConnectorExportDir(exportPathInput);
  const hasKnownPreviousExtractionForPath =
    !!resolvedExportDir &&
    !!lastExportDir &&
    normalizeWindowsPath(lastExportDir) === normalizeWindowsPath(resolvedExportDir);
  const effectiveFreshStart = hasKnownPreviousExtractionForPath ? generateNewExtensionId : true;
  const freshStartHintKey = hasKnownPreviousExtractionForPath
    ? "settings.browserConnector.tellMeMore.getExtension.actions.generateNewIdHint"
    : "settings.browserConnector.tellMeMore.getExtension.actions.generateNewIdForcedHint";

  const handleAutoOpenEnabledChange = (enabled: boolean) => {
    void updateSetting("connector_auto_open_enabled", enabled);
    // Auto-select first site when enabling if no site is currently selected
    if (enabled && !settings?.connector_auto_open_url) {
      void updateSetting("connector_auto_open_url", AUTO_OPEN_SITES[0].value);
    }
  };

  const handleAutoOpenSiteChange = (url: string) => {
    void updateSetting("connector_auto_open_url", url);
  };

  // Screenshot settings handlers
  const handleScreenshotCommandBlur = () => {
    const trimmed = screenshotCommandInput.trim();
    if (trimmed !== (settings?.screenshot_capture_command ?? "")) {
      void updateSetting("screenshot_capture_command", trimmed);
    }
  };

  const handleScreenshotFolderBlur = () => {
    const trimmed = screenshotFolderInput.trim();
    if (trimmed !== (settings?.screenshot_folder ?? "")) {
      void updateSetting("screenshot_folder", trimmed);
    }
  };

  const handleScreenshotTimeoutBlur = () => {
    screenshotTimeoutEditingRef.current = false;
    const rawPersistedTimeout = settings?.screenshot_timeout_seconds ?? 5;
    const persistedTimeout = clampScreenshotTimeout(rawPersistedTimeout);
    const timeout = Number(screenshotTimeoutInput.trim());
    if (
      !Number.isInteger(timeout) ||
      timeout < SCREENSHOT_TIMEOUT_MIN_SECONDS ||
      timeout > SCREENSHOT_TIMEOUT_MAX_SECONDS
    ) {
      setScreenshotTimeoutInput(String(persistedTimeout));
      return;
    }
    setScreenshotTimeoutInput(String(timeout));
    if (timeout !== rawPersistedTimeout) {
      void updateSetting("screenshot_timeout_seconds", timeout);
    }
  };

  const handleScreenshotQuickTapBlur = () => {
    screenshotQuickTapEditingRef.current = false;
    const rawPersistedThreshold = settings?.screenshot_quick_tap_threshold_ms ?? 500;
    const persistedThreshold = clampScreenshotQuickTap(rawPersistedThreshold);
    const threshold = Number(screenshotQuickTapInput.trim());
    if (
      !Number.isInteger(threshold) ||
      threshold < SCREENSHOT_QUICK_TAP_MIN_MS ||
      threshold > SCREENSHOT_QUICK_TAP_MAX_MS
    ) {
      setScreenshotQuickTapInput(String(persistedThreshold));
      return;
    }
    setScreenshotQuickTapInput(String(threshold));
    if (threshold !== rawPersistedThreshold) {
      void updateSetting("screenshot_quick_tap_threshold_ms", threshold);
    }
  };

  // Prompt textarea blur handlers
  const handleSelectionSystemPromptBlur = () => {
    if (selectionSystemPromptInput !== (settings?.send_to_extension_with_selection_system_prompt ?? "")) {
      void updateSetting("send_to_extension_with_selection_system_prompt", selectionSystemPromptInput);
    }
  };

  const handleSelectionUserPromptBlur = () => {
    if (selectionUserPromptInput !== (settings?.send_to_extension_with_selection_user_prompt ?? "")) {
      void updateSetting("send_to_extension_with_selection_user_prompt", selectionUserPromptInput);
    }
  };

  const handleSelectionNoVoicePromptBlur = () => {
    if (selectionNoVoicePromptInput !== (settings?.send_to_extension_with_selection_no_voice_system_prompt ?? "")) {
      void updateSetting("send_to_extension_with_selection_no_voice_system_prompt", selectionNoVoicePromptInput);
    }
  };

  const handleScreenshotNoVoicePromptBlur = () => {
    if (screenshotNoVoicePromptInput !== (settings?.screenshot_no_voice_default_prompt ?? "")) {
      void updateSetting("screenshot_no_voice_default_prompt", screenshotNoVoicePromptInput);
    }
  };

  const handleCaptureMethodChange = (method: string) => {
    void updateSetting("screenshot_capture_method" as any, method);
    setCaptureMethod(method);
  };

  const handleNativeRegionCaptureModeChange = (mode: string) => {
    void updateSetting("native_region_capture_mode" as any, mode);
    setNativeRegionCaptureMode(mode);
  };

  const nativeRegionCaptureModeOptions = [
    {
      value: "live_desktop",
      label: t("settings.browserConnector.screenshot.nativeMode.liveDesktop"),
    },
    {
      value: "screenshot_background",
      label: t(
        "settings.browserConnector.screenshot.nativeMode.screenshotBackground"
      ),
    },
  ];

  const getEnableWarningMessage = () => {
    if (!showEnableWarning) {
      return "";
    }

    const baseMessage = t(
      `settings.general.shortcut.bindings.${showEnableWarning}.enable.warning.message`
    );

    if (settings?.connector_enabled ?? false) {
      return baseMessage;
    }

    return `${baseMessage} ${t("settings.browserConnector.connection.featureRequiresServer")}`;
  };

  // Server always binds to 127.0.0.1 and serves /messages
  const endpointUrl = `http://127.0.0.1:${portInput}/messages`;
  const connectorEnabled = Boolean(settings?.connector_enabled);
  const hasEnabledConnectorFeature = Boolean(
    settings?.send_to_extension_enabled ||
      settings?.send_to_extension_with_selection_enabled ||
      (supportsScreenshotCapture && settings?.send_screenshot_to_extension_enabled),
  );
  const setupGuideTargetId = lastExportDir
    ? "settings-connector-install-steps"
    : "settings-connector-install-guide";

  type FeatureReadinessState =
    | "loading"
    | "server_off"
    | "server_error"
    | "server_starting"
    | "extension_offline"
    | "ready";

  const featureReadinessState: FeatureReadinessState = !connectorEnabled
    ? "server_off"
    : !connectorStatus
      ? "loading"
      : !connectorStatus.server_running
        ? connectorStatus.server_error
          ? "server_error"
          : "server_starting"
        : isConnectorOnline
          ? "ready"
          : "extension_offline";

  const renderFeatureReadinessNotice = () => {
    if (featureReadinessState === "loading") {
      return null;
    }

    if (featureReadinessState === "ready") {
      return (
        <div className="mx-6 mt-3 mb-1 flex items-center gap-2 rounded-md border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-100">
          <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0" />
          <span>
            {t("settings.browserConnector.blocker.featureReady", {
              defaultValue:
                "Ready — the extension is connected and this shortcut will work right away.",
            })}
          </span>
        </div>
      );
    }

    if (featureReadinessState === "server_off") {
      return (
        <div className="mx-6 mt-3 mb-1 flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2.5 text-xs text-amber-100">
          <div className="flex items-start gap-2 min-w-0">
            <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0 mt-0.5" />
            <span>
              {t("settings.browserConnector.blocker.serverOff", {
                defaultValue:
                  "Won't work yet — the Browser Connector server is turned off.",
              })}
            </span>
          </div>
          <button
            type="button"
            onClick={() =>
              scrollToElementById("settings-connector-server-enabled")
            }
            className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-100 transition-colors hover:bg-amber-500/25 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-400/60 cursor-pointer shrink-0"
          >
            <span>
              {t("settings.browserConnector.blocker.actions.goToServer", {
                defaultValue: "Go to server toggle",
              })}
            </span>
            <ArrowRight className="w-3.5 h-3.5" aria-hidden="true" />
          </button>
        </div>
      );
    }

    const message =
      featureReadinessState === "server_error"
        ? t("settings.browserConnector.blocker.serverError", {
            defaultValue:
              "Won't work yet — the Browser Connector server failed to start.",
          })
        : featureReadinessState === "server_starting"
          ? t("settings.browserConnector.blocker.serverStarting", {
              defaultValue:
                "Won't work yet — the Browser Connector server is starting up.",
            })
          : t("settings.browserConnector.blocker.extensionOffline", {
              defaultValue:
                "Won't work yet — the server is running, but the browser extension is not connected.",
            });

    return (
      <div className="mx-6 mt-3 mb-1 flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2.5 text-xs text-amber-100">
        <div className="flex items-start gap-2 min-w-0">
          <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0 mt-0.5" />
          <span>{message}</span>
        </div>
        <div className="flex flex-wrap items-center gap-2 shrink-0">
          <button
            type="button"
            onClick={() => scrollToElementById("settings-connector-status")}
            className="inline-flex items-center gap-1 rounded border border-amber-400/40 bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-100 transition-colors hover:bg-amber-500/25 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-400/60 cursor-pointer"
          >
            <span>
              {t("settings.browserConnector.blocker.actions.checkStatus", {
                defaultValue: "Check status",
              })}
            </span>
            <ArrowRight className="w-3.5 h-3.5" aria-hidden="true" />
          </button>
          {featureReadinessState === "extension_offline" && (
            <button
              type="button"
              onClick={() => openInstallGuideAndScrollTo(setupGuideTargetId)}
              className="inline-flex items-center gap-1 rounded border border-amber-400/30 bg-transparent px-2.5 py-1 text-xs font-medium text-amber-100/90 transition-colors hover:bg-amber-500/15 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-amber-400/60 cursor-pointer"
            >
              <span>
                {t("settings.browserConnector.blocker.actions.openSetupSteps", {
                  defaultValue: "Setup steps",
                })}
              </span>
              <ArrowRight className="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          )}
        </div>
      </div>
    );
  };

  const connectorChecklistItems = [
    {
      key: "server",
      done: connectorEnabled,
      title: t("settings.browserConnector.quickChecklist.server.title"),
      detail: t("settings.browserConnector.quickChecklist.server.detail"),
      actionLabel: t("settings.browserConnector.quickChecklist.server.action", {
        defaultValue: "Go to server toggle",
      }),
      onClick: () => scrollToElementById("settings-connector-server-enabled"),
    },
    {
      key: "export",
      done: Boolean(lastExportDir) || isConnectorOnline,
      title: t("settings.browserConnector.quickChecklist.export.actionTitle", {
        defaultValue: "Export the browser extension",
      }),
      detail: t("settings.browserConnector.quickChecklist.export.detail"),
      actionLabel: t("settings.browserConnector.quickChecklist.export.action", {
        defaultValue: "Go to export",
      }),
      onClick: () =>
        openInstallGuideAndScrollTo("settings-connector-export-extension"),
    },
    {
      key: "connected",
      done: isConnectorOnline,
      title: t("settings.browserConnector.quickChecklist.connected.title"),
      detail: t("settings.browserConnector.quickChecklist.connected.detail"),
      actionLabel: t("settings.browserConnector.quickChecklist.connected.action", {
        defaultValue: "Check status",
      }),
      onClick: () => scrollToElementById("settings-connector-status"),
    },
  ];

  return (
    <div className="max-w-3xl w-full mx-auto space-y-8 pb-12">
      {/* Help Banner */}
      <div className="rounded-lg border border-purple-500/30 bg-purple-500/10 p-4">
        <div className="flex items-start gap-3">
          <Info className="w-5 h-5 text-purple-400 mt-0.5 flex-shrink-0" />
          <div className="space-y-2 text-sm text-text/80">
            <p className="font-medium text-text">
              {t("settings.browserConnector.help.title")}
            </p>
            <p>
              <Trans
                i18nKey="settings.browserConnector.help.description"
                components={{
                  link: (
                      <a
                      href={EXTENSION_REPO_URL}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="text-purple-400 hover:underline inline-flex items-center gap-1"
                    >
                      {uiText("uiText.AivoRelay_Connector_6783a88")}
                      <ExternalLink className="w-3 h-3" />
                    </a>
                  ),
                }}
              />
            </p>
            <p className="rounded-md border border-sky-400/20 bg-sky-500/10 px-3 py-2 text-sky-100/95">
              {t("settings.browserConnector.help.feature0")}
            </p>
            <ul className="list-disc list-inside space-y-1 ml-1">
              <li>{t("settings.browserConnector.help.feature1")}</li>
              <li>{t("settings.browserConnector.help.feature2")}</li>
              <li>{t("settings.browserConnector.help.feature3")}</li>
            </ul>
            <div className="mt-4 p-3 rounded border border-yellow-500/30 bg-yellow-500/5 text-yellow-200/90 italic">
              <div className="flex gap-2">
                <AlertTriangle className="w-4 h-4 text-yellow-400 mt-0.5 flex-shrink-0" />
                <div className="space-y-2">
                  <p>{t("settings.browserConnector.help.feature4")}</p>
                  <p>{t("settings.browserConnector.help.feature5", { version: AXUM_VERSION })}</p>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div className="rounded-lg border border-(--line,#3c3c3c) bg-(--well,#151515) p-4">
        <div className="space-y-3">
          <div>
            <p className="text-sm font-semibold text-text">
              {t("settings.browserConnector.quickChecklist.title")}
            </p>
            <p className="mt-1 text-xs text-text/70">
              {t("settings.browserConnector.quickChecklist.description")}
            </p>
          </div>
          <div className="space-y-2">
            {connectorChecklistItems.map((item) =>
              item.done ? (
                <div
                  key={item.key}
                  className="rounded-md border border-emerald-500/30 bg-emerald-500/10 px-3 py-2"
                >
                  <div className="flex items-start gap-3">
                    <span className="mt-0.5 inline-flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full bg-emerald-500/20 px-1.5 text-[10px] font-semibold text-emerald-300">
                      {t("settings.browserConnector.quickChecklist.status.ready")}
                    </span>
                    <div>
                      <p className="text-sm font-medium text-text">{item.title}</p>
                      <p className="mt-0.5 text-xs text-text/70">{item.detail}</p>
                    </div>
                  </div>
                </div>
              ) : (
                <button
                  key={item.key}
                  type="button"
                  onClick={item.onClick}
                  className="group w-full rounded-md border border-(--line,#303030) bg-(--panel,#1a1a1a) px-3 py-2 text-left transition-colors hover:border-amber-500/40 hover:bg-(--raised,#222222) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--accent,#ff4d8d)/60 cursor-pointer"
                >
                  <div className="flex items-start justify-between gap-3">
                    <div className="flex items-start gap-3 min-w-0">
                      <span className="mt-0.5 inline-flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full bg-(--raised,#262626) px-1.5 text-[10px] font-semibold text-(--ink-3,#a0a0a0) transition-colors group-hover:bg-amber-500/20 group-hover:text-amber-300">
                        {t("settings.browserConnector.quickChecklist.status.todo")}
                      </span>
                      <div className="min-w-0">
                        <p className="text-sm font-medium text-text">{item.title}</p>
                        <p className="mt-0.5 text-xs text-text/70">{item.detail}</p>
                      </div>
                    </div>
                    <span className="mt-0.5 inline-flex shrink-0 items-center gap-1 text-xs font-medium text-text/60 transition-colors group-hover:text-amber-200">
                      <span>{item.actionLabel}</span>
                      <ArrowRight
                        className="w-3.5 h-3.5 transition-transform group-hover:translate-x-0.5"
                        aria-hidden="true"
                      />
                    </span>
                  </div>
                </button>
              ),
            )}
          </div>
        </div>
      </div>

      {/* Installation Instructions - Collapsible */}
      <div
        ref={installGuideRef}
        id="settings-connector-install-guide"
        tabIndex={-1}
        className="outline-none"
      >
        <TellMeMore title={t("settings.browserConnector.tellMeMore.title")}>
          <div className="space-y-4">
          <p>
            <strong>{t("settings.browserConnector.tellMeMore.headline")}</strong>
          </p>
          <p className="opacity-90">
            {t("settings.browserConnector.tellMeMore.intro")}
          </p>
          <div className="rounded-md border border-sky-400/25 bg-sky-500/10 px-3 py-2 text-sm text-sky-100">
            {t("settings.browserConnector.tellMeMore.compatibility", {
              version: COMPATIBLE_CONNECTOR_VERSION,
            })}
          </div>

          {/* Step 1: Get the Extension */}
          <div className="space-y-2">
            <p className="font-semibold text-purple-400">
              {t("settings.browserConnector.tellMeMore.getExtension.title")}
            </p>
            <ul className="list-disc list-inside space-y-1 ml-1 opacity-90">
              <li>
                <Trans
                  i18nKey="settings.browserConnector.tellMeMore.getExtension.step1"
                  components={{
                    link: (
                      <a
                        href={EXTENSION_REPO_URL}
                        target="_blank"
                        rel="noopener noreferrer"
                        className="text-purple-400 hover:underline inline-flex items-center gap-1"
                      >
                        <Download className="w-3 h-3" />
                      </a>
                    ),
                  }}
                />
              </li>
              <li>{t("settings.browserConnector.tellMeMore.getExtension.step2")}</li>
            </ul>
            <div className="space-y-3 pt-2">
              <div className="space-y-1">
                <p className="text-xs font-medium uppercase tracking-wide text-text/50 multi:normal-case multi:tracking-[inherit]">
                  {t("settings.browserConnector.tellMeMore.getExtension.actions.pathLabel")}
                </p>
                <div className="flex flex-col gap-2 sm:flex-row">
                  <Input
                    type="text"
                    value={exportPathInput}
                    onChange={(event) => {
                      setExportPathInput(event.target.value);
                    }}
                    placeholder={t("settings.browserConnector.tellMeMore.getExtension.actions.pathPlaceholder")}
                    className="flex-1 font-mono text-sm"
                  />
                  <button
                    type="button"
                    onClick={() => void handleBrowseExportPath()}
                    className="inline-flex items-center justify-center gap-2 rounded-md border border-white/10 bg-mid-gray/15 px-3 py-2 text-sm font-medium text-text/90 transition-colors hover:bg-mid-gray/25"
                  >
                    {t("settings.browserConnector.tellMeMore.getExtension.actions.browse")}
                  </button>
                </div>
                <p className="text-xs text-text/55">
                  {t("settings.browserConnector.tellMeMore.getExtension.actions.pathHint")}
                </p>
                <p className="text-xs text-amber-200/80">
                  {t("settings.browserConnector.tellMeMore.getExtension.actions.reloadHint")}
                </p>
                <p className="text-xs text-text/55">
                  {t("settings.browserConnector.tellMeMore.getExtension.actions.identityHint")}
                </p>
                <label
                  className={`flex items-start gap-2 rounded-md border border-white/10 bg-mid-gray/10 px-3 py-2 text-xs text-text/80 ${
                    hasKnownPreviousExtractionForPath ? "" : "opacity-75"
                  }`}
                >
                  <input
                    type="checkbox"
                    checked={effectiveFreshStart}
                    disabled={!hasKnownPreviousExtractionForPath}
                    onChange={(event) => setGenerateNewExtensionId(event.target.checked)}
                    className="mt-0.5"
                  />
                  <span>
                    <span className="block font-medium text-text">
                      {t("settings.browserConnector.tellMeMore.getExtension.actions.generateNewIdLabel")}
                    </span>
                    <span className="block mt-1 text-text/60">
                      {t(freshStartHintKey)}
                    </span>
                  </span>
                </label>
              </div>
              <div className="flex flex-wrap gap-3">
              <button
                id="settings-connector-export-extension"
                type="button"
                onClick={() => void handleExportExtension()}
                disabled={isExportingExtension}
                className="inline-flex items-center gap-2 rounded-md border border-purple-500/40 bg-purple-500/15 px-3 py-2 text-sm font-medium text-purple-100 transition-colors hover:bg-purple-500/25 disabled:cursor-not-allowed disabled:opacity-60"
              >
                <Download className="w-4 h-4" />
                {isExportingExtension
                  ? t("settings.browserConnector.tellMeMore.getExtension.actions.exporting")
                  : t("settings.browserConnector.tellMeMore.getExtension.actions.extractHere")}
              </button>
              <a
                href={EXTENSION_DOWNLOAD_URL}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-2 rounded-md border border-white/10 bg-mid-gray/15 px-3 py-2 text-sm font-medium text-text/90 transition-colors hover:bg-mid-gray/25"
              >
                <ExternalLink className="w-4 h-4" />
                {t("settings.browserConnector.tellMeMore.getExtension.actions.download")}
              </a>
              </div>
            </div>
            {extensionExportStatus && (
              <div
                className={`rounded-md border px-3 py-2 text-sm ${
                  extensionExportStatus.type === "success"
                    ? "border-green-500/30 bg-green-500/10 text-green-100"
                    : "border-red-500/30 bg-red-500/10 text-red-200"
                }`}
              >
                {extensionExportStatus.message}
              </div>
            )}
          </div>

          {/* Step 2: Install in Chrome */}
          <div
            id="settings-connector-install-steps"
            tabIndex={-1}
            className="space-y-2 outline-none"
          >
            <p className="font-semibold text-purple-400">
              {t("settings.browserConnector.tellMeMore.install.title")}
            </p>
            <ol className="list-decimal list-inside space-y-1 ml-1 opacity-90">
              <li>
                <Trans
                  i18nKey="settings.browserConnector.tellMeMore.install.step1"
                  components={{
                    code: <code className="bg-mid-gray/30 px-1.5 py-0.5 rounded text-xs font-mono" />,
                  }}
                />
              </li>
              <li>{t("settings.browserConnector.tellMeMore.install.step2")}</li>
              <li>{t("settings.browserConnector.tellMeMore.install.step3")}</li>
              <li>{t("settings.browserConnector.tellMeMore.install.step4")}</li>
            </ol>
          </div>

          {/* Step 3: Connect */}
          <div className="space-y-2">
            <p className="font-semibold text-purple-400">
              {t("settings.browserConnector.tellMeMore.setup.title")}
            </p>
            <ol className="list-decimal list-inside space-y-1 ml-1 opacity-90">
              <li>{t("settings.browserConnector.tellMeMore.setup.step1")}</li>
              <li>{t("settings.browserConnector.tellMeMore.setup.step2")}</li>
              <li>{t("settings.browserConnector.tellMeMore.setup.step3")}</li>
              <li>{t("settings.browserConnector.tellMeMore.setup.step4")}</li>
              <li>{t("settings.browserConnector.tellMeMore.setup.step5")}</li>
            </ol>
            <p className="text-xs text-text/60 mt-2 ml-1">
              {t("settings.browserConnector.tellMeMore.setup.pinTip")}
            </p>
          </div>

          {/* Supported Sites */}
          <div className="space-y-1">
            <p className="font-semibold text-purple-400">
              {t("settings.browserConnector.tellMeMore.supported.title")}
            </p>
            <p className="opacity-90">
              {t("settings.browserConnector.tellMeMore.supported.description")}
            </p>
          </div>

          {/* Pro Tip */}
          <p className="italic text-purple-300/80 border-l-2 border-purple-500/50 pl-3">
            {t("settings.browserConnector.tellMeMore.tip")}
          </p>
        </div>
        </TellMeMore>
      </div>

      {/* Extension Status */}
      <SettingsGroup id="settings-connector-status" title={t("settings.browserConnector.status.sectionTitle")}>
        <ConnectorStatusIndicator
          grouped={true}
          descriptionMode="tooltip"
          connectorEnabled={connectorEnabled}
          status={connectorStatus}
          restartNotice={connectorRestartNotice}
          hasEnabledFeature={hasEnabledConnectorFeature}
          onGoToServerToggle={() =>
            scrollToElementById("settings-connector-server-enabled")
          }
          onOpenSetupGuide={() => openInstallGuideAndScrollTo(setupGuideTargetId)}
        />
      </SettingsGroup>

      {/* Feature 1: Send Transcription Directly to Extension */}
      <SettingsGroup 
        id="settings-connector-dictation"
        title={t("settings.general.shortcut.bindings.send_to_extension.name")}
        description={t("settings.general.shortcut.bindings.send_to_extension.userStory")}
      >
        <SettingContainer
          title={t("settings.general.shortcut.bindings.send_to_extension.enable.label")}
          description={t("settings.general.shortcut.bindings.send_to_extension.enable.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={settings?.send_to_extension_enabled ?? false}
            onChange={(enabled) => {
              if (enabled) {
                setShowEnableWarning("send_to_extension");
              } else {
                void updateSetting("send_to_extension_enabled", false);
              }
            }}
            disabled={isUpdating("send_to_extension_enabled")}
          />
        </SettingContainer>
        <div 
          className={`overflow-hidden transition-all duration-300 ease-out ${
            settings?.send_to_extension_enabled 
              ? "max-h-[600px] opacity-100" 
              : "max-h-0 opacity-0"
          }`}
        >
          <div className="border-t border-white/[0.05]">
            {settings?.send_to_extension_enabled && renderFeatureReadinessNotice()}
            <HandyShortcut shortcutId="send_to_extension" grouped={true} />
            <SettingContainer
              title={t("settings.general.shortcut.bindings.send_to_extension.pushToTalk.label")}
              description={t("settings.general.shortcut.bindings.send_to_extension.pushToTalk.description")}
              descriptionMode="tooltip"
              grouped={true}
            >
              <ToggleSwitch
                checked={settings?.send_to_extension_push_to_talk ?? true}
                onChange={(enabled) => void updateSetting("send_to_extension_push_to_talk", enabled)}
                disabled={isUpdating("send_to_extension_push_to_talk")}
              />
            </SettingContainer>
          </div>
        </div>
      </SettingsGroup>

      {/* Feature 2: Send Transcription + Selection to Extension */}
      <SettingsGroup 
        id="settings-connector-selection"
        title={t("settings.general.shortcut.bindings.send_to_extension_with_selection.name")}
        description={t("settings.general.shortcut.bindings.send_to_extension_with_selection.userStory")}
      >
        <SettingContainer
          title={t("settings.general.shortcut.bindings.send_to_extension_with_selection.enable.label")}
          description={t("settings.general.shortcut.bindings.send_to_extension_with_selection.enable.description")}
          descriptionMode="tooltip"
          grouped={true}
        >

          <ToggleSwitch
            checked={settings?.send_to_extension_with_selection_enabled ?? false}
            onChange={(enabled) => {
              if (enabled) {
                setShowEnableWarning("send_to_extension_with_selection");
              } else {
                void updateSetting("send_to_extension_with_selection_enabled", false);
              }
            }}
            disabled={isUpdating("send_to_extension_with_selection_enabled")}
          />
        </SettingContainer>
        <div 
          className={`overflow-hidden transition-all duration-300 ease-out ${
            settings?.send_to_extension_with_selection_enabled 
              ? "max-h-[2000px] opacity-100" 
              : "max-h-0 opacity-0"
          }`}
        >
          <div className="border-t border-white/[0.05]">
            {settings?.send_to_extension_with_selection_enabled && renderFeatureReadinessNotice()}
            <HandyShortcut shortcutId="send_to_extension_with_selection" grouped={true} />
            <SettingContainer
              title={t("settings.general.shortcut.bindings.send_to_extension_with_selection.pushToTalk.label")}
              description={t("settings.general.shortcut.bindings.send_to_extension_with_selection.pushToTalk.description")}
              descriptionMode="tooltip"
              grouped={true}
            >
              <ToggleSwitch
                checked={settings?.send_to_extension_with_selection_push_to_talk ?? true}
                onChange={(enabled) => void updateSetting("send_to_extension_with_selection_push_to_talk", enabled)}
                disabled={isUpdating("send_to_extension_with_selection_push_to_talk")}
              />
            </SettingContainer>
            
            {/* Prompt Templates - now inside feature block */}
            <div className="border-t border-white/[0.08] mt-2 pt-2">
              <div className="px-6 py-2 text-xs font-bold text-(--accent,#ff4d8d) uppercase tracking-widest multi:normal-case multi:tracking-[inherit]">
                {t("settings.browserConnector.prompts.title")}
              </div>
              <SettingContainer
                title={t("settings.browserConnector.prompts.systemPrompt.title")}
                description={t("settings.browserConnector.prompts.systemPrompt.description")}
                descriptionMode="inline"
                grouped={true}
                layout="stacked"
              >
                <Textarea
                  value={selectionSystemPromptInput}
                  onChange={(event) => setSelectionSystemPromptInput(event.target.value)}
                  onBlur={handleSelectionSystemPromptBlur}
                  disabled={isUpdating("send_to_extension_with_selection_system_prompt")}
                  className="w-full"
                  rows={4}
                />
              </SettingContainer>
              <SettingContainer
                title={t("settings.browserConnector.prompts.userPrompt.title")}
                description={t("settings.browserConnector.prompts.userPrompt.description")}
                descriptionMode="inline"
                grouped={true}
                layout="stacked"
              >
                <Textarea
                  value={selectionUserPromptInput}
                  onChange={(event) => setSelectionUserPromptInput(event.target.value)}
                  onBlur={handleSelectionUserPromptBlur}
                  disabled={isUpdating("send_to_extension_with_selection_user_prompt")}
                  className="w-full"
                  rows={3}
                />
                <div className="text-xs text-text/50 mt-1">
                  {t("settings.aiReplace.withSelection.variables")}
                </div>
              </SettingContainer>
              <SettingContainer
                title={t("settings.browserConnector.prompts.quickTap.title")}
                description={t("settings.browserConnector.prompts.quickTap.description")}
                descriptionMode="tooltip"
                grouped={true}
              >
                <ToggleSwitch
                  checked={settings?.send_to_extension_with_selection_allow_no_voice ?? true}
                  onChange={(enabled) => void updateSetting("send_to_extension_with_selection_allow_no_voice", enabled)}
                  disabled={isUpdating("send_to_extension_with_selection_allow_no_voice")}
                />
              </SettingContainer>
              <div className={!settings?.send_to_extension_with_selection_allow_no_voice ? "opacity-50" : ""}>
                <SettingContainer
                  title={t("settings.browserConnector.prompts.quickTap.threshold.title")}
                  description={t("settings.browserConnector.prompts.quickTap.threshold.description")}
                  descriptionMode="tooltip"
                  grouped={true}
                >
                  <div className="flex items-center gap-2">
                    <Input
                      type="number"
                      value={settings?.send_to_extension_with_selection_quick_tap_threshold_ms ?? 500}
                      onChange={(event) => {
                        const val = parseInt(event.target.value, 10);
                        if (!isNaN(val) && val > 0) {
                          void updateSetting("send_to_extension_with_selection_quick_tap_threshold_ms", val);
                        }
                      }}
                      disabled={!settings?.send_to_extension_with_selection_allow_no_voice || isUpdating("send_to_extension_with_selection_quick_tap_threshold_ms")}
                      min={100}
                      max={2000}
                      step={50}
                      className="w-24"
                    />
                    <span className="text-sm text-text/60">
                      {t("settings.browserConnector.prompts.quickTap.threshold.suffix")}
                    </span>
                  </div>
                </SettingContainer>
                <SettingContainer
                  title={t("settings.browserConnector.prompts.quickTap.systemPrompt.title")}
                  description={t("settings.browserConnector.prompts.quickTap.systemPrompt.description")}
                  descriptionMode="inline"
                  grouped={true}
                  layout="stacked"
                >
                  <Textarea
                    value={selectionNoVoicePromptInput}
                    onChange={(event) => setSelectionNoVoicePromptInput(event.target.value)}
                    onBlur={handleSelectionNoVoicePromptBlur}
                    disabled={!settings?.send_to_extension_with_selection_allow_no_voice || isUpdating("send_to_extension_with_selection_no_voice_system_prompt")}
                    className="w-full"
                    rows={2}
                  />
                </SettingContainer>
              </div>
            </div>
          </div>
        </div>
      </SettingsGroup>


      {/* Feature 3: Send Transcription + Screenshot to Extension */}
      <SettingsGroup 
        id="settings-connector-screenshot"
        title={t("settings.general.shortcut.bindings.send_screenshot_to_extension.name")}
        description={t("settings.general.shortcut.bindings.send_screenshot_to_extension.userStory")}
      >

        <SettingContainer
          title={t("settings.general.shortcut.bindings.send_screenshot_to_extension.enable.label")}
          description={t("settings.general.shortcut.bindings.send_screenshot_to_extension.enable.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={
              supportsScreenshotCapture &&
              (settings?.send_screenshot_to_extension_enabled ?? false)
            }
            onChange={(enabled) => {
              if (enabled) {
                setShowEnableWarning("send_screenshot_to_extension");
              } else {
                void updateSetting("send_screenshot_to_extension_enabled", false);
              }
            }}
            disabled={
              !supportsScreenshotCapture ||
              isUpdating("send_screenshot_to_extension_enabled")
            }
          />
        </SettingContainer>
        {!supportsScreenshotCapture && (
          <div className="mx-6 mb-4 rounded border border-amber-500/30 bg-amber-500/10 p-3 text-sm text-amber-100">
            {t("settings.browserConnector.screenshot.windowsOnly")}
          </div>
        )}
        <div 
          className={`overflow-hidden transition-all duration-300 ease-out ${
            supportsScreenshotCapture &&
            settings?.send_screenshot_to_extension_enabled
              ? "max-h-[2500px] opacity-100" 
              : "max-h-0 opacity-0"
          }`}
        >
          <div className="border-t border-white/[0.05]">
            {supportsScreenshotCapture &&
              settings?.send_screenshot_to_extension_enabled &&
              renderFeatureReadinessNotice()}
            <HandyShortcut shortcutId="send_screenshot_to_extension" grouped={true} />
            <SettingContainer
              title={t("settings.general.shortcut.bindings.send_screenshot_to_extension.pushToTalk.label")}
              description={t("settings.general.shortcut.bindings.send_screenshot_to_extension.pushToTalk.description")}
              descriptionMode="tooltip"
              grouped={true}
            >
              <ToggleSwitch
                checked={settings?.send_screenshot_to_extension_push_to_talk ?? true}
                onChange={(enabled) => void updateSetting("send_screenshot_to_extension_push_to_talk", enabled)}
                disabled={isUpdating("send_screenshot_to_extension_push_to_talk")}
              />
            </SettingContainer>
            
            {/* Screenshot Settings - now inside feature block */}
            <div className="border-t border-white/[0.08] mt-2 pt-2">
              <div className="px-6 py-2 text-xs font-bold text-(--accent,#ff4d8d) uppercase tracking-widest multi:normal-case multi:tracking-[inherit]">
                {t("settings.browserConnector.screenshot.title")}
              </div>
              <div className="mx-6 mb-2 p-3 rounded border border-red-500/30 bg-red-500/10 text-red-200/90 text-sm italic">
                <div className="flex gap-2">
                  <AlertTriangle className="w-4 h-4 text-red-400 mt-0.5 flex-shrink-0" />
                  <p>{t("settings.browserConnector.screenshot.warning")}</p>
                </div>
              </div>
              <SettingContainer
                title={t("settings.browserConnector.screenshot.method.title")}
                description={t("settings.browserConnector.screenshot.method.description")}
                grouped={true}
              >
                <div className="flex flex-col gap-3">
                  <label className="flex items-center gap-3 cursor-pointer group">
                    <div className="relative flex items-center justify-center">
                      <input
                        type="radio"
                        name="capture_method"
                        value="external_program"
                        checked={captureMethod === "external_program"}
                        onChange={(e) => handleCaptureMethodChange(e.target.value)}
                        className="peer appearance-none w-4 h-4 rounded-full border border-gray-400 checked:border-purple-500 checked:bg-purple-500 transition-colors"
                      />
                      <div className="absolute w-2 h-2 rounded-full bg-white opacity-0 peer-checked:opacity-100 pointer-events-none transition-opacity" />
                    </div>
                    <span className="text-sm text-text/90 group-hover:text-text transition-colors">
                      {t("settings.browserConnector.screenshot.method.external")}
                    </span>
                  </label>
                  <label className="flex items-center gap-3 cursor-pointer group">
                    <div className="relative flex items-center justify-center">
                      <input
                        type="radio"
                        name="capture_method"
                        value="native"
                        checked={captureMethod === "native"}
                        onChange={(e) => handleCaptureMethodChange(e.target.value)}
                        className="peer appearance-none w-4 h-4 rounded-full border border-gray-400 checked:border-purple-500 checked:bg-purple-500 transition-colors"
                      />
                      <div className="absolute w-2 h-2 rounded-full bg-white opacity-0 peer-checked:opacity-100 pointer-events-none transition-opacity" />
                    </div>
                    <span className="text-sm text-text/90 group-hover:text-text transition-colors">
                      {t("settings.browserConnector.screenshot.method.native")}
                    </span>
                  </label>
                </div>
              </SettingContainer>

              {captureMethod === "native" && (
                <SettingContainer
                  title={t("settings.browserConnector.screenshot.nativeMode.title")}
                  description={t(
                    "settings.browserConnector.screenshot.nativeMode.description"
                  )}
                  grouped={true}
                >
                  <Select
                    value={nativeRegionCaptureMode}
                    options={nativeRegionCaptureModeOptions}
                    onChange={(value) =>
                      value && handleNativeRegionCaptureModeChange(value)
                    }
                    disabled={isUpdating("native_region_capture_mode")}
                    placeholder={t(
                      "settings.browserConnector.screenshot.nativeMode.placeholder"
                    )}
                    isClearable={false}
                    className="w-64"
                  />
                </SettingContainer>
              )}

              {captureMethod === "external_program" && (
                <>
              <SettingContainer
                title={t("settings.browserConnector.screenshot.command.title")}
                description={t("settings.browserConnector.screenshot.command.description")}
                descriptionMode="inline"
                grouped={true}
                layout="stacked"
              >
                <Input
                  type="text"
                  value={screenshotCommandInput}
                  onChange={(event) => setScreenshotCommandInput(event.target.value)}
                  onBlur={handleScreenshotCommandBlur}
                  placeholder={uiText("uiText.CProgram_FilesShareXShareXexe_RectangleRegion_e4f21ea")}
                  className="w-full font-mono text-sm"
                />
              </SettingContainer>
              <SettingContainer
                title={t("settings.browserConnector.screenshot.folder.title")}
                description={t("settings.browserConnector.screenshot.folder.description")}
                descriptionMode="inline"
                grouped={true}
                layout="stacked"
              >
                <Input
                  type="text"
                  value={screenshotFolderInput}
                  onChange={(event) => setScreenshotFolderInput(event.target.value)}
                  onBlur={handleScreenshotFolderBlur}
                  placeholder={uiText("uiText.USERPROFILEDocumentsShareXScreenshots_3bf437d")}
                  className="w-full font-mono text-sm"
                />
              </SettingContainer>
              <SettingContainer
                title={t("settings.browserConnector.screenshot.includeSubfolders.title")}
                description={t("settings.browserConnector.screenshot.includeSubfolders.description")}
                descriptionMode="tooltip"
                grouped={true}
              >
                <ToggleSwitch
                  checked={settings?.screenshot_include_subfolders ?? true}
                  onChange={(enabled) => void updateSetting("screenshot_include_subfolders", enabled)}
                  disabled={isUpdating("screenshot_include_subfolders")}
                />
              </SettingContainer>
              <SettingContainer
                title={t("settings.browserConnector.screenshot.requireRecent.title")}
                description={t("settings.browserConnector.screenshot.requireRecent.description")}
                descriptionMode="tooltip"
                grouped={true}
              >
                <ToggleSwitch
                  checked={settings?.screenshot_require_recent ?? true}
                  onChange={(enabled) => void updateSetting("screenshot_require_recent", enabled)}
                  disabled={isUpdating("screenshot_require_recent")}
                />
              </SettingContainer>
              <div className={!settings?.screenshot_require_recent ? "opacity-50" : ""}>
                <SettingContainer
                  title={t("settings.browserConnector.screenshot.timeout.title")}
                  description={t("settings.browserConnector.screenshot.timeout.description")}
                  descriptionMode="tooltip"
                  grouped={true}
                >
                  <div className="flex items-center gap-2">
                    <Input
                      type="number"
                      value={screenshotTimeoutInput}
                      onFocus={() => {
                        screenshotTimeoutEditingRef.current = true;
                      }}
                      onChange={(event) => setScreenshotTimeoutInput(event.target.value)}
                      onBlur={handleScreenshotTimeoutBlur}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          event.currentTarget.blur();
                        }
                      }}
                      placeholder="5"
                      min={SCREENSHOT_TIMEOUT_MIN_SECONDS}
                      max={SCREENSHOT_TIMEOUT_MAX_SECONDS}
                      className="w-20"
                      disabled={!settings?.screenshot_require_recent}
                    />
                    <span className="text-sm text-text/60">
                      {t("settings.browserConnector.screenshot.timeout.unit")}
                    </span>
                  </div>
                </SettingContainer>
              </div>
                </>
              )}

              <SettingContainer
                title={t("settings.browserConnector.screenshot.quickTap.title")}
                description={t("settings.browserConnector.screenshot.quickTap.description")}
                descriptionMode="tooltip"
                grouped={true}
              >
                <ToggleSwitch
                  checked={settings?.screenshot_allow_no_voice ?? true}
                  onChange={(enabled) => void updateSetting("screenshot_allow_no_voice", enabled)}
                  disabled={isUpdating("screenshot_allow_no_voice")}
                />
              </SettingContainer>
              <div className={!settings?.screenshot_allow_no_voice ? "opacity-50" : ""}>
                <SettingContainer
                  title={t("settings.browserConnector.screenshot.quickTap.threshold.title")}
                  description={t("settings.browserConnector.screenshot.quickTap.threshold.description")}
                  descriptionMode="tooltip"
                  grouped={true}
                >
                  <div className="flex items-center gap-2">
                    <Input
                      type="number"
                      value={screenshotQuickTapInput}
                      onFocus={() => {
                        screenshotQuickTapEditingRef.current = true;
                      }}
                      onChange={(event) => setScreenshotQuickTapInput(event.target.value)}
                      onBlur={handleScreenshotQuickTapBlur}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          event.currentTarget.blur();
                        }
                      }}
                      disabled={!settings?.screenshot_allow_no_voice}
                      min={SCREENSHOT_QUICK_TAP_MIN_MS}
                      max={SCREENSHOT_QUICK_TAP_MAX_MS}
                      step={50}
                      className="w-24"
                    />
                    <span className="text-sm text-text/60">
                      {t("settings.browserConnector.screenshot.quickTap.threshold.suffix")}
                    </span>
                  </div>
                </SettingContainer>
                <SettingContainer
                  title={t("settings.browserConnector.screenshot.quickTap.defaultPrompt.title")}
                  description={t("settings.browserConnector.screenshot.quickTap.defaultPrompt.description")}
                  descriptionMode="inline"
                  grouped={true}
                  layout="stacked"
                >
                  <Textarea
                    value={screenshotNoVoicePromptInput}
                    onChange={(event) => setScreenshotNoVoicePromptInput(event.target.value)}
                    onBlur={handleScreenshotNoVoicePromptBlur}
                    disabled={!settings?.screenshot_allow_no_voice || isUpdating("screenshot_no_voice_default_prompt")}
                    placeholder={t("settings.browserConnector.screenshot.quickTap.defaultPrompt.placeholder")}
                    className="w-full"
                    rows={2}
                  />
                </SettingContainer>
              </div>
            </div>
          </div>
        </div>
      </SettingsGroup>


      {/* Auto-Open Tab Settings */}
      <SettingsGroup 
        id="settings-connector-auto-open"
        title={t("settings.browserConnector.autoOpen.title")}
        description={t("settings.browserConnector.autoOpen.description")}
      >
        <SettingContainer
          title={t("settings.browserConnector.autoOpen.enabled.label")}
          description={t("settings.browserConnector.autoOpen.enabled.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={settings?.connector_auto_open_enabled ?? false}
            onChange={handleAutoOpenEnabledChange}
            disabled={isUpdating("connector_auto_open_enabled")}
          />
        </SettingContainer>
        <div className={!settings?.connector_auto_open_enabled ? "opacity-50" : ""}>
          <SettingContainer
            title={t("settings.browserConnector.autoOpen.site.title")}
            description={t("settings.browserConnector.autoOpen.site.description")}
            descriptionMode="tooltip"
            grouped={true}
          >
            <Select
              value={settings?.connector_auto_open_url ?? null}
              options={AUTO_OPEN_SITES}
              onChange={(value) => handleAutoOpenSiteChange(value ?? "")}
              disabled={!settings?.connector_auto_open_enabled || isUpdating("connector_auto_open_url")}
              placeholder={t("settings.browserConnector.autoOpen.site.placeholder")}
              isClearable={false}
              className="w-48"
            />
          </SettingContainer>
        </div>
      </SettingsGroup>

      <SettingsGroup title={t("settings.browserConnector.connection.title")}>
        <SettingContainer
          id="settings-connector-server-enabled"
          title={t("settings.browserConnector.connection.enabled.label")}
          description={t("settings.browserConnector.connection.enabled.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={settings?.connector_enabled ?? false}
            onChange={handleEnabledChange}
            disabled={isUpdating("connector_enabled")}
          />
        </SettingContainer>

        <SettingContainer
          id="settings-connector-encryption"
          title={t("settings.browserConnector.connection.encryption.title")}
          description={t("settings.browserConnector.connection.encryption.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <ToggleSwitch
            checked={settings?.connector_encryption_enabled ?? true}
            onChange={handleEncryptionChange}
            disabled={isUpdating("connector_encryption_enabled")}
          />
        </SettingContainer>

        <SettingContainer
          id="settings-connector-port"
          title={t("settings.browserConnector.connection.port.title")}
          description={t("settings.browserConnector.connection.port.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <div className="flex flex-col gap-1">
            <Input
              type="number"
              value={portInput}
              onChange={(event) => {
                setPortInput(event.target.value);
                setPortError(null);
              }}
              onBlur={handlePortBlur}
              placeholder="38243"
              min={1024}
              max={65535}
              className={`w-28 ${portError ? "border-red-500" : ""}`}
            />
            {portError && (
              <div className="text-sm text-red-400 flex items-center gap-1">
                <AlertTriangle className="w-3 h-3" />
                {portError}
              </div>
            )}
          </div>
        </SettingContainer>

        <SettingContainer
          id="settings-connector-password"
          title={t("settings.browserConnector.connection.password.title")}
          description={t("settings.browserConnector.connection.password.description")}
          descriptionMode="tooltip"
          grouped={true}
          layout="stacked"
        >
          <div className="flex items-center gap-2">
            <Input
              type={showPassword ? "text" : "password"}
              value={passwordInput}
              onChange={(event) => {
                setPasswordInput(event.target.value);
                setPasswordError(null);
              }}
              onBlur={handlePasswordBlur}
              placeholder={uiText("uiText.Enter_connection_password_0ac1070")}
              className={`flex-1 font-mono ${passwordError ? "border-red-500" : ""}`}
            />
            <button
              type="button"
              onClick={() => setShowPassword(!showPassword)}
              className="p-2 rounded hover:bg-mid-gray/20 text-text/60 hover:text-text"
              title={showPassword ? uiText("uiText.Hide_password_e40123b") : uiText("uiText.Show_password_044b852")}
            >
              {showPassword ? <EyeOff className="w-4 h-4" /> : <Eye className="w-4 h-4" />}
            </button>
            <div className="relative">
              <button
                type="button"
                onClick={handleCopyPassword}
                className="p-2 rounded hover:bg-mid-gray/20 text-text/60 hover:text-text"
                title={uiText("uiText.Copy_password_cda3aba")}
              >
                <Copy className="w-4 h-4" />
              </button>
              {showCopiedTooltip && (
                <div className="absolute -top-8 left-1/2 -translate-x-1/2 px-2 py-1 bg-green-600 text-white text-xs rounded whitespace-nowrap">
                  {t("common.copied")}
                </div>
              )}
            </div>
          </div>
          {passwordError && (
            <div className="mt-2 text-sm text-red-400 flex items-center gap-1">
              <AlertTriangle className="w-3 h-3" />
              {passwordError}
            </div>
          )}
          <div className="mt-2 text-xs text-text/50">
            {t("settings.browserConnector.connection.password.minLengthNote", {
              min: MIN_CONNECTOR_PASSWORD_LEN,
            })}
          </div>
          <div className="mt-2 flex items-center gap-2">
            <button
              type="button"
              onClick={handleRotatePasswordNow}
              disabled={!isConnectorOnline || isRotatingPassword}
              className="inline-flex items-center gap-2 rounded-md border border-mid-gray/30 px-3 py-2 text-sm text-text/80 transition hover:bg-mid-gray/20 hover:text-text disabled:cursor-not-allowed disabled:opacity-50"
              title={
                isConnectorOnline
                  ? t("settings.browserConnector.connection.password.rotate.title")
                  : t("settings.browserConnector.connection.password.rotate.offlineHint")
              }
            >
              <RefreshCw className={`w-4 h-4 ${isRotatingPassword ? "animate-spin" : ""}`} />
              {isRotatingPassword
                ? t("settings.browserConnector.connection.password.rotate.rotating")
                : t("settings.browserConnector.connection.password.rotate.title")}
            </button>
            <span className="text-xs text-text/50">
              {t("settings.browserConnector.connection.password.rotate.description")}
            </span>
          </div>
          {showPasswordRotationWakeHint && (
            <div className="mt-2 text-xs text-text/50">
              {t("settings.browserConnector.connection.password.rotate.wakeHint")}
            </div>
          )}
          {passwordRotationStatus && (
            <div
              className={`mt-2 rounded-lg border p-3 text-sm ${
                passwordRotationStatus.type === "success"
                  ? "border-green-500/30 bg-green-500/10 text-green-200"
                  : "border-red-500/30 bg-red-500/10 text-red-200"
              }`}
            >
              {passwordRotationStatus.message}
            </div>
          )}
        </SettingContainer>

        <div>
          <SettingContainer
            id="settings-connector-cors-any"
            title={t("settings.browserConnector.connection.cors.allowAny.title")}
            description={t("settings.browserConnector.connection.cors.allowAny.description")}
            descriptionMode="tooltip"
            grouped={true}
          >
            <ToggleSwitch
              checked={settings?.connector_allow_any_cors ?? true}
              onChange={handleAllowAnyCorsChange}
              disabled={isUpdating("connector_allow_any_cors")}
            />
          </SettingContainer>

          <SettingContainer
            id="settings-connector-cors-origin"
            title={t("settings.browserConnector.connection.cors.title")}
            description={t("settings.browserConnector.connection.cors.description")}
            descriptionMode="tooltip"
            grouped={true}
          >
            <Input
              type="text"
              value={corsInput}
              onChange={(event) => {
                setCorsInput(event.target.value);
                setCorsError(null);
              }}
              onBlur={() => void handleCorsBlur()}
              placeholder={t("settings.browserConnector.connection.cors.placeholder")}
              disabled={settings?.connector_allow_any_cors ?? true}
              className={`w-full font-mono ${corsError ? "border-red-500" : ""}`}
            />
            {corsError && (
              <div className="mt-2 text-sm text-red-400 flex items-center gap-1">
                <AlertTriangle className="w-3 h-3" />
                {corsError}
              </div>
            )}
          </SettingContainer>
        </div>

        <SettingContainer
          id="settings-connector-endpoint"
          title={t("settings.browserConnector.connection.endpoint.title")}
          description={t("settings.browserConnector.connection.endpoint.description")}
          descriptionMode="tooltip"
          grouped={true}
        >
          <div className="flex items-center gap-2 px-2 py-1 rounded bg-mid-gray/10 border border-mid-gray/30">
            <Globe className="w-4 h-4 text-mid-gray" />
            <code className="text-sm font-mono">{endpointUrl}</code>
          </div>
        </SettingContainer>
      </SettingsGroup>

      {/* Warning modal for enabling risky features */}
      <ConfirmationModal
        isOpen={showEnableWarning !== null}
        onClose={() => setShowEnableWarning(null)}
        onConfirm={() => {
          if (showEnableWarning === "send_to_extension") {
            void updateSetting("send_to_extension_enabled", true);
          } else if (showEnableWarning === "send_to_extension_with_selection") {
            void updateSetting("send_to_extension_with_selection_enabled", true);
          } else if (showEnableWarning === "send_screenshot_to_extension") {
            if (supportsScreenshotCapture) {
              void updateSetting("send_screenshot_to_extension_enabled", true);
            }
          }
        }}
        title={showEnableWarning ? t(`settings.general.shortcut.bindings.${showEnableWarning}.enable.warning.title`) : ""}
        message={getEnableWarningMessage()}
        confirmText={showEnableWarning ? t(`settings.general.shortcut.bindings.${showEnableWarning}.enable.warning.confirm`) : ""}
        variant="warning"
      />
    </div>
  );
};
