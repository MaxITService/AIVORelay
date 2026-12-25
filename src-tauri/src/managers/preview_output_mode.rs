use crate::active_app::ActiveAppContext;
use serde::Serialize;
use specta::Type;
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Emitter, Manager};

const PREVIEW_WINDOW_LABEL: &str = "soniox_live_preview";
const EVENT_KEBAB: &str = "preview-output-mode-state";
const EVENT_SNAKE: &str = "preview_output_mode_state";

#[derive(Serialize, Clone, Debug, Default, Type)]
pub struct PreviewOutputModeStatePayload {
    pub active: bool,
    pub recording: bool,
    pub processing_llm: bool,
    pub flush_visible: bool,
    pub is_realtime: bool,
    pub binding_id: Option<String>,
    pub profile_id: Option<String>,
    pub error_message: Option<String>,
}

/// The user's edit of text that the running live session has already returned.
/// The session keeps returning its whole text, so the edited part is replaced here.
#[derive(Clone, Debug, Default, PartialEq)]
struct LiveSessionEdit {
    kept: String,
    seen: String,
}

impl LiveSessionEdit {
    fn apply(&self, session_text: &str) -> String {
        let seen = self.seen.trim();
        let session_text = session_text.trim_start();
        let rest = session_text
            .strip_prefix(seen)
            .unwrap_or_else(|| crate::actions::preview_text_after_words(session_text, seen));
        let kept = self.kept.trim_end();
        if kept.is_empty() {
            return rest.trim_start().to_string();
        }
        let attaches = rest
            .chars()
            .next()
            .is_none_or(|ch| ch.is_whitespace() || matches!(ch, '.' | ',' | '!' | '?' | ';' | ':'));
        format!("{kept}{}{rest}", if attaches { "" } else { " " })
    }
}

#[derive(Clone, Debug, Default)]
struct PreviewOutputModeRuntime {
    active: bool,
    recording: bool,
    processing_llm: bool,
    is_realtime: bool,
    binding_id: Option<String>,
    profile_id: Option<String>,
    active_app_context: Option<ActiveAppContext>,
    recording_prefix_text: String,
    live_session_edit: Option<LiveSessionEdit>,
    output_settings: Option<crate::settings::ResolvedOutputSettings>,
    error_message: Option<String>,
}

impl PreviewOutputModeRuntime {
    fn to_payload(&self) -> PreviewOutputModeStatePayload {
        PreviewOutputModeStatePayload {
            active: self.active,
            recording: self.recording,
            processing_llm: self.processing_llm,
            flush_visible: self.active,
            is_realtime: self.is_realtime,
            binding_id: self.binding_id.clone(),
            profile_id: self.profile_id.clone(),
            error_message: self.error_message.clone(),
        }
    }
}

static PREVIEW_OUTPUT_MODE_STATE: LazyLock<Mutex<PreviewOutputModeRuntime>> =
    LazyLock::new(|| Mutex::new(PreviewOutputModeRuntime::default()));

fn emit_state_update(app: &AppHandle, payload: &PreviewOutputModeStatePayload) {
    let _ = app.emit(EVENT_KEBAB, payload.clone());
    let _ = app.emit(EVENT_SNAKE, payload.clone());
    if let Some(window) = app.get_webview_window(PREVIEW_WINDOW_LABEL) {
        let _ = window.emit(EVENT_KEBAB, payload.clone());
        let _ = window.emit(EVENT_SNAKE, payload.clone());
    }
}

fn update_state<F>(app: &AppHandle, updater: F)
where
    F: FnOnce(&mut PreviewOutputModeRuntime),
{
    let payload = {
        let mut guard = match PREVIEW_OUTPUT_MODE_STATE.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        updater(&mut guard);
        guard.to_payload()
    };
    emit_state_update(app, &payload);
}

pub fn activate_session(
    app: &AppHandle,
    binding_id: String,
    profile_id: Option<String>,
    active_app_context: Option<ActiveAppContext>,
    is_realtime: bool,
    recording_prefix_text: String,
    output_settings: crate::settings::ResolvedOutputSettings,
) {
    update_state(app, move |state| {
        if !state.active || state.binding_id.as_deref() != Some(binding_id.as_str()) {
            state.output_settings = Some(output_settings);
        }
        state.active = true;
        state.recording = true;
        state.processing_llm = false;
        state.is_realtime = is_realtime;
        state.binding_id = Some(binding_id);
        state.profile_id = profile_id;
        state.active_app_context = active_app_context;
        state.recording_prefix_text = recording_prefix_text;
        state.live_session_edit = None;
        state.error_message = None;
    });
}

