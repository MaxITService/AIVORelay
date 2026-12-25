//! Native region capture for Windows.
//!
//! Captures all monitors into a single canvas, opens a full-screen overlay window,
//! allows user to select a region with resize handles, and returns the cropped image.

use log::{debug, error};
use specta::Type;
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

#[cfg(target_os = "windows")]
use crate::settings::NativeRegionCaptureMode;

#[cfg(target_os = "windows")]
use tauri::WebviewWindowBuilder;

/// Overlay interaction mode for the native region capture window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RegionCaptureOverlayMode {
    /// Existing plain region selection (used by Send Screenshot to Extension).
    #[default]
    Select,
    /// Frozen-background freehand/shape annotation + smart crop.
    Annotate,
}

/// Physical monitor bounds relative to the virtual screen origin (0, 0).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Type)]
pub struct MonitorBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// Information about the virtual screen (all monitors combined).
#[derive(Debug, Clone, serde::Serialize, Type)]
pub struct VirtualScreenInfo {
    /// Minimum X coordinate (can be negative if monitors are left of primary)
    pub offset_x: i32,
    /// Minimum Y coordinate
    pub offset_y: i32,
    /// Total width spanning all monitors
    pub total_width: u32,
    /// Total height spanning all monitors
    pub total_height: u32,
    /// Scale factor of primary monitor (for coordinate conversion)
    pub scale_factor: f64,
}

/// Region selected by the user (in screen coordinates).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct SelectedRegion {
    /// X coordinate in virtual screen space
    pub x: i32,
    /// Y coordinate in virtual screen space
    pub y: i32,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

/// Result of a region capture operation.
#[derive(Debug)]
pub enum RegionCaptureResult {
    /// User selected a region successfully
    Selected {
        region: SelectedRegion,
        image_data: Vec<u8>, // PNG bytes
    },
    /// User confirmed an annotated screenshot (PNG bytes composited and cropped by overlay)
    Annotated {
        image_data: Vec<u8>, // PNG bytes
    },
    /// User cancelled (pressed Escape)
    Cancelled,
    /// An error occurred
    Error(String),
}

/// State for tracking ongoing region capture operations.
pub struct RegionCaptureState {
    /// Channel to receive the result from the overlay window
    pub result_sender: Option<oneshot::Sender<RegionCaptureResult>>,
    /// Optional screenshot data for legacy picker or annotate background (PNG bytes of entire virtual screen)
    pub screenshot_data: Option<Vec<u8>>,
    /// Virtual screen info for coordinate conversion
    pub virtual_info: Option<VirtualScreenInfo>,
    /// Active overlay mode (defaults to plain region select)
    pub overlay_mode: RegionCaptureOverlayMode,
    /// Per-monitor physical bounds relative to virtual screen origin
    pub monitors: Vec<MonitorBounds>,
    /// Index into `monitors` for the monitor containing the target window / cursor
    pub active_monitor_index: Option<usize>,
    /// Target foreground window captured before opening annotate overlay
    pub target_window: Option<usize>,
    /// Recording that owns the annotate overlay, so that a late cancel of an
    /// earlier one cannot close it.
    pub annotate_operation_id: Option<u64>,
}

impl Default for RegionCaptureState {
    fn default() -> Self {
        Self {
            result_sender: None,
            screenshot_data: None,
            virtual_info: None,
            overlay_mode: RegionCaptureOverlayMode::Select,
            monitors: Vec::new(),
            active_monitor_index: None,
            target_window: None,
            annotate_operation_id: None,
        }
    }
}

pub type ManagedRegionCaptureState = std::sync::Mutex<RegionCaptureState>;

type PendingRegionCapture = (
    Option<oneshot::Sender<RegionCaptureResult>>,
    Option<VirtualScreenInfo>,
    Option<Vec<u8>>,
    Option<usize>,
);

#[cfg(target_os = "windows")]
const ANNOTATE_CANCELLED: &str = "The annotated screenshot was cancelled";
const MAX_ANNOTATED_PNG_BYTES: usize = 64 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Decodes and validates base64-encoded PNG bytes returned from the annotate overlay.
pub(crate) fn decode_and_validate_annotated_png(image_base64: &str) -> Result<Vec<u8>, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    let trimmed = image_base64.trim();
    let payload = trimmed
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(trimmed);
    if payload.is_empty() {
        return Err("Annotated screenshot payload is empty".to_string());
    }

    let bytes = STANDARD
        .decode(payload)
        .map_err(|e| format!("Invalid base64 PNG payload: {}", e))?;
    if bytes.len() > MAX_ANNOTATED_PNG_BYTES {
        return Err(format!(
            "Annotated screenshot exceeds maximum allowed size ({} bytes)",
            MAX_ANNOTATED_PNG_BYTES
        ));
    }
    if bytes.len() < PNG_SIGNATURE.len() || &bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err("Annotated screenshot payload is not a valid PNG image".to_string());
    }

    Ok(bytes)
}

