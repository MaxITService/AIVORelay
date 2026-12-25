use crate::actions::{
    reset_toggle_state, transcribe_action_for_binding, LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
};
use crate::audio_toolkit::audio::FrameResampler;
use crate::audio_toolkit::constants::WHISPER_SAMPLE_RATE;
use crate::audio_toolkit::vad::{frames_for_duration_ms, EarshotVad, VoiceActivityDetector};
use crate::managers::audio::{create_raw_vad_detector, AudioRecordingManager};
use crate::settings::{
    normalize_recording_silence_auto_stop_seconds, AppSettings, VadBackend,
};
use crate::utils::cancel_current_operation_guarded;
use log::{debug, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Minimum consecutive speech duration required to arm silence detection.
/// Prevents brief hotkey clicks, mic pops, or transient noise spikes from
/// falsely arming the silence countdown before real speech begins.
pub const SILENCE_AUTO_STOP_SPEECH_ONSET_MS: u64 = 120;

const MONITOR_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilenceDecision {
    Continue,
    TriggerStop,
}

/// Pure, frame-driven state machine for VAD silence auto-stop.
///
/// - Waits for `onset_frames_required` consecutive speech frames before arming.
/// - Resets the silence counter immediately whenever speech resumes.
/// - Triggers at most once when post-speech silence reaches `silence_frames_required`.
#[derive(Debug, Clone)]
pub struct SilenceAutoStopStateMachine {
    onset_frames_required: usize,
    silence_frames_required: usize,
    onset_speech_frames: usize,
    speech_detected: bool,
    consecutive_silence_frames: usize,
    triggered: bool,
}

impl SilenceAutoStopStateMachine {
    pub fn from_durations(onset_ms: u64, silence_ms: u64, frame_samples: usize) -> Self {
        let onset_frames = frames_for_duration_ms(onset_ms, frame_samples);
        let silence_frames = frames_for_duration_ms(silence_ms, frame_samples);
        Self::new(onset_frames, silence_frames)
    }

    pub fn new(onset_frames_required: usize, silence_frames_required: usize) -> Self {
        Self {
            onset_frames_required: onset_frames_required.max(1),
            silence_frames_required: silence_frames_required.max(1),
            onset_speech_frames: 0,
            speech_detected: false,
            consecutive_silence_frames: 0,
            triggered: false,
        }
    }

    pub fn push_vad_result(&mut self, is_speech: bool) -> SilenceDecision {
        if self.triggered {
            return SilenceDecision::Continue;
        }

        if !self.speech_detected {
            if is_speech {
                self.onset_speech_frames += 1;
                if self.onset_speech_frames >= self.onset_frames_required {
                    self.speech_detected = true;
                    self.consecutive_silence_frames = 0;
                }
            } else {
                self.onset_speech_frames = 0;
            }
            return SilenceDecision::Continue;
        }

        if is_speech {
            self.consecutive_silence_frames = 0;
            SilenceDecision::Continue
        } else {
            self.consecutive_silence_frames += 1;
            if self.consecutive_silence_frames >= self.silence_frames_required {
                self.triggered = true;
                SilenceDecision::TriggerStop
            } else {
                SilenceDecision::Continue
            }
        }
    }

    /// Used when a trigger is deferred (e.g., physical key is still held down
    /// in Hold-or-Toggle mode) so the silence counter resets cleanly.
    pub fn defer_trigger(&mut self) {
        self.triggered = false;
        self.consecutive_silence_frames = 0;
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        self.onset_speech_frames = 0;
        self.speech_detected = false;
        self.consecutive_silence_frames = 0;
        self.triggered = false;
    }

    #[cfg(test)]
    pub fn speech_detected(&self) -> bool {
        self.speech_detected
    }

    #[cfg(test)]
    pub fn triggered(&self) -> bool {
        self.triggered
    }
}

struct SilenceAutoStopToken {
    cancelled: AtomicBool,
}

struct CachedSilenceVad {
    backend: VadBackend,
    detector: Box<dyn VoiceActivityDetector>,
}

pub struct SilenceAutoStopState {
    active: Mutex<Option<Arc<SilenceAutoStopToken>>>,
    cached_vad: Mutex<Option<CachedSilenceVad>>,
}

pub type ManagedSilenceAutoStop = SilenceAutoStopState;

pub fn new_managed_state() -> ManagedSilenceAutoStop {
    SilenceAutoStopState {
        active: Mutex::new(None),
        cached_vad: Mutex::new(None),
    }
}

fn is_dictation_binding(binding_id: &str) -> bool {
    (binding_id == "transcribe" || binding_id.starts_with("transcribe_"))
        && binding_id != LIVE_SOUND_TRANSCRIPTION_BINDING_ID
}

/// The profile's activation mode does not matter here: a headset tap toggles even
/// a Push-to-Talk profile. A recording held by a key is checked before firing.
pub(crate) fn should_arm_silence_auto_stop(
    binding_id: &str,
    settings: &AppSettings,
) -> bool {
    settings.recording_silence_auto_stop_enabled
        && is_dictation_binding(binding_id)
}

fn sanitize_vad_threshold(threshold: f32) -> f32 {
    if threshold.is_finite() {
        threshold.clamp(0.0, 1.0)
    } else {
        0.3
    }
}

fn acquire_vad_detector(
    app: &AppHandle,
    backend: VadBackend,
    threshold: f32,
) -> Result<(VadBackend, Box<dyn VoiceActivityDetector>), anyhow::Error> {
    let managed = app.state::<ManagedSilenceAutoStop>();
    if let Ok(mut guard) = managed.cached_vad.lock() {
        if let Some(mut cached) = guard.take() {
            if cached.backend == backend {
                cached.detector.reset();
                cached.detector.set_threshold(threshold);
                return Ok((cached.backend, cached.detector));
            }
        }
    }

    match create_raw_vad_detector(app, threshold, backend) {
        Ok(detector) => Ok((backend, detector)),
        Err(err) if backend == VadBackend::Silero => {
            warn!(
                "Silence auto-stop failed to initialize Silero VAD ({err}); falling back to Earshot VAD"
            );
            let fallback: Box<dyn VoiceActivityDetector> = Box::new(EarshotVad::new(threshold)?);
            Ok((VadBackend::Earshot, fallback))
        }
        Err(err) => Err(err),
    }
}

fn return_vad_detector(app: &AppHandle, backend: VadBackend, detector: Box<dyn VoiceActivityDetector>) {
    let managed = app.state::<ManagedSilenceAutoStop>();
    if let Ok(mut guard) = managed.cached_vad.lock() {
        if guard.is_none() {
            *guard = Some(CachedSilenceVad { backend, detector });
        }
    };
}

fn claim_active_token(app: &AppHandle, token: &Arc<SilenceAutoStopToken>) -> bool {
    let managed = app.state::<ManagedSilenceAutoStop>();
    let Ok(mut active) = managed.active.lock() else {
        return false;
    };
    let is_current = active
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, token));
    if is_current {
        *active = None;
        // Still under the lock: a newer recording may install its callback after it.
        app.state::<Arc<AudioRecordingManager>>()
            .clear_monitor_frame_callback();
    }
    is_current
}

