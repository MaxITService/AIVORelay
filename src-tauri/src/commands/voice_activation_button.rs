use crate::actions::ACTION_MAP;
use crate::settings::{get_settings, AppSettings};
use crate::ManagedToggleState;
use log::info;
use std::sync::{Mutex, PoisonError};
use tauri::{AppHandle, Manager};

/// The recording started by the current push-to-talk press. Escape or the tray
/// can end it before the button is released, so release checks the id.
static PUSH_TO_TALK_OPERATION: Mutex<Option<u64>> = Mutex::new(None);

fn replace_push_to_talk_operation(operation: Option<u64>) -> Option<u64> {
    let mut current = PUSH_TO_TALK_OPERATION
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *current, operation)
}

fn release_stops_recording(pressed: Option<u64>, recording: Option<u64>) -> bool {
    pressed.is_some() && pressed == recording
}

fn active_profile_push_to_talk(settings: &AppSettings) -> bool {
    if settings.active_profile_id == "default" {
        settings.push_to_talk
    } else {
        settings
            .transcription_profile(&settings.active_profile_id)
            .map(|p| p.push_to_talk)
            .unwrap_or(settings.push_to_talk)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn spawn_voice_activation_button_window(app: AppHandle) -> Result<(), String> {
    info!("spawn_voice_activation_button_window invoked");
    crate::overlay::show_voice_activation_button_window(&app)
}

#[tauri::command]
#[specta::specta]
pub fn voice_activation_button_get_push_to_talk(app: AppHandle) -> Result<bool, String> {
    Ok(active_profile_push_to_talk(&get_settings(&app)))
}

#[tauri::command]
#[specta::specta]
pub fn voice_activation_button_get_show_aot_toggle(app: AppHandle) -> Result<bool, String> {
    Ok(get_settings(&app).voice_button_show_aot_toggle)
}

#[tauri::command]
#[specta::specta]
pub fn voice_activation_button_get_single_click_close(app: AppHandle) -> Result<bool, String> {
    Ok(get_settings(&app).voice_button_single_click_close)
}

#[tauri::command]
#[specta::specta]
pub fn voice_activation_button_press(app: AppHandle) -> Result<(), String> {
    let action = ACTION_MAP
        .get("transcribe")
        .ok_or_else(|| "Transcribe action is not available".to_string())?;

    let shortcut_str = "voice_activation_button";

    // The button is an independent control: a main recording started by a
    // hotkey, which the shortcut coordinator owns without toggle state, or by
    // the button itself must stop instead of attempting a second start.
    {
        let recording =
            crate::session_manager::recording_operation_id(&app, "transcribe").is_some();
        let toggle_state_manager = app.state::<ManagedToggleState>();
        let mut states = toggle_state_manager
            .lock()
            .map_err(|_| "Failed to lock toggle state manager".to_string())?;
        if recording
            || states
                .active_toggles
                .get("transcribe")
                .copied()
                .unwrap_or(false)
        {
            states.active_toggles.insert("transcribe".to_string(), false);
            states.active_presses.remove("transcribe");
            drop(states);
            replace_push_to_talk_operation(None);
            action.stop(&app, "transcribe", shortcut_str);
            return Ok(());
        }
    }

    // Clicking this AivoRelay-owned window makes it the foreground window, so
    // application-aware matching cannot reliably identify the user's target.
    // Use one manually selected profile snapshot for both interaction mode and
    // the recording session; TranscribeAction consumes this pending snapshot.
    let settings = crate::actions::prepare_manual_transcribe_settings(&app, "transcribe");
    let use_push_to_talk = active_profile_push_to_talk(&settings);

    if use_push_to_talk {
        action.start(&app, "transcribe", shortcut_str);
        replace_push_to_talk_operation(crate::session_manager::recording_operation_id(
            &app,
            "transcribe",
        ));
        return Ok(());
    }

    replace_push_to_talk_operation(None);

    let should_start: bool;
    {
        let toggle_state_manager = app.state::<ManagedToggleState>();
        let mut states = toggle_state_manager
            .lock()
            .map_err(|_| "Failed to lock toggle state manager".to_string())?;
        let is_currently_active = states
            .active_toggles
            .entry("transcribe".to_string())
            .or_insert(false);
        should_start = !*is_currently_active;
        *is_currently_active = should_start;
        if !should_start {
            states.active_presses.remove("transcribe");
        }
    }

    if should_start {
        action.start(&app, "transcribe", shortcut_str);
    } else {
        let _ = crate::actions::take_pending_transcribe_settings("transcribe");
        action.stop(&app, "transcribe", shortcut_str);
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn voice_activation_button_release(app: AppHandle) -> Result<(), String> {
    // Release must follow the mode captured on press even if the user changes
    // the active profile or its Push-to-Talk setting while recording.
    let pressed = replace_push_to_talk_operation(None);
    let recording = crate::session_manager::recording_operation_id(&app, "transcribe");
    if !release_stops_recording(pressed, recording) {
        return Ok(());
    }

    let action = ACTION_MAP
        .get("transcribe")
        .ok_or_else(|| "Transcribe action is not available".to_string())?;
    action.stop(&app, "transcribe", "voice_activation_button");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::release_stops_recording;

    #[test]
    fn release_stops_only_the_recording_its_press_started() {
        assert!(release_stops_recording(Some(7), Some(7)));
        // Cancelled by Escape or the tray, then nothing or another recording.
        assert!(!release_stops_recording(Some(7), None));
        assert!(!release_stops_recording(Some(7), Some(8)));
        // Toggle mode, or a press that did not start a recording.
        assert!(!release_stops_recording(None, Some(8)));
        assert!(!release_stops_recording(None, None));
    }
}
