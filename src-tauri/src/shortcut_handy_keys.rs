use handy_keys::{Hotkey, HotkeyId, HotkeyManager, HotkeyState, Key, KeyboardListener};
use log::{debug, error, info, warn};
use serde::Serialize;
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

use crate::settings::{self, get_settings, ShortcutBinding};

enum ManagerCommand {
    Register {
        binding_id: String,
        hotkey_string: String,
        response: Sender<Result<(), String>>,
    },
    Unregister {
        binding_id: String,
        response: Sender<Result<(), String>>,
    },
    Shutdown,
}

pub struct HandyKeysState {
    command_sender: Mutex<Sender<ManagerCommand>>,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
    registered_bindings: Mutex<HashSet<String>>,
    recording_listener: Mutex<Option<KeyboardListener>>,
    recording: RecordingSession,
}

/// Run flag of the current recording session. Each session gets its own flag,
/// so replacing a session stops exactly the old loop.
#[derive(Default)]
struct RecordingSession(Mutex<Option<Arc<AtomicBool>>>);

impl RecordingSession {
    /// Returns the new session's flag and whether a session was still running.
    fn begin(&self) -> Result<(Arc<AtomicBool>, bool), String> {
        let running = Arc::new(AtomicBool::new(true));
        let previous = self.lock()?.replace(Arc::clone(&running));
        if let Some(previous) = &previous {
            previous.store(false, Ordering::SeqCst);
        }
        Ok((running, previous.is_some()))
    }

