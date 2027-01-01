use crate::input;
use crate::native_overlay;
use crate::managers::preview_output_mode::PreviewOutputModeStatePayload;
use crate::plus_overlay_state;
use crate::settings;
use crate::settings::{
    OverlayPosition, RecordingOverlayAnimatedBorderMode, RecordingOverlayBackgroundMode,
    RecordingOverlayBarStyle, RecordingOverlayCenterpieceMode,
    RecordingOverlayDecapitalizeIndicatorMode, RecordingOverlayMaterialMode,
    RecordingOverlayStatusIconStyle, RecordingOverlayTheme, SonioxLivePreviewPosition,
    SonioxLivePreviewSize, SonioxLivePreviewTheme,
};
use serde::Serialize;
use specta::Type;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

static RECORDING_OVERLAY_LAYOUT: AtomicU8 = AtomicU8::new(0);
// Kept in sync at startup and whenever the persisted enable setting changes.
static RECORDING_OVERLAY_ENABLED: AtomicBool = AtomicBool::new(false);
/// Physical window origin the app applied itself since the last persisted
/// drag. The overlay webview reports every window move, including layout
/// switches such as the error overlay appearing mid-drag, and those must never
/// be persisted as a manual position.
static LAST_SELF_APPLIED_ORIGIN: Mutex<Option<(i32, i32)>> = Mutex::new(None);
static LAST_MIC_LEVEL_EMIT: AtomicU64 = AtomicU64::new(0);
const MIC_LEVEL_EMIT_THROTTLE_MS: u64 = 33; // ~30 FPS

/// Updates the cached enable state used by the hot audio callback path.
pub fn update_recording_overlay_enabled_cache(enabled: bool) {
    RECORDING_OVERLAY_ENABLED.store(enabled, Ordering::Relaxed);
}

use log::debug;
#[cfg(target_os = "windows")]
use log::info;

#[cfg(not(target_os = "macos"))]
use tauri::WebviewWindowBuilder;

#[cfg(target_os = "macos")]
use tauri::WebviewUrl;

#[cfg(target_os = "linux")]
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

/// True once the recording overlay window is a GTK layer-shell surface. Layer
/// surfaces cannot be moved or resized through the window API: they are placed
/// by anchors and margins and sized by the GTK size request.
#[cfg(target_os = "linux")]
static LAYER_SHELL_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
use tauri_nspanel::{tauri_panel, CollectionBehavior, PanelBuilder, PanelLevel};

#[cfg(target_os = "macos")]
tauri_panel! {
    panel!(RecordingOverlayPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
}

const OVERLAY_HEIGHT: f64 = 36.0;
const ERROR_OVERLAY_WIDTH: f64 = 340.0;
// Reserve a 16px diagnostic chip and its 2px gap above the error title.
const ERROR_OVERLAY_HEIGHT: f64 = 100.0;
const RECORDING_OVERLAY_BAR_GAP: f64 = 3.0;
const RECORDING_OVERLAY_EDGE_MARGIN: f64 = 4.0;
const RECORDING_OVERLAY_CORNER_INSET: f64 = 5.0;
const RECORDING_OVERLAY_TASKBAR_WIDGET_GAP: f64 = 16.0;
const RECORDING_OVERLAY_TASKBAR_VERTICAL_LIFT: f64 = 5.0;

/// Windows accessibility text size is independent of monitor DPI. WebView2
/// applies it as content zoom, so the native recording-overlay window must grow
/// by the same factor or the enlarged content is clipped.
#[cfg(target_os = "windows")]
fn windows_text_scale_factor() -> f64 {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Accessibility")
        .and_then(|key| key.get_value::<u32, _>("TextScaleFactor"))
        .map(|percent| (percent as f64 / 100.0).clamp(1.0, 2.25))
        .unwrap_or(1.0)
}

// Command Confirmation Overlay dimensions
const COMMAND_CONFIRM_WIDTH: f64 = 520.0;
const COMMAND_CONFIRM_HEIGHT: f64 = 280.0;
const VOICE_BUTTON_WIDTH: f64 = 80.0;
const VOICE_BUTTON_HEIGHT: f64 = 80.0;
const SONIOX_LIVE_PREVIEW_SMALL_WIDTH: f64 = 560.0;
const SONIOX_LIVE_PREVIEW_SMALL_HEIGHT: f64 = 140.0;
const SONIOX_LIVE_PREVIEW_MEDIUM_WIDTH: f64 = 760.0;
const SONIOX_LIVE_PREVIEW_MEDIUM_HEIGHT: f64 = 200.0;
const SONIOX_LIVE_PREVIEW_LARGE_WIDTH: f64 = 960.0;
const SONIOX_LIVE_PREVIEW_LARGE_HEIGHT: f64 = 260.0;
pub(crate) const SONIOX_LIVE_PREVIEW_WINDOW_LABEL: &str = "soniox_live_preview";
pub const TTS_OVERLAY_WINDOW_LABEL: &str = "tts_overlay";
const TTS_OVERLAY_WIDTH: f64 = 560.0;
const TTS_OVERLAY_HEIGHT: f64 = 196.0;
const TTS_OVERLAY_QUEUE_HEIGHT: f64 = 472.0;
const SONIOX_LIVE_PREVIEW_TOP_OFFSET: f64 = 52.0;
const SONIOX_LIVE_PREVIEW_BOTTOM_OFFSET: f64 = 86.0;
const SONIOX_LIVE_PREVIEW_CURSOR_EDGE_MARGIN: f64 = 12.0;
const SONIOX_LIVE_PREVIEW_MIN_CUSTOM_WIDTH_PX: u16 = 320;
const SONIOX_LIVE_PREVIEW_MAX_CUSTOM_WIDTH_PX: u16 = 2200;
const SONIOX_LIVE_PREVIEW_MIN_CUSTOM_HEIGHT_PX: u16 = 100;
const SONIOX_LIVE_PREVIEW_MAX_CUSTOM_HEIGHT_PX: u16 = 1400;

// A newly built or reloaded page may subscribe after both the show and
// the first microphone samples. Retain only the current WebView presentation.
#[derive(Clone)]
struct WebviewPresentation {
    event: &'static str,
    payload: serde_json::Value,
    ready_session: Option<u64>,
}

impl WebviewPresentation {
    fn mark_ready(&mut self, session: u64) {
        if self.payload["recording_session_id"].as_u64() == Some(session) {
            self.ready_session = Some(session);
        }
    }
}

static WEBVIEW_PRESENTATION: Mutex<Option<WebviewPresentation>> = Mutex::new(None);

pub(crate) fn emit_webview_presentation(
    window: &tauri::WebviewWindow,
    event: &'static str,
    payload: impl Serialize,
) {
    let Ok(payload) = serde_json::to_value(payload) else { return };
    *WEBVIEW_PRESENTATION.lock().unwrap() = Some(WebviewPresentation {
        event,
        payload: payload.clone(),
        ready_session: None,
    });
    let _ = window.emit(event, payload);
}

pub(crate) fn emit_webview_hide(window: &tauri::WebviewWindow) {
    WEBVIEW_PRESENTATION.lock().unwrap().take();
    let _ = window.emit("hide-overlay", ());
}

fn listen_for_overlay_page(app: &AppHandle) {
    use tauri::Listener;
    static LISTENER: std::sync::Once = std::sync::Once::new();
    LISTENER.call_once(|| {
        let handle = app.clone();
        app.listen("recording-overlay-listening", move |_| {
            let app = handle.clone();
            // Serialize replay with live presentations without restarting
            // the visibility epoch, positioning or auto-hide timers.
            let _ = handle.run_on_main_thread(move || {
                let Some(window) = app.get_webview_window("recording_overlay") else { return };
                let current = WEBVIEW_PRESENTATION.lock().unwrap().clone();
                if let Some(current) = current {
                    let _ = window.emit(current.event, current.payload);
                    if let Some(session) = current.ready_session {
                        let _ = window.emit("recording-ready", session);
                    }
                } else {
                    let _ = window.emit("hide-overlay", ());
                }
            });
        });
    });
}

#[derive(Serialize, Clone)]
struct OverlayStatePayload {
    state: String,
    decapitalize_eligible: bool,
    decapitalize_armed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_session_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shared_profile: Option<String>,
}

#[derive(Serialize, Clone)]
struct TransientMessageOverlayPayload {
    state: String,
    message: String,
}

#[derive(Serialize, Clone)]
struct GeminiLiveCompletionOverlayPayload {
    state: &'static str,
    #[serde(rename = "completionVariant")]
    completion_variant: &'static str,
}

#[derive(Serialize, Clone, Default, Type)]
pub struct SonioxLivePreviewChangedRange {
    pub start: usize,
    pub end: usize,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Serialize, Clone, Default, Type)]
pub struct SonioxLivePreviewPayload {
    pub final_text: String,
    pub interim_text: String,
    pub changed_ranges: Vec<SonioxLivePreviewChangedRange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SonioxLivePreviewMode {
    UiDemo,
    Live,
}

#[derive(Clone, Copy)]
struct SonioxLivePreviewRuntimeState {
    mode: SonioxLivePreviewMode,
    live_active: bool,
}

impl Default for SonioxLivePreviewRuntimeState {
    fn default() -> Self {
        Self {
            mode: SonioxLivePreviewMode::UiDemo,
            live_active: false,
        }
    }
}

#[derive(Serialize, Clone, Type)]
pub struct SonioxLivePreviewAppearancePayload {
    pub theme: String,
    pub opacity_percent: u8,
    pub font_color: String,
    pub interim_font_color: String,
    pub accent_color: String,
    pub interim_opacity_percent: u8,
    pub close_hotkey: String,
    pub clear_hotkey: String,
    pub flush_hotkey: String,
    pub process_hotkey: String,
    pub insert_hotkey: String,
    pub delete_until_dot_or_comma_hotkey: String,
    pub delete_until_dot_hotkey: String,
    pub delete_last_word_hotkey: String,
    pub show_clear_button: bool,
    pub show_flush_button: bool,
    pub show_process_button: bool,
    pub show_insert_button: bool,
    pub show_delete_until_dot_or_comma_button: bool,
    pub show_delete_until_dot_button: bool,
    pub show_delete_last_word_button: bool,
    pub ctrl_backspace_delete_last_word: bool,
    pub backspace_delete_last_char: bool,
    pub show_drag_grip: bool,
}

#[derive(Serialize, Clone, Type)]
pub struct RecordingOverlayAppearancePayload {
    custom_enabled: bool,
    theme: String,
    background_mode: String,
    material_mode: String,
    centerpiece_mode: String,
    animated_border_mode: String,
    accent_color: String,
    status_icon_color: String,
    cancel_icon_color: String,
    surface_base_color: String,
    body_background_color: String,
    show_status_icon: bool,
    status_icon_style: String,
    show_cancel_button: bool,
    cancel_button_invisible: bool,
    bar_count: u8,
    bar_width_px: u8,
    bar_style: String,
    show_drag_grip: bool,
    entrance_animation: String,
    exit_animation: String,
    audio_reactive_scale: bool,
    audio_reactive_scale_max_percent: u8,
    voice_sensitivity_percent: u8,
    animation_softness_percent: u8,
    depth_parallax_percent: u8,
    opacity_percent: u8,
    silence_fade: bool,
    silence_opacity_percent: u8,
    decapitalize_indicator_mode: String,
    decapitalize_indicator_custom_text: String,
    decapitalize_indicator_font_family: String,
    decapitalize_indicator_font_size_px: u8,
    decapitalize_indicator_color: String,
    frame_width_px: u16,
    frame_height_px: u16,
}

#[derive(Serialize, Clone, Type)]
pub struct RecordingOverlayCustomPositionPayload {
    pub x_px: i32,
    pub y_px: i32,
}

static SONIOX_LIVE_PREVIEW_STATE: LazyLock<Mutex<SonioxLivePreviewPayload>> =
    LazyLock::new(|| Mutex::new(SonioxLivePreviewPayload::default()));
static SONIOX_LIVE_PREVIEW_RUNTIME_STATE: LazyLock<Mutex<SonioxLivePreviewRuntimeState>> =
    LazyLock::new(|| Mutex::new(SonioxLivePreviewRuntimeState::default()));

#[derive(Clone, Copy)]
struct RecordingOverlayWindowMetrics {
    layout: RecordingOverlayLayout,
    frame_width: f64,
    frame_height: f64,
    padding: f64,
    window_width: f64,
    window_height: f64,
}

#[derive(Clone, Copy)]
struct RecordingOverlayWindowGeometry {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale_factor: f64,
}

/// Places a layer-shell surface at the geometry's window origin: the top-left
/// corner is anchored on the output that contains the window, and the origin
/// becomes the margins from that output's corner. The surface size comes from
/// the GTK size request; gtk-layer-shell documents the `set_size_request` +
/// `resize(1, 1)` sequence for forcing a new size, because Tauri's `set_size`
/// path only calls `gtk_window_resize`.
#[cfg(target_os = "linux")]
fn configure_layer_shell_geometry(
    gtk_window: &gtk::ApplicationWindow,
    geometry: RecordingOverlayWindowGeometry,
) {
    use gtk::gdk::prelude::MonitorExt;
    use gtk::prelude::{GtkWindowExt, WidgetExt};

    let x = geometry.x.round() as i32;
    let y = geometry.y.round() as i32;
    let center_x = x + (geometry.width / 2.0).round() as i32;
    let center_y = y + (geometry.height / 2.0).round() as i32;

    let (output_x, output_y) = match WidgetExt::display(gtk_window).monitor_at_point(center_x, center_y)
    {
        Some(monitor) => {
            // Re-assigning the same output would remap a visible surface.
            if gtk_window.monitor().as_ref() != Some(&monitor) {
                gtk_window.set_monitor(&monitor);
            }
            let bounds = monitor.geometry();
            (bounds.x(), bounds.y())
        }
        None => (0, 0),
    };

    gtk_window.set_anchor(Edge::Top, true);
    gtk_window.set_anchor(Edge::Left, true);
    gtk_window.set_anchor(Edge::Bottom, false);
    gtk_window.set_anchor(Edge::Right, false);
    gtk_window.set_layer_shell_margin(Edge::Top, (y - output_y).max(0));
    gtk_window.set_layer_shell_margin(Edge::Left, (x - output_x).max(0));
    gtk_window.set_layer_shell_margin(Edge::Bottom, 0);
    gtk_window.set_layer_shell_margin(Edge::Right, 0);

    gtk_window.set_size_request(
        geometry.width.round().max(1.0) as i32,
        geometry.height.round().max(1.0) as i32,
    );
    gtk_window.resize(1, 1);
}

/// Turns the overlay window into a GTK layer-shell surface when the compositor
/// supports it. Returns false (leaving a regular window) otherwise, or when
/// AIVORELAY_NO_GTK_LAYER_SHELL is set.
#[cfg(target_os = "linux")]
fn init_gtk_layer_shell(overlay_window: &tauri::webview::WebviewWindow) -> bool {
    if crate::utils::env_flag_enabled("AIVORELAY_NO_GTK_LAYER_SHELL") {
        debug!("Skipping GTK layer shell init (AIVORELAY_NO_GTK_LAYER_SHELL is enabled)");
        return false;
    }

    if !gtk_layer_shell::is_supported() {
        return false;
    }

    let Ok(gtk_window) = overlay_window.gtk_window() else {
        return false;
    };

    gtk_window.init_layer_shell();
    gtk_window.set_layer(Layer::Overlay);
    gtk_window.set_keyboard_mode(KeyboardMode::None);
    // -1 ignores other surfaces' exclusive zones (panels): the geometry's margins are
    // measured from the output's own corner, not from the usable area.
    gtk_window.set_exclusive_zone(-1);

    let initialized = gtk_window.is_layer_window();
    LAYER_SHELL_ACTIVE.store(initialized, Ordering::SeqCst);
    initialized
}

fn build_overlay_state_payload(
    state: &str,
    settings: &settings::AppSettings,
    captured_active_app: Option<&crate::active_app::ActiveAppContext>,
    allow_active_app_lookup: bool,
) -> OverlayStatePayload {
    let indicator = crate::text_replacement_decapitalize::indicator_state(
        settings.text_replacement_decapitalize_after_edit_key_enabled,
    );
    let active_app = if settings.automatic_app_profiles_enabled
        && settings.recording_overlay_show_app
        && state == "recording"
        && !native_overlay::active()
    {
        let context = match captured_active_app {
            Some(context) => context.clone(),
            None if allow_active_app_lookup => crate::active_app::get_frontmost_app_context(),
            None => crate::active_app::ActiveAppContext::default(),
        };
        context.display_name().map(str::to_owned)
    } else {
        None
    };
    OverlayStatePayload {
        state: state.to_string(),
        decapitalize_eligible: indicator.eligible,
        decapitalize_armed: indicator.armed,
        recording_session_id: None,
        active_app,
        shared_profile: None,
    }
}

#[cfg(target_os = "macos")]
const OVERLAY_TOP_OFFSET: f64 = 46.0;
#[cfg(any(target_os = "windows", target_os = "linux"))]
const OVERLAY_TOP_OFFSET: f64 = 4.0;

#[cfg(target_os = "macos")]
const OVERLAY_BOTTOM_OFFSET: f64 = 15.0;

#[cfg(any(target_os = "windows", target_os = "linux"))]
const OVERLAY_BOTTOM_OFFSET: f64 = 40.0;

/// Forces a window to be topmost using Win32 API (Windows only)
/// This is more reliable than Tauri's set_always_on_top which can be overridden
#[cfg(target_os = "windows")]
pub fn force_overlay_topmost(overlay_window: &tauri::webview::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    // Clone because run_on_main_thread takes 'static
    let overlay_clone = overlay_window.clone();

    // Make sure the Win32 call happens on the UI thread
    let _ = overlay_clone.clone().run_on_main_thread(move || {
        if let Ok(hwnd) = overlay_clone.hwnd() {
            unsafe {
                // Force Z-order: make this window topmost without changing size/pos or stealing focus
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    });
}

#[cfg(target_os = "windows")]
fn remove_tts_overlay_native_frame(overlay_window: &tauri::webview::WebviewWindow) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };

    let Ok(hwnd) = overlay_window.hwnd() else {
        return;
    };
    let border_color = DWMWA_COLOR_NONE;
    let corner_preference = DWMWCP_DONOTROUND;
    unsafe {
        if let Err(error) = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_color as *const u32 as *const core::ffi::c_void,
            std::mem::size_of_val(&border_color) as u32,
        ) {
            log::debug!("Unable to remove the native TTS overlay border: {error}");
        }
        if let Err(error) = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_preference as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner_preference) as u32,
        ) {
            log::debug!("Unable to disable native TTS overlay corner rounding: {error}");
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_recording_overlay_geometry_native(
    overlay_window: &tauri::webview::WebviewWindow,
    geometry: RecordingOverlayWindowGeometry,
    show_window: bool,
) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_SHOWWINDOW,
    };

    let scale = geometry.scale_factor;
    let x = (geometry.x * scale).round() as i32;
    let y = (geometry.y * scale).round() as i32;
    let width = (geometry.width * scale).round().max(1.0) as i32;
    let height = (geometry.height * scale).round().max(1.0) as i32;
    let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    if show_window {
        flags |= SWP_SHOWWINDOW;
    }

    if let Ok(hwnd) = overlay_window.hwnd() {
        unsafe {
            // Apply size, position, and topmost state in one Win32 call so
            // the overlay cannot briefly render with stale geometry.
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, flags);
        }
    }
}

