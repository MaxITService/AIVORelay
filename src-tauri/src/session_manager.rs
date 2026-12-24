//! Recording Session Management
//!
//! This module provides RAII-based session management for recording operations.
//! It ensures that resources (cancel shortcut, mute, overlay) are properly cleaned up
//! regardless of how the recording ends (success, cancel, error, or double-stop).
//!
//! The key insight is that `RecordingSession` is a guard that:
//! - Registers the cancel shortcut on creation
//! - Unregisters it exactly once on Drop
//! - Tracks what resources were acquired to only release what was actually acquired

use crate::managers::audio::AudioRecordingManager;
use crate::settings::AppSettings;
use crate::shortcut;
use crate::tray::{change_tray_icon, TrayIconState};
use crate::utils::hide_recording_overlay;
use log::{debug, warn};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tauri::{AppHandle, Manager};

/// Represents the current state of the recording system.
/// This is the single source of truth for whether we're recording or processing.
#[derive(Debug)]
pub enum SessionState {
    /// No recording or processing in progress
    Idle,
    /// Recording is active with the given session
    Recording {
        session: Arc<RecordingSession>,
        binding_id: String,
        operation_id: u64,
        started_at: Instant,
        /// The profile ID that was active when recording started.
        /// This is used to ensure transcription uses the correct profile
        /// even if the user switches profiles mid-recording.
        captured_profile_id: Option<String>,
        /// Full settings snapshot captured when recording started.
        /// Stop/transcription logic must use this snapshot to avoid routing
        /// drift when the user changes settings mid-recording.
        captured_settings: AppSettings,
    },
    /// Recording finished, now processing (transcription, LLM, etc.)
    /// New recordings are blocked during this state, only cancellation is allowed.
    Processing {
        binding_id: String,
        operation_id: u64,
    },
}

impl Default for SessionState {
    fn default() -> Self {
        SessionState::Idle
    }
}

/// Managed state type for the session
pub type ManagedSessionState = Mutex<SessionState>;

static NEXT_OPERATION_ID: AtomicU64 = AtomicU64::new(1);
static RECORDING_START_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// Holds admission closed while recording startup performs I/O and unwinds
/// its local session resources. Cancellation may still run during this phase.
pub(crate) struct RecordingStartupGuard;

impl Drop for RecordingStartupGuard {
    fn drop(&mut self) {
        RECORDING_START_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

/// Call while holding the session mutex, before creating the local session.
pub(crate) fn try_begin_recording_startup() -> Option<RecordingStartupGuard> {
    RECORDING_START_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .ok()
        .map(|_| RecordingStartupGuard)
}

type ProcessingCompletion = Box<dyn FnOnce() + Send>;

struct OperationControlState {
    active: bool,
    cancel_requested: bool,
    deferred_completion: Option<ProcessingCompletion>,
}

impl OperationControlState {
    fn claim_or_defer_completion(&mut self, completion: ProcessingCompletion) -> Option<ProcessingCompletion> {
        if self.active {
            if self.deferred_completion.is_none() {
                self.deferred_completion = Some(completion);
            }
            None
        } else {
            self.active = true;
            Some(completion)
        }
    }

    fn next_release_step(&mut self) -> Result<Option<ProcessingCompletion>, ()> {
        if self.cancel_requested {
            self.cancel_requested = false;
            Err(())
        } else {
            self.active = false;
            Ok(self.deferred_completion.take())
        }
    }
}

static OPERATION_CONTROL: Mutex<OperationControlState> = Mutex::new(OperationControlState {
    active: false,
    cancel_requested: false,
    deferred_completion: None,
});

/// Keeps a new recording from starting while stop/cancel performs cleanup
/// outside the session mutex. Acquisition checks ownership under that mutex.
pub(crate) struct OperationControlGuard {
    app: AppHandle,
}

impl Drop for OperationControlGuard {
    fn drop(&mut self) {
        loop {
            let next = OPERATION_CONTROL.lock().unwrap_or_else(|error| error.into_inner())
                .next_release_step();
            match next {
                Ok(completion) => {
                    crate::platform_shortcuts::notify_session_changed(&self.app);
                    if let Some(completion) = completion { completion(); }
                    return;
                }
                Err(()) => {
                    // Honor Cancel before a fast async finish can release Processing.
                    crate::utils::cancel_current_operation_guarded(&self.app, self);
                }
            }
        }
    }
}

pub(crate) fn recording_start_is_blocked() -> bool {
    RECORDING_START_IN_PROGRESS.load(Ordering::SeqCst)
        || OPERATION_CONTROL.lock().unwrap_or_else(|error| error.into_inner()).active
}

pub(crate) fn try_begin_operation_control(
    app: &AppHandle,
    expected_recording: Option<(&str, u64)>,
) -> Option<OperationControlGuard> {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "begin operation control");
    if let Some((expected_binding, expected_id)) = expected_recording {
        if !matches!(&*state_guard, SessionState::Recording { binding_id, operation_id, .. }
            if binding_id == expected_binding && *operation_id == expected_id)
        {
            return None;
        }
    }
    let mut control = OPERATION_CONTROL.lock().unwrap_or_else(|error| error.into_inner());
    if control.active {
        if expected_recording.is_none() {
            control.cancel_requested = true;
        }
        return None;
    }
    control.active = true;
    Some(OperationControlGuard { app: app.clone() })
}

/// Runs matching Processing cleanup under admission control. A stop controller
/// may still be returning when its async FinishGuard completes. Defer that finish
/// until the controller releases; dropping it would strand Processing forever.
pub(crate) fn run_processing_completion(
    app: &AppHandle,
    expected_binding: &str,
    expected_operation_id: u64,
    completion: ProcessingCompletion,
) {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "begin processing completion");
    if !matches!(&*state_guard, SessionState::Processing { binding_id, operation_id }
        if binding_id == expected_binding && *operation_id == expected_operation_id)
    {
        return;
    }
    let mut control = OPERATION_CONTROL.lock().unwrap_or_else(|error| error.into_inner());
    if control.active {
        let app = app.clone();
        let binding = expected_binding.to_string();
        let _ = control.claim_or_defer_completion(Box::new(move || {
            // Cancellation may have won while waiting; revalidate the owner.
            run_processing_completion(&app, &binding, expected_operation_id, completion);
        }));
        return;
    }
    let completion = control.claim_or_defer_completion(completion).unwrap();
    drop(control);
    drop(state_guard);
    let _guard = OperationControlGuard { app: app.clone() };
    completion();
}

