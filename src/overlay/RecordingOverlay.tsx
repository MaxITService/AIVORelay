import { t as uiText } from "i18next";
import { useRecordingModelLoading } from "../hooks/useRecordingModelLoading";
import { emit, listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { type as getOsType } from "@tauri-apps/plugin-os";
import { getCurrentWindow } from "@tauri-apps/api/window";
import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { TFunction } from "i18next";
import { Trans, useTranslation } from "react-i18next";
import { Check, Copy } from "lucide-react";
import {
  MicrophoneIcon,
  TranscriptionIcon,
  CancelIcon,
  SendingIcon,
  ThinkingIcon,
} from "../components/icons";
import "./RecordingOverlay.css";
import { commands, type RecordingOverlayAppearancePayload } from "@/bindings";
import { syncLanguageFromSettings } from "@/i18n";
import {
  normalizeLegacyRecordingOverlayBarStyle,
  normalizeRecordingOverlayAnimatedBorderMode,
  normalizeRecordingOverlayBackgroundMode,
  getRecordingOverlayBarStyle,
  getRecordingOverlayErrorStateStyle,
  getRecordingOverlaySurfaceStyle,
  normalizeRecordingOverlayBarStyle,
  normalizeRecordingOverlayCenterpieceMode,
  normalizeRecordingOverlayColor,
  normalizeRecordingOverlayMaterialMode,
  normalizeRecordingOverlayStatusIconStyle,
  resolveRecordingOverlayStatusIconStyle,
  type RecordingOverlayAnimatedBorderMode,
  type RecordingOverlayBarStyle,
  type RecordingOverlayBackgroundMode,
  type RecordingOverlayCenterpieceMode,
  type RecordingOverlayMaterialMode,
  type RecordingOverlayStatusIconStyle,
  type RecordingOverlayTheme,
} from "./recordingOverlayAppearance";
import {
  RecordingOverlayAnimatedBorder,
  resolveRecordingOverlayFrameRadiusPx,
} from "./RecordingOverlayAnimatedBorder";
import { RecordingOverlayBars } from "./RecordingOverlayBars";
import {
  RecordingOverlayPortal,
  overlayPortalTiltPx,
} from "./RecordingOverlayPortal";
import { RecordingOverlayBackground } from "./RecordingOverlayBackground";
import { RecordingOverlayCenterpiece } from "./RecordingOverlayCenterpiece";
import {
  RecordingOverlayStatusIcon,
  type RecordingOverlayStatusIconTone,
} from "./RecordingOverlayStatusIcon";
import { getRecordingOverlayMotionStyle } from "./recordingOverlayMotion";
import {
  ExtendedOverlayState,
  fallbackCodeFromCategory,
  isExtendedPayload,
  shouldShowCancelControl,
} from "./plus_overlay_states";
import type {
  GeminiLiveCompletionVariant,
  OverlayErrorCategory,
  OverlayErrorContext,
  OverlayErrorEnvelope,
  OverlayErrorPhase,
} from "./plus_overlay_states";
import {
  formatKeyCombination,
  type OSType,
} from "../lib/utils/keyboard";

type RecordingOverlayAppearanceState = RecordingOverlayAppearancePayload & {
  status_icon_color: string;
  cancel_icon_color: string;
  surface_base_color: string;
  body_background_color: string;
  status_icon_style: string;
  show_cancel_button: boolean;
  cancel_button_invisible: boolean;
  decapitalize_indicator_mode: string;
  decapitalize_indicator_custom_text: string;
  decapitalize_indicator_font_family: string;
  decapitalize_indicator_font_size_px: number;
  decapitalize_indicator_color: string;
};

const windowRef = getCurrentWindow();

const COMPACT_ERROR_CODE_MAP: Record<string, string> = {
  E_AUTH: "AUTH",
  E_BADREQ: "BAD_REQ",
  E_BILL: "BILLING",
  E_RATE: "RATE",
  E_TIMEOUT: "TIMEOUT",
  E_NET: "NET",
  E_SERVER: "SERVER",
  E_PARSE: "PARSE",
  E_EXT: "EXT",
  E_MIC: "MIC",
  E_ZERO_RETENTION: "ZRM",
  E_UNKNOWN: "UNKNOWN",
};

function compactOverlayErrorCode(rawCode: string): string {
  const normalized = rawCode.toUpperCase().replace(/\s+/g, " ").trim();
  const statusMatch = normalized.match(/\b([1-5]\d{2})\b/);
  if (statusMatch) {
    return statusMatch[1];
  }

  const lastToken = normalized.split(" ").pop() ?? normalized;
  if (COMPACT_ERROR_CODE_MAP[lastToken]) {
    return COMPACT_ERROR_CODE_MAP[lastToken];
  }
  if (lastToken.length <= 8) {
    return lastToken;
  }
  return lastToken.slice(0, 8);
}

function compactActiveAppName(rawName: string): string {
  return rawName.trim().replace(/\.exe$/i, "");
}

const OVERLAY_ENTRANCE_ANIMATIONS = [
  "none",
  "spring",
  "blur",
  "rise",
  "island",
  "jelly",
  "portal",
] as const;
const OVERLAY_EXIT_ANIMATIONS = [
  "none",
  "shrink",
  "blur",
  "island",
  "drop",
  "portal",
] as const;

function normalizeOverlayAnimation<T extends string>(
  value: unknown,
  allowed: readonly T[],
  fallback: T,
): T {
  return typeof value === "string" && allowed.includes(value as T)
    ? (value as T)
    : fallback;
}

/**
 * How long the window stays up after a hide. Mirrors
 * recording_overlay_exit_hide_delay_ms (overlay.rs); a rewound entrance must
 * finish within it.
 */
function overlayExitWindowHideMs(exitAnimation: string): number {
  if (exitAnimation === "none") {
    return 0;
  }
  return exitAnimation === "portal" ? 910 : 260;
}

/** The entrance or exit animation still playing on the overlay frame, if any. */
function findRunningOverlayMotion(
  root: HTMLElement | null,
  prefix: "overlay-enter-" | "overlay-exit-",
): CSSAnimation | undefined {
  return root
    ?.getAnimations()
    .find(
      (animation): animation is CSSAnimation =>
        animation instanceof CSSAnimation &&
        animation.animationName.startsWith(prefix) &&
        animation.playState === "running",
    );
}

/** The portal rings' own open/close animations; their sparks are left alone. */
function findRunningOverlayPortalAnimations(): Animation[] {
  return Array.from(
    document.querySelectorAll<SVGSVGElement>(".overlay-portal"),
  ).flatMap((ring) =>
    ring
      .getAnimations()
      .filter((animation) => animation.playState === "running"),
  );
}

type OverlayErrorCopy = {
  title: string;
  hint: React.ReactNode;
};

type OverlaySettingsTarget = {
  section: string;
  targetId?: string | null;
  readyId?: string | null;
  fallbackId?: string | null;
};

const STT_API_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "models",
  targetId: "settings-api-keys",
  readyId: "settings-section-models",
  fallbackId: "settings-section-models",
};

const POST_PROCESSING_API_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "postprocessing",
  targetId: "settings-postprocess-api",
  readyId: "settings-section-postprocessing",
  fallbackId: "settings-section-postprocessing",
};

const AI_REPLACE_API_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "aiReplace",
  targetId: "settings-ai-replace-api",
  readyId: "settings-section-aiReplace",
  fallbackId: "settings-section-aiReplace",
};

const BROWSER_CONNECTOR_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "browserConnector",
  targetId: "settings-connector-status",
  readyId: "settings-section-browserConnector",
  fallbackId: "settings-section-browserConnector",
};

const MICROPHONE_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "general",
  targetId: "settings-microphone-device",
  readyId: "settings-section-general",
  fallbackId: "settings-section-general",
};

const LOGS_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "debug",
  targetId: "settings-log-directory",
  readyId: "settings-section-debug",
  fallbackId: "settings-section-debug",
};

const SEND_SELECTED_TEXT_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "sendSelectedText",
  targetId: "settings-section-sendSelectedText",
  readyId: "settings-section-sendSelectedText",
  fallbackId: "settings-section-sendSelectedText",
};

const SEND_SELECTED_TEXT_HISTORY_SETTINGS_TARGET: OverlaySettingsTarget = {
  section: "sendSelectedText",
  targetId: "settings-selected-text-history-tab",
  readyId: "settings-section-sendSelectedText",
  fallbackId: "settings-section-sendSelectedText",
};