fn get_monitor_with_cursor(app_handle: &AppHandle) -> Option<tauri::Monitor> {
    if let Some(mouse_location) = input::get_cursor_position(app_handle) {
        if let Ok(monitors) = app_handle.available_monitors() {
            for monitor in monitors {
                // Windows cursor and Tauri monitor bounds are both physical pixels.
                // Comparing them directly avoids selecting the wrong monitor on a
                // mixed-DPI desktop.
                #[cfg(target_os = "windows")]
                if is_mouse_within_monitor(mouse_location, monitor.position(), monitor.size()) {
                    return Some(monitor);
                }

                // Enigo reports logical cursor coordinates on macOS and Linux.
                #[cfg(not(target_os = "windows"))]
                {
                    let scale = monitor.scale_factor();
                    let position = PhysicalPosition::new(
                        (monitor.position().x as f64 / scale) as i32,
                        (monitor.position().y as f64 / scale) as i32,
                    );
                    let size = PhysicalSize::new(
                        (monitor.size().width as f64 / scale) as u32,
                        (monitor.size().height as f64 / scale) as u32,
                    );
                    if is_mouse_within_monitor(mouse_location, &position, &size) {
                        return Some(monitor);
                    }
                }
            }
        }
    }

    app_handle.primary_monitor().ok().flatten()
}

fn get_monitor_for_physical_point(
    app_handle: &AppHandle,
    x: f64,
    y: f64,
) -> Option<tauri::Monitor> {
    let monitors = app_handle.available_monitors().ok()?;
    let mut nearest: Option<(f64, tauri::Monitor)> = None;

    for monitor in monitors {
        let left = monitor.position().x as f64;
        let top = monitor.position().y as f64;
        let right = left + monitor.size().width as f64;
        let bottom = top + monitor.size().height as f64;

        if x >= left && x < right && y >= top && y < bottom {
            return Some(monitor);
        }

        let dx = if x < left {
            left - x
        } else if x > right {
            x - right
        } else {
            0.0
        };
        let dy = if y < top {
            top - y
        } else if y > bottom {
            y - bottom
        } else {
            0.0
        };
        let distance = (dx * dx) + (dy * dy);

        if nearest
            .as_ref()
            .map(|(best_distance, _)| distance < *best_distance)
            .unwrap_or(true)
        {
            nearest = Some((distance, monitor));
        }
    }

    nearest.map(|(_, monitor)| monitor)
}

fn get_monitor_for_scaled_physical_rect(
    app_handle: &AppHandle,
    x: f64,
    y: f64,
    logical_width: f64,
    logical_height: f64,
) -> Option<tauri::Monitor> {
    let monitors = app_handle.available_monitors().ok()?;
    let mut best_intersection: Option<(f64, usize)> = None;
    let mut nearest: Option<(f64, usize)> = None;

    for (index, monitor) in monitors.iter().enumerate() {
        let scale = monitor.scale_factor();
        let rect_left = x;
        let rect_top = y;
        let rect_right = x + (logical_width * scale).max(1.0);
        let rect_bottom = y + (logical_height * scale).max(1.0);

        let monitor_left = monitor.position().x as f64;
        let monitor_top = monitor.position().y as f64;
        let monitor_right = monitor_left + monitor.size().width as f64;
        let monitor_bottom = monitor_top + monitor.size().height as f64;

        let intersection_width =
            (rect_right.min(monitor_right) - rect_left.max(monitor_left)).max(0.0);
        let intersection_height =
            (rect_bottom.min(monitor_bottom) - rect_top.max(monitor_top)).max(0.0);
        let intersection_area = intersection_width * intersection_height;

        if intersection_area > 0.0
            && best_intersection
                .as_ref()
                .map(|(best_area, _)| intersection_area > *best_area)
                .unwrap_or(true)
        {
            best_intersection = Some((intersection_area, index));
        }

        let center_x = (rect_left + rect_right) / 2.0;
        let center_y = (rect_top + rect_bottom) / 2.0;
        let dx = if center_x < monitor_left {
            monitor_left - center_x
        } else if center_x > monitor_right {
            center_x - monitor_right
        } else {
            0.0
        };
        let dy = if center_y < monitor_top {
            monitor_top - center_y
        } else if center_y > monitor_bottom {
            center_y - monitor_bottom
        } else {
            0.0
        };
        let distance = (dx * dx) + (dy * dy);

        if nearest
            .as_ref()
            .map(|(best_distance, _)| distance < *best_distance)
            .unwrap_or(true)
        {
            nearest = Some((distance, index));
        }
    }

    let selected_index = best_intersection
        .map(|(_, index)| index)
        .or_else(|| nearest.map(|(_, index)| index))?;
    monitors.into_iter().nth(selected_index)
}

fn is_mouse_within_monitor(
    mouse_pos: (i32, i32),
    monitor_pos: &PhysicalPosition<i32>,
    monitor_size: &PhysicalSize<u32>,
) -> bool {
    let (mouse_x, mouse_y) = mouse_pos;
    let PhysicalPosition {
        x: monitor_x,
        y: monitor_y,
    } = *monitor_pos;
    let PhysicalSize {
        width: monitor_width,
        height: monitor_height,
    } = *monitor_size;

    mouse_x >= monitor_x
        && mouse_x < (monitor_x + monitor_width as i32)
        && mouse_y >= monitor_y
        && mouse_y < (monitor_y + monitor_height as i32)
}

#[derive(Clone, Copy)]
struct LogicalBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone, Copy)]
struct PhysicalBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn get_monitor_logical_bounds(monitor: &tauri::Monitor) -> LogicalBounds {
    let scale = monitor.scale_factor();
    LogicalBounds {
        x: monitor.position().x as f64 / scale,
        y: monitor.position().y as f64 / scale,
        width: monitor.size().width as f64 / scale,
        height: monitor.size().height as f64 / scale,
    }
}

fn get_monitor_physical_bounds(monitor: &tauri::Monitor) -> PhysicalBounds {
    PhysicalBounds {
        x: monitor.position().x as f64,
        y: monitor.position().y as f64,
        width: monitor.size().width as f64,
        height: monitor.size().height as f64,
    }
}

fn get_monitor_for_logical_point(app_handle: &AppHandle, x: f64, y: f64) -> Option<tauri::Monitor> {
    let monitors = app_handle.available_monitors().ok()?;
    let mut nearest: Option<(f64, tauri::Monitor)> = None;

    for monitor in monitors {
        let bounds = get_monitor_logical_bounds(&monitor);
        let right = bounds.x + bounds.width;
        let bottom = bounds.y + bounds.height;

        if x >= bounds.x && x < right && y >= bounds.y && y < bottom {
            return Some(monitor);
        }

        let dx = if x < bounds.x {
            bounds.x - x
        } else if x > right {
            x - right
        } else {
            0.0
        };
        let dy = if y < bounds.y {
            bounds.y - y
        } else if y > bottom {
            y - bottom
        } else {
            0.0
        };
        let distance = (dx * dx) + (dy * dy);

        if nearest
            .as_ref()
            .map(|(best_distance, _)| distance < *best_distance)
            .unwrap_or(true)
        {
            nearest = Some((distance, monitor));
        }
    }

    nearest.map(|(_, monitor)| monitor)
}

#[cfg(target_os = "windows")]
fn get_monitor_logical_work_area_bounds(monitor: &tauri::Monitor) -> Option<LogicalBounds> {
    use std::mem::size_of;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    let monitor_rect = RECT {
        left: monitor.position().x,
        top: monitor.position().y,
        right: monitor.position().x + monitor.size().width as i32,
        bottom: monitor.position().y + monitor.size().height as i32,
    };

    unsafe {
        let hmonitor = MonitorFromRect(&monitor_rect, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFO).as_bool() {
            return None;
        }

        // Win32 reports rcWork in physical pixels. Convert it back to the same
        // logical coordinate space used for Tauri window placement.
        let scale = monitor.scale_factor();
        Some(LogicalBounds {
            x: info.rcWork.left as f64 / scale,
            y: info.rcWork.top as f64 / scale,
            width: (info.rcWork.right - info.rcWork.left) as f64 / scale,
            height: (info.rcWork.bottom - info.rcWork.top) as f64 / scale,
        })
    }
}

#[cfg(not(target_os = "windows"))]
fn get_monitor_logical_work_area_bounds(monitor: &tauri::Monitor) -> Option<LogicalBounds> {
    let work_area = monitor.work_area();
    if work_area.size.width == 0 || work_area.size.height == 0 {
        return None;
    }
    let scale = monitor.scale_factor();
    Some(LogicalBounds {
        x: work_area.position.x as f64 / scale,
        y: work_area.position.y as f64 / scale,
        width: work_area.size.width as f64 / scale,
        height: work_area.size.height as f64 / scale,
    })
}

#[cfg(target_os = "windows")]
fn get_monitor_physical_work_area_bounds(monitor: &tauri::Monitor) -> Option<PhysicalBounds> {
    use std::mem::size_of;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    let monitor_rect = RECT {
        left: monitor.position().x,
        top: monitor.position().y,
        right: monitor.position().x + monitor.size().width as i32,
        bottom: monitor.position().y + monitor.size().height as i32,
    };

    unsafe {
        let hmonitor = MonitorFromRect(&monitor_rect, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFO).as_bool() {
            return None;
        }

        Some(PhysicalBounds {
            x: info.rcWork.left as f64,
            y: info.rcWork.top as f64,
            width: (info.rcWork.right - info.rcWork.left) as f64,
            height: (info.rcWork.bottom - info.rcWork.top) as f64,
        })
    }
}

#[cfg(not(target_os = "windows"))]
fn get_monitor_physical_work_area_bounds(monitor: &tauri::Monitor) -> Option<PhysicalBounds> {
    let work_area = monitor.work_area();
    if work_area.size.width == 0 || work_area.size.height == 0 {
        return None;
    }
    Some(PhysicalBounds {
        x: work_area.position.x as f64,
        y: work_area.position.y as f64,
        width: work_area.size.width as f64,
        height: work_area.size.height as f64,
    })
}

fn get_monitor_logical_auto_position_bounds(
    monitor: &tauri::Monitor,
    allow_reserved_areas: bool,
) -> LogicalBounds {
    let full_bounds = get_monitor_logical_bounds(monitor);
    if allow_reserved_areas {
        return full_bounds;
    }

    get_monitor_logical_work_area_bounds(monitor).unwrap_or(full_bounds)
}

fn recording_overlay_theme_key(theme: RecordingOverlayTheme) -> &'static str {
    match theme {
        RecordingOverlayTheme::Classic => "classic",
        RecordingOverlayTheme::Minimal => "minimal",
        RecordingOverlayTheme::Glass => "glass",
    }
}

fn recording_overlay_background_mode_key(mode: RecordingOverlayBackgroundMode) -> &'static str {
    match mode {
        RecordingOverlayBackgroundMode::Mist => "mist",
        RecordingOverlayBackgroundMode::PetalsHaze => "petals_haze",
        RecordingOverlayBackgroundMode::SoftGlowField => "soft_glow_field",
        RecordingOverlayBackgroundMode::Stardust => "stardust",
        RecordingOverlayBackgroundMode::SilkFog => "silk_fog",
        RecordingOverlayBackgroundMode::FireflyVeil => "firefly_veil",
        RecordingOverlayBackgroundMode::RoseSparks => "rose_sparks",
        RecordingOverlayBackgroundMode::HorizonGrid => "horizon_grid",
        RecordingOverlayBackgroundMode::StarfieldWarp => "starfield_warp",
        RecordingOverlayBackgroundMode::TunnelRings => "tunnel_rings",
        RecordingOverlayBackgroundMode::GalaxySpiral => "galaxy_spiral",
        RecordingOverlayBackgroundMode::DotSwell => "dot_swell",
        RecordingOverlayBackgroundMode::AuroraCurtain => "aurora_curtain",
        RecordingOverlayBackgroundMode::NeonRain => "neon_rain",
        RecordingOverlayBackgroundMode::Kintsugi => "kintsugi",
        RecordingOverlayBackgroundMode::None => "none",
    }
}

fn recording_overlay_material_mode_key(mode: RecordingOverlayMaterialMode) -> &'static str {
    match mode {
        RecordingOverlayMaterialMode::LiquidGlass => "liquid_glass",
        RecordingOverlayMaterialMode::Pearl => "pearl",
        RecordingOverlayMaterialMode::VelvetNeon => "velvet_neon",
        RecordingOverlayMaterialMode::Frost => "frost",
        RecordingOverlayMaterialMode::CandyChrome => "candy_chrome",
        RecordingOverlayMaterialMode::Graphite => "graphite",
        RecordingOverlayMaterialMode::Obsidian => "obsidian",
        RecordingOverlayMaterialMode::GradientMesh => "gradient_mesh",
        RecordingOverlayMaterialMode::Porcelain => "porcelain",
        RecordingOverlayMaterialMode::Clay => "clay",
        RecordingOverlayMaterialMode::Keycap => "keycap",
        RecordingOverlayMaterialMode::HoloFoil => "holo_foil",
    }
}

fn recording_overlay_centerpiece_mode_key(mode: RecordingOverlayCenterpieceMode) -> &'static str {
    match mode {
        RecordingOverlayCenterpieceMode::HaloCore => "halo_core",
        RecordingOverlayCenterpieceMode::AuroraRibbon => "aurora_ribbon",
        RecordingOverlayCenterpieceMode::OrbitalBeads => "orbital_beads",
        RecordingOverlayCenterpieceMode::BloomHeart => "bloom_heart",
        RecordingOverlayCenterpieceMode::SignalCrown => "signal_crown",
        RecordingOverlayCenterpieceMode::Gyroscope => "gyroscope",
        RecordingOverlayCenterpieceMode::HoloGlobe => "holo_globe",
        RecordingOverlayCenterpieceMode::RingedPlanet => "ringed_planet",
        RecordingOverlayCenterpieceMode::PlasmaOrb => "plasma_orb",
        RecordingOverlayCenterpieceMode::BlackHole => "black_hole",
        RecordingOverlayCenterpieceMode::Jellyfish => "jellyfish",
        RecordingOverlayCenterpieceMode::None => "none",
    }
}

fn recording_overlay_status_icon_style_key(
    style: RecordingOverlayStatusIconStyle,
) -> &'static str {
    match style {
        RecordingOverlayStatusIconStyle::Auto => "auto",
        RecordingOverlayStatusIconStyle::Capsule => "capsule",
        RecordingOverlayStatusIconStyle::Bare => "bare",
        RecordingOverlayStatusIconStyle::Ring => "ring",
        RecordingOverlayStatusIconStyle::Tile => "tile",
        RecordingOverlayStatusIconStyle::Dot => "dot",
        RecordingOverlayStatusIconStyle::Orb => "orb",
        RecordingOverlayStatusIconStyle::Coin => "coin",
    }
}

fn recording_overlay_animated_border_mode_key(
    mode: RecordingOverlayAnimatedBorderMode,
) -> &'static str {
    match mode {
        RecordingOverlayAnimatedBorderMode::ShimmerEdge => "shimmer_edge",
        RecordingOverlayAnimatedBorderMode::TravelingHighlight => "traveling_highlight",
        RecordingOverlayAnimatedBorderMode::BreathingContour => "breathing_contour",
        RecordingOverlayAnimatedBorderMode::SpectrumEdge => "spectrum_edge",
        RecordingOverlayAnimatedBorderMode::None => "none",
    }
}

fn recording_overlay_entrance_animation_key(
    animation: settings::RecordingOverlayEntranceAnimation,
) -> &'static str {
    use settings::RecordingOverlayEntranceAnimation as Entrance;
    match animation {
        Entrance::None => "none",
        Entrance::Spring => "spring",
        Entrance::Blur => "blur",
        Entrance::Rise => "rise",
        Entrance::Island => "island",
        Entrance::Jelly => "jelly",
        Entrance::Portal => "portal",
    }
}

fn recording_overlay_exit_animation_key(
    animation: settings::RecordingOverlayExitAnimation,
) -> &'static str {
    use settings::RecordingOverlayExitAnimation as Exit;
    match animation {
        Exit::None => "none",
        Exit::Shrink => "shrink",
        Exit::Blur => "blur",
        Exit::Island => "island",
        Exit::Drop => "drop",
        Exit::Portal => "portal",
    }
}

fn recording_overlay_bar_style_key(style: RecordingOverlayBarStyle) -> &'static str {
    match style {
        RecordingOverlayBarStyle::Aurora => "aurora",
        RecordingOverlayBarStyle::BloomBounce => "bloom_bounce",
        RecordingOverlayBarStyle::Solid => "solid",
        RecordingOverlayBarStyle::Capsule => "capsule",
        RecordingOverlayBarStyle::Comet => "comet",
        RecordingOverlayBarStyle::Constellation => "constellation",
        RecordingOverlayBarStyle::Crown => "crown",
        RecordingOverlayBarStyle::Daisy => "daisy",
        RecordingOverlayBarStyle::Ember => "ember",
        RecordingOverlayBarStyle::Fireflies => "fireflies",
        RecordingOverlayBarStyle::GardenSway => "garden_sway",
        RecordingOverlayBarStyle::Glow => "glow",
        RecordingOverlayBarStyle::Hologram => "hologram",
        RecordingOverlayBarStyle::Helix => "helix",
        RecordingOverlayBarStyle::Lotus => "lotus",
        RecordingOverlayBarStyle::Matrix => "matrix",
        RecordingOverlayBarStyle::Morse => "morse",
        RecordingOverlayBarStyle::Petals => "petals",
        RecordingOverlayBarStyle::PetalRain => "petal_rain",
        RecordingOverlayBarStyle::Prism => "prism",
        RecordingOverlayBarStyle::PulseRings => "pulse_rings",
        RecordingOverlayBarStyle::Radar => "radar",
        RecordingOverlayBarStyle::Shards => "shards",
        RecordingOverlayBarStyle::Retro => "retro",
        RecordingOverlayBarStyle::Needles => "needles",
        RecordingOverlayBarStyle::Orbit => "orbit",
        RecordingOverlayBarStyle::Skyline => "skyline",
        RecordingOverlayBarStyle::Tuner => "tuner",
        RecordingOverlayBarStyle::Vinyl => "vinyl",
        RecordingOverlayBarStyle::WaveLine => "wave_line",
        RecordingOverlayBarStyle::Mirror => "mirror",
        RecordingOverlayBarStyle::DotMatrix => "dot_matrix",
        RecordingOverlayBarStyle::Spectrum => "spectrum",
        RecordingOverlayBarStyle::Liquid => "liquid",
        RecordingOverlayBarStyle::Pillars => "pillars",
        RecordingOverlayBarStyle::Orbs => "orbs",
        RecordingOverlayBarStyle::Cubes => "cubes",
        RecordingOverlayBarStyle::Ridgeline => "ridgeline",
        RecordingOverlayBarStyle::Carousel => "carousel",
        RecordingOverlayBarStyle::TwistRibbon => "twist_ribbon",
        RecordingOverlayBarStyle::Lightning => "lightning",
        RecordingOverlayBarStyle::NeonTube => "neon_tube",
        RecordingOverlayBarStyle::InkBrush => "ink_brush",
        RecordingOverlayBarStyle::Flame => "flame",
        RecordingOverlayBarStyle::VuMeter => "vu_meter",
    }
}

fn recording_overlay_decapitalize_indicator_mode_key(
    mode: RecordingOverlayDecapitalizeIndicatorMode,
) -> &'static str {
    match mode {
        RecordingOverlayDecapitalizeIndicatorMode::Text => "text",
        RecordingOverlayDecapitalizeIndicatorMode::Custom => "custom",
        RecordingOverlayDecapitalizeIndicatorMode::Hidden => "hidden",
    }
}