/// Returns a process-local generation ID for a recording/processing lifecycle.
/// The ID is created when recording starts and remains unchanged through Processing.
pub fn next_operation_id() -> u64 {
    NEXT_OPERATION_ID.fetch_add(1, Ordering::Relaxed)
}

/// A pending physical gesture can hand off audio only to the very next
/// operation. Merely returning to Idle does not restore that permission.
pub(crate) fn upcoming_operation_id() -> u64 {
    NEXT_OPERATION_ID.load(Ordering::Relaxed)
}

/// Idle alone cannot establish ownership: a newer operation may have started
/// and already finished while a detached provider was still finalizing.
pub(crate) fn is_latest_operation(operation_id: u64) -> bool {
    operation_precedes_next_id(operation_id, NEXT_OPERATION_ID.load(Ordering::Relaxed))
}

fn operation_precedes_next_id(operation_id: u64, next_id: u64) -> bool {
    operation_id.checked_add(1) == Some(next_id)
}

/// Returns true while the recording/processing lifecycle still belongs to the
/// expected operation. Cancel moves the state away from that operation, so
/// async work can use this as a final ownership check before side effects.
pub fn is_operation_current(app: &AppHandle, expected_operation_id: u64) -> bool {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "is_operation_current");
    is_operation_current_state(&state_guard, expected_operation_id)
}

/// The LLM speech-to-text prompt rendered when this recording started.
pub(crate) fn recording_llm_stt_prompt(app: &AppHandle, expected_operation_id: u64) -> Option<String> {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "recording_llm_stt_prompt");
    match &*state_guard {
        SessionState::Recording {
            operation_id,
            captured_settings,
            ..
        } if *operation_id == expected_operation_id => {
            captured_settings.recording_llm_stt_prompt.clone()
        }
        _ => None,
    }
}

/// Returns the active operation for a binding while it is still recording.
pub fn recording_operation_id(app: &AppHandle, expected_binding_id: &str) -> Option<u64> {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "recording_operation_id");
    match &*state_guard {
        SessionState::Recording {
            binding_id,
            operation_id,
            ..
        } if binding_id == expected_binding_id => Some(*operation_id),
        _ => None,
    }
}

pub fn has_current_operation_for_binding(app: &AppHandle, expected_binding_id: &str) -> bool {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "has_current_operation_for_binding");
    matches!(
        &*state_guard,
        SessionState::Recording { binding_id, .. }
            | SessionState::Processing { binding_id, .. }
            if binding_id == expected_binding_id
    )
}