pub fn start_silence_auto_stop(app: &AppHandle, binding_id: &str, operation_id: u64) {
    let session_state = app.state::<crate::session_manager::ManagedSessionState>();
    let session_guard =
        crate::session_manager::lock_session_state(&session_state, "register silence auto-stop");
    let (silence_seconds, vad_backend, vad_threshold) = match &*session_guard {
        crate::session_manager::SessionState::Recording {
            binding_id: active_binding,
            operation_id: active_id,
            captured_settings,
            ..
        } if active_binding == binding_id && *active_id == operation_id => {
            if !should_arm_silence_auto_stop(binding_id, captured_settings) {
                return;
            }
            (
                normalize_recording_silence_auto_stop_seconds(
                    captured_settings.recording_silence_auto_stop_seconds,
                ),
                captured_settings.vad_backend,
                sanitize_vad_threshold(captured_settings.vad_threshold),
            )
        }
        _ => return,
    };

    let token = Arc::new(SilenceAutoStopToken {
        cancelled: AtomicBool::new(false),
    });
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(MONITOR_CHANNEL_CAPACITY);

    let managed = app.state::<ManagedSilenceAutoStop>();
    if let Ok(mut active) = managed.active.lock() {
        if let Some(previous) = active.replace(Arc::clone(&token)) {
            previous.cancelled.store(true, Ordering::SeqCst);
        }
    } else {
        log::error!("Failed to lock ManagedSilenceAutoStop");
        return;
    }

    let rm = app.state::<Arc<AudioRecordingManager>>();
    let cb_token = Arc::clone(&token);
    rm.set_monitor_frame_callback(Arc::new(move |frame| {
        if cb_token.cancelled.load(Ordering::Acquire) {
            return;
        }
        let _ = tx.try_send(frame);
    }));

    debug!(
        "VAD silence auto-stop armed for binding '{}' (op={}, silence={:.1}s, backend={:?})",
        binding_id, operation_id, silence_seconds, vad_backend
    );
    drop(session_guard);

    let app_clone = app.clone();
    let binding_id = binding_id.to_string();
    let token_clone = Arc::clone(&token);

    tauri::async_runtime::spawn_blocking(move || {
        if token_clone.cancelled.load(Ordering::Acquire) {
            return;
        }

        let (actual_backend, mut vad) = match acquire_vad_detector(&app_clone, vad_backend, vad_threshold) {
            Ok(pair) => pair,
            Err(err) => {
                warn!("VAD silence auto-stop disabled for this recording: {err}");
                claim_active_token(&app_clone, &token_clone);
                return;
            }
        };

        let frame_samples = vad.frame_samples();
        let silence_ms = (f64::from(silence_seconds) * 1000.0).round() as u64;
        let mut state_machine = SilenceAutoStopStateMachine::from_durations(
            SILENCE_AUTO_STOP_SPEECH_ONSET_MS,
            silence_ms,
            frame_samples,
        );
        let mut framer = FrameResampler::new(
            WHISPER_SAMPLE_RATE as usize,
            WHISPER_SAMPLE_RATE as usize,
            Duration::from_secs_f64(frame_samples as f64 / WHISPER_SAMPLE_RATE as f64),
        );

        let mut should_stop = false;
        let mut vad_error_logged = false;

        while let Ok(samples) = rx.recv() {
            if token_clone.cancelled.load(Ordering::Acquire) {
                break;
            }

            framer.push(&samples, |frame: &[f32]| {
                if should_stop || token_clone.cancelled.load(Ordering::Acquire) {
                    return;
                }
                let is_speech = match vad.is_voice(frame) {
                    Ok(voice) => voice,
                    Err(err) => {
                        if !vad_error_logged {
                            warn!("VAD silence monitor frame error: {err}");
                            vad_error_logged = true;
                        }
                        return;
                    }
                };
                if state_machine.push_vad_result(is_speech) == SilenceDecision::TriggerStop {
                    if crate::platform_shortcuts::is_operation_held_by_key(operation_id) {
                        state_machine.defer_trigger();
                    } else {
                        should_stop = true;
                    }
                }
            });

            if should_stop {
                break;
            }
        }

        return_vad_detector(&app_clone, actual_backend, vad);

        if !should_stop || token_clone.cancelled.load(Ordering::Acquire) {
            return;
        }

        if !claim_active_token(&app_clone, &token_clone) {
            debug!(
                "VAD silence auto-stop for binding '{}' triggered after token was replaced/cancelled; aborting",
                binding_id
            );
            return;
        }

        tauri::async_runtime::spawn(async move {
            let Some(control_guard) = crate::session_manager::try_begin_operation_control(
                &app_clone,
                Some((&binding_id, operation_id)),
            ) else {
                return;
            };

            info!(
                "VAD silence auto-stop fired for binding '{}' after {:.1}s of silence",
                binding_id, silence_seconds
            );

            if let Some(action) = transcribe_action_for_binding(&binding_id) {
                crate::spoken_end_word::note_silence_stop(operation_id);
                action.stop(&app_clone, &binding_id, "silence_auto_stop");
                reset_toggle_state(&app_clone, &binding_id);
            } else {
                log::error!(
                    "VAD silence auto-stop: no action found for binding_id {}",
                    binding_id
                );
                cancel_current_operation_guarded(&app_clone, &control_guard);
            }
        });
    });
}