fn build_recording_overlay_appearance_payload(
    app_handle: &AppHandle,
) -> RecordingOverlayAppearancePayload {
    let settings = settings::get_settings(app_handle);
    let metrics = recording_overlay_window_metrics(app_handle, current_recording_overlay_layout());
    RecordingOverlayAppearancePayload {
        custom_enabled: settings.recording_overlay_custom_enabled,
        theme: recording_overlay_theme_key(settings.recording_overlay_theme).to_string(),
        background_mode: recording_overlay_background_mode_key(
            settings.recording_overlay_background_mode,
        )
        .to_string(),
        material_mode: recording_overlay_material_mode_key(
            settings.recording_overlay_material_mode,
        )
        .to_string(),
        centerpiece_mode: recording_overlay_centerpiece_mode_key(
            settings.recording_overlay_centerpiece_mode,
        )
        .to_string(),
        animated_border_mode: recording_overlay_animated_border_mode_key(
            settings.recording_overlay_animated_border_mode,
        )
        .to_string(),
        accent_color: settings.recording_overlay_accent_color,
        status_icon_color: settings.recording_overlay_status_icon_color,
        cancel_icon_color: settings.recording_overlay_cancel_icon_color,
        surface_base_color: settings.recording_overlay_surface_base_color,
        body_background_color: settings.recording_overlay_body_background_color,
        show_status_icon: settings.recording_overlay_show_status_icon,
        status_icon_style: recording_overlay_status_icon_style_key(
            settings.recording_overlay_status_icon_style,
        )
        .to_string(),
        show_cancel_button: settings.recording_overlay_show_cancel_button,
        cancel_button_invisible: settings.recording_overlay_cancel_button_invisible,
        bar_count: settings.recording_overlay_bar_count.clamp(3, 16),
        bar_width_px: settings.recording_overlay_bar_width_px.clamp(2, 12),
        bar_style: recording_overlay_bar_style_key(settings.recording_overlay_bar_style)
            .to_string(),
        show_drag_grip: settings.recording_overlay_show_drag_grip,
        entrance_animation: recording_overlay_entrance_animation_key(
            settings.recording_overlay_entrance_animation,
        )
        .to_string(),
        exit_animation: recording_overlay_exit_animation_key(
            settings.recording_overlay_exit_animation,
        )
        .to_string(),
        audio_reactive_scale: settings.recording_overlay_audio_reactive_scale,
        audio_reactive_scale_max_percent: settings
            .recording_overlay_audio_reactive_scale_max_percent
            .clamp(0, 24),
        voice_sensitivity_percent: settings
            .recording_overlay_voice_sensitivity_percent
            .clamp(0, 100),
        animation_softness_percent: settings
            .recording_overlay_animation_softness_percent
            .clamp(0, 100),
        depth_parallax_percent: settings
            .recording_overlay_depth_parallax_percent
            .clamp(0, 100),
        opacity_percent: settings.recording_overlay_opacity_percent.clamp(20, 100),
        silence_fade: settings.recording_overlay_silence_fade,
        silence_opacity_percent: settings
            .recording_overlay_silence_opacity_percent
            .clamp(20, 100),
        decapitalize_indicator_mode: recording_overlay_decapitalize_indicator_mode_key(
            settings.recording_overlay_decapitalize_indicator_mode,
        )
        .to_string(),
        decapitalize_indicator_custom_text: settings
            .recording_overlay_decapitalize_indicator_custom_text,
        decapitalize_indicator_font_family: settings
            .recording_overlay_decapitalize_indicator_font_family,
        decapitalize_indicator_font_size_px: settings
            .recording_overlay_decapitalize_indicator_font_size_px
            .clamp(
                crate::shortcut::RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MIN_FONT_SIZE_PX,
                crate::shortcut::RECORDING_OVERLAY_DECAPITALIZE_INDICATOR_MAX_FONT_SIZE_PX,
            ),
        decapitalize_indicator_color: settings.recording_overlay_decapitalize_indicator_color,
        frame_width_px: metrics.frame_width.round().clamp(0.0, u16::MAX as f64) as u16,
        frame_height_px: metrics.frame_height.round().clamp(0.0, u16::MAX as f64) as u16,
    }
}

fn emit_recording_overlay_appearance_update(app_handle: &AppHandle) {
    let payload = build_recording_overlay_appearance_payload(app_handle);

    let _ = app_handle.emit("recording-overlay-appearance-update", payload.clone());
    let _ = app_handle.emit("recording_overlay_appearance_update", payload.clone());

    if let Some(window) = app_handle.get_webview_window("recording_overlay") {
        let _ = window.emit("recording-overlay-appearance-update", payload.clone());
        let _ = window.emit("recording_overlay_appearance_update", payload);
    }
}

fn calculate_overlay_position_for_window(
    app_handle: &AppHandle,
    metrics: RecordingOverlayWindowMetrics,
) -> Option<(f64, f64)> {
    calculate_recording_overlay_window_geometry(app_handle, metrics, None)
        .map(|geometry| (geometry.x, geometry.y))
}

fn clamp_recording_overlay_window_origin(
    bounds: LogicalBounds,
    metrics: RecordingOverlayWindowMetrics,
    x: f64,
    y: f64,
) -> (f64, f64) {
    let x_margin = if bounds.width > metrics.window_width + (RECORDING_OVERLAY_EDGE_MARGIN * 2.0) {
        RECORDING_OVERLAY_EDGE_MARGIN
    } else {
        0.0
    };
    let y_margin = if bounds.height > metrics.window_height + (RECORDING_OVERLAY_EDGE_MARGIN * 2.0)
    {
        RECORDING_OVERLAY_EDGE_MARGIN
    } else {
        0.0
    };

    let min_x = bounds.x + x_margin;
    let max_x = bounds.x + bounds.width - metrics.window_width - x_margin;
    let min_y = bounds.y + y_margin;
    let max_y = bounds.y + bounds.height - metrics.window_height - y_margin;

    (clamp_f64(x, min_x, max_x), clamp_f64(y, min_y, max_y))
}

/// Start coordinates a frame of `frame_length` may take inside the span
/// `bounds_start..bounds_start + bounds_length`, keeping `edge_margin` clear on
/// both sides when there is room for it.
fn recording_overlay_frame_axis_limits(
    bounds_start: f64,
    bounds_length: f64,
    frame_length: f64,
    edge_margin: f64,
) -> (f64, f64) {
    let margin = if bounds_length > frame_length + (edge_margin * 2.0) {
        edge_margin
    } else {
        0.0
    };

    (
        bounds_start + margin,
        bounds_start + bounds_length - frame_length - margin,
    )
}

fn clamp_recording_overlay_frame_origin(
    bounds: LogicalBounds,
    metrics: RecordingOverlayWindowMetrics,
    edge_margin: f64,
    x: f64,
    y: f64,
) -> (f64, f64) {
    let (min_x, max_x) = recording_overlay_frame_axis_limits(
        bounds.x,
        bounds.width,
        metrics.frame_width,
        edge_margin,
    );
    let (min_y, max_y) = recording_overlay_frame_axis_limits(
        bounds.y,
        bounds.height,
        metrics.frame_height,
        edge_margin,
    );

    (clamp_f64(x, min_x, max_x), clamp_f64(y, min_y, max_y))
}

/// Places a span of `new_length` around the span `default_start..default_start
/// + default_length`: centered on it when that fits between `min_start` and
/// `max_start`, otherwise sharing the edge on the side that ran out of room so
/// the overlay grows away from that edge instead of being pushed off its spot.
fn grow_frame_span_in_place(
    default_start: f64,
    default_length: f64,
    new_length: f64,
    min_start: f64,
    max_start: f64,
) -> f64 {
    let centered = default_start + ((default_length - new_length) / 2.0);
    if centered < min_start {
        default_start
    } else if centered > max_start {
        default_start + default_length - new_length
    } else {
        centered
    }
}

/// The error layout of a manually placed overlay stays inside the work area
/// when the default layout sits inside it. An overlay parked over the taskbar
/// was put there on purpose, so its error layout may use the whole monitor.
fn manual_error_layout_bounds(
    monitor_bounds: LogicalBounds,
    work_area: Option<LogicalBounds>,
    default_frame: LogicalBounds,
) -> LogicalBounds {
    const TOLERANCE: f64 = 0.5;

    match work_area {
        Some(work_area)
            if default_frame.x >= work_area.x - TOLERANCE
                && default_frame.y >= work_area.y - TOLERANCE
                && default_frame.x + default_frame.width
                    <= work_area.x + work_area.width + TOLERANCE
                && default_frame.y + default_frame.height
                    <= work_area.y + work_area.height + TOLERANCE =>
        {
            work_area
        }
        _ => monitor_bounds,
    }
}

/// Error-layout frame origin for a manually placed overlay whose default frame
/// starts at (`default_frame_x`, `default_frame_y`): the error frame grows in
/// place around the default frame, per axis, see `grow_frame_span_in_place`.
fn manual_error_frame_origin(
    monitor_bounds: LogicalBounds,
    work_area: Option<LogicalBounds>,
    default_frame_x: f64,
    default_frame_y: f64,
    default_metrics: RecordingOverlayWindowMetrics,
    error_metrics: RecordingOverlayWindowMetrics,
) -> (f64, f64) {
    // Grow from where the default layout actually sits on this monitor.
    let (default_x, default_y) = clamp_recording_overlay_frame_origin(
        monitor_bounds,
        default_metrics,
        0.0,
        default_frame_x,
        default_frame_y,
    );
    let bounds = manual_error_layout_bounds(
        monitor_bounds,
        work_area,
        LogicalBounds {
            x: default_x,
            y: default_y,
            width: default_metrics.frame_width,
            height: default_metrics.frame_height,
        },
    );
    let (min_x, max_x) = recording_overlay_frame_axis_limits(
        bounds.x,
        bounds.width,
        error_metrics.frame_width,
        RECORDING_OVERLAY_EDGE_MARGIN,
    );
    let (min_y, max_y) = recording_overlay_frame_axis_limits(
        bounds.y,
        bounds.height,
        error_metrics.frame_height,
        RECORDING_OVERLAY_EDGE_MARGIN,
    );
    let x = grow_frame_span_in_place(
        default_x,
        default_metrics.frame_width,
        error_metrics.frame_width,
        min_x,
        max_x,
    );
    let y = grow_frame_span_in_place(
        default_y,
        default_metrics.frame_height,
        error_metrics.frame_height,
        min_y,
        max_y,
    );

    // A shared edge stays exactly where the default frame had it, so only the
    // bounds themselves clamp here, without the edge margin.
    clamp_recording_overlay_frame_origin(bounds, error_metrics, 0.0, x, y)
}

/// Default-frame starts that `grow_frame_span_in_place` could have turned into
/// an error frame starting at `error_start`: centered growth, shared end edge,
/// shared start edge.
fn default_span_candidates(error_start: f64, error_length: f64, default_length: f64) -> [f64; 3] {
    [
        error_start + ((error_length - default_length) / 2.0),
        error_start + error_length - default_length,
        error_start,
    ]
}

/// Inverse of `manual_error_frame_origin` for an error overlay the user
/// dragged: the default frame origin whose error placement best reproduces the
/// dropped error frame. Among equally good candidates the one closest to the
/// previously saved origin wins, so dropping the error overlay where it already
/// was keeps the saved spot instead of re-centering the default frame on it.
fn manual_default_frame_origin_for_error_frame(
    monitor_bounds: LogicalBounds,
    work_area: Option<LogicalBounds>,
    error_frame_x: f64,
    error_frame_y: f64,
    default_metrics: RecordingOverlayWindowMetrics,
    error_metrics: RecordingOverlayWindowMetrics,
    previous_default_frame: Option<(f64, f64)>,
) -> (f64, f64) {
    let x_candidates = default_span_candidates(
        error_frame_x,
        error_metrics.frame_width,
        default_metrics.frame_width,
    );
    let y_candidates = default_span_candidates(
        error_frame_y,
        error_metrics.frame_height,
        default_metrics.frame_height,
    );

    let mut best = ((x_candidates[0], y_candidates[0]), (i64::MAX, f64::MAX));
    for candidate_y in y_candidates {
        for candidate_x in x_candidates {
            let (placed_x, placed_y) = manual_error_frame_origin(
                monitor_bounds,
                work_area,
                candidate_x,
                candidate_y,
                default_metrics,
                error_metrics,
            );
            // Half-pixel units keep float noise from deciding between
            // candidates that reproduce the drop equally well.
            let placement_error = ((placed_x - error_frame_x)
                .abs()
                .max((placed_y - error_frame_y).abs())
                * 2.0)
                .round() as i64;
            let drift = previous_default_frame
                .map(|(previous_x, previous_y)| {
                    (candidate_x - previous_x)
                        .abs()
                        .max((candidate_y - previous_y).abs())
                })
                .unwrap_or(0.0);
            let score = (placement_error, drift);
            if score < best.1 {
                best = ((candidate_x, candidate_y), score);
            }
        }
    }

    best.0
}

/// The manually saved default-frame origin, in logical pixels of a monitor
/// with `scale`.
fn saved_manual_default_frame_origin(app_handle: &AppHandle, scale: f64) -> Option<(f64, f64)> {
    let settings = settings::get_settings(app_handle);
    if !settings.recording_overlay_use_manual_position {
        return None;
    }

    let x = settings.recording_overlay_custom_x_px as f64;
    let y = settings.recording_overlay_custom_y_px as f64;
    if settings.recording_overlay_manual_position_uses_physical_px {
        Some((x / scale, y / scale))
    } else {
        Some((x, y))
    }
}

fn recording_overlay_manual_frame_origin(
    app_handle: &AppHandle,
    metrics: RecordingOverlayWindowMetrics,
    saved_frame_x: f64,
    saved_frame_y: f64,
    monitor: &tauri::Monitor,
) -> (f64, f64) {
    // The user chose this spot, taskbar included, so the default layout may
    // use the whole monitor.
    let monitor_bounds = get_monitor_logical_bounds(monitor);
    match metrics.layout {
        RecordingOverlayLayout::Default => clamp_recording_overlay_frame_origin(
            monitor_bounds,
            metrics,
            0.0,
            saved_frame_x,
            saved_frame_y,
        ),
        RecordingOverlayLayout::Error => manual_error_frame_origin(
            monitor_bounds,
            get_monitor_logical_work_area_bounds(monitor),
            saved_frame_x,
            saved_frame_y,
            recording_overlay_geometry_metrics(app_handle, RecordingOverlayLayout::Default),
            metrics,
        ),
    }
}

#[cfg(windows)]
pub(crate) fn native_overlay_position(
    app: &AppHandle,
    m: native_overlay::paint::Metrics,
    near: Option<windows::Win32::Foundation::POINT>,
) -> Option<(windows::Win32::Foundation::POINT, f32)> {
    let zoom = windows_text_scale_factor();
    let metrics = scale_recording_overlay_metrics(RecordingOverlayWindowMetrics {
        // Manual coordinates describe the web default frame. Use its center
        // and edge anchoring for any differently sized native frame.
        layout: RecordingOverlayLayout::Error,
        frame_width: m.w as f64,
        frame_height: m.h as f64,
        padding: m.pad as f64,
        window_width: (m.w + 2 * m.pad) as f64,
        window_height: (m.h + 2 * m.pad) as f64,
    }, zoom);
    let g = calculate_recording_overlay_window_geometry(app, metrics, near.map(|p| (p.x as f64, p.y as f64)))?;
    let pos = windows::Win32::Foundation::POINT {
        x: (g.x * g.scale_factor).round() as i32,
        y: (g.y * g.scale_factor).round() as i32,
    };
    Some((pos, (g.scale_factor * zoom) as f32))
}

fn calculate_recording_overlay_window_geometry(
    app_handle: &AppHandle,
    metrics: RecordingOverlayWindowMetrics,
    near: Option<(f64, f64)>,
) -> Option<RecordingOverlayWindowGeometry> {
    let settings = settings::get_settings(app_handle);

    let (monitor, window_x, window_y, frame_anchored) = if settings
        .recording_overlay_use_manual_position
    {
        let default_metrics =
            recording_overlay_geometry_metrics(app_handle, RecordingOverlayLayout::Default);
        let (monitor, saved_frame_x, saved_frame_y) =
            if settings.recording_overlay_manual_position_uses_physical_px {
                let monitor = get_monitor_for_scaled_physical_rect(
                    app_handle,
                    settings.recording_overlay_custom_x_px as f64,
                    settings.recording_overlay_custom_y_px as f64,
                    default_metrics.frame_width,
                    default_metrics.frame_height,
                )
                .or_else(|| get_monitor_with_cursor(app_handle))?;
                let scale = monitor.scale_factor();
                (
                    monitor,
                    settings.recording_overlay_custom_x_px as f64 / scale,
                    settings.recording_overlay_custom_y_px as f64 / scale,
                )
            } else {
                let anchor_x = settings.recording_overlay_custom_x_px as f64
                    + (default_metrics.frame_width / 2.0);
                let anchor_y = settings.recording_overlay_custom_y_px as f64
                    + (default_metrics.frame_height / 2.0);
                let monitor = get_monitor_for_logical_point(app_handle, anchor_x, anchor_y)
                    .or_else(|| get_monitor_with_cursor(app_handle))?;
                (
                    monitor,
                    settings.recording_overlay_custom_x_px as f64,
                    settings.recording_overlay_custom_y_px as f64,
                )
            };
        let (frame_x, frame_y) = recording_overlay_manual_frame_origin(
            app_handle,
            metrics,
            saved_frame_x,
            saved_frame_y,
            &monitor,
        );
        let window_x = frame_x - metrics.padding;
        let window_y = frame_y - metrics.padding;
        (monitor, window_x, window_y, true)
    } else {
        let monitor = near
            .and_then(|(x, y)| get_monitor_for_physical_point(app_handle, x, y))
            .or_else(|| get_monitor_with_cursor(app_handle))?;
        let is_corner = matches!(
            settings.overlay_position,
            OverlayPosition::TopLeft
                | OverlayPosition::TopRight
                | OverlayPosition::BottomLeft
                | OverlayPosition::BottomRight
        );
        let full_bounds = get_monitor_logical_bounds(&monitor);
        let work_area_bounds =
            get_monitor_logical_work_area_bounds(&monitor).unwrap_or(full_bounds);
        let bounds = if is_corner {
            if settings.auto_position_allow_reserved_areas {
                full_bounds
            } else {
                work_area_bounds
            }
        } else {
            get_monitor_logical_auto_position_bounds(
                &monitor,
                settings.auto_position_allow_reserved_areas,
            )
        };

        if is_corner {
            let bottom_reserved_height = (full_bounds.y + full_bounds.height
                - (work_area_bounds.y + work_area_bounds.height))
                .max(0.0);
            let frame_x = match settings.overlay_position {
                OverlayPosition::TopLeft => bounds.x + RECORDING_OVERLAY_CORNER_INSET,
                OverlayPosition::BottomLeft => {
                    let left_inset = if settings.auto_position_allow_reserved_areas
                        && bottom_reserved_height > 0.0
                    {
                        bottom_reserved_height + RECORDING_OVERLAY_TASKBAR_WIDGET_GAP
                    } else {
                        RECORDING_OVERLAY_CORNER_INSET
                    };
                    bounds.x + left_inset
                }
                OverlayPosition::TopRight | OverlayPosition::BottomRight => {
                    bounds.x + bounds.width - metrics.frame_width - RECORDING_OVERLAY_CORNER_INSET
                }
                _ => unreachable!(),
            };
            let frame_y = match settings.overlay_position {
                OverlayPosition::TopLeft | OverlayPosition::TopRight => {
                    bounds.y + RECORDING_OVERLAY_CORNER_INSET
                }
                OverlayPosition::BottomLeft => {
                    let bottom_inset = if settings.auto_position_allow_reserved_areas
                        && bottom_reserved_height > 0.0
                    {
                        RECORDING_OVERLAY_CORNER_INSET + RECORDING_OVERLAY_TASKBAR_VERTICAL_LIFT
                    } else {
                        RECORDING_OVERLAY_CORNER_INSET
                    };
                    bounds.y + bounds.height - metrics.frame_height - bottom_inset
                }
                OverlayPosition::BottomRight => {
                    bounds.y + bounds.height - metrics.frame_height - RECORDING_OVERLAY_CORNER_INSET
                }
                _ => unreachable!(),
            };
            (
                monitor,
                frame_x - metrics.padding,
                frame_y - metrics.padding,
                true,
            )
        } else {
            let window_x = bounds.x + (bounds.width - metrics.window_width) / 2.0;
            let window_y = match settings.overlay_position {
                OverlayPosition::Top => bounds.y + OVERLAY_TOP_OFFSET,
                OverlayPosition::Bottom | OverlayPosition::None => {
                    bounds.y + bounds.height - metrics.window_height - OVERLAY_BOTTOM_OFFSET
                }
                OverlayPosition::TopLeft
                | OverlayPosition::TopRight
                | OverlayPosition::BottomLeft
                | OverlayPosition::BottomRight => unreachable!(),
            };
            (monitor, window_x, window_y, false)
        }
    };

    if !frame_anchored {
        let bounds = get_monitor_logical_auto_position_bounds(
            &monitor,
            settings.auto_position_allow_reserved_areas,
        );
        let (clamped_x, clamped_y) =
            clamp_recording_overlay_window_origin(bounds, metrics, window_x, window_y);
        return Some(RecordingOverlayWindowGeometry {
            x: clamped_x,
            y: clamped_y,
            width: metrics.window_width,
            height: metrics.window_height,
            scale_factor: monitor.scale_factor(),
        });
    }

    Some(RecordingOverlayWindowGeometry {
        x: window_x,
        y: window_y,
        width: metrics.window_width,
        height: metrics.window_height,
        scale_factor: monitor.scale_factor(),
    })
}

