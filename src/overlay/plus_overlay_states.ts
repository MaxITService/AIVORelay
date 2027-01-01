/**
 * Extended overlay states for Remote STT API
 * Fork-specific file: TypeScript types and utilities for extended overlay states.
 */

/**
 * Extended overlay state type including new states
 */
export type ExtendedOverlayState =
  | "recording"
  | "sending"
  | "transcribing"
  | "astra_fallback"
  | "thinking"
  | "finalizing"
  | "error"
  | "profile_switch"
  | "microphone_switch"
  | "gemini_live_completion";

export type GeminiLiveCompletionVariant = "complete" | "partial";

const CANCELABLE_OVERLAY_STATES: ReadonlySet<ExtendedOverlayState> = new Set([
  "recording",
  "sending",
  "transcribing",
  "astra_fallback",
  "thinking",
  "finalizing",
]);

export function shouldShowCancelControl(
  state: ExtendedOverlayState,
  configuredVisible: boolean,
): boolean {
  return CANCELABLE_OVERLAY_STATES.has(state) &&
    (configuredVisible || state === "astra_fallback");
}

/**
 * Error categories matching Rust OverlayErrorCategory enum
 */
export type OverlayErrorCategory =
  | "Auth"
  | "RateLimited"
  | "Billing"
  | "BadRequest"
  | "TlsCertificate"
  | "TlsHandshake"
  | "Timeout"
  | "NetworkError"
  | "ServerError"
  | "ParseError"
  | "ExtensionOffline"
  | "MicrophoneUnavailable"
  | "ModelDownloading"
  | "LanguageDetectorDownloading"
  | "LanguageDetectorMissing"
  | "NoText"
  | "GeminiEarlyFinalizationNoText"
  | "ElevenLabsZeroRetention"
  | "Unknown";

export type OverlayErrorProvider =
  | "soniox"
  | "elevenlabs"
  | "open_ai_compatible"
  | "local"
  | "extension"
  | "unknown";

export type OverlayErrorTransport = "ws" | "http" | "local" | "unknown";

export type OverlayErrorPhase =
  | "connect"
  | "start"
  | "stream"
  | "finalize"
  | "process"
  | "unknown";

export type OverlayErrorContext = "ai_replace" | "send_selected_text";

export type OverlayConfigurationTarget = "post_processing" | "ai_replace";

export type OverlayCanonicalErrorCode =
  | "E_AUTH"
  | "E_BAD_REQUEST"
  | "E_BILLING"
  | "E_RATE_LIMIT"
  | "E_TIMEOUT"
  | "E_NETWORK"
  | "E_SERVER"
  | "E_PARSE"
  | "E_EXTENSION_OFFLINE"
  | "E_MIC_UNAVAILABLE"
  | "E_ZERO_RETENTION"
  | "E_UNKNOWN";

export interface OverlayErrorEnvelope {
  provider: OverlayErrorProvider;
  transport: OverlayErrorTransport;
  canonical_code: OverlayCanonicalErrorCode;
  status_code?: number;
  provider_code?: string;
  phase: OverlayErrorPhase;
  context?: OverlayErrorContext;
  configuration_target?: OverlayConfigurationTarget;
  user_message: string;
  technical_message?: string;
  retryable: boolean;
  display_code: string;
  diagnostic_code: string;
}

export interface OverlayRetryAction {
  command: string;
  label: string;
}

/**
 * Extended overlay payload with error information
 */
export interface OverlayPayload {
  state: ExtendedOverlayState;
  error_category?: OverlayErrorCategory;
  error_message?: string;
  error_envelope?: OverlayErrorEnvelope;
  retry_action?: OverlayRetryAction;
  decapitalize_eligible?: boolean;
  decapitalize_armed?: boolean;
  recording_session_id?: number;
  active_app?: string | null;
  shared_profile?: string | null;
}

/**
 * Type guard to check if payload is an extended OverlayPayload object
 */
export function isExtendedPayload(payload: unknown): payload is OverlayPayload {
  return (
    typeof payload === "object" &&
    payload !== null &&
    "state" in payload &&
    typeof (payload as OverlayPayload).state === "string"
  );
}

export function fallbackCodeFromCategory(
  category?: OverlayErrorCategory,
): string {
  if (!category) return "E_UNKNOWN";

  const map: Record<OverlayErrorCategory, string> = {
    Auth: "E_AUTH",
    RateLimited: "E_RATE",
    Billing: "E_BILL",
    BadRequest: "E_BADREQ",
    TlsCertificate: "E_NET",
    TlsHandshake: "E_NET",
    Timeout: "E_TIMEOUT",
    NetworkError: "E_NET",
    ServerError: "E_SERVER",
    ParseError: "E_PARSE",
    ExtensionOffline: "E_EXT",
    MicrophoneUnavailable: "E_MIC",
    ModelDownloading: "E_UNKNOWN",
    LanguageDetectorDownloading: "E_UNKNOWN",
    LanguageDetectorMissing: "E_UNKNOWN",
    NoText: "E_UNKNOWN",
    GeminiEarlyFinalizationNoText: "E_UNKNOWN",
    ElevenLabsZeroRetention: "E_ZERO_RETENTION",
    Unknown: "E_UNKNOWN",
  };
  return map[category];
}
