use crate::actions::{reset_toggle_state, transcribe_action_for_binding, ShortcutAction};
use crate::utils::cancel_current_operation_guarded;
use log::{debug, info};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};

pub struct AutoStopToken {
    pub notify: tokio::sync::Notify,
}

pub type ManagedAutoStopToken = Mutex<Option<Arc<AutoStopToken>>>;

pub fn new_managed_state() -> ManagedAutoStopToken {
    Mutex::new(None)
}

/// What an expired recording time limit does with the recording.
enum ExpiredRecording {
    FinishNote,
    StopAction(Arc<dyn ShortcutAction>),
    Discard,
    UnknownBinding,
}

fn expired_recording(binding_id: &str, paste: bool) -> ExpiredRecording {
    if !paste {
        ExpiredRecording::Discard
    } else if binding_id == crate::settings::NOTE_RECORD_BINDING_ID {
        // The note shortcut toggles on press. Its release handler is
        // intentionally empty, so use the same stop path as the editor.
        ExpiredRecording::FinishNote
    } else if let Some(action) = transcribe_action_for_binding(binding_id) {
        ExpiredRecording::StopAction(action)
    } else {
        ExpiredRecording::UnknownBinding
    }
}

pub fn start_auto_stop_timer(app: &AppHandle, binding_id: &str, operation_id: u64) {
    let session_state = app.state::<crate::session_manager::ManagedSessionState>();
    let session_guard = crate::session_manager::lock_session_state(&session_state, "register auto-stop");
    let settings = match &*session_guard {
        crate::session_manager::SessionState::Recording {
            binding_id: active_binding, operation_id: active_id, captured_settings, ..
        } if active_binding == binding_id && *active_id == operation_id => captured_settings,
        _ => return,
    };
    if !settings.recording_auto_stop_enabled {
        return;
    }

    let timeout_secs = settings.recording_auto_stop_timeout_seconds;
    let paste = settings.recording_auto_stop_paste;

    let token = Arc::new(AutoStopToken {
        notify: tokio::sync::Notify::new(),
    });

    if let Ok(mut state) = app.state::<ManagedAutoStopToken>().lock() {
        *state = Some(Arc::clone(&token));
        debug!("Auto-stop timer registered for binding '{}'", binding_id);
    } else {
        log::error!("Failed to lock ManagedAutoStopToken");
        return;
    }
    drop(session_guard);

    let app_clone = app.clone();
    let binding_id = binding_id.to_string();
    let token_clone = Arc::clone(&token);

    tauri::async_runtime::spawn(async move {
        let timeout = Duration::from_secs(timeout_secs as u64);

        tokio::select! {
            _ = tokio::time::sleep(timeout) => {
                debug!("Auto-stop timer sleep finished for binding '{}'", binding_id);
            }
            _ = token_clone.notify.notified() => {
                debug!("Auto-stop timer cancelled for binding '{}'", binding_id);
                return;
            }
        }

        // Verify we are still the active timer before executing the payload.
        // This prevents race conditions where we wake up right as someone cancels us,
        // or a new recording has already started with a new token.
        let is_valid_timer = if let Ok(mut state) = app_clone.state::<ManagedAutoStopToken>().lock()
        {
            if let Some(current_token) = state.take() {
                if Arc::ptr_eq(&current_token, &token) {
                    true // We claimed our own token, valid to proceed
                } else {
                    // It was a newer timer, put it back
                    *state = Some(current_token);
                    false // Our timer was overwritten, do not fire
                }
            } else {
                false // Token was already taken (cancelled), do not fire
            }
        } else {
            false
        };

        if !is_valid_timer {
            debug!("Auto-stop timer for binding '{}' woke up but was no longer the active token. Aborting.", binding_id);
            return;
        }
        // Claim the original recording under the session mutex and prevent
        // a replacement from starting until this timer's payload returns.
        let Some(control_guard) = crate::session_manager::try_begin_operation_control(
            &app_clone, Some((&binding_id, operation_id)),
        ) else {
            return;
        };

        info!(
            "Recording auto-stop timer fired after {} seconds",
            timeout_secs
        );

        match expired_recording(&binding_id, paste) {
            ExpiredRecording::FinishNote => {
                debug!("Auto-stop: finishing the note recording");
                if let Err(error) = crate::actions::stop_and_transcribe_note_recording(&app_clone) {
                    log::warn!("Auto-stop could not finish the note: {}", error);
                }
            }
            ExpiredRecording::StopAction(action) => {
                debug!("Auto-stop: stopping action for binding_id {}", binding_id);
                action.stop(&app_clone, &binding_id, "auto_stop");
                reset_toggle_state(&app_clone, &binding_id);
            }
            ExpiredRecording::UnknownBinding => {
                log::error!("Auto-stop: no action found for binding_id {}", binding_id);
                cancel_current_operation_guarded(&app_clone, &control_guard);
            }
            ExpiredRecording::Discard => {
                debug!("Auto-stop: cancelling current operation");
                cancel_current_operation_guarded(&app_clone, &control_guard);
            }
        }
    });
}

pub fn cancel_auto_stop_timer(app: &AppHandle) {
    if let Ok(mut state) = app.state::<ManagedAutoStopToken>().lock() {
        if let Some(token) = state.take() {
            token.notify.notify_one();
            debug!("Signaled recording auto-stop timer to cancel");
        }
    } else {
        log::error!("Failed to lock ManagedAutoStopToken for cancel");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::NOTE_RECORD_BINDING_ID;

    #[test]
    fn expired_note_recording_is_finished_instead_of_released_like_a_dictation() {
        // The note binding has an action too, but stopping it does nothing and
        // would leave the recording running.
        assert!(transcribe_action_for_binding(NOTE_RECORD_BINDING_ID).is_some());
        assert!(matches!(
            expired_recording(NOTE_RECORD_BINDING_ID, true),
            ExpiredRecording::FinishNote
        ));
    }

    #[test]
    fn expired_dictation_stops_its_action_and_an_unknown_binding_does_not() {
        for binding_id in ["transcribe", "transcribe_profile_custom"] {
            assert!(
                matches!(expired_recording(binding_id, true), ExpiredRecording::StopAction(_)),
                "{binding_id}"
            );
        }
        assert!(matches!(
            expired_recording("no_such_binding", true),
            ExpiredRecording::UnknownBinding
        ));
    }

    #[test]
    fn expired_recording_is_discarded_when_the_limit_must_not_paste() {
        for binding_id in [NOTE_RECORD_BINDING_ID, "transcribe", "no_such_binding"] {
            assert!(
                matches!(expired_recording(binding_id, false), ExpiredRecording::Discard),
                "{binding_id}"
            );
        }
    }
}