fn set_last_self_applied_origin(origin: Option<(i32, i32)>) {
    if let Ok(mut last) = LAST_SELF_APPLIED_ORIGIN.lock() {
        *last = origin;
    }
}

fn is_self_applied_origin(x_px: i32, y_px: i32) -> bool {
    LAST_SELF_APPLIED_ORIGIN
        .lock()
        .ok()
        .and_then(|last| *last)
        // Non-Windows placement goes through logical coordinates and may
        // round differently from what the OS reports back.
        .is_some_and(|(x, y)| (x - x_px).abs() <= 1 && (y - y_px).abs() <= 1)
}

fn apply_recording_overlay_window_geometry(
    overlay_window: &tauri::webview::WebviewWindow,
    geometry: RecordingOverlayWindowGeometry,
    show_window: bool,
) {
    set_last_self_applied_origin(Some((
        (geometry.x * geometry.scale_factor).round() as i32,
        (geometry.y * geometry.scale_factor).round() as i32,
    )));

    #[cfg(target_os = "windows")]
    {
        apply_recording_overlay_geometry_native(overlay_window, geometry, show_window);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = show_window;

        #[cfg(target_os = "linux")]
        if LAYER_SHELL_ACTIVE.load(Ordering::SeqCst) {
            // GTK objects must be touched on the main thread.
            let window = overlay_window.clone();
            let _ = overlay_window.run_on_main_thread(move || match window.gtk_window() {
                Ok(gtk_window) => configure_layer_shell_geometry(&gtk_window, geometry),
                Err(error) => log::error!("Failed to access GTK overlay window: {error}"),
            });
            return;
        }

        let _ = overlay_window.set_size(tauri::Size::Logical(tauri::LogicalSize {
            width: geometry.width,
            height: geometry.height,
        }));
        let _ = overlay_window.set_position(tauri::Position::Logical(tauri::LogicalPosition {
            x: geometry.x,
            y: geometry.y,
        }));
    }
}

fn apply_recording_overlay_layout(app_handle: &AppHandle, metrics: RecordingOverlayWindowMetrics) {
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        if let Some(geometry) = calculate_recording_overlay_window_geometry(app_handle, metrics, None) {
            apply_recording_overlay_window_geometry(&overlay_window, geometry, false);
        }
        emit_recording_overlay_appearance_update(app_handle);
    }
}

fn reassert_recording_overlay_window_geometry(app_handle: &AppHandle) {
    let app_clone = app_handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        // Monitor and cursor lookups use GDK/Xlib on Linux and NSScreen on
        // macOS, which are only safe on the main thread.
        let app_for_main = app_clone.clone();
        let _ = app_clone.run_on_main_thread(move || {
            let metrics = recording_overlay_geometry_metrics(
                &app_for_main,
                current_recording_overlay_layout(),
            );
            if let Some(overlay_window) = app_for_main.get_webview_window("recording_overlay") {
                if let Some(geometry) =
                    calculate_recording_overlay_window_geometry(&app_for_main, metrics, None)
                {
                    apply_recording_overlay_window_geometry(&overlay_window, geometry, false);
                }
            }
        });
    });
}

pub fn show_positioned_recording_overlay_window(app_handle: &AppHandle) {
    if !settings::get_settings(app_handle).recording_overlay_enabled {
        return;
    }

    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        // A settings demo can be running even when the WebView is selected.
        #[cfg(windows)]
        native_overlay::dismiss_demo();
        // Supersede any exit animation still waiting to hide the window.
        mark_recording_overlay_window_shown();
        let metrics =
            recording_overlay_geometry_metrics(app_handle, current_recording_overlay_layout());
        let preserve_visible_position = current_recording_overlay_layout()
            == RecordingOverlayLayout::Default
            && overlay_window.is_visible().unwrap_or(false);

        if preserve_visible_position {
            let _ = overlay_window.show();
            #[cfg(target_os = "windows")]
            force_overlay_topmost(&overlay_window);
            #[cfg(not(target_os = "windows"))]
            {
                let _ = overlay_window.set_always_on_top(true);
            }
            return;
        }

        if let Some(geometry) = calculate_recording_overlay_window_geometry(app_handle, metrics, None) {
            apply_recording_overlay_window_geometry(&overlay_window, geometry, false);
        }

        let _ = overlay_window.show();

        if let Some(geometry) = calculate_recording_overlay_window_geometry(app_handle, metrics, None) {
            apply_recording_overlay_window_geometry(&overlay_window, geometry, true);
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = overlay_window.set_always_on_top(true);
        }

        reassert_recording_overlay_window_geometry(app_handle);
    }
}

fn current_recording_overlay_layout() -> RecordingOverlayLayout {
    match RECORDING_OVERLAY_LAYOUT.load(Ordering::SeqCst) {
        1 => RecordingOverlayLayout::Error,
        _ => RecordingOverlayLayout::Default,
    }
}

fn recording_overlay_default_width(app_handle: &AppHandle) -> f64 {
    let settings = settings::get_settings(app_handle);
    let bar_count = settings.recording_overlay_bar_count.clamp(3, 16) as f64;
    let minimum_width = settings.recording_overlay_width_px.clamp(172, 420) as f64;
    let base_bar_width = settings.recording_overlay_bar_width_px.clamp(2, 12) as f64;
    let bar_width = match settings.recording_overlay_bar_style {
        RecordingOverlayBarStyle::Vinyl => base_bar_width + 6.0,
        RecordingOverlayBarStyle::BloomBounce
        | RecordingOverlayBarStyle::Daisy
        | RecordingOverlayBarStyle::Lotus
        | RecordingOverlayBarStyle::GardenSway => base_bar_width + 10.0,
        RecordingOverlayBarStyle::Constellation
        | RecordingOverlayBarStyle::Fireflies
        | RecordingOverlayBarStyle::Helix
        | RecordingOverlayBarStyle::Petals
        | RecordingOverlayBarStyle::PetalRain
        | RecordingOverlayBarStyle::PulseRings => base_bar_width + 8.0,
        RecordingOverlayBarStyle::Orbit
        | RecordingOverlayBarStyle::Tuner
        | RecordingOverlayBarStyle::Morse => base_bar_width + 2.0,
        // A pillar adds its receding side face, half as deep as it is wide.
        RecordingOverlayBarStyle::Pillars => {
            base_bar_width + (base_bar_width / 2.0).round().max(2.0)
        }
        RecordingOverlayBarStyle::Orbs | RecordingOverlayBarStyle::Cubes => {
            (base_bar_width + 4.0).max(8.0)
        }
        _ => base_bar_width,
    };
    let bar_gap_count = if bar_count > 1.0 {
        bar_count - 1.0
    } else {
        0.0
    };
    let bar_track_width = (bar_count * bar_width) + (bar_gap_count * RECORDING_OVERLAY_BAR_GAP);
    let status_icon_width = if settings.recording_overlay_show_status_icon {
        28.0
    } else {
        0.0
    };
    let cancel_button_width = if settings.recording_overlay_show_cancel_button {
        28.0
    } else {
        0.0
    };

    (32.0 + status_icon_width + cancel_button_width + bar_track_width).max(minimum_width)
}

fn recording_overlay_frame_dimensions(
    app_handle: &AppHandle,
    layout: RecordingOverlayLayout,
) -> (f64, f64) {
    match layout {
        RecordingOverlayLayout::Default => {
            (recording_overlay_default_width(app_handle), OVERLAY_HEIGHT)
        }
        RecordingOverlayLayout::Error => (ERROR_OVERLAY_WIDTH, ERROR_OVERLAY_HEIGHT),
    }
}

fn recording_overlay_window_padding(
    app_handle: &AppHandle,
    layout: RecordingOverlayLayout,
    frame_width: f64,
    frame_height: f64,
) -> f64 {
    let settings = settings::get_settings(app_handle);
    let reactive_padding = if settings.recording_overlay_audio_reactive_scale {
        let boost = settings
            .recording_overlay_audio_reactive_scale_max_percent
            .clamp(0, 24) as f64
            / 100.0;
        frame_width.max(frame_height) * boost * 0.5
    } else {
        0.0
    };

    let style_padding = match settings.recording_overlay_bar_style {
        RecordingOverlayBarStyle::Aurora
        | RecordingOverlayBarStyle::Glow
        | RecordingOverlayBarStyle::Comet
        | RecordingOverlayBarStyle::Ember
        | RecordingOverlayBarStyle::WaveLine
        | RecordingOverlayBarStyle::Spectrum
        | RecordingOverlayBarStyle::Lightning
        | RecordingOverlayBarStyle::NeonTube
        | RecordingOverlayBarStyle::Flame => 6.0,
        RecordingOverlayBarStyle::BloomBounce
        | RecordingOverlayBarStyle::Daisy
        | RecordingOverlayBarStyle::Lotus
        | RecordingOverlayBarStyle::GardenSway => 12.0,
        RecordingOverlayBarStyle::Constellation
        | RecordingOverlayBarStyle::Fireflies
        | RecordingOverlayBarStyle::Helix
        | RecordingOverlayBarStyle::Petals
        | RecordingOverlayBarStyle::PetalRain
        | RecordingOverlayBarStyle::PulseRings => 10.0,
        _ => 4.0,
    };

    let centerpiece_padding = match settings.recording_overlay_centerpiece_mode {
        RecordingOverlayCenterpieceMode::AuroraRibbon => 10.0,
        RecordingOverlayCenterpieceMode::OrbitalBeads
        | RecordingOverlayCenterpieceMode::HaloCore
        | RecordingOverlayCenterpieceMode::BloomHeart
        | RecordingOverlayCenterpieceMode::SignalCrown
        | RecordingOverlayCenterpieceMode::Gyroscope
        | RecordingOverlayCenterpieceMode::HoloGlobe
        | RecordingOverlayCenterpieceMode::RingedPlanet
        | RecordingOverlayCenterpieceMode::PlasmaOrb
        | RecordingOverlayCenterpieceMode::BlackHole
        | RecordingOverlayCenterpieceMode::Jellyfish => 6.0,
        RecordingOverlayCenterpieceMode::None => 0.0,
    };

    let border_padding = match settings.recording_overlay_animated_border_mode {
        RecordingOverlayAnimatedBorderMode::TravelingHighlight
        | RecordingOverlayAnimatedBorderMode::SpectrumEdge => 6.0,
        RecordingOverlayAnimatedBorderMode::BreathingContour => 5.0,
        RecordingOverlayAnimatedBorderMode::ShimmerEdge => 4.0,
        RecordingOverlayAnimatedBorderMode::None => 0.0,
    };

    let ambient_padding = match settings.recording_overlay_background_mode {
        RecordingOverlayBackgroundMode::Mist
        | RecordingOverlayBackgroundMode::SoftGlowField
        | RecordingOverlayBackgroundMode::SilkFog => 6.0,
        RecordingOverlayBackgroundMode::PetalsHaze
        | RecordingOverlayBackgroundMode::Stardust
        | RecordingOverlayBackgroundMode::FireflyVeil
        | RecordingOverlayBackgroundMode::RoseSparks
        | RecordingOverlayBackgroundMode::HorizonGrid
        | RecordingOverlayBackgroundMode::StarfieldWarp
        | RecordingOverlayBackgroundMode::TunnelRings
        | RecordingOverlayBackgroundMode::GalaxySpiral
        | RecordingOverlayBackgroundMode::DotSwell
        | RecordingOverlayBackgroundMode::AuroraCurtain
        | RecordingOverlayBackgroundMode::NeonRain
        | RecordingOverlayBackgroundMode::Kintsugi => 4.0,
        RecordingOverlayBackgroundMode::None => 0.0,
    };

    let material_padding = match settings.recording_overlay_material_mode {
        // The keycap wall and the clay drop shadow sit below the frame.
        RecordingOverlayMaterialMode::Clay | RecordingOverlayMaterialMode::Keycap => 6.0,
        RecordingOverlayMaterialMode::VelvetNeon
        | RecordingOverlayMaterialMode::CandyChrome
        | RecordingOverlayMaterialMode::Graphite
        | RecordingOverlayMaterialMode::Obsidian
        | RecordingOverlayMaterialMode::GradientMesh
        | RecordingOverlayMaterialMode::Porcelain
        | RecordingOverlayMaterialMode::HoloFoil => 5.0,
        RecordingOverlayMaterialMode::LiquidGlass
        | RecordingOverlayMaterialMode::Pearl
        | RecordingOverlayMaterialMode::Frost => 3.0,
    };

    let parallax_padding = settings
        .recording_overlay_depth_parallax_percent
        .clamp(0, 100) as f64
        * 0.08;

    let layout_padding = match layout {
        RecordingOverlayLayout::Error => 10.0,
        RecordingOverlayLayout::Default => 4.0,
    };

    // The portal animations draw a tilted, glowing ring above the frame's top edge.
    let animation_padding = if settings.recording_overlay_entrance_animation
        == settings::RecordingOverlayEntranceAnimation::Portal
        || settings.recording_overlay_exit_animation
            == settings::RecordingOverlayExitAnimation::Portal
    {
        22.0
    } else {
        0.0
    };

    // Keep extra transparent room around overlays that scale or glow so the
    // visible frame can grow inside the window without clipping.
    (reactive_padding
        .max(style_padding)
        .max(centerpiece_padding)
        .max(border_padding)
        .max(ambient_padding)
        .max(material_padding)
        .max(animation_padding)
        + parallax_padding
        + layout_padding)
        .ceil()
}

fn recording_overlay_window_metrics(
    app_handle: &AppHandle,
    layout: RecordingOverlayLayout,
) -> RecordingOverlayWindowMetrics {
    let (frame_width, frame_height) = recording_overlay_frame_dimensions(app_handle, layout);
    let padding = recording_overlay_window_padding(app_handle, layout, frame_width, frame_height);

    RecordingOverlayWindowMetrics {
        layout,
        frame_width,
        frame_height,
        padding,
        window_width: frame_width + (padding * 2.0),
        window_height: frame_height + (padding * 2.0),
    }
}

#[cfg(any(target_os = "windows", test))]
fn scale_recording_overlay_metrics(
    metrics: RecordingOverlayWindowMetrics,
    content_scale: f64,
) -> RecordingOverlayWindowMetrics {
    RecordingOverlayWindowMetrics {
        layout: metrics.layout,
        frame_width: metrics.frame_width * content_scale,
        frame_height: metrics.frame_height * content_scale,
        padding: metrics.padding * content_scale,
        window_width: metrics.window_width * content_scale,
        window_height: metrics.window_height * content_scale,
    }
}

fn recording_overlay_geometry_metrics(
    app_handle: &AppHandle,
    layout: RecordingOverlayLayout,
) -> RecordingOverlayWindowMetrics {
    let metrics = recording_overlay_window_metrics(app_handle, layout);

    #[cfg(target_os = "windows")]
    {
        return scale_recording_overlay_metrics(metrics, windows_text_scale_factor());
    }

    #[cfg(not(target_os = "windows"))]
    metrics
}

fn set_recording_overlay_layout(app_handle: &AppHandle, layout: RecordingOverlayLayout) {
    let previous_layout = RECORDING_OVERLAY_LAYOUT.swap(layout as u8, Ordering::SeqCst);
    let preserve_visible_position = previous_layout == layout as u8
        && layout == RecordingOverlayLayout::Default
        && app_handle
            .get_webview_window("recording_overlay")
            .and_then(|window| window.is_visible().ok())
            .unwrap_or(false);

    if preserve_visible_position {
        emit_recording_overlay_appearance_update(app_handle);
        return;
    }

    let metrics = recording_overlay_geometry_metrics(app_handle, layout);
    apply_recording_overlay_layout(app_handle, metrics);
}

pub fn set_recording_overlay_default_layout(app_handle: &AppHandle) {
    set_recording_overlay_layout(app_handle, RecordingOverlayLayout::Default);
}

pub fn set_recording_overlay_error_layout(app_handle: &AppHandle) {
    set_recording_overlay_layout(app_handle, RecordingOverlayLayout::Error);
}

fn soniox_live_preview_dimensions(app_settings: &settings::AppSettings) -> (f64, f64) {
    match app_settings.soniox_live_preview_size {
        SonioxLivePreviewSize::Small => (
            SONIOX_LIVE_PREVIEW_SMALL_WIDTH,
            SONIOX_LIVE_PREVIEW_SMALL_HEIGHT,
        ),
        SonioxLivePreviewSize::Medium => (
            SONIOX_LIVE_PREVIEW_MEDIUM_WIDTH,
            SONIOX_LIVE_PREVIEW_MEDIUM_HEIGHT,
        ),
        SonioxLivePreviewSize::Large => (
            SONIOX_LIVE_PREVIEW_LARGE_WIDTH,
            SONIOX_LIVE_PREVIEW_LARGE_HEIGHT,
        ),
        SonioxLivePreviewSize::Custom => (
            app_settings.soniox_live_preview_custom_width_px.clamp(
                SONIOX_LIVE_PREVIEW_MIN_CUSTOM_WIDTH_PX,
                SONIOX_LIVE_PREVIEW_MAX_CUSTOM_WIDTH_PX,
            ) as f64,
            app_settings.soniox_live_preview_custom_height_px.clamp(
                SONIOX_LIVE_PREVIEW_MIN_CUSTOM_HEIGHT_PX,
                SONIOX_LIVE_PREVIEW_MAX_CUSTOM_HEIGHT_PX,
            ) as f64,
        ),
    }
}

fn clamp_f64(value: f64, min: f64, max: f64) -> f64 {
    if max <= min {
        return min;
    }
    value.max(min).min(max)
}

fn normalize_preview_color(value: &str, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.len() == 7
        && trimmed.starts_with('#')
        && trimmed.chars().skip(1).all(|c| c.is_ascii_hexdigit())
    {
        return format!("#{}", trimmed[1..].to_ascii_lowercase());
    }
    fallback.to_string()
}

fn soniox_live_preview_theme_key(theme: SonioxLivePreviewTheme) -> &'static str {
    match theme {
        SonioxLivePreviewTheme::MainDark => "main_dark",
        SonioxLivePreviewTheme::Ocean => "ocean",
        SonioxLivePreviewTheme::Light => "light",
    }
}

