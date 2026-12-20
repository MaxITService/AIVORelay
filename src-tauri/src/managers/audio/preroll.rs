use super::*;
use crate::session_manager;

/// One physical gesture owns the sender. Dropping it wakes the opener even
/// when no action ran (cancel, invalidation, debounce or a failed start).
pub(crate) struct PreRoll {
    pub(crate) id: u64,
    pub(crate) generation: u64,
    _lifetime: mpsc::Sender<()>,
}

impl AudioRecordingManager {
    pub(crate) fn begin_preroll(&self, next_operation: u64) -> Option<PreRoll> {
        static NEXT_PRESS: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_PRESS.fetch_add(1, Ordering::Relaxed);
        let (lifetime, finished) = mpsc::channel();
        let manager = self.clone();
        let generation = self.cancel_generation();
        // Never block the shortcut executor on a cold device. A normal start
        // serializes with the opener through the existing recording-state lock.
        std::thread::Builder::new().name("shared-mic".into()).spawn(move || {
            {
                let state = manager.state.lock().unwrap();
                if !matches!(*state, RecordingState::Idle)
                    || manager.was_cancelled_since(generation)
                    || session_manager::recording_start_is_blocked()
                    || session_manager::upcoming_operation_id() != next_operation
                    || finished.try_recv() != Err(mpsc::TryRecvError::Empty)
                    || manager.mic.lock().unwrap().paused
                {
                    return;
                }
                if *manager.is_open.lock().unwrap() {
                    // Arm a warm mic before enumerating devices. Start still
                    // revalidates the device, default, health and auto-switch.
                    // Reopening creates a new ring with no pre-roll owner.
                    if !manager.active_selection.lock().unwrap().as_ref()
                        .is_some_and(|s| s.source == AudioCaptureSource::Microphone) {
                        return;
                    }
                    if let Some(rec) = manager.recorder.lock().unwrap().as_ref() {
                        rec.arm_preroll(id);
                    }
                    manager.close_generation.fetch_add(1, Ordering::SeqCst);
                } else {
                    let settings = get_settings(&manager.app_handle);
                    let selection = manager.resolve_selection_for_binding(&settings, None);
                    if selection.source != AudioCaptureSource::Microphone
                        || finished.try_recv() != Err(mpsc::TryRecvError::Empty) {
                        return;
                    }
                    if let Err(error) = manager.ensure_stream_for_selection(
                        selection, &settings, Trigger::OnDemand, Some(id),
                    ) {
                        debug!("Shared shortcut microphone pre-roll unavailable: {error}");
                        return;
                    }
                }
                manager.preroll_owner.store(id, Ordering::Release);
            }
            // The ring itself is bounded. Also bound idle device ownership if
            // the coordinator gets stuck before it can dispatch the gesture.
            let _ = finished.recv_timeout(Duration::from_secs(3));
            let state = manager.state.lock().unwrap();
            if !matches!(*state, RecordingState::Idle)
                || manager.preroll_owner.load(Ordering::Acquire) != id {
                return;
            }
            manager.discard_idle_preroll();
        }).ok()?;
        Some(PreRoll { id, generation, _lifetime: lifetime })
    }

    /// The caller holds the recording state lock and has confirmed Idle.
    pub(super) fn discard_idle_preroll(&self) {
        let id = self.preroll_owner.swap(0, Ordering::AcqRel);
        if id != 0 {
            if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
                rec.discard_preroll(id);
            }
        }
        if matches!(*self.mode.lock().unwrap(), MicrophoneMode::OnDemand) {
            self.stop_microphone_stream();
        }
    }
}
