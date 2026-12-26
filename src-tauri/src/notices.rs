//! Active failures are separate from the frontend's immutable session history.
//! Events and snapshots carry a revision; rows have unique IDs for safe dismissal.
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct Notice {
    pub id: u64,
    pub source: String,
    pub level: String,
    pub title: String,
    pub title_key: Option<String>,
    pub detail: Option<String>,
    pub target: Option<String>,
    pub generation: u64,
}
#[derive(Clone, Default, Serialize, Type)]
pub struct NoticeSnapshot {
    pub revision: u64,
    pub notices: Vec<Notice>,
    pub raised: Option<Notice>,
    pub open_requested: bool,
}
#[derive(Default)]
struct Inner {
    snapshot: NoticeSnapshot,
    next_id: u64,
    runs: HashMap<String, u64>,
}
#[derive(Default)]
pub struct NoticeStore(Mutex<Inner>);

impl Inner {
    fn begin(&mut self, source: &str, generation: u64) {
        self.runs.insert(source.into(), generation);
    }
    fn raise(&mut self, mut notice: Notice, generation: Option<u64>) -> bool {
        let current = self.runs.get(&notice.source).copied().unwrap_or(0);
        if generation.is_some_and(|value| value != current) { return false; }
        self.next_id += 1;
        notice.id = self.next_id;
        notice.generation = current;
        self.snapshot.notices.retain(|old| old.source != notice.source);
        self.snapshot.notices.insert(0, notice.clone());
        self.snapshot.notices.truncate(100);
        self.snapshot.revision += 1;
        self.snapshot.raised = Some(notice);
        true
    }
    fn remove(&mut self, predicate: impl Fn(&Notice) -> bool) -> bool {
        let before = self.snapshot.notices.len();
        self.snapshot.notices.retain(|notice| !predicate(notice));
        if self.snapshot.notices.len() == before { return false; }
        self.snapshot.revision += 1;
        self.snapshot.raised = None;
        true
    }
    fn succeed(&mut self, source: &str, generation: u64) -> bool {
        if self.runs.get(source) != Some(&generation) { return false; }
        // A warning raised by this run remains even if it delivered usable text.
        self.remove(|notice| notice.source == source && notice.generation < generation)
    }
}
fn update(app: &AppHandle, change: impl FnOnce(&mut Inner) -> bool) {
    let Some(store) = app.try_state::<NoticeStore>() else { return; };
    let changed = {
        let mut inner = store.0.lock().unwrap_or_else(|e| e.into_inner());
        let changed = change(&mut inner);
        if changed { let _ = app.emit("active-notices-changed", inner.snapshot.clone()); }
        changed
    };
    // Never enter tray code while holding the notice lock.
    if changed { crate::tray::refresh_tray_icon(app); }
}
pub fn begin(app: &AppHandle, source: &str, generation: u64) {
    update(app, |inner| { inner.begin(source, generation); false });
}
pub fn begin_next(app: &AppHandle, source: &str) -> u64 {
    let Some(store) = app.try_state::<NoticeStore>() else { return 0; };
    let mut inner = store.0.lock().unwrap_or_else(|e| e.into_inner());
    let generation = inner.runs.get(source).copied().unwrap_or(0) + 1;
    inner.begin(source, generation);
    generation
}
pub fn succeed(app: &AppHandle, source: &str, generation: u64) {
    update(app, |inner| inner.succeed(source, generation));
}
pub fn raise(app: &AppHandle, source: &str, generation: Option<u64>, level: &str,
    title: &str, title_key: Option<&str>, detail: Option<String>, target: Option<&str>) {
    let _ = raise_with_id(app, source, generation, level, title, title_key, detail, target);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeNoticePhase {
    Error,
    Message,
}

impl NativeNoticePhase {
    pub(crate) fn state_name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Message => "message",
        }
    }
}

/// Decide whether a notice should be presented through the native overlay pill.
pub(crate) fn native_notice_phase(
    native_overlay_active: bool,
    webviews_disabled: bool,
    on_demand: bool,
    main_window_visible: bool,
    source: &str,
    level: &str,
    show_native_overlay: bool,
) -> Option<NativeNoticePhase> {
    if !show_native_overlay || !native_overlay_active || source.starts_with("ui:") {
        return None;
    }
    if !(webviews_disabled || (on_demand && !main_window_visible)) {
        return None;
    }
    match level {
        "error" => Some(NativeNoticePhase::Error),
        "warning" => Some(NativeNoticePhase::Message),
        _ => None,
    }
}