    fn end(&self) -> Result<(), String> {
        if let Some(running) = self.lock()?.take() {
            running.store(false, Ordering::SeqCst);
        }
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Option<Arc<AtomicBool>>>, String> {
        self.0
            .lock()
            .map_err(|_| "Failed to lock handy-keys recording session".to_string())
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct FrontendKeyEvent {
    pub modifiers: Vec<String>,
    pub key: Option<String>,
    pub is_key_down: bool,
    pub hotkey_string: String,
}

impl HandyKeysState {
    pub fn new(app: AppHandle) -> Result<Self, String> {
        let (cmd_tx, cmd_rx) = mpsc::channel::<ManagerCommand>();
        let (ready_sender, ready_receiver) = mpsc::channel::<Result<(), String>>();
        let app_clone = app.clone();
        let thread_handle = thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                Self::manager_thread(cmd_rx, app_clone, ready_sender);
            }));

            if let Err(panic) = result {
                error!(
                    "handy-keys manager thread panicked: {}",
                    panic_payload_message(panic.as_ref())
                );
                error!("handy-keys manager thread stopped after panic");
            }
        });

        ready_receiver.recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|error| format!("Shortcut backend did not initialize: {error}"))??;

        Ok(Self {
            command_sender: Mutex::new(cmd_tx),
            thread_handle: Mutex::new(Some(thread_handle)),
            registered_bindings: Mutex::new(HashSet::new()),
            recording_listener: Mutex::new(None),
            recording: RecordingSession::default(),
        })
    }

    fn manager_thread(cmd_rx: Receiver<ManagerCommand>, app: AppHandle,
        ready: Sender<Result<(), String>>,
    ) {
        info!("handy-keys manager thread started");

        let manager = match HotkeyManager::new_with_blocking() {
            Ok(manager) => manager,
            Err(err) => {
                error!("Failed to create handy-keys manager: {}", err);
                let _ = ready.send(Err(err.to_string()));
                return;
            }
        };

        if ready.send(Ok(())).is_err() { return; }

        let mut binding_to_hotkey: HashMap<String, HotkeyId> = HashMap::new();
        let mut hotkey_to_binding: HashMap<HotkeyId, (String, String)> = HashMap::new();

        loop {
            while let Some(event) = manager.try_recv() {
                if let Some((binding_id, hotkey_string)) = hotkey_to_binding.get(&event.id) {
                    let is_pressed = event.state == HotkeyState::Pressed;
                    debug!(
                        "HandyKeys event received: binding='{}', hotkey='{}', pressed={}",
                        binding_id, hotkey_string, is_pressed
                    );

                    let dispatch_result = catch_unwind(AssertUnwindSafe(|| {
                        crate::shortcut::handle_shortcut_event(
                            &app,
                            binding_id,
                            hotkey_string,
                            is_pressed,
                        );
                    }));

                    if let Err(panic) = dispatch_result {
                        error!(
                            "HandyKeys event dispatch panicked for binding '{}' (hotkey '{}'); keeping manager thread alive: {}",
                            binding_id,
                            hotkey_string,
                            panic_payload_message(panic.as_ref())
                        );
                    }
                } else {
                    warn!("HandyKeys event received for unknown hotkey id");
                }
            }

            match cmd_rx.recv_timeout(std::time::Duration::from_millis(10)) {
                Ok(cmd) => match cmd {
                    ManagerCommand::Register {
                        binding_id,
                        hotkey_string,
                        response,
                    } => {
                        let result = Self::do_register(
                            &manager,
                            &mut binding_to_hotkey,
                            &mut hotkey_to_binding,
                            &binding_id,
                            &hotkey_string,
                        );
                        let _ = response.send(result);
                    }
                    ManagerCommand::Unregister {
                        binding_id,
                        response,
                    } => {
                        let result = Self::do_unregister(
                            &manager,
                            &mut binding_to_hotkey,
                            &mut hotkey_to_binding,
                            &binding_id,
                        );
                        let _ = response.send(result);
                    }
                    ManagerCommand::Shutdown => {
                        info!("handy-keys manager thread shutting down");
                        break;
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    info!("handy-keys command channel disconnected");
                    break;
                }
            }
        }

        info!("handy-keys manager thread stopped");
    }

    fn do_register(
        manager: &HotkeyManager,
        binding_to_hotkey: &mut HashMap<String, HotkeyId>,
        hotkey_to_binding: &mut HashMap<HotkeyId, (String, String)>,
        binding_id: &str,
        hotkey_string: &str,
    ) -> Result<(), String> {
        let hotkey = parse_hotkey(hotkey_string)?;

        let id = manager
            .register(hotkey)
            .map_err(|e| format!("Failed to register handy-keys shortcut: {}", e))?;

        binding_to_hotkey.insert(binding_id.to_string(), id);
        hotkey_to_binding.insert(id, (binding_id.to_string(), hotkey_string.to_string()));

        debug!(
            "Registered handy-keys shortcut '{}' as '{}'",
            binding_id, hotkey_string
        );
        Ok(())
    }

    fn do_unregister(
        manager: &HotkeyManager,
        binding_to_hotkey: &mut HashMap<String, HotkeyId>,
        hotkey_to_binding: &mut HashMap<HotkeyId, (String, String)>,
        binding_id: &str,
    ) -> Result<(), String> {
        if let Some(id) = binding_to_hotkey.remove(binding_id) {
            manager
                .unregister(id)
                .map_err(|e| format!("Failed to unregister handy-keys shortcut: {}", e))?;
            hotkey_to_binding.remove(&id);
            debug!("Unregistered handy-keys shortcut '{}'", binding_id);
        }

        Ok(())
    }

    pub fn register(&self, binding: &ShortcutBinding) -> Result<(), String> {
        {
            let registered = self
                .registered_bindings
                .lock()
                .map_err(|_| "Failed to lock handy-keys registry".to_string())?;
            if registered.contains(&binding.id) {
                return Err(format!(
                    "Shortcut '{}' is already registered via handy-keys",
                    binding.id
                ));
            }
        }

        let (tx, rx) = mpsc::channel();
        self.command_sender
            .lock()
            .map_err(|_| "Failed to lock handy-keys command sender".to_string())?
            .send(ManagerCommand::Register {
                binding_id: binding.id.clone(),
                hotkey_string: binding.current_binding.clone(),
                response: tx,
            })
            .map_err(|_| "Failed to send handy-keys register command".to_string())?;

        rx.recv()
            .map_err(|_| "Failed to receive handy-keys register response".to_string())??;

        self.registered_bindings
            .lock()
            .map_err(|_| "Failed to lock handy-keys registry".to_string())?
            .insert(binding.id.clone());

        Ok(())
    }

    pub fn unregister(&self, binding: &ShortcutBinding) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.command_sender
            .lock()
            .map_err(|_| "Failed to lock handy-keys command sender".to_string())?
            .send(ManagerCommand::Unregister {
                binding_id: binding.id.clone(),
                response: tx,
            })
            .map_err(|_| "Failed to send handy-keys unregister command".to_string())?;

        rx.recv()
            .map_err(|_| "Failed to receive handy-keys unregister response".to_string())??;

        self.registered_bindings
            .lock()
            .map_err(|_| "Failed to lock handy-keys registry".to_string())?
            .remove(&binding.id);

        Ok(())
    }

    pub fn is_registered(&self, binding_id: &str) -> bool {
        self.registered_bindings
            .lock()
            .map(|registered| registered.contains(binding_id))
            .unwrap_or(false)
    }

    pub fn start_recording(&self, app: &AppHandle) -> Result<(), String> {
        let listener = KeyboardListener::new()
            .map_err(|e| format!("Failed to create handy-keys listener: {}", e))?;

        {
            let mut recording_listener = self
                .recording_listener
                .lock()
                .map_err(|_| "Failed to lock handy-keys recording listener".to_string())?;
            *recording_listener = Some(listener);
        }

        // A page reload or unmount can skip the stop; refusing here would leave
        // the shortcut field unusable until restart, so replace that session.
        let (recording_running, replaced_stale) = self.recording.begin()?;
        if replaced_stale {
            warn!("Replaced a HandyKeys recording session that was never stopped");
        }

        let app_clone = app.clone();
        thread::spawn(move || {
            Self::recording_loop(app_clone, recording_running);
        });

        Ok(())
    }

    fn recording_loop(app: AppHandle, running: Arc<AtomicBool>) {
        let mut media_release = RecordingMediaRelease::default();

        while running.load(Ordering::SeqCst) {
            let event = {
                let Some(state) = app.try_state::<HandyKeysState>() else {
                    break;
                };
                let listener = state.recording_listener.lock().ok();
                listener
                    .as_ref()
                    .and_then(|value| value.as_ref()?.try_recv())
            };

            if let Some(key_event) = event {
                let frontend_event = FrontendKeyEvent {
                    modifiers: modifiers_to_strings(key_event.modifiers),
                    key: key_event.key.map(|key| key.to_string().to_lowercase()),
                    is_key_down: key_event.is_key_down,
                    hotkey_string: key_event
                        .as_hotkey()
                        .map(|hotkey| hotkey.to_handy_string())
                        .unwrap_or_default(),
                };

                media_release.observe(key_event.key, &frontend_event, Instant::now());

                if let Err(err) = app.emit("handy-keys-event", &frontend_event) {
                    error!("Failed to emit handy-keys recording event: {}", err);
                }
            } else if let Some(synthetic_release) = media_release.poll_expired(Instant::now()) {
                if let Err(err) = app.emit("handy-keys-event", &synthetic_release) {
                    error!(
                        "Failed to emit synthetic handy-keys media release event: {}",
                        err
                    );
                }
            } else {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    pub fn stop_recording(&self) -> Result<(), String> {
        self.recording.end()?;

        let mut recording_listener = self
            .recording_listener
            .lock()
            .map_err(|_| "Failed to lock handy-keys recording listener".to_string())?;
        *recording_listener = None;

        Ok(())
    }
}

impl Drop for HandyKeysState {
    fn drop(&mut self) {
        let _ = self.recording.end();

        if let Ok(sender) = self.command_sender.lock() {
            let _ = sender.send(ManagerCommand::Shutdown);
        }

        if let Ok(mut handle) = self.thread_handle.lock() {
            if let Some(handle) = handle.take() {
                let _ = handle.join();
            }
        }
    }
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }

    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }

    "unknown panic payload".to_string()
}