/// Resolves which monitor contains `focus_point_relative` (physical coords relative
/// to virtual screen origin), falling back to the primary monitor or index 0.
pub(crate) fn resolve_active_monitor_index(
    monitors: &[MonitorBounds],
    focus_point_relative: Option<(i32, i32)>,
) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }

    if let Some((px, py)) = focus_point_relative {
        if let Some(index) = monitors.iter().position(|m| {
            let right = m.x.saturating_add(m.width as i32);
            let bottom = m.y.saturating_add(m.height as i32);
            px >= m.x && px < right && py >= m.y && py < bottom
        }) {
            return Some(index);
        }
    }

    monitors
        .iter()
        .position(|m| m.is_primary)
        .or(Some(0))
}

fn validate_region_bounds(
    region: &SelectedRegion,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<(), String> {
    if region.x < 0 || region.y < 0 {
        return Err("Invalid region: negative coordinates".to_string());
    }
    if region.width == 0 || region.height == 0 {
        return Err("Invalid region: width and height must be positive".to_string());
    }

    let right = region.x as u64 + region.width as u64;
    let bottom = region.y as u64 + region.height as u64;
    if right > canvas_width as u64 || bottom > canvas_height as u64 {
        return Err(format!(
            "Region out of bounds: ({}, {}) + {}x{} exceeds {}x{}",
            region.x, region.y, region.width, region.height, canvas_width, canvas_height
        ));
    }

    Ok(())
}

/// Atomically claims and clears the current picker state.
fn take_pending_region_capture(app: &AppHandle) -> PendingRegionCapture {
    let state = app.state::<ManagedRegionCaptureState>();
    let mut guard = state.lock().unwrap();

    guard.overlay_mode = RegionCaptureOverlayMode::Select;
    guard.monitors.clear();
    guard.active_monitor_index = None;

    (
        guard.result_sender.take(),
        guard.virtual_info.take(),
        guard.screenshot_data.take(),
        guard.target_window.take(),
    )
}

/// Completes the current picker as cancelled, if it is still pending.
fn cancel_pending_region_capture(app: &AppHandle) -> Option<usize> {
    let (sender, _, _, target_window) = take_pending_region_capture(app);

    if let Some(sender) = sender {
        let _ = sender.send(RegionCaptureResult::Cancelled);
    }

    target_window
}

/// Gets the virtual screen info (all monitors combined).
#[cfg(target_os = "windows")]
pub fn get_virtual_screen_info() -> Result<VirtualScreenInfo, String> {
    use screenshots::Screen;

    let screens = Screen::all().map_err(|e| format!("Failed to enumerate screens: {}", e))?;

    if screens.is_empty() {
        return Err("No screens found".to_string());
    }

    // Find virtual screen boundaries
    let min_x = screens.iter().map(|s| s.display_info.x).min().unwrap_or(0);
    let min_y = screens.iter().map(|s| s.display_info.y).min().unwrap_or(0);
    let max_x = screens
        .iter()
        .map(|s| s.display_info.x + s.display_info.width as i32)
        .max()
        .unwrap_or(0);
    let max_y = screens
        .iter()
        .map(|s| s.display_info.y + s.display_info.height as i32)
        .max()
        .unwrap_or(0);

    let total_width = (max_x - min_x) as u32;
    let total_height = (max_y - min_y) as u32;

    debug!(
        "Virtual screen: offset=({}, {}), size={}x{}",
        min_x, min_y, total_width, total_height
    );

    // Get scale factor from first screen (primary)
    let scale_factor = screens
        .first()
        .map(|s| s.display_info.scale_factor as f64)
        .unwrap_or(1.0);

    let info = VirtualScreenInfo {
        offset_x: min_x,
        offset_y: min_y,
        total_width,
        total_height,
        scale_factor,
    };

    Ok(info)
}

#[cfg(not(target_os = "windows"))]
pub fn get_virtual_screen_info() -> Result<VirtualScreenInfo, String> {
    Err("Native region capture is only supported on Windows".to_string())
}

#[cfg(target_os = "windows")]
fn capture_virtual_screen_rgba(
    virtual_info: &VirtualScreenInfo,
) -> Result<screenshots::image::RgbaImage, String> {
    use screenshots::image;
    use screenshots::Screen;

    let screens = Screen::all().map_err(|e| format!("Failed to enumerate screens: {}", e))?;
    if screens.is_empty() {
        return Err("No screens found".to_string());
    }

    let mut canvas = image::RgbaImage::new(virtual_info.total_width, virtual_info.total_height);
    let canvas_width = canvas.width() as usize;
    let canvas_height = canvas.height() as usize;
    let canvas_row_bytes = canvas_width * 4;

    let canvas_buf = canvas.as_flat_samples_mut().samples;

    for screen in screens {
        let img = screen
            .capture()
            .map_err(|e| format!("Failed to capture screen: {}", e))?;

        let offset_x = screen.display_info.x - virtual_info.offset_x;
        let offset_y = screen.display_info.y - virtual_info.offset_y;

        if offset_x < 0 || offset_y < 0 {
            continue;
        }

        let offset_x = offset_x as usize;
        let offset_y = offset_y as usize;

        if offset_x >= canvas_width || offset_y >= canvas_height {
            continue;
        }

        let img_width = img.width() as usize;
        let img_height = img.height() as usize;
        let img_row_bytes = img_width * 4;

        let copy_width = img_width.min(canvas_width.saturating_sub(offset_x));
        let copy_height = img_height.min(canvas_height.saturating_sub(offset_y));
        let copy_row_bytes = copy_width * 4;

        let img_buf = img.as_flat_samples().samples;

        for row in 0..copy_height {
            let src_start = row * img_row_bytes;
            let dst_start = (offset_y + row) * canvas_row_bytes + offset_x * 4;
            canvas_buf[dst_start..dst_start + copy_row_bytes]
                .copy_from_slice(&img_buf[src_start..src_start + copy_row_bytes]);
        }
    }

    Ok(canvas)
}

/// Pre-captured frozen virtual screen snapshot for annotate mode.
#[cfg(target_os = "windows")]
pub struct FrozenScreenSnapshot {
    pub virtual_info: VirtualScreenInfo,
    pub monitors: Vec<MonitorBounds>,
    pub active_monitor_index: Option<usize>,
    pub rgba: screenshots::image::RgbaImage,
}

#[cfg(target_os = "windows")]
fn get_focus_point_screen_coords(target_window: Option<usize>) -> Option<(i32, i32)> {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, IsWindow};

    unsafe {
        if let Some(raw_hwnd) = target_window {
            let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
            if !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok()
                    && rect.right > rect.left
                    && rect.bottom > rect.top
                {
                    return Some((
                        rect.left + (rect.right - rect.left) / 2,
                        rect.top + (rect.bottom - rect.top) / 2,
                    ));
                }
            }
        }

        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return Some((pt.x, pt.y));
        }
    }

    None
}