/// Resolve localized single-line text for a native notice pill, falling back to
/// the English title when no compiled locale string exists for `title_key`.
pub(crate) fn resolve_native_notice_text(
    locale: &str,
    title: &str,
    title_key: Option<&str>,
) -> String {
    let lookup_key = match title_key {
        // webview_on_demand stores the body key for paste-error; prefer the short title.
        Some("errors.elevatedClipboardCopied") => Some("errors.elevatedClipboardTitle"),
        Some("errors.pasteFailed") => Some("errors.pasteFailedTitle"),
        Some("errors.elevationBlocked") => Some("errors.elevationBlockedTitle"),
        Some("notices.duplicateShortcutRemoved") => Some("notices.duplicateShortcutRemovedTitle"),
        // build.rs compiles these under shorter names.
        Some(key) => ["overlay.errors.", "modelSelector.", "settings.spokenLanguage."]
            .iter()
            .find_map(|prefix| key.strip_prefix(prefix))
            .or(Some(key)),
        None => None,
    };
    if let Some(key) = lookup_key {
        let localized = crate::native_overlay::text(locale, key);
        if !localized.is_empty() {
            return localized.to_string();
        }
    }
    title.to_string()
}

pub fn raise_with_id(app: &AppHandle, source: &str, generation: Option<u64>, level: &str,
    title: &str, title_key: Option<&str>, detail: Option<String>, target: Option<&str>) -> Option<u64> {
    raise_with_id_internal(app, source, generation, level, title, title_key, detail, target, true)
}

/// Variant for callers (such as `show_error_overlay_internal`) that present their
/// own overlay directly and must not also trigger the generic notice pill.
pub(crate) fn raise_with_id_without_native_overlay(app: &AppHandle, source: &str, generation: Option<u64>,
    level: &str, title: &str, title_key: Option<&str>, detail: Option<String>, target: Option<&str>) -> Option<u64> {
    raise_with_id_internal(app, source, generation, level, title, title_key, detail, target, false)
}

fn raise_with_id_internal(app: &AppHandle, source: &str, generation: Option<u64>, level: &str,
    title: &str, title_key: Option<&str>, detail: Option<String>, target: Option<&str>,
    show_native_overlay: bool) -> Option<u64> {
    let mut raised_id = None;
    update(app, |inner| {
        let changed = inner.raise(Notice { id: 0, source: source.into(), level: level.into(),
            title: title.into(), title_key: title_key.map(str::to_string), detail,
            target: target.map(str::to_string), generation: 0 }, generation);
        if changed { raised_id = Some(inner.next_id); }
        changed
    });
    if let Some(id) = raised_id {
        if show_native_overlay
            && native_notice_phase(
                crate::native_overlay::active(),
                crate::webview_mode::webviews_disabled(),
                crate::webview_mode::on_demand(),
                false,
                source,
                level,
                true,
            )
            .is_some()
        {
            crate::overlay::schedule_native_notice_overlay(app, source, level, title, title_key);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            // IDs protect a newer warning of the same source from the old timer.
            dismiss_by_id(&app, id);
        });
    }
    raised_id
}