function openSettingsFromOverlay(target: OverlaySettingsTarget): void {
  const sectionAnchorId = `settings-section-${target.section}`;
  void invoke("open_settings_section", {
    section: target.section,
    targetId: target.targetId ?? sectionAnchorId,
    readyId: target.readyId ?? sectionAnchorId,
    fallbackId: target.fallbackId ?? sectionAnchorId,
  })
    .then(() => commands.dismissErrorOverlay())
    .catch((error) => {
      console.error(
        `Failed to open settings section "${target.section}":`,
        error,
      );
    });
}

function createSettingsLinkButton(
  target: OverlaySettingsTarget,
): React.ReactElement {
  return (
    <button
      type="button"
      className="error-settings-link"
      onClick={() => openSettingsFromOverlay(target)}
    />
  );
}

const DEFAULT_OVERLAY_APPEARANCE: RecordingOverlayAppearanceState = {
  custom_enabled: false,
  theme: "classic",
  background_mode: "none",
  material_mode: "liquid_glass",
  centerpiece_mode: "none",
  animated_border_mode: "none",
  accent_color: "#ff4d8d",
  status_icon_color: "#faa2ca",
  cancel_icon_color: "#faa2ca",
  surface_base_color: "#101216",
  body_background_color: "#101216",
  show_status_icon: true,
  status_icon_style: "auto",
  show_cancel_button: true,
  cancel_button_invisible: false,
  bar_count: 9,
  bar_width_px: 6,
  bar_style: "solid",
  show_drag_grip: true,
  entrance_animation: "spring",
  exit_animation: "none",
  audio_reactive_scale: false,
  audio_reactive_scale_max_percent: 12,
  voice_sensitivity_percent: 50,
  animation_softness_percent: 55,
  depth_parallax_percent: 40,
  opacity_percent: 100,
  silence_fade: false,
  silence_opacity_percent: 58,
  decapitalize_indicator_mode: "text",
  decapitalize_indicator_custom_text: "",
  decapitalize_indicator_font_family: "Segoe UI",
  decapitalize_indicator_font_size_px: 11,
  decapitalize_indicator_color: "#72f29a",
  frame_width_px: 172,
  frame_height_px: 36,
};

type OverlayPhysicalPosition = {
  x: number;
  y: number;
};

function normalizeOsType(osType: string): OSType {
  return osType === "macos" || osType === "windows" || osType === "linux"
    ? osType
    : "unknown";
}

async function resolveRepasteShortcutLabel(): Promise<string | null> {
  const result = await commands.getAppSettings();
  if (result.status === "error") {
    return null;
  }

  const binding = result.data.bindings?.repaste_last?.current_binding;
  if (!binding?.trim()) {
    return null;
  }

  try {
    return formatKeyCombination(binding, normalizeOsType(getOsType()));
  } catch (error) {
    console.error("Failed to format repaste shortcut:", error);
    return binding;
  }
}

async function rememberOverlayPhysicalPosition(
  position: OverlayPhysicalPosition,
) {
  await invoke("remember_recording_overlay_window_position", {
    xPx: Math.round(position.x),
    yPx: Math.round(position.y),
  });
}