fn modifiers_to_strings(modifiers: handy_keys::Modifiers) -> Vec<String> {
    let mut result = Vec::new();

    if modifiers.contains(handy_keys::Modifiers::CTRL) {
        result.push("ctrl".to_string());
    }
    if modifiers.contains(handy_keys::Modifiers::OPT) {
        #[cfg(target_os = "macos")]
        result.push("option".to_string());
        #[cfg(not(target_os = "macos"))]
        result.push("alt".to_string());
    }
    if modifiers.contains(handy_keys::Modifiers::SHIFT) {
        result.push("shift".to_string());
    }
    if modifiers.contains(handy_keys::Modifiers::CMD) {
        #[cfg(target_os = "macos")]
        result.push("command".to_string());
        #[cfg(not(target_os = "macos"))]
        result.push("super".to_string());
    }
    if modifiers.contains(handy_keys::Modifiers::FN) {
        result.push("fn".to_string());
    }

    result
}

fn parse_hotkey(raw: &str) -> Result<Hotkey, String> {
    raw.parse::<Hotkey>()
        .or_else(|_| normalize_for_handy_keys(raw).parse::<Hotkey>())
        .map_err(|e| format!("Invalid shortcut for HandyKeys '{}': {}", raw, e))
}

/// Auto-finalize delay during shortcut recording when a media key emits
/// key-down without a matching key-up (e.g. Windows Bluetooth headset buttons).
const RECORDING_MEDIA_KEY_AUTO_RELEASE_DELAY: Duration = Duration::from_millis(250);

fn is_handy_media_key(key: Key) -> bool {
    matches!(
        key,
        Key::PlayPause | Key::Stop | Key::PrevTrack | Key::NextTrack
    )
}

#[derive(Default)]
struct RecordingMediaRelease {
    pending: Option<(FrontendKeyEvent, Instant)>,
}

