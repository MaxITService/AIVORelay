//! Overlay without WebView: always in dictation-only mode, by choice in
//! normal mode. Presentation stays on Tauri's UI thread.
//! The regular UI can request a temporary demo or a PNG strip of the same painter.
#[cfg(windows)]
pub(crate) mod paint;
#[cfg(windows)]
mod surface;
#[cfg(windows)]
mod window;

#[cfg(windows)]
use crate::plus_overlay_state;
use crate::plus_overlay_state::OverlayPayload;
use crate::settings::{AppSettings, LowMemoryOverlayDesign as Design};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager};
#[cfg(windows)]
use paint::{Painter, Phase};

#[cfg(windows)]
pub(crate) use crate::tray_i18n::overlay_text as text;
#[cfg(windows)]
pub(crate) use window::{dismiss_demo, levels, ready, FADE_MS};

#[cfg(not(windows))]
pub(crate) const FADE_MS: u64 = 0;
#[cfg(not(windows))]
pub(crate) fn text(_: &str, _: &str) -> &'static str { "" }
#[cfg(not(windows))]
pub(crate) fn levels(_: &[f32]) {}
#[cfg(not(windows))]
pub(crate) fn ready(_: u64) {}

static IN_NORMAL_MODE: AtomicBool = AtomicBool::new(false);

pub(crate) fn active() -> bool {
    cfg!(windows)
        && (crate::webview_mode::webviews_disabled() || IN_NORMAL_MODE.load(Ordering::Relaxed))
}

pub(crate) fn init(settings: &AppSettings) {
    IN_NORMAL_MODE.store(settings.low_memory_overlay_in_normal_mode, Ordering::Relaxed);
}

// Keep routing readiness, levels and hides to the same renderer until the
// current presentation ends. A newly built WebView has no listeners yet.
static SWITCH_PENDING: AtomicBool = AtomicBool::new(false);

/// Retry on a fresh UI turn. A hide can run inside a synchronous command,
/// and a Destroyed callback runs inside the window manager's event dispatch.
pub(crate) fn finish_pending_switch(app: &AppHandle) {
    if SWITCH_PENDING.load(Ordering::SeqCst) {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move { apply_normal_mode_setting(&handle) });
    }
}

#[cfg(not(windows))]
pub(crate) fn apply_normal_mode_setting(_: &AppHandle) {}

#[cfg(windows)]
pub(crate) fn apply_normal_mode_setting(app: &AppHandle) {
    if crate::webview_mode::webviews_disabled() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        // Quick toggles can queue out of order, so only the saved value counts.
        let enabled = crate::settings::get_settings(&handle).low_memory_overlay_in_normal_mode;
        let switching = enabled != active();
        // Publish before checking visibility: a worker may hide the WebView.
        SWITCH_PENDING.store(switching, Ordering::SeqCst);
        if !switching || window::presenting() || crate::overlay::recording_webview_shown() {
            return;
        }
        let webview = handle.get_webview_window("recording_overlay");
        if !enabled && webview.is_some() {
            // A previous destroy is asynchronous. Wait for the label to be free.
            return;
        }
        SWITCH_PENDING.store(false, Ordering::SeqCst);
        window::hide(true); // finish any demo or exit animation
        IN_NORMAL_MODE.store(enabled, Ordering::Relaxed);
        if let Some(window) = webview {
            let _ = window.hide();
            let app = handle.clone();
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    finish_pending_switch(&app);
                }
            });
            if let Err(error) = window.destroy() {
                log::warn!("Failed to release recording overlay WebView: {error}");
                IN_NORMAL_MODE.store(false, Ordering::Relaxed);
            }
        } else if !enabled {
            crate::overlay::create_recording_overlay(&handle);
            if handle.get_webview_window("recording_overlay").is_none() {
                log::warn!("Failed to rebuild recording overlay WebView, keeping native overlay");
                IN_NORMAL_MODE.store(true, Ordering::Relaxed);
            }
        }
    });
}

/// `None` for an empty value: the design keeps its own colors.
pub(crate) fn parse_color(value: &str) -> Result<Option<u32>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    value
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .map(Some)
        .ok_or_else(|| format!("Invalid overlay color: {value}"))
}

#[cfg(windows)]
type Look = (Design, Option<u32>);

#[cfg(windows)]
fn look(settings: &AppSettings) -> Look {
    let color = parse_color(&settings.low_memory_overlay_color).unwrap_or(None);
    (settings.low_memory_overlay_design, color)
}

#[cfg(windows)]
fn painter((design, color): Look, scale: f32) -> Painter {
    let mut painter = Painter::new(design, scale);
    painter.set_color(color);
    painter
}

#[cfg(windows)]
fn phase(state: &str) -> Phase {
    match state {
        "recording" => Phase::Arming,
        "message" | "astra_fallback" => Phase::Message,
        "error" => Phase::Error,
        _ => Phase::Processing,
    }
}

