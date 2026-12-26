//! "Unload the interface when the window is closed" (Windows only).
//!
//! The app keeps every feature, but the main window's WebView exists only
//! while the window is open: closing hides it, lets the page finish its work
//! and then destroys it, so WebView2 can leave memory. The next request for
//! the window builds a new one. Auxiliary windows are dropped once idle.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, Manager, WebviewWindow};

use crate::webview_mode::on_demand;

const MAIN: &str = "main";
const OPEN_POLL: Duration = Duration::from_millis(50);
const OPEN_POLL_LIMIT: u32 = 200;
const CREATE_RETRY: Duration = Duration::from_millis(300);
const CREATE_ATTEMPTS: u32 = 4;
const IDLE_POLL: Duration = Duration::from_secs(10);
const IDLE_BEFORE_UNLOAD: Duration = Duration::from_secs(30);

// Hidden browser timers can be throttled to one wake-up a minute. A busy
// page checks in on each pass through the idle loop, even for long jobs.
const FIRST_REPLY: Duration = Duration::from_secs(30);
const BUSY_TIMEOUT: Duration = Duration::from_secs(150);
// Unmount also waits on a page timer before flushing saves and session history.
const UNMOUNT_TIMEOUT: Duration = Duration::from_secs(75);
// Allow for a failed unmount to time out and its replacement to load.
const REQUEST_TIMEOUT: Duration = UNMOUNT_TIMEOUT.saturating_add(FIRST_REPLY);

/// A suspended PC cannot answer IPC. Windows' Instant includes sleep, so
/// recheck deadlines against time awake when a scheduled task runs on resume.
fn awake_time() -> Duration {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn QueryUnbiasedInterruptTime(unbiased_time: *mut u64) -> i32;
        }
        let mut ticks = 0;
        // SAFETY: the OS writes the awake time in 100 ns units to a valid u64.
        if unsafe { QueryUnbiasedInterruptTime(&mut ticks) } != 0 {
            return Duration::from_nanos(ticks.saturating_mul(100));
        }
    }
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed()
}

#[derive(Default)]
enum Phase {
    #[default]
    Open,
    Waiting(Duration),
    Reopening(Duration),
    Unmounting(Duration),
    Destroying,
}

#[derive(Default)]
struct MainWindow {
    revision: u64,
    phase: Phase,
    reopen: bool,
    requests: BTreeMap<String, (Duration, String)>,
    section: Option<String>,
    geometry: Geometry,
    toasts: Option<String>,
    page_loaded: bool,
    voice_results: VecDeque<String>,
}

#[derive(Clone, Copy, Default)]
struct Geometry {
    size: Option<tauri::PhysicalSize<u32>>,
    position: Option<tauri::PhysicalPosition<i32>>,
    maximized: bool,
}

/// The remember-size/position preferences govern the next app launch. In the
/// same session a rebuilt window should behave like the hidden window it replaces.
pub(crate) fn remember_geometry(window: &tauri::Window) {
    if window.is_minimized().unwrap_or(true) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    if maximized {
        lock(&WINDOW).geometry.maximized = true;
        return;
    }
    let size = window.inner_size().ok().filter(|s| s.width > 0 && s.height > 0);
    let position = window.outer_position().ok();
    lock(&WINDOW).geometry = Geometry { size, position, maximized };
}

impl MainWindow {
    fn receives_notices(&self) -> bool {
        self.page_loaded && !matches!(self.phase, Phase::Unmounting(_) | Phase::Destroying)
    }

    fn record_voice_result(&mut self, payload: &str) {
        if self.voice_results.len() == 100 {
            self.voice_results.pop_front();
        }
        self.voice_results.push_back(payload.to_owned());
    }

    fn open(&mut self) -> Option<u64> {
        // Once React starts unmounting, never show its empty frame. Finish
        // releasing it and let Destroyed schedule a fresh window instead.
        if matches!(self.phase, Phase::Unmounting(_) | Phase::Destroying) {
            self.reopen = true;
            return None;
        }
        self.revision += 1;
        if matches!(self.phase, Phase::Waiting(_) | Phase::Reopening(_)) {
            self.phase = Phase::Reopening(awake_time() + FIRST_REPLY);
        }
        Some(self.revision)
    }