/// True while no recording or processing owns the session. A background
/// finalization uses it so its cue never sounds into a newer recording.
pub fn is_idle(app: &AppHandle) -> bool {
    let state = app.state::<ManagedSessionState>();
    let state_guard = lock_session_state(&state, "is_idle");
    is_idle_state(&state_guard)
}

fn is_idle_state(state: &SessionState) -> bool {
    matches!(state, SessionState::Idle)
}

fn is_operation_current_state(state: &SessionState, expected_operation_id: u64) -> bool {
    matches!(
        state,
        SessionState::Recording { operation_id, .. }
            | SessionState::Processing { operation_id, .. }
            if *operation_id == expected_operation_id
    )
}

pub(crate) fn lock_session_state<'a>(
    state: &'a ManagedSessionState,
    context: &str,
) -> MutexGuard<'a, SessionState> {
    match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            warn!(
                "Session state lock poisoned in {}; recovering from last known state",
                context
            );
            poisoned.into_inner()
        }
    }
}

/// A recording session guard that ensures proper cleanup via RAII.
///
/// When this struct is dropped, it will:
/// 1. Unregister the cancel shortcut (if it was registered)
/// 2. Remove mute (if it was applied)
/// 3. Hide the recording overlay
///
/// All cleanup operations are idempotent - safe to call even if the resource
/// wasn't acquired or was already released.
pub struct RecordingSession {
    app: AppHandle,
    resource_lock: Mutex<()>,
    cancel_shortcut_registered: AtomicBool,
    mute_applied: AtomicBool,
    /// Track if Drop cleanup has already run (for explicit finish() calls)
    cleaned_up: AtomicBool,
}

impl std::fmt::Debug for RecordingSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingSession")
            .field(
                "cancel_shortcut_registered",
                &self.cancel_shortcut_registered.load(Ordering::SeqCst),
            )
            .field("mute_applied", &self.mute_applied.load(Ordering::SeqCst))
            .field("cleaned_up", &self.cleaned_up.load(Ordering::SeqCst))
            .finish()
    }
}

impl RecordingSession {
    /// Creates a new recording session with pre-set resource tracking.
    ///
    /// This is used by actions.rs when it manages the recording flow itself.
    /// The `will_register_cancel` and `will_apply_mute` flags indicate what
    /// resources the caller intends to acquire, so the session knows what to clean up.
    pub fn new_with_resources(
        app: &AppHandle,
        _will_register_cancel: bool,
        will_apply_mute: bool,
    ) -> Self {
        Self {
            app: app.clone(),
            resource_lock: Mutex::new(()),
            cancel_shortcut_registered: AtomicBool::new(false), // Will be set when actually registered
            mute_applied: AtomicBool::new(will_apply_mute),
            cleaned_up: AtomicBool::new(false),
        }
    }

    /// Registers the cancel shortcut for this session.
    /// Safe to call multiple times - only registers once.
    pub fn register_cancel_shortcut(&self) {
        let _resources = self.resource_lock.lock().unwrap_or_else(|error| error.into_inner());
        if self.cleaned_up.load(Ordering::SeqCst) {
            return;
        }
        if !self.cancel_shortcut_registered.swap(true, Ordering::SeqCst) {
            debug!("RecordingSession: Registering cancel shortcut");
            shortcut::register_cancel_shortcut(&self.app);
        }
    }

    /// Explicitly finish the session and perform cleanup.
    /// This is called when transitioning from Recording to Processing state.
    /// After this, Drop becomes a no-op.
    pub fn finish(&self) {
        let _resources = self.resource_lock.lock().unwrap_or_else(|error| error.into_inner());
        if self.cleaned_up.swap(true, Ordering::SeqCst) {
            debug!("RecordingSession::finish called but already cleaned up");
            return;
        }
        self.do_cleanup();
    }

    /// Internal cleanup logic, shared by finish() and Drop.
    fn do_cleanup(&self) {
        debug!("RecordingSession: Performing cleanup");

        // Unregister cancel shortcut if we registered it
        if self
            .cancel_shortcut_registered
            .swap(false, Ordering::SeqCst)
        {
            debug!("RecordingSession: Unregistering cancel shortcut");
            shortcut::unregister_cancel_shortcut(&self.app);
        }

        // Remove mute if we applied it
        if self.mute_applied.swap(false, Ordering::SeqCst) {
            debug!("RecordingSession: Removing mute");
            let rm = self.app.state::<Arc<AudioRecordingManager>>();
            rm.remove_mute();
            rm.resume_media_if_paused();
        }
    }
}