#[cfg(target_os = "windows")]
fn encode_rgba_to_png(canvas: &screenshots::image::RgbaImage) -> Result<Vec<u8>, String> {
    use screenshots::image::{self, ImageEncoder};

    let mut png_bytes: Vec<u8> = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            canvas.as_raw(),
            canvas.width(),
            canvas.height(),
            image::ColorType::Rgba8,
        )
        .map_err(|e| format!("Failed to encode PNG: {}", e))?;

    Ok(png_bytes)
}

#[cfg(target_os = "windows")]
fn capture_virtual_screen_png(virtual_info: &VirtualScreenInfo) -> Result<Vec<u8>, String> {
    let canvas = capture_virtual_screen_rgba(virtual_info)?;
    encode_rgba_to_png(&canvas)
}

/// Captures the frozen virtual screen RGBA and monitor layout in one pass so tooltips,
/// menus, and moving UI are frozen before any overlay window appears.
#[cfg(target_os = "windows")]
pub fn capture_frozen_screen_snapshot(
    target_window: Option<usize>,
) -> Result<FrozenScreenSnapshot, String> {
    use screenshots::image;
    use screenshots::Screen;

    let screens = Screen::all().map_err(|e| format!("Failed to enumerate screens: {}", e))?;
    if screens.is_empty() {
        return Err("No screens found".to_string());
    }

    let min_x = screens.iter().map(|s| s.display_info.x).min().unwrap_or(0);
    let min_y = screens.iter().map(|s| s.display_info.y).min().unwrap_or(0);
    let max_x = screens
        .iter()
        .map(|s| s.display_info.x + s.display_info.width as i32)
        .max()
        .unwrap_or(0);
    let max_y = screens
        .iter()
        .map(|s| s.display_info.y + s.display_info.height as i32)
        .max()
        .unwrap_or(0);

    let total_width = (max_x - min_x) as u32;
    let total_height = (max_y - min_y) as u32;
    let scale_factor = screens
        .iter()
        .find(|s| s.display_info.is_primary)
        .or_else(|| screens.first())
        .map(|s| s.display_info.scale_factor as f64)
        .unwrap_or(1.0);

    let virtual_info = VirtualScreenInfo {
        offset_x: min_x,
        offset_y: min_y,
        total_width,
        total_height,
        scale_factor,
    };

    let mut monitors = Vec::with_capacity(screens.len());
    let mut canvas = image::RgbaImage::new(total_width, total_height);
    let canvas_width = canvas.width() as usize;
    let canvas_height = canvas.height() as usize;
    let canvas_row_bytes = canvas_width * 4;
    let canvas_buf = canvas.as_flat_samples_mut().samples;

    for screen in screens {
        let img = screen
            .capture()
            .map_err(|e| format!("Failed to capture screen: {}", e))?;

        let rel_x = screen.display_info.x - min_x;
        let rel_y = screen.display_info.y - min_y;

        monitors.push(MonitorBounds {
            x: rel_x,
            y: rel_y,
            width: screen.display_info.width,
            height: screen.display_info.height,
            scale_factor: screen.display_info.scale_factor as f64,
            is_primary: screen.display_info.is_primary,
        });

        if rel_x < 0 || rel_y < 0 {
            continue;
        }
        let offset_x = rel_x as usize;
        let offset_y = rel_y as usize;
        if offset_x >= canvas_width || offset_y >= canvas_height {
            continue;
        }

        let img_width = img.width() as usize;
        let img_height = img.height() as usize;
        let img_row_bytes = img_width * 4;
        let copy_width = img_width.min(canvas_width.saturating_sub(offset_x));
        let copy_height = img_height.min(canvas_height.saturating_sub(offset_y));
        let copy_row_bytes = copy_width * 4;
        let img_buf = img.as_flat_samples().samples;

        for row in 0..copy_height {
            let src_start = row * img_row_bytes;
            let dst_start = (offset_y + row) * canvas_row_bytes + offset_x * 4;
            canvas_buf[dst_start..dst_start + copy_row_bytes]
                .copy_from_slice(&img_buf[src_start..src_start + copy_row_bytes]);
        }
    }

    let focus_point_relative =
        get_focus_point_screen_coords(target_window).map(|(x, y)| (x - min_x, y - min_y));
    let active_monitor_index = resolve_active_monitor_index(&monitors, focus_point_relative);

    Ok(FrozenScreenSnapshot {
        virtual_info,
        monitors,
        active_monitor_index,
        rgba: canvas,
    })
}