    fn close(&mut self, now: Duration) -> Option<u64> {
        self.reopen = false;
        self.requests.clear();
        if matches!(self.phase, Phase::Unmounting(_) | Phase::Destroying) {
            return None;
        }
        self.revision += 1;
        self.phase = Phase::Waiting(now + FIRST_REPLY);
        Some(self.revision)
    }

    fn destroyed(&mut self) -> bool {
        self.phase = Phase::Open;
        std::mem::take(&mut self.reopen)
    }

    fn discard_page(&mut self) {
        self.reopen |= matches!(self.phase, Phase::Reopening(_));
        self.phase = Phase::Destroying;
    }

    fn step(&mut self, step: &str, now: Duration) -> Result<bool, String> {
        match (&self.phase, step) {
            (Phase::Reopening(_), "pending" | "begin") => {
                self.phase = Phase::Open;
                return Ok(false);
            }
            (Phase::Waiting(_), "pending") => self.phase = Phase::Waiting(now + BUSY_TIMEOUT),
            (Phase::Waiting(_), "begin") => self.phase = Phase::Unmounting(now + UNMOUNT_TIMEOUT),
            // The release loop is serial. Only a replacement page can send
            // "pending" after "begin" (renderer crash or failed cleanup).
            // The old page will never send "finish", so release it now.
            (Phase::Unmounting(_), "finish" | "pending") => self.phase = Phase::Destroying,
            (_, "pending" | "begin" | "finish") => return Ok(false),
            _ => return Err(format!("Unknown release step '{step}'")),
        }
        Ok(true)
    }

    fn deadline(&self, revision: u64) -> Option<Duration> {
        if self.revision != revision {
            return None;
        }
        match self.phase {
            Phase::Waiting(deadline) | Phase::Unmounting(deadline) | Phase::Reopening(deadline) => {
                Some(deadline)
            }
            _ => None,
        }
    }

    fn request(&mut self, event: &str, payload: String, now: Duration) -> Option<u64> {
        // Only the most recent navigation makes sense on a new page. Keep
        // unrelated actions (e.g. check for updates) independent.
        if event.starts_with("open-") {
            self.requests.retain(|name, _| !name.starts_with("open-"));
        }
        self.requests.insert(event.to_string(), (now, payload));
        self.open()
    }

    fn take(&mut self, event: &str, now: Duration) -> Option<String> {
        if !matches!(self.phase, Phase::Open | Phase::Reopening(_)) {
            return None;
        }
        let (sent, payload) = self.requests.remove(event)?;
        (now.saturating_sub(sent) < REQUEST_TIMEOUT).then_some(payload)
    }
}

static WINDOW: LazyLock<Mutex<MainWindow>> = LazyLock::new(Default::default);

pub(crate) fn track_session_events(app: &AppHandle) {
    // Keep the authoritative log here even during unmount and page startup.
    let handle = app.clone();
    app.listen("voice-command-result", move |event| {
        lock(&WINDOW).record_voice_result(event.payload());
        let _ = handle.emit_to(MAIN, "session-voice-results-changed", ());
    });

    // These errors normally reach the tray through App.tsx's toast handlers.
    // Keep the same active-notice path when there is no page to publish them.
    for name in [
        "screenshot-error", "voice-command-error", "tts-error", "tts-history-error",
        "profile-language-change-failed", "paste-error", "connector-auth-failed",
        "model-download-failed", crate::managers::tts::TTS_EVENT_STATE,
    ] {
        let handle = app.clone();
        app.listen(name, move |event| {
            if lock(&WINDOW).receives_notices() {
                return;
            }
            let Some((level, title, key, detail)) = background_notice(name, event.payload()) else {
                return;
            };
            // Event producers can hold manager locks that a tray refresh reads.
            let app = handle.clone();
            tauri::async_runtime::spawn_blocking(move || {
                crate::notices::raise(&app, name, None, level, title, Some(key), detail, None);
            });
        });
    }
}

fn error_payload_detail(value: &serde_json::Value) -> Option<String> {
    if value["value"].is_null() {
        if let Some(key) = value["key"].as_str() {
            return Some(key.to_string());
        }
    }
    value["message"].as_str().map(str::to_string)
}