pub(crate) fn output_settings() -> Option<crate::settings::ResolvedOutputSettings> {
    PREVIEW_OUTPUT_MODE_STATE.lock().ok()?.output_settings.clone()
}

pub fn deactivate_session(app: &AppHandle) {
    update_state(app, |state| {
        *state = PreviewOutputModeRuntime::default();
    });
}

pub fn set_recording(app: &AppHandle, recording: bool) {
    update_state(app, move |state| {
        if state.active {
            state.recording = recording;
        }
    });
}

pub fn set_recording_prefix_text(app: &AppHandle, recording_prefix_text: String) {
    update_state(app, move |state| {
        if state.active {
            state.recording_prefix_text = recording_prefix_text;
            state.live_session_edit = None;
        }
    });
}

/// Keep `text` as the Preview content; `seen` is what the running session returned so far.
pub fn edit_live_session(app: &AppHandle, text: &str, seen: String) {
    update_state(app, move |state| {
        if state.active {
            let kept = match text.strip_prefix(state.recording_prefix_text.trim_end()) {
                Some(kept) => kept.trim_start().to_string(),
                None => {
                    state.recording_prefix_text = text.to_string();
                    String::new()
                }
            };
            state.live_session_edit = Some(LiveSessionEdit { kept, seen });
        }
    });
}

/// The running session's text with the user's Preview edits applied.
pub fn edited_session_text(session_text: String) -> String {
    match PREVIEW_OUTPUT_MODE_STATE.lock() {
        Ok(state) if state.active => match &state.live_session_edit {
            Some(edit) => edit.apply(&session_text),
            None => session_text,
        },
        _ => session_text,
    }
}

/// Full Preview text and its live tail for a session that reports its whole text each time.
pub fn preview_text_for_session(committed: &str, tentative: &str) -> (String, String) {
    let session_text = edited_session_text(committed.to_string());
    // The edit may also cover text that is not committed yet, such as after Clear.
    let tentative = edited_session_text(format!("{committed}{tentative}"))
        .strip_prefix(session_text.as_str())
        .unwrap_or(tentative)
        .to_string();
    let prefix = recording_prefix_text();
    let prefix = prefix.trim_end();
    if prefix.is_empty() {
        return (session_text, tentative);
    }
    (format!("{prefix} {}", session_text.trim_start()), tentative)
}

pub fn set_processing_llm(app: &AppHandle, processing_llm: bool) {
    update_state(app, move |state| {
        if state.active {
            state.processing_llm = processing_llm;
        }
    });
}

pub fn set_error(app: &AppHandle, error_message: Option<String>) {
    update_state(app, move |state| {
        if state.active {
            state.error_message = error_message;
        }
    });
}

pub fn get_state_payload() -> PreviewOutputModeStatePayload {
    PREVIEW_OUTPUT_MODE_STATE
        .lock()
        .map(|state| state.to_payload())
        .unwrap_or_default()
}

pub fn is_active() -> bool {
    PREVIEW_OUTPUT_MODE_STATE
        .lock()
        .map(|state| state.active)
        .unwrap_or(false)
}

pub fn is_active_for_binding(binding_id: &str) -> bool {
    PREVIEW_OUTPUT_MODE_STATE
        .lock()
        .map(|state| {
            state.active
                && state
                    .binding_id
                    .as_deref()
                    .map(|id| id == binding_id)
                    .unwrap_or(false)
        })
        .unwrap_or(false)
}

pub fn current_profile_and_active_app_context() -> (Option<String>, Option<ActiveAppContext>) {
    PREVIEW_OUTPUT_MODE_STATE
        .lock()
        .map(|state| (state.profile_id.clone(), state.active_app_context.clone()))
        .unwrap_or_default()
}

pub fn recording_prefix_text() -> String {
    PREVIEW_OUTPUT_MODE_STATE
        .lock()
        .map(|state| state.recording_prefix_text.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(kept: &str, seen: &str) -> LiveSessionEdit {
        LiveSessionEdit { kept: kept.into(), seen: seen.into() }
    }

    #[test]
    fn edited_live_text_is_not_repeated_by_the_full_session_text() {
        assert_eq!(edit("Hello worl ", "Hello world.").apply("Hello world. Next one."), "Hello worl Next one.");
        assert_eq!(edit("", "Hello world.").apply("Hello world. Next one."), "Next one.");
        assert_eq!(edit("Hello worl ", "Hello world.").apply("Hello world."), "Hello worl");
    }

    #[test]
    fn edited_live_text_survives_a_revised_session_text() {
        assert_eq!(edit("Hello worl ", "hello world").apply("Hello, world. Next one."), "Hello worl Next one.");
    }
}
