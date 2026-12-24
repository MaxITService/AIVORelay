//! Tauri commands for region capture overlay communication.

#[cfg(target_os = "windows")]
use crate::region_capture::{
    on_region_annotated_confirmed, on_region_cancelled, on_region_selected,
    ManagedRegionCaptureState, MonitorBounds, RegionCaptureOverlayMode, SelectedRegion,
    VirtualScreenInfo,
};

#[cfg(not(target_os = "windows"))]
use specta::Type;

use tauri::{AppHandle, Manager};

/// Selected region for non-Windows platforms (stub)
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Type)]
pub struct SelectedRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Virtual screen info for non-Windows platforms (stub)
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, serde::Serialize, Type)]
pub struct VirtualScreenInfo {
    pub offset_x: i32,
    pub offset_y: i32,
    pub total_width: u32,
    pub total_height: u32,
    pub scale_factor: f64,
}

/// Overlay interaction mode for non-Windows platforms (stub)
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RegionCaptureOverlayMode {
    #[default]
    Select,
    Annotate,
}

/// Physical monitor bounds for non-Windows platforms (stub)
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Type)]
pub struct MonitorBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub is_primary: bool,
}

/// Response for get_data command
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct RegionCaptureData {
    pub screenshot: Option<String>, // base64 (legacy select mode or annotate mode)
    pub virtual_screen: VirtualScreenInfo,
    pub mode: RegionCaptureOverlayMode,
    pub monitors: Vec<MonitorBounds>,
    pub active_monitor_index: Option<usize>,
}

/// Called from the overlay to get screenshot data when ready.
#[tauri::command]
#[specta::specta]
pub fn region_capture_get_data(app: AppHandle) -> Result<RegionCaptureData, String> {
    #[cfg(target_os = "windows")]
    {
        use crate::region_capture::base64_encode;

        let state = app.state::<ManagedRegionCaptureState>();
        let guard = state.lock().unwrap();

        let virtual_info = guard
            .virtual_info
            .as_ref()
            .ok_or("No virtual screen info available")?;

        Ok(RegionCaptureData {
            screenshot: guard
                .screenshot_data
                .as_ref()
                .map(|data| base64_encode(data)),
            virtual_screen: virtual_info.clone(),
            mode: guard.overlay_mode,
            monitors: guard.monitors.clone(),
            active_monitor_index: guard.active_monitor_index,
        })
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("Region capture is only supported on Windows".to_string())
    }
}

/// Called from the overlay when user confirms region selection.
#[tauri::command]
#[specta::specta]
pub fn region_capture_confirm(app: AppHandle, region: SelectedRegion) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        return on_region_selected(&app, region);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, region);
        Err("Region capture is only supported on Windows".to_string())
    }
}

/// Called from the annotate overlay when user confirms a composited annotated screenshot PNG.
#[tauri::command]
#[specta::specta]
pub fn region_capture_confirm_annotated(
    app: AppHandle,
    image_base64: String,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        return on_region_annotated_confirmed(&app, image_base64);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, image_base64);
        Err("Region capture is only supported on Windows".to_string())
    }
}

/// Called from the overlay when user cancels region capture.
#[tauri::command]
#[specta::specta]
pub fn region_capture_cancel(app: AppHandle) {
    #[cfg(target_os = "windows")]
    on_region_cancelled(&app);

    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        log::warn!("region_capture_cancel called on non-Windows platform");
    }
}