impl Drop for RecordingSession {
    fn drop(&mut self) {
        if self.cleaned_up.load(Ordering::SeqCst) {
            return; // Already cleaned up via finish()
        }
        debug!("RecordingSession: Drop triggered, performing cleanup");
        self.do_cleanup();
        // Also hide overlay and reset tray on unexpected drop (e.g., cancel)
        hide_recording_overlay(&self.app);
        change_tray_icon(&self.app, TrayIconState::Idle);
    }
}

// ============================================================================
// Session State Management Functions
// ============================================================================

/// Details of an active recording or processing session removed by cancellation.
#[derive(Debug)]
pub struct CancelledSession {
    pub session: Option<Arc<RecordingSession>>,
    pub binding_id: String,
}

fn take_session_from_state(
    state: &mut SessionState,
) -> Option<(Option<Arc<RecordingSession>>, String, u64)> {
    match std::mem::replace(state, SessionState::Idle) {
        SessionState::Recording {
            session,
            binding_id,
            operation_id,
            ..
        } => {
            debug!("take_session: Took session for {}", binding_id);
            Some((Some(session), binding_id, operation_id))
        }
        SessionState::Processing {
            binding_id,
            operation_id,
        } => {
            debug!(
                "take_session: Was in Processing state for {}, returning to Idle",
                binding_id
            );
            Some((None, binding_id, operation_id))
        }
        SessionState::Idle => {
            debug!("take_session: No active session to take");
            None
        }
    }
}

/// Takes the current session out of managed state, returning to Idle.
///
/// Returns the binding_id (and active recording guard, if still recording) for
/// both Recording and Processing states, or None if already Idle.
///
/// The returned session's Drop will handle cleanup if not explicitly finish()'d.
pub fn take_session(app: &AppHandle) -> Option<CancelledSession> {
    let state = app.state::<ManagedSessionState>();
    let mut state_guard = lock_session_state(&state, "take_session");

    let taken = take_session_from_state(&mut state_guard);
    drop(state_guard);
    crate::recording_model_loading::notify_session_changed(app);
    let (session, binding_id, operation_id) = taken?;
    crate::clipboard::end_dictation_output_session_if_matches(operation_id);
    Some(CancelledSession {
        session,
        binding_id,
    })
}

/// Takes the session only if the binding_id matches.
///
/// This prevents one action's stop from stealing another action's session.
pub fn take_session_if_matches(
    app: &AppHandle,
    expected_binding_id: &str,
) -> Option<Arc<RecordingSession>> {
    let state = app.state::<ManagedSessionState>();
    let mut state_guard = lock_session_state(&state, "take_session_if_matches");

    match &*state_guard {
        SessionState::Recording { binding_id, .. } if binding_id == expected_binding_id => {
            // Matches, take it
            if let SessionState::Recording { session, operation_id, .. } =
                std::mem::replace(&mut *state_guard, SessionState::Idle)
            {
                debug!(
                    "take_session_if_matches: Took session for {}",
                    expected_binding_id
                );
                drop(state_guard);
                crate::clipboard::end_dictation_output_session_if_matches(operation_id);
                crate::recording_model_loading::notify_session_changed(app);
                return Some(session);
            }
        }
        SessionState::Recording { binding_id, .. } => {
            debug!(
                "take_session_if_matches: Binding mismatch (expected {}, got {})",
                expected_binding_id, binding_id
            );
        }
        SessionState::Processing { binding_id, .. } => {
            debug!(
                "take_session_if_matches: In Processing state for {}",
                binding_id
            );
        }
        SessionState::Idle => {
            debug!("take_session_if_matches: No active session");
        }
    }
    None
}

/// Exits Processing only when it still belongs to the expected operation.
/// Returns true when this caller owned and cleared the current Processing state.
pub fn exit_processing_if_matches(app: &AppHandle, expected_operation_id: u64) -> bool {
    let state = app.state::<ManagedSessionState>();
    let mut state_guard = lock_session_state(&state, "exit_processing_if_matches");

    let cleared = exit_processing_state_if_matches(&mut state_guard, expected_operation_id);
    drop(state_guard);
    if cleared {
        crate::recording_model_loading::notify_session_changed(app);
    }
    cleared
}

