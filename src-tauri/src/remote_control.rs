//! One-shot CLI commands handled by the running app or after startup.
use crate::cli::{RecordingCommand, RemoteCommand, TranscriptCommand};
use crate::managers::history::HistoryManager;
use crate::{clipboard, utils};
use log::{error, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

// The Windows single-instance callback runs inside the native window procedure.
// Queue work off that thread: microphone I/O and clipboard waits must not block
// the event loop, and successive requests must retain their arrival order.
static COMMAND_QUEUE: OnceLock<mpsc::SyncSender<(AppHandle, RemoteCommand)>> = OnceLock::new();

// Creating the main window pumps native messages, so a second launch can be
// handled before setup has registered the managers these commands use.
static CORE_READY: AtomicBool = AtomicBool::new(false);
const CORE_READY_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn mark_core_ready() {
    CORE_READY.store(true, Ordering::Release);
}

pub(crate) fn is_core_ready() -> bool {
    CORE_READY.load(Ordering::Acquire)
}

fn wait_until_ready(is_ready: impl Fn() -> bool, timeout: Duration) -> bool {
    let started = Instant::now();
    while !is_ready() {
        if started.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    true
}

pub(crate) fn dispatch(app: &AppHandle, command: RemoteCommand) {
    let sender = COMMAND_QUEUE.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<(AppHandle, RemoteCommand)>(64);
        std::thread::spawn(move || {
            for (app, command) in receiver {
                if !wait_until_ready(is_core_ready, CORE_READY_TIMEOUT) {
                    error!("Skipping CLI remote command: the app has not finished starting");
                    continue;
                }
                let result = match command {
                    RemoteCommand::Recording(action) => execute_recording(&app, action),
                    RemoteCommand::Transcript(action) => execute_transcript(&app, action),
                };
                if let Err(error) = result {
                    error!("Failed to execute CLI remote command: {error}");
                }
            }
        });
        sender
    });
    if let Err(error) = sender.try_send((app.clone(), command)) {
        error!("Could not queue CLI remote command: {error}");
    }
}

fn execute_recording(app: &AppHandle, action: RecordingCommand) -> Result<(), String> {
    if action == RecordingCommand::Cancel {
        utils::cancel_from_user(app);
    } else {
        // The shortcut coordinator owns start/stop parity with hotkeys.
        crate::platform_shortcuts::send_recording(app, action);
    }
    Ok(())
}

fn execute_transcript(app: &AppHandle, action: TranscriptCommand) -> Result<(), String> {
    let history = app.state::<Arc<HistoryManager>>();
    let Some(entry) = history
        .get_latest_completed_entry()
        .map_err(|error| format!("Failed to fetch latest completed transcript: {error}"))?
    else {
        warn!("No completed dictation is available for the CLI command");
        return Ok(());
    };
    let text = crate::tray::last_transcript_text(&entry).to_string();
    if text.trim().is_empty() {
        warn!("Latest completed transcript is empty; skipping CLI delivery");
        return Ok(());
    }
    match action {
        TranscriptCommand::Clipboard => {
            let handle = app.clone();
            crate::output_dispatch::run(move || {
                let result = (|| {
                    let _guard = clipboard::lock_clipboard_transaction(
                        "copying the latest transcript from CLI",
                    )?;
                    handle.clipboard().write_text(text)
                        .map_err(|error| format!("Failed to copy transcript: {error}"))
                })();
                if let Err(error) = result {
                    error!("{error}");
                }
            }).map_err(|error| format!("Failed to schedule transcript copy: {error}"))
        }
        TranscriptCommand::Paste { method } => {
            let handle = app.clone();
            let method = method.map(Into::into);
            crate::output_dispatch::run(move || {
                if let Err(error) = clipboard::paste_with_method_override(
                    text, handle.clone(), method,
                ) {
                    error!("Failed to paste transcript from CLI: {error}");
                    crate::actions::emit_paste_error(&handle, &error);
                }
            }).map_err(|error| format!("Failed to schedule transcript paste: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_wait_for_startup_and_give_up_after_the_limit() {
        let checks = std::cell::Cell::new(0);
        let ready_on_third_check = || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        };
        assert!(wait_until_ready(ready_on_third_check, Duration::from_secs(5)));
        assert_eq!(checks.get(), 3);
        assert!(!wait_until_ready(|| false, Duration::ZERO));
    }
}