#[cfg(windows)]
fn error_key(payload: &OverlayPayload) -> &'static str {
    use plus_overlay_state::{OverlayErrorCategory::*, OverlayErrorContext::*, OverlayErrorPhase};
    let category = payload.error_category.as_ref().unwrap_or(&Unknown);
    let envelope = payload.error_envelope.as_ref();
    let connect = envelope.is_some_and(|e| matches!(e.phase, OverlayErrorPhase::Connect));
    match (envelope.and_then(|e| e.context.as_ref()), category) {
        (Some(SendSelectedText), _) => "sendSelectedText.title",
        (Some(AiReplace), Auth) => "aiReplace.authTitle",
        (Some(AiReplace), BadRequest) => "aiReplace.badRequestTitle",
        (Some(AiReplace), Unknown) => "aiReplace.genericTitle",
        (_, Auth) => "auth.title",
        (_, RateLimited) => "rateLimited.title",
        (_, Billing) => "billing.title",
        (_, BadRequest) => "badRequest.title",
        (_, TlsCertificate) => "tlsCertificate.title",
        (_, TlsHandshake) if connect => "tlsHandshake.connectTitle",
        (_, TlsHandshake) => "tlsHandshake.title",
        (_, Timeout) if connect => "timeout.connectTitle",
        (_, Timeout) => "timeout.title",
        (_, NetworkError) if connect => "network.connectTitle",
        (_, NetworkError) => "network.title",
        (_, ServerError) => "server.title",
        (_, ParseError) => "parse.title",
        (_, ExtensionOffline) => "extensionOffline.title",
        (_, MicrophoneUnavailable) => "microphone.title",
        (_, ModelDownloading) => "recordingBlockedDownloadTitle",
        (_, LanguageDetectorDownloading) => "blockedDownloadingTitle",
        (_, LanguageDetectorMissing) => "blockedMissingTitle",
        (_, NoText) => "noText.title",
        (_, GeminiEarlyFinalizationNoText) => "geminiEarlyNoText.title",
        (_, ElevenLabsZeroRetention) => "elevenLabsZeroRetention.title",
        (_, Unknown) => "unknown.title",
    }
}

#[cfg(windows)]
pub(crate) fn error(app: &AppHandle, payload: &OverlayPayload) {
    let language = crate::settings::get_settings(app).app_language;
    present(app, "error", None, text(&language, error_key(payload)).to_string());
}

#[cfg(windows)]
pub(crate) fn present(app: &AppHandle, state: &str, recording: Option<u64>, mut message: String) {
    let settings = crate::settings::get_settings(app);
    if !crate::overlay::recording_overlay_enabled(&settings) {
        return;
    }
    if state == "astra_fallback" {
        message = text(&settings.app_language, "astraFallback").to_string();
    }
    let app = app.clone();
    if let Err(e) = window::show(
        look(&settings), phase(state), recording, message,
        Box::new(move |m, near| crate::overlay::native_overlay_position(&app, m, near)), None,
    ) {
        log::warn!("Failed to show native recording overlay: {e}");
    }
}

#[cfg(windows)]
pub(crate) fn refresh(app: &AppHandle, restyle: bool) {
    let look = restyle.then(|| look(&crate::settings::get_settings(app)));
    let _ = app.run_on_main_thread(move || window::refresh(look));
}

#[cfg(windows)]
pub(crate) fn hide(app: &AppHandle, immediate: bool) {
    if !immediate {
        let handle = app.clone();
        plus_overlay_state::run_native_overlay_hide(app, move || {
            window::hide(false);
            finish_pending_switch(&handle);
        });
        return;
    }
    // Tauri executes inline on the UI thread. A capture worker must wait for
    // the actual HWND to disappear, even if a fade is already in progress.
    let (done, wait) = std::sync::mpsc::channel();
    if plus_overlay_state::run_native_overlay_hide(app, move || {
        window::hide(true);
        let _ = done.send(());
    }) {
        let _ = wait.recv();
        finish_pending_switch(app);
    }
}

#[cfg(not(windows))]
pub(crate) fn error(_: &AppHandle, _: &OverlayPayload) {}
#[cfg(not(windows))]
pub(crate) fn present(_: &AppHandle, _: &str, _: Option<u64>, _: String) {}
#[cfg(not(windows))]
pub(crate) fn refresh(_: &AppHandle, _: bool) {}
#[cfg(not(windows))]
pub(crate) fn hide(_: &AppHandle, _: bool) {}

#[derive(serde::Serialize, specta::Type)]
pub struct LowMemoryOverlayPreview {
    data_url: String,
    frame_count: u32,
    frame_width: u32,
    frame_height: u32,
    frame_duration_ms: u32,
}

#[cfg(windows)]
fn speech(ms: f32) -> [f32; 16] {
    // Match the painter's 1900 ms recording cycle, including the loop seam.
    let t = ms * std::f32::consts::TAU / 1900.;
    let envelope = 0.53 + 0.26 * (3. * t).sin() + 0.17 * (7. * t).cos();
    std::array::from_fn(|i| {
        let x = i as f32 * 0.54;
        envelope * (0.63 + 0.27 * (x - 5. * t).cos() + 0.1 * (3. * x + 8. * t).sin())
    })
}