fn exit_processing_state_if_matches(state: &mut SessionState, expected_operation_id: u64) -> bool {
    match state {
        SessionState::Processing {
            binding_id,
            operation_id,
        } if *operation_id == expected_operation_id => {
            debug!(
                "exit_processing_if_matches: Exiting Processing for {} (operation {})",
                binding_id, operation_id
            );
            *state = SessionState::Idle;
            true
        }
        SessionState::Processing {
            binding_id,
            operation_id,
        } => {
            debug!(
                "exit_processing_if_matches: Ignoring stale operation {} because {} owns Processing for {}",
                expected_operation_id, operation_id, binding_id
            );
            false
        }
        _ => {
            debug!(
                "exit_processing_if_matches: Operation {} no longer owns Processing",
                expected_operation_id
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        exit_processing_state_if_matches, is_idle_state, is_operation_current_state,
        take_session_from_state, SessionState,
    };

    #[test]
    fn startup_guard_blocks_replacement_until_local_cleanup_finishes() {
        let guard = super::try_begin_recording_startup().expect("first startup owns admission");
        assert!(super::recording_start_is_blocked());
        assert!(super::try_begin_recording_startup().is_none());
        drop(guard);
        let replacement = super::try_begin_recording_startup()
            .expect("replacement may start after the old startup returns");
        drop(replacement);
    }

    fn test_controller(active: bool) -> super::OperationControlState {
        super::OperationControlState { active, cancel_requested: false, deferred_completion: None }
    }

    #[test]
    fn fast_processing_completion_is_deferred_until_stop_controller_returns() {
        let completed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = completed.clone();
        let mut control = test_controller(true);
        assert!(control.claim_or_defer_completion(Box::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })).is_none());
        assert_eq!(completed.load(std::sync::atomic::Ordering::SeqCst), 0);
        let Ok(Some(completion)) = control.next_release_step() else { panic!("finish must be retained"); };
        assert!(!control.active);
        completion();
        assert_eq!(completed.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(matches!(control.next_release_step(), Ok(None)));
    }

    #[test]
    fn cancellation_keeps_admission_closed_until_deferred_finish_can_revalidate() {
        let mut control = test_controller(true);
        assert!(control.claim_or_defer_completion(Box::new(|| {})).is_none());
        control.cancel_requested = true;
        assert!(control.next_release_step().is_err());
        assert!(control.active);
        assert!(!control.cancel_requested);
        assert!(control.deferred_completion.is_some());
        assert!(matches!(control.next_release_step(), Ok(Some(_))));
        assert!(!control.active);
    }

    #[test]
    fn ordinary_processing_completion_claims_admission_without_deferral() {
        let mut control = test_controller(false);
        let completion = control.claim_or_defer_completion(Box::new(|| {}));
        assert!(control.active);
        assert!(completion.is_some());
        assert!(control.deferred_completion.is_none());
        completion.unwrap()();
        assert!(matches!(control.next_release_step(), Ok(None)));
    }

    #[test]
    fn returning_to_idle_does_not_restore_an_older_operation_generation() {
        assert!(super::operation_precedes_next_id(7, 8));
        // Operation 8 can start and finish without the old callback ever running.
        assert!(!super::operation_precedes_next_id(7, 9));
        assert!(super::operation_precedes_next_id(8, 9));
        assert!(!super::operation_precedes_next_id(u64::MAX, 0));
    }

    #[test]
    fn operation_ownership_matches_generation() {
        let processing = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 7,
        };

        assert!(is_operation_current_state(&processing, 7));
        assert!(!is_operation_current_state(&processing, 8));
        assert!(!is_operation_current_state(&SessionState::Idle, 7));
    }

    #[test]
    fn a_newer_operation_keeps_the_session_busy() {
        assert!(is_idle_state(&SessionState::Idle));
        let newer = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 8,
        };
        assert!(!is_idle_state(&newer));
    }

    #[test]
    fn matching_operation_can_exit_processing() {
        let mut state = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 7,
        };

        assert!(exit_processing_state_if_matches(&mut state, 7));
        assert!(matches!(state, SessionState::Idle));
    }

    #[test]
    fn stale_operation_cannot_exit_newer_processing() {
        let mut state = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 8,
        };

        assert!(!exit_processing_state_if_matches(&mut state, 7));
        assert!(matches!(
            state,
            SessionState::Processing {
                operation_id: 8,
                ..
            }
        ));
    }

    #[test]
    fn take_session_preserves_binding_id_when_cancelling_processing() {
        let mut state = SessionState::Processing {
            binding_id: "transcribe".to_string(),
            operation_id: 7,
        };

        let taken = take_session_from_state(&mut state);
        assert!(matches!(state, SessionState::Idle));
        let (session, binding_id, operation_id) = taken.expect("processing session should be returned");
        assert!(session.is_none());
        assert_eq!(binding_id, "transcribe");
        assert_eq!(operation_id, 7);
    }

    #[test]
    fn take_session_returns_none_when_idle() {
        let mut state = SessionState::Idle;

        assert!(take_session_from_state(&mut state).is_none());
        assert!(matches!(state, SessionState::Idle));
    }
}
