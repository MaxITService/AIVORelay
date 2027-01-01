//! Error overlay handling for Remote STT API
//! Fork-specific file: Provides error categorization and overlay control for transcription errors.
//!
//! This module handles error states with automatic categorization (TLS, timeout, network, etc.).
//! Note: The "sending" state is handled by overlay.rs for consistency with other overlay states.

use crate::managers::remote_stt::ELEVENLABS_ZERO_RETENTION_HINT;
use crate::native_overlay;
use crate::overlay;
use crate::tray::{change_tray_icon, TrayIconState};
use serde::Serialize;
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

const DEFAULT_ERROR_OVERLAY_AUTO_HIDE_MS: u64 = 3500;
const MAX_ERROR_OVERLAY_AUTO_HIDE_MS: u64 = 100_000;

static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);
static ERROR_OVERLAY_AUTO_HIDE_MS: AtomicU64 = AtomicU64::new(DEFAULT_ERROR_OVERLAY_AUTO_HIDE_MS);
/// The most recent error presentation, so its close button can only hide the
/// overlay while that presentation still owns the window.
static ERROR_OVERLAY_OWNER: Mutex<Option<ErrorOverlayOwner>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct ErrorOverlayOwner {
    generation: u64,
    retry_session_id: Option<u64>,
    notice_id: Option<u64>,
}

/// Invalidate pending error auto-hide timers.
/// Call this when showing any non-error overlay state.
pub fn invalidate_error_overlay_auto_hide() -> u64 {
    let generation = OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    crate::actions::clear_any_ready_remote_recording_retry();
    generation
}

fn reserve_overlay_generation(generation: &AtomicU64, expected: u64) -> Option<u64> {
    let next = expected.checked_add(1)?;
    generation.compare_exchange(expected, next, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| next)
}

/// A delayed processing transition must not invalidate a newer error's timer.
pub(crate) fn advance_overlay_generation_if_matches(expected: u64) -> Option<u64> {
    let generation = reserve_overlay_generation(&OVERLAY_GENERATION, expected)?;
    crate::actions::clear_any_ready_remote_recording_retry();
    Some(generation)
}

/// Reserve a generation for a native notice pill without clearing ready retries.
pub(crate) fn advance_overlay_generation_for_notice() -> u64 {
    OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1
}

pub(crate) fn advance_overlay_generation_for_notice_if_matches(expected: u64) -> Option<u64> {
    reserve_overlay_generation(&OVERLAY_GENERATION, expected)
}

pub fn current_recording_overlay_generation() -> u64 {
    OVERLAY_GENERATION.load(Ordering::SeqCst)
}

// A synchronous UI-thread hide can overtake a worker's queued show within
// the same generation. Only compare tickets that actually reached the UI.
static NATIVE_UPDATE_TICKET: AtomicU64 = AtomicU64::new(0);
static NATIVE_LAST_APPLIED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// A guarded update already owns its place in the order. A hide inside it
    /// must not take a newer ticket and outrank a show that is still queued.
    static IN_GUARDED_UPDATE: Cell<bool> = const { Cell::new(false) };
}

/// Queue a hide that only a later presentation can cancel. Transitions that
/// advance the generation without presenting must not leave the overlay up.
#[cfg(windows)]
pub(crate) fn run_native_overlay_hide<F>(app: &AppHandle, action: F) -> bool
where
    F: FnOnce() + Send + 'static,
{
    if IN_GUARDED_UPDATE.get() {
        action();
        return true;
    }
    let ticket = NATIVE_UPDATE_TICKET.fetch_add(1, Ordering::SeqCst) + 1;
    app.run_on_main_thread(move || {
        if claim_native_update(&NATIVE_LAST_APPLIED, ticket) {
            action();
        }
    })
    .inspect_err(|error| log::warn!("Failed to queue native overlay hide: {error}"))
    .is_ok()
}

fn claim_native_update(last: &AtomicU64, ticket: u64) -> bool {
    last.fetch_max(ticket, Ordering::SeqCst) < ticket
}

/// Serialize guarded window operations on the UI thread. A worker must never
/// hold an overlay lock while a Tauri window getter waits for that thread.
/// Recheck ownership when the task executes, since it may become stale in the
/// queue. True means the task was accepted, not necessarily that it ran.
pub(crate) fn run_recording_overlay_update<F>(
    app: &AppHandle,
    expected_generation: u64,
    action: F,
) -> bool
where
    F: FnOnce(&AppHandle) + Send + 'static,
{
    if OVERLAY_GENERATION.load(Ordering::SeqCst) != expected_generation {
        return false;
    }

    let ticket = native_overlay::active()
        .then(|| NATIVE_UPDATE_TICKET.fetch_add(1, Ordering::SeqCst) + 1);
    let app_clone = app.clone();
    if let Err(error) = app.run_on_main_thread(move || {
        if OVERLAY_GENERATION.load(Ordering::SeqCst) == expected_generation
            && ticket.is_none_or(|t| claim_native_update(&NATIVE_LAST_APPLIED, t))
        {
            let outer = IN_GUARDED_UPDATE.replace(true);
            action(&app_clone);
            IN_GUARDED_UPDATE.set(outer);
        }
    }) {
        log::warn!("Failed to queue recording overlay update: {error}");
        return false;
    }
    true
}

pub fn hide_recording_overlay_if_generation_matches(
    app: &AppHandle,
    expected_generation: u64,
) -> bool {
    run_recording_overlay_update(app, expected_generation, |app| {
        overlay::hide_recording_overlay(app);
        change_tray_icon(app, TrayIconState::Idle);
    })
}

/// Start the timeout after showing the overlay, and the fade delay after its
/// hide event actually runs. Both timer stages must recheck ownership on the UI
/// thread so an older notification cannot hide a new recording.
pub(crate) fn schedule_recording_overlay_auto_hide<F>(
    app: &AppHandle,
    expected_generation: u64,
    auto_hide_ms: u64,
    after_hide: F,
) where
    F: FnOnce(&AppHandle) + Send + 'static,
{
    let app_clone = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(auto_hide_ms));
        run_recording_overlay_update(&app_clone, expected_generation, move |app| {
            let hide_delay_ms = if native_overlay::active() {
                native_overlay::hide(app, false);
                native_overlay::FADE_MS
            } else {
                if let Some(window) = app.get_webview_window("recording_overlay") {
                    overlay::emit_webview_hide(&window);
                }
                overlay::recording_overlay_exit_hide_delay_ms(
                    crate::settings::get_settings(app).recording_overlay_exit_animation,
                )
                .max(300)
            };
            let app_clone = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(hide_delay_ms));
                run_recording_overlay_update(&app_clone, expected_generation, move |app| {
                    overlay::hide_recording_overlay_immediately(app);
                    after_hide(app);
                });
            });
        });
    });
}

pub fn get_error_overlay_auto_hide_ms() -> u64 {
    ERROR_OVERLAY_AUTO_HIDE_MS.load(Ordering::SeqCst)
}