pub fn dismiss_by_id(app: &AppHandle, id: u64) {
    update(app, |inner| inner.remove(|notice| notice.id == id));
    crate::tray::dismiss_notice_error(app, id);
}
pub fn request_open(app: &AppHandle) {
    if let Some(store) = app.try_state::<NoticeStore>() {
        let mut inner = store.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.snapshot.open_requested = true;
    }
    let _ = app.emit("open-active-notices", ());
}
pub fn headline(app: &AppHandle, locale: &str) -> Option<(String, bool)> {
    let store = app.try_state::<NoticeStore>()?;
    let inner = store.0.lock().unwrap_or_else(|e| e.into_inner());
    inner.snapshot.notices.iter().find(|n| n.level == "error")
        .or(inner.snapshot.notices.first()).map(|n| (
            resolve_native_notice_text(locale, &n.title, n.title_key.as_deref()), n.level == "error"))
}
#[tauri::command]
#[specta::specta]
pub fn get_active_notices(app: AppHandle) -> NoticeSnapshot {
    let store = app.state::<NoticeStore>();
    let mut inner = store.0.lock().unwrap_or_else(|e| e.into_inner());
    let snapshot = NoticeSnapshot { raised: None, ..inner.snapshot.clone() };
    inner.snapshot.open_requested = false;
    snapshot
}
#[tauri::command]
#[specta::specta]
pub fn dismiss_active_notice(app: AppHandle, id: u64) {
    dismiss_by_id(&app, id);
}
#[tauri::command]
#[specta::specta]
pub fn publish_ui_notice(app: AppHandle, source: String, level: String, title: String, detail: Option<String>) {
    if !matches!(level.as_str(), "error" | "warning") { return; }
    raise(&app, &format!("ui:{source}"), None, &level, &title, None, detail, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn notice(source: &str) -> Notice {
        Notice { id: 0, source: source.into(), level: "error".into(), title: "failure".into(),
            title_key: None, detail: None, target: None, generation: 0 }
    }
    #[test]
    fn dismissing_old_row_does_not_remove_same_error_raised_again() {
        let mut inner = Inner::default();
        inner.raise(notice("dictation"), None);
        let old_id = inner.snapshot.notices[0].id;
        inner.raise(notice("dictation"), None);
        assert!(!inner.remove(|n| n.id == old_id));
        assert_eq!(inner.snapshot.notices.len(), 1);
    }
    #[test]
    fn old_run_cannot_clear_or_replace_newer_failure() {
        let mut inner = Inner::default();
        inner.begin("file", 1);
        inner.begin("file", 2);
        inner.raise(notice("file"), Some(2));
        assert!(!inner.succeed("file", 1));
        assert!(!inner.raise(notice("file"), Some(1)));
        assert_eq!(inner.snapshot.notices.len(), 1);
    }
    #[test]
    fn success_clears_old_problem_but_preserves_current_warning() {
        let mut inner = Inner::default();
        inner.raise(notice("model"), None);
        inner.raise(notice("file"), None);
        inner.begin("model", 1);
        assert!(inner.succeed("model", 1));
        assert_eq!(inner.snapshot.notices[0].source, "file");
        inner.begin("file", 1);
        inner.raise(notice("file"), Some(1));
        assert!(!inner.succeed("file", 1));
    }

    #[test]
    fn native_notice_routing_and_dedup_decisions() {
        // Dictation-only mode: error -> Error pill, warning -> Message pill.
        assert_eq!(
            native_notice_phase(true, true, false, false, "model", "error", true),
            Some(NativeNoticePhase::Error)
        );
        assert_eq!(
            native_notice_phase(true, true, false, false, "postprocess", "warning", true),
            Some(NativeNoticePhase::Message)
        );
        // On-demand mode: only when the main window is not visible.
        assert_eq!(
            native_notice_phase(true, false, true, false, "model", "error", true),
            Some(NativeNoticePhase::Error)
        );
        assert_eq!(
            native_notice_phase(true, false, true, true, "model", "error", true),
            None
        );
        // Normal mode (even with native overlay enabled): main WebView handles notices.
        assert_eq!(
            native_notice_phase(true, false, false, false, "model", "error", true),
            None
        );
        // Dedup: show_error_overlay_internal passes show_native_overlay = false.
        assert_eq!(
            native_notice_phase(true, true, false, false, "dictation", "error", false),
            None
        );
        // Dedup: UI-originated notices never route to the native pill.
        assert_eq!(
            native_notice_phase(true, true, false, false, "ui:toast", "error", true),
            None
        );
        // Inactive native overlay or unknown level -> None.
        assert_eq!(
            native_notice_phase(false, true, false, false, "model", "error", true),
            None
        );
        assert_eq!(
            native_notice_phase(true, true, false, false, "model", "info", true),
            None
        );
    }

    #[test]
    fn native_notice_text_uses_title_key_and_falls_back_to_english_title() {
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("errors.noModelSelectedTitle")),
            if cfg!(windows) { "No Model Selected" } else { "Fallback" }
        );
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("errors.cli.fallback_used")),
            if cfg!(windows) { "API fallback used" } else { "Fallback" }
        );
        // Body keys from webview_on_demand map to their short titles.
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("errors.elevatedClipboardCopied")),
            if cfg!(windows) { "Transcript ready to paste manually" } else { "Fallback" }
        );
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("errors.pasteFailed")),
            if cfg!(windows) { "Failed to Paste Text" } else { "Fallback" }
        );
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("errors.elevationBlocked")),
            if cfg!(windows) { "Windows blocked text insertion" } else { "Fallback" }
        );
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("notices.duplicateShortcutRemoved")),
            if cfg!(windows) { "Duplicate shortcut removed" } else { "Fallback" }
        );
        // Overlay error titles are stored with their full key.
        assert_eq!(
            resolve_native_notice_text("en", "Fallback", Some("overlay.errors.auth.title")),
            if cfg!(windows) { crate::native_overlay::text("en", "auth.title") } else { "Fallback" }
        );
        // Unknown or missing key falls back to the English title.
        assert_eq!(
            resolve_native_notice_text("ru", "Custom English title", Some("errors.doesNotExist")),
            "Custom English title"
        );
        assert_eq!(
            resolve_native_notice_text("ru", "Custom English title", None),
            "Custom English title"
        );
        #[cfg(windows)]
        {
            // Non-English locales resolve localized strings when present.
            let ru = resolve_native_notice_text("ru", "No model selected", Some("errors.noModelSelectedTitle"));
            assert!(!ru.is_empty());
            assert_ne!(ru, "No Model Selected");
        }
    }
}