fn build_soniox_live_preview_appearance_payload(
    app_handle: &AppHandle,
) -> SonioxLivePreviewAppearancePayload {
    let app_settings = settings::get_settings(app_handle);
    SonioxLivePreviewAppearancePayload {
        theme: soniox_live_preview_theme_key(app_settings.soniox_live_preview_theme).to_string(),
        opacity_percent: app_settings
            .soniox_live_preview_opacity_percent
            .clamp(35, 100),
        font_color: normalize_preview_color(
            &app_settings.soniox_live_preview_font_color,
            "#f5f5f5",
        ),
        interim_font_color: normalize_preview_color(
            &app_settings.soniox_live_preview_interim_font_color,
            "#f5f5f5",
        ),
        accent_color: normalize_preview_color(
            &app_settings.soniox_live_preview_accent_color,
            "#ff4d8d",
        ),
        interim_opacity_percent: app_settings
            .soniox_live_preview_interim_opacity_percent
            .clamp(20, 95),
        close_hotkey: app_settings
            .soniox_live_preview_close_hotkey
            .trim()
            .to_string(),
        clear_hotkey: app_settings
            .soniox_live_preview_clear_hotkey
            .trim()
            .to_string(),
        flush_hotkey: app_settings
            .soniox_live_preview_flush_hotkey
            .trim()
            .to_string(),
        process_hotkey: app_settings
            .soniox_live_preview_process_hotkey
            .trim()
            .to_string(),
        insert_hotkey: app_settings
            .soniox_live_preview_insert_hotkey
            .trim()
            .to_string(),
        delete_until_dot_or_comma_hotkey: app_settings
            .soniox_live_preview_delete_until_dot_or_comma_hotkey
            .trim()
            .to_string(),
        delete_until_dot_hotkey: app_settings
            .soniox_live_preview_delete_until_dot_hotkey
            .trim()
            .to_string(),
        delete_last_word_hotkey: app_settings
            .soniox_live_preview_delete_last_word_hotkey
            .trim()
            .to_string(),
        show_clear_button: app_settings.soniox_live_preview_show_clear_button,
        show_flush_button: app_settings.soniox_live_preview_show_flush_button,
        show_process_button: app_settings.soniox_live_preview_show_process_button,
        show_insert_button: app_settings.soniox_live_preview_show_insert_button,
        show_delete_until_dot_or_comma_button: app_settings
            .soniox_live_preview_show_delete_until_dot_or_comma_button,
        show_delete_until_dot_button: app_settings.soniox_live_preview_show_delete_until_dot_button,
        show_delete_last_word_button: app_settings.soniox_live_preview_show_delete_last_word_button,
        ctrl_backspace_delete_last_word: app_settings
            .soniox_live_preview_ctrl_backspace_delete_last_word,
        backspace_delete_last_char: app_settings.soniox_live_preview_backspace_delete_last_char,
        show_drag_grip: app_settings.soniox_live_preview_show_drag_grip,
    }
}

#[cfg(target_os = "windows")]
fn resolve_soniox_live_preview_geometry(app_handle: &AppHandle) -> Option<(f64, f64, f64, f64)> {
    let app_settings = settings::get_settings(app_handle);
    let (width, height) = soniox_live_preview_dimensions(&app_settings);

    if app_settings.soniox_live_preview_position == SonioxLivePreviewPosition::CustomXY {
        return Some((
            app_settings.soniox_live_preview_custom_x_px as f64,
            app_settings.soniox_live_preview_custom_y_px as f64,
            width,
            height,
        ));
    }

    if let Some(monitor) = get_monitor_with_cursor(app_handle) {
        let scale = monitor.scale_factor();
        let bounds = get_monitor_logical_auto_position_bounds(
            &monitor,
            app_settings.auto_position_allow_reserved_areas,
        );

        let x;
        let y;

        match app_settings.soniox_live_preview_position {
            SonioxLivePreviewPosition::Top => {
                x = bounds.x + (bounds.width - width) / 2.0;
                y = bounds.y + SONIOX_LIVE_PREVIEW_TOP_OFFSET;
            }
            SonioxLivePreviewPosition::Bottom => {
                x = bounds.x + (bounds.width - width) / 2.0;
                y = bounds.y + bounds.height - height - SONIOX_LIVE_PREVIEW_BOTTOM_OFFSET;
            }
            SonioxLivePreviewPosition::NearCursor => {
                let (cursor_x, cursor_y) = input::get_cursor_position(app_handle).unwrap_or((
                    monitor.position().x + (monitor.size().width as i32 / 2),
                    monitor.position().y + (monitor.size().height as i32 / 2),
                ));

                let cursor_x_logical = cursor_x as f64 / scale;
                let cursor_y_logical = cursor_y as f64 / scale;
                let distance = app_settings.soniox_live_preview_cursor_offset_px as f64;

                let min_x = bounds.x + SONIOX_LIVE_PREVIEW_CURSOR_EDGE_MARGIN;
                let max_x =
                    bounds.x + bounds.width - width - SONIOX_LIVE_PREVIEW_CURSOR_EDGE_MARGIN;
                let min_y = bounds.y + SONIOX_LIVE_PREVIEW_CURSOR_EDGE_MARGIN;
                let max_y =
                    bounds.y + bounds.height - height - SONIOX_LIVE_PREVIEW_CURSOR_EDGE_MARGIN;

                x = clamp_f64(cursor_x_logical - (width / 2.0), min_x, max_x);
                y = clamp_f64(cursor_y_logical - height - distance, min_y, max_y);
            }
            SonioxLivePreviewPosition::CustomXY => {
                x = app_settings.soniox_live_preview_custom_x_px as f64;
                y = app_settings.soniox_live_preview_custom_y_px as f64;
            }
        }

        return Some((x, y, width, height));
    }
    None
}

/// Creates the recording overlay window and keeps it hidden by default
#[cfg(not(target_os = "macos"))]
pub fn create_recording_overlay(app_handle: &AppHandle) {
    listen_for_overlay_page(app_handle);
    if crate::webview_mode::webviews_disabled() || native_overlay::active() {
        debug!("Skipping WebView overlay creation; the native Windows overlay is lazy");
        return;
    }

    let metrics =
        recording_overlay_geometry_metrics(app_handle, current_recording_overlay_layout());
    let position = calculate_overlay_position_for_window(app_handle, metrics);

    #[cfg(not(target_os = "linux"))]
    if position.is_none() {
        debug!("Failed to determine overlay position, not creating overlay window");
        return;
    }

    // On X11 the overlay must stay resizable. tao turns resizing off on the
    // first map, and GTK then sizes a non-resizable window to its content's
    // natural size, which WebKitWebView reports as 200px tall. The window
    // grew past the 50px its position was computed for, and the card, anchored
    // to the window's bottom edge, was drawn below the screen (#1950). The
    // window has no decorations, so this offers the user nothing new.
    #[cfg(target_os = "linux")]
    let resizable = !crate::utils::is_wayland();
    #[cfg(not(target_os = "linux"))]
    let resizable = false;

    let mut builder = WebviewWindowBuilder::new(
        app_handle,
        "recording_overlay",
        tauri::WebviewUrl::App("src/overlay/index.html".into()),
    )
    .title("Recording")
    .resizable(resizable)
    .inner_size(metrics.window_width, metrics.window_height)
    .shadow(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .accept_first_mouse(true)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    .focused(false)
    .visible(false);

    if let Some((x, y)) = position {
        builder = builder.position(x, y);
    }

    #[cfg(target_os = "windows")]
    match crate::webview_runtime::config(app_handle) {
        Ok(runtime) => {
            builder = builder.data_directory(runtime.data_directory);
            if let Some(browser_args) = runtime.additional_browser_args {
                builder = builder.additional_browser_args(&browser_args);
            }
        }
        Err(error) => log::error!("Failed to configure the shared WebView runtime: {error}"),
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(data_dir) = crate::portable::data_dir() {
        builder = builder.data_directory(data_dir.join("webview"));
    }

    // The overlay must never take keyboard focus from the application being typed into.
    #[cfg(target_os = "linux")]
    let builder = builder.focusable(false);

    match builder.build() {
        Ok(window) => {
            crate::webview_hardening::disable_browser_accelerator_keys(&window);
            crate::webview_recovery::watch(&window);
            #[cfg(windows)]
            {
                // Recovery can destroy a visible WebView without a hide. Its
                // visibility and delayed exit must not outlive the window.
                let app = app_handle.clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        mark_recording_overlay_window_hidden();
                        native_overlay::finish_pending_switch(&app);
                    }
                });
            }
            #[cfg(target_os = "linux")]
            {
                // Ignore failure: compositors without layer-shell keep a regular window.
                if init_gtk_layer_shell(&window) {
                    debug!("GTK layer shell initialized for overlay window");
                } else {
                    debug!("GTK layer shell not available, falling back to regular window");
                    // X11 fallback: otherwise the WM activates the overlay on map and steals focus (#2316)
                    if let Ok(gtk_window) = window.gtk_window() {
                        use gtk::prelude::GtkWindowExt;
                        gtk_window.set_focus_on_map(false);
                    }
                }
            }
            debug!("Recording overlay window created successfully (hidden)");
        }
        Err(e) => {
            debug!("Failed to create recording overlay window: {}", e);
        }
    }
}

#[cfg(target_os = "windows")]
pub fn create_soniox_live_preview_window(app_handle: &AppHandle) {
    if crate::webview_mode::webviews_disabled() {
        debug!("Skipping live preview creation in no-WebView mode");
        return;
    }

    if app_handle
        .get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL)
        .is_some()
    {
        return;
    }

    if let Some((x, y, width, height)) = resolve_soniox_live_preview_geometry(app_handle) {
        let mut builder = WebviewWindowBuilder::new(
            app_handle,
            SONIOX_LIVE_PREVIEW_WINDOW_LABEL,
            tauri::WebviewUrl::App("src/soniox-live-preview/index.html".into()),
        )
        .title("Live Preview")
        .position(x, y)
        .resizable(true)
        .inner_size(width, height)
        .min_inner_size(
            SONIOX_LIVE_PREVIEW_MIN_CUSTOM_WIDTH_PX as f64,
            SONIOX_LIVE_PREVIEW_MIN_CUSTOM_HEIGHT_PX as f64,
        )
        .max_inner_size(
            SONIOX_LIVE_PREVIEW_MAX_CUSTOM_WIDTH_PX as f64,
            SONIOX_LIVE_PREVIEW_MAX_CUSTOM_HEIGHT_PX as f64,
        )
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .accept_first_mouse(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(true)
        .focused(false)
        .visible(false);

        match crate::webview_runtime::config(app_handle) {
            Ok(runtime) => {
                builder = builder.data_directory(runtime.data_directory);
                if let Some(browser_args) = runtime.additional_browser_args {
                    builder = builder.additional_browser_args(&browser_args);
                }
            }
            Err(error) => log::error!("Failed to configure the shared WebView runtime: {error}"),
        }

        match builder.build() {
            Ok(window) => {
                crate::webview_hardening::disable_browser_accelerator_keys(&window);
                crate::webview_recovery::watch(&window);
                debug!("Live preview window created successfully (hidden)");
            }
            Err(e) => {
                debug!("Failed to create live preview window: {}", e);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn create_soniox_live_preview_window(_app_handle: &AppHandle) {}

/// Lazily creates the focused Text-to-Speech playback overlay.
pub fn create_tts_overlay_window(app_handle: &AppHandle) {
    if crate::webview_mode::webviews_disabled() {
        debug!("Skipping Text-to-Speech overlay creation in no-WebView mode");
        return;
    }

    if app_handle
        .get_webview_window(TTS_OVERLAY_WINDOW_LABEL)
        .is_some()
    {
        return;
    }

    let mut builder = tauri::WebviewWindowBuilder::new(
        app_handle,
        TTS_OVERLAY_WINDOW_LABEL,
        tauri::WebviewUrl::App("src/tts-overlay/index.html".into()),
    )
    .title("Text to Speech")
    .resizable(false)
    .inner_size(TTS_OVERLAY_WIDTH, TTS_OVERLAY_HEIGHT)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .accept_first_mouse(true)
    .decorations(false)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    .focused(true)
    .visible(false);

    if let Ok(Some(monitor)) = app_handle.primary_monitor() {
        let scale = monitor.scale_factor();
        let monitor_position = monitor.position();
        let monitor_size = monitor.size();
        let logical_x = monitor_position.x as f64 / scale
            + (monitor_size.width as f64 / scale - TTS_OVERLAY_WIDTH) / 2.0;
        let logical_y = monitor_position.y as f64 / scale + monitor_size.height as f64 / scale
            - TTS_OVERLAY_HEIGHT
            - 84.0;
        builder = builder.position(logical_x, logical_y);
    }

    #[cfg(target_os = "windows")]
    match crate::webview_runtime::config(app_handle) {
        Ok(runtime) => {
            builder = builder.data_directory(runtime.data_directory);
            if let Some(browser_args) = runtime.additional_browser_args {
                builder = builder.additional_browser_args(&browser_args);
            }
        }
        Err(error) => log::error!("Failed to configure the shared WebView runtime: {error}"),
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(data_dir) = crate::portable::data_dir() {
        builder = builder.data_directory(data_dir.join("webview"));
    }

    match builder.build() {
        Ok(window) => {
            crate::webview_hardening::disable_browser_accelerator_keys(&window);
            crate::webview_recovery::watch(&window);
            #[cfg(target_os = "windows")]
            remove_tts_overlay_native_frame(&window);
            log::debug!("Text-to-Speech overlay window created successfully (hidden)");
        }
        Err(error) => log::error!("Failed to create Text-to-Speech overlay window: {error}"),
    }
}

pub fn show_tts_overlay_window(app_handle: &AppHandle) {
    if app_handle
        .get_webview_window(TTS_OVERLAY_WINDOW_LABEL)
        .is_none()
    {
        create_tts_overlay_window(app_handle);
    }

    if let Some(window) = app_handle.get_webview_window(TTS_OVERLAY_WINDOW_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        #[cfg(target_os = "windows")]
        force_overlay_topmost(&window);
        #[cfg(not(target_os = "windows"))]
        let _ = window.set_always_on_top(true);
        let _ = window.set_focus();
    }
}

/// Resizes the TTS overlay around its bottom edge so opening the queue does
/// not make a user-positioned overlay jump down or extend below the taskbar.
pub fn set_tts_overlay_queue_expanded(
    app_handle: &AppHandle,
    expanded: bool,
) -> Result<(), String> {
    let Some(window) = app_handle.get_webview_window(TTS_OVERLAY_WINDOW_LABEL) else {
        return Ok(());
    };
    let position = window.outer_position().map_err(|error| error.to_string())?;
    let current_size = window.outer_size().map_err(|error| error.to_string())?;
    let target_height = if expanded {
        TTS_OVERLAY_QUEUE_HEIGHT
    } else {
        TTS_OVERLAY_HEIGHT
    };
    let current_bottom = position
        .y
        .saturating_add(i32::try_from(current_size.height).unwrap_or(i32::MAX));
    let monitor = get_monitor_for_physical_point(
        app_handle,
        position.x as f64 + current_size.width as f64 / 2.0,
        position.y as f64 + current_size.height as f64 / 2.0,
    );
    let (target_width, target_height, target_x, target_y) = if let Some(monitor) = monitor {
        let bounds = get_monitor_physical_work_area_bounds(&monitor)
            .unwrap_or_else(|| get_monitor_physical_bounds(&monitor));
        let scale = monitor.scale_factor();
        let requested_width = (TTS_OVERLAY_WIDTH * scale).round().max(1.0);
        let requested_height = (target_height * scale).round().max(1.0);
        let minimum_height = (TTS_OVERLAY_HEIGHT * scale)
            .round()
            .max(1.0)
            .min(bounds.height.max(1.0));
        let target_physical_width = requested_width.min(bounds.width.max(1.0));
        let target_physical_height = requested_height
            .min(bounds.height.max(1.0))
            .max(minimum_height);
        let intended_y = current_bottom.saturating_sub(
            target_physical_height.round().min(f64::from(i32::MAX)) as i32,
        );
        (
            target_physical_width.round().max(1.0) as u32,
            target_physical_height.round().max(1.0) as u32,
            clamp_f64(
                position.x as f64,
                bounds.x,
                bounds.x + bounds.width - target_physical_width,
            )
            .round() as i32,
            clamp_f64(
                intended_y as f64,
                bounds.y,
                bounds.y + bounds.height - target_physical_height,
            )
            .round() as i32,
        )
    } else {
        let scale = window.scale_factor().map_err(|error| error.to_string())?;
        let target_physical_width = (TTS_OVERLAY_WIDTH * scale).round().max(1.0) as u32;
        let target_physical_height = (target_height * scale).round().max(1.0) as u32;
        let intended_y = current_bottom.saturating_sub(
            i32::try_from(target_physical_height).unwrap_or(i32::MAX),
        );
        (
            target_physical_width,
            target_physical_height,
            position.x,
            intended_y,
        )
    };

    window
        .set_size(tauri::PhysicalSize::new(target_width, target_height))
        .map_err(|error| error.to_string())?;
    window
        .set_position(PhysicalPosition::new(target_x, target_y))
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Creates the recording overlay panel and keeps it hidden by default (macOS)
#[cfg(target_os = "macos")]
pub fn create_recording_overlay(app_handle: &AppHandle) {
    listen_for_overlay_page(app_handle);
    if crate::webview_mode::webviews_disabled() {
        debug!("Skipping recording overlay creation in no-WebView mode");
        return;
    }

    let metrics =
        recording_overlay_geometry_metrics(app_handle, current_recording_overlay_layout());
    if let Some((x, y)) = calculate_overlay_position_for_window(app_handle, metrics) {
        // PanelBuilder creates a Tauri window then converts it to NSPanel.
        // The window remains registered, so get_webview_window() still works.
        match PanelBuilder::<_, RecordingOverlayPanel>::new(app_handle, "recording_overlay")
            .url(WebviewUrl::App("src/overlay/index.html".into()))
            .title("Recording")
            .position(tauri::Position::Logical(tauri::LogicalPosition { x, y }))
            .level(PanelLevel::Status)
            .size(tauri::Size::Logical(tauri::LogicalSize {
                width: metrics.window_width,
                height: metrics.window_height,
            }))
            .has_shadow(false)
            .transparent(true)
            .no_activate(true)
            .corner_radius(0.0)
            .with_window(|w| w.decorations(false).transparent(true))
            .collection_behavior(
                CollectionBehavior::new()
                    .can_join_all_spaces()
                    .full_screen_auxiliary(),
            )
            .build()
        {
            Ok(panel) => {
                let _ = panel.hide();
            }
            Err(e) => {
                log::error!("Failed to create recording overlay panel: {}", e);
            }
        }
    }
}

pub(crate) fn recording_overlay_enabled(settings: &settings::AppSettings) -> bool {
    if crate::webview_mode::webviews_disabled() {
        settings.low_memory_overlay_enabled
    } else {
        settings.recording_overlay_enabled
    }
}

/// Owned by a shared key press until it dispatches or is abandoned.
pub(crate) struct PendingRecordingOverlay {
    app: AppHandle,
    generation: u64,
}

impl Drop for PendingRecordingOverlay {
    fn drop(&mut self) {
        // A real recording or an error may already own the same window.
        plus_overlay_state::run_recording_overlay_update(&self.app, self.generation, |app| {
            hide_recording_overlay(app);
        });
    }
}

pub(crate) fn show_pending_recording_overlay(app: &AppHandle) -> Option<PendingRecordingOverlay> {
    clear_pending_native_notice();
    let settings = settings::get_settings(app);
    if !recording_overlay_enabled(&settings) {
        return None;
    }
    let generation = plus_overlay_state::invalidate_error_overlay_auto_hide();
    let payload = build_overlay_state_payload("recording", &settings, None, false);
    present_recording_overlay(app, generation, payload);
    Some(PendingRecordingOverlay { app: app.clone(), generation })
}

/// Shows the recording overlay window after applying the latest layout/state.
pub fn show_recording_overlay(
    app_handle: &AppHandle,
    shared_profile: Option<String>,
    recording_session_id: u64,
    captured_active_app: Option<&crate::active_app::ActiveAppContext>,
    allow_active_app_lookup: bool,
) {
    clear_pending_native_notice();
    // Cancel pending error auto-hide timers so a new active overlay is not hidden.
    let overlay_generation = plus_overlay_state::invalidate_error_overlay_auto_hide();

    // Visibility is independent from the selected automatic/manual position.
    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let mut payload = build_overlay_state_payload(
        "recording",
        &settings,
        captured_active_app,
        allow_active_app_lookup,
    );
    payload.shared_profile = shared_profile;
    payload.recording_session_id = Some(recording_session_id);
    present_recording_overlay(app_handle, overlay_generation, payload);
}

fn present_recording_overlay(app_handle: &AppHandle, overlay_generation: u64, payload: OverlayStatePayload) {
    plus_overlay_state::run_recording_overlay_update(
        app_handle,
        overlay_generation,
        move |app_handle| {
            if native_overlay::active() {
                native_overlay::present(app_handle, &payload.state, payload.recording_session_id, String::new());
                return;
            }
            set_recording_overlay_default_layout(app_handle);
            if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
                emit_webview_presentation(&overlay_window, "show-overlay", payload);
                show_positioned_recording_overlay_window(app_handle);
            }
        },
    );
}

/// Shows the transcribing overlay window
pub fn show_transcribing_overlay(app_handle: &AppHandle) {
    // Cancel pending error auto-hide timers so a new active overlay is not hidden.
    let overlay_generation = plus_overlay_state::invalidate_error_overlay_auto_hide();

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let payload = build_overlay_state_payload("transcribing", &settings, None, false);
    present_recording_overlay(app_handle, overlay_generation, payload);
}

/// Shows the Astra fallback status for the dictation that owns the current
/// processing session. This uses the non-activating recording overlay, so the
/// hidden main window and the user's focused application stay untouched.
pub(crate) fn show_astra_fallback_overlay(app_handle: &AppHandle, recording_id: u64) {
    if !crate::session_manager::is_operation_current(app_handle, recording_id) {
        return;
    }

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let generation = plus_overlay_state::current_recording_overlay_generation();
    let payload = build_overlay_state_payload("astra_fallback", &settings, None, false);
    plus_overlay_state::run_recording_overlay_update(app_handle, generation, move |app_handle| {
        if !crate::session_manager::is_operation_current(app_handle, recording_id) {
            return;
        }
        if native_overlay::active() {
            native_overlay::present(app_handle, &payload.state, payload.recording_session_id, String::new());
            return;
        }
        set_recording_overlay_error_layout(app_handle);
        if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
            emit_webview_presentation(&overlay_window, "show-overlay", payload);
            show_positioned_recording_overlay_window(app_handle);
        }
    });
}

/// Clears the fallback notice after the backup route succeeds while keeping
/// the normal processing indicator visible until transcription output finishes.
pub(crate) fn clear_astra_fallback_overlay(app_handle: &AppHandle, recording_id: u64) {
    if !crate::session_manager::is_operation_current(app_handle, recording_id) {
        return;
    }

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let generation = plus_overlay_state::current_recording_overlay_generation();
    let payload = build_overlay_state_payload("transcribing", &settings, None, false);
    plus_overlay_state::run_recording_overlay_update(app_handle, generation, move |app_handle| {
        if !crate::session_manager::is_operation_current(app_handle, recording_id) {
            return;
        }
        if native_overlay::active() {
            native_overlay::present(app_handle, &payload.state, payload.recording_session_id, String::new());
            return;
        }
        set_recording_overlay_default_layout(app_handle);
        if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
            emit_webview_presentation(&overlay_window, "show-overlay", payload);
            show_positioned_recording_overlay_window(app_handle);
        }
    });
}

/// Shows the sending overlay window (for remote API calls)
pub fn show_sending_overlay(app_handle: &AppHandle) {
    // Cancel pending error auto-hide timers so a new active overlay is not hidden.
    let overlay_generation = plus_overlay_state::invalidate_error_overlay_auto_hide();

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let payload = build_overlay_state_payload("sending", &settings, None, false);
    present_recording_overlay(app_handle, overlay_generation, payload);
}

/// Reserve the transition before queuing it, so a provider failure between a
/// worker's check and this call keeps its newer error presentation authoritative.
pub(crate) fn show_processing_overlay_if_generation_matches(
    app_handle: &AppHandle, expected_generation: u64, finalizing: bool,
) {
    let Some(generation) = plus_overlay_state::advance_overlay_generation_if_matches(expected_generation) else {
        return;
    };
    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }
    let payload = build_overlay_state_payload(if finalizing { "finalizing" } else { "sending" }, &settings, None, false);
    present_recording_overlay(app_handle, generation, payload);
}

/// Shows the thinking overlay window (for LLM processing)
pub fn show_thinking_overlay(app_handle: &AppHandle) {
    // Cancel pending error auto-hide timers so a new active overlay is not hidden.
    let overlay_generation = plus_overlay_state::invalidate_error_overlay_auto_hide();

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let payload = build_overlay_state_payload("thinking", &settings, None, false);
    present_recording_overlay(app_handle, overlay_generation, payload);
}

/// Shows the finalizing overlay window (for Soniox live stop/finalization)
pub fn show_finalizing_overlay(app_handle: &AppHandle) {
    // Cancel pending error auto-hide timers so a new active overlay is not hidden.
    let overlay_generation = plus_overlay_state::invalidate_error_overlay_auto_hide();

    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let payload = build_overlay_state_payload("finalizing", &settings, None, false);
    present_recording_overlay(app_handle, overlay_generation, payload);
}

/// Updates the overlay window position based on current settings
pub fn update_overlay_position(app_handle: &AppHandle) {
    // Also reposition a settings demo when the normal renderer is the WebView.
    native_overlay::refresh(app_handle, false);
    if native_overlay::active() {
        return;
    }
    let metrics =
        recording_overlay_geometry_metrics(app_handle, current_recording_overlay_layout());
    apply_recording_overlay_layout(app_handle, metrics);
}

const NO_PENDING_RECORDING_OVERLAY_EXIT: u64 = u64::MAX;

/// How long the window stays up after `hide-overlay` so the exit animation can
/// finish. Must cover the matching animation in RecordingOverlay.css.
pub(crate) fn recording_overlay_exit_hide_delay_ms(
    animation: settings::RecordingOverlayExitAnimation,
) -> u64 {
    use settings::RecordingOverlayExitAnimation as Exit;
    match animation {
        Exit::None => 0,
        Exit::Shrink | Exit::Blur | Exit::Island | Exit::Drop => 260,
        Exit::Portal => 910,
    }
}

/// Bumped on every show/hide of the recording overlay window so a delayed
/// exit-animation hide can tell that a newer presentation took over.
static RECORDING_OVERLAY_VISIBILITY_EPOCH: AtomicU64 = AtomicU64::new(0);
/// Epoch whose exit animation is still playing, if any.
static RECORDING_OVERLAY_PENDING_EXIT_EPOCH: AtomicU64 =
    AtomicU64::new(NO_PENDING_RECORDING_OVERLAY_EXIT);
/// Tracked here instead of querying the window: `is_visible()` blocks on the
/// UI thread, and hide is called from workers that may hold session locks.
static RECORDING_OVERLAY_WINDOW_SHOWN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn recording_webview_shown() -> bool {
    RECORDING_OVERLAY_WINDOW_SHOWN.load(Ordering::SeqCst)
}

fn mark_recording_overlay_window_shown() {
    RECORDING_OVERLAY_VISIBILITY_EPOCH.fetch_add(1, Ordering::SeqCst);
    RECORDING_OVERLAY_WINDOW_SHOWN.store(true, Ordering::SeqCst);
}

fn mark_recording_overlay_window_hidden() -> u64 {
    WEBVIEW_PRESENTATION.lock().unwrap().take();
    RECORDING_OVERLAY_WINDOW_SHOWN.store(false, Ordering::SeqCst);
    RECORDING_OVERLAY_VISIBILITY_EPOCH.fetch_add(1, Ordering::SeqCst) + 1
}

/// Hides the recording overlay window, letting the selected exit animation play first.
pub fn hide_recording_overlay(app_handle: &AppHandle) {
    if native_overlay::active() {
        if maybe_present_pending_native_notice(app_handle) {
            return;
        }
        native_overlay::hide(app_handle, false);
        return;
    }
    // Always hide the overlay regardless of settings - if setting was changed while recording,
    // we still want to hide it properly
    let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") else {
        return;
    };

    let exit_delay_ms = recording_overlay_exit_hide_delay_ms(
        settings::get_settings(app_handle).recording_overlay_exit_animation,
    );
    let animate_exit = exit_delay_ms > 0;

    // Repeated hides during one exit must not restart it or extend the delay.
    if animate_exit
        && RECORDING_OVERLAY_PENDING_EXIT_EPOCH.load(Ordering::SeqCst)
            == RECORDING_OVERLAY_VISIBILITY_EPOCH.load(Ordering::SeqCst)
    {
        return;
    }

    // Emit event to trigger the exit animation
    let was_shown = RECORDING_OVERLAY_WINDOW_SHOWN.load(Ordering::SeqCst);
    let epoch = mark_recording_overlay_window_hidden();
    let _ = overlay_window.emit("hide-overlay", ());

    if !animate_exit || !was_shown {
        // Hide immediately for faster stop/finalization response.
        let _ = overlay_window.hide();
        native_overlay::finish_pending_switch(app_handle);
        return;
    }

    RECORDING_OVERLAY_PENDING_EXIT_EPOCH.store(epoch, Ordering::SeqCst);
    let app_clone = app_handle.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(exit_delay_ms));
        let app_for_hide = app_clone.clone();
        // Check and hide on the UI thread, where shows also run, so a new
        // presentation cannot slip in between the check and the hide.
        if let Err(error) = app_clone.run_on_main_thread(move || {
            if RECORDING_OVERLAY_VISIBILITY_EPOCH.load(Ordering::SeqCst) == epoch {
                if let Some(window) = app_for_hide.get_webview_window("recording_overlay") {
                    let _ = window.hide();
                }
                native_overlay::finish_pending_switch(&app_for_hide);
            }
            let _ = RECORDING_OVERLAY_PENDING_EXIT_EPOCH.compare_exchange(
                epoch,
                NO_PENDING_RECORDING_OVERLAY_EXIT,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }) {
            log::warn!("Failed to queue delayed recording overlay hide: {error}");
        }
    });
}