fn background_notice(name: &str, payload: &str) -> Option<(&'static str, &'static str, &'static str, Option<String>)> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let detail = value.as_str().map(str::to_string);
    Some(match name {
        "paste-error" => match value.as_str() {
            Some("elevatedClipboardCopy") => ("warning", "Transcript ready to paste manually", "errors.elevatedClipboardCopied", None),
            Some("elevationBlocked") => ("error", "Windows blocked text insertion", "errors.elevationBlocked", None),
            _ => ("error", "Failed to paste text", "errors.pasteFailed", None),
        },
        "screenshot-error" => ("error", "Screenshot failed", "errors.screenshotFailedTitle", Some(error_payload_detail(&value)?)),
        "voice-command-error" => ("error", "Voice command failed", "errors.voiceCommandFailedTitle", Some(error_payload_detail(&value)?)),
        "tts-error" => ("error", "Text-to-speech failed", "errors.ttsFailedTitle", Some(detail?)),
        "tts-history-error" => ("error", "Speech not saved to history", "errors.ttsHistoryFailedTitle", Some(detail?)),
        "profile-language-change-failed" => ("error", "Profile language not changed", "errors.profileLanguageFailedTitle", Some(detail?)),
        "connector-auth-failed" => ("warning", "Browser extension: wrong password", "errors.connectorAuthFailedTitle", None),
        "model-download-failed" => ("error", "Model download failed", "errors.modelDownloadFailedTitle",
            Some(format!("{}: {}", value["model_id"].as_str()?, value["error"].as_str()?))),
        crate::managers::tts::TTS_EVENT_STATE => {
            if value["kind"] != "file_conversion" || value["phase"] != "error" || value["operation_id"] != 0 {
                return None;
            }
            ("error", "Text-to-speech failed", "errors.ttsFailedTitle", Some(value["message"].as_str()?.into()))
        }
        _ => return None,
    })
}

#[tauri::command]
#[specta::specta]
pub fn session_voice_results(clear: bool) -> Vec<String> {
    let mut state = lock(&WINDOW);
    if clear {
        state.voice_results.clear();
    }
    state.voice_results.iter().cloned().collect()
}

#[tauri::command]
#[specta::specta]
pub fn session_toasts(snapshot: Option<String>) -> Option<String> {
    if !on_demand() {
        return None;
    }
    let mut state = lock(&WINDOW);
    if snapshot.is_some() {
        state.toasts = snapshot;
        return None;
    }
    // A reload during unmount is itself about to be destroyed. Leave the
    // snapshot for the next window rather than handing it to that page.
    if matches!(state.phase, Phase::Unmounting(_) | Phase::Destroying) {
        return None;
    }
    state.toasts.take()
}

/// Only the main page in this mode gets the flag. Keep the last section in
/// this process so a helper window or a later launch cannot consume it.
pub(crate) fn initialization_script() -> String {
    let state = lock(&WINDOW);
    let section = serde_json::json!(state.section.as_deref().unwrap_or("general"));
    format!("window.__AIVORELAY_RESUME_SECTION__ = {section};")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Always goes through the event-loop queue: `run_on_main_thread` runs inline
/// on the main thread, and windows must not be created or destroyed from
/// inside a WebView2 callback or a command.
fn post(app: &AppHandle, delay: Duration, task: impl FnOnce(AppHandle) + Send + 'static) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let handle = app.clone();
        if let Err(err) = app.run_on_main_thread(move || task(handle)) {
            log::error!("Failed to post a main window step to the main thread: {err}");
        }
    });
}

/// Opens the main window and sends an event, even before the page loads.
pub(crate) fn request_ui<P: Serialize + Clone>(
    app: &AppHandle,
    event: &str,
    payload: P,
) -> Result<(), String> {
    if on_demand() {
        let json = serde_json::to_string(&payload).map_err(|err| err.to_string())?;
        // A close must cancel both the open and its action, including requests
        // from hotkey and tray workers racing the main thread.
        let revision = lock(&WINDOW).request(event, json, awake_time());
        schedule_open(app, revision);
        // Signal only. The payload has a single delivery path, whether the
        // listener or the initial fetch wins the race.
        return app.emit_to(MAIN, &format!("pending-{event}"), ()).map_err(|err| err.to_string());
    }
    crate::show_main_window(app);
    app.emit(event, payload).map_err(|err| err.to_string())
}

