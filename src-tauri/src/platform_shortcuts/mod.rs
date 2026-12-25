//! Transcribe shortcut and CLI recording lifecycle on all platforms.
//!
//! The upstream decision machine is kept in state.rs with its upstream tests.
//! This adapter retains the fork's session arbiter as the authority for resource
//! ownership, including CLI, auto-stop, profile recordings, and cancellation.

mod state;
mod busy_admission;
mod preroll;
mod shared_edit;
pub(crate) use preroll::SharedPress;
#[cfg(not(target_os = "windows"))]
pub(crate) mod tauri_backend;
#[cfg(target_os = "macos")]
pub(crate) mod secure_input;

use state::{CoordinatorState, Effect, InputEvent, ShortcutActivation, RELEASE_GRACE};
use crate::session_manager::{self, ManagedSessionState, SessionState};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use crate::cli::RecordingCommand;

/// The recording operation that a held key owns (push-to-talk, or a hold in
/// hold-or-toggle). Kept after the release, while that recording finalizes.
static HELD_OPERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn recording_is_key_held(operation_id: u64) -> bool {
    HELD_OPERATION.load(Ordering::SeqCst) == operation_id
}

fn publish_hold(runtime: &RuntimeState) {
    let Some(operation) = runtime.operation else { return };
    match runtime.machine.hold_locked() {
        Some(false) => HELD_OPERATION.store(operation, Ordering::SeqCst),
        Some(true) => {
            let _ = HELD_OPERATION.compare_exchange(operation, 0, Ordering::SeqCst, Ordering::SeqCst);
        }
        None => {}
    }
}

struct QueuedInput { event: InputEvent, received_at: Instant }
/// `Rejected` input was refused as busy on arrival. It still reports where the
/// physical key is, and controls only a recording that key is still holding.
enum Command { Shared(QueuedInput, String, bool, Option<u64>, Option<Box<SharedPress>>), Invalidate(Vec<String>, Instant), CancelPending, Wake, Input(QueuedInput), Rejected(QueuedInput), Recording(RecordingCommand), SessionChanged, Cancel }

/// The latest edges of one binding's physical key, including busy-rejected ones.
struct PhysicalKey {
    pressed_at: Instant,
    released_at: Option<Instant>,
    mode: ShortcutActivation,
    hold_threshold: Duration,
    hotkey: String,
}

fn apply_input(machine: &mut CoordinatorState, input: QueuedInput) -> Option<Effect> {
    // Fork microphone/model startup may block the executor. A quick tap must
    // remain a tap even when its release is dequeued after a long cold start.
    machine.on_input(input.event, input.received_at)
}

fn activation_mode(ptt: bool, auto: bool) -> ShortcutActivation {
    if auto { ShortcutActivation::HoldOrToggle } else if ptt { ShortcutActivation::PushToTalk } else { ShortcutActivation::Toggle }
}

fn captured_activation(settings: &crate::settings::AppSettings, profile_id: Option<&str>) -> ShortcutActivation {
    let profile = profile_id.and_then(|id| settings.transcription_profile(id));
    activation_mode(
        profile.map(|profile| profile.push_to_talk).unwrap_or(settings.push_to_talk),
        profile.map(|profile| profile.auto_shortcut_activation).unwrap_or(settings.auto_shortcut_activation),
    )
}

fn use_captured_activation(app: &AppHandle, input: &mut QueuedInput) {
    if input.event.external { return; }
    let session = app.state::<ManagedSessionState>();
    let session = session_manager::lock_session_state(&session, "shortcut captured activation");
    if let SessionState::Recording { binding_id, captured_settings, captured_profile_id, .. } = &*session {
        if binding_id == &input.event.binding_id {
            input.event.mode = captured_activation(captured_settings, captured_profile_id.as_deref());
        }
    }
}

pub(crate) struct Coordinator {
    sender: Sender<Command>,
    gate: std::sync::Mutex<shared_edit::Gate>,
}