/// Immediately hides the recording overlay window (no animation delay).
///
/// Useful when the next operation is a screen capture, so we don't accidentally capture the overlay.
pub fn hide_recording_overlay_immediately(app_handle: &AppHandle) {
    if native_overlay::active() {
        native_overlay::hide(app_handle, true);
        return;
    }
    if let Some(overlay_window) = app_handle.get_webview_window("recording_overlay") {
        mark_recording_overlay_window_hidden();
        let _ = overlay_window.hide();
        native_overlay::finish_pending_switch(app_handle);
    }
}

pub fn begin_soniox_live_preview_session() {
    if let Ok(mut runtime_state) = SONIOX_LIVE_PREVIEW_RUNTIME_STATE.lock() {
        runtime_state.mode = SonioxLivePreviewMode::Live;
        runtime_state.live_active = true;
    }
}

pub fn end_soniox_live_preview_session() {
    if let Ok(mut runtime_state) = SONIOX_LIVE_PREVIEW_RUNTIME_STATE.lock() {
        runtime_state.mode = SonioxLivePreviewMode::UiDemo;
        runtime_state.live_active = false;
    }
}

pub(crate) fn is_soniox_live_preview_session_active() -> bool {
    SONIOX_LIVE_PREVIEW_RUNTIME_STATE
        .lock()
        .map(|runtime_state| {
            runtime_state.live_active && runtime_state.mode == SonioxLivePreviewMode::Live
        })
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
pub fn show_soniox_live_preview_window(app_handle: &AppHandle) {
    let app_settings = settings::get_settings(app_handle);
    let preview_output_mode_active = crate::managers::preview_output_mode::is_active();
    if !app_settings.soniox_live_preview_enabled && !preview_output_mode_active {
        return;
    }

    if app_handle
        .get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL)
        .is_none()
    {
        create_soniox_live_preview_window(app_handle);
    }

    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        // When resuming a preview session (e.g., after Flush), the window is already
        // visible and positioned — skip repositioning to prevent jumping.
        let is_resuming = preview_output_mode_active && window.is_visible().unwrap_or(false);
        if !is_resuming {
            if let Some((x, y, width, height)) = resolve_soniox_live_preview_geometry(app_handle) {
                let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize { width, height }));
                let _ =
                    window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
            }
        }
        let _ = window.unminimize();
        let _ = window.show();
        force_overlay_topmost(&window);
        emit_soniox_live_preview_appearance_update(app_handle);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_soniox_live_preview_window(_app_handle: &AppHandle) {}

#[cfg(target_os = "windows")]
pub fn hide_soniox_live_preview_window(app_handle: &AppHandle) {
    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        let _ = window.hide();
    }
}

#[cfg(target_os = "windows")]
fn destroy_soniox_live_preview_window(app_handle: &AppHandle) {
    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        if let Err(error) = window.destroy() {
            log::warn!("Failed to destroy live preview window: {error}");
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn hide_soniox_live_preview_window(_app_handle: &AppHandle) {}

#[cfg(target_os = "windows")]
pub fn reset_soniox_live_preview(app_handle: &AppHandle) {
    if let Ok(mut state) = SONIOX_LIVE_PREVIEW_STATE.lock() {
        state.final_text.clear();
        state.interim_text.clear();
        state.changed_ranges.clear();
    }
    let _ = app_handle.emit("soniox-live-preview-reset", ());
    let _ = app_handle.emit("soniox_live_preview_reset", ());
    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        let _ = window.emit("soniox-live-preview-reset", ());
        let _ = window.emit("soniox_live_preview_reset", ());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn reset_soniox_live_preview(_app_handle: &AppHandle) {}

#[cfg(target_os = "windows")]
fn emit_soniox_live_preview_update_internal(
    app_handle: &AppHandle,
    final_text: &str,
    interim_text: &str,
) {
    let changed_ranges = if let Ok(mut state) = SONIOX_LIVE_PREVIEW_STATE.lock() {
        let preserve_highlights =
            final_text == state.final_text || final_text.starts_with(&state.final_text);
        if !preserve_highlights {
            state.changed_ranges.clear();
        }
        state.final_text.clear();
        state.final_text.push_str(final_text);
        state.interim_text.clear();
        state.interim_text.push_str(interim_text);
        state.changed_ranges.clone()
    } else {
        Vec::new()
    };

    let payload = SonioxLivePreviewPayload {
        final_text: final_text.to_string(),
        interim_text: interim_text.to_string(),
        changed_ranges,
    };

    let _ = app_handle.emit("soniox-live-preview-update", payload.clone());
    let _ = app_handle.emit("soniox_live_preview_update", payload.clone());

    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        let _ = window.emit("soniox-live-preview-update", payload.clone());
        let _ = window.emit("soniox_live_preview_update", payload.clone());
    }
}

#[cfg(target_os = "windows")]
pub fn emit_soniox_live_preview_update(
    app_handle: &AppHandle,
    final_text: &str,
    interim_text: &str,
) {
    if !is_soniox_live_preview_session_active() {
        return;
    }
    emit_soniox_live_preview_update_internal(app_handle, final_text, interim_text);
}

#[cfg(target_os = "windows")]
pub fn emit_soniox_live_preview_update_with_changed_ranges(
    app_handle: &AppHandle,
    final_text: &str,
    interim_text: &str,
    preserve_before_char: usize,
    mut new_ranges: Vec<SonioxLivePreviewChangedRange>,
) {
    if !is_soniox_live_preview_session_active() {
        return;
    }

    let final_char_len = final_text.chars().count();
    new_ranges.retain(|range| {
        range.end <= final_char_len
            && if range.deleted {
                range.start <= final_char_len
            } else {
                range.start < range.end
            }
    });

    let changed_ranges = if let Ok(mut state) = SONIOX_LIVE_PREVIEW_STATE.lock() {
        state.final_text.clear();
        state.final_text.push_str(final_text);
        state.interim_text.clear();
        state.interim_text.push_str(interim_text);
        state
            .changed_ranges
            .retain(|range| range.end <= preserve_before_char && range.end <= final_char_len);
        state.changed_ranges.extend(new_ranges);
        state
            .changed_ranges
            .sort_by_key(|range| (range.start, range.end));

        let mut merged: Vec<SonioxLivePreviewChangedRange> = Vec::new();
        for range in state.changed_ranges.drain(..) {
            if range.deleted {
                if !merged
                    .iter()
                    .any(|existing| existing.deleted && existing.start == range.start)
                {
                    merged.push(range);
                }
                continue;
            }

            if let Some(last) = merged.last_mut() {
                if !last.deleted && range.start <= last.end {
                    last.end = last.end.max(range.end);
                    continue;
                }
            }
            merged.push(range);
        }
        state.changed_ranges = merged;
        state.changed_ranges.clone()
    } else {
        Vec::new()
    };

    let payload = SonioxLivePreviewPayload {
        final_text: final_text.to_string(),
        interim_text: interim_text.to_string(),
        changed_ranges,
    };

    let _ = app_handle.emit("soniox-live-preview-update", payload.clone());
    let _ = app_handle.emit("soniox_live_preview_update", payload.clone());

    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        let _ = window.emit("soniox-live-preview-update", payload.clone());
        let _ = window.emit("soniox_live_preview_update", payload.clone());
    }
}

#[cfg(target_os = "windows")]
fn emit_soniox_live_preview_demo_update(
    app_handle: &AppHandle,
    final_text: &str,
    interim_text: &str,
) {
    if is_soniox_live_preview_session_active() {
        return;
    }
    emit_soniox_live_preview_update_internal(app_handle, final_text, interim_text);
}

#[cfg(target_os = "windows")]
pub fn emit_soniox_live_preview_appearance_update(app_handle: &AppHandle) {
    let payload = build_soniox_live_preview_appearance_payload(app_handle);

    let _ = app_handle.emit("soniox-live-preview-appearance-update", payload.clone());
    let _ = app_handle.emit("soniox_live_preview_appearance_update", payload.clone());

    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        let _ = window.emit("soniox-live-preview-appearance-update", payload.clone());
        let _ = window.emit("soniox_live_preview_appearance_update", payload.clone());
    }
}

#[cfg(not(target_os = "windows"))]
pub fn emit_soniox_live_preview_appearance_update(_app_handle: &AppHandle) {}

#[cfg(target_os = "windows")]
pub fn update_soniox_live_preview_window(app_handle: &AppHandle) {
    let app_settings = settings::get_settings(app_handle);
    let should_show = app_settings.soniox_live_preview_enabled
        || crate::managers::preview_output_mode::is_active();
    if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
        if !should_show {
            let _ = window.hide();
        } else if let Some((x, y, width, height)) = resolve_soniox_live_preview_geometry(app_handle)
        {
            let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize { width, height }));
            let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
        }
    }

    emit_soniox_live_preview_appearance_update(app_handle);
}

#[cfg(not(target_os = "windows"))]
pub fn update_soniox_live_preview_window(_app_handle: &AppHandle) {}

#[tauri::command]
#[specta::specta]
pub fn get_soniox_live_preview_state() -> SonioxLivePreviewPayload {
    SONIOX_LIVE_PREVIEW_STATE
        .lock()
        .map(|state| state.clone())
        .unwrap_or_default()
}

#[tauri::command]
#[specta::specta]
pub fn get_soniox_live_preview_appearance(
    app_handle: AppHandle,
) -> SonioxLivePreviewAppearancePayload {
    build_soniox_live_preview_appearance_payload(&app_handle)
}

#[tauri::command]
#[specta::specta]
pub fn get_preview_output_mode_state() -> PreviewOutputModeStatePayload {
    crate::managers::preview_output_mode::get_state_payload()
}

#[tauri::command]
#[specta::specta]
pub fn preview_soniox_live_preview_window(app_handle: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if is_soniox_live_preview_session_active() {
            // Live capture preview has strict priority over UI demo preview.
            return Ok(());
        }

        let app_settings = settings::get_settings(&app_handle);
        if !app_settings.soniox_live_preview_enabled {
            return Err(
                "Live Preview Window is disabled. Enable it in settings before opening demo preview."
                    .to_string(),
            );
        }

        if let Ok(mut runtime_state) = SONIOX_LIVE_PREVIEW_RUNTIME_STATE.lock() {
            runtime_state.mode = SonioxLivePreviewMode::UiDemo;
        }

        if app_handle
            .get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL)
            .is_none()
        {
            create_soniox_live_preview_window(&app_handle);
        }

        if let Some(window) = app_handle.get_webview_window(SONIOX_LIVE_PREVIEW_WINDOW_LABEL) {
            if let Some((x, y, width, height)) = resolve_soniox_live_preview_geometry(&app_handle) {
                let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize { width, height }));
                let _ =
                    window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
            }
            emit_soniox_live_preview_appearance_update(&app_handle);
            let _ = window.unminimize();
            let _ = window.show();
            force_overlay_topmost(&window);
            emit_soniox_live_preview_demo_update(
                &app_handle,
                "Confirmed Text: The quick brown fox jumps over the lazy dog. ",
                "Live Draft: this part may still change before confirmation...",
            );
            let _ = window.set_focus();

            return Ok(());
        }

        return Err("Failed to open live preview window.".to_string());
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Live preview is available on Windows only.".to_string())
    }
}