/// Collect a request once, including one sent before React mounted.
#[tauri::command]
#[specta::specta]
pub fn take_pending_ui_request(event: String) -> Option<String> {
    let mut state = lock(&WINDOW);
    // The initial fetch follows listener registration, which can be much
    // later than the initial session restore on a cold start.
    state.page_loaded = true;
    state.take(&event, awake_time())
}

/// A live dictation can finish while the main page and its persistent
/// "waiting" notice are absent. Read the actual buffer, not an old event.
#[tauri::command]
#[specta::specta]
pub fn has_waiting_live_output() -> bool {
    crate::live_output_buffer::has_waiting_remainder()
}

/// Whether this session unloads the interface; the setting itself may already
/// have a new value that takes effect after a restart.
#[tauri::command]
#[specta::specta]
pub fn is_webview_unloaded_on_close() -> bool {
    on_demand()
}

/// Shows the main window, building it first when it was unloaded.
pub(crate) fn open(app: &AppHandle) {
    let revision = lock(&WINDOW).open();
    schedule_open(app, revision);
}

fn schedule_open(app: &AppHandle, revision: Option<u64>) {
    if let Some(revision) = revision {
        post(app, Duration::ZERO, move |app| open_step(app, revision, 0, 1));
    }
}

fn open_step(app: AppHandle, revision: u64, poll: u32, attempt: u32) {
    {
        let mut state = lock(&WINDOW);
        if state.revision != revision || crate::APP_QUIT_REQUESTED.load(Ordering::SeqCst) {
            return;
        }
        // A renderer failure can overtake an already queued open.
        if matches!(state.phase, Phase::Destroying) {
            state.reopen = true;
            return;
        }
    }
    if crate::webview_recovery::is_recovering() {
        if poll >= OPEN_POLL_LIMIT {
            log::error!("The previous main window did not close in time; cannot open a new one");
            return;
        }
        post(&app, OPEN_POLL, move |app| open_step(app, revision, poll + 1, attempt));
        return;
    }
    if app.get_webview_window(MAIN).is_none() {
        let started = Instant::now();
        let geometry = lock(&WINDOW).geometry;
        let mut settings = crate::settings::get_settings(&app);
        // Only this local copy is used for restoration, including the existing
        // monitor bounds check. Never persist an override of the preferences.
        if let Some(size) = geometry.size {
            settings.remember_window_size = true;
            settings.saved_window_width = size.width;
            settings.saved_window_height = size.height;
        }
        if let Some(position) = geometry.position {
            settings.remember_window_position = true;
            settings.saved_window_x = position.x;
            settings.saved_window_y = position.y;
        }
        if let Err(err) = crate::create_main_window(&app, &settings, true) {
            // The previous WebView2 browser process may still be shutting down.
            if attempt < CREATE_ATTEMPTS {
                log::warn!("Failed to create the main window, trying again: {err}");
                post(&app, CREATE_RETRY, move |app| open_step(app, revision, poll, attempt + 1));
            } else {
                log::error!("Failed to create the main window: {err}");
            }
            return;
        }
        if geometry.maximized {
            if let Some(window) = app.get_webview_window(MAIN) {
                let _ = window.maximize();
            }
        }
        log::info!("Main window created on demand in {} ms", started.elapsed().as_millis());
    }
    if lock(&WINDOW).revision != revision {
        return;
    }
    crate::show_existing_main_window(&app);
    if matches!(lock(&WINDOW).phase, Phase::Reopening(_)) {
        // A quick reopen must not cancel the only check for a dead page.
        // Asking for another pending check is harmless on a healthy page.
        let _ = app.emit_to(MAIN, "main-window-closing", ());
        post(&app, FIRST_REPLY, move |app| check_release(app, revision));
    }
}

/// The main window was hidden by its close button. The page decides when it
/// can go: running batches, downloads and drafts must not be lost.
pub(crate) fn main_window_closed(app: &AppHandle) {
    if !on_demand() {
        return;
    }
    let revision = lock(&WINDOW).close(awake_time());
    if let Some(revision) = revision {
        let _ = app.emit_to(MAIN, "main-window-closing", ());
        post(app, FIRST_REPLY, move |app| check_release(app, revision));
    }
}