function getOverlayErrorCopy(
  t: TFunction,
  category?: OverlayErrorCategory,
  envelope?: OverlayErrorEnvelope,
): OverlayErrorCopy {
  const phase: OverlayErrorPhase = envelope?.phase ?? "unknown";
  const isAiReplaceError = envelope?.context === "ai_replace";
  if (envelope?.context === "send_selected_text") {
    const trimmedMessage = envelope.user_message?.trim();
    return {
      title: t(
        "overlay.errors.sendSelectedText.title",
        "Send selected text failed",
      ),
      hint: trimmedMessage ? (
        <>
          {trimmedMessage}{" "}
          <button
            type="button"
            className="error-settings-link"
            onClick={() =>
              openSettingsFromOverlay(SEND_SELECTED_TEXT_SETTINGS_TARGET)
            }
          >
            {t("overlay.errors.openSettings", "Open settings")}
          </button>
        </>
      ) : (
        <Trans
          t={t}
          i18nKey="overlay.errors.sendSelectedText.hint"
          defaults="The full error is available from Copy and <openSettings>History</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(
              SEND_SELECTED_TEXT_HISTORY_SETTINGS_TARGET,
            ),
          }}
        />
      ),
    };
  }
  const usesPostProcessingSettings =
    envelope?.configuration_target === "post_processing";
  const providerSettingsTarget: OverlaySettingsTarget = isAiReplaceError
    ? usesPostProcessingSettings
      ? POST_PROCESSING_API_SETTINGS_TARGET
      : AI_REPLACE_API_SETTINGS_TARGET
    : STT_API_SETTINGS_TARGET;

  if (isAiReplaceError && category === "Auth") {
    return {
      title: t(
        "overlay.errors.aiReplace.authTitle",
        "LLM API key required",
      ),
      hint: usesPostProcessingSettings ? (
        <Trans
          t={t}
          i18nKey="overlay.errors.aiReplace.inheritedAuthHint"
          defaults="Add the inherited API key in <openSettings>LLM Post Processing settings</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(providerSettingsTarget),
          }}
        />
      ) : (
        <Trans
          t={t}
          i18nKey="overlay.errors.aiReplace.separateAuthHint"
          defaults="Add the API key in <openSettings>AI Replace settings</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(providerSettingsTarget),
          }}
        />
      ),
    };
  }

  if (isAiReplaceError && category === "BadRequest") {
    return {
      title: t(
        "overlay.errors.aiReplace.badRequestTitle",
        "LLM request rejected",
      ),
      hint: usesPostProcessingSettings ? (
        <Trans
          t={t}
          i18nKey="overlay.errors.aiReplace.inheritedBadRequestHint"
          defaults="Check the inherited provider and model in <openSettings>LLM Post Processing settings</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(providerSettingsTarget),
          }}
        />
      ) : (
        <Trans
          t={t}
          i18nKey="overlay.errors.aiReplace.separateBadRequestHint"
          defaults="Check the provider and model in <openSettings>AI Replace settings</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(providerSettingsTarget),
          }}
        />
      ),
    };
  }

  if (isAiReplaceError && (!category || category === "Unknown")) {
    return {
      title: t(
        "overlay.errors.aiReplace.genericTitle",
        "AI Replace failed",
      ),
      hint: (
        <Trans
          t={t}
          i18nKey="overlay.errors.aiReplace.genericHint"
          defaults="Try again. Hover for details or <openSettings>check the logs</openSettings>."
          components={{
            openSettings: createSettingsLinkButton(LOGS_SETTINGS_TARGET),
          }}
        />
      ),
    };
  }

  switch (category) {
    case "ModelDownloading":
      return { title: t("modelSelector.recordingBlockedDownloadTitle"), hint: t("settings.spokenLanguage.modelDownloadHint") };
    case "LanguageDetectorDownloading":
      return { title: t("settings.spokenLanguage.blockedDownloadingTitle"), hint: t("settings.spokenLanguage.blockedDownloadingDescription") };
    case "LanguageDetectorMissing":
      return { title: t("settings.spokenLanguage.blockedMissingTitle"), hint: t("settings.spokenLanguage.blockedMissingDescription") };
    case "NoText":
      return {
        title: t("overlay.errors.noText.title", "No transcription received"),
        hint: t(
          "overlay.errors.noText.hint",
          "Recording ended, but no transcription text was received.",
        ),
      };
    case "GeminiEarlyFinalizationNoText":
      return {
        title: t("overlay.errors.geminiEarlyNoText.title", "Gemini returned no text"),
        hint: t(
          "overlay.errors.geminiEarlyNoText.hint",
          "Gemini early finalization ended, but no transcription text was received.",
        ),
      };
    case "Auth":
      return {
        title: t("overlay.errors.auth.title", "Check API key"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.auth.hint"
            defaults="Open <openSettings>Settings</openSettings> and verify the API key for this provider."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "RateLimited":
      return {
        title: t("overlay.errors.rateLimited.title", "Rate limit reached"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.rateLimited.hint"
            defaults="Wait a moment and try again, or check <openSettings>provider settings</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "Billing":
      return {
        title: t("overlay.errors.billing.title", "Billing required"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.billing.hint"
            defaults="Check provider balance, quota, subscription, or <openSettings>provider settings</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "BadRequest":
      return {
        title: t("overlay.errors.badRequest.title", "Request rejected"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.badRequest.hint"
            defaults="Check model, server URL, or <openSettings>provider settings</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "TlsCertificate":
      return {
        title: t("overlay.errors.tlsCertificate.title", "Certificate error"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.tlsCertificate.hint"
            defaults="Check the HTTPS certificate or use a trusted <openSettings>server URL</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "TlsHandshake":
      return {
        title:
          phase === "connect"
            ? t(
                "overlay.errors.tlsHandshake.connectTitle",
                "Secure connection failed",
              )
            : t("overlay.errors.tlsHandshake.title", "Connection lost"),
        hint:
          phase === "connect" ? (
            <Trans
              t={t}
              i18nKey="overlay.errors.tlsHandshake.connectHint"
              defaults="Check <openSettings>server URL</openSettings>, proxy, VPN, or TLS settings."
              components={{
                openSettings: createSettingsLinkButton(providerSettingsTarget),
              }}
            />
          ) : (
            t(
              "overlay.errors.tlsHandshake.hint",
              "The live session stopped. Check internet and start again.",
            )
          ),
      };
    case "Timeout":
      return {
        title:
          phase === "connect"
            ? t("overlay.errors.timeout.connectTitle", "Server took too long")
            : t("overlay.errors.timeout.title", "Request timed out"),
        hint:
          phase === "connect" ? (
            <Trans
              t={t}
              i18nKey="overlay.errors.timeout.connectHint"
              defaults="Check internet or <openSettings>server URL</openSettings> and try again."
              components={{
                openSettings: createSettingsLinkButton(providerSettingsTarget),
              }}
            />
          ) : (
            t(
              "overlay.errors.timeout.hint",
              "Try again when the connection is stable.",
            )
          ),
      };
    case "NetworkError":
      return {
        title:
          phase === "connect"
            ? t("overlay.errors.network.connectTitle", "Can't reach server")
            : t("overlay.errors.network.title", "Connection lost"),
        hint:
          phase === "stream" || phase === "finalize" ? (
            t(
              "overlay.errors.network.streamHint",
              "The live session stopped. Check internet and start again.",
            )
          ) : (
            <Trans
              t={t}
              i18nKey="overlay.errors.network.hint"
              defaults="Check internet, VPN, or <openSettings>server URL</openSettings> and try again."
              components={{
                openSettings: createSettingsLinkButton(providerSettingsTarget),
              }}
            />
          ),
      };
    case "ServerError":
      return {
        title: t("overlay.errors.server.title", "Server error"),
        hint: t(
          "overlay.errors.server.hint",
          "The provider is unavailable right now. Try again soon.",
        ),
      };
    case "ParseError":
      return {
        title: t("overlay.errors.parse.title", "Bad server response"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.parse.hint"
            defaults="Try again or check <openSettings>provider compatibility settings</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(providerSettingsTarget),
            }}
          />
        ),
      };
    case "ExtensionOffline":
      return {
        title: t("overlay.errors.extensionOffline.title", "Extension offline"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.extensionOffline.hint"
            defaults="Reconnect the <openSettings>browser extension</openSettings> and try again."
            components={{
              openSettings: createSettingsLinkButton(
                BROWSER_CONNECTOR_SETTINGS_TARGET,
              ),
            }}
          />
        ),
      };
    case "ElevenLabsZeroRetention":
      return {
        title: t("overlay.errors.elevenLabsZeroRetention.title"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.elevenLabsZeroRetention.hint"
            values={{
              setting: t("settings.advanced.remoteStt.elevenlabs.zeroRetention.title"),
            }}
            components={{
              openSettings: (
                <button
                  type="button"
                  className="error-settings-link"
                  onClick={() => {
                    void commands.openElevenlabsSttSettings()
                      .then((result) => {
                        if (result.status === "error") throw new Error(result.error);
                        return commands.dismissErrorOverlay();
                      })
                      .catch((error) => {
                        console.error("Failed to open ElevenLabs settings:", error);
                      });
                  }}
                />
              ),
            }}
          />
        ),
      };
    case "MicrophoneUnavailable":
      return {
        title: t("overlay.errors.microphone.title", "Microphone unavailable"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.microphone.hint"
            defaults="Check mic access, <openSettings>selected device</openSettings>, or other apps using it."
            components={{
              openSettings: createSettingsLinkButton(
                MICROPHONE_SETTINGS_TARGET,
              ),
            }}
          />
        ),
      };
    case "Unknown":
    default:
      return {
        title: t("overlay.errors.unknown.title", "Transcription failed"),
        hint: (
          <Trans
            t={t}
            i18nKey="overlay.errors.unknown.hint"
            defaults="Try again. If it keeps happening, <openSettings>check the logs</openSettings>."
            components={{
              openSettings: createSettingsLinkButton(LOGS_SETTINGS_TARGET),
            }}
          />
        ),
      };
  }
}

function getOverlayErrorTooltip(
  t: TFunction,
  category?: OverlayErrorCategory,
  envelope?: OverlayErrorEnvelope,
): string | null {
  const technicalMessage = envelope?.technical_message?.trim() || null;
  const shouldShowConfigurationHint =
    envelope?.context === "ai_replace" &&
    (category === "Auth" || category === "BadRequest");
  if (!shouldShowConfigurationHint) {
    return technicalMessage;
  }

  const configurationHint =
    envelope.configuration_target === "post_processing"
      ? t(
          "overlay.errors.aiReplace.inheritedConfigurationTooltip",
          "AI Replace uses Same as Post-Processing. Configure its LLM provider, model, and API key in Settings → LLM Post Processing → API Configuration.",
        )
      : t(
          "overlay.errors.aiReplace.separateConfigurationTooltip",
          "AI Replace uses separate LLM settings. Configure its provider, model, and API key in Settings → AI Replace → AI Replace (Text Selection).",
        );

  return [technicalMessage, configurationHint].filter(Boolean).join("\n\n");
}

const RecordingOverlay: React.FC = () => {
  const { t } = useTranslation();
  const modelLoad = useRecordingModelLoading();
  const [isVisible, setIsVisible] = useState(false);
  // Mirrors isVisible synchronously for event handlers registered once.
  const isVisibleRef = useRef(false);
  const [activeExitAnimation, setActiveExitAnimation] = useState<
    string | null
  >(null);
  // An interrupted entrance or exit plays back from its current frame instead
  // of jumping to the next animation. While the exit runs backwards the frame is
  // visible again and must not replay its entrance.
  const [exitRewinding, setExitRewinding] = useState(false);
  const [entranceRewinding, setEntranceRewinding] = useState(false);
  const [entranceSkipped, setEntranceSkipped] = useState(false);
  const overlayMotionTokenRef = useRef(0);
  // Visibility a flip is heading to; that change keeps the running portal.
  const overlayMotionFlipRef = useRef<boolean | null>(null);
  const exitAnimationRef = useRef<string>(
    DEFAULT_OVERLAY_APPEARANCE.exit_animation,
  );
  const overlayRootRef = useRef<HTMLDivElement>(null);
  const [overlayPortal, setOverlayPortal] = useState<{
    direction: "in" | "out";
    key: number;
    frameHeight: number;
  } | null>(null);
  const overlayPortalKeyRef = useRef(0);
  const [state, setState] = useState<ExtendedOverlayState>("recording");
  const [captureReady, setCaptureReady] = useState(false);
  const recordingSessionIdRef = useRef<number | null>(null);
  const overlayPresentationSequenceRef = useRef(0);
  const [transientMessage, setTransientMessage] = useState<string>("");
  const [decapIndicatorEligible, setDecapIndicatorEligible] = useState(false);
  const [decapIndicatorArmed, setDecapIndicatorArmed] = useState(false);
  const [sharedProfile, setSharedProfile] = useState<string | null>(null);
  const [activeApp, setActiveApp] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [errorModelsTarget, setErrorModelsTarget] = useState<"models" | "detector" | null>(null);
  const [errorHint, setErrorHint] = useState<React.ReactNode>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [errorTechnical, setErrorTechnical] = useState<string | null>(null);
  const [errorContext, setErrorContext] =
    useState<OverlayErrorContext | null>(null);
  const [errorCopied, setErrorCopied] = useState(false);
  const [errorRetryAvailable, setErrorRetryAvailable] = useState(false);
  const [repasteShortcutLabel, setRepasteShortcutLabel] = useState<
    string | null
  >(null);
  const [levels, setLevels] = useState<number[]>(Array(20).fill(0));
  const [appearance, setAppearance] = useState<RecordingOverlayAppearanceState>(
    DEFAULT_OVERLAY_APPEARANCE,
  );
  const [geminiLiveCompletionVariant, setGeminiLiveCompletionVariant] =
    useState<GeminiLiveCompletionVariant>("complete");
  const smoothedLevelsRef = useRef<number[]>(Array(20).fill(0));
  const dragGripStateRef = useRef<{
    armed: boolean;
    sawMove: boolean;
    lastPosition: OverlayPhysicalPosition | null;
    saveTimer: number | null;
  }>({
    armed: false,
    sawMove: false,
    lastPosition: null,
    saveTimer: null,
  });

  useEffect(() => {
    let active = true;
    let unlistenMoved: (() => void) | null = null;
    const unlistenFns: Array<() => void> = [];

    const applyAppearance = (raw: unknown) => {
      if (!active) {
        return;
      }

      let payload = raw;
      if (typeof payload === "string") {
        try {
          payload = JSON.parse(payload);
        } catch {
          return;
        }
      }
      if (!payload || typeof payload !== "object") {
        return;
      }

      const data = payload as Partial<RecordingOverlayAppearanceState> & {
        showDragGrip?: boolean;
      };
      const theme =
        data.theme === "minimal" || data.theme === "glass"
          ? data.theme
          : "classic";

      setAppearance({
        custom_enabled:
          typeof data.custom_enabled === "boolean"
            ? data.custom_enabled
            : DEFAULT_OVERLAY_APPEARANCE.custom_enabled,
        theme,
        background_mode: normalizeRecordingOverlayBackgroundMode(
          data.background_mode,
        ),
        material_mode: normalizeRecordingOverlayMaterialMode(
          data.material_mode,
        ),
        centerpiece_mode: normalizeRecordingOverlayCenterpieceMode(
          data.centerpiece_mode,
        ),
        animated_border_mode: normalizeRecordingOverlayAnimatedBorderMode(
          data.animated_border_mode,
        ),
        accent_color: normalizeRecordingOverlayColor(data.accent_color),
        status_icon_color: normalizeRecordingOverlayColor(
          data.status_icon_color,
          DEFAULT_OVERLAY_APPEARANCE.status_icon_color,
        ),
        cancel_icon_color: normalizeRecordingOverlayColor(
          data.cancel_icon_color,
          DEFAULT_OVERLAY_APPEARANCE.cancel_icon_color,
        ),
        surface_base_color: normalizeRecordingOverlayColor(
          data.surface_base_color,
          DEFAULT_OVERLAY_APPEARANCE.surface_base_color,
        ),
        body_background_color: normalizeRecordingOverlayColor(
          data.body_background_color,
          DEFAULT_OVERLAY_APPEARANCE.body_background_color,
        ),
        show_status_icon:
          typeof data.show_status_icon === "boolean"
            ? data.show_status_icon
            : DEFAULT_OVERLAY_APPEARANCE.show_status_icon,
        status_icon_style: normalizeRecordingOverlayStatusIconStyle(
          data.status_icon_style,
        ),
        show_cancel_button:
          typeof data.show_cancel_button === "boolean"
            ? data.show_cancel_button
            : DEFAULT_OVERLAY_APPEARANCE.show_cancel_button,
        cancel_button_invisible: data.cancel_button_invisible === true,
        bar_count:
          typeof data.bar_count === "number"
            ? Math.max(3, Math.min(16, Math.round(data.bar_count)))
            : DEFAULT_OVERLAY_APPEARANCE.bar_count,
        bar_width_px:
          typeof data.bar_width_px === "number"
            ? Math.max(2, Math.min(12, Math.round(data.bar_width_px)))
            : DEFAULT_OVERLAY_APPEARANCE.bar_width_px,
        bar_style: normalizeRecordingOverlayBarStyle(data.bar_style),
        show_drag_grip:
          typeof data.show_drag_grip === "boolean"
            ? data.show_drag_grip
            : typeof data.showDragGrip === "boolean"
              ? data.showDragGrip
              : DEFAULT_OVERLAY_APPEARANCE.show_drag_grip,
        entrance_animation: normalizeOverlayAnimation(
          data.entrance_animation,
          OVERLAY_ENTRANCE_ANIMATIONS,
          "spring",
        ),
        exit_animation: normalizeOverlayAnimation(
          data.exit_animation,
          OVERLAY_EXIT_ANIMATIONS,
          "none",
        ),
        audio_reactive_scale:
          typeof data.audio_reactive_scale === "boolean"
            ? data.audio_reactive_scale
            : DEFAULT_OVERLAY_APPEARANCE.audio_reactive_scale,
        audio_reactive_scale_max_percent:
          typeof data.audio_reactive_scale_max_percent === "number"
            ? Math.max(
                0,
                Math.min(24, Math.round(data.audio_reactive_scale_max_percent)),
              )
            : DEFAULT_OVERLAY_APPEARANCE.audio_reactive_scale_max_percent,
        voice_sensitivity_percent:
          typeof data.voice_sensitivity_percent === "number"
            ? Math.max(
                0,
                Math.min(100, Math.round(data.voice_sensitivity_percent)),
              )
            : DEFAULT_OVERLAY_APPEARANCE.voice_sensitivity_percent,
        animation_softness_percent:
          typeof data.animation_softness_percent === "number"
            ? Math.max(
                0,
                Math.min(100, Math.round(data.animation_softness_percent)),
              )
            : DEFAULT_OVERLAY_APPEARANCE.animation_softness_percent,
        depth_parallax_percent:
          typeof data.depth_parallax_percent === "number"
            ? Math.max(
                0,
                Math.min(100, Math.round(data.depth_parallax_percent)),
              )
            : DEFAULT_OVERLAY_APPEARANCE.depth_parallax_percent,
        opacity_percent:
          typeof data.opacity_percent === "number"
            ? Math.max(20, Math.min(100, Math.round(data.opacity_percent)))
            : DEFAULT_OVERLAY_APPEARANCE.opacity_percent,
        silence_fade:
          typeof data.silence_fade === "boolean"
            ? data.silence_fade
            : DEFAULT_OVERLAY_APPEARANCE.silence_fade,
        silence_opacity_percent:
          typeof data.silence_opacity_percent === "number"
            ? Math.max(
                20,
                Math.min(100, Math.round(data.silence_opacity_percent)),
              )
            : DEFAULT_OVERLAY_APPEARANCE.silence_opacity_percent,
        decapitalize_indicator_mode:
          data.decapitalize_indicator_mode === "hidden" ||
          data.decapitalize_indicator_mode === "custom"
            ? data.decapitalize_indicator_mode
            : DEFAULT_OVERLAY_APPEARANCE.decapitalize_indicator_mode,
        decapitalize_indicator_custom_text:
          typeof data.decapitalize_indicator_custom_text === "string"
            ? data.decapitalize_indicator_custom_text
            : DEFAULT_OVERLAY_APPEARANCE.decapitalize_indicator_custom_text,
        decapitalize_indicator_font_family:
          typeof data.decapitalize_indicator_font_family === "string" &&
          data.decapitalize_indicator_font_family.trim().length > 0
            ? data.decapitalize_indicator_font_family
            : DEFAULT_OVERLAY_APPEARANCE.decapitalize_indicator_font_family,
        decapitalize_indicator_font_size_px:
          typeof data.decapitalize_indicator_font_size_px === "number"
            ? Math.max(
                6,
                Math.min(
                  48,
                  Math.round(data.decapitalize_indicator_font_size_px),
                ),
              )
            : DEFAULT_OVERLAY_APPEARANCE.decapitalize_indicator_font_size_px,
        decapitalize_indicator_color: normalizeRecordingOverlayColor(
          data.decapitalize_indicator_color,
          DEFAULT_OVERLAY_APPEARANCE.decapitalize_indicator_color,
        ),
        frame_width_px:
          typeof data.frame_width_px === "number"
            ? Math.max(0, Math.round(data.frame_width_px))
            : DEFAULT_OVERLAY_APPEARANCE.frame_width_px,
        frame_height_px:
          typeof data.frame_height_px === "number"
            ? Math.max(0, Math.round(data.frame_height_px))
            : DEFAULT_OVERLAY_APPEARANCE.frame_height_px,
      });
    };

    const refreshAppearance = async () => {
      try {
        applyAppearance(await commands.getRecordingOverlayAppearance());
      } catch {
        // Keep the overlay resilient if settings refresh fails.
      }
    };

    const setup = async () => {
      for (const eventName of [
        "recording-overlay-appearance-update",
        "recording_overlay_appearance_update",
      ]) {
        const unlisten = await listen<unknown>(eventName, (event) => {
          applyAppearance(event.payload);
        });
        if (!active) {
          unlisten();
          return;
        }
        unlistenFns.push(unlisten);
      }

      try {
        unlistenMoved = await windowRef.onMoved(({ payload }) => {
          const dragState = dragGripStateRef.current;
          if (!dragState.armed) {
            return;
          }

          dragState.sawMove = true;
          dragState.lastPosition = {
            x: payload.x,
            y: payload.y,
          };
          if (dragState.saveTimer !== null) {
            window.clearTimeout(dragState.saveTimer);
          }

          dragState.saveTimer = window.setTimeout(async () => {
            const positionToSave = dragState.lastPosition;
            dragState.saveTimer = null;

            if (!positionToSave) {
              return;
            }

            try {
              await rememberOverlayPhysicalPosition(positionToSave);
            } catch (error) {
              console.error(
                "Failed to remember recording overlay position:",
                error,
              );
            }
          }, 180);
        });
        if (!active) unlistenMoved();
      } catch (error) {
        console.error(
          "Failed to subscribe to recording overlay move events:",
          error,
        );
      }
    };

    void refreshAppearance();
    void setup();

    return () => {
      active = false;
      for (const unlisten of unlistenFns) {
        unlisten();
      }
      if (unlistenMoved) {
        unlistenMoved();
      }
      const dragState = dragGripStateRef.current;
      if (dragState.saveTimer !== null) {
        window.clearTimeout(dragState.saveTimer);
        dragState.saveTimer = null;
      }
      dragState.armed = false;
      dragState.sawMove = false;
      dragState.lastPosition = null;
    };
  }, []);

  useEffect(() => {
    exitAnimationRef.current = appearance.exit_animation;
  }, [appearance.exit_animation]);

  const startOverlayPortal = (direction: "in" | "out") => {
    overlayPortalKeyRef.current += 1;
    setOverlayPortal({
      direction,
      key: overlayPortalKeyRef.current,
      frameHeight:
        overlayRootRef.current?.offsetHeight || appearance.frame_height_px,
    });
  };

  const finishOverlayPortal = (key: number) => {
    setOverlayPortal((current) => (current?.key === key ? null : current));
  };

  // Turns the frame's running animation, and the portal that goes with it,
  // around from the current frame. Called from the once-registered listeners,
  // so it only touches refs and state setters.
  const flipOverlayMotion = (
    animation: CSSAnimation,
    playbackRate: number,
    nextVisible: boolean,
    onRewound: () => void,
  ) => {
    const token = ++overlayMotionTokenRef.current;
    const portalKey = overlayPortalKeyRef.current;
    overlayMotionFlipRef.current = nextVisible;
    animation.playbackRate = playbackRate;
    findRunningOverlayPortalAnimations().forEach((ring) => {
      ring.playbackRate = playbackRate;
    });
    if (playbackRate < 0) {
      animation.finished.then(
        () => {
          if (overlayMotionTokenRef.current === token) {
            onRewound();
            finishOverlayPortal(portalKey);
          }
        },
        () => {},
      );
    }
  };

  const presentOverlay = () => {
    if (!isVisibleRef.current) {
      const root = overlayRootRef.current;
      const exit = findRunningOverlayMotion(root, "overlay-exit-");
      const entrance = findRunningOverlayMotion(root, "overlay-enter-");
      setEntranceRewinding(false);
      setExitRewinding(Boolean(exit));
      if (exit) {
        // Come back up out of the exit instead of replaying the entrance.
        setEntranceSkipped(true);
        flipOverlayMotion(exit, -1, true, () => {
          setActiveExitAnimation(null);
          setExitRewinding(false);
        });
      } else if (entrance && entrance.playbackRate < 0) {
        flipOverlayMotion(entrance, 1, true, () => {});
      }
    }
    isVisibleRef.current = true;
    setIsVisible(true);
  };

  const concealOverlay = () => {
    // Only a visible overlay starts an exit; a repeated hide keeps the one
    // already playing.
    if (isVisibleRef.current) {
      const exitAnimation = exitAnimationRef.current;
      const root = overlayRootRef.current;
      const rewindingExit = findRunningOverlayMotion(root, "overlay-exit-");
      const entrance = findRunningOverlayMotion(root, "overlay-enter-");
      const windowHideMs = overlayExitWindowHideMs(exitAnimation);
      const rewindEntrance = !rewindingExit && !!entrance && windowHideMs > 0;
      setExitRewinding(false);
      setEntranceRewinding(rewindEntrance);
      if (rewindingExit) {
        // Fall again from wherever the rewind got to.
        flipOverlayMotion(rewindingExit, 1, false, () => {});
      } else if (entrance && rewindEntrance) {
        // Rewind the entrance, fast enough to finish before the window hides.
        const elapsedMs = Number(entrance.currentTime ?? 0);
        flipOverlayMotion(
          entrance,
          -Math.max(1, elapsedMs / (windowHideMs * 0.85)),
          false,
          () => setEntranceRewinding(false),
        );
      } else {
        setActiveExitAnimation(exitAnimation === "none" ? null : exitAnimation);
      }
    }
    setEntranceSkipped(false);
    isVisibleRef.current = false;
    setIsVisible(false);
  };

  // Only visibility changes open a portal; appearance updates must not replay it.
  useLayoutEffect(() => {
    // A flipped animation keeps its portal, now running the other way.
    const flipped = overlayMotionFlipRef.current === isVisible;
    overlayMotionFlipRef.current = null;
    if (flipped) {
      return;
    }
    if (isVisible) {
      setActiveExitAnimation(null);
      if (appearance.entrance_animation === "portal") {
        startOverlayPortal("in");
      } else {
        setOverlayPortal(null);
      }
    } else if (activeExitAnimation === "portal") {
      startOverlayPortal("out");
    } else {
      setOverlayPortal(null);
    }
  }, [isVisible]);

  // An error usually replaces an already visible overlay, so the entrance
  // class is still applied and would not replay on its own. A running entrance
  // or rewinding exit already brings the frame in.
  const isErrorState = state === "error";
  useLayoutEffect(() => {
    const root = overlayRootRef.current;
    if (
      !isErrorState ||
      !root ||
      findRunningOverlayMotion(root, "overlay-enter-") ||
      findRunningOverlayMotion(root, "overlay-exit-")
    ) {
      return;
    }
    // A frame brought back by a rewound exit has no entrance class yet.
    setEntranceSkipped(false);
    root.style.animationName = "none";
    void root.offsetWidth;
    root.style.animationName = "";
    if (appearance.entrance_animation === "portal") {
      startOverlayPortal("in");
    }
  }, [isErrorState]);

  useEffect(() => {
    let disposed = false;
    let cleanup: (() => void) | undefined;

    const setupEventListeners = async () => {
      // Listen for show-overlay event from Rust
      const unlistenShow = await listen("show-overlay", async (event) => {
        if (disposed) return;
        const presentationSequence = ++overlayPresentationSequenceRef.current;
        const nextState = isExtendedPayload(event.payload)
          ? event.payload.state
          : (event.payload as ExtendedOverlayState);
        // Reset before awaiting language I/O. A fast always-on stream may emit
        // recording-ready while that await is in flight.
        if (nextState === "recording") {
          recordingSessionIdRef.current = isExtendedPayload(event.payload)
            ? (event.payload.recording_session_id ?? null)
            : null;
          setCaptureReady(false);
          smoothedLevelsRef.current = Array(20).fill(0);
          setLevels(Array(20).fill(0));
        } else {
          recordingSessionIdRef.current = null;
        }

        // Shared shortcuts show the arming pulse before a session exists.
        // The actual recording event will sync the language after selection.
        if (nextState !== "recording" || recordingSessionIdRef.current !== null) {
          await syncLanguageFromSettings();
        }
        if (disposed || presentationSequence !== overlayPresentationSequenceRef.current) {
          return;
        }

        const payload = event.payload;
        // Handle both extended payload objects and legacy string payloads
        if (isExtendedPayload(payload)) {
          setState(payload.state);
          setDecapIndicatorEligible(payload.decapitalize_eligible ?? false);
          setDecapIndicatorArmed(payload.decapitalize_armed ?? false);
          setActiveApp(payload.active_app ?? null);
          setSharedProfile(payload.shared_profile ?? null);
          if (payload.state === "error") {
            const envelope = payload.error_envelope;
            const copy = getOverlayErrorCopy(
              t,
              payload.error_category,
              envelope,
            );
            const rawCode =
              envelope?.display_code ||
              fallbackCodeFromCategory(payload.error_category);
            setErrorMessage(copy.title);
            setErrorModelsTarget(payload.error_category === "ModelDownloading" ? "models"
              : payload.error_category === "LanguageDetectorDownloading" || payload.error_category === "LanguageDetectorMissing" ? "detector" : null);
            setErrorHint(copy.hint);
            setErrorCode(compactOverlayErrorCode(rawCode));
            setErrorTechnical(
              getOverlayErrorTooltip(t, payload.error_category, envelope),
            );
            setErrorContext(envelope?.context ?? null);
            setErrorCopied(false);
            setErrorRetryAvailable(Boolean(payload.retry_action));
            if (payload.retry_action) {
              void resolveRepasteShortcutLabel().then(setRepasteShortcutLabel);
            } else {
              setRepasteShortcutLabel(null);
            }
          } else {
            setErrorMessage(null);
            setErrorModelsTarget(null);
            setErrorHint(null);
            setErrorCode(null);
            setErrorTechnical(null);
            setErrorContext(null);
            setErrorCopied(false);
            setErrorRetryAvailable(false);
            setRepasteShortcutLabel(null);
          }
        } else {
          // Legacy string payload (e.g., "recording" or "transcribing")
          setState(payload as ExtendedOverlayState);
          setDecapIndicatorEligible(false);
          setDecapIndicatorArmed(false);
          setErrorMessage(null);
          setErrorModelsTarget(null);
          setErrorHint(null);
          setErrorCode(null);
          setErrorTechnical(null);
          setErrorContext(null);
          setErrorCopied(false);
          setErrorRetryAvailable(false);
          setRepasteShortcutLabel(null);
        }
        presentOverlay();
      });

      const unlistenMessageOverlay = await listen<{
        state:
          | "profile_switch"
          | "microphone_switch"
          | "gemini_live_completion";
        message?: string;
        completionVariant?: GeminiLiveCompletionVariant;
      }>("show-message-overlay", async (event) => {
        if (disposed) return;
        const presentationSequence = ++overlayPresentationSequenceRef.current;
        await syncLanguageFromSettings();
        if (disposed || presentationSequence !== overlayPresentationSequenceRef.current) {
          return;
        }

        setTransientMessage(event.payload.message ?? "");
        setGeminiLiveCompletionVariant(
          event.payload.completionVariant === "partial" ? "partial" : "complete",
        );
        setState(event.payload.state);
        setDecapIndicatorEligible(false);
        setDecapIndicatorArmed(false);
        setErrorMessage(null);
        setErrorModelsTarget(null);
        setErrorHint(null);
        setErrorCode(null);
        setErrorTechnical(null);
        setErrorContext(null);
        setErrorCopied(false);
        setErrorRetryAvailable(false);
        setRepasteShortcutLabel(null);
        presentOverlay();
      });

      // Listen for hide-overlay event from Rust
      const unlistenHide = await listen("hide-overlay", () => {
        if (disposed) return;
        overlayPresentationSequenceRef.current += 1;
        recordingSessionIdRef.current = null;
        concealOverlay();
        setCaptureReady(false);
        setDecapIndicatorEligible(false);
        setDecapIndicatorArmed(false);
        setErrorRetryAvailable(false);
        setRepasteShortcutLabel(null);
      });

      const unlistenReady = await listen<number>(
        "recording-ready",
        (event) => {
          if (!disposed && event.payload === recordingSessionIdRef.current) {
            setCaptureReady(true);
          }
        },
      );

      // Listen for mic-level updates
      const unlistenLevel = await listen<number[]>("mic-level", (event) => {
        const newLevels = event.payload as number[];

        // Apply smoothing to reduce jitter
        const smoothed = smoothedLevelsRef.current.map((prev, i) => {
          const target = newLevels[i] || 0;
          return prev * 0.7 + target * 0.3; // Smooth transition
        });

        smoothedLevelsRef.current = smoothed;
        setLevels(smoothed);
      });

      cleanup = () => {
        unlistenShow();
        unlistenMessageOverlay();
        unlistenHide();
        unlistenReady();
        unlistenLevel();
      };
      if (disposed) cleanup();
      else await emit("recording-overlay-listening");
    };

    void setupEventListeners();

    return () => {
      disposed = true;
      cleanup?.();
    };
  }, [t]);

  useEffect(() => {
    const shouldPoll =
      isVisible &&
      decapIndicatorEligible &&
      state !== "profile_switch" &&
      state !== "microphone_switch" &&
      state !== "gemini_live_completion" &&
      state !== "error";
    if (!shouldPoll) {
      if (!decapIndicatorEligible || !isVisible) {
        setDecapIndicatorArmed(false);
      }
      return;
    }

    let cancelled = false;
    let inFlight = false;

    const refreshArmState = async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const payload = await invoke<{
          decapitalizeEligible: boolean;
          decapitalizeArmed: boolean;
        }>("get_text_replacement_decapitalize_overlay_state");

        if (cancelled) return;
        setDecapIndicatorEligible(payload.decapitalizeEligible);
        setDecapIndicatorArmed(payload.decapitalizeArmed);
      } catch {
        if (cancelled) return;
        setDecapIndicatorEligible(false);
        setDecapIndicatorArmed(false);
      } finally {
        inFlight = false;
      }
    };

    void refreshArmState();
    const intervalId = window.setInterval(() => {
      void refreshArmState();
    }, 250);

    return () => {
      cancelled = true;
      window.clearInterval(intervalId);
    };
  }, [decapIndicatorEligible, isVisible, state]);

  // Stay mounted while an exit or a rewinding entrance plays out.
  if (!isVisible && !activeExitAnimation && !entranceRewinding) return null;

  const overlayTheme = appearance.theme as RecordingOverlayTheme;
  const backgroundMode =
    appearance.background_mode as RecordingOverlayBackgroundMode;
  const materialMode = appearance.material_mode as RecordingOverlayMaterialMode;
  const centerpieceMode =
    appearance.centerpiece_mode as RecordingOverlayCenterpieceMode;
  const animatedBorderMode =
    appearance.animated_border_mode as RecordingOverlayAnimatedBorderMode;
  const customOverlayEnabled = appearance.custom_enabled;
  const barStyle = customOverlayEnabled
    ? (appearance.bar_style as RecordingOverlayBarStyle)
    : normalizeLegacyRecordingOverlayBarStyle(appearance.bar_style);
  const effectiveMaterialMode = customOverlayEnabled
    ? materialMode
    : ("liquid_glass" as RecordingOverlayMaterialMode);
  const effectiveOpacityPercent = customOverlayEnabled
    ? appearance.opacity_percent
    : 100;
  const showDragGrip = appearance.show_drag_grip;
  const showStatusIcon = appearance.show_status_icon;
  const visibleLevels = levels.slice(0, appearance.bar_count);
  const captureArming = state === "recording" && !captureReady;
  const surfaceStyle = getRecordingOverlaySurfaceStyle(
    overlayTheme,
    appearance.accent_color,
    appearance.bar_width_px,
    effectiveOpacityPercent,
    effectiveMaterialMode,
    appearance.surface_base_color,
    appearance.body_background_color,
  );
  const resolvedSurfaceStyle = customOverlayEnabled
    ? surfaceStyle
    : {
        ...surfaceStyle,
        background: "#000000cc",
        borderRadius: "18px",
        border: "none",
        boxShadow: "none",
        backdropFilter: "none",
        WebkitBackdropFilter: "none",
        ["--recording-overlay-accent-glow" as string]: "rgba(0, 0, 0, 0)",
        ["--recording-overlay-accent-glow-strong" as string]:
          "rgba(0, 0, 0, 0)",
        ["--recording-overlay-sheen" as string]: "rgba(0, 0, 0, 0)",
      };
  const motionStyle = getRecordingOverlayMotionStyle({
    isVisible,
    state:
      state === "recording" ||
      state === "sending" ||
      state === "thinking" ||
      state === "finalizing" ||
      state === "transcribing" ||
      state === "error" ||
      state === "profile_switch" ||
      state === "microphone_switch" ||
      state === "gemini_live_completion"
        ? state
        : "transcribing",
    levels: visibleLevels,
    audioReactiveScale: appearance.audio_reactive_scale,
    audioReactiveScaleMaxPercent: appearance.audio_reactive_scale_max_percent,
    voiceSensitivityPercent: appearance.voice_sensitivity_percent,
    animationSoftnessPercent: appearance.animation_softness_percent,
    opacityPercent: appearance.opacity_percent,
    silenceFade: appearance.silence_fade,
    silenceOpacityPercent: appearance.silence_opacity_percent,
  });
  const errorSurfaceStyle = getRecordingOverlayErrorStateStyle(
    effectiveOpacityPercent,
  );
  const statusIconColor = appearance.status_icon_color;
  const cancelIconColor = appearance.cancel_icon_color;
  const decapIndicatorText =
    appearance.decapitalize_indicator_mode === "custom"
      ? appearance.decapitalize_indicator_custom_text.trim() ||
        t("overlay.decapitalizationIndicator", "Decapitalization")
      : t("overlay.decapitalizationIndicator", "Decapitalization");
  const sendingText = t("overlay.sending", "Processing speech...");
  const thinkingText = t("overlay.thinking", "Thinking...");
  const finalizingText = t("overlay.finalizing", "Finalizing...");
  const transcribingText = modelLoad.loading
    ? t("overlay.loadingModel", "Loading model...")
    : t("overlay.transcribing");
  const astraFallbackText = t(
    "overlay.astraFallback",
    "Transcription is continuing through a backup route. If it takes too long, press Cancel.",
  );
  const geminiLiveCompletionText =
    `${t("overlay.geminiLiveCompletion.title", "Gemini Live session completed")} ` +
    `— ${t(
      geminiLiveCompletionVariant === "partial"
        ? "overlay.geminiLiveCompletion.partial"
        : "overlay.geminiLiveCompletion.complete",
      geminiLiveCompletionVariant === "partial"
        ? "The model's time limit was reached. A partial transcript was recovered and saved. Review the last words before continuing."
        : "The model's time limit was reached. Your transcript was finalized and saved. Start a new session to continue.",
    )}`;

  const getIcon = () => {
    switch (state) {
      case "recording":
        return <MicrophoneIcon color={statusIconColor} />;
      case "sending":
        return <SendingIcon color={statusIconColor} />;
      case "thinking":
        return <ThinkingIcon color={statusIconColor} />;
      case "finalizing":
        return <TranscriptionIcon color={statusIconColor} />;
      case "error":
        return (
          <span
            className="overlay-icon-emoji"
            style={{ color: statusIconColor }}
          >
            ❌
          </span>
        );
      case "profile_switch":
        return <TranscriptionIcon color={statusIconColor} />;
      case "microphone_switch":
        return <MicrophoneIcon color={statusIconColor} />;
      case "gemini_live_completion":
        return <TranscriptionIcon color={statusIconColor} />;
      case "transcribing":
      default:
        return <TranscriptionIcon color={statusIconColor} />;
    }
  };

  const statusIconTone: RecordingOverlayStatusIconTone =
    state === "error"
      ? "error"
      : state === "recording"
        ? "recording"
        : state === "profile_switch" || state === "microphone_switch"
          ? "idle"
          : "busy";
  const overlayStateClass =
    state === "recording"
      ? "overlay-state-recording"
      : state === "sending" || state === "thinking" || state === "finalizing"
        ? "overlay-state-busy"
        : state === "error"
          ? "overlay-state-error"
          : state === "astra_fallback"
            ? "overlay-astra-fallback"
            : "overlay-state-idle";
  const handleDragGripPointerDown = (
    event: React.PointerEvent<HTMLButtonElement>,
  ) => {
    if (event.button !== 0) {
      return;
    }

    event.preventDefault();
    event.stopPropagation();

    const dragState = dragGripStateRef.current;
    dragState.armed = true;
    dragState.sawMove = false;
    dragState.lastPosition = null;
    if (dragState.saveTimer !== null) {
      window.clearTimeout(dragState.saveTimer);
      dragState.saveTimer = null;
    }

    void windowRef.startDragging().catch((error) => {
      dragState.armed = false;
      dragState.sawMove = false;
      dragState.lastPosition = null;
      console.error("Failed to start recording overlay dragging:", error);
    });
  };

  const handleDragGripPointerEnd = () => {
    const dragState = dragGripStateRef.current;
    const positionToSave = dragState.sawMove ? dragState.lastPosition : null;

    if (dragState.saveTimer !== null) {
      window.clearTimeout(dragState.saveTimer);
      dragState.saveTimer = null;
    }

    dragState.armed = false;
    dragState.sawMove = false;
    dragState.lastPosition = null;

    if (positionToSave) {
      void rememberOverlayPhysicalPosition(positionToSave).catch((error) => {
        console.error("Failed to remember recording overlay position:", error);
      });
    }
  };

  const handleRetryRemoteTranscription = () => {
    void invoke("retry_last_remote_transcription").catch((error) => {
      console.error("Failed to retry Remote API transcription:", error);
    });
  };

  const handleDismissError = () => {
    void invoke("dismiss_error_overlay").catch((error) => {
      console.error("Failed to dismiss the error overlay:", error);
    });
  };

  const handleCopyError = () => {
    const value = errorTechnical || errorMessage;
    if (!value) return;
    void navigator.clipboard
      .writeText(value)
      .then(() => {
        setErrorCopied(true);
        window.setTimeout(() => setErrorCopied(false), 1600);
      })
      .catch((error) => console.error("Failed to copy overlay error:", error));
  };

  const retryButtonTitle = errorRetryAvailable
    ? [
        repasteShortcutLabel
          ? t("overlay.retryShortcutTooltip", {
              shortcut: repasteShortcutLabel,
              defaultValue: "Press {{shortcut}} to retry without moving focus.",
            })
          : t("overlay.retryShortcutUnavailableTooltip", {
              defaultValue:
                "Use the Repaste Last shortcut to retry without moving focus.",
            }),
        errorTechnical,
      ]
        .filter(Boolean)
        .join("\n")
    : errorTechnical || undefined;
  const retryShortcutText =
    errorRetryAvailable && repasteShortcutLabel
      ? t("overlay.retryWithShortcut", {
          shortcut: repasteShortcutLabel,
          defaultValue: "Retry with {{shortcut}}",
        })
      : null;

  // A rewinding animation keeps its class so the running animation survives.
  const entranceAnimationClass =
    ((isVisible && !entranceSkipped) || entranceRewinding) &&
    appearance.entrance_animation !== "none"
      ? `overlay-enter overlay-enter-${appearance.entrance_animation}`
      : "";
  const exitAnimationClass =
    activeExitAnimation && (!isVisible || exitRewinding)
      ? `overlay-exit overlay-exit-${activeExitAnimation}`
      : "";

  return (
    <div
      ref={overlayRootRef}
      onClick={(event) => {
        if (state === "error" && !(event.target as HTMLElement).closest("button, a, input, select, textarea")) {
          handleDismissError();
        }
      }}
      onAnimationEnd={(event) => {
        if (event.target !== event.currentTarget) {
          return;
        }
        if (event.animationName.startsWith("overlay-exit-")) {
          setActiveExitAnimation(null);
          setExitRewinding(false);
        } else if (event.animationName.startsWith("overlay-enter-")) {
          setEntranceRewinding(false);
        }
      }}
      className={`recording-overlay ${customOverlayEnabled ? "recording-overlay-custom" : "recording-overlay-legacy"} ${overlayStateClass} ${captureArming ? "overlay-capture-arming" : ""} ${isVisible ? "fade-in" : ""} ${entranceAnimationClass} ${exitAnimationClass} ${state === "error" ? "overlay-error" : ""} ${state === "microphone_switch" ? "overlay-microphone-switch" : ""}`}
      style={{
        ...resolvedSurfaceStyle,
        ...(customOverlayEnabled ? motionStyle : {}),
        ...(state === "error" ? errorSurfaceStyle : {}),
        width: `${appearance.frame_width_px}px`,
        height:
          state === "error" || state === "astra_fallback"
            ? undefined
            : `${DEFAULT_OVERLAY_APPEARANCE.frame_height_px}px`,
        minHeight: state === "error" || state === "astra_fallback"
          ? `${appearance.frame_height_px}px`
          : undefined,
        ...({
          "--overlay-portal-tilt": `${overlayPortalTiltPx(appearance.frame_width_px).toFixed(2)}px`,
        } as React.CSSProperties),
      }}
    >
      {customOverlayEnabled && <div className="recording-overlay-sheen" />}
      {customOverlayEnabled && <div className="recording-overlay-vignette" />}
      {overlayPortal &&
        createPortal(
          <RecordingOverlayPortal
            key={overlayPortal.key}
            direction={overlayPortal.direction}
            frameWidth={appearance.frame_width_px}
            frameHeight={overlayPortal.frameHeight}
            onDone={() => finishOverlayPortal(overlayPortal.key)}
          />,
          document.body,
        )}
      {customOverlayEnabled && <div className="recording-overlay-core-glow" />}
      {customOverlayEnabled && <div className="recording-overlay-grain" />}

      {customOverlayEnabled && (
        <RecordingOverlayBackground
          mode={backgroundMode}
          accentColor={appearance.accent_color}
          levels={visibleLevels}
          animationSoftnessPercent={appearance.animation_softness_percent}
          depthParallaxPercent={appearance.depth_parallax_percent}
        />
      )}
      {customOverlayEnabled && (
        <RecordingOverlayCenterpiece
          mode={centerpieceMode}
          accentColor={appearance.accent_color}
          levels={visibleLevels}
          animationSoftnessPercent={appearance.animation_softness_percent}
          depthParallaxPercent={appearance.depth_parallax_percent}
        />
      )}
      {customOverlayEnabled && (
        <RecordingOverlayAnimatedBorder
          mode={animatedBorderMode}
          accentColor={appearance.accent_color}
          levels={visibleLevels}
          animationSoftnessPercent={appearance.animation_softness_percent}
          frameRadiusPx={resolveRecordingOverlayFrameRadiusPx(
            resolvedSurfaceStyle.borderRadius,
          )}
        />
      )}

      {showDragGrip && (
        <div className="recording-overlay-grip-row">
          <button
            type="button"
            className="recording-overlay-grip"
            aria-label={uiText("uiText.Drag_to_move_overlay_eedb3a3")}
            title={uiText("uiText.Drag_to_move_overlay_eedb3a3")}
            onPointerDown={handleDragGripPointerDown}
            onPointerUp={handleDragGripPointerEnd}
            onPointerCancel={handleDragGripPointerEnd}
          >
            {Array.from({ length: 6 }).map((_, index) => (
              <span key={index} className="recording-overlay-grip-dot" />
            ))}
          </button>
        </div>
      )}
      {(() => {
        const hasDecap =
          decapIndicatorEligible &&
          decapIndicatorArmed &&
          appearance.decapitalize_indicator_mode !== "hidden";
        const compactActiveApp = activeApp
          ? compactActiveAppName(activeApp)
          : "";
        const profile = state === "recording" ? sharedProfile : null;
        const hasApp = Boolean(compactActiveApp);
        const showChip =
          (hasDecap || hasApp || profile) &&
          state !== "profile_switch" &&
          state !== "microphone_switch" &&
          state !== "gemini_live_completion" &&
          state !== "error";

        if (!showChip) return null;

        return (
          <div className="overlay-meta-chip">
            {profile && <span className="overlay-chip-app">{profile}</span>}
            {profile && (hasApp || hasDecap) && <span className="overlay-chip-separator">•</span>}
            {hasApp && (
              <span className="overlay-chip-app">{compactActiveApp}</span>
            )}
            {hasApp && hasDecap && (
              <span className="overlay-chip-separator">•</span>
            )}
            {hasDecap && (
              <span
                className="overlay-chip-decap"
                style={{
                  color: appearance.decapitalize_indicator_color,
                  fontFamily: `${appearance.decapitalize_indicator_font_family}, "Segoe UI Emoji", sans-serif`,
                  fontSize: `${appearance.decapitalize_indicator_font_size_px}px`,
                }}
              >
                {decapIndicatorText}
              </span>
            )}
          </div>
        );
      })()}

      <div className="overlay-left">
        {showStatusIcon ? (
          !customOverlayEnabled ? (
            getIcon()
          ) : (
            <RecordingOverlayStatusIcon
              frame={resolveRecordingOverlayStatusIconStyle(
                appearance.status_icon_style as RecordingOverlayStatusIconStyle,
                materialMode,
              )}
              tone={statusIconTone}
              accentColor={appearance.accent_color}
              iconColor={statusIconColor}
            >
              {getIcon()}
            </RecordingOverlayStatusIcon>
          )
        ) : null}
      </div>

      <div className="overlay-middle">
        {captureArming && (
          <div className="recording-arming-wave" aria-hidden="true">
            {Array.from({ length: appearance.bar_count }).map((_, index) => (
              <span key={index} style={{ animationDelay: `${index * 75}ms` }} />
            ))}
          </div>
        )}
        {state === "recording" && captureReady && !customOverlayEnabled && (
          <div className="bars-container">
            {visibleLevels.map((value, index) => (
              <div
                key={index}
                className="bar"
                style={{
                  height: `${Math.min(20, 4 + Math.pow(value, 0.7) * 16)}px`,
                  transition: "height 60ms ease-out, opacity 120ms ease-out",
                  ...getRecordingOverlayBarStyle(
                    barStyle,
                    appearance.accent_color,
                    value,
                    index,
                  ),
                }}
              />
            ))}
          </div>
        )}
        {state === "recording" && captureReady && customOverlayEnabled && (
          <RecordingOverlayBars
            levels={visibleLevels}
            barCount={appearance.bar_count}
            barWidthPx={appearance.bar_width_px}
            accentColor={appearance.accent_color}
            barStyle={barStyle}
            animationSoftnessPercent={appearance.animation_softness_percent}
          />
        )}
        {state === "sending" && (
          <div className="sending-text" title={sendingText}>
            {sendingText}
          </div>
        )}
        {state === "thinking" && (
          <div className="thinking-text" title={thinkingText}>
            {thinkingText}
          </div>
        )}
        {state === "finalizing" && (
          <div className="transcribing-text" title={finalizingText}>
            {finalizingText}
          </div>
        )}
        {state === "transcribing" && (
          <div className="transcribing-text" title={transcribingText}>
            {transcribingText}
          </div>
        )}
        {state === "astra_fallback" && (
          <div className="astra-fallback-message" title={astraFallbackText}>
            {astraFallbackText}
          </div>
        )}
        {state === "error" && (
          <div className="error-copy" title={errorTechnical || undefined}>
            <span className="error-title">
              {errorMessage ||
                t("overlay.errors.unknown.title", "Transcription failed")}
            </span>
            <span className="error-hint">
              {errorHint || (
                <Trans
                  t={t}
                  i18nKey="overlay.errors.unknown.hint"
                  defaults="Try again. If it keeps happening, <openSettings>check the logs</openSettings>."
                  components={{
                    openSettings: createSettingsLinkButton(LOGS_SETTINGS_TARGET),
                  }}
                />
              )}
            </span>
            {retryShortcutText && (
              <span className="error-retry-shortcut">
                {retryShortcutText}
              </span>
            )}
          </div>
        )}
        {state === "profile_switch" && (
          <div className="transcribing-text" title={transientMessage}>
            {transientMessage}
          </div>
        )}
        {state === "gemini_live_completion" && (
          <div className="transcribing-text" title={geminiLiveCompletionText}>
            {geminiLiveCompletionText}
          </div>
        )}
        {state === "microphone_switch" && (
          <div className="microphone-switch-copy">
            <span className="microphone-switch-label">
              {t("settings.sound.microphone.title", "Microphone")}
            </span>
            <span className="microphone-switch-name">{transientMessage}</span>
          </div>
        )}
      </div>

      <div className="overlay-right">
        {/* Show cancel button while recording or processing. */}
        {shouldShowCancelControl(state, appearance.show_cancel_button) && (
          <button
            type="button"
            className={`cancel-button ${customOverlayEnabled ? "" : "cancel-button-legacy"} ${
              appearance.cancel_button_invisible && state !== "astra_fallback" ? "cancel-button--invisible" : ""
            }`}
            aria-label={t("tray.cancel")}
            title={t("tray.cancel")}
            onClick={() => {
              commands.cancelOperation();
            }}
          >
            <CancelIcon color={cancelIconColor} />
          </button>
        )}
        {state === "error" && (
          <div className="error-actions">
            {errorModelsTarget ? (
              <button type="button" className="error-retry-button" onClick={() => {
                void invoke("open_model_downloads", { detector: errorModelsTarget === "detector" });
                handleDismissError();
              }}>{t("sidebar.models")}</button>
            ) : errorRetryAvailable ? (
              <button
                type="button"
                className="error-retry-button"
                title={retryButtonTitle}
                onClick={handleRetryRemoteTranscription}
              >
                {t("common.retry", "Retry")}
              </button>
            ) : errorContext === "send_selected_text" ? (
              <button
                type="button"
                className="error-copy-button"
                title={t("overlay.errors.copyFullError", "Copy full error")}
                aria-label={t("overlay.errors.copyFullError", "Copy full error")}
                onClick={handleCopyError}
              >
                {errorCopied ? <Check size={12} /> : <Copy size={12} />}
              </button>
            ) : (
              <span
                className="error-code-chip"
                title={errorTechnical || undefined}
              >
                {errorCode || "E_UNKNOWN"}
              </span>
            )}
            {/* The error overlay has no other way to go away before auto-hide. */}
            <button
              type="button"
              className={`cancel-button error-close-button ${customOverlayEnabled ? "" : "cancel-button-legacy"}`}
              title={t("common.close", "Close")}
              aria-label={t("common.close", "Close")}
              onClick={handleDismissError}
            >
              <CancelIcon color={cancelIconColor} />
            </button>
          </div>
        )}
      </div>
    </div>
  );
};

export default RecordingOverlay;