#[tauri::command]
#[specta::specta]
pub fn close_soniox_live_preview_demo_window(app_handle: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if is_soniox_live_preview_session_active() {
            // The settings demo must never close an active dictation preview.
            return Ok(());
        }

        reset_soniox_live_preview(&app_handle);
        destroy_soniox_live_preview_window(&app_handle);
        return Ok(());
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Live preview is available on Windows only.".to_string())
    }
}

#[cfg(not(target_os = "windows"))]
pub fn emit_soniox_live_preview_update(
    _app_handle: &AppHandle,
    _final_text: &str,
    _interim_text: &str,
) {
}

#[cfg(not(target_os = "windows"))]
pub fn emit_soniox_live_preview_update_with_changed_ranges(
    _app_handle: &AppHandle,
    _final_text: &str,
    _interim_text: &str,
    _preserve_before_char: usize,
    _new_ranges: Vec<SonioxLivePreviewChangedRange>,
) {
}

pub fn begin_live_preview_session() {
    begin_soniox_live_preview_session();
}

pub fn end_live_preview_session() {
    end_soniox_live_preview_session();
}

pub fn show_live_preview_window(app_handle: &AppHandle) {
    show_soniox_live_preview_window(app_handle);
}

pub fn hide_live_preview_window(app_handle: &AppHandle) {
    hide_soniox_live_preview_window(app_handle);
}

pub fn reset_live_preview(app_handle: &AppHandle) {
    reset_soniox_live_preview(app_handle);
}

pub fn get_live_preview_state() -> SonioxLivePreviewPayload {
    get_soniox_live_preview_state()
}

pub fn emit_live_preview_update(app_handle: &AppHandle, final_text: &str, interim_text: &str) {
    emit_soniox_live_preview_update(app_handle, final_text, interim_text);
}

pub fn emit_live_preview_update_with_changed_ranges(
    app_handle: &AppHandle,
    final_text: &str,
    interim_text: &str,
    preserve_before_char: usize,
    new_ranges: Vec<SonioxLivePreviewChangedRange>,
) {
    emit_soniox_live_preview_update_with_changed_ranges(
        app_handle,
        final_text,
        interim_text,
        preserve_before_char,
        new_ranges,
    );
}

/// Notify the recording overlay after the first real audio chunk has entered
/// the capture path. This is separate from Stream::play(), which can return
/// well before slow USB or Bluetooth hardware starts delivering callbacks.
pub fn emit_recording_ready(
    app_handle: &AppHandle,
    capture_generation: u64,
    recording_session_id: u64,
) {
    if !native_overlay::active() && !RECORDING_OVERLAY_ENABLED.load(Ordering::Relaxed) {
        return;
    }

    let handle = app_handle.clone();
    let _ = app_handle.run_on_main_thread(move || {
        let audio_manager = handle.state::<Arc<crate::managers::audio::AudioRecordingManager>>();
        if !audio_manager.is_recording_readiness_current(capture_generation) {
            return;
        }

        if native_overlay::active() {
            native_overlay::ready(recording_session_id);
            return;
        }
        if let Some(current) = WEBVIEW_PRESENTATION.lock().unwrap().as_mut() {
            current.mark_ready(recording_session_id);
        }
        let _ = handle.emit_to("recording_overlay", "recording-ready", recording_session_id);
    });
}

pub fn emit_levels(app_handle: &AppHandle, levels: &[f32]) {
    if native_overlay::active() {
        native_overlay::levels(levels);
        return;
    }
    // The overlay window exists while hidden, so disabled means no IPC at all.
    if !RECORDING_OVERLAY_ENABLED.load(Ordering::Relaxed) {
        return;
    }

    // The audio callback runs much faster than the UI can render. Limit this
    // IPC path to roughly 30 FPS to avoid unbounded WebKit event allocations.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let last = LAST_MIC_LEVEL_EMIT.load(Ordering::Relaxed);
    if now.saturating_sub(last) < MIC_LEVEL_EMIT_THROTTLE_MS {
        return;
    }
    LAST_MIC_LEVEL_EMIT.store(now, Ordering::Relaxed);

    // Only the recording overlay consumes these levels.
    let _ = app_handle.emit_to("recording_overlay", "mic-level", levels);
}

// ============================================================================
// Command Confirmation Overlay (Voice Command Center)
// ============================================================================

/// Calculates centered position for command confirmation overlay
fn calculate_command_confirm_position(app_handle: &AppHandle) -> Option<(f64, f64)> {
    let monitor = get_monitor_with_cursor(app_handle)?;
    let bounds = get_monitor_logical_auto_position_bounds(
        &monitor,
        settings::get_settings(app_handle).auto_position_allow_reserved_areas,
    );

    let x = bounds.x + (bounds.width - COMMAND_CONFIRM_WIDTH) / 2.0;
    let y = bounds.y + (bounds.height - COMMAND_CONFIRM_HEIGHT) / 2.0 - 50.0;

    Some((x, y))
}

/// Calculates bottom-center position for the floating voice activation button window.
fn calculate_voice_button_position(app_handle: &AppHandle) -> Option<(f64, f64)> {
    let monitor = get_monitor_with_cursor(app_handle)?;
    let bounds = get_monitor_logical_auto_position_bounds(
        &monitor,
        settings::get_settings(app_handle).auto_position_allow_reserved_areas,
    );

    let x = bounds.x + (bounds.width - VOICE_BUTTON_WIDTH) / 2.0;
    let y = bounds.y + bounds.height - VOICE_BUTTON_HEIGHT - 40.0;
    Some((x, y))
}

pub fn update_command_confirm_position(app_handle: &AppHandle) {
    if let Some(window) = app_handle.get_webview_window("command_confirm") {
        if let Some((x, y)) = calculate_command_confirm_position(app_handle) {
            let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
        }
    }
}