pub(crate) fn main_window_destroyed(app: &AppHandle) {
    if on_demand() {
        main_page_lost(app);
        let reopen = lock(&WINDOW).destroyed();
        if reopen {
            open(app);
        }
    }
}

/// A crash or watchdog teardown skips React cleanup. An abandoned edit
/// would suppress every later dictation count for the rest of this session.
pub(crate) fn main_page_lost(app: &AppHandle) {
    lock(&WINDOW).page_loaded = false;
    if let Some(edit) = app.try_state::<crate::settings::DictationStatsEditState>() {
        edit.0.store(false, Ordering::SeqCst);
    }
}

/// Reload failed or exhausted its budget. The next explicit open must
/// create a new page instead of focusing a dead native frame.
#[cfg(target_os = "windows")]
pub(crate) fn discard_failed_renderer(app: &AppHandle) {
    let mut state = lock(&WINDOW);
    if matches!(state.phase, Phase::Destroying) {
        return;
    }
    state.discard_page();
    drop(state);
    post(app, Duration::ZERO, destroy_main);
}

/// A missing script, dead renderer, or rejected IPC must not pin the browser
/// forever. A newer close has its own watchdog and a newer open cancels ours.
fn check_release(app: AppHandle, revision: u64) {
    let mut state = lock(&WINDOW);
    let Some(deadline) = state.deadline(revision) else { return };
    let remaining = deadline.saturating_sub(awake_time());
    if !remaining.is_zero() {
        drop(state);
        post(&app, remaining, move |app| check_release(app, revision));
        return;
    }
    state.discard_page();
    drop(state);
    log::warn!("The main page stopped answering; unloading it");
    destroy_main(app);
}

fn destroy_main(app: AppHandle) {
    if !matches!(lock(&WINDOW).phase, Phase::Destroying) {
        return; // Recovery already removed the old window.
    }
    let Some(window) = app.get_webview_window(MAIN) else {
        main_window_destroyed(&app);
        return;
    };
    if let Err(err) = window.destroy() {
        log::error!("Failed to unload the main window: {err}");
        let reopen = lock(&WINDOW).destroyed();
        let _ = window.reload();
        if reopen {
            open(&app);
        } else {
            main_window_closed(&app);
        }
    }
}

/// All transitions are serialized with open and close. Never hold the state
/// lock across a window operation or destroy a controller in an IPC callback.
#[tauri::command]
#[specta::specta]
pub fn main_window_release_step(
    app: AppHandle,
    step: String,
    section: Option<String>,
) -> Result<bool, String> {
    let mut state = lock(&WINDOW);
    if !on_demand() || !state.step(&step, awake_time())? {
        return Ok(false);
    }
    if step == "begin" {
        state.section = section;
    }
    let destroy = matches!(state.phase, Phase::Destroying);
    let revision = state.revision;
    drop(state);
    if destroy {
        post(&app, Duration::ZERO, destroy_main);
        return Ok(step == "finish");
    }
    if step == "begin" {
        post(&app, UNMOUNT_TIMEOUT, move |app| check_release(app, revision));
    }
    Ok(true)
}

/// Drops auxiliary windows that stay hidden without work. They are created
/// again on demand; a hidden one would keep the whole browser in memory.
pub(crate) fn watch_idle(window: &WebviewWindow) {
    if !on_demand() || !unloads_when_idle(window.label()) {
        return;
    }
    // A rebuild can reuse a label between polls. Bind each timer to the
    // actual window so the replacement never inherits an old idle deadline.
    let destroyed = Arc::new(AtomicBool::new(false));
    let flag = destroyed.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            flag.store(true, Ordering::Release);
        }
    });
    poll_idle(window.clone(), destroyed, None);
}

fn poll_idle(window: WebviewWindow, destroyed: Arc<AtomicBool>, mut since: Option<Instant>) {
    let app = window.app_handle().clone();
    post(&app, IDLE_POLL, move |app| {
        if destroyed.load(Ordering::Acquire) {
            return;
        }
        if !is_idle(&app, &window) {
            since = None;
        } else if since.get_or_insert_with(Instant::now).elapsed() >= IDLE_BEFORE_UNLOAD {
            log::info!("Unloading idle window '{}'", window.label());
            match window.destroy() {
                Ok(()) => return,
                Err(err) => log::warn!("Failed to unload window '{}': {err}", window.label()),
            }
            since = None;
        }
        poll_idle(window, destroyed, since);
    });
}