#[cfg(windows)]
fn preview(look: Look) -> Result<LowMemoryOverlayPreview, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use screenshots::image::{self, ImageEncoder};
    const COUNT: u32 = 38;
    const MS: u32 = 50;
    let mut painter = painter(look, 2.);
    painter.update(0., Phase::Recording, &[]);
    let (w, h) = painter.pixel_size();
    let mut pixels = vec![0; w * h];
    let mut rgba = Vec::with_capacity(w * h * 4 * COUNT as usize);
    // Warm up the attack/release filter for a full cycle before encoding.
    for i in 0..2 * COUNT {
        painter.update(MS as f32, Phase::Recording, &speech(((i % COUNT) * MS) as f32));
        if i < COUNT {
            continue;
        }
        painter.render(&mut pixels);
        for row in pixels.chunks_exact(w) {
            let mut last = [0u8; 4];
            for pixel in row {
                let [b, g, r, a] = pixel.to_le_bytes();
                let straight = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a.max(1) as u32).min(255) as u8;
                let next = [straight(r), straight(g), straight(b), a];
                // Suppress tiny grain differences in the 2x preview to keep
                // the gallery compact. Alpha and the live DIB stay exact.
                if last[3] != a || (0..3).any(|i| last[i].abs_diff(next[i]) > 2) {
                    last = next;
                }
                rgba.extend_from_slice(&last);
            }
        }
    }
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&rgba, w as u32, h as u32 * COUNT, image::ColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(LowMemoryOverlayPreview {
        data_url: format!("data:image/png;base64,{}", STANDARD.encode(png)),
        frame_count: COUNT,
        frame_width: w as u32 / 2,
        frame_height: h as u32 / 2,
        frame_duration_ms: MS,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_low_memory_overlay_preview(
    design: String,
    color: String,
) -> Result<LowMemoryOverlayPreview, String> {
    let design = Design::from_key(&design).ok_or("Invalid low-memory overlay design")?;
    let color = parse_color(&color)?;
    #[cfg(windows)]
    {
        // A whole gallery can mount at once. Bound the scratch space for
        // uncompressed 2x strips, even when many CPU cores are available.
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let _slot = SLOTS.acquire().await.map_err(|e| e.to_string())?;
        tauri::async_runtime::spawn_blocking(move || preview((design, color))).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    Err(format!("Native overlay {design:?} {color:?} requires Windows"))
}

#[tauri::command]
#[specta::specta]
pub async fn show_low_memory_overlay_demo(app: AppHandle, design: String) -> Result<(), String> {
    let design = Design::from_key(&design).ok_or("Invalid low-memory overlay design")?;
    #[cfg(windows)]
    {
        use crate::session_manager::{ManagedSessionState, SessionState};
        let generation = plus_overlay_state::current_recording_overlay_generation();
        let owner = app.clone();
        let (send, receive) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let handle = owner.clone();
            let idle = move || {
                generation == plus_overlay_state::current_recording_overlay_generation()
                    && owner.try_state::<ManagedSessionState>().is_some_and(|state| {
                        state.try_lock().is_ok_and(|s| matches!(*s, SessionState::Idle))
                    })
            };
            let look = look(&crate::settings::get_settings(&handle));
            // SessionState can be idle during a WebView notice or exit animation.
            let webview_visible = handle.get_webview_window("recording_overlay")
                .is_some_and(|window| window.is_visible().unwrap_or(true));
            let result = if idle() && !webview_visible {
                window::show(
                    (design, look.1), Phase::Recording, None, String::new(),
                    Box::new(move |m, near| crate::overlay::native_overlay_position(&handle, m, near)),
                    Some(Box::new(idle)),
                ).map_err(|e| e.to_string())
            } else {
                Err("Recording or processing in progress".into())
            };
            let _ = send.send(result);
        }).map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err(format!("Native overlay {design:?} requires Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn only_first_sample_readiness_enters_recording() {
        assert_eq!(phase("recording"), Phase::Arming);
        for state in ["sending", "transcribing", "thinking", "finalizing"] {
            assert_eq!(phase(state), Phase::Processing);
        }
        assert_eq!(phase("astra_fallback"), Phase::Message);
        assert_eq!(phase("error"), Phase::Error);
    }

    #[test]
    fn colors_are_six_digit_hex_or_empty() {
        assert_eq!(parse_color(""), Ok(None));
        assert_eq!(parse_color("#FF4d8d"), Ok(Some(0xff4d8d)));
        for bad in ["ff4d8d", "#fff", "#+f4d8d", "#ff4d8d00", "red"] {
            assert!(parse_color(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn preview_dimensions_include_both_transparent_margins() {
        let design = Design::default();
        let m = paint::metrics(design, Phase::Recording, 0);
        let mut painter = Painter::new(design, 2.);
        painter.update(0., Phase::Recording, &[]);
        let (w, h) = painter.pixel_size();
        assert_eq!(w as u32, 2 * (m.w + 2 * m.pad));
        assert_eq!(h as u32, 2 * (m.h + 2 * m.pad));
    }
}