impl RecordingMediaRelease {
    fn observe(&mut self, key: Option<Key>, event: &FrontendKeyEvent, now: Instant) {
        if !event.is_key_down {
            // A real key-up arrived (e.g. physical keyboard): cancel any
            // synthetic release so capture finalizes only once.
            self.pending = None;
            return;
        }

        if key.is_some_and(is_handy_media_key) && !event.hotkey_string.is_empty() {
            let mut release_event = event.clone();
            release_event.is_key_down = false;
            self.pending = Some((release_event, now + RECORDING_MEDIA_KEY_AUTO_RELEASE_DELAY));
        } else {
            self.pending = None;
        }
    }

    fn poll_expired(&mut self, now: Instant) -> Option<FrontendKeyEvent> {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|(_, deadline)| now >= *deadline);
        if expired {
            self.pending.take().map(|(event, _)| event)
        } else {
            None
        }
    }
}

fn normalize_for_handy_keys(raw: &str) -> String {
    raw.split('+')
        .map(|part| {
            let lower = part.trim().to_lowercase();
            if let Some(media) =
                crate::media_key_shortcuts::normalize_media_token_for_handy_keys(&lower)
            {
                return media.to_string();
            }
            match lower.as_str() {
                "win" | "windows" | "meta" | "cmd" | "command" => "super".to_string(),
                "option" => "alt".to_string(),
                "control" => "ctrl".to_string(),
                "esc" => "escape".to_string(),
                "return" => "enter".to_string(),
                other => other.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn initialize(app: &AppHandle) -> Result<(), String> {
    if app.try_state::<HandyKeysState>().is_some() {
        return Ok(());
    }

    app.manage(HandyKeysState::new(app.clone())?);
    info!("HandyKeys backend initialized");
    Ok(())
}

pub fn validate_shortcut(raw: &str) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Ok(());
    }

    parse_hotkey(raw).map(|_| ())
}

pub fn register_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    let state = app
        .try_state::<HandyKeysState>()
        .ok_or_else(|| "HandyKeys backend is not initialized".to_string())?;
    state.register(&binding)
}

pub fn unregister_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    let state = app
        .try_state::<HandyKeysState>()
        .ok_or_else(|| "HandyKeys backend is not initialized".to_string())?;
    state.unregister(&binding)
}