pub fn set_error_overlay_auto_hide_ms(ms: u64) -> u64 {
    let normalized = ms.min(MAX_ERROR_OVERLAY_AUTO_HIDE_MS);
    ERROR_OVERLAY_AUTO_HIDE_MS.store(normalized, Ordering::SeqCst);
    normalized
}

/// Error categories for overlay display
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub enum OverlayErrorCategory {
    Auth,
    RateLimited,
    Billing,
    BadRequest,
    TlsCertificate,
    TlsHandshake,
    Timeout,
    NetworkError,
    ServerError,
    ParseError,
    ExtensionOffline,
    MicrophoneUnavailable,
    ModelDownloading,
    LanguageDetectorDownloading,
    LanguageDetectorMissing,
    NoText,
    GeminiEarlyFinalizationNoText,
    ElevenLabsZeroRetention,
    Unknown,
}

impl OverlayErrorCategory {
    /// Get the display text for this error category (English only)
    pub fn display_text(&self) -> &'static str {
        match self {
            OverlayErrorCategory::Auth => "Authentication failed",
            OverlayErrorCategory::RateLimited => "Rate limit exceeded",
            OverlayErrorCategory::Billing => "Billing required",
            OverlayErrorCategory::BadRequest => "Invalid request",
            OverlayErrorCategory::TlsCertificate => "Certificate error",
            OverlayErrorCategory::TlsHandshake => "Connection failed",
            OverlayErrorCategory::Timeout => "Request timed out",
            OverlayErrorCategory::NetworkError => "Network unavailable",
            OverlayErrorCategory::ServerError => "Server error",
            OverlayErrorCategory::ParseError => "Invalid response",
            OverlayErrorCategory::ExtensionOffline => "Extension offline",
            OverlayErrorCategory::MicrophoneUnavailable => "Mic unavailable",
            OverlayErrorCategory::ModelDownloading => "The STT model is still downloading",
            OverlayErrorCategory::LanguageDetectorDownloading => "The language detector is still downloading",
            OverlayErrorCategory::LanguageDetectorMissing => "Download the language detector before recording",
            OverlayErrorCategory::NoText => "Recording ended, but no transcription text was received.",
            OverlayErrorCategory::GeminiEarlyFinalizationNoText => "Gemini early finalization ended, but no transcription text was received.",
            OverlayErrorCategory::ElevenLabsZeroRetention => "ElevenLabs rejected Zero Retention",
            OverlayErrorCategory::Unknown => "Transcription failed",
        }
    }
}

