use crate::managers::audio::{AudioRecordingManager, PreRoll};
use crate::session_manager;
use crate::settings::{AppSettings, SttModelSelection};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

// Cancellation may arrive while the executor is waiting for the device.
static CANCELLED: AtomicU64 = AtomicU64::new(0);

pub(super) fn cancel() {
    CANCELLED.fetch_add(1, Ordering::AcqRel);
}

/// Never put the audio lease in a binding-keyed map. It travels only with
/// the original down edge and the synchronous start it actually produced.
pub(crate) struct SharedPress {
    hold: String,
    toggle: String,
    shortcut: String,
    active_profile: String,
    route: SttModelSelection,
    endpoint: String,
    channel: Option<u16>,
    microphone: Option<String>,
    operation: u64,
    cancellation: u64,
    audio: Option<PreRoll>,
    _overlay: Option<crate::overlay::PendingRecordingOverlay>,
}

fn route(settings: &AppSettings, binding: &str) -> SttModelSelection {
    use crate::settings::TranscriptionProvider::*;
    if let Some(selection) = settings.transcription_profile_by_binding(binding)
        .and_then(|profile| profile.stt_model_selection_override.as_ref()) {
        return selection.clone();
    }
    let provider = settings.transcription_provider;
    let model = match provider {
        Local => &settings.selected_model,
        RemoteSoniox => &settings.soniox_model,
        RemoteDeepgram => &settings.deepgram_model,
        RemoteOpenAiCompatible => &settings.remote_stt.model_id,
    };
    SttModelSelection {
        provider, model_id: model.clone(), provider_preset: settings.remote_stt.provider_preset.clone(),
    }
}

impl SharedPress {
    pub(super) fn new(settings: &AppSettings, hold: &str, toggle: &str) -> Self {
        Self {
            hold: hold.into(), toggle: toggle.into(),
            shortcut: settings.bindings[hold].current_binding.clone(),
            active_profile: settings.active_profile_id.clone(),
            route: route(settings, hold),
            endpoint: settings.remote_stt.base_url.clone(),
            channel: settings.selected_channel,
            microphone: settings.selected_microphone.clone(),
            operation: session_manager::upcoming_operation_id(),
            cancellation: CANCELLED.load(Ordering::Acquire),
            audio: None,
            _overlay: None,
        }
    }

    pub(super) fn arm(&mut self, app: &AppHandle) {
        if self.admissible() {
            self.audio = app.state::<Arc<AudioRecordingManager>>().begin_preroll(self.operation);
            self._overlay = crate::overlay::show_pending_recording_overlay(app);
        }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancellation != CANCELLED.load(Ordering::Acquire)
    }

    pub(crate) fn capture_cancelled(&self, manager: &AudioRecordingManager) -> bool {
        self.cancelled() || self.audio.as_ref().is_some_and(|audio| manager.was_cancelled_since(audio.generation))
    }

    pub(crate) fn admissible(&self) -> bool {
        !self.cancelled() && self.operation == session_manager::upcoming_operation_id()
    }

    pub(crate) fn accepts(&self, binding: &str, settings: &AppSettings) -> bool {
        self.admissible() && self.matches(self.operation, binding, settings)
    }

    fn matches(&self, operation: u64, binding: &str, settings: &AppSettings) -> bool {
        self.operation == operation && self.hold == binding
            && self.active_profile == settings.active_profile_id
            && self.channel == settings.selected_channel
            && self.microphone == settings.selected_microphone
            && self.endpoint == settings.remote_stt.base_url
            && self.route == route(settings, binding)
            && crate::shortcut::shared_toggle(settings, binding) == Some(self.toggle.as_str())
            && settings.bindings[binding].current_binding == self.shortcut
    }

    pub(crate) fn owner(&self, operation: u64, binding: &str, settings: &AppSettings) -> Option<u64> {
        let audio = self.audio.as_ref()?;
        (self.matches(operation, binding, settings) && !self.cancelled()).then_some(audio.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HOLD: &str = "transcribe_profile_1";
    const TAP: &str = "transcribe_default";

    fn shared_settings() -> AppSettings {
        let mut settings = crate::settings::get_default_settings();
        settings.allow_shared_profile_shortcuts = true;
        settings.push_to_talk = false;
        settings.auto_shortcut_activation = false;
        settings.bindings.get_mut(TAP).unwrap().current_binding = "Control+F8".into();
        let mut hold = settings.bindings[TAP].clone();
        hold.id = HOLD.into();
        settings.bindings.insert(HOLD.into(), hold);
        settings.transcription_profiles = vec![serde_json::from_value(serde_json::json!({
            "id": "profile_1", "name": "hold", "language": "auto",
            "translate_to_english": false, "push_to_talk": true
        })).unwrap()];
        settings
    }

    #[test]
    fn only_a_hold_start_receives_the_press_even_when_release_is_already_queued() {
        use super::super::{InputEvent, QueuedInput, SharedGesture, ShortcutActivation, RELEASE_GRACE};
        use std::time::{Duration, Instant};
        let settings = shared_settings();
        let at = Instant::now();
        for ms in [299, 300, 301] {
            let release = at + Duration::from_millis(ms);
            let mut gesture = SharedGesture {
                press: Some(Box::new(SharedPress::new(&settings, HOLD, TAP))),
                down: QueuedInput { received_at: at, event: InputEvent {
                    binding_id: HOLD.into(), hotkey_string: "Control+F8".into(),
                    is_pressed: true, mode: ShortcutActivation::PushToTalk,
                    hold_threshold: Duration::from_millis(300), external: false,
                }},
                toggle: TAP.into(), release: Some(release), suppressed: false, dispatched: false,
            };
            let mut edges = Vec::new();
            gesture.dispatch_due(release + RELEASE_GRACE, |edge, press| {
                edges.push((edge.event.is_pressed, press.is_some()));
            });
            assert_eq!(edges, [(true, ms >= 300), (false, false)]);
            assert!(gesture.press.is_none());
        }
    }

    #[test]
    fn only_the_original_hold_route_device_and_operation_match() {
        let settings = shared_settings();
        let press = SharedPress::new(&settings, HOLD, TAP);
        let id = press.operation;
        assert!(press.matches(id, HOLD, &settings));
        assert!(!press.matches(id, TAP, &settings));
        assert!(!press.matches(id + 1, HOLD, &settings));
        let changes: &[fn(&mut AppSettings)] = &[
            |s| s.active_profile_id = "profile_1".into(),
            |s| s.transcription_profiles.clear(),
            |s| s.transcription_profiles[0].auto_shortcut_activation = true,
            |s| s.transcription_profiles[0].stt_model_selection_override = Some(SttModelSelection {
                provider: crate::settings::TranscriptionProvider::RemoteSoniox,
                model_id: "stt-rt-test".into(), provider_preset: String::new(),
            }),
            |s| s.selected_microphone = Some("different".into()),
            |s| s.selected_channel = Some(2),
            |s| s.remote_stt.base_url = "https://different.invalid".into(),
            |s| s.allow_shared_profile_shortcuts = false,
            |s| s.bindings.get_mut(TAP).unwrap().current_binding.clear(),
        ];
        for change in changes {
            let mut changed = settings.clone();
            change(&mut changed);
            assert!(!press.matches(id, HOLD, &changed));
        }
    }
}