pub fn is_registered(app: &AppHandle, binding_id: &str) -> bool {
    app.try_state::<HandyKeysState>()
        .map(|state| state.is_registered(binding_id))
        .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub fn start_handy_keys_recording(app: AppHandle, binding_id: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if crate::platform_shortcuts::secure_input::is_enabled_now() {
        crate::platform_shortcuts::secure_input::note_recorder_blocked(&app);
        return Err("macOS Secure Input is active. Close the password field or disable Secure Keyboard Entry before recording a shortcut.".into());
    }
    let settings = get_settings(&app);
    if !cfg!(target_os = "macos") && settings.shortcut_engine != settings::ShortcutEngine::HandyKeys {
        return Err("HandyKeys is not the configured shortcut engine".to_string());
    }

    let _ = binding_id;
    let state = app
        .try_state::<HandyKeysState>()
        .ok_or_else(|| "HandyKeys backend is not initialized".to_string())?;

    // Suspend every registered shortcut so an existing action cannot fire or
    // swallow keys while the HandyKeys recorder captures the new combination.
    crate::shortcut::suspend_all_shortcuts(&app)?;
    let result = state.start_recording(&app);
    if result.is_err() {
        crate::shortcut::resume_all_shortcuts(&app);
    }
    result
}

#[tauri::command]
#[specta::specta]
pub fn stop_handy_keys_recording(app: AppHandle) -> Result<(), String> {
    let settings = get_settings(&app);
    if !cfg!(target_os = "macos") && settings.shortcut_engine != settings::ShortcutEngine::HandyKeys {
        return Err("HandyKeys is not the configured shortcut engine".to_string());
    }

    let state = app
        .try_state::<HandyKeysState>()
        .ok_or_else(|| "HandyKeys backend is not initialized".to_string())?;
    let result = state.stop_recording();
    crate::shortcut::resume_all_shortcuts(&app);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_to_strings_returns_expected_platform_order() {
        let modifiers = handy_keys::Modifiers::CTRL
            | handy_keys::Modifiers::OPT
            | handy_keys::Modifiers::SHIFT
            | handy_keys::Modifiers::CMD
            | handy_keys::Modifiers::FN;

        #[cfg(target_os = "macos")]
        assert_eq!(
            modifiers_to_strings(modifiers),
            vec!["ctrl", "option", "shift", "command", "fn"]
        );

        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            modifiers_to_strings(modifiers),
            vec!["ctrl", "alt", "shift", "super", "fn"]
        );
    }

    #[test]
    fn normalize_for_handy_keys_maps_common_modifier_aliases() {
        assert_eq!(
            normalize_for_handy_keys("Win+Option+Control+Esc+Return"),
            "super+alt+ctrl+escape+enter"
        );
    }

    #[test]
    fn normalize_for_handy_keys_trims_and_lowercases_unknown_parts() {
        assert_eq!(normalize_for_handy_keys(" Shift + A + F13 "), "shift+a+f13");
    }

    #[test]
    fn validate_shortcut_allows_blank_strings() {
        assert!(validate_shortcut("   ").is_ok());
    }

    #[test]
    fn validate_shortcut_accepts_aliases_after_normalization() {
        assert!(validate_shortcut("Control+Esc").is_ok());
    }

    #[test]
    fn normalize_for_handy_keys_maps_media_key_aliases() {
        assert_eq!(normalize_for_handy_keys("MediaPlayPause"), "playpause");
        assert_eq!(
            normalize_for_handy_keys("Control+MediaPlayPause"),
            "ctrl+playpause"
        );
        assert_eq!(normalize_for_handy_keys("MediaStop"), "stop");
        assert_eq!(normalize_for_handy_keys("MediaTrackPrevious"), "prevtrack");
        assert_eq!(normalize_for_handy_keys("MediaTrackPrev"), "prevtrack");
        assert_eq!(normalize_for_handy_keys("MediaTrackNext"), "nexttrack");
        assert!(validate_shortcut("MediaPlayPause").is_ok());
        assert!(validate_shortcut("playpause").is_ok());
        assert!(validate_shortcut("Ctrl+MediaPlayPause").is_ok());
    }

    #[test]
    fn recording_media_release_synthesizes_keyup_only_for_down_only_media_keys() {
        let mut state = RecordingMediaRelease::default();
        let t0 = Instant::now();
        let down = FrontendKeyEvent {
            modifiers: Vec::new(),
            key: Some("playpause".into()),
            is_key_down: true,
            hotkey_string: "playpause".into(),
        };

        state.observe(Some(Key::PlayPause), &down, t0);
        assert!(state
            .poll_expired(t0 + RECORDING_MEDIA_KEY_AUTO_RELEASE_DELAY - Duration::from_millis(1))
            .is_none());

        let synthetic = state
            .poll_expired(t0 + RECORDING_MEDIA_KEY_AUTO_RELEASE_DELAY)
            .expect("down-only media key should synthesize key-up");
        assert!(!synthetic.is_key_down);
        assert_eq!(synthetic.hotkey_string, "playpause");
        assert!(state
            .poll_expired(t0 + Duration::from_secs(1))
            .is_none());
    }

    #[test]
    fn recording_media_release_cancels_when_physical_keyup_arrives_first() {
        let mut state = RecordingMediaRelease::default();
        let t0 = Instant::now();
        let down = FrontendKeyEvent {
            modifiers: Vec::new(),
            key: Some("playpause".into()),
            is_key_down: true,
            hotkey_string: "playpause".into(),
        };
        let up = FrontendKeyEvent {
            is_key_down: false,
            ..down.clone()
        };

        state.observe(Some(Key::PlayPause), &down, t0);
        state.observe(Some(Key::PlayPause), &up, t0 + Duration::from_millis(80));
        assert!(state
            .poll_expired(t0 + Duration::from_secs(1))
            .is_none());
    }

    #[test]
    fn recording_media_release_ignores_regular_keys() {
        let mut state = RecordingMediaRelease::default();
        let t0 = Instant::now();
        let down = FrontendKeyEvent {
            modifiers: vec!["ctrl".into()],
            key: Some("space".into()),
            is_key_down: true,
            hotkey_string: "ctrl+space".into(),
        };

        state.observe(Some(Key::Space), &down, t0);
        assert!(state
            .poll_expired(t0 + Duration::from_secs(1))
            .is_none());
    }

    #[test]
    fn a_new_recording_replaces_one_never_stopped() {
        let session = RecordingSession::default();
        let (stale, replaced) = session.begin().unwrap();
        assert!(!replaced);

        let (fresh, replaced) = session.begin().unwrap();
        assert!(replaced);
        assert!(!stale.load(Ordering::SeqCst), "the stale loop must exit");
        assert!(fresh.load(Ordering::SeqCst));

        session.end().unwrap();
        assert!(!fresh.load(Ordering::SeqCst));
    }
}