#[cfg(target_os = "windows")]
pub fn update_voice_activation_button_position(app_handle: &AppHandle) {
    if let Some(window) = app_handle.get_webview_window("voice_activation_button") {
        if let Some((x, y)) = calculate_voice_button_position(app_handle) {
            let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn update_voice_activation_button_position(_app_handle: &AppHandle) {}

/// Shows the floating voice activation button window.
/// Creates the window if it doesn't exist yet.
#[cfg(target_os = "windows")]
pub fn show_voice_activation_button_window(app_handle: &AppHandle) -> Result<(), String> {
    crate::webview_mode::ensure_webviews_enabled("Voice Activation Button")?;

    let window_label = "voice_activation_button";
    info!("show_voice_activation_button_window called");
    let initial_position = calculate_voice_button_position(app_handle);

    // Track whether this is a new window (need to set initial position)
    let is_new_window;

    let window = if let Some(existing) = app_handle.get_webview_window(window_label) {
        info!("Reusing existing voice activation button window");
        is_new_window = false;
        existing
    } else if let Some((x, y)) = initial_position {
        is_new_window = true;
        info!(
            "Creating new voice activation button window at ({}, {})",
            x, y
        );
        let mut builder = WebviewWindowBuilder::new(
            app_handle,
            window_label,
            tauri::WebviewUrl::App("src/voice-activation-button/index.html".into()),
        )
        .title("Voice Activation Button")
        .position(x, y)
        .inner_size(VOICE_BUTTON_WIDTH, VOICE_BUTTON_HEIGHT)
        .resizable(true)
        .maximizable(false)
        .minimizable(false)
        .closable(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(false)
        .focused(false)
        .visible(false);

        match crate::webview_runtime::config(app_handle) {
            Ok(runtime) => {
                builder = builder.data_directory(runtime.data_directory);
                if let Some(browser_args) = runtime.additional_browser_args {
                    builder = builder.additional_browser_args(&browser_args);
                }
            }
            Err(error) => log::error!("Failed to configure the shared WebView runtime: {error}"),
        }

        match builder.build() {
            Ok(window) => {
                crate::webview_hardening::disable_browser_accelerator_keys(&window);
                crate::webview_recovery::watch(&window);
                window
            }
            Err(e) => {
                let msg = format!("Failed to create voice activation button window: {}", e);
                log::error!("{}", msg);
                return Err(msg);
            }
        }
    } else {
        is_new_window = true;
        info!("Primary position unavailable; using fallback position (100, 100)");
        // Fallback if monitor detection fails.
        let mut builder = WebviewWindowBuilder::new(
            app_handle,
            window_label,
            tauri::WebviewUrl::App("src/voice-activation-button/index.html".into()),
        )
        .title("Voice Activation Button")
        .position(100.0, 100.0)
        .inner_size(VOICE_BUTTON_WIDTH, VOICE_BUTTON_HEIGHT)
        .resizable(true)
        .maximizable(false)
        .minimizable(false)
        .closable(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(false)
        .focused(false)
        .visible(false);

        match crate::webview_runtime::config(app_handle) {
            Ok(runtime) => {
                builder = builder.data_directory(runtime.data_directory);
                if let Some(browser_args) = runtime.additional_browser_args {
                    builder = builder.additional_browser_args(&browser_args);
                }
            }
            Err(error) => log::error!("Failed to configure the shared WebView runtime: {error}"),
        }

        match builder.build() {
            Ok(window) => {
                crate::webview_hardening::disable_browser_accelerator_keys(&window);
                crate::webview_recovery::watch(&window);
                window
            }
            Err(e) => {
                let msg = format!(
                    "Could not calculate position and fallback window creation failed: {}",
                    e
                );
                log::error!("{}", msg);
                return Err(msg);
            }
        }
    };

    // Only set position for new windows - preserve user's drag position for existing ones
    if is_new_window {
        let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize {
            width: VOICE_BUTTON_WIDTH,
            height: VOICE_BUTTON_HEIGHT,
        }));
    }

    if let Err(e) = window.show() {
        let msg = format!("Failed to show voice activation button window: {}", e);
        log::error!("{}", msg);
        return Err(msg);
    }
    info!("Voice activation button window shown");
    force_overlay_topmost(&window);
    let _ = window.set_focus();
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn show_voice_activation_button_window(_app_handle: &AppHandle) -> Result<(), String> {
    Err("Voice activation button window is currently Windows-only.".to_string())
}
/// Shows the command confirmation overlay with the given payload.
/// Creates the window if it doesn't exist yet.
#[cfg(target_os = "windows")]
#[derive(Clone, Serialize)]
struct PendingCommandConfirmation {
    request_id: u64,
    payload: crate::actions::CommandConfirmPayload,
}

#[cfg(target_os = "windows")]
static PENDING_COMMAND_CONFIRMATION: Mutex<Option<PendingCommandConfirmation>> = Mutex::new(None);
#[cfg(target_os = "windows")]
static COMMAND_CONFIRM_REQUEST_ID: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static COMMAND_CONFIRM_READY_LISTENER: std::sync::Once = std::sync::Once::new();

#[cfg(target_os = "windows")]
pub fn show_command_confirm_overlay(
    app_handle: &AppHandle,
    payload: crate::actions::CommandConfirmPayload,
) {
    use log::debug;

    if let Err(error) = crate::webview_mode::ensure_webviews_enabled("Command Confirmation") {
        log::warn!("{error}");
        return;
    }

    let window_label = "command_confirm";
    let pending = PendingCommandConfirmation {
        request_id: COMMAND_CONFIRM_REQUEST_ID.fetch_add(1, Ordering::SeqCst) + 1,
        payload,
    };
    *PENDING_COMMAND_CONFIRMATION.lock().unwrap() = Some(pending.clone());
    COMMAND_CONFIRM_READY_LISTENER.call_once(|| {
        use tauri::Listener;
        let app = app_handle.clone();
        app_handle.listen("command-confirm-ready", move |_| {
            let pending = PENDING_COMMAND_CONFIRMATION.lock().unwrap().clone();
            if let (Some(pending), Some(window)) =
                (pending, app.get_webview_window("command_confirm"))
            {
                let _ = window.emit("show-command-confirm", pending);
                let _ = window.show();
                force_overlay_topmost(&window);
                let _ = window.set_focus();
            }
        });
    });

    debug!("show_command_confirm_overlay called");

    // Get or create the window
    let window = if let Some(existing) = app_handle.get_webview_window(window_label) {
        debug!("Reusing existing command_confirm window");
        existing
    } else {
        debug!("Creating new command_confirm window");
        // Create the window
        if let Some((x, y)) = calculate_command_confirm_position(app_handle) {
            debug!("Window position calculated: ({}, {})", x, y);
            let mut builder = WebviewWindowBuilder::new(
                app_handle,
                window_label,
                tauri::WebviewUrl::App("src/command-confirm/index.html".into()),
            )
            .title("Voice Command")
            .position(x, y)
            .inner_size(COMMAND_CONFIRM_WIDTH, COMMAND_CONFIRM_HEIGHT)
            .resizable(true) // Allow programmatic resizing for error display
            .maximizable(false)
            .minimizable(false)
            .closable(true)
            .decorations(false)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .transparent(true)
            .focused(true)
            .visible(false);

            match crate::webview_runtime::config(app_handle) {
                Ok(runtime) => {
                    builder = builder.data_directory(runtime.data_directory);
                    if let Some(browser_args) = runtime.additional_browser_args {
                        builder = builder.additional_browser_args(&browser_args);
                    }
                }
                Err(error) => {
                    log::error!("Failed to configure the shared WebView runtime: {error}")
                }
            }

            match builder.build() {
                Ok(window) => {
                    crate::webview_hardening::disable_browser_accelerator_keys(&window);
                    crate::webview_recovery::watch(&window);
                    debug!("Command confirm overlay window created successfully");
                    window
                }
                Err(e) => {
                    log::error!("Failed to create command confirm window: {}", e);
                    return;
                }
            }
        } else {
            log::error!("Could not calculate position for command confirm overlay");
            return;
        }
    };

    // Update position
    if let Some((x, y)) = calculate_command_confirm_position(app_handle) {
        let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
    }

    // Existing renderers receive this immediately. A renderer still loading
    // requests the retained latest payload after registering its listener.
    if let Err(error) = window.emit("show-command-confirm", pending) {
        log::error!("Failed to emit command confirmation: {error}");
    }
    let _ = window.show();
    force_overlay_topmost(&window);
    let _ = window.set_focus();
}

fn show_transient_message_overlay(
    app_handle: &AppHandle,
    overlay_state: &str,
    message: &str,
    auto_hide_ms: u64,
) {
    show_transient_overlay(
        app_handle,
        TransientMessageOverlayPayload {
            state: overlay_state.to_string(),
            message: message.to_string(),
        },
        auto_hide_ms,
        |payload, language| {
            if payload.state == "microphone_switch" {
                native_overlay::text(language, "microphoneChanged").replace("{{name}}", &payload.message)
            } else {
                payload.message.clone()
            }
        },
    );
}

fn show_transient_overlay<P: Serialize + Clone + Send + 'static>(
    app_handle: &AppHandle,
    payload: P,
    auto_hide_ms: u64,
    native_message: impl FnOnce(&P, &str) -> String + Send + 'static,
) {
    // A skipped microphone/profile notice must not cancel a queued recording
    // update or the current error's auto-hide.
    let previous = plus_overlay_state::current_recording_overlay_generation();
    let settings = settings::get_settings(app_handle);
    if !recording_overlay_enabled(&settings) {
        return;
    }

    let show_overlay = {
        let session_state = app_handle.state::<crate::session_manager::ManagedSessionState>();
        let state_guard = session_state.lock().expect("Failed to lock session state");
        matches!(*state_guard, crate::session_manager::SessionState::Idle)
    };

    if !show_overlay {
        return;
    }
    let Some(overlay_generation) = plus_overlay_state::advance_overlay_generation_if_matches(previous) else {
        return;
    };

    plus_overlay_state::run_recording_overlay_update(
        app_handle,
        overlay_generation,
        move |app_handle| {
            if native_overlay::active() {
                let message = native_message(&payload, &settings.app_language);
                native_overlay::present(app_handle, "message", None, message);
            } else if let Some(window) = app_handle.get_webview_window("recording_overlay") {
                set_recording_overlay_default_layout(app_handle);
                emit_webview_presentation(&window, "show-message-overlay", payload);
                show_positioned_recording_overlay_window(app_handle);
            } else {
                return;
            }
            plus_overlay_state::schedule_recording_overlay_auto_hide(
                app_handle,
                overlay_generation,
                auto_hide_ms,
                |_| {},
            );
        },
    );
}

// ============================================================================
// Profile Switch Overlay (Transcription Profiles)
// ============================================================================

/// Shows a brief overlay notification when switching transcription profiles.
/// Uses the existing recording overlay to display the profile name, then auto-hides.
pub fn show_profile_switch_overlay(app_handle: &AppHandle, profile_name: &str) {
    show_transient_message_overlay(app_handle, "profile_switch", profile_name, 1500);
}

/// Shows a brief overlay notification when the selected microphone changes.
/// Uses the existing recording overlay to display the new microphone name.
pub fn show_microphone_switch_overlay(app_handle: &AppHandle, microphone_name: &str) {
    show_transient_message_overlay(app_handle, "microphone_switch", microphone_name, 1500);
}

// ============================================================================
// Gemini Live Time-Limit Completion Overlay
// ============================================================================

/// Shows the normal, non-error completion notice after a Gemini Live time-limit stop.
pub fn show_gemini_live_completion_overlay(app_handle: &AppHandle, partial: bool) {
    let completion_variant = if partial {
        "partial"
    } else {
        "complete"
    };
    show_transient_overlay(
        app_handle,
        GeminiLiveCompletionOverlayPayload {
            state: "gemini_live_completion",
            completion_variant,
        },
        8_000,
        |payload, language| native_overlay::text(language, payload.completion_variant).to_string(),
    );
}

// ============================================================================
// Native Notice Overlay (no-WebView / unloaded main window fallback)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingNativeNotice {
    operation_id: u64,
    phase: crate::notices::NativeNoticePhase,
    source: String,
    level: String,
    title: String,
    title_key: Option<String>,
}

static PENDING_NATIVE_NOTICE: Mutex<Option<PendingNativeNotice>> = Mutex::new(None);
/// Incremented whenever a new recording or explicit error overlay supersedes
/// any pending notice from an earlier session step.
static PENDING_NOTICE_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn clear_pending_native_notice() {
    PENDING_NOTICE_EPOCH.fetch_add(1, Ordering::SeqCst);
    *PENDING_NATIVE_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn merge_pending_native_notice(
    existing: Option<PendingNativeNotice>,
    incoming: PendingNativeNotice,
) -> PendingNativeNotice {
    match existing {
        // Keep an error over a later warning from the same dictation operation.
        Some(prev)
            if prev.operation_id == incoming.operation_id
                && prev.phase == crate::notices::NativeNoticePhase::Error
                && incoming.phase == crate::notices::NativeNoticePhase::Message =>
        {
            prev
        }
        _ => incoming,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HideSessionKind {
    Idle,
    Processing(u64),
    Recording,
}

fn pending_notice_allowed_on_hide(pending_operation_id: u64, session: HideSessionKind) -> bool {
    match session {
        HideSessionKind::Idle => true,
        HideSessionKind::Processing(operation_id) => operation_id == pending_operation_id,
        HideSessionKind::Recording => false,
    }
}

/// Present a one-shot native pill for plain events that do not raise a row in
/// `notices` (such as `repaste-error`, or `paste-error` in dictation-only mode).
/// Safe to call from any thread; never locks session state inline.
pub(crate) fn show_native_notice_if_no_webview(
    app: &AppHandle,
    level: &str,
    title: &str,
    title_key: Option<&str>,
) {
    if crate::notices::native_notice_phase(
        native_overlay::active(),
        crate::webview_mode::webviews_disabled(),
        crate::webview_mode::on_demand(),
        false,
        "event",
        level,
        true,
    )
    .is_some()
    {
        schedule_native_notice_overlay(app, "event", level, title, title_key);
    }
}

/// Present a notice through the native pill when no WebView can display it.
/// Never locks session state inline; checks session state on a worker thread,
/// then presents on the UI thread with generation guard and auto-hide. Notices
/// raised during an active dictation operation are deferred until the overlay
/// hides at the end of that operation.
pub(crate) fn schedule_native_notice_overlay(
    app: &AppHandle,
    source: &str,
    level: &str,
    title: &str,
    title_key: Option<&str>,
) {
    let expected_generation = plus_overlay_state::current_recording_overlay_generation();
    let expected_epoch = PENDING_NOTICE_EPOCH.load(Ordering::SeqCst);
    let app = app.clone();
    let source = source.to_string();
    let level = level.to_string();
    let title = title.to_string();
    let title_key = title_key.map(str::to_string);

    tauri::async_runtime::spawn_blocking(move || {
        let active_operation = app
            .try_state::<crate::session_manager::ManagedSessionState>()
            .and_then(|session_state| {
                let guard = crate::session_manager::lock_session_state(
                    &session_state,
                    "schedule_native_notice_overlay",
                );
                match *guard {
                    crate::session_manager::SessionState::Idle => None,
                    crate::session_manager::SessionState::Recording { operation_id, .. }
                    | crate::session_manager::SessionState::Processing { operation_id, .. } => {
                        Some(operation_id)
                    }
                }
            });

        // A new recording or explicit error overlay superseded this notice.
        if PENDING_NOTICE_EPOCH.load(Ordering::SeqCst) != expected_epoch {
            return;
        }

        if let Some(operation_id) = active_operation {
            let Some(phase) = crate::notices::native_notice_phase(
                native_overlay::active(),
                crate::webview_mode::webviews_disabled(),
                crate::webview_mode::on_demand(),
                false,
                &source,
                &level,
                true,
            ) else {
                return;
            };
            let incoming = PendingNativeNotice {
                operation_id,
                phase,
                source,
                level,
                title,
                title_key,
            };
            let mut slot = PENDING_NATIVE_NOTICE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if PENDING_NOTICE_EPOCH.load(Ordering::SeqCst) != expected_epoch {
                return;
            }
            *slot = Some(merge_pending_native_notice(slot.take(), incoming));
            return;
        }

        if plus_overlay_state::current_recording_overlay_generation() != expected_generation {
            return;
        }

        present_native_notice_on_main_thread(
            &app,
            Some(expected_generation),
            source,
            level,
            title,
            title_key,
            false,
        );
    });
}

fn maybe_present_pending_native_notice(app: &AppHandle) -> bool {
    let pending = PENDING_NATIVE_NOTICE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let Some(pending) = pending else {
        return false;
    };

    let session_kind = app
        .try_state::<crate::session_manager::ManagedSessionState>()
        .and_then(|state| {
            state.try_lock().ok().map(|guard| match *guard {
                crate::session_manager::SessionState::Idle => HideSessionKind::Idle,
                crate::session_manager::SessionState::Processing { operation_id, .. } => {
                    HideSessionKind::Processing(operation_id)
                }
                crate::session_manager::SessionState::Recording { .. } => {
                    HideSessionKind::Recording
                }
            })
        })
        .unwrap_or(HideSessionKind::Recording);

    if !pending_notice_allowed_on_hide(pending.operation_id, session_kind) {
        return false;
    }

    present_native_notice_on_main_thread(
        app,
        None,
        pending.source,
        pending.level,
        pending.title,
        pending.title_key,
        true,
    );
    true
}

fn present_native_notice_on_main_thread(
    app: &AppHandle,
    expected_generation: Option<u64>,
    source: String,
    level: String,
    title: String,
    title_key: Option<String>,
    hide_if_skipped: bool,
) {
    let app_clone = app.clone();
    let _ = app.run_on_main_thread(move || {
        let main_window_visible = app_clone
            .get_webview_window("main")
            .is_some_and(|w| w.is_visible().unwrap_or(false));
        let Some(phase) = crate::notices::native_notice_phase(
            native_overlay::active(),
            crate::webview_mode::webviews_disabled(),
            crate::webview_mode::on_demand(),
            main_window_visible,
            &source,
            &level,
            true,
        ) else {
            if hide_if_skipped {
                native_overlay::hide(&app_clone, false);
            }
            return;
        };

        let settings = settings::get_settings(&app_clone);
        if !recording_overlay_enabled(&settings) || !settings.error_feedback_enabled {
            if hide_if_skipped {
                native_overlay::hide(&app_clone, false);
            }
            return;
        }

        // Recheck session state on the UI thread so a newly started recording
        // is never covered by a late notice.
        let blocked_by_session = app_clone
            .try_state::<crate::session_manager::ManagedSessionState>()
            .is_some_and(|state| {
                state.try_lock().is_ok_and(|guard| {
                    if expected_generation.is_some() {
                        !matches!(*guard, crate::session_manager::SessionState::Idle)
                    } else {
                        matches!(*guard, crate::session_manager::SessionState::Recording { .. })
                    }
                })
            });
        if blocked_by_session {
            if hide_if_skipped {
                native_overlay::hide(&app_clone, false);
            }
            return;
        }

        let overlay_generation = match expected_generation {
            Some(expected) => {
                let Some(next) = plus_overlay_state::advance_overlay_generation_for_notice_if_matches(expected) else {
                    return;
                };
                next
            }
            None => plus_overlay_state::advance_overlay_generation_for_notice(),
        };

        let message = crate::notices::resolve_native_notice_text(
            &settings.app_language,
            &title,
            title_key.as_deref(),
        );
        let auto_hide_ms = plus_overlay_state::get_error_overlay_auto_hide_ms().max(1_500);

        plus_overlay_state::run_recording_overlay_update(
            &app_clone,
            overlay_generation,
            move |app_handle| {
                native_overlay::present(app_handle, phase.state_name(), None, message);
                plus_overlay_state::schedule_recording_overlay_auto_hide(
                    app_handle,
                    overlay_generation,
                    auto_hide_ms,
                    |_| {},
                );
            },
        );
    });
}

pub fn emit_recording_overlay_position_settings_changed(app_handle: &AppHandle) {
    let _ = app_handle.emit("recording-overlay-position-settings-changed", ());
}

fn persist_recording_overlay_custom_position(app_handle: &AppHandle, x_px: i32, y_px: i32) {
    let mut settings = settings::get_settings(app_handle);
    settings.recording_overlay_use_manual_position = true;
    settings.recording_overlay_has_saved_custom_position = true;
    settings.recording_overlay_manual_position_uses_physical_px = true;
    settings.recording_overlay_custom_x_px = x_px.clamp(-100000, 100000);
    settings.recording_overlay_custom_y_px = y_px.clamp(-100000, 100000);
    settings::write_settings(app_handle, settings);
    emit_recording_overlay_position_settings_changed(app_handle);
}

fn clamp_custom_position_to_nearest_work_area(
    app_handle: &AppHandle,
    x_px: i32,
    y_px: i32,
) -> Result<RecordingOverlayCustomPositionPayload, String> {
    if !(-100000..=100000).contains(&x_px) || !(-100000..=100000).contains(&y_px) {
        return Err("Custom coordinates must be between -100000 and 100000".to_string());
    }

    let metrics = recording_overlay_geometry_metrics(app_handle, RecordingOverlayLayout::Default);
    let monitor = get_monitor_for_scaled_physical_rect(
        app_handle,
        x_px as f64,
        y_px as f64,
        metrics.frame_width,
        metrics.frame_height,
    )
    .or_else(|| get_monitor_for_physical_point(app_handle, x_px as f64, y_px as f64))
    .or_else(|| get_monitor_with_cursor(app_handle))
    .ok_or_else(|| "No connected monitor is available".to_string())?;
    let bounds = get_monitor_physical_work_area_bounds(&monitor)
        .unwrap_or_else(|| get_monitor_physical_bounds(&monitor));
    let scale = monitor.scale_factor();
    let frame_width = metrics.frame_width * scale;
    let frame_height = metrics.frame_height * scale;
    let final_x =
        clamp_f64(x_px as f64, bounds.x, bounds.x + bounds.width - frame_width).round() as i32;
    let final_y = clamp_f64(
        y_px as f64,
        bounds.y,
        bounds.y + bounds.height - frame_height,
    )
    .round() as i32;

    if !(-100000..=100000).contains(&final_x) || !(-100000..=100000).contains(&final_y) {
        return Err("The nearest monitor is outside the supported coordinate range".to_string());
    }

    Ok(RecordingOverlayCustomPositionPayload {
        x_px: final_x,
        y_px: final_y,
    })
}

#[tauri::command]
#[specta::specta]
pub fn apply_recording_overlay_custom_position(
    app_handle: AppHandle,
    x_px: i32,
    y_px: i32,
) -> Result<RecordingOverlayCustomPositionPayload, String> {
    let position = clamp_custom_position_to_nearest_work_area(&app_handle, x_px, y_px)?;
    persist_recording_overlay_custom_position(&app_handle, position.x_px, position.y_px);
    update_overlay_position(&app_handle);
    Ok(position)
}

#[tauri::command]
#[specta::specta]
pub fn remember_recording_overlay_window_position(
    app_handle: AppHandle,
    x_px: i32,
    y_px: i32,
) -> Result<(), String> {
    if is_self_applied_origin(x_px, y_px) {
        log::debug!(
            "Ignoring recording overlay position ({x_px}, {y_px}) that the app placed itself"
        );
        return Ok(());
    }

    let metrics =
        recording_overlay_geometry_metrics(&app_handle, current_recording_overlay_layout());
    let monitor = get_monitor_for_scaled_physical_rect(
        &app_handle,
        x_px as f64,
        y_px as f64,
        metrics.window_width,
        metrics.window_height,
    )
    .or_else(|| get_monitor_for_physical_point(&app_handle, x_px as f64, y_px as f64))
    .or_else(|| get_monitor_with_cursor(&app_handle));
    let scale = monitor
        .as_ref()
        .map(|monitor| monitor.scale_factor())
        .unwrap_or(1.0);
    let current_frame_x = (x_px as f64 / scale) + metrics.padding;
    let current_frame_y = (y_px as f64 / scale) + metrics.padding;
    let (default_frame_x, default_frame_y) = match metrics.layout {
        RecordingOverlayLayout::Default => (current_frame_x, current_frame_y),
        RecordingOverlayLayout::Error => {
            let default_metrics =
                recording_overlay_geometry_metrics(&app_handle, RecordingOverlayLayout::Default);
            match monitor.as_ref() {
                Some(monitor) => manual_default_frame_origin_for_error_frame(
                    get_monitor_logical_bounds(monitor),
                    get_monitor_logical_work_area_bounds(monitor),
                    current_frame_x,
                    current_frame_y,
                    default_metrics,
                    metrics,
                    saved_manual_default_frame_origin(&app_handle, scale),
                ),
                None => (
                    current_frame_x + ((metrics.frame_width - default_metrics.frame_width) / 2.0),
                    current_frame_y + ((metrics.frame_height - default_metrics.frame_height) / 2.0),
                ),
            }
        }
    };

    let saved_x_px = ((default_frame_x * scale).round() as i32).clamp(-100000, 100000);
    let saved_y_px = ((default_frame_y * scale).round() as i32).clamp(-100000, 100000);
    // A real drag supersedes the earlier app placement, so dragging back to
    // that exact spot later must still be persisted.
    set_last_self_applied_origin(None);
    persist_recording_overlay_custom_position(&app_handle, saved_x_px, saved_y_px);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn reset_recording_overlay_manual_position(app_handle: AppHandle) -> Result<(), String> {
    let mut settings = settings::get_settings(&app_handle);
    settings.recording_overlay_use_manual_position = false;
    settings.recording_overlay_has_saved_custom_position = false;
    settings.recording_overlay_manual_position_uses_physical_px = false;
    settings.recording_overlay_custom_x_px = 0;
    settings.recording_overlay_custom_y_px = 0;
    if settings.overlay_position == OverlayPosition::None {
        settings.overlay_position = settings::default_overlay_position();
    }
    settings::write_settings(&app_handle, settings);
    update_overlay_position(&app_handle);
    emit_recording_overlay_position_settings_changed(&app_handle);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_recording_overlay_appearance(
    app_handle: AppHandle,
) -> RecordingOverlayAppearancePayload {
    build_recording_overlay_appearance_payload(&app_handle)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordingOverlayLayout {
    Default = 0,
    Error = 1,
}

#[cfg(test)]
mod tests {
    use super::{
        manual_default_frame_origin_for_error_frame, manual_error_frame_origin,
        merge_pending_native_notice, pending_notice_allowed_on_hide,
        scale_recording_overlay_metrics, HideSessionKind, LogicalBounds, PendingNativeNotice,
        RecordingOverlayLayout, RecordingOverlayWindowMetrics,
    };

    #[test]
    fn webview_presentation_replays_only_its_own_capture_readiness() {
        let mut current = super::WebviewPresentation {
            event: "show-overlay",
            payload: serde_json::json!({"state": "recording", "recording_session_id": 42}),
            ready_session: None,
        };
        current.mark_ready(41);
        assert_eq!(current.ready_session, None);
        current.mark_ready(42);
        current.mark_ready(41);
        assert_eq!(current.ready_session, Some(42));
    }

    // A 4K monitor at 100% with a bottom taskbar, and this fork's overlay
    // sizes with a 13 px / 19 px window padding.
    const MONITOR: LogicalBounds = LogicalBounds {
        x: 0.0,
        y: 0.0,
        width: 3840.0,
        height: 2160.0,
    };
    const WORK_AREA: LogicalBounds = LogicalBounds {
        x: 0.0,
        y: 0.0,
        width: 3840.0,
        height: 2102.0,
    };
    const DEFAULT_METRICS: RecordingOverlayWindowMetrics = RecordingOverlayWindowMetrics {
        layout: RecordingOverlayLayout::Default,
        frame_width: 207.0,
        frame_height: 36.0,
        padding: 13.0,
        window_width: 233.0,
        window_height: 62.0,
    };
    const ERROR_METRICS: RecordingOverlayWindowMetrics = RecordingOverlayWindowMetrics {
        layout: RecordingOverlayLayout::Error,
        frame_width: 340.0,
        frame_height: 82.0,
        padding: 19.0,
        window_width: 378.0,
        window_height: 120.0,
    };

    fn error_origin(default_x: f64, default_y: f64) -> (f64, f64) {
        manual_error_frame_origin(
            MONITOR,
            Some(WORK_AREA),
            default_x,
            default_y,
            DEFAULT_METRICS,
            ERROR_METRICS,
        )
    }

    fn default_origin(error_x: f64, error_y: f64, previous: Option<(f64, f64)>) -> (f64, f64) {
        manual_default_frame_origin_for_error_frame(
            MONITOR,
            Some(WORK_AREA),
            error_x,
            error_y,
            DEFAULT_METRICS,
            ERROR_METRICS,
            previous,
        )
    }

    #[test]
    fn smaller_native_frame_uses_center_of_saved_web_frame() {
        let native = RecordingOverlayWindowMetrics {
            frame_width: 46.0, frame_height: 46.0, padding: 10.0,
            window_width: 66.0, window_height: 66.0, ..ERROR_METRICS
        };
        assert_eq!(
            manual_error_frame_origin(MONITOR, Some(WORK_AREA), 100.0, 100.0, DEFAULT_METRICS, native),
            (180.5, 95.0),
        );
    }

    #[test]
    fn manual_error_layout_grows_around_a_mid_screen_overlay() {
        assert_eq!(error_origin(1000.0, 1000.0), (933.5, 977.0));
    }

    #[test]
    fn manual_error_layout_keeps_the_bottom_edge_of_an_overlay_over_the_taskbar() {
        // Default frame 2115..2151 sits on the taskbar: the error frame keeps
        // that bottom edge and grows upward, 2069..2151.
        assert_eq!(error_origin(122.0, 2115.0), (55.5, 2069.0));
    }

    #[test]
    fn manual_error_layout_stays_inside_the_work_area_when_the_overlay_does() {
        // Default frame 2066..2102 ends exactly at the work area: the error
        // frame shares that edge instead of overlapping the taskbar.
        assert_eq!(error_origin(122.0, 2066.0), (55.5, 2020.0));
    }

    #[test]
    fn manual_error_layout_keeps_the_top_and_left_edges_near_the_origin() {
        assert_eq!(error_origin(10.0, 10.0), (10.0, 10.0));
    }

    #[test]
    fn manual_error_layout_starts_from_the_clamped_default_frame() {
        // A saved spot past the monitor edge is clamped for the default
        // layout first, so the error layout grows from the visible frame.
        assert_eq!(error_origin(5000.0, 5000.0), (3500.0, 2078.0));
    }

    #[test]
    fn dragging_the_error_overlay_back_in_place_keeps_the_saved_origin() {
        assert_eq!(
            default_origin(55.5, 2069.0, Some((122.0, 2115.0))),
            (122.0, 2115.0)
        );
    }

    #[test]
    fn dragging_the_error_overlay_mid_screen_centers_the_default_frame() {
        assert_eq!(default_origin(933.5, 977.0, None), (1000.0, 1000.0));
        assert_eq!(
            default_origin(933.5, 977.0, Some((122.0, 2115.0))),
            (1000.0, 1000.0)
        );
    }

    #[test]
    fn error_overlay_drops_round_trip_through_the_forward_placement() {
        for (error_x, error_y) in [(933.5, 977.0), (55.5, 2069.0), (55.5, 2020.0), (4.0, 4.0)] {
            let (default_x, default_y) = default_origin(error_x, error_y, None);
            assert_eq!(
                error_origin(default_x, default_y),
                (error_x, error_y),
                "error frame at ({error_x}, {error_y})"
            );
        }
    }

    #[test]
    fn recording_overlay_metrics_grow_with_windows_text_scale() {
        let scaled = scale_recording_overlay_metrics(
            RecordingOverlayWindowMetrics {
                layout: RecordingOverlayLayout::Default,
                frame_width: 200.0,
                frame_height: 40.0,
                padding: 10.0,
                window_width: 220.0,
                window_height: 60.0,
            },
            1.25,
        );

        assert_eq!(scaled.frame_width, 250.0);
        assert_eq!(scaled.frame_height, 50.0);
        assert_eq!(scaled.padding, 12.5);
        assert_eq!(scaled.window_width, 275.0);
        assert_eq!(scaled.window_height, 75.0);
    }

    #[test]
    fn pending_native_notice_keeps_error_over_warning_for_same_operation() {
        let make = |operation_id, phase, title: &str| PendingNativeNotice {
            operation_id,
            phase,
            source: "postprocess".into(),
            level: match phase {
                crate::notices::NativeNoticePhase::Error => "error".into(),
                crate::notices::NativeNoticePhase::Message => "warning".into(),
            },
            title: title.into(),
            title_key: None,
        };
        let err = make(7, crate::notices::NativeNoticePhase::Error, "Model load failed");
        let warn = make(7, crate::notices::NativeNoticePhase::Message, "Text processing failed");
        assert_eq!(merge_pending_native_notice(Some(err.clone()), warn.clone()), err);
        assert_eq!(merge_pending_native_notice(Some(warn.clone()), err.clone()), err);
        // A newer operation always replaces an older operation's pending notice.
        let newer = make(8, crate::notices::NativeNoticePhase::Message, "API fallback used");
        assert_eq!(merge_pending_native_notice(Some(err), newer.clone()), newer);
    }

    #[test]
    fn pending_native_notice_on_hide_only_runs_when_idle_or_same_processing_op() {
        assert!(pending_notice_allowed_on_hide(7, HideSessionKind::Idle));
        assert!(pending_notice_allowed_on_hide(7, HideSessionKind::Processing(7)));
        assert!(!pending_notice_allowed_on_hide(7, HideSessionKind::Processing(8)));
        assert!(!pending_notice_allowed_on_hide(7, HideSessionKind::Recording));
    }
}