#[cfg(target_os = "windows")]
fn crop_region_to_png(
    canvas: &screenshots::image::RgbaImage,
    region: &SelectedRegion,
) -> Result<Vec<u8>, String> {
    use screenshots::image::{self, ImageEncoder};

    validate_region_bounds(region, canvas.width(), canvas.height())?;
    let x = region.x as u32;
    let y = region.y as u32;

    // Crop the region
    let cropped = image::imageops::crop_imm(canvas, x, y, region.width, region.height).to_image();

    // Encode to PNG using ImageEncoder trait
    let mut png_bytes: Vec<u8> = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            cropped.as_raw(),
            region.width,
            region.height,
            image::ColorType::Rgba8,
        )
        .map_err(|e| format!("Failed to encode cropped PNG: {}", e))?;

    Ok(png_bytes)
}

#[cfg(target_os = "windows")]
fn crop_png_region_to_png(
    screenshot_data: &[u8],
    region: &SelectedRegion,
) -> Result<Vec<u8>, String> {
    use screenshots::image;

    let img = image::load_from_memory(screenshot_data)
        .map_err(|e| format!("Failed to decode screenshot: {}", e))?
        .to_rgba8();

    crop_region_to_png(&img, region)
}

/// Opens the region capture overlay and returns when user selects a region or cancels.
#[cfg(target_os = "windows")]
pub async fn open_region_picker(
    app: &AppHandle,
    mode: NativeRegionCaptureMode,
) -> RegionCaptureResult {
    if let Err(error) = crate::webview_mode::ensure_webviews_enabled("Region Capture") {
        return RegionCaptureResult::Error(error);
    }

    // Close any existing region capture window first and wait for it to be destroyed
    if let Some(existing_window) = app.get_webview_window("region_capture") {
        debug!("Closing existing region capture window");
        let _ = existing_window.destroy();
        // Wait for window to be fully destroyed (up to 500ms)
        for _ in 0..50 {
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            if app.get_webview_window("region_capture").is_none() {
                debug!("Region capture window destroyed successfully");
                break;
            }
        }
    }

    // Compute virtual screen info (fast; no capture yet)
    let virtual_info = match get_virtual_screen_info() {
        Ok(info) => info,
        Err(e) => return RegionCaptureResult::Error(e),
    };

    let screenshot_data = match mode {
        NativeRegionCaptureMode::LiveDesktop => None,
        NativeRegionCaptureMode::ScreenshotBackground => {
            match capture_virtual_screen_png(&virtual_info) {
                Ok(data) => Some(data),
                Err(e) => return RegionCaptureResult::Error(e),
            }
        }
    };

    // Create a channel for receiving the result
    let (tx, rx) = oneshot::channel::<RegionCaptureResult>();

    // Store state for the overlay to access
    {
        let state = app.state::<ManagedRegionCaptureState>();
        let mut guard = state.lock().unwrap();
        guard.result_sender = Some(tx);
        guard.screenshot_data = screenshot_data;
        guard.virtual_info = Some(virtual_info.clone());
        guard.overlay_mode = RegionCaptureOverlayMode::Select;
        guard.monitors.clear();
        guard.active_monitor_index = None;
        guard.target_window = None;
    }

    // Calculate window position and size based on virtual screen
    // We need to account for scale factor when setting window position/size
    let scale = virtual_info.scale_factor;
    let x = virtual_info.offset_x as f64 / scale;
    let y = virtual_info.offset_y as f64 / scale;
    let width = virtual_info.total_width as f64 / scale;
    let height = virtual_info.total_height as f64 / scale;

    debug!(
        "Creating overlay window at ({}, {}) size {}x{} (logical)",
        x, y, width, height
    );

    // Create the overlay window
    let mut builder = WebviewWindowBuilder::new(
        app,
        "region_capture",
        tauri::WebviewUrl::App("src/region-capture/index.html".into()),
    )
    .title("Region Capture")
    .position(x, y)
    .inner_size(width, height)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .focused(true)
    .visible(false); // Start hidden, show after ready

    match crate::webview_runtime::config(app) {
        Ok(runtime) => {
            builder = builder.data_directory(runtime.data_directory);
            if let Some(browser_args) = runtime.additional_browser_args {
                builder = builder.additional_browser_args(&browser_args);
            }
        }
        Err(error) => error!("Failed to configure the shared WebView runtime: {error}"),
    }

    let window_result = builder.build();

    match window_result {
        Ok(window) => {
            crate::webview_hardening::disable_browser_accelerator_keys(&window);
            crate::webview_recovery::watch(&window);
            debug!("Region capture overlay window created");
            cover_virtual_screen(&window, &virtual_info);

            // Show the window - frontend will fetch data via command when ready
            let _ = window.show();
            let _ = window.set_focus();

            // Force topmost
            force_overlay_topmost(&window);
        }
        Err(e) => {
            error!("Failed to create region capture window: {}", e);
            // Clean up state
            let _ = take_pending_region_capture(app);
            return RegionCaptureResult::Error(format!("Failed to create overlay: {}", e));
        }
    }

    // Wait for result from overlay
    match rx.await {
        Ok(result) => result,
        Err(_) => {
            RegionCaptureResult::Error("Region capture channel closed unexpectedly".to_string())
        }
    }
}