#[cfg(target_os = "macos")]
pub(crate) fn init_macos_backend(app: &AppHandle) {
    secure_input::init(app);
    if let Err(error) = crate::shortcut_handy_keys::initialize(app) {
        log::warn!("HandyKeys unavailable on macOS; using upstream Tauri backend: {error}");
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_uses_handy_keys(app: &AppHandle) -> bool {
    app.try_state::<crate::shortcut_handy_keys::HandyKeysState>().is_some()
}

#[derive(Debug, PartialEq, Eq)]
enum Snapshot {
    Idle,
    Recording { binding: String, operation: u64 },
    Processing { operation: u64 },
}

fn ignore_busy_input(snapshot: &Snapshot, blocked: bool, queue: bool) -> bool {
    (!queue && matches!(snapshot, Snapshot::Processing { .. }))
        || (matches!(snapshot, Snapshot::Idle) && blocked)
}

/// The queue setting matters only while processing, so idle input skips the settings read.
fn queue_applies(app: &AppHandle, snapshot: &Snapshot) -> bool {
    matches!(snapshot, Snapshot::Processing { .. })
        && crate::settings::get_settings(app).queue_recording_during_processing
}

/// A start remembered while processing must not replace a failure the user
/// may still retry, nor open a recording into a Preview that is still open.
fn keep_queued_start(app: &AppHandle) -> bool {
    crate::settings::get_settings(app).queue_recording_during_processing
        && !crate::tray::has_recent_error(app)
        && !crate::managers::preview_output_mode::is_active()
}

fn input_admission() -> std::sync::MutexGuard<'static, busy_admission::InputAdmission> {
    static ADMISSION: std::sync::OnceLock<std::sync::Mutex<busy_admission::InputAdmission>> = std::sync::OnceLock::new();
    ADMISSION.get_or_init(|| std::sync::Mutex::new(busy_admission::InputAdmission::default()))
        .lock().unwrap_or_else(|error| error.into_inner())
}

fn allow_input(input: &QueuedInput, snapshot: &Snapshot, blocked: bool, queue: bool) -> bool {
    input_admission().allows(&input.event, input.received_at, ignore_busy_input(snapshot, blocked, queue))
}

/// A press can open a recording only from Idle, or from Processing when the
/// queue remembers it; other presses keep the running recording's captured mode.
fn press_may_start_for(snapshot: &Snapshot, blocked: bool, queue: bool) -> bool {
    !matches!(snapshot, Snapshot::Recording { .. }) && !ignore_busy_input(snapshot, blocked, queue)
}

pub(crate) fn press_may_start(app: &AppHandle) -> bool {
    let current = snapshot(app);
    press_may_start_for(&current, session_manager::recording_start_is_blocked(), queue_applies(app, &current))
}

struct RuntimeState {
    machine: CoordinatorState,
    operation: Option<u64>,
    processing: bool,
    keys: HashMap<String, PhysicalKey>,
    /// The tracked recording began outside the machine while its key was held.
    adopted: bool,
}

impl RuntimeState {
    fn new() -> Self {
        Self { machine: CoordinatorState::new(), operation: None, processing: false, keys: HashMap::new(), adopted: false }
    }

    /// The fork clears Processing immediately on cancellation, and late async
    /// completions are generation-checked by its arbiter. Physical keys stay put.
    fn cancel(&mut self) {
        *self = Self { keys: std::mem::take(&mut self.keys), ..Self::new() };
    }

    fn forget_shared(&mut self, ids: &[String]) {
        self.machine.discard_queued_bindings(ids);
        let mut admission = input_admission();
        for id in ids {
            self.keys.remove(id);
            admission.forget(id);
        }
    }

    /// Tracks a physical edge after the reconcile that saw it. A busy-rejected
    /// edge reaches the machine only for the adopted recording its key holds.
    fn admit(&mut self, input: &mut QueuedInput, snapshot: &Snapshot, rejected: bool, allow: impl FnOnce(&QueuedInput) -> bool) -> bool {
        let owned = !input.event.external && self.adopted && matches!(snapshot, Snapshot::Recording { binding, operation }
            if *binding == input.event.binding_id && self.operation == Some(*operation));
        self.track(input);
        owned || (!rejected && allow(input))
    }

    /// Every edge of a held key takes the activation its press was judged by.
    /// A queued start re-resolves the application profile, and a release reads
    /// the global setting, so either could otherwise switch a hold to toggle.
    fn track(&mut self, input: &mut QueuedInput) {
        let event = &mut input.event;
        if event.external { return; }
        if !event.is_pressed {
            if let Some(key) = self.keys.get_mut(&event.binding_id) {
                key.released_at.get_or_insert(input.received_at);
                (event.mode, event.hold_threshold) = (key.mode, key.hold_threshold);
            }
            return;
        }
        let (pressed_at, mode, hold_threshold) = match self.keys.get(&event.binding_id) {
            // X11 repeats a held key as release/press pairs inside the grace.
            Some(key) if key.released_at.is_none_or(|released| input.received_at.saturating_duration_since(released) < RELEASE_GRACE) =>
                (key.pressed_at, key.mode, key.hold_threshold),
            _ => (input.received_at, event.mode, event.hold_threshold),
        };
        (event.mode, event.hold_threshold) = (mode, hold_threshold);
        self.keys.insert(event.binding_id.clone(), PhysicalKey { pressed_at, released_at: None, mode,
            hold_threshold, hotkey: event.hotkey_string.clone() });
    }

    /// Seeds the machine for a recording begun outside it, such as by a Preview
    /// restart. A key released within the grace may be an X11 repeat, so that
    /// release is replayed for a following press to cancel.
    fn adopt_held_key(&mut self, binding: String, now: Instant) -> bool {
        let Some(key) = self.keys.get(&binding).filter(|key| key.mode != ShortcutActivation::Toggle
            && key.released_at.is_none_or(|released| now.saturating_duration_since(released) < RELEASE_GRACE)) else {
            self.machine.observe_recording(binding);
            return false;
        };
        self.machine.observe_held_recording(binding.clone(), key.pressed_at);
        if let Some(released_at) = key.released_at {
            self.machine.on_input(InputEvent { binding_id: binding, hotkey_string: key.hotkey.clone(), is_pressed: false,
                mode: key.mode, hold_threshold: key.hold_threshold, external: false }, released_at);
        }
        true
    }

    fn on_input(&mut self, input: QueuedInput, snapshot: &Snapshot, blocked: bool, queue: bool) -> Option<Effect> {
        // Busy presses are discarded unless the queue setting lets the machine
        // remember one for an automatic start after processing.
        // Recording releases must still pass while microphone startup owns its guard.
        if ignore_busy_input(snapshot, blocked, queue) { return None; }
        apply_input(&mut self.machine, input)
    }

    /// CLI start and stop set the outcome instead of flipping it like a toggle:
    /// while processing they first withdraw any queued start, so repeats leave
    /// one queued start or none, and the latest start wins.
    fn on_external(&mut self, action: RecordingCommand, snapshot: &Snapshot) -> Option<InputEvent> {
        if matches!(snapshot, Snapshot::Processing { .. })
            && matches!(action, RecordingCommand::Start { .. } | RecordingCommand::Stop) {
            self.machine.on_cancel(false);
        }
        external_input(action, snapshot)
    }

    /// `keep_queued` is asked only when processing drains, so a remembered
    /// start runs only if the queue still applies at that moment.
    fn reconcile(&mut self, snapshot: Snapshot, blocked: bool, keep_queued: impl FnOnce() -> bool) -> Option<Effect> {
        self.reconcile_at(snapshot, blocked, keep_queued, Instant::now())
    }

    fn reconcile_at(&mut self, snapshot: Snapshot, blocked: bool, keep_queued: impl FnOnce() -> bool, now: Instant) -> Option<Effect> {
        match snapshot {
            Snapshot::Idle if !blocked => {
                if self.operation.take().is_some() {
                    if !keep_queued() { self.machine.on_cancel(false); }
                    return self.machine.on_processing_finished();
                }
            }
            Snapshot::Recording { binding, operation } => {
                if self.operation != Some(operation) {
                    // A different owner may have been admitted by the fork's CLI
                    // or another action. Old queued edges cannot control it, but
                    // a key still held through a Preview restart still ends it.
                    self.machine = CoordinatorState::new();
                    self.adopted = self.adopt_held_key(binding, now);
                    self.operation = Some(operation);
                    self.processing = false;
                }
            }
            Snapshot::Processing { operation } => {
                if self.operation != Some(operation) {
                    self.machine = CoordinatorState::new();
                    self.operation = Some(operation);
                    self.processing = false;
                }
                if !self.processing {
                    self.machine.observe_processing();
                    self.processing = true;
                }
            }
            Snapshot::Idle => {}
        }
        None
    }
}

fn snapshot(app: &AppHandle) -> Snapshot {
    let state = app.state::<ManagedSessionState>();
    let state = session_manager::lock_session_state(&state, "shortcut coordinator");
    match &*state {
        SessionState::Idle => Snapshot::Idle,
        SessionState::Recording { binding_id, operation_id, .. } =>
            Snapshot::Recording { binding: binding_id.clone(), operation: *operation_id },
        SessionState::Processing { operation_id, .. } => Snapshot::Processing { operation: *operation_id },
    }
}

fn run_effect(app: &AppHandle, runtime: &mut RuntimeState, effect: Effect, press: Option<&SharedPress>) {
    // Once the machine acts, rejected edges must not reach it: after a failed
    // stop they could queue a start that busy admission refused.
    runtime.adopted = false;
    match effect {
        Effect::Start { binding_id, hotkey_string } => {
            let coordinator = app.state::<Coordinator>();
            let Some(_start) = coordinator.claim(&binding_id) else {
                runtime.machine.on_start_result(&binding_id, false);
                return;
            };
            // Resolve application-aware profiles when the remembered press is
            // actually admitted, rather than retaining a stale busy-time choice.
            // CLI starts ignore application profiles, so they skip the inspection.
            if let Some(press) = press {
                crate::actions::start_shared_hold(app, &binding_id, &hotkey_string, press);
            } else if let Some(action) = crate::actions::transcribe_action_for_binding(&binding_id) {
                if hotkey_string != "CLI" && hotkey_string != "CLI_POST_PROCESS" {
                    crate::actions::prepare_transcribe_settings(app, &binding_id);
                }
                action.start(app, &binding_id, &hotkey_string);
            }
            let started = match snapshot(app) {
                Snapshot::Recording { binding, operation } if binding == binding_id => {
                    runtime.operation = Some(operation);
                    runtime.processing = false;
                    true
                }
                _ => false,
            };
            runtime.machine.on_start_result(&binding_id, started);
        }
        Effect::Stop { binding_id, hotkey_string } => {
            runtime.processing = true;
            if let Snapshot::Recording { binding, operation } = snapshot(app) {
                if binding == binding_id {
                    if let Some(_guard) = session_manager::try_begin_operation_control(app, Some((&binding, operation))) {
                        if let Some(action) = crate::actions::transcribe_action_for_binding(&binding_id) {
                            if hotkey_string == "CLI_POST_PROCESS" {
                                crate::actions::force_post_process_for_next_transcription(&binding_id);
                            }
                            action.stop(app, &binding_id, &hotkey_string);
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn cancel_pending_shared(app: &AppHandle) {
    preroll::cancel();
    send(app, Command::CancelPending);
}

pub(crate) fn invalidate_shared(app: &AppHandle, affected: Vec<String>) -> Result<Option<shared_edit::Edit>, String> {
    if affected.is_empty() { return Ok(None); }
    let Some(coordinator) = app.try_state::<Coordinator>() else { return Ok(None) };
    // Cover both an already published recording and the window before a
    // claimed start publishes its session. Never wait for the executor.
    let state = app.state::<ManagedSessionState>();
    let session = state.try_lock().map_err(|_| "shared_shortcut_busy".to_string())?;
    if matches!(&*session, SessionState::Recording { binding_id, .. } if affected.contains(binding_id)) {
        return Err("shared_shortcut_busy".into());
    }
    coordinator.edit(affected).map(Some).ok_or_else(|| "shared_shortcut_busy".into())
}

const SUPPRESSED_GESTURE_TIMEOUT: Duration = Duration::from_secs(2);

struct SharedGesture {
    press: Option<Box<SharedPress>>,
    down: QueuedInput,
    toggle: String,
    release: Option<Instant>,
    dispatched: bool,
    suppressed: bool,
}

impl SharedGesture {
    // Escape can observe an idle audio manager just as the start passes
    // its last cancellation check. Only cancel that exact dispatched hold.
    fn pending_cancel_target(&self, current: &Snapshot, runtime: &RuntimeState) -> Option<u64> {
        match current {
            Snapshot::Recording { binding, operation } if self.dispatched
                && binding == &self.down.event.binding_id && runtime.operation == Some(*operation)
                && !runtime.processing => Some(*operation),
            _ => None,
        }
    }

    // Cancel/Stop are explicit boundaries even if the OS lost the release.
    // A session notification can also end a dispatched hold (e.g. auto-stop),
    // whereas a suppressed gesture stays active until key-up or its bounded
    // timeout so OS key-repeats cannot immediately re-trigger on Idle.
    // A remembered press during Processing still needs its eventual release.
    fn should_reset(&self, command: &Command, current: &Snapshot, runtime: &RuntimeState) -> bool {
        match command {
            Command::Cancel | Command::Recording(RecordingCommand::Stop) => true,
            Command::CancelPending => !self.dispatched || !matches!(current, Snapshot::Recording { .. }),
            Command::SessionChanged => self.dispatched && runtime.operation.is_some()
                && !runtime.processing && !matches!(current, Snapshot::Recording { .. }),
            _ => false,
        }
    }

    fn reset(self, runtime: &mut RuntimeState) {
        runtime.forget_shared(&[self.down.event.binding_id, self.toggle]);
    }

    fn dispatch_before_command(&mut self, command: &Command, now: Instant,
        send: impl FnMut(QueuedInput, Option<&SharedPress>)) -> bool {
        // With no repeat grace, finish a matching key-up in this command.
        // Waiting for Wake would allow a queued press or cancel to overtake it.
        if RELEASE_GRACE.is_zero() {
            if let Command::Shared(input, ..) = command {
                if !input.event.is_pressed { self.observe(input); }
            }
        }
        let finished = self.release.is_some_and(|at| now >= at + RELEASE_GRACE)
            || (self.suppressed && self.release.is_none()
                && now >= self.down.received_at + SUPPRESSED_GESTURE_TIMEOUT);
        self.dispatch_due(now, send);
        finished
    }

    fn dispatch_due(&mut self, now: Instant, mut send: impl FnMut(QueuedInput, Option<&SharedPress>)) {
        for edge in self.due(now) {
            // Keep the stream open through a tap start, but never authorize
            // that start to read the pending hold audio.
            let press = self.press.take();
            let hold = press.as_deref().filter(|_| edge.event.is_pressed
                && edge.event.binding_id == self.down.event.binding_id);
            send(edge, hold);
        }
    }

    fn observe(&mut self, input: &QueuedInput) {
        if self.down.event.binding_id != input.event.binding_id { return; }
        // A re-press before the release deadline is an X11 repeat.
        if input.event.is_pressed { self.release = None; }
        else { self.release.get_or_insert(input.received_at); }
    }

    fn deadline(&self) -> Option<Instant> {
        if let Some(at) = self.release { return Some(at + RELEASE_GRACE); }
        if self.suppressed { return Some(self.down.received_at + SUPPRESSED_GESTURE_TIMEOUT); }
        (!self.dispatched).then_some(self.down.received_at + self.down.event.hold_threshold)
    }

    fn edge(&self, toggle: bool, pressed: bool, at: Instant) -> QueuedInput {
        let event = &self.down.event;
        QueuedInput { received_at: at, event: InputEvent {
            binding_id: if toggle { self.toggle.clone() } else { event.binding_id.clone() },
            hotkey_string: event.hotkey_string.clone(), is_pressed: pressed, external: false,
            mode: if toggle { ShortcutActivation::Toggle } else { ShortcutActivation::PushToTalk },
            hold_threshold: event.hold_threshold,
        }}
    }

    fn due(&mut self, now: Instant) -> Vec<QueuedInput> {
        let mut edges = Vec::new();
        if self.suppressed || !self.deadline().is_some_and(|at| now >= at) { return edges; }
        let threshold = self.down.received_at + self.down.event.hold_threshold;
        let tap = self.release.is_some_and(|at| at < threshold);
        if !self.dispatched {
            self.dispatched = true;
            edges.push(self.edge(tap, true, self.down.received_at));
        }
        if let Some(at) = self.release { edges.push(self.edge(tap, false, at)); }
        edges
    }
}

fn deliver(app: &AppHandle, runtime: &mut RuntimeState, mut input: QueuedInput, rejected: bool, press: Option<&SharedPress>) {
    let current = snapshot(app);
    let blocked = session_manager::recording_start_is_blocked();
    let queue = queue_applies(app, &current);
    use_captured_activation(app, &mut input);
    if !runtime.admit(&mut input, &current, rejected, |input| allow_input(input, &current, blocked, queue)) { return; }
    if let Some(effect) = runtime.on_input(input, &current, blocked, queue) {
        run_effect(app, runtime, effect, press);
    }
}

static HELD_RECORDING_OPERATION: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn sync_held_recording(runtime: &RuntimeState) {
    let held_op = if !runtime.processing && runtime.machine.is_held_recording() {
        runtime.operation.unwrap_or(0)
    } else {
        0
    };
    HELD_RECORDING_OPERATION.store(held_op, std::sync::atomic::Ordering::Release);
}

/// Returns true while the given recording operation is currently held down by
/// a physical shortcut key (Push-to-Talk or an active Hold-or-Toggle hold).
pub(crate) fn is_operation_held_by_key(operation_id: u64) -> bool {
    operation_id != 0
        && HELD_RECORDING_OPERATION.load(std::sync::atomic::Ordering::Acquire) == operation_id
}

pub(crate) fn install(app: &AppHandle) {
    let (sender, receiver) = mpsc::channel();
    app.manage(Coordinator { sender, gate: Default::default() });
    let app = app.clone();
    std::thread::Builder::new().name("transcription-shortcuts".into()).spawn(move || {
        let mut runtime = RuntimeState::new();
        let mut gesture: Option<SharedGesture> = None;
        loop {
            sync_held_recording(&runtime);
            publish_hold(&runtime);
            let deadline = runtime.machine.grace_deadline().into_iter()
                .chain(gesture.as_ref().and_then(SharedGesture::deadline)).min();
            let command = if let Some(deadline) = deadline {
                match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(command) => command,
                    Err(mpsc::RecvTimeoutError::Timeout) => Command::Wake,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match receiver.recv() { Ok(command) => command, Err(_) => break }
            };
            if let Command::Invalidate(affected, finished) = &command {
                if gesture.as_ref().is_some_and(|g| affected.contains(&g.down.event.binding_id) || affected.contains(&g.toggle)) {
                    gesture = None;
                    if !matches!(snapshot(&app), Snapshot::Recording { .. }) {
                        crate::shortcut::unregister_cancel_shortcut(&app);
                    }
                }
                runtime.forget_shared(affected);
                app.state::<Coordinator>().gate.lock().unwrap_or_else(|e| e.into_inner()).drained(affected, *finished);
                continue;
            }
            let current = snapshot(&app);
            if matches!(command, Command::CancelPending) {
                if let Some(g) = &gesture {
                    if let Some(operation) = g.pending_cancel_target(&current, &runtime) {
                        if let Some(guard) = session_manager::try_begin_operation_control(
                            &app, Some((&g.down.event.binding_id, operation)),
                        ) {
                            crate::utils::cancel_current_operation_guarded(&app, &guard);
                        }
                        continue;
                    }
                }
            }
            if gesture.as_ref().is_some_and(|g| g.should_reset(&command, &current, &runtime)) {
                gesture.take().unwrap().reset(&mut runtime);
                if !matches!(current, Snapshot::Recording { .. }) {
                    crate::shortcut::unregister_cancel_shortcut(&app);
                }
            }
            if matches!(command, Command::CancelPending) { continue; }
            if matches!(command, Command::Cancel) {
                runtime.cancel();
                continue;
            }
            if let Some(effect) = runtime.reconcile(current, session_manager::recording_start_is_blocked(),
                || keep_queued_start(&app)) {
                run_effect(&app, &mut runtime, effect, None);
            }
            if let Some(g) = gesture.as_mut() {
                if !g.dispatched && matches!(snapshot(&app), Snapshot::Recording { .. }) {
                    g.suppressed = true;
                    g.press = None;
                } else if g.press.is_some() && (!matches!(snapshot(&app), Snapshot::Idle)
                    || session_manager::recording_start_is_blocked()) {
                    g.press = None;
                }
            }
            let now = match &command {
                Command::Shared(input, ..) => Some(input.received_at),
                Command::Wake => Some(Instant::now()),
                _ => None,
            };
            if let Some(now) = now {
                if runtime.machine.grace_deadline().is_some_and(|at| at <= now) {
                    if let Some(effect) = runtime.machine.on_grace_expired() {
                        run_effect(&app, &mut runtime, effect, None);
                    }
                }
                if let Some(g) = gesture.as_mut() {
                    let was_dispatched = g.dispatched;
                    let finished = g.dispatch_before_command(&command, now,
                        |edge, hold| deliver(&app, &mut runtime, edge, false, hold));
                    if !was_dispatched && g.dispatched && g.release.is_none()
                        && runtime.operation.is_none() && !runtime.processing
                        && matches!(snapshot(&app), Snapshot::Idle)
                    {
                        // A dispatched hold that failed to start a recording (e.g. mic
                        // denied or blocked admission) must release its runtime/admission
                        // state and cancel shortcut so subsequent presses are not locked out.
                        runtime.forget_shared(&[g.down.event.binding_id.clone()]);
                        crate::shortcut::unregister_cancel_shortcut(&app);
                        g.suppressed = true;
                    }
                    if finished {
                        gesture = None;
                        if !matches!(snapshot(&app), Snapshot::Recording { .. }) {
                            crate::shortcut::unregister_cancel_shortcut(&app);
                        }
                    }
                }
            }
            if let Command::Shared(input, toggle, allowed, stop_operation, press) = command {
                if gesture.as_ref().is_some_and(|g| {
                    g.suppressed && input.event.is_pressed && g.down.event.binding_id != input.event.binding_id
                }) {
                    gesture = None;
                    if !matches!(snapshot(&app), Snapshot::Recording { .. }) {
                        crate::shortcut::unregister_cancel_shortcut(&app);
                    }
                }
                if let Some(g) = gesture.as_mut() {
                    g.observe(&input);
                    continue;
                }
                if !input.event.is_pressed { continue; }
                if !app.state::<Coordinator>().gate.lock().unwrap_or_else(|e| e.into_inner())
                    .accepts_down(&input.event.binding_id, input.received_at) { continue; }
                let current = snapshot(&app);
                let stop = allowed && matches!(&current, Snapshot::Recording { binding, operation }
                    if binding == &toggle && stop_operation.is_none_or(|op| op == *operation));
                let suppressed = stop || stop_operation.is_some() || !allowed || matches!(current, Snapshot::Recording { .. })
                    || ignore_busy_input(&current, session_manager::recording_start_is_blocked(), queue_applies(&app, &current));
                let mut g = SharedGesture { down: input, toggle, release: None, suppressed, dispatched: false, press: None };
                if stop {
                    for pressed in [true, false] {
                        deliver(&app, &mut runtime, g.edge(true, pressed, g.down.received_at), false, None);
                    }
                } else if !suppressed {
                    if matches!(current, Snapshot::Idle) {
                        g.press = press;
                        if let Some(press) = &mut g.press { press.arm(&app); }
                    }
                    crate::shortcut::register_cancel_shortcut(&app);
                }
                gesture = Some(g);
                continue;
            }
            let rejected = matches!(command, Command::Rejected(_));
            let input = match command {
                Command::Input(input) | Command::Rejected(input) => Some(input),
                Command::Recording(action) => runtime.on_external(action, &snapshot(&app))
                    .map(|event| QueuedInput { event, received_at: Instant::now() }),
                _ => None,
            };
            if let Some(input) = input { deliver(&app, &mut runtime, input, rejected, None); }
        }
    }).expect("create transcription shortcut coordinator");
}

pub(crate) fn is_transcribe_binding(binding: &str) -> bool {
    binding == "transcribe" || binding.starts_with("transcribe_")
}

pub(crate) fn send_input(
    app: &AppHandle, binding: &str, source: &str, pressed: bool, ptt: bool, auto: bool,
    hold_threshold: Duration, shared: Option<(String, &crate::settings::AppSettings, Instant)>,
) {
    let mode = activation_mode(ptt, auto);
    let input = QueuedInput { received_at: Instant::now(), event: InputEvent {
        binding_id: binding.into(), hotkey_string: source.into(), is_pressed: pressed,
        mode, hold_threshold, external: false } };
    // Check arrival as well as execution: an event rejected as busy must not
    // become a fresh start just because the executor reads it after drain.
    // With the queue on, a press during processing is admitted and remembered.
    // A rejected edge is still sent so the executor knows where the key is.
    let current = snapshot(app);
    let queue = queue_applies(app, &current);
    if let Some((toggle, settings, received_at)) = shared {
        let input = QueuedInput { received_at, ..input };
        let allowed = !matches!(&current, Snapshot::Recording { binding, .. } if binding != &toggle)
            && !ignore_busy_input(&current, session_manager::recording_start_is_blocked(), queue);
        let stop_operation = match current {
            Snapshot::Recording { operation, .. } => Some(operation),
            _ => None,
        };
        let press = (pressed && allowed && matches!(current, Snapshot::Idle))
            .then(|| Box::new(SharedPress::new(settings, binding, &toggle)));
        send(app, Command::Shared(input, toggle, allowed, stop_operation, press));
        return;
    }
    let allowed = allow_input(&input, &current, session_manager::recording_start_is_blocked(), queue);
    send(app, if allowed { Command::Input(input) } else { Command::Rejected(input) });
}

fn external_input(action: RecordingCommand, snapshot: &Snapshot) -> Option<InputEvent> {
    let should_toggle = match action {
        RecordingCommand::Toggle { .. } => true,
        RecordingCommand::Start { .. } => !matches!(snapshot, Snapshot::Recording { .. }),
        RecordingCommand::Stop => matches!(snapshot, Snapshot::Recording { .. }),
        RecordingCommand::Cancel => false,
    };
    if !should_toggle { return None; }
    let binding = match snapshot {
        Snapshot::Recording { binding, .. } if is_transcribe_binding(binding) => binding.as_str(),
        Snapshot::Recording { .. } => return None,
        _ => "transcribe",
    };
    let post_process = matches!(action, RecordingCommand::Start { post_process: true }
        | RecordingCommand::Toggle { post_process: true });
    Some(InputEvent { binding_id: binding.into(), hotkey_string: if post_process { "CLI_POST_PROCESS" } else { "CLI" }.into(),
        is_pressed: true, mode: ShortcutActivation::Toggle, hold_threshold: Duration::ZERO, external: true })
}

pub(crate) fn send_recording(app: &AppHandle, action: RecordingCommand) {
    let current = snapshot(app);
    if action != RecordingCommand::Cancel
        && ignore_busy_input(&current, session_manager::recording_start_is_blocked(), queue_applies(app, &current)) { return; }
    send(app, Command::Recording(action));
}

pub(crate) fn notify_session_changed(app: &AppHandle) { send(app, Command::SessionChanged); }
pub(crate) fn notify_cancel(app: &AppHandle) {
    preroll::cancel();
    send(app, Command::Cancel);
}

fn send(app: &AppHandle, command: Command) {
    if let Some(coordinator) = app.try_state::<Coordinator>() {
        if coordinator.sender.send(command).is_err() { log::error!("Transcription shortcut coordinator stopped"); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_presses_that_can_start_resolve_an_application_profile() {
        let recording = Snapshot::Recording { binding: "transcribe".into(), operation: 1 };
        let processing = Snapshot::Processing { operation: 1 };
        assert!(press_may_start_for(&Snapshot::Idle, false, false));
        assert!(!press_may_start_for(&Snapshot::Idle, true, false));
        assert!(!press_may_start_for(&recording, false, true));
        assert!(!press_may_start_for(&processing, false, false));
        assert!(press_may_start_for(&processing, false, true));
    }

    #[test]
    fn queued_start_waits_for_the_fork_completion_guard() {
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        runtime.machine.on_input(InputEvent { binding_id: "transcribe_profile".into(), hotkey_string: "test".into(),
            is_pressed: true, mode: ShortcutActivation::Toggle, hold_threshold: Duration::ZERO, external: false }, Instant::now());
        assert!(runtime.reconcile(Snapshot::Idle, true, || true).is_none());
        assert!(matches!(runtime.reconcile(Snapshot::Idle, false, || true), Some(Effect::Start { binding_id, .. }) if binding_id == "transcribe_profile"));
    }

    #[test]
    fn busy_presses_never_start_after_processing_drains() {
        for mode in [ShortcutActivation::Toggle, ShortcutActivation::PushToTalk, ShortcutActivation::HoldOrToggle] {
            for external in [false, true] {
                let mut runtime = RuntimeState::new();
                runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || false);
                let input = |pressed| QueuedInput { received_at: Instant::now(), event: InputEvent {
                    binding_id: "transcribe_work".into(), hotkey_string: "test".into(),
                    is_pressed: pressed, mode, hold_threshold: Duration::from_millis(300), external } };
                assert!(runtime.on_input(input(true), &Snapshot::Processing { operation: 7 }, false, false).is_none());
                assert!(runtime.on_input(input(false), &Snapshot::Processing { operation: 7 }, false, false).is_none());
                assert!(runtime.machine.grace_deadline().is_none());
                assert!(runtime.reconcile(Snapshot::Idle, false, || false).is_none(), "busy input must not queue a start");
                assert!(matches!(runtime.on_input(input(true), &Snapshot::Idle, false, false), Some(Effect::Start { .. })),
                    "a new press after processing must still start");
            }
        }
    }

    #[test]
    fn queued_press_starts_after_processing_only_while_the_queue_still_applies() {
        let processing = Snapshot::Processing { operation: 7 };
        let input = || QueuedInput { received_at: Instant::now(), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: true,
            mode: ShortcutActivation::Toggle, hold_threshold: Duration::ZERO, external: false } };
        for keep in [true, false] {
            let mut runtime = RuntimeState::new();
            runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || false);
            assert!(runtime.on_input(input(), &processing, false, true).is_none());
            let drained = runtime.reconcile(Snapshot::Idle, false, || keep);
            assert_eq!(matches!(drained, Some(Effect::Start { ref binding_id, .. }) if binding_id == "transcribe_work"), keep,
                "an error, an open Preview or a disabled setting at drain must drop the queued start");
        }
    }

    #[test]
    fn queued_external_toggles_keep_parity() {
        let processing = Snapshot::Processing { operation: 7 };
        let toggle = || QueuedInput { received_at: Instant::now(),
            event: external_input(RecordingCommand::Toggle { post_process: false }, &Snapshot::Processing { operation: 7 }).unwrap() };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(runtime.on_input(toggle(), &processing, false, true).is_none());
        assert!(runtime.on_input(toggle(), &processing, false, true).is_none());
        assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none(), "a second toggle withdraws the queued start");
    }

    #[test]
    fn completion_guard_does_not_remember_a_new_press() {
        for queue in [false, true] {
            let mut runtime = RuntimeState::new();
            runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
            assert!(runtime.reconcile(Snapshot::Idle, true, || true).is_none());
            let input = QueuedInput { received_at: Instant::now(), event: InputEvent {
                binding_id: "transcribe".into(), hotkey_string: "test".into(), is_pressed: true,
                mode: ShortcutActivation::Toggle, hold_threshold: Duration::ZERO, external: false } };
            assert!(runtime.on_input(input, &Snapshot::Idle, true, queue).is_none());
            assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none());
        }
    }

    #[test]
    fn busy_admission_keeps_recording_releases_and_late_releases_safe() {
        let recording = Snapshot::Recording { binding: "transcribe".into(), operation: 8 };
        assert!(ignore_busy_input(&Snapshot::Processing { operation: 7 }, false, false));
        assert!(!ignore_busy_input(&Snapshot::Processing { operation: 7 }, false, true));
        assert!(ignore_busy_input(&Snapshot::Idle, true, false));
        assert!(ignore_busy_input(&Snapshot::Idle, true, true));
        assert!(!ignore_busy_input(&Snapshot::Idle, false, false));
        assert!(!ignore_busy_input(&recording, true, false), "startup guard must not swallow an accepted key-up");

        let input = |pressed| QueuedInput { received_at: Instant::now(), event: InputEvent {
            binding_id: "transcribe".into(), hotkey_string: "test".into(), is_pressed: pressed,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::ZERO, external: false } };
        let mut accepted = RuntimeState::new();
        assert!(matches!(accepted.on_input(input(true), &Snapshot::Idle, false, false), Some(Effect::Start { .. })));
        let release = input(false);
        let at = release.received_at;
        let effect = accepted.on_input(release, &recording, true, false);
        assert!(matches!(accepted.machine.check_release(effect, at), Some(Effect::Stop { .. })),
            "a valid recording must stop on release even while startup owns its guard");

        let mut runtime = RuntimeState::new();
        runtime.reconcile(recording, true, || true);
        let release = QueuedInput { received_at: Instant::now(), event: InputEvent {
            binding_id: "transcribe".into(), hotkey_string: "test".into(), is_pressed: false,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::ZERO, external: false } };
        assert!(runtime.on_input(release, &Snapshot::Recording { binding: "transcribe".into(), operation: 8 }, true, false).is_none());
        assert!(runtime.machine.on_grace_expired().is_none(), "an ignored old press cannot stop a separately started recording");
    }

    #[test]
    fn new_operation_discards_an_older_queued_start() {
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        runtime.machine.on_input(InputEvent { binding_id: "transcribe_old".into(), hotkey_string: "test".into(),
            is_pressed: true, mode: ShortcutActivation::Toggle, hold_threshold: Duration::ZERO, external: false }, Instant::now());
        runtime.reconcile(Snapshot::Recording { binding: "transcribe_new".into(), operation: 8 }, false, || true);
        runtime.reconcile(Snapshot::Processing { operation: 8 }, false, || true);
        assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none());
    }

    #[test]
    fn external_start_is_idempotent_and_stop_targets_the_active_profile() {
        let active = Snapshot::Recording { binding: "transcribe_work".into(), operation: 4 };
        assert!(external_input(RecordingCommand::Start { post_process: false }, &active).is_none());
        assert_eq!(external_input(RecordingCommand::Stop, &active).unwrap().binding_id, "transcribe_work");
        assert!(external_input(RecordingCommand::Stop, &Snapshot::Idle).is_none());
        let stop = external_input(RecordingCommand::Toggle { post_process: true }, &active).unwrap();
        assert_eq!((stop.binding_id.as_str(), stop.hotkey_string.as_str()), ("transcribe_work", "CLI_POST_PROCESS"));
        assert_eq!(external_input(RecordingCommand::Start { post_process: false }, &Snapshot::Idle).unwrap().binding_id, "transcribe");
        let processing = Snapshot::Processing { operation: 7 };
        assert_eq!(external_input(RecordingCommand::Start { post_process: false }, &processing).unwrap().binding_id, "transcribe");
        assert!(external_input(RecordingCommand::Stop, &processing).is_none());
    }

    #[test]
    fn cold_start_delay_does_not_turn_a_queued_tap_into_a_hold() {
        let mut machine = CoordinatorState::new();
        let pressed_at = Instant::now();
        let input = |pressed, received_at| QueuedInput { received_at, event: InputEvent {
            binding_id: "transcribe".into(), hotkey_string: "test".into(), is_pressed: pressed,
            mode: ShortcutActivation::HoldOrToggle, hold_threshold: Duration::from_millis(300), external: false } };
        assert!(matches!(apply_input(&mut machine, input(true, pressed_at)), Some(Effect::Start { .. })));
        let release = input(false, pressed_at + Duration::from_millis(50));
        // This represents blocking startup after the OS already delivered the release.
        std::thread::sleep(Duration::from_millis(350));
        assert!(apply_input(&mut machine, release).is_none());
        assert!(machine.on_grace_expired().is_none(), "a short physical tap must lock recording on");
        assert!(matches!(apply_input(&mut machine, input(true, Instant::now())), Some(Effect::Stop { .. })));
    }

    #[test]
    fn automatic_profile_activation_is_kept_for_the_matching_recording() {
        let mut captured = crate::settings::get_default_settings();
        captured.push_to_talk = false;
        captured.auto_shortcut_activation = false;
        captured.transcription_profiles.push(serde_json::from_value(serde_json::json!({
            "id": "profile_work", "name": "Work", "language": "auto", "translate_to_english": false,
            "push_to_talk": true, "auto_shortcut_activation": true,
        })).unwrap());
        assert_eq!(captured_activation(&captured, Some("profile_work")), ShortcutActivation::HoldOrToggle);
        assert_eq!(captured_activation(&captured, None), ShortcutActivation::Toggle);
    }

    #[test]
    fn queued_ptt_tap_during_processing_starts_nothing_after_the_drain() {
        let processing = Snapshot::Processing { operation: 7 };
        let base = Instant::now();
        let input = |pressed, offset_ms| QueuedInput { received_at: base + Duration::from_millis(offset_ms), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: pressed,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::from_millis(300), external: false } };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(runtime.on_input(input(true, 0), &processing, false, true).is_none());
        let effect = runtime.on_input(input(false, 40), &processing, false, true);
        assert!(runtime.machine.check_release(effect, base + ms(40)).is_none());
        assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none(), "a push-to-talk tap that ended while busy has nothing left to start");
    }

    #[test]
    fn queued_ptt_press_still_held_at_the_drain_starts_that_binding() {
        let processing = Snapshot::Processing { operation: 7 };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        let press = QueuedInput { received_at: Instant::now(), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: true,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::from_millis(300), external: false } };
        assert!(runtime.on_input(press, &processing, false, true).is_none());
        assert_eq!(runtime.reconcile(Snapshot::Idle, false, || true),
            Some(Effect::Start { binding_id: "transcribe_work".into(), hotkey_string: "test".into() }),
            "a key held through the drain must start recording");
    }

    #[test]
    fn queued_hold_or_toggle_tap_during_processing_starts_after_the_drain() {
        let processing = Snapshot::Processing { operation: 7 };
        let base = Instant::now();
        let input = |pressed, offset_ms| QueuedInput { received_at: base + Duration::from_millis(offset_ms), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: pressed,
            mode: ShortcutActivation::HoldOrToggle, hold_threshold: Duration::from_millis(300), external: false } };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(runtime.on_input(input(true, 0), &processing, false, true).is_none());
        assert!(runtime.on_input(input(false, 100), &processing, false, true).is_none());
        assert!(runtime.machine.on_grace_expired().is_none());
        assert!(matches!(runtime.reconcile(Snapshot::Idle, false, || true), Some(Effect::Start { binding_id, .. }) if binding_id == "transcribe_work"),
            "a tap shorter than the hold threshold queues a start");
    }

    #[test]
    fn dropped_queued_start_leaves_no_stale_release_behind() {
        let processing = Snapshot::Processing { operation: 7 };
        let base = Instant::now();
        let input = |pressed, offset_ms| QueuedInput { received_at: base + Duration::from_millis(offset_ms), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: pressed,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::from_millis(300), external: false } };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(runtime.on_input(input(true, 0), &processing, false, true).is_none());
        assert!(runtime.on_input(input(false, 40), &processing, false, true).is_none());
        assert_eq!(runtime.machine.grace_deadline().is_some(), !cfg!(target_os = "windows"));
        assert!(runtime.reconcile(Snapshot::Idle, false, || false).is_none(), "the queued start is dropped at the drain");
        assert!(runtime.machine.grace_deadline().is_none(), "dropping the queued start also drops its deferred release");
        assert!(matches!(runtime.on_input(input(true, 2000), &Snapshot::Idle, false, true), Some(Effect::Start { .. })));
        assert!(runtime.machine.on_grace_expired().is_none(), "an old release must not stop the next recording");
    }

    #[test]
    fn keep_queued_is_asked_only_when_processing_drains() {
        let calls = std::cell::Cell::new(0);
        let keep = || { calls.set(calls.get() + 1); true };
        let mut runtime = RuntimeState::new();
        assert!(runtime.reconcile(Snapshot::Idle, false, keep).is_none());
        runtime.reconcile(Snapshot::Recording { binding: "transcribe".into(), operation: 6 }, false, keep);
        runtime.reconcile(Snapshot::Idle, true, keep);
        runtime.reconcile(Snapshot::Processing { operation: 6 }, false, keep);
        runtime.reconcile(Snapshot::Processing { operation: 6 }, false, keep);
        runtime.reconcile(Snapshot::Idle, true, keep);
        assert_eq!(calls.get(), 0, "settings must not be read before processing drains, or while the completion guard blocks");
        assert!(runtime.reconcile(Snapshot::Idle, false, keep).is_none());
        assert_eq!(calls.get(), 1, "the real drain asks exactly once");
        assert!(runtime.reconcile(Snapshot::Idle, false, keep).is_none());
        assert_eq!(calls.get(), 1, "an idle session with no tracked operation never asks");
    }

    #[test]
    fn queued_external_toggle_during_processing_starts_after_the_drain_with_its_hotkey() {
        let processing = Snapshot::Processing { operation: 7 };
        for (post_process, hotkey) in [(false, "CLI"), (true, "CLI_POST_PROCESS")] {
            let toggle = QueuedInput { received_at: Instant::now(),
                event: external_input(RecordingCommand::Toggle { post_process }, &processing).unwrap() };
            let mut runtime = RuntimeState::new();
            runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
            assert!(runtime.on_input(toggle, &processing, false, true).is_none());
            assert_eq!(runtime.reconcile(Snapshot::Idle, false, || true),
                Some(Effect::Start { binding_id: "transcribe".into(), hotkey_string: hotkey.into() }),
                "the remembered CLI press must start the default binding and keep its post-process marker");
        }
    }

    #[test]
    fn external_input_never_controls_a_non_transcribe_recording() {
        for binding in ["voice_command", "send_to_extension"] {
            let active = Snapshot::Recording { binding: binding.into(), operation: 4 };
            assert!(external_input(RecordingCommand::Stop, &active).is_none(), "{binding} is owned by its own action");
            assert!(external_input(RecordingCommand::Toggle { post_process: false }, &active).is_none());
            assert!(external_input(RecordingCommand::Toggle { post_process: true }, &active).is_none());
        }
    }

    /// Mirrors the executor with the queue setting on.
    fn send_cli(runtime: &mut RuntimeState, action: RecordingCommand, snapshot: &Snapshot) -> Option<Effect> {
        let event = runtime.on_external(action, snapshot)?;
        runtime.on_input(QueuedInput { event, received_at: Instant::now() }, snapshot, false, true)
    }

    fn busy_press(mode: ShortcutActivation) -> QueuedInput {
        QueuedInput { received_at: Instant::now(), event: InputEvent {
            binding_id: "transcribe_work".into(), hotkey_string: "test".into(), is_pressed: true,
            mode, hold_threshold: Duration::from_millis(300), external: false } }
    }

    fn shared_down() -> SharedGesture {
        SharedGesture {
            down: busy_press(ShortcutActivation::PushToTalk), toggle: "transcribe_default".into(),
            press: None, release: None, suppressed: false, dispatched: false,
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn shared_key_up_finishes_in_the_same_command_even_when_suppressed() {
        for (elapsed, dispatched, suppressed) in [(299, false, false), (300, false, false),
            (301, true, false), (100, false, true)] {
            let mut gesture = shared_down();
            let end = gesture.down.received_at + ms(elapsed);
            let mut machine = CoordinatorState::new();
            gesture.suppressed = suppressed;
            if dispatched {
                gesture.dispatch_due(gesture.deadline().unwrap(), |edge, _| {
                    assert!(matches!(apply_input(&mut machine, edge), Some(Effect::Start { .. })));
                });
            }
            let command = Command::Shared(gesture.edge(false, false, end), gesture.toggle.clone(), true, None, None);
            let mut effects = Vec::new();
            assert!(gesture.dispatch_before_command(&command, end, |edge, _| {
                effects.extend(apply_input(&mut machine, edge));
            }));
            assert!(machine.grace_deadline().is_none());
            if suppressed {
                assert!(effects.is_empty());
            } else if elapsed < 300 {
                assert!(matches!(&effects[..], [Effect::Start { binding_id, .. }] if binding_id == &gesture.toggle));
            } else {
                assert!(matches!(effects.pop(), Some(Effect::Stop { binding_id, .. }) if binding_id == gesture.down.event.binding_id));
                assert_eq!(effects.len(), if dispatched { 0 } else { 1 });
            }
        }
    }

    #[test]
    fn shared_hold_without_release_lasts_until_cancel_stop_or_session_end() {
        for command in [Command::Cancel, Command::Recording(RecordingCommand::Stop), Command::SessionChanged] {
            let mut gesture = shared_down();
            let mut runtime = RuntimeState::new();
            let start = gesture.deadline().unwrap();
            gesture.dispatch_due(start, |mut edge, _| {
                runtime.track(&mut edge);
                assert!(matches!(runtime.on_input(edge, &Snapshot::Idle, false, false), Some(Effect::Start { .. })));
            });
            runtime.operation = Some(7);
            let binding = gesture.down.event.binding_id.clone();
            let active = Snapshot::Recording { binding: binding.clone(), operation: 7 };
            let later = start + Duration::from_secs(86_400);
            assert_eq!(gesture.pending_cancel_target(&active, &runtime), Some(7));
            assert_eq!(gesture.pending_cancel_target(&Snapshot::Recording {
                binding: binding.clone(), operation: 8,
            }, &runtime), None);
            assert_eq!(gesture.pending_cancel_target(&Snapshot::Recording {
                binding: gesture.toggle.clone(), operation: 7,
            }, &runtime), None);
            assert!(gesture.deadline().is_none());
            assert!(gesture.due(later).is_empty());
            assert!(!gesture.should_reset(&Command::SessionChanged, &active, &runtime));
            let current = if matches!(command, Command::Recording(_)) { &active } else { &Snapshot::Idle };
            assert!(gesture.should_reset(&command, current, &runtime));
            gesture.reset(&mut runtime);
            assert!(!runtime.keys.contains_key(&binding));
            match command {
                Command::Cancel => runtime.cancel(),
                Command::Recording(action) => {
                    assert!(matches!(send_cli(&mut runtime, action, current), Some(Effect::Stop { .. })));
                }
                _ => {}
            }
            assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none());
            let mut next = shared_down();
            next.down.received_at = later;
            next.release = Some(later + Duration::from_millis(50));
            let tap = next.due(next.deadline().unwrap()).remove(0);
            assert_eq!(runtime.on_input(tap, &Snapshot::Idle, false, false), Some(Effect::Start {
                binding_id: next.toggle, hotkey_string: "test".into(),
            }));
        }
    }

    #[test]
    fn cancelling_a_shared_press_before_start_clears_its_queue_without_release() {
        for queued in [false, true] {
            let mut gesture = shared_down();
            let mut runtime = RuntimeState::new();
            let current = if queued {
                let processing = Snapshot::Processing { operation: 7 };
                runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
                gesture.dispatch_due(gesture.deadline().unwrap(), |mut edge, _| {
                    runtime.track(&mut edge);
                    assert!(runtime.on_input(edge, &processing, false, true).is_none());
                });
                assert!(!gesture.should_reset(&Command::SessionChanged, &Snapshot::Idle, &runtime));
                processing
            } else { Snapshot::Idle };
            assert!(gesture.should_reset(&Command::CancelPending, &current, &runtime));
            gesture.reset(&mut runtime);
            assert!(runtime.keys.is_empty());
            assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none());
        }
    }

    #[test]
    fn shared_timer_or_processing_drain_cannot_start_during_reassignment() {
        let (sender, rx) = mpsc::channel();
        let coordinator = Coordinator { sender, gate: Default::default() };
        for queued in [false, true] {
            let mut gesture = shared_down();
            let mut runtime = RuntimeState::new();
            let current = if queued {
                runtime.reconcile(Snapshot::Processing { operation: 1 }, false, || true);
                Snapshot::Processing { operation: 1 }
            } else { Snapshot::Idle };
            let ids = vec![gesture.down.event.binding_id.clone(), gesture.toggle.clone()];
            let mut edit = (!queued).then(|| coordinator.edit(ids.clone()).unwrap());
            let mut effect = None;
            gesture.dispatch_due(gesture.deadline().unwrap(), |edge, _| {
                effect = runtime.on_input(edge, &current, false, true);
            });
            if queued {
                assert!(effect.is_none());
                edit = Some(coordinator.edit(ids).unwrap());
                effect = runtime.reconcile(Snapshot::Idle, false, || true);
            }
            let Some(Effect::Start { binding_id, .. }) = effect else { panic!() };
            assert!(coordinator.claim(&binding_id).is_none());
            drop(edit);
            assert!(coordinator.claim(&binding_id).is_none());
            let Command::Invalidate(ids, at) = rx.try_recv().unwrap() else { panic!() };
            coordinator.gate.lock().unwrap().drained(&ids, at);
        }
    }

    #[test]
    fn repeated_external_start_during_processing_queues_one_start_and_the_latest_wins() {
        let processing = Snapshot::Processing { operation: 7 };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(runtime.on_input(busy_press(ShortcutActivation::Toggle), &processing, false, true).is_none());
        for post_process in [true, true, false] {
            assert!(send_cli(&mut runtime, RecordingCommand::Start { post_process }, &processing).is_none());
        }
        assert_eq!(runtime.reconcile(Snapshot::Idle, false, || true),
            Some(Effect::Start { binding_id: "transcribe".into(), hotkey_string: "CLI".into() }),
            "unlike toggles, repeated starts must not cancel each other");
    }

    #[test]
    fn external_stop_during_processing_withdraws_any_queued_start() {
        let processing = Snapshot::Processing { operation: 7 };
        for queued in ["cli start", "cli toggle", "toggle key", "held push-to-talk key"] {
            let mut runtime = RuntimeState::new();
            runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
            match queued {
                "cli start" => assert!(send_cli(&mut runtime, RecordingCommand::Start { post_process: true }, &processing).is_none()),
                "cli toggle" => assert!(send_cli(&mut runtime, RecordingCommand::Toggle { post_process: false }, &processing).is_none()),
                "toggle key" => assert!(runtime.on_input(busy_press(ShortcutActivation::Toggle), &processing, false, true).is_none()),
                _ => assert!(runtime.on_input(busy_press(ShortcutActivation::PushToTalk), &processing, false, true).is_none()),
            }
            assert!(send_cli(&mut runtime, RecordingCommand::Stop, &processing).is_none());
            assert!(send_cli(&mut runtime, RecordingCommand::Stop, &processing).is_none());
            assert!(runtime.reconcile(Snapshot::Idle, false, || true).is_none(), "stop must withdraw the queued {queued}");
        }
    }

    #[test]
    fn external_start_after_a_queued_toggle_still_starts_once() {
        let processing = Snapshot::Processing { operation: 7 };
        let mut runtime = RuntimeState::new();
        runtime.reconcile(Snapshot::Processing { operation: 7 }, false, || true);
        assert!(send_cli(&mut runtime, RecordingCommand::Toggle { post_process: false }, &processing).is_none());
        assert!(send_cli(&mut runtime, RecordingCommand::Start { post_process: true }, &processing).is_none());
        assert_eq!(runtime.reconcile(Snapshot::Idle, false, || true),
            Some(Effect::Start { binding_id: "transcribe".into(), hotkey_string: "CLI_POST_PROCESS".into() }),
            "a start must not withdraw a toggle that already queued one");
    }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    fn recording(operation: u64) -> Snapshot { Snapshot::Recording { binding: "transcribe".into(), operation } }

    fn key(pressed: bool, mode: ShortcutActivation, received_at: Instant) -> QueuedInput {
        QueuedInput { received_at, event: InputEvent { binding_id: "transcribe".into(), hotkey_string: "ctrl+space".into(),
            is_pressed: pressed, mode, hold_threshold: ms(300), external: false } }
    }

    /// Mirrors the executor after its reconcile, with the queue setting on;
    /// `rejected` edges were refused as busy on arrival.
    fn send_key(runtime: &mut RuntimeState, mut input: QueuedInput, snapshot: &Snapshot, rejected: bool) -> Option<Effect> {
        if !runtime.admit(&mut input, snapshot, rejected, |_| true) { return None; }
        runtime.on_input(input, snapshot, false, true)
    }

    /// The key starts recording 1 through the machine, as `run_effect` records it.
    fn start_held(mode: ShortcutActivation, base: Instant) -> RuntimeState {
        let mut runtime = RuntimeState::new();
        assert!(matches!(send_key(&mut runtime, key(true, mode, base), &Snapshot::Idle, false), Some(Effect::Start { .. })));
        runtime.operation = Some(1);
        runtime
    }

    fn stop() -> Option<Effect> { Some(Effect::Stop { binding_id: "transcribe".into(), hotkey_string: "ctrl+space".into() }) }

    #[test]
    fn push_to_talk_release_stops_a_recording_restarted_by_preview() {
        for between in [Some(Snapshot::Processing { operation: 1 }), Some(Snapshot::Idle), None] {
            let base = Instant::now();
            let mut runtime = start_held(ShortcutActivation::PushToTalk, base);
            if let Some(between) = between { assert!(runtime.reconcile_at(between, false, || true, base + ms(400)).is_none()); }
            assert!(runtime.reconcile_at(recording(2), false, || true, base + ms(500)).is_none());
            let effect = send_key(&mut runtime, key(false, ShortcutActivation::PushToTalk, base + ms(800)), &recording(2), false);
            assert_eq!(runtime.machine.check_release(effect, base + ms(800)), stop(), "the held key must still end the restarted recording");
        }
    }

    #[test]
    fn hold_or_toggle_uses_the_threshold_captured_on_key_down() {
        let mode = ShortcutActivation::HoldOrToggle;
        let base = Instant::now();
        for elapsed in [174, 175, 176] {
            let mut runtime = RuntimeState::new();
            let mut press = key(true, mode, base);
            press.event.hold_threshold = ms(175);
            assert!(matches!(send_key(&mut runtime, press, &Snapshot::Idle, false), Some(Effect::Start { .. })));
            // The release carries the default 300 ms, as after a settings change.
            let at = base + ms(elapsed);
            let effect = send_key(&mut runtime, key(false, mode, at), &recording(1), false);
            assert_eq!(runtime.machine.check_release(effect, at), if elapsed < 175 { None } else { stop() });
        }
    }

    #[test]
    fn hold_or_toggle_restart_measures_the_hold_from_the_original_press() {
        let mode = ShortcutActivation::HoldOrToggle;
        let base = Instant::now();
        let mut held = start_held(mode, base);
        held.reconcile_at(recording(2), false, || true, base + ms(100));
        let effect = send_key(&mut held, key(false, mode, base + ms(400)), &recording(2), false);
        assert_eq!(held.machine.check_release(effect, base + ms(400)), stop(), "a 400 ms hold across the restart is a hold");

        let mut tapped = start_held(mode, base);
        tapped.reconcile_at(recording(2), false, || true, base + ms(100));
        assert!(send_key(&mut tapped, key(false, mode, base + ms(200)), &recording(2), false).is_none());
        assert!(tapped.machine.on_grace_expired().is_none(), "a 200 ms tap locks the restarted recording on");
        assert_eq!(send_key(&mut tapped, key(true, mode, base + ms(1000)), &recording(2), false), stop());
    }

    #[test]
    fn release_queued_behind_the_restart_still_stops_it() {
        let base = Instant::now();
        let mut runtime = start_held(ShortcutActivation::PushToTalk, base);
        runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base + ms(300));
        runtime.reconcile_at(recording(2), false, || true, base + ms(400));
        // Rejected on arrival while processing, but dequeued after the restart.
        let effect = send_key(&mut runtime, key(false, ShortcutActivation::PushToTalk, base + ms(350)), &recording(2), true);
        assert_eq!(runtime.machine.check_release(effect, base + ms(350)), stop());
    }

    #[test]
    fn release_seen_before_the_restart_leaves_it_locked_until_the_next_press() {
        let base = Instant::now();
        let mut runtime = start_held(ShortcutActivation::PushToTalk, base);
        let processing = Snapshot::Processing { operation: 1 };
        runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base + ms(100));
        assert!(send_key(&mut runtime, key(false, ShortcutActivation::PushToTalk, base + ms(150)), &processing, true).is_none());
        let restart = if cfg!(target_os = "windows") { ms(151) } else { ms(300) };
        runtime.reconcile_at(recording(2), false, || true, base + restart);
        assert!(!runtime.adopted && runtime.machine.grace_deadline().is_none());
        assert!(!runtime.admit(&mut key(false, ShortcutActivation::PushToTalk, base + ms(400)), &recording(2), true, |_| true),
            "a rejected edge must not control a recording its key no longer holds");
        assert_eq!(send_key(&mut runtime, key(true, ShortcutActivation::PushToTalk, base + ms(1000)), &recording(2), false), stop());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn x11_repeats_around_a_restart_do_not_stop_it() {
        let ptt = ShortcutActivation::PushToTalk;
        let base = Instant::now();
        let mut runtime = start_held(ptt, base);
        let processing = Snapshot::Processing { operation: 1 };
        runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base + ms(250));
        assert!(send_key(&mut runtime, key(false, ptt, base + ms(300)), &processing, true).is_none());
        assert!(send_key(&mut runtime, key(true, ptt, base + ms(305)), &processing, true).is_none());
        runtime.reconcile_at(recording(2), false, || true, base + ms(400));
        assert!(send_key(&mut runtime, key(false, ptt, base + ms(450)), &recording(2), true).is_none());
        assert!(send_key(&mut runtime, key(true, ptt, base + ms(455)), &recording(2), true).is_none());
        assert!(runtime.machine.grace_deadline().is_none(), "the repeat press cancels its synthetic release");
        assert!(send_key(&mut runtime, key(false, ptt, base + ms(900)), &recording(2), true).is_none());
        assert_eq!(runtime.machine.on_grace_expired(), stop(), "the real release, still rejected on arrival, ends it");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn release_just_before_the_restart_is_replayed_for_a_repeat_to_cancel() {
        let ptt = ShortcutActivation::PushToTalk;
        let processing = Snapshot::Processing { operation: 1 };
        for repeat in [true, false] {
            let base = Instant::now();
            let mut runtime = start_held(ptt, base);
            runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base + ms(250));
            assert!(send_key(&mut runtime, key(false, ptt, base + ms(390)), &processing, true).is_none());
            runtime.reconcile_at(recording(2), false, || true, base + ms(400));
            assert_eq!(runtime.machine.grace_deadline(), Some(base + ms(440)));
            if !repeat {
                assert_eq!(runtime.machine.on_grace_expired(), stop(), "a real release just before the restart ends it");
                continue;
            }
            assert!(send_key(&mut runtime, key(true, ptt, base + ms(405)), &recording(2), true).is_none());
            assert!(runtime.machine.grace_deadline().is_none(), "an X11 repeat split by the restart keeps the hold");
            assert!(send_key(&mut runtime, key(false, ptt, base + ms(900)), &recording(2), false).is_none());
            assert_eq!(runtime.machine.on_grace_expired(), stop());
        }
    }

    #[test]
    fn restart_is_adopted_only_for_a_held_key_of_its_binding_outside_toggle() {
        let base = Instant::now();
        let mut toggle = start_held(ShortcutActivation::Toggle, base);
        toggle.reconcile_at(recording(2), false, || true, base + ms(400));
        assert!(!toggle.adopted);
        assert!(send_key(&mut toggle, key(false, ShortcutActivation::Toggle, base + ms(600)), &recording(2), false).is_none());
        assert!(toggle.machine.grace_deadline().is_none(), "toggle ignores the release");
        assert_eq!(send_key(&mut toggle, key(true, ShortcutActivation::Toggle, base + ms(900)), &recording(2), false), stop());

        let mut other = RuntimeState::new();
        other.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base);
        let work = |pressed, at| QueuedInput { received_at: at,
            event: InputEvent { binding_id: "transcribe_work".into(), ..key(pressed, ShortcutActivation::PushToTalk, at).event } };
        assert!(send_key(&mut other, work(true, base + ms(10)), &Snapshot::Processing { operation: 1 }, true).is_none());
        other.reconcile_at(recording(2), false, || true, base + ms(400));
        assert!(!other.adopted, "a held key of another binding cannot end this recording");
        assert!(send_key(&mut other, work(false, base + ms(600)), &recording(2), true).is_none());
        assert!(other.machine.grace_deadline().is_none());

        let mut idle = RuntimeState::new();
        idle.reconcile_at(recording(2), false, || true, base);
        assert!(!idle.adopted, "an outside start with no key down stays locked");
    }

    #[test]
    fn queued_hold_keeps_push_to_talk_when_its_start_resolves_a_toggle_profile() {
        // The drain re-resolves an application profile that toggles, so the
        // captured activation hands the key's later edges over as toggle edges.
        let (ptt, toggle) = (ShortcutActivation::PushToTalk, ShortcutActivation::Toggle);
        let processing = Snapshot::Processing { operation: 1 };
        for repeat in [false, true] {
            if repeat && cfg!(target_os = "windows") { continue; }
            let base = Instant::now();
            let mut runtime = RuntimeState::new();
            runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base);
            assert!(send_key(&mut runtime, key(true, ptt, base + ms(10)), &processing, false).is_none());
            assert_eq!(runtime.reconcile_at(Snapshot::Idle, false, || true, base + ms(100)),
                Some(Effect::Start { binding_id: "transcribe".into(), hotkey_string: "ctrl+space".into() }));
            runtime.operation = Some(2);
            if repeat {
                assert!(send_key(&mut runtime, key(false, toggle, base + ms(300)), &recording(2), false).is_none());
                assert!(send_key(&mut runtime, key(true, toggle, base + ms(305)), &recording(2), false).is_none());
                assert!(runtime.machine.grace_deadline().is_none(), "an X11 repeat must neither stop nor lock the hold");
            }
            let effect = send_key(&mut runtime, key(false, toggle, base + ms(800)), &recording(2), false);
            assert_eq!(runtime.machine.check_release(effect, base + ms(800)), stop(), "releasing the push-to-talk key must stop it");
        }
    }

    #[test]
    fn busy_release_is_judged_by_the_mode_its_press_was_queued_with() {
        // An application profile made the press push-to-talk, while the
        // release reads the global toggle setting.
        let (ptt, toggle) = (ShortcutActivation::PushToTalk, ShortcutActivation::Toggle);
        let processing = Snapshot::Processing { operation: 1 };
        let base = Instant::now();
        let mut runtime = RuntimeState::new();
        runtime.reconcile_at(Snapshot::Processing { operation: 1 }, false, || true, base);
        assert!(send_key(&mut runtime, key(true, ptt, base + ms(10)), &processing, false).is_none());
        assert!(send_key(&mut runtime, key(false, toggle, base + ms(500)), &processing, false).is_none());
        assert!(runtime.machine.on_grace_expired().is_none());
        assert!(runtime.reconcile_at(Snapshot::Idle, false, || true, base + ms(600)).is_none(),
            "a hold released while busy has nothing left to start");

        assert!(matches!(send_key(&mut runtime, key(true, toggle, base + ms(2000)), &Snapshot::Idle, false), Some(Effect::Start { .. })));
        runtime.operation = Some(2);
        assert!(send_key(&mut runtime, key(false, ptt, base + ms(2100)), &recording(2), false).is_none());
        assert!(runtime.machine.grace_deadline().is_none(), "the next gesture takes its own press mode");
    }

    #[test]
    fn cancel_keeps_the_physical_key_for_a_later_outside_start() {
        let base = Instant::now();
        let mut runtime = start_held(ShortcutActivation::PushToTalk, base);
        runtime.cancel();
        assert!(runtime.operation.is_none() && runtime.keys.contains_key("transcribe"));
        runtime.reconcile_at(recording(2), false, || true, base + ms(400));
        let effect = send_key(&mut runtime, key(false, ShortcutActivation::PushToTalk, base + ms(600)), &recording(2), false);
        assert_eq!(runtime.machine.check_release(effect, base + ms(600)), stop());
    }

    #[test]
    fn down_only_media_pulses_toggle_repeatedly_even_when_captured_profile_is_push_to_talk() {
        let (toggle, ptt) = (ShortcutActivation::Toggle, ShortcutActivation::PushToTalk);
        let base = Instant::now();
        let mut runtime = RuntimeState::new();

        // Tap 1 (coerced to Toggle on press): starts recording.
        assert!(matches!(
            send_key(&mut runtime, key(true, toggle, base), &Snapshot::Idle, false),
            Some(Effect::Start { .. })
        ));
        runtime.operation = Some(1);

        // Synthetic release 40 ms later (even if captured activation reports PushToTalk):
        // must be ignored so recording continues.
        assert!(send_key(&mut runtime, key(false, ptt, base + ms(40)), &recording(1), false).is_none());
        assert!(runtime.machine.grace_deadline().is_none());

        // Tap 2 stops the locked recording, and its synthetic release is ignored.
        assert_eq!(
            send_key(&mut runtime, key(true, toggle, base + ms(500)), &recording(1), false),
            stop()
        );
        let processing = Snapshot::Processing { operation: 1 };
        runtime.reconcile_at(processing, false, || false, base + ms(510));
        assert!(send_key(&mut runtime, key(false, toggle, base + ms(540)), &Snapshot::Processing { operation: 1 }, false).is_none());
        assert!(runtime.reconcile_at(Snapshot::Idle, false, || false, base + ms(700)).is_none());

        // Tap 3 starts a fresh recording cleanly.
        assert!(matches!(
            send_key(&mut runtime, key(true, toggle, base + ms(1000)), &Snapshot::Idle, false),
            Some(Effect::Start { .. })
        ));
    }
}