pub fn cancel_silence_auto_stop(app: &AppHandle) {
    if let Some(managed) = app.try_state::<ManagedSilenceAutoStop>() {
        if let Ok(mut active) = managed.active.lock() {
            if let Some(token) = active.take() {
                token.cancelled.store(true, Ordering::SeqCst);
                debug!("Signaled VAD silence auto-stop monitor to cancel");
            }
        } else {
            log::error!("Failed to lock ManagedSilenceAutoStop for cancel");
        }
    }
    if let Some(rm) = app.try_state::<Arc<AudioRecordingManager>>() {
        rm.clear_monitor_frame_callback();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    #[test]
    fn no_speech_never_triggers_even_after_extended_silence() {
        let mut sm = SilenceAutoStopStateMachine::new(4, 10);
        for _ in 0..1000 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
        assert!(!sm.speech_detected());
        assert!(!sm.triggered());
    }

    #[test]
    fn brief_noise_spike_below_onset_does_not_arm() {
        let mut sm = SilenceAutoStopStateMachine::new(4, 5);
        // 3 consecutive voice frames (< 4 onset) followed by silence
        for _ in 0..3 {
            assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        }
        for _ in 0..50 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
        assert!(!sm.speech_detected());
        assert!(!sm.triggered());
    }

    #[test]
    fn speech_then_short_pause_then_more_speech_resets_silence_counter() {
        let mut sm = SilenceAutoStopStateMachine::new(2, 5);
        // Arm with speech
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert!(sm.speech_detected());

        // 4 silence frames (< 5 threshold)
        for _ in 0..4 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }

        // Speech resumes -> resets silence counter immediately
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);

        // Another 4 silence frames should still not trigger
        for _ in 0..4 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
        assert!(!sm.triggered());

        // 5th consecutive silence frame triggers
        assert_eq!(sm.push_vad_result(false), SilenceDecision::TriggerStop);
        assert!(sm.triggered());
    }

    #[test]
    fn speech_followed_by_sustained_silence_triggers_once() {
        let mut sm = SilenceAutoStopStateMachine::new(3, 4);
        for _ in 0..3 {
            assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        }
        assert!(sm.speech_detected());

        for _ in 0..3 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
        assert_eq!(sm.push_vad_result(false), SilenceDecision::TriggerStop);
        assert!(sm.triggered());

        // Further silence never re-triggers
        for _ in 0..20 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
    }

    #[test]
    fn reset_clears_speech_and_silence_state() {
        let mut sm = SilenceAutoStopStateMachine::new(2, 4);
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert!(sm.speech_detected());

        sm.reset();
        assert!(!sm.speech_detected());
        assert!(!sm.triggered());

        // Silence after reset must not trigger without new speech
        for _ in 0..50 {
            assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        }
        assert!(!sm.triggered());
    }

    #[test]
    fn deferred_trigger_resets_silence_without_permanently_locking() {
        let mut sm = SilenceAutoStopStateMachine::new(2, 3);
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(true), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::TriggerStop);

        sm.defer_trigger();
        assert!(!sm.triggered());
        assert!(sm.speech_detected());

        // Requires a full new silence window before triggering again
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::Continue);
        assert_eq!(sm.push_vad_result(false), SilenceDecision::TriggerStop);
    }

    #[test]
    fn duration_constructor_handles_silero_and_earshot_frames() {
        // Silero: 480 samples = 30ms -> 120ms onset = 4 frames, 2500ms silence = 84 frames
        let silero = SilenceAutoStopStateMachine::from_durations(120, 2500, 480);
        assert_eq!(silero.onset_frames_required, 4);
        assert_eq!(silero.silence_frames_required, 84);

        // Earshot: 256 samples = 16ms -> 120ms onset = 8 frames, 2500ms silence = 157 frames
        let earshot = SilenceAutoStopStateMachine::from_durations(120, 2500, 256);
        assert_eq!(earshot.onset_frames_required, 8);
        assert_eq!(earshot.silence_frames_required, 157);
    }

    #[test]
    fn arming_eligibility_covers_dictation_only() {
        let mut settings = get_default_settings();
        settings.recording_silence_auto_stop_enabled = false;
        settings.push_to_talk = false;
        assert!(!should_arm_silence_auto_stop("transcribe", &settings));

        settings.recording_silence_auto_stop_enabled = true;
        // Toggle mode dictation -> armed
        assert!(should_arm_silence_auto_stop("transcribe", &settings));
        // Non-dictation bindings -> never armed
        assert!(!should_arm_silence_auto_stop(
            LIVE_SOUND_TRANSCRIPTION_BINDING_ID,
            &settings
        ));
        assert!(!should_arm_silence_auto_stop("voice_command", &settings));
        assert!(!should_arm_silence_auto_stop("ai_replace_selection", &settings));
        assert!(!should_arm_silence_auto_stop(
            crate::settings::NOTE_RECORD_BINDING_ID,
            &settings
        ));

        // Push-to-Talk is armed too: a headset tap toggles it, and a held key
        // defers the stop at runtime.
        settings.push_to_talk = true;
        assert!(should_arm_silence_auto_stop("transcribe", &settings));
        assert!(should_arm_silence_auto_stop("transcribe_profile_ptt", &settings));
    }

    #[test]
    fn silence_seconds_normalization_clamps_and_handles_non_finite() {
        assert_eq!(normalize_recording_silence_auto_stop_seconds(0.2), 1.0);
        assert_eq!(normalize_recording_silence_auto_stop_seconds(2.5), 2.5);
        assert_eq!(normalize_recording_silence_auto_stop_seconds(30.0), 15.0);
        assert_eq!(normalize_recording_silence_auto_stop_seconds(f32::NAN), 2.5);
        assert_eq!(normalize_recording_silence_auto_stop_seconds(f32::INFINITY), 2.5);
    }

    #[test]
    fn silence_auto_stop_settings_use_serde_defaults_when_missing() {
        let mut value = serde_json::to_value(get_default_settings()).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.remove("recording_silence_auto_stop_enabled");
        obj.remove("recording_silence_auto_stop_seconds");

        let restored: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!restored.recording_silence_auto_stop_enabled);
        assert_eq!(restored.recording_silence_auto_stop_seconds, 2.5);
    }
}