fn unloads_when_idle(label: &str) -> bool {
    [
        crate::overlay::TTS_OVERLAY_WINDOW_LABEL,
        crate::overlay::SONIOX_LIVE_PREVIEW_WINDOW_LABEL,
        "voice_activation_button",
    ]
    .contains(&label)
}

fn is_idle(app: &AppHandle, window: &WebviewWindow) -> bool {
    if window.is_visible().unwrap_or(true) {
        return false;
    }
    match window.label() {
        crate::overlay::TTS_OVERLAY_WINDOW_LABEL => crate::commands::tts::is_tts_overlay_idle(app),
        crate::overlay::SONIOX_LIVE_PREVIEW_WINDOW_LABEL => {
            !crate::overlay::is_soniox_live_preview_session_active()
                && !crate::managers::preview_output_mode::is_active()
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_pages_keep_errors_in_the_tray_without_republishing_live_toasts() {
        let mut state = MainWindow::default();
        assert!(!state.receives_notices());
        state.page_loaded = true;
        state.close(awake_time());
        assert!(state.receives_notices());
        assert!(state.step("begin", awake_time()).unwrap());
        assert!(!state.receives_notices());
        let (_, _, key, detail) = background_notice(
            "voice-command-error",
            r#"{"key":"errors.voiceCommand.noCommand","value":null,"message":"No command detected"}"#,
        ).unwrap();
        assert_eq!((key, detail.as_deref()), ("errors.voiceCommandFailedTitle", Some("errors.voiceCommand.noCommand")));
        let (_, _, key, detail) = background_notice(
            "voice-command-error",
            r#"{"key":"errors.voiceCommand.generateFailed","value":"timeout","message":"Failed to generate command: timeout"}"#,
        ).unwrap();
        assert_eq!((key, detail.as_deref()), ("errors.voiceCommandFailedTitle", Some("Failed to generate command: timeout")));
        let (_, _, key, detail) = background_notice(
            "screenshot-error",
            r#"{"key":null,"value":null,"message":"Raw error"}"#,
        ).unwrap();
        assert_eq!((key, detail.as_deref()), ("errors.screenshotFailedTitle", Some("Raw error")));
        #[cfg(windows)]
        for key in ["screenshot", "voiceCommand", "tts", "ttsHistory", "profileLanguage", "connectorAuth", "modelDownload"] {
            let key = format!("errors.{key}FailedTitle");
            assert!(!crate::native_overlay::text("en", &key).is_empty(), "{key} is missing in build.rs");
        }
        assert_eq!(background_notice("paste-error", r#""elevatedClipboardCopy""#).unwrap().0, "warning");
        let failed = r#"{"kind":"file_conversion","operation_id":0,"phase":"error","message":"Failed"}"#;
        assert_eq!(background_notice("tts://state", failed).unwrap().3.as_deref(), Some("Failed"));
        assert!(background_notice("tts://state", &failed.replace("error", "ready")).is_none());
        assert!(background_notice("tts://state", &failed.replace(":0", ":1")).is_none());
    }

    #[test]
    fn voice_results_survive_destruction_and_keep_the_latest_hundred() {
        let mut state = MainWindow::default();
        state.record_voice_result("0");
        state.record_voice_result("1");
        state.destroyed();
        for i in 2..=100 {
            state.record_voice_result(&i.to_string());
        }
        assert_eq!(state.voice_results.len(), 100);
        assert_eq!(state.voice_results[0], "1");
        assert_eq!(state.voice_results[99], "100");
    }

    #[test]
    fn latest_open_or_close_wins_until_unmount() {
        let mut state = MainWindow::default();
        let now = awake_time();
        let first = state.open().unwrap();
        let close = state.close(now).unwrap();
        assert_ne!(state.revision, first);
        assert!(state.step("pending", now).unwrap());
        let next = state.open().unwrap();
        assert!(state.deadline(close).is_none());
        assert!(state.deadline(next).is_some());
        assert!(!state.step("begin", now).unwrap());
        assert!(state.deadline(next).is_none());
        let close = state.close(now).unwrap();
        assert_ne!(state.revision, next);
        assert!(state.deadline(close).is_some());
        assert!(state.open().is_some());
        assert!(!state.step("pending", now).unwrap());
    }

    #[test]
    fn reopen_after_begin_or_finish_waits_for_destruction_once() {
        for before_finish in [true, false] {
            let mut state = MainWindow::default();
            let now = awake_time();
            let revision = state.close(now).unwrap();
            assert!(state.step("begin", now).unwrap());
            if before_finish {
                assert!(state.open().is_none());
            }
            assert!(state.step("finish", now).unwrap());
            assert!(!state.step("finish", now).unwrap());
            if !before_finish {
                assert!(state.open().is_none());
            }
            assert!(state.deadline(revision).is_none());
            assert!(state.destroyed());
            assert!(!state.destroyed());
            assert!(state.open().is_some());
        }
    }

    #[test]
    fn failed_renderer_is_replaced_only_for_an_explicit_open() {
        let mut state = MainWindow::default();
        state.discard_page();
        assert!(!state.destroyed());
        state.close(awake_time());
        state.open();
        state.discard_page();
        assert!(state.destroyed());
        state.discard_page();
        assert!(state.open().is_none());
        assert!(state.destroyed());
    }

    #[test]
    fn reload_during_unmount_releases_the_window_and_preserves_a_reopen() {
        let mut state = MainWindow::default();
        let now = awake_time();
        let revision = state.close(now).unwrap();
        assert!(state.step("begin", now).unwrap());
        assert!(state.open().is_none());
        assert!(state.step("pending", now).unwrap());
        assert!(matches!(state.phase, Phase::Destroying));
        assert!(state.deadline(revision).is_none());
        assert!(!state.step("finish", now).unwrap());
        assert!(state.destroyed());
    }

    #[test]
    fn watchdog_tracks_busy_pages_and_stops_on_recovery() {
        let mut state = MainWindow::default();
        let now = awake_time();
        let revision = state.close(now).unwrap();
        assert_eq!(state.deadline(revision), Some(now + FIRST_REPLY));
        assert!(state.step("pending", now).unwrap());
        assert_eq!(state.deadline(revision), Some(now + BUSY_TIMEOUT));
        assert!(state.step("begin", now).unwrap());
        assert_eq!(state.deadline(revision), Some(now + UNMOUNT_TIMEOUT));
        assert!(!state.destroyed());
        assert!(state.deadline(revision).is_none());
        assert!(!state.step("finish", now).unwrap());
    }

    #[test]
    fn requests_are_collected_once_and_only_by_the_next_live_page() {
        let now = awake_time();
        let mut state = MainWindow::default();
        state.close(now);
        assert!(state.step("begin", now).unwrap());
        assert!(state.request("open-model-downloads", "1".into(), now).is_none());
        assert!(state.request("open-settings-section", "2".into(), now).is_none());
        assert!(state.request("check-for-updates", "null".into(), now).is_none());
        assert!(state.take("open-settings-section", now).is_none());
        assert!(state.destroyed());
        assert!(state.take("open-model-downloads", now).is_none());
        let rebuilt = now + UNMOUNT_TIMEOUT + Duration::from_secs(1);
        assert_eq!(state.take("open-settings-section", rebuilt).as_deref(), Some("2"));
        assert_eq!(state.take("check-for-updates", rebuilt).as_deref(), Some("null"));
        assert!(state.take("open-settings-section", now).is_none());
    }

    #[test]
    fn closing_or_a_failed_load_does_not_leave_stale_requests() {
        let now = awake_time();
        let mut state = MainWindow::default();
        let revision = state.request("open-settings-section", "1".into(), now).unwrap();
        state.close(now);
        assert_ne!(state.revision, revision);
        state.open();
        assert!(state.take("open-settings-section", now).is_none());
        state.request("check-for-updates", "null".into(), now);
        assert!(state.take("check-for-updates", now + REQUEST_TIMEOUT).is_none());
    }

    #[test]
    fn only_reusable_auxiliary_windows_unload_when_idle() {
        assert!(unloads_when_idle("tts_overlay"));
        assert!(unloads_when_idle("soniox_live_preview"));
        assert!(unloads_when_idle("voice_activation_button"));
        for label in ["main", "region_capture", "command_confirm", "recording_overlay"] {
            assert!(!unloads_when_idle(label), "{label}");
        }
    }
}