#[test]
fn shared_shortcut_boundary() {
    for (threshold, ms) in [175, 300].into_iter().flat_map(|t| [(t, t - 1), (t, t), (t, t + 1)]) {
        let start = Instant::now();
        let end = start + Duration::from_millis(ms);
        let mut g = SharedGesture {
            press: None,
            down: QueuedInput { received_at: start, event: InputEvent {
                binding_id: "hold".into(), hotkey_string: "F8".into(), is_pressed: true,
                mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::from_millis(threshold), external: false,
            }},
            toggle: "tap".into(), release: Some(end), dispatched: false, suppressed: false,
        };
        if !cfg!(target_os = "windows") { assert!(g.due(end).is_empty()); }
        let edges = g.due(end + RELEASE_GRACE);
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].event.binding_id, if ms < threshold { "tap" } else { "hold" });
        assert!(!edges[1].event.is_pressed);
        g.suppressed = true;
        assert!(g.due(end + RELEASE_GRACE).is_empty());

        if cfg!(target_os = "windows") { continue; }
        g.suppressed = false;
        g.dispatched = false;
        let repeat = g.edge(false, true, end + Duration::from_millis(1));
        g.observe(&repeat);
        let held = g.due(end + RELEASE_GRACE);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].event.binding_id, "hold");
        assert!(g.due(end + RELEASE_GRACE).is_empty());
        let release = g.edge(false, false, end + RELEASE_GRACE);
        g.observe(&release);
        let stopped = g.due(end + RELEASE_GRACE * 2);
        assert_eq!(stopped.len(), 1);
        assert!(!stopped[0].event.is_pressed);
    }
}

#[test]
fn suppressed_shared_gesture_recovers_without_key_up() {
    let start = Instant::now();
    let g = SharedGesture {
        press: None,
        down: QueuedInput { received_at: start, event: InputEvent {
            binding_id: "hold".into(), hotkey_string: "F8".into(), is_pressed: true,
            mode: ShortcutActivation::PushToTalk, hold_threshold: Duration::from_millis(300), external: false,
        }},
        toggle: "tap".into(), release: None, dispatched: false, suppressed: true,
    };
    let runtime = RuntimeState::new();
    assert_eq!(g.deadline(), Some(start + SUPPRESSED_GESTURE_TIMEOUT));
    assert!(!g.should_reset(&Command::SessionChanged, &Snapshot::Idle, &runtime));
    assert!(g.should_reset(&Command::Cancel, &Snapshot::Idle, &runtime));
}