/// Locale key of the localized title for an error, shared by the native overlay
/// pill, the notice list and the tray.
pub(crate) fn error_title_key(
    category: &OverlayErrorCategory,
    envelope: Option<&OverlayErrorEnvelope>,
) -> &'static str {
    use {OverlayErrorCategory::*, OverlayErrorContext::*};
    let connect = envelope.is_some_and(|e| matches!(e.phase, OverlayErrorPhase::Connect));
    match (envelope.and_then(|e| e.context.as_ref()), category) {
        (Some(SendSelectedText), _) => "overlay.errors.sendSelectedText.title",
        (Some(AiReplace), Auth) => "overlay.errors.aiReplace.authTitle",
        (Some(AiReplace), BadRequest) => "overlay.errors.aiReplace.badRequestTitle",
        (Some(AiReplace), Unknown) => "overlay.errors.aiReplace.genericTitle",
        (_, Auth) => "overlay.errors.auth.title",
        (_, RateLimited) => "overlay.errors.rateLimited.title",
        (_, Billing) => "overlay.errors.billing.title",
        (_, BadRequest) => "overlay.errors.badRequest.title",
        (_, TlsCertificate) => "overlay.errors.tlsCertificate.title",
        (_, TlsHandshake) if connect => "overlay.errors.tlsHandshake.connectTitle",
        (_, TlsHandshake) => "overlay.errors.tlsHandshake.title",
        (_, Timeout) if connect => "overlay.errors.timeout.connectTitle",
        (_, Timeout) => "overlay.errors.timeout.title",
        (_, NetworkError) if connect => "overlay.errors.network.connectTitle",
        (_, NetworkError) => "overlay.errors.network.title",
        (_, ServerError) => "overlay.errors.server.title",
        (_, ParseError) => "overlay.errors.parse.title",
        (_, ExtensionOffline) => "overlay.errors.extensionOffline.title",
        (_, MicrophoneUnavailable) => "overlay.errors.microphone.title",
        (_, ModelDownloading) => "modelSelector.recordingBlockedDownloadTitle",
        (_, LanguageDetectorDownloading) => "settings.spokenLanguage.blockedDownloadingTitle",
        (_, LanguageDetectorMissing) => "settings.spokenLanguage.blockedMissingTitle",
        (_, NoText) => "overlay.errors.noText.title",
        (_, GeminiEarlyFinalizationNoText) => "overlay.errors.geminiEarlyNoText.title",
        (_, ElevenLabsZeroRetention) => "overlay.errors.elevenLabsZeroRetention.title",
        (_, Unknown) => "overlay.errors.unknown.title",
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayErrorProvider {
    Soniox,
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    OpenAiCompatible,
    Local,
    Extension,
    Unknown,
}

impl OverlayErrorProvider {
    fn code_prefix(&self) -> &'static str {
        match self {
            OverlayErrorProvider::Soniox => "SONIOX",
            OverlayErrorProvider::ElevenLabs => "ELEVENLABS",
            OverlayErrorProvider::OpenAiCompatible => "OPENAI",
            OverlayErrorProvider::Local => "LOCAL",
            OverlayErrorProvider::Extension => "EXT",
            OverlayErrorProvider::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayErrorTransport {
    Ws,
    Http,
    Local,
    Unknown,
}

impl OverlayErrorTransport {
    fn code_suffix(&self) -> &'static str {
        match self {
            OverlayErrorTransport::Ws => "WS",
            OverlayErrorTransport::Http => "HTTP",
            OverlayErrorTransport::Local => "LOCAL",
            OverlayErrorTransport::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayErrorPhase {
    Connect,
    Start,
    Stream,
    Finalize,
    Process,
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayErrorContext {
    AiReplace,
    SendSelectedText,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayConfigurationTarget {
    PostProcessing,
    AiReplace,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OverlayCanonicalErrorCode {
    EAuth,
    EBadRequest,
    EBilling,
    ERateLimit,
    ETimeout,
    ENetwork,
    EServer,
    EParse,
    EExtensionOffline,
    EMicUnavailable,
    EZeroRetention,
    EUnknown,
}

impl OverlayCanonicalErrorCode {
    fn display_text(&self) -> &'static str {
        match self {
            OverlayCanonicalErrorCode::EAuth => "Authentication failed",
            OverlayCanonicalErrorCode::EBadRequest => "Invalid request",
            OverlayCanonicalErrorCode::EBilling => "Billing required",
            OverlayCanonicalErrorCode::ERateLimit => "Rate limit exceeded",
            OverlayCanonicalErrorCode::ETimeout => "Request timed out",
            OverlayCanonicalErrorCode::ENetwork => "Network unavailable",
            OverlayCanonicalErrorCode::EServer => "Server error",
            OverlayCanonicalErrorCode::EParse => "Invalid response",
            OverlayCanonicalErrorCode::EExtensionOffline => "Extension offline",
            OverlayCanonicalErrorCode::EMicUnavailable => "Mic unavailable",
            OverlayCanonicalErrorCode::EZeroRetention => {
                OverlayErrorCategory::ElevenLabsZeroRetention.display_text()
            }
            OverlayCanonicalErrorCode::EUnknown => "Transcription failed",
        }
    }

    fn retryable(&self) -> bool {
        match self {
            OverlayCanonicalErrorCode::EAuth
            | OverlayCanonicalErrorCode::EBadRequest
            | OverlayCanonicalErrorCode::EBilling
            | OverlayCanonicalErrorCode::EZeroRetention
            | OverlayCanonicalErrorCode::EMicUnavailable => false,
            OverlayCanonicalErrorCode::ERateLimit
            | OverlayCanonicalErrorCode::ETimeout
            | OverlayCanonicalErrorCode::ENetwork
            | OverlayCanonicalErrorCode::EServer
            | OverlayCanonicalErrorCode::EParse
            | OverlayCanonicalErrorCode::EExtensionOffline
            | OverlayCanonicalErrorCode::EUnknown => true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct OverlayErrorEnvelope {
    pub provider: OverlayErrorProvider,
    pub transport: OverlayErrorTransport,
    pub canonical_code: OverlayCanonicalErrorCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_code: Option<String>,
    pub phase: OverlayErrorPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<OverlayErrorContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configuration_target: Option<OverlayConfigurationTarget>,
    pub user_message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technical_message: Option<String>,
    pub retryable: bool,
    pub display_code: String,
    pub diagnostic_code: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct OverlayRetryAction {
    pub command: &'static str,
    pub label: &'static str,
}

/// Extended overlay payload with error information
#[derive(Clone, Debug, Serialize)]
pub struct OverlayPayload {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_category: Option<OverlayErrorCategory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_envelope: Option<OverlayErrorEnvelope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_action: Option<OverlayRetryAction>,
}

fn detect_provider(err_lower: &str) -> OverlayErrorProvider {
    if err_lower.contains("waiting for soniox live session completion")
        || err_lower.contains("soniox live session timed out")
        || err_lower.contains("soniox live session join failed")
    {
        OverlayErrorProvider::Local
    } else if err_lower.contains("soniox") {
        OverlayErrorProvider::Soniox
    } else if err_lower.contains("remote stt")
        || err_lower.contains("openai")
        || err_lower.contains("/audio/transcriptions")
        || err_lower.contains("/audio/translations")
    {
        OverlayErrorProvider::OpenAiCompatible
    } else if err_lower.contains("extension offline") || err_lower.contains("connector") {
        OverlayErrorProvider::Extension
    } else if err_lower.contains("microphone")
        || err_lower.contains("mic ")
        || err_lower.contains("recorder")
    {
        OverlayErrorProvider::Local
    } else {
        OverlayErrorProvider::Unknown
    }
}

fn detect_transport(err_lower: &str) -> OverlayErrorTransport {
    if err_lower.contains("waiting for soniox live session completion")
        || err_lower.contains("soniox live session timed out")
        || err_lower.contains("soniox live session join failed")
    {
        return OverlayErrorTransport::Local;
    }

    if err_lower.contains("websocket") || err_lower.contains(" ws ") || err_lower.contains("wss://")
    {
        OverlayErrorTransport::Ws
    } else if err_lower.contains("status=")
        || err_lower.contains("http")
        || err_lower.contains("request failed")
        || err_lower.contains("response")
    {
        OverlayErrorTransport::Http
    } else if err_lower.contains("local")
        || err_lower.contains("microphone")
        || err_lower.contains("recorder")
    {
        OverlayErrorTransport::Local
    } else {
        OverlayErrorTransport::Unknown
    }
}

fn detect_phase(err_lower: &str) -> OverlayErrorPhase {
    if err_lower.contains("connecting") || err_lower.contains("connect to") {
        OverlayErrorPhase::Connect
    } else if err_lower.contains("start request") {
        OverlayErrorPhase::Start
    } else if err_lower.contains("audio chunk")
        || err_lower.contains("stream")
        || err_lower.contains("keepalive")
        || err_lower.contains("read failed")
    {
        OverlayErrorPhase::Stream
    } else if err_lower.contains("finalize")
        || err_lower.contains("completion")
        || err_lower.contains("finished")
        || err_lower.contains("tail")
    {
        OverlayErrorPhase::Finalize
    } else if err_lower.contains("parse")
        || err_lower.contains("json")
        || err_lower.contains("deserialize")
    {
        OverlayErrorPhase::Process
    } else {
        OverlayErrorPhase::Unknown
    }
}

fn extract_http_status_from_slice(text: &str) -> Option<u16> {
    let bytes = text.as_bytes();
    if bytes.len() < 3 {
        return None;
    }

    for i in 0..=(bytes.len() - 3) {
        let b0 = bytes[i];
        let b1 = bytes[i + 1];
        let b2 = bytes[i + 2];
        if !(b0.is_ascii_digit() && b1.is_ascii_digit() && b2.is_ascii_digit()) {
            continue;
        }

        let prev_is_digit = i > 0 && bytes[i - 1].is_ascii_digit();
        let next_is_digit = i + 3 < bytes.len() && bytes[i + 3].is_ascii_digit();
        if prev_is_digit || next_is_digit {
            continue;
        }

        let code = ((b0 - b'0') as u16) * 100 + ((b1 - b'0') as u16) * 10 + (b2 - b'0') as u16;
        // Treat only HTTP error status codes as authoritative.
        if (400..=599).contains(&code) {
            return Some(code);
        }
    }

    None
}

fn extract_3_digit_status_code(err_string: &str) -> Option<u16> {
    let lower = err_string.to_lowercase();
    let markers = ["status=", "status:", "status ", "http ", "http/"];

    for marker in markers {
        let mut search_start = 0usize;
        while search_start < lower.len() {
            let Some(found) = lower[search_start..].find(marker) else {
                break;
            };

            let start = search_start + found + marker.len();
            if let Some(code) = extract_http_status_from_slice(&lower[start..]) {
                return Some(code);
            }
            search_start = start;
        }
    }

    None
}

fn detect_provider_code(err_lower: &str) -> Option<String> {
    if err_lower.contains("rate_limit_exceeded") {
        return Some("rate_limit_exceeded".to_string());
    }
    if err_lower.contains("invalid_request_error") {
        return Some("invalid_request_error".to_string());
    }
    if err_lower.contains("insufficient_quota") {
        return Some("insufficient_quota".to_string());
    }
    if err_lower.contains("invalid_api_key") || err_lower.contains("invalid api key") {
        return Some("invalid_api_key".to_string());
    }
    None
}

fn is_billing_or_quota_error(err_lower: &str) -> bool {
    err_lower.contains("budget exhausted")
        || err_lower.contains("budget exceeded")
        || err_lower.contains("balance exhausted")
        || err_lower.contains("payment required")
        || err_lower.contains("insufficient_quota")
        || err_lower.contains("quota exceeded")
        || err_lower.contains("quota_exceeded")
        || err_lower.contains("exceeded your current quota")
        || err_lower.contains("quota exhausted")
        || err_lower.contains("usage limit")
        || err_lower.contains("usage_limit")
        || err_lower.contains("usagelimitexceeded")
        || err_lower.contains("spend limit")
        || err_lower.contains("spend_limit")
        || err_lower.contains("spending limit")
        || err_lower.contains("billing_hard_limit")
        || err_lower.contains("insufficient credits")
        || err_lower.contains("credit balance")
}

fn detect_canonical_code(
    err_lower: &str,
    status_code: Option<u16>,
    provider: &OverlayErrorProvider,
) -> OverlayCanonicalErrorCode {
    if let Some(status) = status_code {
        return match status {
            401 | 403 => OverlayCanonicalErrorCode::EAuth,
            402 => OverlayCanonicalErrorCode::EBilling,
            408 => OverlayCanonicalErrorCode::ETimeout,
            429 if is_billing_or_quota_error(err_lower) => OverlayCanonicalErrorCode::EBilling,
            429 => OverlayCanonicalErrorCode::ERateLimit,
            400..=499 => OverlayCanonicalErrorCode::EBadRequest,
            500..=599 => OverlayCanonicalErrorCode::EServer,
            _ => OverlayCanonicalErrorCode::EUnknown,
        };
    }

    if err_lower.contains("extension offline") {
        return OverlayCanonicalErrorCode::EExtensionOffline;
    }
    if err_lower.contains("mic unavailable")
        || err_lower.contains("microphone unavailable")
        || err_lower.contains("no input device")
    {
        return OverlayCanonicalErrorCode::EMicUnavailable;
    }
    if err_lower.contains("invalid api key")
        || err_lower.contains("api key expired")
        || err_lower.contains("api key has expired")
        || err_lower.contains("expired api key")
        || err_lower.contains("api_key_expired")
        || err_lower.contains("no api key")
        || err_lower.contains("missing api key")
        || err_lower.contains("api key is missing")
        || err_lower.contains("unauthorized")
        || err_lower.contains("authentication")
    {
        return OverlayCanonicalErrorCode::EAuth;
    }
    if err_lower.contains("invalid request")
        || err_lower.contains("bad request")
        || err_lower.contains("invalid_request_error")
        || err_lower.contains("no model configured")
        || err_lower.contains("no llm provider configured")
        || err_lower.contains("prompt template is empty")
    {
        return OverlayCanonicalErrorCode::EBadRequest;
    }
    if is_billing_or_quota_error(err_lower) {
        return OverlayCanonicalErrorCode::EBilling;
    }
    if err_lower.contains("rate limit")
        || err_lower.contains("rate_limit")
        || err_lower.contains("too many requests")
        || err_lower.contains("concurrent requests")
    {
        return OverlayCanonicalErrorCode::ERateLimit;
    }
    if err_lower.contains("timeout")
        || err_lower.contains("timed out")
        || err_lower.contains("input too slow")
    {
        return OverlayCanonicalErrorCode::ETimeout;
    }
    if err_lower.contains("certificate")
        || err_lower.contains("unknownissuer")
        || err_lower.contains("certnotvalidforname")
        || err_lower.contains("certexpired")
    {
        return OverlayCanonicalErrorCode::ENetwork;
    }
    if err_lower.contains("tls")
        || err_lower.contains("handshake")
        || err_lower.contains("ssl")
        || err_lower.contains("connect")
        || err_lower.contains("connection")
        || err_lower.contains("connection reset")
        || err_lower.contains("resetwithoutclosinghandshake")
        || err_lower.contains("closed before completion")
        || err_lower.contains("closed while")
        || err_lower.contains("broken pipe")
        || err_lower.contains("not connected")
        || err_lower.contains("unexpected eof")
        || err_lower.contains("eof")
        || err_lower.contains("end of file")
        || err_lower.contains("io error")
        || err_lower.contains("socket")
        || err_lower.contains("error sending request")
        || err_lower.contains("aborted")
        || err_lower.contains("network")
        || err_lower.contains("dns")
        || err_lower.contains("resolve")
        || err_lower.contains("unreachable")
    {
        return OverlayCanonicalErrorCode::ENetwork;
    }
    if err_lower.contains("parse")
        || err_lower.contains("json")
        || err_lower.contains("deserialize")
        || err_lower.contains("invalid response")
    {
        return OverlayCanonicalErrorCode::EParse;
    }
    if err_lower.contains("server")
        || err_lower.contains("cannot continue request")
        || err_lower.contains("internal error")
    {
        return OverlayCanonicalErrorCode::EServer;
    }
    if matches!(provider, OverlayErrorProvider::Extension) {
        return OverlayCanonicalErrorCode::EExtensionOffline;
    }

    OverlayCanonicalErrorCode::EUnknown
}

fn canonical_to_category(code: &OverlayCanonicalErrorCode) -> OverlayErrorCategory {
    match code {
        OverlayCanonicalErrorCode::EAuth => OverlayErrorCategory::Auth,
        OverlayCanonicalErrorCode::EBadRequest => OverlayErrorCategory::BadRequest,
        OverlayCanonicalErrorCode::EBilling => OverlayErrorCategory::Billing,
        OverlayCanonicalErrorCode::ERateLimit => OverlayErrorCategory::RateLimited,
        OverlayCanonicalErrorCode::ETimeout => OverlayErrorCategory::Timeout,
        OverlayCanonicalErrorCode::ENetwork => OverlayErrorCategory::NetworkError,
        OverlayCanonicalErrorCode::EServer => OverlayErrorCategory::ServerError,
        OverlayCanonicalErrorCode::EParse => OverlayErrorCategory::ParseError,
        OverlayCanonicalErrorCode::EExtensionOffline => OverlayErrorCategory::ExtensionOffline,
        OverlayCanonicalErrorCode::EMicUnavailable => OverlayErrorCategory::MicrophoneUnavailable,
        OverlayCanonicalErrorCode::EZeroRetention => OverlayErrorCategory::ElevenLabsZeroRetention,
        OverlayCanonicalErrorCode::EUnknown => OverlayErrorCategory::Unknown,
    }
}

fn detect_specific_category(
    err_lower: &str,
    canonical_code: &OverlayCanonicalErrorCode,
) -> OverlayErrorCategory {
    if matches!(canonical_code, OverlayCanonicalErrorCode::EZeroRetention) {
        return OverlayErrorCategory::ElevenLabsZeroRetention;
    }
    if err_lower.contains("certificate")
        || err_lower.contains("unknownissuer")
        || err_lower.contains("certnotvalidforname")
        || err_lower.contains("certexpired")
    {
        return OverlayErrorCategory::TlsCertificate;
    }
    if err_lower.contains("tls")
        || err_lower.contains("handshake")
        || err_lower.contains("ssl")
        || err_lower.contains("secure")
    {
        return OverlayErrorCategory::TlsHandshake;
    }
    canonical_to_category(canonical_code)
}

fn build_display_code(
    provider: &OverlayErrorProvider,
    transport: &OverlayErrorTransport,
    canonical_code: &OverlayCanonicalErrorCode,
    status_code: Option<u16>,
    provider_code: Option<&str>,
) -> String {
    if let Some(code) = status_code {
        return format!(
            "{} {} {}",
            provider.code_prefix(),
            transport.code_suffix(),
            code
        );
    }

    if let Some(raw_code) = provider_code {
        let trimmed = raw_code.trim();
        if !trimmed.is_empty() {
            let short_code = match trimmed {
                "rate_limit_exceeded" => "RATE_LIMIT",
                "invalid_request_error" => "BAD_REQUEST",
                "insufficient_quota" => "BILLING",
                "invalid_api_key" => "AUTH",
                _ => trimmed,
            };
            return format!("{} {}", provider.code_prefix(), short_code.to_uppercase());
        }
    }

    format!("{} {}", provider.code_prefix(), canonical_label(canonical_code))
}

fn canonical_label(canonical_code: &OverlayCanonicalErrorCode) -> &'static str {
    match canonical_code {
        OverlayCanonicalErrorCode::EAuth => "E_AUTH",
        OverlayCanonicalErrorCode::EBadRequest => "E_BADREQ",
        OverlayCanonicalErrorCode::EBilling => "E_BILL",
        OverlayCanonicalErrorCode::ERateLimit => "E_RATE",
        OverlayCanonicalErrorCode::ETimeout => "E_TIMEOUT",
        OverlayCanonicalErrorCode::ENetwork => "E_NET",
        OverlayCanonicalErrorCode::EServer => "E_SERVER",
        OverlayCanonicalErrorCode::EParse => "E_PARSE",
        OverlayCanonicalErrorCode::EExtensionOffline => "E_EXT",
        OverlayCanonicalErrorCode::EMicUnavailable => "E_MIC",
        OverlayCanonicalErrorCode::EZeroRetention => "E_ZERO_RETENTION",
        OverlayCanonicalErrorCode::EUnknown => "E_UNKNOWN",
    }
}

// Resolve before the tooltip is shortened. Provider messages often end in
// "(code: ...)", beyond the tooltip limit. Only show a bounded identifier.
fn overlay_diagnostic_code(
    message: &str,
    status: Option<u16>,
    provider_code: Option<&str>,
    fallback: &str,
) -> String {
    if let Some(status) = status {
        return format!("HTTP {status}");
    }
    static CODE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i-u)\b(?:error_code|code)"?\s*[:=]\s*"?(-[0-9]{1,23}|[a-z0-9][a-z0-9_.-]{0,23})(?:["),}\s]|$)"#,
        ).expect("valid overlay provider code pattern")
    });
    for code in CODE.captures_iter(message) {
        if !code[1].eq_ignore_ascii_case("null") {
            return code[1].to_owned();
        }
    }
    provider_code.unwrap_or(fallback).to_owned()
}

fn sanitize_technical_message(message: &str) -> Option<String> {
    let normalized = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }

    const MAX_CHARS: usize = 86;
    if normalized.chars().count() <= MAX_CHARS {
        return Some(normalized);
    }

    let mut out = String::with_capacity(MAX_CHARS + 3);
    for ch in normalized.chars().take(MAX_CHARS) {
        out.push(ch);
    }
    out.push_str("...");
    Some(out)
}

fn build_error_envelope_from_string(err_string: &str) -> OverlayErrorEnvelope {
    let err_lower = err_string.to_lowercase();
    let transport = detect_transport(&err_lower);
    let status_code = extract_3_digit_status_code(err_string);
    let provider_code = detect_provider_code(&err_lower);
    // Only the ElevenLabs handlers append this hint after a retention rejection.
    let (provider, canonical_code) = if err_string.trim_end().ends_with(ELEVENLABS_ZERO_RETENTION_HINT) {
        (
            OverlayErrorProvider::ElevenLabs,
            OverlayCanonicalErrorCode::EZeroRetention,
        )
    } else {
        let provider = detect_provider(&err_lower);
        let canonical_code = detect_canonical_code(&err_lower, status_code, &provider);
        (provider, canonical_code)
    };
    let phase = detect_phase(&err_lower);
    let user_message = canonical_code.display_text().to_string();
    let display_code = build_display_code(
        &provider,
        &transport,
        &canonical_code,
        status_code,
        provider_code.as_deref(),
    );

    OverlayErrorEnvelope {
        diagnostic_code: overlay_diagnostic_code(
            err_string, status_code, provider_code.as_deref(),
            canonical_label(&canonical_code),
        ),
        provider,
        transport,
        canonical_code: canonical_code.clone(),
        status_code,
        provider_code,
        phase,
        context: None,
        configuration_target: None,
        user_message,
        technical_message: sanitize_technical_message(err_string),
        retryable: canonical_code.retryable(),
        display_code,
    }
}

fn build_default_envelope_from_category(
    category: &OverlayErrorCategory,
    error_message: &str,
) -> OverlayErrorEnvelope {
    let canonical_code = match category {
        OverlayErrorCategory::Auth => OverlayCanonicalErrorCode::EAuth,
        OverlayErrorCategory::RateLimited => OverlayCanonicalErrorCode::ERateLimit,
        OverlayErrorCategory::Billing => OverlayCanonicalErrorCode::EBilling,
        OverlayErrorCategory::BadRequest => OverlayCanonicalErrorCode::EBadRequest,
        OverlayErrorCategory::TlsCertificate
        | OverlayErrorCategory::TlsHandshake
        | OverlayErrorCategory::NetworkError => OverlayCanonicalErrorCode::ENetwork,
        OverlayErrorCategory::Timeout => OverlayCanonicalErrorCode::ETimeout,
        OverlayErrorCategory::ServerError => OverlayCanonicalErrorCode::EServer,
        OverlayErrorCategory::ParseError => OverlayCanonicalErrorCode::EParse,
        OverlayErrorCategory::ExtensionOffline => OverlayCanonicalErrorCode::EExtensionOffline,
        OverlayErrorCategory::MicrophoneUnavailable => OverlayCanonicalErrorCode::EMicUnavailable,
        OverlayErrorCategory::ElevenLabsZeroRetention => OverlayCanonicalErrorCode::EZeroRetention,
        OverlayErrorCategory::ModelDownloading
        | OverlayErrorCategory::LanguageDetectorDownloading
        | OverlayErrorCategory::LanguageDetectorMissing
        | OverlayErrorCategory::NoText
        | OverlayErrorCategory::GeminiEarlyFinalizationNoText
        | OverlayErrorCategory::Unknown => OverlayCanonicalErrorCode::EUnknown,
    };

    let provider = match category {
        OverlayErrorCategory::ExtensionOffline => OverlayErrorProvider::Extension,
        OverlayErrorCategory::ElevenLabsZeroRetention => OverlayErrorProvider::ElevenLabs,
        OverlayErrorCategory::MicrophoneUnavailable
        | OverlayErrorCategory::ModelDownloading
        | OverlayErrorCategory::LanguageDetectorDownloading
        | OverlayErrorCategory::LanguageDetectorMissing => OverlayErrorProvider::Local,
        _ => OverlayErrorProvider::Unknown,
    };
    let transport = if matches!(provider, OverlayErrorProvider::Local) {
        OverlayErrorTransport::Local
    } else {
        OverlayErrorTransport::Unknown
    };

    OverlayErrorEnvelope {
        diagnostic_code: overlay_diagnostic_code(
            error_message, extract_3_digit_status_code(error_message), None,
            canonical_label(&canonical_code),
        ),
        provider: provider.clone(),
        transport: transport.clone(),
        canonical_code: canonical_code.clone(),
        status_code: None,
        provider_code: None,
        phase: OverlayErrorPhase::Unknown,
        context: None,
        configuration_target: None,
        user_message: error_message.to_string(),
        technical_message: sanitize_technical_message(error_message),
        retryable: canonical_code.retryable(),
        display_code: build_display_code(&provider, &transport, &canonical_code, None, None),
    }
}

fn show_error_overlay_internal(
    app: &AppHandle,
    category: OverlayErrorCategory,
    error_message: Option<String>,
    error_envelope: Option<OverlayErrorEnvelope>,
    retry_action: Option<OverlayRetryAction>,
    retry_session_id: Option<u64>,
    auto_hide_ms_override: Option<u64>,
) -> bool {
    // Every branch below moves the tray to Idle, which then shows the error.
    // Clear any deferred notice from the same session before showing this richer error.
    overlay::clear_pending_native_notice();
    let title_key = error_title_key(&category, error_envelope.as_ref());
    // The English category text would only repeat the localized title.
    let detail = error_message.clone().or_else(|| error_envelope.as_ref().map(|e| e.user_message.clone()))
        .filter(|detail| detail != category.display_text());
    let notice_id = crate::notices::raise_with_id_without_native_overlay(app, "dictation", None, "error", category.display_text(),
        Some(title_key), detail, Some("speech"));
    crate::tray::record_tray_error(app, category.display_text(), notice_id);
    let settings = crate::settings::get_settings(app);
    if !settings.error_feedback_enabled || !overlay::recording_overlay_enabled(&settings) {
        // Still need to reset tray icon even if overlay is disabled
        change_tray_icon(app, TrayIconState::Idle);
        if let Some(retry_session_id) = retry_session_id {
            crate::actions::clear_ready_remote_recording_retry_by_id(retry_session_id);
        }
        return false;
    }

    if native_overlay::active() || app.get_webview_window("recording_overlay").is_some() {
        let resolved_error_message =
            error_message.unwrap_or_else(|| category.display_text().to_string());
        let resolved_error_envelope = error_envelope.unwrap_or_else(|| {
            build_default_envelope_from_category(&category, &resolved_error_message)
        });
        let payload = OverlayPayload {
            state: "error".to_string(),
            error_category: Some(category),
            error_message: Some(resolved_error_message),
            error_envelope: Some(resolved_error_envelope),
            retry_action,
        };
        let current_gen = OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut owner) = ERROR_OVERLAY_OWNER.lock() {
            *owner = Some(ErrorOverlayOwner {
                generation: current_gen,
                retry_session_id,
                notice_id,
            });
        }
        let auto_hide_ms = auto_hide_ms_override
            .unwrap_or_else(get_error_overlay_auto_hide_ms)
            .min(MAX_ERROR_OVERLAY_AUTO_HIDE_MS);
        run_recording_overlay_update(app, current_gen, move |app| {
            if native_overlay::active() {
                // Repaste Last also retries in dictation-only mode. Keep the
                // retry entry until the same guarded cleanup as the web UI.
                native_overlay::error(app, &payload);
            } else if let Some(window) = app.get_webview_window("recording_overlay") {
                overlay::set_recording_overlay_error_layout(app);
                overlay::emit_webview_presentation(&window, "show-overlay", payload);
                overlay::show_positioned_recording_overlay_window(app);
            }
            schedule_recording_overlay_auto_hide(
                app,
                current_gen,
                auto_hide_ms,
                move |app| {
                    change_tray_icon(app, TrayIconState::Idle);
                    if let Some(retry_session_id) = retry_session_id {
                        crate::actions::clear_ready_remote_recording_retry_by_id(retry_session_id);
                    }
                },
            );
        })
    } else {
        // If no overlay window, just reset tray icon
        change_tray_icon(app, TrayIconState::Idle);
        if let Some(retry_session_id) = retry_session_id {
            crate::actions::clear_ready_remote_recording_retry_by_id(retry_session_id);
        }
        false
    }
}

/// Hide the error overlay from its close button. Mirrors auto-hide, and only
/// the presentation that showed the error may hide it, so a click that lands
/// after a new recording has taken over the overlay is ignored.
#[tauri::command]
#[specta::specta]
pub fn dismiss_error_overlay(app: AppHandle) {
    let owner = ERROR_OVERLAY_OWNER.lock().ok().and_then(|owner| *owner);
    let Some(owner) = owner else {
        return;
    };

    // The pending auto-hide timer later finds the window already hidden.
    run_recording_overlay_update(&app, owner.generation, move |app| {
        overlay::hide_recording_overlay(app);
        if let Some(id) = owner.notice_id {
            crate::notices::dismiss_by_id(app, id);
        }
        change_tray_icon(app, TrayIconState::Idle);
        if let Some(retry_session_id) = owner.retry_session_id {
            crate::actions::clear_ready_remote_recording_retry_by_id(retry_session_id);
        }
    });
}

/// Show the error overlay state with category and auto-hide after configured duration.
/// Uses the category display text as overlay message.
pub fn show_error_overlay(app: &AppHandle, category: OverlayErrorCategory) {
    show_error_overlay_internal(app, category, None, None, None, None, None);
}

/// Show the error overlay with a specific message and auto-hide after configured duration.
pub fn show_error_overlay_with_message(
    app: &AppHandle,
    category: OverlayErrorCategory,
    message: impl Into<String>,
) {
    show_error_overlay_internal(app, category, Some(message.into()), None, None, None, None);
}

/// Main hook function: handle transcription errors with categorized overlay
///
/// This function:
/// 1. Categorizes the error
/// 2. Shows error overlay for configured duration
/// 3. Auto-hides overlay and resets tray icon
///
/// Note: The existing toast (remote-stt-error event) should still be emitted separately
pub fn handle_transcription_error(app: &AppHandle, err_string: &str) {
    show_categorized_error_overlay(app, err_string);
}

/// Categorize an error message and show the matching error overlay.
pub fn show_categorized_error_overlay(app: &AppHandle, err_string: &str) {
    show_categorized_error_overlay_internal(app, err_string, None, None, None, None);
}

pub fn show_categorized_ai_replace_error_overlay(
    app: &AppHandle,
    err_string: &str,
    uses_post_process_settings: bool,
) {
    let configuration_target = if uses_post_process_settings {
        OverlayConfigurationTarget::PostProcessing
    } else {
        OverlayConfigurationTarget::AiReplace
    };
    show_categorized_error_overlay_internal(
        app,
        err_string,
        None,
        None,
        Some(OverlayErrorContext::AiReplace),
        Some(configuration_target),
    );
}

pub fn handle_transcription_error_with_retry(
    app: &AppHandle,
    err_string: &str,
    retry_session_id: Option<u64>,
) -> bool {
    show_categorized_error_overlay_internal(
        app,
        err_string,
        Some(OverlayRetryAction {
            command: "retry_last_remote_transcription",
            label: "Retry",
        }),
        retry_session_id,
        None,
        None,
    )
}

fn show_categorized_error_overlay_internal(
    app: &AppHandle,
    err_string: &str,
    retry_action: Option<OverlayRetryAction>,
    retry_session_id: Option<u64>,
    context: Option<OverlayErrorContext>,
    configuration_target: Option<OverlayConfigurationTarget>,
) -> bool {
    let mut envelope = build_error_envelope_from_string(err_string);
    let err_lower = err_string.to_lowercase();
    let category = detect_specific_category(&err_lower, &envelope.canonical_code);
    envelope.user_message = category.display_text().to_string();
    envelope.context = context;
    envelope.configuration_target = configuration_target;
    log::error!("Error categorized as {:?}: {}", category, err_string);
    show_error_overlay_internal(
        app,
        category,
        Some(envelope.user_message.clone()),
        Some(envelope),
        retry_action,
        retry_session_id,
        None,
    )
}

pub fn show_send_selected_text_error_overlay(
    app: &AppHandle,
    error_message: &str,
    auto_hide_ms: u64,
) {
    if let Some(session_state) = app.try_state::<crate::session_manager::ManagedSessionState>() {
        let state_guard = crate::session_manager::lock_session_state(
            &session_state,
            "show_send_selected_text_error_overlay",
        );
        if !matches!(*state_guard, crate::session_manager::SessionState::Idle) {
            log::warn!(
                "Send Selected Text error overlay suppressed while the recording overlay is owned by an active dictation session"
            );
            return;
        }
        // The error notice refreshes the tray, which locks the session itself.
        drop(state_guard);
    }

    show_send_selected_text_error_overlay_unchecked(app, error_message, auto_hide_ms);
}

fn show_send_selected_text_error_overlay_unchecked(
    app: &AppHandle,
    error_message: &str,
    auto_hide_ms: u64,
) {
    let technical_message = error_message.trim().to_string();
    let compact_message = {
        const LIMIT: usize = 96;
        let mut characters = technical_message.chars();
        let head = characters.by_ref().take(LIMIT).collect::<String>();
        if characters.next().is_some() {
            format!("{head}...")
        } else {
            head
        }
    };
    let envelope = OverlayErrorEnvelope {
        diagnostic_code: overlay_diagnostic_code(
            &technical_message, extract_3_digit_status_code(&technical_message), None, "SEND_TEXT",
        ),
        provider: OverlayErrorProvider::Local,
        transport: OverlayErrorTransport::Local,
        canonical_code: OverlayCanonicalErrorCode::EUnknown,
        status_code: None,
        provider_code: None,
        phase: OverlayErrorPhase::Process,
        context: Some(OverlayErrorContext::SendSelectedText),
        configuration_target: None,
        user_message: compact_message.clone(),
        technical_message: Some(technical_message),
        retryable: false,
        display_code: "SEND_TEXT".to_string(),
    };
    show_error_overlay_internal(
        app,
        OverlayErrorCategory::Unknown,
        Some(compact_message),
        Some(envelope),
        None,
        None,
        Some(auto_hide_ms.max(1_000)),
    );
}

/// Show error overlay for microphone unavailability.
/// This is called when the microphone cannot be opened (e.g., device busy, permissions, etc.)
pub fn show_mic_error_overlay(app: &AppHandle) {
    log::warn!("Showing microphone error overlay");
    show_error_overlay(app, OverlayErrorCategory::MicrophoneUnavailable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchronous_native_hide_supersedes_a_queued_show_and_vice_versa() {
        let last = AtomicU64::new(0);
        assert!(claim_native_update(&last, 2)); // immediate hide
        assert!(!claim_native_update(&last, 1)); // late show
        assert!(claim_native_update(&last, 4)); // newer presentation
        assert!(!claim_native_update(&last, 3)); // late hide
    }

    #[test]
    fn stale_processing_transition_cannot_claim_an_error_generation() {
        let generation = AtomicU64::new(10);
        let stop_snapshot = generation.load(Ordering::SeqCst);
        let error_generation = generation.fetch_add(1, Ordering::SeqCst) + 1;
        assert_eq!(reserve_overlay_generation(&generation, stop_snapshot), None);
        assert_eq!(generation.load(Ordering::SeqCst), error_generation);
        assert_eq!(reserve_overlay_generation(&generation, error_generation), Some(12));
        assert_eq!(reserve_overlay_generation(&generation, error_generation), None);
    }

    fn categorize_error(err_string: &str) -> OverlayErrorCategory {
        let envelope = build_error_envelope_from_string(err_string);
        let err_lower = err_string.to_lowercase();
        detect_specific_category(&err_lower, &envelope.canonical_code)
    }

    #[test]
    fn elevenlabs_zero_retention_rejection_takes_priority_over_generic_errors() {
        for provider_error in [
            "Zero retention mode was requested (enable_logging=false) but was not applied. Only users from the enterprise or trial tier can use ZRM mode. This session is still being logged.",
            "ElevenLabs HTTP 403: Zero Retention is unavailable on your plan.",
        ] {
            let error = format!("{provider_error} {ELEVENLABS_ZERO_RETENTION_HINT}");
            let envelope = build_error_envelope_from_string(&error);
            assert!(matches!(
                categorize_error(&error),
                OverlayErrorCategory::ElevenLabsZeroRetention
            ));
            assert!(matches!(envelope.provider, OverlayErrorProvider::ElevenLabs));
            assert!(!envelope.retryable);
        }
        assert!(matches!(
            categorize_error("ElevenLabs HTTP 403: invalid API key"),
            OverlayErrorCategory::Auth
        ));
    }

    #[test]
    fn expired_api_keys_are_auth_errors_even_without_a_status() {
        for message in [
            "API key expired. Please renew the API key.",
            "HTTP 401: API key has expired",
            "api_key_expired",
            "Expired API key",
        ] {
            assert!(matches!(categorize_error(message), OverlayErrorCategory::Auth));
        }
    }

    #[test]
    fn test_categorize_tls_certificate() {
        assert!(matches!(
            categorize_error("invalid peer certificate: UnknownIssuer"),
            OverlayErrorCategory::TlsCertificate
        ));
        assert!(matches!(
            categorize_error("certificate has expired"),
            OverlayErrorCategory::TlsCertificate
        ));
    }

    #[test]
    fn test_categorize_timeout() {
        assert!(matches!(
            categorize_error("request timed out"),
            OverlayErrorCategory::Timeout
        ));
    }

    #[test]
    fn test_categorize_network() {
        assert!(matches!(
            categorize_error("error trying to connect"),
            OverlayErrorCategory::NetworkError
        ));
        assert!(matches!(
            categorize_error("dns resolution failed"),
            OverlayErrorCategory::NetworkError
        ));
    }

    #[test]
    fn test_categorize_server() {
        assert!(matches!(
            categorize_error("status=500"),
            OverlayErrorCategory::ServerError
        ));
    }

    #[test]
    fn test_categorize_parse() {
        assert!(matches!(
            categorize_error("failed to parse JSON"),
            OverlayErrorCategory::ParseError
        ));
    }

    #[test]
    fn test_categorize_unknown() {
        assert!(matches!(
            categorize_error("something weird happened"),
            OverlayErrorCategory::Unknown
        ));
    }

    #[test]
    fn test_categorize_auth() {
        assert!(matches!(
            categorize_error(
                "Remote STT failed: status=401 elapsed_ms=123 body_snippet=Unauthorized"
            ),
            OverlayErrorCategory::Auth
        ));
        assert!(matches!(
            categorize_error("Deepgram API key is missing"),
            OverlayErrorCategory::Auth
        ));
        assert!(matches!(
            categorize_error("No API key configured for provider 'OpenAI'"),
            OverlayErrorCategory::Auth
        ));
    }

    #[test]
    fn test_categorize_ai_replace_configuration() {
        assert!(matches!(
            categorize_error("No model configured for provider 'OpenAI'"),
            OverlayErrorCategory::BadRequest
        ));
        assert!(matches!(
            categorize_error("No LLM provider configured"),
            OverlayErrorCategory::BadRequest
        ));
        assert!(matches!(
            categorize_error("AI replace prompt template is empty"),
            OverlayErrorCategory::BadRequest
        ));
    }

    #[test]
    fn test_categorize_rate_limited() {
        assert!(matches!(
            categorize_error(
                "Remote STT failed: status=429 elapsed_ms=123 body_snippet=Rate limit exceeded"
            ),
            OverlayErrorCategory::RateLimited
        ));
        assert!(matches!(
            categorize_error(
                "Rate limit reached for gpt-4o on requests per min (RPM): Limit 500"
            ),
            OverlayErrorCategory::RateLimited
        ));
        assert!(matches!(
            categorize_error("Rate limit reached on tokens per min (TPM)"),
            OverlayErrorCategory::RateLimited
        ));
        assert!(matches!(
            categorize_error("Too many requests (rate_limit_exceeded)"),
            OverlayErrorCategory::RateLimited
        ));
    }

    #[test]
    fn test_categorize_billing_and_quota_limits() {
        for message in [
            "You've hit your usage limit",
            "insufficient_quota",
            "OpenAI API failed: status=429 body=insufficient_quota",
            "quota exceeded",
            "quota exhausted",
            "spending limit",
            "spend limit reached",
            "Your credit balance is too low",
        ] {
            let envelope = build_error_envelope_from_string(message);
            assert!(
                matches!(envelope.canonical_code, OverlayCanonicalErrorCode::EBilling),
                "expected EBilling for {message:?}, got {:?}",
                envelope.canonical_code
            );
            assert!(
                matches!(categorize_error(message), OverlayErrorCategory::Billing),
                "expected Billing category for {message:?}"
            );
            assert!(!envelope.retryable, "expected non-retryable for {message:?}");
        }
    }

    #[test]
    fn overlay_keeps_negative_rpc_codes_without_accepting_arbitrary_flags() {
        let rpc = build_error_envelope_from_string("RPC error (code: -32000)");
        assert_eq!(rpc.diagnostic_code, "-32000");
        assert_eq!(overlay_diagnostic_code("code: -flag", None, None, "E_UNKNOWN"), "E_UNKNOWN");
        assert_eq!(overlay_diagnostic_code("code: -32000", Some(502), None, "E_UNKNOWN"), "HTTP 502");
    }

    #[test]
    fn test_extract_status_code_ignores_non_error_codes_and_finds_first_http_error_code() {
        assert_eq!(
            extract_3_digit_status_code("attempt one status=200 retry status=429"),
            Some(429)
        );
        assert_eq!(
            extract_3_digit_status_code("http/200 upstream recovered"),
            None
        );
    }

    #[test]
    fn test_sanitize_technical_message_collapses_whitespace_and_truncates() {
        let sanitized = sanitize_technical_message(
            "remote   stt\nfailed\twith a very long message that should be truncated once it exceeds the configured limit by quite a bit"
        )
        .expect("sanitized message");

        assert!(sanitized.starts_with("remote stt failed with a very long message"));
        assert!(sanitized.ends_with("..."));
        assert!(sanitized.len() <= 89);
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\t'));
    }

    #[test]
    fn test_build_display_code_prefers_provider_code_alias_mapping() {
        assert_eq!(
            build_display_code(
                &OverlayErrorProvider::OpenAiCompatible,
                &OverlayErrorTransport::Http,
                &OverlayCanonicalErrorCode::ERateLimit,
                None,
                Some("rate_limit_exceeded"),
            ),
            "OPENAI RATE_LIMIT"
        );
    }

    #[test]
    fn test_build_error_envelope_from_string_captures_http_metadata() {
        let envelope = build_error_envelope_from_string(
            "Remote STT request failed: status=429 while calling /audio/transcriptions",
        );

        assert!(matches!(
            envelope.provider,
            OverlayErrorProvider::OpenAiCompatible
        ));
        assert!(matches!(envelope.transport, OverlayErrorTransport::Http));
        assert!(matches!(
            envelope.canonical_code,
            OverlayCanonicalErrorCode::ERateLimit
        ));
        assert_eq!(envelope.status_code, Some(429));
        assert_eq!(envelope.display_code, "OPENAI HTTP 429");
        assert!(envelope.retryable);
    }

    #[test]
    fn test_build_default_envelope_from_category_uses_local_mic_defaults() {
        let envelope = build_default_envelope_from_category(
            &OverlayErrorCategory::MicrophoneUnavailable,
            "Mic unavailable",
        );

        assert!(matches!(envelope.provider, OverlayErrorProvider::Local));
        assert!(matches!(envelope.transport, OverlayErrorTransport::Local));
        assert!(matches!(
            envelope.canonical_code,
            OverlayCanonicalErrorCode::EMicUnavailable
        ));
        assert_eq!(envelope.display_code, "LOCAL E_MIC");
        assert!(!envelope.retryable);
    }
}