/// Window builders take logical units of an unknown monitor; the screen is measured in pixels.
#[cfg(target_os = "windows")]
fn cover_virtual_screen(window: &tauri::WebviewWindow, screen: &VirtualScreenInfo) {
    // Moving to a monitor with another scale resizes the window, so place it twice.
    for _ in 0..2 {
        let placed = window
            .set_position(tauri::PhysicalPosition::new(screen.offset_x, screen.offset_y))
            .and_then(|()| {
                window.set_size(tauri::PhysicalSize::new(screen.total_width, screen.total_height))
            });
        if let Err(error) = placed {
            error!("Failed to cover the screen with the capture overlay: {}", error);
        }
    }
}

/// Opens the region capture overlay in `Annotate` mode using a pre-captured frozen screen
/// snapshot and returns a oneshot receiver immediately so voice recording can run concurrently.
/// `is_pending` turns false once the recording was cancelled; nothing is opened or closed then.
#[cfg(target_os = "windows")]
pub async fn open_annotate_overlay(
    app: &AppHandle,
    target_window: Option<usize>,
    snapshot: FrozenScreenSnapshot,
    operation_id: u64,
    is_pending: impl Fn() -> bool,
) -> Result<oneshot::Receiver<RegionCaptureResult>, String> {
    crate::webview_mode::ensure_webviews_enabled("Region Capture")?;

    // Encode frozen RGBA snapshot to PNG on a blocking thread so the async runtime stays responsive.
    let FrozenScreenSnapshot {
        virtual_info,
        monitors,
        active_monitor_index,
        rgba,
    } = snapshot;
    let png_bytes = tauri::async_runtime::spawn_blocking(move || encode_rgba_to_png(&rgba))
        .await
        .map_err(|e| format!("PNG encoding task failed: {}", e))??;
    if !is_pending() {
        return Err(ANNOTATE_CANCELLED.to_string());
    }

    // Close any existing region capture window first and wait for it to be destroyed
    if let Some(existing_window) = app.get_webview_window("region_capture") {
        debug!("Closing existing region capture window before opening annotate overlay");
        let _ = existing_window.destroy();
        for _ in 0..50 {
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
            if app.get_webview_window("region_capture").is_none() {
                break;
            }
        }
    }

    let (tx, rx) = oneshot::channel::<RegionCaptureResult>();
    {
        let state = app.state::<ManagedRegionCaptureState>();
        let mut guard = state.lock().unwrap();
        if !is_pending() {
            return Err(ANNOTATE_CANCELLED.to_string());
        }
        guard.annotate_operation_id = Some(operation_id);
        guard.result_sender = Some(tx);
        guard.screenshot_data = Some(png_bytes);
        guard.virtual_info = Some(virtual_info.clone());
        guard.overlay_mode = RegionCaptureOverlayMode::Annotate;
        guard.monitors = monitors;
        guard.active_monitor_index = active_monitor_index;
        guard.target_window = target_window;
    }

    let scale = virtual_info.scale_factor;
    let x = virtual_info.offset_x as f64 / scale;
    let y = virtual_info.offset_y as f64 / scale;
    let width = virtual_info.total_width as f64 / scale;
    let height = virtual_info.total_height as f64 / scale;

    debug!(
        "Creating annotate overlay window at ({}, {}) size {}x{} (logical)",
        x, y, width, height
    );

    let mut builder = WebviewWindowBuilder::new(
        app,
        "region_capture",
        tauri::WebviewUrl::App("src/region-capture/index.html".into()),
    )
    .title("Annotate Screenshot")
    .position(x, y)
    .inner_size(width, height)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .focused(true)
    .visible(false);

    match crate::webview_runtime::config(app) {
        Ok(runtime) => {
            builder = builder.data_directory(runtime.data_directory);
            if let Some(browser_args) = runtime.additional_browser_args {
                builder = builder.additional_browser_args(&browser_args);
            }
        }
        Err(error) => error!("Failed to configure the shared WebView runtime: {error}"),
    }

    match builder.build() {
        Ok(window) => {
            crate::webview_hardening::disable_browser_accelerator_keys(&window);
            crate::webview_recovery::watch(&window);
            debug!("Annotate screenshot overlay window created");
            cover_virtual_screen(&window, &virtual_info);

            let _ = window.show();
            let _ = window.set_focus();
            force_overlay_topmost(&window);
            Ok(rx)
        }
        Err(e) => {
            error!("Failed to create annotate overlay window: {}", e);
            let _ = take_pending_region_capture(app);
            Err(format!("Failed to create annotate overlay: {}", e))
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub async fn open_region_picker(
    _app: &AppHandle,
    _mode: crate::settings::NativeRegionCaptureMode,
) -> RegionCaptureResult {
    RegionCaptureResult::Error("Native region capture is only supported on Windows".to_string())
}

/// Called from the overlay when user selects a region.
pub fn on_region_selected(app: &AppHandle, region: SelectedRegion) -> Result<(), String> {
    // Validate before claiming the result or closing the picker. A correctable
    // selection error can then be shown in the overlay and retried.
    let (sender, virtual_info, screenshot_data) = {
        let state = app.state::<ManagedRegionCaptureState>();
        let mut guard = state.lock().unwrap();
        let virtual_info = guard
            .virtual_info
            .as_ref()
            .ok_or_else(|| "Virtual screen info missing".to_string())?;
        validate_region_bounds(
            &region,
            virtual_info.total_width,
            virtual_info.total_height,
        )?;

        let sender = guard
            .result_sender
            .take()
            .ok_or_else(|| "No region capture operation is pending".to_string())?;
        let virtual_info = guard.virtual_info.take().unwrap();
        let screenshot_data = guard.screenshot_data.take();
        guard.overlay_mode = RegionCaptureOverlayMode::Select;
        guard.monitors.clear();
        guard.active_monitor_index = None;
        guard.target_window = None;
        (sender, virtual_info, screenshot_data)
    };

    // Hide/close the overlay window immediately so it won't be included in the capture.
    if let Some(window) = app.get_webview_window("region_capture") {
        let _ = window.hide();
        let _ = window.destroy();
    }

    std::thread::spawn(move || {
        // Give the window manager a moment to apply the hide before capturing.
        std::thread::sleep(std::time::Duration::from_millis(50));

        let result = (|| {
            if let Some(screenshot_data) = screenshot_data {
                crop_png_region_to_png(&screenshot_data, &region)
            } else {
                let canvas = capture_virtual_screen_rgba(&virtual_info)?;
                crop_region_to_png(&canvas, &region)
            }
        })();

        match result {
            Ok(image_data) => {
                let _ = sender.send(RegionCaptureResult::Selected { region, image_data });
            }
            Err(e) => {
                let _ = sender.send(RegionCaptureResult::Error(e));
            }
        }
    });

    Ok(())
}

/// Called from the annotate overlay when user confirms an annotated screenshot PNG.
pub fn on_region_annotated_confirmed(
    app: &AppHandle,
    image_base64: String,
) -> Result<(), String> {
    let image_data = decode_and_validate_annotated_png(&image_base64)?;

    let (sender, target_window) = {
        let state = app.state::<ManagedRegionCaptureState>();
        let mut guard = state.lock().unwrap();
        let sender = guard
            .result_sender
            .take()
            .ok_or_else(|| "No region capture operation is pending".to_string())?;
        guard.virtual_info = None;
        guard.screenshot_data = None;
        guard.overlay_mode = RegionCaptureOverlayMode::Select;
        guard.monitors.clear();
        guard.active_monitor_index = None;
        let target_window = guard.target_window.take();
        (sender, target_window)
    };

    // Restore focus to the original target window while our overlay still holds
    // foreground permission on Windows, before hiding/destroying the overlay.
    if target_window.is_some() {
        let _ = crate::clipboard::restore_foreground_window(target_window);
    }

    if let Some(window) = app.get_webview_window("region_capture") {
        let _ = window.hide();
        let _ = window.destroy();
    }

    let _ = sender.send(RegionCaptureResult::Annotated { image_data });
    Ok(())
}

/// Called from the overlay when user cancels.
pub fn on_region_cancelled(app: &AppHandle) {
    let target_window = cancel_pending_region_capture(app);

    if target_window.is_some() {
        let _ = crate::clipboard::restore_foreground_window(target_window);
    }

    // Close the overlay window
    if let Some(window) = app.get_webview_window("region_capture") {
        let _ = window.destroy();
    }
}

/// Cancels the annotate overlay of `operation_id`. The plain picker and the
/// overlay of another recording are left alone. A window that finished opening
/// after its recording was cancelled belongs to nobody and is closed too.
pub fn cancel_annotate_overlay(app: &AppHandle, operation_id: u64) {
    let closes = overlay_closes_for(
        &app.state::<ManagedRegionCaptureState>().lock().unwrap(),
        operation_id,
    );
    if closes {
        on_region_cancelled(app);
    }
}

fn overlay_closes_for(state: &RegionCaptureState, operation_id: u64) -> bool {
    if state.overlay_mode == RegionCaptureOverlayMode::Annotate {
        state.annotate_operation_id == Some(operation_id)
    } else {
        state.result_sender.is_none()
    }
}

/// Called when the window manager closes or destroys the picker window.
pub fn on_region_window_closed(app: &AppHandle) {
    let _ = cancel_pending_region_capture(app);
}

/// Forces a window to be topmost using Win32 API (Windows only).
#[cfg(target_os = "windows")]
fn force_overlay_topmost(overlay_window: &tauri::webview::WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    let overlay_clone = overlay_window.clone();

    let _ = overlay_clone.clone().run_on_main_thread(move || {
        if let Ok(hwnd) = overlay_clone.hwnd() {
            unsafe {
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

/// Encode bytes to base64 string.
pub fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut result = String::with_capacity((data.len() + 2) / 3 * 4);

    for chunk in data.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;

        result.push(ALPHABET[b0 >> 2] as char);
        result.push(ALPHABET[((b0 & 0x03) << 4) | (b1 >> 4)] as char);

        if chunk.len() > 1 {
            result.push(ALPHABET[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            result.push('=');
        }

        if chunk.len() > 2 {
            result.push(ALPHABET[b2 & 0x3f] as char);
        } else {
            result.push('=');
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encoder_matches_rfc_4648_padding_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
        ];

        for (input, expected) in cases {
            assert_eq!(base64_encode(input), *expected);
        }
    }

    #[test]
    fn base64_encoder_round_trips_arbitrary_binary_screenshot_bytes() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        let input: Vec<u8> = (0..=255).collect();
        let encoded = base64_encode(&input);

        assert_eq!(STANDARD.decode(encoded).unwrap(), input);
    }

    #[test]
    fn region_bounds_accept_full_canvas_and_reject_invalid_rectangles() {
        let full_canvas = SelectedRegion {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        };
        let minimum = SelectedRegion {
            x: 790,
            y: 590,
            width: 10,
            height: 10,
        };
        assert!(validate_region_bounds(&full_canvas, 800, 600).is_ok());
        assert!(validate_region_bounds(&minimum, 800, 600).is_ok());

        for invalid in [
            SelectedRegion {
                x: -1,
                y: 0,
                width: 10,
                height: 10,
            },
            SelectedRegion {
                x: 0,
                y: -1,
                width: 10,
                height: 10,
            },
            SelectedRegion {
                x: 791,
                y: 590,
                width: 10,
                height: 10,
            },
            SelectedRegion {
                x: 790,
                y: 591,
                width: 10,
                height: 10,
            },
            SelectedRegion {
                x: 0,
                y: 0,
                width: 0,
                height: 10,
            },
        ] {
            assert!(validate_region_bounds(&invalid, 800, 600).is_err());
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn in_memory_crop_returns_the_selected_pixels_as_a_png() {
        use screenshots::image::{self, Rgba, RgbaImage};

        let canvas = RgbaImage::from_fn(4, 3, |x, y| Rgba([x as u8, y as u8, (x + y) as u8, 255]));
        let region = SelectedRegion {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };

        let png = crop_region_to_png(&canvas, &region).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();

        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0), canvas.get_pixel(1, 1));
        assert_eq!(decoded.get_pixel(1, 1), canvas.get_pixel(2, 2));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn in_memory_crop_rejects_negative_and_out_of_bounds_regions() {
        use screenshots::image::RgbaImage;

        let canvas = RgbaImage::new(10, 10);
        let negative = SelectedRegion {
            x: -1,
            y: 0,
            width: 1,
            height: 1,
        };
        let outside = SelectedRegion {
            x: 9,
            y: 9,
            width: 2,
            height: 2,
        };

        assert!(crop_region_to_png(&canvas, &negative)
            .unwrap_err()
            .contains("negative coordinates"));
        assert!(crop_region_to_png(&canvas, &outside)
            .unwrap_err()
            .contains("out of bounds"));
    }

    #[test]
    fn late_cancel_leaves_another_overlay_alone() {
        let mut state = RegionCaptureState::default();
        // An orphaned window of a cancelled recording is closed.
        assert!(overlay_closes_for(&state, 1));
        state.overlay_mode = RegionCaptureOverlayMode::Annotate;
        state.annotate_operation_id = Some(2);
        assert!(!overlay_closes_for(&state, 1));
        assert!(overlay_closes_for(&state, 2));
        // The plain picker is waiting for the user.
        state.overlay_mode = RegionCaptureOverlayMode::Select;
        let (sender, _receiver) = oneshot::channel();
        state.result_sender = Some(sender);
        assert!(!overlay_closes_for(&state, 2));
    }

    #[test]
    fn decode_and_validate_annotated_png_accepts_raw_and_data_url_pngs() {
        let mut sample_png = PNG_SIGNATURE.to_vec();
        sample_png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        let encoded = base64_encode(&sample_png);

        assert_eq!(
            decode_and_validate_annotated_png(&encoded).unwrap(),
            sample_png
        );
        assert_eq!(
            decode_and_validate_annotated_png(&format!("data:image/png;base64,{encoded}")).unwrap(),
            sample_png
        );

        assert!(decode_and_validate_annotated_png("").is_err());
        assert!(decode_and_validate_annotated_png("not-valid-base64!!!").is_err());
        assert!(decode_and_validate_annotated_png(&base64_encode(b"not a png")).is_err());
    }

    #[test]
    fn resolve_active_monitor_index_matches_focus_point_and_falls_back_to_primary() {
        let monitors = vec![
            MonitorBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                scale_factor: 1.0,
                is_primary: false,
            },
            MonitorBounds {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
                scale_factor: 1.25,
                is_primary: true,
            },
        ];

        assert_eq!(resolve_active_monitor_index(&monitors, Some((500, 400))), Some(0));
        assert_eq!(resolve_active_monitor_index(&monitors, Some((2200, 700))), Some(1));
        assert_eq!(resolve_active_monitor_index(&monitors, Some((9999, 9999))), Some(1));
        assert_eq!(resolve_active_monitor_index(&monitors, None), Some(1));
        assert_eq!(resolve_active_monitor_index(&[], Some((0, 0))), None);
    }
}
