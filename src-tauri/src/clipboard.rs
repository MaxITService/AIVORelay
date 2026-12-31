use crate::input::{self, EnigoState};
use crate::settings::{get_settings, AutoSubmitKey, ClipboardHandling, OutputWhitespaceMode, PasteMethod, ResolvedOutputSettings};
use crate::smart_spacing;
use enigo::{Direction, Enigo, Key, Keyboard};
use log::{debug, info, warn};
use once_cell::sync::Lazy;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

#[cfg(target_os = "linux")]
use crate::settings::TypingTool;
#[cfg(target_os = "linux")]
use crate::utils::{is_gnome_wayland, is_kde_wayland, is_wayland};
use std::process::Command;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;

// Ctrl+V only queues work in the target application. Keep transcription text
// available long enough for a busy target to read it before another chunk or
// the user's original clipboard replaces it.
const CLIPBOARD_CONSUMER_GRACE: Duration = Duration::from_millis(200);

// Windows clipboard history observes clipboard updates asynchronously. Keep a
// history-eligible final transcript current briefly before restoring the
// user's previous clipboard so Win+V can capture the complete text once.
#[cfg(target_os = "windows")]
const CLIPBOARD_HISTORY_CAPTURE_GRACE: Duration = Duration::from_millis(200);

struct StreamingPasteSession {
    operation_id: u64,
    paste_method: PasteMethod,
    clipboard_handling: ClipboardHandling,
    paste_delay_ms: u64,
    check_active_window: bool,
    convert_lf_to_crlf: bool,
    exclude_final_from_history: bool,
    text_backup: String,
    #[cfg(not(target_os = "windows"))]
    image_backup: ClipboardImageBackup,
    #[cfg(target_os = "linux")]
    primary_backup: Option<crate::primary_selection::PrimaryBackup>,
    last_clipboard_paste_sent_at: Option<Instant>,
    #[cfg(not(target_os = "windows"))]
    clipboard_paste_attempted: bool,
    #[cfg(target_os = "windows")]
    last_clipboard_sequence: Option<u32>,
    #[cfg(target_os = "windows")]
    advanced_backup: Option<win_clipboard::ClipboardBackup>,
}

static STREAMING_PASTE_SESSION: Lazy<Mutex<Option<StreamingPasteSession>>> =
    Lazy::new(|| Mutex::new(None));

/// Live chunks never lose text afterwards: their trailing whitespace is held
/// back and resolved once at finalization, so no deleting keystrokes are needed.
/// `Preserve` bypasses the hold entirely and inserts chunks unchanged.
#[derive(Debug, Default)]
struct HeldTrailingWhitespace {
    tail: String,
    saw_text: bool,
}

impl HeldTrailingWhitespace {
    /// Returns the part of `held tail + chunk` that may be inserted now.
    fn push(&mut self, mode: OutputWhitespaceMode, chunk: String) -> String {
        if mode == OutputWhitespaceMode::Preserve || chunk.is_empty() {
            return chunk;
        }
        self.saw_text = true;
        let mut text = std::mem::take(&mut self.tail);
        text.push_str(&chunk);
        let body_len = text.trim_end_matches(char::is_whitespace).len();
        self.tail = text.split_off(body_len);
        text
    }

    /// Mirrors `apply_output_whitespace_policy`'s trailing rules for the held tail.
    fn resolve(&mut self, mode: OutputWhitespaceMode) -> String {
        let tail = std::mem::take(&mut self.tail);
        match mode {
            OutputWhitespaceMode::Preserve => tail,
            OutputWhitespaceMode::RemoveIfPresent => String::new(),
            OutputWhitespaceMode::AddIfMissing if tail.is_empty() && self.saw_text => " ".to_string(),
            OutputWhitespaceMode::AddIfMissing => tail,
        }
    }
}

struct DictationOutputSession {
    operation_id: u64,
    settings: ResolvedOutputSettings,
    delivered: bool,
    failed: bool,
    chunk_error: Option<String>,
    // Captured at recording start: cancellation must never turn a protected
    // chunk into an ordinary paste when its live buffer disappears.
    live_buffer_required: bool,
    held_whitespace: HeldTrailingWhitespace,
}

impl DictationOutputSession {
    fn record_chunk_result(&mut self, result: &Result<(), String>, has_text: bool) {
        self.failed |= result.is_err();
        if let Err(error) = result {
            self.chunk_error.get_or_insert_with(|| error.clone());
        }
        self.delivered |= result.is_ok() && has_text && self.settings.paste_method != PasteMethod::None;
    }
}

/// The newest recording owns live chunks. An older operation may still have its
/// final delivery queued on the output worker after a synchronous wait timed out,
/// so its captured settings stay available until that delivery consumes them.
#[derive(Default)]
struct DictationOutputSessions {
    current_operation_id: Option<u64>,
    sessions: Vec<DictationOutputSession>,
}

/// Error text of a live paste that stopped because the foreground window was no longer the target.
/// `live_output_buffer` compares against it to tell this pause from a real failure.
pub(crate) const TARGET_WINDOW_CHANGED_ERROR: &str =
    "Streaming paste was interrupted because the target window changed";

/// Error of a dictation whose opening key was not pressed at recording start. That failure
/// already has its own notice, so the generic insertion error is not shown again.
pub(crate) const OPENING_KEY_NOT_PRESSED_ERROR: &str =
    "Nothing was inserted because the opening key was not pressed at recording start";

// Bounds entries whose delivery never ran; only a few can be pending at once.
const MAX_DICTATION_OUTPUT_SESSIONS: usize = 4;

impl DictationOutputSessions {
    fn begin(&mut self, operation_id: u64, settings: Option<ResolvedOutputSettings>, live_buffer_required: bool) {
        self.current_operation_id = Some(operation_id);
        self.take(operation_id);
        if let Some(settings) = settings {
            if self.sessions.len() >= MAX_DICTATION_OUTPUT_SESSIONS {
                self.sessions.remove(0);
            }
            self.sessions.push(DictationOutputSession {
                operation_id, settings, delivered: false, failed: false, chunk_error: None,
                live_buffer_required, held_whitespace: HeldTrailingWhitespace::default(),
            });
        }
    }

    fn get(&self, operation_id: u64) -> Option<&DictationOutputSession> {
        self.sessions.iter().find(|session| session.operation_id == operation_id)
    }

    fn get_mut(&mut self, operation_id: u64) -> Option<&mut DictationOutputSession> {
        self.sessions.iter_mut().find(|session| session.operation_id == operation_id)
    }

    fn current(&self) -> Option<&DictationOutputSession> {
        self.get(self.current_operation_id?)
    }

    fn output_for_chunk(&self, operation_id: Option<u64>) -> Option<(u64, ResolvedOutputSettings, bool)> {
        let session = match operation_id {
            Some(id) => self.get(id),
            None => self.current(),
        }?;
        Some((session.operation_id, session.settings.clone(), session.live_buffer_required))
    }

    fn take(&mut self, operation_id: u64) -> Option<DictationOutputSession> {
        let index = self.sessions.iter().position(|session| session.operation_id == operation_id)?;
        Some(self.sessions.remove(index))
    }

    fn cancel_current(&mut self) {
        if let Some(operation_id) = self.current_operation_id.take() {
            self.take(operation_id);
        }
    }

    /// Only whitespace is held, so the dictation itself stays complete without it.
    fn drop_held_whitespace(&mut self, operation_id: u64) {
        if let Some(session) = self.get_mut(operation_id) {
            session.held_whitespace = HeldTrailingWhitespace::default();
        }
    }

    fn release_cloud_live_buffering_for_llm_stream(&mut self, operation_id: u64, live_buffer_required: bool) {
        if let Some(session) = self.get_mut(operation_id) {
            session.settings.active_cloud_live_buffering = false;
            session.live_buffer_required |= live_buffer_required;
        }
    }
}

static DICTATION_OUTPUT_SESSIONS: Lazy<Mutex<DictationOutputSessions>> =
    Lazy::new(|| Mutex::new(DictationOutputSessions::default()));

fn lock_dictation_output_sessions() -> MutexGuard<'static, DictationOutputSessions> {
    DICTATION_OUTPUT_SESSIONS.lock().unwrap_or_else(|error| {
        warn!("Dictation output session lock poisoned; recovering");
        error.into_inner()
    })
}

/// Smart Spacing state of the newest dictation. Kept apart from the output session,
/// which is already consumed when held live text is finally delivered.
struct DictationSpacing {
    operation_id: u64,
    language: String,
    /// Whether the first live chunk has already been fitted.
    started: bool,
    /// Fit of the first live chunk until it reaches the target; a paused paste retries it.
    pending: Option<(String, smart_spacing::Fitted)>,
    /// Text after the caret, known once a live dictation was fitted to a readable field.
    after: Option<String>,
    /// Tail of the live text that reached the target; `None` when it is not fitted.
    delivered: Option<String>,
}

static DICTATION_SPACING: Mutex<Option<DictationSpacing>> = Mutex::new(None);

fn lock_dictation_spacing() -> MutexGuard<'static, Option<DictationSpacing>> {
    DICTATION_SPACING.lock().unwrap_or_else(|error| error.into_inner())
}

/// Starts the Smart Spacing state of a new dictation.
pub(crate) fn begin_dictation_spacing(operation_id: u64, language: String) {
    *lock_dictation_spacing() = Some(DictationSpacing {
        operation_id, language, started: false, pending: None, after: None, delivered: None,
    });
}

/// Replaces the language of a dictation once the spoken one is detected.
pub(crate) fn set_dictation_spacing_language(operation_id: u64, language: String) {
    if let Some(spacing) = lock_dictation_spacing()
        .as_mut()
        .filter(|spacing| spacing.operation_id == operation_id)
    {
        spacing.language = language;
    }
}

fn dictation_spacing_language(operation_id: u64) -> String {
    lock_dictation_spacing()
        .as_ref()
        .filter(|spacing| spacing.operation_id == operation_id)
        .map_or_else(|| "auto".to_string(), |spacing| spacing.language.clone())
}

/// Smart Spacing applies only where the text lands in the field that was read: not through
/// a script, and not after a key that opens another field first.
fn smart_spacing_applies(settings: &ResolvedOutputSettings) -> bool {
    !matches!(settings.paste_method, PasteMethod::None | PasteMethod::ExternalScript)
        && settings.before_insert_key.is_empty()
        && settings.recording_start_key.is_empty()
}

/// Sends the keys a fit needs before its text. Each is sent once, so a paused live
/// paste can be retried.
fn send_smart_spacing_keys(app: &AppHandle, fitted: &mut smart_spacing::Fitted) -> Result<(), String> {
    // The field read can block, so sample modifiers after it returns.
    if fitted.erase_before > 0
        && (!smart_spacing::own_text_still_before_caret() || input::modifiers_held())
    {
        if let Some(without_erase) = fitted.without_erase.take() {
            *fitted = *without_erase;
        }
        fitted.erase_before = 0;
    }
    if fitted.erase_before > 0 {
        send_output_key(app, "backspace")?;
        fitted.erase_before = 0;
    }
    // With a modifier held, the space stays in the pasted text instead.
    if fitted.type_leading_space && !input::modifiers_held() {
        if let Some(rest) = fitted.text.strip_prefix(' ') {
            send_output_key(app, "space")?;
            fitted.text = rest.to_string();
        }
        fitted.type_leading_space = false;
    }
    Ok(())
}

/// The text to paste instead of the first live chunk of a dictation, if Smart Spacing
/// changes it. Call with the output lock held, right before pasting.
fn fit_first_live_chunk(
    app: &AppHandle,
    operation_id: u64,
    settings: Option<&ResolvedOutputSettings>,
    chunk: &str,
) -> Result<Option<String>, String> {
    let mut guard = lock_dictation_spacing();
    let Some(spacing) = guard.as_mut().filter(|spacing| spacing.operation_id == operation_id) else {
        return Ok(None);
    };
    if !spacing.started {
        if chunk.trim().is_empty() {
            return Ok(None);
        }
        spacing.started = true;
        let app_settings = get_settings(app);
        if !app_settings.smart_spacing_enabled {
            return Ok(None);
        }
        if !settings.is_some_and(smart_spacing_applies) {
            smart_spacing::forget_last_paste();
            return Ok(None);
        }
        // A held hotkey would turn Backspace into "delete word".
        let Some(first) = smart_spacing::prepare_stream_first_chunk_for_operation(
            app, operation_id, chunk, !input::modifiers_held(),
            &spacing.language, &app_settings.custom_words,
        ) else {
            return Ok(None);
        };
        if first.fitted.known && !smart_spacing::still_aimed_at_reading() {
            smart_spacing::clear_pending_target();
            return Ok(None);
        }
        spacing.delivered = Some(String::new());
        if first.fitted.known {
            spacing.after = Some(first.after);
            spacing.pending = Some((chunk.to_string(), first.fitted));
        }
    }
    let Some((raw, fitted)) = spacing.pending.as_mut() else {
        return Ok(None);
    };
    if raw != chunk {
        return Ok(None);
    }
    send_smart_spacing_keys(app, fitted)?;
    Ok(Some(fitted.text.clone()))
}

/// Remembers what a fitted live dictation has inserted, for the next dictation.
fn record_live_delivery(operation_id: u64, pasted: &str) {
    let mut guard = lock_dictation_spacing();
    let Some(spacing) = guard.as_mut().filter(|spacing| spacing.operation_id == operation_id) else {
        return;
    };
    spacing.pending = None;
    if let Some(delivered) = spacing.delivered.as_mut() {
        delivered.push_str(pasted);
        let excess = delivered.chars().count().saturating_sub(128);
        if let Some((start, _)) = delivered.char_indices().nth(excess) {
            delivered.drain(..start);
        }
        smart_spacing::remember_stream_paste(delivered);
    }
}

/// A live dictation fitted into the middle of a sentence ends with a space only when a
/// word follows the caret; otherwise the held whitespace stays as it is.
fn fitted_live_trailing(
    operation_id: u64,
    mode: OutputWhitespaceMode,
    final_text: &str,
    held: String,
) -> String {
    let guard = lock_dictation_spacing();
    let after = guard
        .as_ref()
        .filter(|spacing| spacing.operation_id == operation_id)
        .and_then(|spacing| spacing.after.as_deref());
    let Some(after) = after else {
        return held;
    };
    // Line breaks are part of the dictation; in Preserve mode the chunks carried their own spaces.
    if held.contains('\n')
        || (mode == OutputWhitespaceMode::Preserve && final_text.ends_with(char::is_whitespace))
    {
        return held;
    }
    if smart_spacing::needs_trailing_space_after(final_text.trim_end(), after) {
        " ".to_string()
    } else {
        String::new()
    }
}

pub(crate) fn begin_dictation_output_session(
    operation_id: u64,
    settings: Option<ResolvedOutputSettings>,
) {
    // Read the live buffer before taking the output-session lock: delivery
    // takes those locks in the opposite direction while recording success.
    let live_buffer_required = crate::live_output_buffer::enabled(operation_id);
    lock_dictation_output_sessions().begin(operation_id, settings, live_buffer_required);
}

fn current_dictation_output() -> Option<(u64, ResolvedOutputSettings, bool)> {
    lock_dictation_output_sessions().output_for_chunk(None)
}

pub(crate) fn dictation_output_settings(operation_id: u64) -> Option<ResolvedOutputSettings> {
    lock_dictation_output_sessions().get(operation_id).map(|session| session.settings.clone())
}

pub(crate) fn end_dictation_output_session_if_matches(operation_id: u64) {
    lock_dictation_output_sessions().take(operation_id);
    crate::live_output_buffer::cancel_unfinished(operation_id);
    // Runs after every queued insertion, so a completed recording never gets the cancel key.
    crate::early_open::finish_operation(operation_id);
}

/// A finalization that runs while a newer recording or transcription owns the session
/// must not type its trailing whitespace into that recording's window.
pub(crate) fn drop_held_trailing_whitespace(operation_id: u64) {
    lock_dictation_output_sessions().drop_held_whitespace(operation_id);
}

pub(crate) fn dictation_output_is_buffered(operation_id: u64) -> bool {
    dictation_output_settings(operation_id).is_some_and(|settings| settings.buffers_live_session_output())
}

/// Switches a buffered cloud-live recording into live-stream insertion mode once
/// streamed LLM post-processing emits its first piece. Never clears `buffers_external_output()`.
pub(crate) fn release_cloud_live_buffering_for_llm_stream(operation_id: u64) {
    let live_buffer_required = crate::live_output_buffer::enabled(operation_id);
    lock_dictation_output_sessions()
        .release_cloud_live_buffering_for_llm_stream(operation_id, live_buffer_required);
}
// Clipboard-backed paste and selection capture must be one transaction. Always
// acquire this before STREAMING_PASTE_SESSION and Enigo locks.
static CLIPBOARD_TRANSACTION: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

pub(crate) fn lock_clipboard_transaction(
    operation: &str,
) -> Result<MutexGuard<'static, ()>, String> {
    CLIPBOARD_TRANSACTION
        .lock()
        .map_err(|_| format!("Clipboard transaction lock is unavailable while {operation}"))
}

/// Windows-only: Advanced clipboard backup/restore that preserves all formats
#[cfg(target_os = "windows")]
mod win_clipboard {
    use log::{debug, info, warn};
    use std::mem::size_of;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::core::{Free, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
    use windows::Win32::Graphics::Gdi::{
        CopyEnhMetaFileW, CopyMetaFileW, HBITMAP, HENHMETAFILE, HMETAFILE,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, CountClipboardFormats, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData, METAFILEPICT,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GHND};
    use windows::Win32::UI::WindowsAndMessaging::{CopyImage, IMAGE_BITMAP, IMAGE_FLAGS};

    // Captured under the Windows clipboard lock, before paste delays allow external copies.
    // Callers serialize app transactions with CLIPBOARD_TRANSACTION.
    static LAST_WRITE_SEQUENCE: AtomicU32 = AtomicU32::new(0);

    pub fn last_write_sequence() -> u32 {
        LAST_WRITE_SEQUENCE.load(Ordering::Relaxed)
    }

    pub const CLIPBOARD_CHANGED: &str = "The clipboard changed before the paste shortcut could be sent.";

    pub fn check_paste_source() -> Result<(), String> {
        let expected = last_write_sequence();
        if expected == 0 || expected != unsafe { GetClipboardSequenceNumber() } {
            return Err(CLIPBOARD_CHANGED.to_string());
        }
        Ok(())
    }

    // Standard clipboard format IDs (Win32 API constants).
    const CF_BITMAP_ID: u32 = 2;
    const CF_METAFILEPICT_ID: u32 = 3;
    const CF_PALETTE_ID: u32 = 9;
    const CF_ENHMETAFILE_ID: u32 = 14;
    const CF_OWNERDISPLAY_ID: u32 = 0x0080;
    const CF_DSPBITMAP_ID: u32 = 0x0082;
    const CF_DSPMETAFILEPICT_ID: u32 = 0x0083;
    const CF_DSPENHMETAFILE_ID: u32 = 0x008E;

    const CF_HDROP_ID: u32 = 15;

    pub fn holds_text() -> bool {
        unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT_ID).is_ok() }
    }

    /// True when the clipboard holds something other than text or a list of files.
    pub fn holds_cut_object() -> bool {
        unsafe {
            CountClipboardFormats() > 0
                && IsClipboardFormatAvailable(CF_UNICODETEXT_ID).is_err()
                && IsClipboardFormatAvailable(CF_HDROP_ID).is_err()
        }
    }

    /// A typed snapshot of supported clipboard formats.
    /// We only store handle types we can safely duplicate and restore.
    pub struct ClipboardBackup {
        entries: Vec<ClipboardEntry>,
    }

    // SAFETY: The backup exclusively owns duplicated, process-wide GDI
    // handles. It is moved between threads but never accessed concurrently;
    // restoration or cleanup consumes each handle exactly once.
    unsafe impl Send for ClipboardBackup {}

    impl ClipboardBackup {
        pub fn len(&self) -> usize {
            self.entries.len()
        }
    }

    impl Drop for ClipboardBackup {
        fn drop(&mut self) {
            cleanup_entries(std::mem::take(&mut self.entries));
        }
    }

    pub struct RestoreStats {
        pub restored_formats: usize,
        pub failed_formats: usize,
    }

    struct ClipboardEntry {
        format: u32,
        payload: ClipboardPayload,
    }

    enum ClipboardPayload {
        GlobalMemory(Vec<u8>),
        Bitmap(HBITMAP),
        EnhancedMetafile(HENHMETAFILE),
        MetafilePict {
            mm: i32,
            x_ext: i32,
            y_ext: i32,
            metafile: HMETAFILE,
        },
    }

    #[derive(Clone, Copy)]
    enum ClipboardFormatKind {
        GlobalMemory,
        Bitmap,
        EnhancedMetafile,
        MetafilePict,
        Unsupported,
    }

    /// Backup all clipboard formats
    pub fn backup_all_formats() -> Result<ClipboardBackup, String> {
        let mut entries = Vec::new();

        unsafe {
            // Open clipboard (None = current task)
            if OpenClipboard(None).is_err() {
                return Err("Failed to open clipboard for backup".into());
            }

            let result = (|| -> Result<ClipboardBackup, String> {
                // Enumerate all formats.
                let mut format = EnumClipboardFormats(0);
                while format != 0 {
                    match read_format(format) {
                        Ok(Some(entry)) => {
                            debug!("Backed up clipboard format {}", format);
                            entries.push(entry);
                        }
                        Ok(None) => {
                            debug!(
                                "Skipped clipboard format {} (unsupported or not safely copyable)",
                                format
                            );
                        }
                        Err(e) => {
                            warn!("Failed to back up clipboard format {}: {}", format, e);
                        }
                    }
                    format = EnumClipboardFormats(format);
                }

                debug!("Backed up {} clipboard formats", entries.len());
                Ok(ClipboardBackup { entries })
            })();

            let _ = CloseClipboard();
            result
        }
    }

    /// Read data for a specific clipboard format using safe, typed duplication.
    /// Never assume every clipboard handle is HGLOBAL.
    unsafe fn read_format(format: u32) -> Result<Option<ClipboardEntry>, String> {
        let handle =
            GetClipboardData(format).map_err(|e| format!("GetClipboardData failed: {}", e))?;
        if handle.0.is_null() {
            return Ok(None);
        }

        let payload = match format_kind(format) {
            ClipboardFormatKind::GlobalMemory => match copy_global_memory_bytes(handle) {
                Some(data) => ClipboardPayload::GlobalMemory(data),
                None => return Ok(None),
            },
            ClipboardFormatKind::Bitmap => {
                let copied = copy_bitmap_handle(handle)?;
                ClipboardPayload::Bitmap(copied)
            }
            ClipboardFormatKind::EnhancedMetafile => {
                let copied = copy_enh_metafile_handle(handle)?;
                ClipboardPayload::EnhancedMetafile(copied)
            }
            ClipboardFormatKind::MetafilePict => copy_metafile_pict_payload(handle)?,
            ClipboardFormatKind::Unsupported => return Ok(None),
        };

        Ok(Some(ClipboardEntry { format, payload }))
    }

    fn format_kind(format: u32) -> ClipboardFormatKind {
        match format {
            CF_BITMAP_ID | CF_DSPBITMAP_ID => ClipboardFormatKind::Bitmap,
            CF_ENHMETAFILE_ID | CF_DSPENHMETAFILE_ID => ClipboardFormatKind::EnhancedMetafile,
            CF_METAFILEPICT_ID | CF_DSPMETAFILEPICT_ID => ClipboardFormatKind::MetafilePict,
            // Owner-display and palette require owner-specific or palette-specific handling.
            CF_OWNERDISPLAY_ID | CF_PALETTE_ID => ClipboardFormatKind::Unsupported,
            // Remaining formats are treated as HGLOBAL-backed data (text, DIB, HTML/RTF, HDROP, etc.).
            _ => ClipboardFormatKind::GlobalMemory,
        }
    }

    unsafe fn copy_global_memory_bytes(handle: HANDLE) -> Option<Vec<u8>> {
        let hglobal = HGLOBAL(handle.0);
        let size = GlobalSize(hglobal);
        if size == 0 {
            return None;
        }

        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            return None;
        }

        let data = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        let _ = GlobalUnlock(hglobal);
        Some(data)
    }

    unsafe fn copy_bitmap_handle(handle: HANDLE) -> Result<HBITMAP, String> {
        let copied = CopyImage(handle, IMAGE_BITMAP, 0, 0, IMAGE_FLAGS(0))
            .map_err(|e| format!("CopyImage(IMAGE_BITMAP) failed: {}", e))?;
        let bitmap = HBITMAP(copied.0);
        if bitmap.is_invalid() {
            return Err("CopyImage returned invalid bitmap handle".into());
        }
        Ok(bitmap)
    }

    unsafe fn copy_enh_metafile_handle(handle: HANDLE) -> Result<HENHMETAFILE, String> {
        let copied = CopyEnhMetaFileW(HENHMETAFILE(handle.0), PCWSTR::null());
        if copied.is_invalid() {
            return Err("CopyEnhMetaFileW failed".into());
        }
        Ok(copied)
    }

    unsafe fn copy_metafile_pict_payload(handle: HANDLE) -> Result<ClipboardPayload, String> {
        let hglobal = HGLOBAL(handle.0);
        let raw_ptr = GlobalLock(hglobal) as *const METAFILEPICT;
        if raw_ptr.is_null() {
            return Err("GlobalLock failed for CF_METAFILEPICT".into());
        }

        let pict = *raw_ptr;
        let _ = GlobalUnlock(hglobal);

        if pict.hMF.is_invalid() {
            return Err("CF_METAFILEPICT contained invalid HMETAFILE".into());
        }

        let copied_mf = CopyMetaFileW(pict.hMF, PCWSTR::null());
        if copied_mf.is_invalid() {
            return Err("CopyMetaFileW failed for CF_METAFILEPICT".into());
        }

        Ok(ClipboardPayload::MetafilePict {
            mm: pict.mm,
            x_ext: pict.xExt,
            y_ext: pict.yExt,
            metafile: copied_mf,
        })
    }

    const CF_DIB_ID: u32 = 8;
    const CF_UNICODETEXT_ID: u32 = 13;

    /// Registers a clipboard-history marker format (honored by the Windows
    /// clipboard history and cloud clipboard; also used by password managers
    /// such as KeePass) and sets it to the given DWORD value. Best-effort:
    /// failures are logged, not propagated, so the paste itself never breaks.
    unsafe fn write_history_marker(format_name: &str, value: u32) {
        let wide: Vec<u16> = format_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let format = RegisterClipboardFormatW(PCWSTR(wide.as_ptr()));
        if format == 0 {
            warn!("RegisterClipboardFormatW failed for {}", format_name);
            return;
        }
        if let Err(e) = write_global_memory(format, &value.to_le_bytes()) {
            warn!("Failed to set clipboard marker {}: {}", format_name, e);
        }
    }

    unsafe fn write_history_exclusion_markers() {
        write_history_marker("ExcludeClipboardContentFromMonitorProcessing", 1);
        write_history_marker("CanIncludeInClipboardHistory", 0);
        write_history_marker("CanUploadToCloudClipboard", 0);
    }

    /// Writes UTF-16 text with an explicit Windows clipboard-history policy.
    /// Excluded writes are also omitted from clipboard monitors and cloud sync;
    /// included writes explicitly request eligibility for local Win+V history.
    pub fn write_text_with_history_policy(
        text: &str,
        exclude_from_history: bool,
    ) -> Result<(), String> {
        write_text_if_unchanged(text, exclude_from_history, None).map(|_| ())
    }

    pub fn write_text_if_unchanged(
        text: &str,
        exclude_from_history: bool,
        expected_sequence: Option<u32>,
    ) -> Result<Option<u32>, String> {
        unsafe {
            OpenClipboard(None).map_err(|e| format!("Failed to open clipboard: {}", e))?;
            if let Some(expected) = expected_sequence {
                let current = GetClipboardSequenceNumber();
                if expected == 0 || expected != current {
                    let _ = CloseClipboard();
                    info!(
                        "Skipping clipboard text write: clipboard changed externally (expected sequence {}, current {})",
                        expected, current
                    );
                    return Ok(None);
                }
            }
            if let Err(e) = EmptyClipboard() {
                let _ = CloseClipboard();
                return Err(format!("Failed to empty clipboard: {}", e));
            }
            let result = (|| {
                let mut wide: Vec<u16> = text.encode_utf16().collect();
                wide.push(0);
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                write_global_memory(CF_UNICODETEXT_ID, bytes)?;
                if exclude_from_history {
                    write_history_exclusion_markers();
                } else {
                    write_history_marker("CanIncludeInClipboardHistory", 1);
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            // CloseClipboard adds synthesized formats (CF_TEXT, CF_OEMTEXT,
            // CF_LOCALE), which bumps the sequence number again. Read it only
            // after closing so later "unchanged" checks compare the final value.
            let sequence = GetClipboardSequenceNumber();
            LAST_WRITE_SEQUENCE.store(sequence, Ordering::Relaxed);
            result.map(|()| Some(sequence))
        }
    }

    /// Writes a PNG image to the Windows clipboard in both registered `"PNG"`
    /// format (preferred by Chromium/Electron/Slack/Discord/VS Code/Cursor) and
    /// standard `CF_DIB` format (preferred by native Win32 apps), with explicit
    /// clipboard-history policy markers.
    pub fn write_png_image_with_history_policy(
        png_bytes: &[u8],
        exclude_from_history: bool,
    ) -> Result<u32, String> {
        let decoded = screenshots::image::load_from_memory(png_bytes)
            .map_err(|e| format!("Failed to decode annotated PNG for clipboard: {}", e))?
            .to_rgba8();
        let dib_bytes =
            super::encode_rgba_to_dib(decoded.width(), decoded.height(), decoded.as_raw())?;

        unsafe {
            // Another app may hold the clipboard for a moment.
            let mut attempt = 0;
            while let Err(e) = OpenClipboard(None) {
                attempt += 1;
                if attempt == super::CLIPBOARD_OPEN_ATTEMPTS {
                    return Err(format!("Failed to open clipboard for image: {}", e));
                }
                std::thread::sleep(super::CLIPBOARD_RETRY_DELAY);
            }
            if let Err(e) = EmptyClipboard() {
                let _ = CloseClipboard();
                return Err(format!("Failed to empty clipboard for image: {}", e));
            }
            let result = (|| {
                let png_format_name: Vec<u16> =
                    "PNG".encode_utf16().chain(std::iter::once(0)).collect();
                let png_format = RegisterClipboardFormatW(PCWSTR(png_format_name.as_ptr()));
                if png_format != 0 {
                    if let Err(e) = write_global_memory(png_format, png_bytes) {
                        warn!("Failed to write registered PNG clipboard format: {}", e);
                    }
                } else {
                    warn!("RegisterClipboardFormatW failed for PNG");
                }

                write_global_memory(CF_DIB_ID, &dib_bytes)?;

                if exclude_from_history {
                    write_history_exclusion_markers();
                } else {
                    write_history_marker("CanIncludeInClipboardHistory", 1);
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            let sequence = GetClipboardSequenceNumber();
            LAST_WRITE_SEQUENCE.store(sequence, Ordering::Relaxed);
            result.map(|()| sequence)
        }
    }

    /// Restores all backed-up formats as a transient app-owned update. The
    /// exclusion markers prevent restoration itself from duplicating or
    /// reordering the user's Windows clipboard history.
    pub fn restore_all_formats(
        mut backup: ClipboardBackup,
        owner: Option<HWND>,
        expected_sequence: Option<u32>,
    ) -> Result<Option<RestoreStats>, String> {
        if backup.entries.is_empty() {
            debug!("No clipboard entries to restore");
            return Ok(Some(RestoreStats {
                restored_formats: 0,
                failed_formats: 0,
            }));
        }

        // Take ownership away from Drop. Every entry is now either transferred
        // to the system clipboard or explicitly cleaned up below.
        let entries = std::mem::take(&mut backup.entries);

        unsafe {
            if OpenClipboard(owner).is_err() {
                cleanup_entries(entries);
                return Err("Failed to open clipboard for restore".into());
            }

            if let Some(expected) = expected_sequence {
                let current = GetClipboardSequenceNumber();
                if expected == 0 || expected != current {
                    cleanup_entries(entries);
                    let _ = CloseClipboard();
                    info!(
                        "Skipping clipboard restore: clipboard changed externally (expected sequence {}, current {})",
                        expected, current
                    );
                    return Ok(None);
                }
            }

            // Clear existing content
            if EmptyClipboard().is_err() {
                cleanup_entries(entries);
                let _ = CloseClipboard();
                return Err("Failed to empty clipboard".into());
            }

            let mut restored_formats = 0usize;
            let mut failed_formats = 0usize;

            // Restore each format
            for entry in entries {
                let format = entry.format;
                if let Err(e) = write_entry(entry) {
                    failed_formats += 1;
                    warn!("Failed to restore clipboard format {}: {}", format, e);
                } else {
                    restored_formats += 1;
                    debug!("Restored clipboard format {}", format);
                }
            }

            write_history_exclusion_markers();

            let _ = CloseClipboard();
            // Same as write_text_if_unchanged: the final sequence number is
            // only known once the clipboard is closed.
            LAST_WRITE_SEQUENCE.store(GetClipboardSequenceNumber(), Ordering::Relaxed);

            Ok(Some(RestoreStats {
                restored_formats,
                failed_formats,
            }))
        }
    }

    unsafe fn write_entry(entry: ClipboardEntry) -> Result<(), String> {
        match entry.payload {
            ClipboardPayload::GlobalMemory(data) => write_global_memory(entry.format, &data),
            ClipboardPayload::Bitmap(bitmap) => write_bitmap(entry.format, bitmap),
            ClipboardPayload::EnhancedMetafile(meta) => write_enh_metafile(entry.format, meta),
            ClipboardPayload::MetafilePict {
                mm,
                x_ext,
                y_ext,
                metafile,
            } => write_metafile_pict(entry.format, mm, x_ext, y_ext, metafile),
        }
    }

    unsafe fn write_global_memory(format: u32, data: &[u8]) -> Result<(), String> {
        let hmem =
            GlobalAlloc(GHND, data.len()).map_err(|e| format!("GlobalAlloc failed: {}", e))?;

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let mut h = hmem;
            h.free();
            return Err("GlobalLock failed".into());
        }

        ptr::copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        let _ = GlobalUnlock(hmem);

        let handle = HANDLE(hmem.0);
        if let Err(e) = SetClipboardData(format, Some(handle)) {
            let mut h = hmem;
            h.free();
            return Err(format!("SetClipboardData failed: {}", e));
        }

        Ok(())
    }

    unsafe fn write_bitmap(format: u32, bitmap: HBITMAP) -> Result<(), String> {
        let handle = HANDLE(bitmap.0);
        if let Err(e) = SetClipboardData(format, Some(handle)) {
            let mut bitmap = bitmap;
            bitmap.free();
            return Err(format!("SetClipboardData failed for bitmap: {}", e));
        }
        Ok(())
    }

    unsafe fn write_enh_metafile(format: u32, metafile: HENHMETAFILE) -> Result<(), String> {
        let handle = HANDLE(metafile.0);
        if let Err(e) = SetClipboardData(format, Some(handle)) {
            let mut metafile = metafile;
            metafile.free();
            return Err(format!(
                "SetClipboardData failed for enhanced metafile: {}",
                e
            ));
        }
        Ok(())
    }

    unsafe fn write_metafile_pict(
        format: u32,
        mm: i32,
        x_ext: i32,
        y_ext: i32,
        metafile: HMETAFILE,
    ) -> Result<(), String> {
        let hmem = GlobalAlloc(GHND, size_of::<METAFILEPICT>())
            .map_err(|e| format!("GlobalAlloc failed for CF_METAFILEPICT: {}", e))?;

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let mut h = hmem;
            h.free();
            let mut metafile = metafile;
            metafile.free();
            return Err("GlobalLock failed".into());
        }

        let payload_ptr = ptr as *mut METAFILEPICT;
        *payload_ptr = METAFILEPICT {
            mm,
            xExt: x_ext,
            yExt: y_ext,
            hMF: metafile,
        };
        let _ = GlobalUnlock(hmem);

        let handle = HANDLE(hmem.0);
        if let Err(e) = SetClipboardData(format, Some(handle)) {
            let mut h = hmem;
            h.free();
            let mut metafile = metafile;
            metafile.free();
            return Err(format!(
                "SetClipboardData failed for CF_METAFILEPICT: {}",
                e
            ));
        }

        Ok(())
    }

    fn cleanup_entries(entries: Vec<ClipboardEntry>) {
        for entry in entries {
            cleanup_entry(entry);
        }
    }

    fn cleanup_entry(entry: ClipboardEntry) {
        unsafe {
            match entry.payload {
                ClipboardPayload::GlobalMemory(_) => {}
                ClipboardPayload::Bitmap(mut bitmap) => bitmap.free(),
                ClipboardPayload::EnhancedMetafile(mut metafile) => metafile.free(),
                ClipboardPayload::MetafilePict { mut metafile, .. } => metafile.free(),
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn restore_advanced_clipboard_with_text_fallback(
    app_handle: &AppHandle,
    backup: win_clipboard::ClipboardBackup,
    text_backup: &str,
    use_documented_owner: bool,
    expected_sequence: Option<u32>,
) -> Result<(), String> {
    let restore_result = if use_documented_owner {
        clipboard_owner_hwnd(app_handle)
            .and_then(|owner| win_clipboard::restore_all_formats(backup, Some(owner), expected_sequence))
    } else {
        win_clipboard::restore_all_formats(backup, None, expected_sequence)
    };
    let fallback_sequence = if restore_result.as_ref().is_ok_and(|stats| {
        stats.as_ref().is_some_and(|stats| stats.restored_formats + stats.failed_formats > 0)
    }) {
        expected_sequence.map(|_| win_clipboard::last_write_sequence())
    } else {
        expected_sequence
    };
    let needs_text_fallback = match restore_result {
        Ok(None) => return Ok(()),
        Ok(Some(stats)) if stats.failed_formats == 0 && stats.restored_formats > 0 => {
            info!(
                "Advanced clipboard restore completed successfully ({} formats)",
                stats.restored_formats
            );
            false
        }
        // Writing plain text would erase the formats that did come back.
        Ok(Some(stats))
            if stats.restored_formats > 0
                && (text_backup.is_empty() || win_clipboard::holds_text()) =>
        {
            warn!(
                "Advanced clipboard restore incomplete: restored={}, failed={}",
                stats.restored_formats, stats.failed_formats
            );
            false
        }
        Ok(Some(stats)) => {
            warn!(
                "Advanced clipboard restore incomplete: restored={}, failed={}. Falling back to text restore.",
                stats.restored_formats, stats.failed_formats
            );
            true
        }
        Err(e) => {
            warn!(
                "Advanced clipboard restore failed: {}. Falling back to text restore.",
                e
            );
            true
        }
    };

    if needs_text_fallback {
        win_clipboard::write_text_if_unchanged(text_backup, true, fallback_sequence)
            .map_err(|e| format!("Fallback text clipboard restore failed: {}", e))?;
        info!("Fallback text clipboard restore completed");
    }

    Ok(())
}

#[cfg(target_os = "windows")]
fn clipboard_owner_hwnd(
    app_handle: &AppHandle,
) -> Result<windows::Win32::Foundation::HWND, String> {
    // With an on-demand interface the main window can be destroyed at any time.
    if !crate::webview_mode::on_demand() {
        if let Some(window) = app_handle.get_webview_window("main") {
            if let Ok(hwnd) = window.hwnd() {
                return Ok(hwnd);
            }
        }
    }

    // Modes that run without a WebView have a native clipboard-owner window.
    if let Some(owner) = app_handle.try_state::<crate::webview_mode::ClipboardOwnerWindow>() {
        return Ok(owner.hwnd());
    }

    for window in app_handle.webview_windows().into_values() {
        if let Ok(hwnd) = window.hwnd() {
            return Ok(hwnd);
        }
    }

    Err("No AivoRelay window handle is available for documented clipboard ownership".to_string())
}

fn restores_all_clipboard_formats(handling: ClipboardHandling) -> bool {
    matches!(
        handling,
        ClipboardHandling::RestoreAdvanced | ClipboardHandling::RestoreAdvancedOwned
    )
}

fn restores_clipboard_contents(handling: ClipboardHandling) -> bool {
    matches!(
        handling,
        ClipboardHandling::RestorePlainText
            | ClipboardHandling::RestoreAdvanced
            | ClipboardHandling::RestoreAdvancedOwned
    )
}

fn uses_documented_clipboard_owner(handling: ClipboardHandling) -> bool {
    handling == ClipboardHandling::RestoreAdvancedOwned
}

fn convert_text_for_clipboard(text: &str, convert_lf_to_crlf: bool) -> String {
    #[cfg(target_os = "windows")]
    {
        if convert_lf_to_crlf {
            // First normalize any existing CRLF to LF, then convert all LF to CRLF.
            return text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
    }
    text.to_string()
}

/// Serializes everything that types or pastes into the foreground application (a
/// paste, a streamed chunk, an opening or submit key) so they never interleave.
/// Holding the input system's own lock for a whole paste used to do this, which
/// also made every paste depend on the input system existing.
static OUTPUT_SERIALIZER: Mutex<()> = Mutex::new(());

fn lock_output() -> MutexGuard<'static, ()> {
    OUTPUT_SERIALIZER
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

/// Runs `f` with the shared Enigo and waits for its result. Enigo is taken only
/// when a key press really needs it, so methods that run an external tool, or
/// none at all, work where it is unavailable (for example Wayland without
/// XWayland).
///
/// Paste runs on the output worker so the main thread stays free while it
/// sleeps, which lets the app's own windows handle a paste aimed at them. Outside
/// Windows, input injection hops back to the main thread because macOS's TIS
/// keyboard layout APIs must run there; Tauri runs the closure inline when
/// already on the main thread, so nested calls can't deadlock. Windows resolves
/// the foreground window's layout from any thread, so input runs in place.
pub(crate) fn with_enigo<T: Send + 'static>(
    app_handle: &AppHandle,
    f: impl FnOnce(&mut Enigo) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    #[cfg(target_os = "windows")]
    return lock_enigo_and_run(app_handle, f);

    #[cfg(not(target_os = "windows"))]
    {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let app = app_handle.clone();
        app_handle
            .run_on_main_thread(move || {
                let _ = tx.send(lock_enigo_and_run(&app, f));
            })
            .map_err(|e| format!("Failed to run input on the main thread: {}", e))?;
        // A dropped closure (event loop shutting down) closes the channel.
        rx.recv()
            .map_err(|_| "Main thread dropped the input request".to_string())?
    }
}

pub(crate) const ELEVATION_BLOCKED_ERROR: &str =
    "Windows blocks input into a window running with higher privileges. Run AivoRelay with matching privileges to allow automatic input.";

fn lock_enigo_and_run<T>(
    app_handle: &AppHandle,
    f: impl FnOnce(&mut Enigo) -> Result<T, String>,
) -> Result<T, String> {
    if crate::utils::foreground_window_is_elevated() {
        return Err(ELEVATION_BLOCKED_ERROR.to_string());
    }
    let enigo_state = app_handle
        .try_state::<EnigoState>()
        .ok_or("Enigo state not initialized")?;
    let mut enigo = enigo_state
        .0
        .lock()
        .map_err(|e| format!("Failed to lock Enigo: {}", e))?;
    f(&mut enigo)
}

fn send_paste_shortcut(app_handle: &AppHandle, paste_method: &PasteMethod) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let key_combo_sent = try_send_key_combo_linux(paste_method);

    #[cfg(not(target_os = "linux"))]
    let key_combo_sent = false;

    // Fall back to enigo if no native tool handled it.
    if !key_combo_sent {
        let send: fn(&mut Enigo) -> Result<(), String> = match paste_method {
            PasteMethod::CtrlV => input::send_paste_ctrl_v,
            PasteMethod::CtrlShiftV => input::send_paste_ctrl_shift_v,
            PasteMethod::ShiftInsert => input::send_paste_shift_insert,
            _ => return Err("Invalid paste method for clipboard paste".into()),
        };
        with_enigo(app_handle, send)?;
    }

    Ok(())
}

/// Writes plain text to the system clipboard. On Wayland, `wl-copy` is preferred
/// because the clipboard plugin cannot reliably own the selection there.
fn write_plain_clipboard_text(app_handle: &AppHandle, text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if is_wayland() && is_wl_copy_available() {
        info!("Using wl-copy for clipboard write on Wayland");
        return write_clipboard_via_wl_copy(text);
    }

    app_handle
        .clipboard()
        .write_text(text)
        .map_err(|e| format!("Failed to write to clipboard: {}", e))
}

/// Writes transcription-owned text to the clipboard. On Windows, when
/// `exclude_from_history` is set, the write is marked so the clipboard
/// history (Win+V) and cloud clipboard sync skip it.
fn write_transcription_text(
    app_handle: &AppHandle,
    text: &str,
    exclude_from_history: bool,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _ = app_handle;
        return win_clipboard::write_text_with_history_policy(text, exclude_from_history);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = exclude_from_history;
        write_plain_clipboard_text(app_handle, text)
    }
}

/// Whether the final full-text write is excluded from the clipboard history.
/// In KeepTranscription mode the final text is always recorded (matching the
/// legacy copy_to_clipboard behavior); in the restore modes it follows the
/// user's history toggle.
fn exclude_final_write_from_history(settings: &ResolvedOutputSettings) -> bool {
    settings.clipboard_handling != ClipboardHandling::KeepTranscription
        && !settings.clipboard_history_allowed
}

pub(crate) const ELEVATED_CLIPBOARD_FALLBACK_NOTICE: &str =
    "Windows blocks automatic input into this administrator window. The transcript was copied to the clipboard; press Ctrl+V to paste it manually.";

fn uses_elevated_clipboard_fallback(settings: &ResolvedOutputSettings) -> bool {
    settings.copy_on_elevated_window && matches!(
        settings.paste_method,
        PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert
    )
}

/// Returns a notice through the existing delivery-error path, never a successful
/// insertion (which could send auto-submit or discard an undelivered preview).
/// Callers serialize the write with other clipboard/output operations.
fn copy_for_elevated_window(
    text: &str,
    settings: &ResolvedOutputSettings,
    is_elevated: impl FnOnce() -> bool,
    copy: impl FnOnce(&str, bool) -> Result<(), String>,
) -> Result<(), String> {
    if !uses_elevated_clipboard_fallback(settings) || !is_elevated() {
        return Ok(());
    }
    let text = convert_text_for_clipboard(text, settings.convert_lf_to_crlf);
    copy(&text, exclude_final_write_from_history(settings))?;
    Err(ELEVATED_CLIPBOARD_FALLBACK_NOTICE.to_string())
}

/// Final full-text transcription write at the end of an operation. Unless
/// excluded, the clipboard always ends with the complete final text and the
/// history can capture it as one complete item.
#[cfg(not(target_os = "windows"))]
fn write_final_transcription_text(
    app_handle: &AppHandle,
    text: &str,
    exclude_from_history: bool,
) -> Result<(), String> {
    write_transcription_text(app_handle, text, exclude_from_history)
}

/// Image content worth restoring off Windows (a screenshot, say). Windows restores
/// every clipboard format through its own backup instead.
#[cfg(not(target_os = "windows"))]
type ClipboardImageBackup = Option<tauri::image::Image<'static>>;

/// Probes for an image only when there is no text to restore: reading one decodes
/// the whole bitmap, and text is by far the common case.
#[cfg(not(target_os = "windows"))]
fn backup_clipboard_image(
    app_handle: &AppHandle,
    text_backup: &str,
    handling: ClipboardHandling,
) -> ClipboardImageBackup {
    let restores = matches!(
        handling,
        ClipboardHandling::RestorePlainText
            | ClipboardHandling::RestoreAdvanced
            | ClipboardHandling::RestoreAdvancedOwned
    );
    if !restores || !text_backup.is_empty() {
        return None;
    }
    app_handle
        .clipboard()
        .read_image()
        .ok()
        .map(|image| image.to_owned())
}

/// Restores the saved clipboard off Windows: the text if there was any, else the
/// image, else an empty clipboard. Without this a screenshot was silently wiped.
#[cfg(not(target_os = "windows"))]
fn restore_clipboard_backup(
    app_handle: &AppHandle,
    text: &str,
    image: &ClipboardImageBackup,
) -> Result<(), String> {
    if text.is_empty() {
        if let Some(image) = image {
            return app_handle
                .clipboard()
                .write_image(image)
                .map_err(|e| format!("Failed to restore clipboard image: {}", e));
        }
    }
    write_plain_clipboard_text(app_handle, text)
        .map_err(|e| format!("Failed to restore clipboard: {}", e))
}

fn paste_via_clipboard_no_restore_guarded(
    text: &str,
    app_handle: &AppHandle,
    paste_method: &PasteMethod,
    paste_delay_ms: u64,
    convert_lf_to_crlf: bool,
    exclude_from_history: bool,
    can_continue: &impl Fn() -> bool,
) -> Result<Option<Instant>, String> {
    let text = convert_text_for_clipboard(text, convert_lf_to_crlf);

    write_transcription_text(app_handle, &text, exclude_from_history)?;

    if !wait_for_output_delay(paste_delay_ms, can_continue) {
        return Ok(None);
    }
    #[cfg(target_os = "windows")]
    win_clipboard::check_paste_source()?;
    send_paste_shortcut(app_handle, paste_method)?;
    let paste_sent_at = Instant::now();
    std::thread::sleep(Duration::from_millis(50));
    Ok(Some(paste_sent_at))
}

fn remaining_clipboard_consumer_grace(paste_sent_at: Option<Instant>, now: Instant) -> Duration {
    paste_sent_at
        .map(|sent_at| {
            CLIPBOARD_CONSUMER_GRACE.saturating_sub(now.saturating_duration_since(sent_at))
        })
        .unwrap_or(Duration::ZERO)
}

fn wait_for_clipboard_consumer(paste_sent_at: Option<Instant>) {
    let remaining = remaining_clipboard_consumer_grace(paste_sent_at, Instant::now());
    if !remaining.is_zero() {
        debug!(
            "Waiting {}ms for target application to consume clipboard paste",
            remaining.as_millis()
        );
        std::thread::sleep(remaining);
    }
}

fn wait_for_clipboard_history_capture(
    exclude_from_history: bool,
    clipboard_handling: ClipboardHandling,
) {
    #[cfg(target_os = "windows")]
    if !exclude_from_history && restores_clipboard_contents(clipboard_handling) {
        debug!(
            "Waiting {}ms for Windows clipboard history to capture final transcription",
            CLIPBOARD_HISTORY_CAPTURE_GRACE.as_millis()
        );
        std::thread::sleep(CLIPBOARD_HISTORY_CAPTURE_GRACE);
    }

    #[cfg(not(target_os = "windows"))]
    let _ = (exclude_from_history, clipboard_handling);
}

#[cfg(any(test, target_os = "linux"))]
fn prepare_streaming_primary_chunk(
    primary_backup: &mut Option<crate::primary_selection::PrimaryBackup>,
    primary_backend: &dyn crate::primary_selection::PrimarySelectionBackend,
    converted_text: &str,
) -> Result<(), String> {
    match primary_backup {
        None => {
            let backup =
                crate::primary_selection::prepare_primary_write(primary_backend, converted_text)?;
            *primary_backup = Some(backup);
            Ok(())
        }
        Some(backup) => {
            crate::primary_selection::update_primary_write(primary_backend, backup, converted_text)
        }
    }
}

#[cfg(any(test, target_os = "linux"))]
fn streaming_chunk_with_primary(
    primary_backup: &mut Option<crate::primary_selection::PrimaryBackup>,
    use_primary: bool,
    primary_backend: &dyn crate::primary_selection::PrimarySelectionBackend,
    converted_text: &str,
    run_clipboard_paste: impl FnOnce() -> Result<Option<Instant>, String>,
) -> Result<Option<Instant>, String> {
    if use_primary {
        prepare_streaming_primary_chunk(primary_backup, primary_backend, converted_text)?;
    }
    run_clipboard_paste()
}

#[cfg(any(test, target_os = "linux"))]
fn finish_streaming_backup_restore(
    primary_backup: Option<crate::primary_selection::PrimaryBackup>,
    primary_backend: &dyn crate::primary_selection::PrimarySelectionBackend,
    restore_clipboard: impl FnOnce() -> Result<(), String>,
    mut report_primary_error: impl FnMut(&str),
) -> Result<(), String> {
    let clipboard_result = restore_clipboard();
    if let Some(backup) = primary_backup {
        if let Err(error) =
            crate::primary_selection::restore_primary_if_unchanged(primary_backend, backup)
        {
            report_primary_error(&format!("PRIMARY selection restoration failed: {}", error));
        }
    }
    clipboard_result
}

#[cfg(any(test, target_os = "linux"))]
fn paste_with_primary_and_clipboard(
    converted_text: &str,
    use_primary: bool,
    primary_backend: &dyn crate::primary_selection::PrimarySelectionBackend,
    run_clipboard_paste: impl FnOnce() -> Result<Option<Instant>, String>,
    wait_consumer_grace: impl FnOnce(Option<Instant>),
    restore_clipboard: impl FnOnce() -> Result<(), String>,
    mut report_cleanup_error: impl FnMut(&str),
) -> Result<bool, String> {
    let primary_backup = if use_primary {
        Some(crate::primary_selection::prepare_primary_write(
            primary_backend,
            converted_text,
        )?)
    } else {
        None
    };

    let paste_result = run_clipboard_paste();
    if let Ok(Some(paste_sent_at)) = &paste_result {
        wait_consumer_grace(Some(*paste_sent_at));
    }

    let clipboard_restore_result = restore_clipboard();

    if let Some(backup) = primary_backup {
        if let Err(error) =
            crate::primary_selection::restore_primary_if_unchanged(primary_backend, backup)
        {
            report_cleanup_error(&format!("PRIMARY selection restoration failed: {}", error));
        }
    }

    delivery_after_clipboard_cleanup(
        paste_result.map(|sent_at| sent_at.is_some()),
        clipboard_restore_result,
        report_cleanup_error,
    )
}

fn restore_streaming_session_backup(
    session: StreamingPasteSession,
    app_handle: &AppHandle,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    if session.last_clipboard_sequence.is_none() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    if restores_all_clipboard_formats(session.clipboard_handling) {
        if let Some(backup) = session.advanced_backup {
            return restore_advanced_clipboard_with_text_fallback(
                app_handle,
                backup,
                &session.text_backup,
                uses_documented_clipboard_owner(session.clipboard_handling),
                session.last_clipboard_sequence,
            );
        }
    }

    #[cfg(target_os = "windows")]
    {
        if restores_clipboard_contents(session.clipboard_handling) {
            win_clipboard::write_text_if_unchanged(
                &session.text_backup, true, session.last_clipboard_sequence,
            )?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let clipboard_handling = session.clipboard_handling;
        let text_backup = session.text_backup;
        let image_backup = session.image_backup;
        finish_streaming_backup_restore(
            session.primary_backup,
            &crate::primary_selection::LinuxPrimaryBackend,
            || {
                if restores_clipboard_contents(clipboard_handling) {
                    restore_clipboard_backup(app_handle, &text_backup, &image_backup)
                } else {
                    Ok(())
                }
            },
            |error| warn!("{}", error),
        )
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        if restores_clipboard_contents(session.clipboard_handling) {
            restore_clipboard_backup(app_handle, &session.text_backup, &session.image_backup)?;
        }
        Ok(())
    }
}

fn restore_streaming_session(
    session: StreamingPasteSession,
    app_handle: &AppHandle,
) -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    if !session.clipboard_paste_attempted {
        return Ok(());
    }
    wait_for_clipboard_consumer(session.last_clipboard_paste_sent_at);
    restore_streaming_session_backup(session, app_handle)
}

fn delivery_after_clipboard_cleanup(
    delivery: Result<bool, String>,
    cleanup: Result<(), String>,
    report_cleanup_error: impl FnOnce(&str),
) -> Result<bool, String> {
    if let Err(error) = cleanup {
        report_cleanup_error(&error);
    }
    delivery
}

fn streaming_delivery_succeeded(
    delivered: bool,
    failed: bool,
    paste_method: PasteMethod,
    can_continue: bool,
) -> bool {
    !failed && (delivered || paste_method == PasteMethod::None) && can_continue
}

pub fn begin_streaming_paste_session(
    app_handle: &AppHandle,
    operation_id: u64,
) -> Result<(), String> {
    let dictation_output = dictation_output_settings(operation_id);
    if dictation_output.as_ref().is_some_and(|settings| settings.buffers_live_session_output()) {
        return Ok(());
    }
    let settings = dictation_output
        .unwrap_or_else(|| ResolvedOutputSettings::resolve(&get_settings(app_handle), None));
    if !matches!(
        settings.paste_method,
        PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert
    ) {
        return Ok(());
    }

    let _clipboard_guard = lock_clipboard_transaction("starting streaming paste")?;

    // Serialize session replacement with chunk insertion. Restoring a stale
    // session before taking the next backup prevents the new session from
    // accidentally snapshotting transient transcription text.
    let mut session_guard = STREAMING_PASTE_SESSION
        .lock()
        .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
    if session_guard.as_ref().is_some_and(|session| session.operation_id == operation_id) {
        return Ok(());
    }
    if let Some(previous) = session_guard.take() {
        warn!("Replacing stale streaming clipboard session; restoring previous backup");
        if let Err(error) = restore_streaming_session(previous, app_handle) {
            warn!(
                "Failed to restore stale streaming clipboard session: {}",
                error
            );
        }
    }

    let clipboard = app_handle.clipboard();

    let text_backup = if matches!(
        settings.clipboard_handling,
        ClipboardHandling::RestorePlainText
            | ClipboardHandling::RestoreAdvanced
            | ClipboardHandling::RestoreAdvancedOwned
    ) {
        clipboard.read_text().unwrap_or_default()
    } else {
        String::new()
    };
    #[cfg(not(target_os = "windows"))]
    let image_backup = backup_clipboard_image(app_handle, &text_backup, settings.clipboard_handling);

    #[cfg(target_os = "windows")]
    let advanced_backup = if restores_all_clipboard_formats(settings.clipboard_handling) {
        match win_clipboard::backup_all_formats() {
            Ok(backup) => {
                info!(
                    "Advanced streaming clipboard backup: {} formats saved",
                    backup.len()
                );
                Some(backup)
            }
            Err(e) => {
                warn!(
                    "Advanced streaming clipboard backup failed: {}. Falling back to text-only restore.",
                    e
                );
                None
            }
        }
    } else {
        None
    };

    let new_session = StreamingPasteSession {
        operation_id,
        paste_method: settings.paste_method,
        clipboard_handling: settings.clipboard_handling,
        paste_delay_ms: settings.paste_delay_ms,
        check_active_window: settings.check_active_window,
        convert_lf_to_crlf: settings.convert_lf_to_crlf,
        exclude_final_from_history: exclude_final_write_from_history(&settings),
        text_backup,
        #[cfg(not(target_os = "windows"))]
        image_backup,
        #[cfg(target_os = "linux")]
        primary_backup: None,
        last_clipboard_paste_sent_at: None,
        #[cfg(not(target_os = "windows"))]
        clipboard_paste_attempted: false,
        #[cfg(target_os = "windows")]
        last_clipboard_sequence: None,
        #[cfg(target_os = "windows")]
        advanced_backup,
    };

    *session_guard = Some(new_session);

    Ok(())
}

/// Drops the current dictation's output settings at once, so its chunks still waiting
/// in the output queue are skipped.
pub(crate) fn cancel_current_dictation_output() {
    lock_dictation_output_sessions().cancel_current();
}

/// Restores the clipboard of the streaming session, if any. Run it as an output task,
/// so it cannot run ahead of a paste queued before it.
pub fn end_streaming_paste_session(app_handle: &AppHandle) -> Result<(), String> {
    let _clipboard_guard = lock_clipboard_transaction("ending streaming paste")?;
    let mut guard = STREAMING_PASTE_SESSION
        .lock()
        .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
    if let Some(session) = guard.take() {
        restore_streaming_session(session, app_handle)?;
    }

    Ok(())
}

pub fn end_streaming_paste_session_if_matches(
    app_handle: &AppHandle,
    operation_id: u64,
) -> Result<bool, String> {
    end_dictation_output_session_if_matches(operation_id);
    release_streaming_paste_session_if_matches(app_handle, operation_id)
}

/// Restore a detached operation's clipboard without discarding its captured
/// output settings. Gemini can still deliver chunks while it finalizes.
pub(crate) fn release_streaming_paste_session_if_matches(
    app_handle: &AppHandle,
    operation_id: u64,
) -> Result<bool, String> {
    let _clipboard_guard = lock_clipboard_transaction("ending streaming paste")?;
    let mut guard = STREAMING_PASTE_SESSION
        .lock()
        .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
    if guard
        .as_ref()
        .is_some_and(|session| session.operation_id == operation_id)
    {
        if let Some(session) = guard.take() {
            restore_streaming_session(session, app_handle)?;
            return Ok(true);
        }
    }

    Ok(false)
}

/// Completes an operation-scoped streaming clipboard session. The complete
/// transcript is written once with the captured history policy, then a restore
/// mode puts the user's previous clipboard back without creating another Win+V
/// entry. Cancellation paths use `end_streaming_paste_session_if_matches`
/// instead and never publish a partial transcript as final history.
pub fn finalize_streaming_paste_session_if_matches(
    app_handle: &AppHandle,
    operation_id: u64,
    final_text: &str,
) -> Result<bool, String> {
    let _clipboard_guard = lock_clipboard_transaction("finalizing streaming paste")?;
    let mut guard = STREAMING_PASTE_SESSION
        .lock()
        .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
    if !guard
        .as_ref()
        .is_some_and(|session| session.operation_id == operation_id)
    {
        return Ok(false);
    }

    let Some(session) = guard.take() else {
        return Ok(false);
    };
    #[cfg(target_os = "windows")]
    let mut session = session;
    wait_for_clipboard_consumer(session.last_clipboard_paste_sent_at);

    let clipboard_handling = session.clipboard_handling;
    let exclude_final_from_history = session.exclude_final_from_history;
    let final_text = convert_text_for_clipboard(final_text, session.convert_lf_to_crlf);
    #[cfg(target_os = "windows")]
    let final_write_result = {
        let expected = if restores_clipboard_contents(clipboard_handling) {
            let Some(sequence) = session.last_clipboard_sequence else {
                return Ok(true);
            };
            Some(sequence)
        } else {
            None
        };
        match win_clipboard::write_text_if_unchanged(&final_text, exclude_final_from_history, expected) {
            Ok(Some(sequence)) => {
                session.last_clipboard_sequence = Some(sequence);
                Ok(())
            }
            Ok(None) => return Ok(true),
            Err(error) => Err(error),
        }
    };
    #[cfg(not(target_os = "windows"))]
    let final_write_result =
        write_final_transcription_text(app_handle, &final_text, exclude_final_from_history);
    if final_write_result.is_ok() {
        wait_for_clipboard_history_capture(exclude_final_from_history, clipboard_handling);
    }

    // Always attempt restoration, even if the final history write failed.
    let restore_result = restore_streaming_session_backup(session, app_handle);
    match (final_write_result, restore_result) {
        (Ok(()), Ok(())) => Ok(true),
        (Err(write_error), Ok(())) => Err(format!(
            "Failed to write final streaming transcription to clipboard: {}",
            write_error
        )),
        (Ok(()), Err(restore_error)) => Err(restore_error),
        (Err(write_error), Err(restore_error)) => Err(format!(
            "Failed to write final streaming transcription to clipboard: {}; clipboard restoration also failed: {}",
            write_error, restore_error
        )),
    }
}

/// Pastes text using the clipboard: saves current content, writes text, sends paste keystroke, restores clipboard.
fn paste_via_clipboard_guarded(
    text: &str,
    app_handle: &AppHandle,
    paste_method: &PasteMethod,
    paste_delay_ms: u64,
    convert_lf_to_crlf: bool,
    clipboard_handling: ClipboardHandling,
    exclude_final_from_history: bool,
    can_continue: &impl Fn() -> bool,
) -> Result<bool, String> {
    let clipboard = app_handle.clipboard();

    // Backup clipboard content based on handling mode.
    #[cfg(target_os = "windows")]
    let advanced_backup = if restores_all_clipboard_formats(clipboard_handling) {
        match win_clipboard::backup_all_formats() {
            Ok(entries) => {
                info!("Advanced clipboard backup: {} formats saved", entries.len());
                Some(entries)
            }
            Err(e) => {
                warn!(
                    "Advanced clipboard backup failed: {}. Falling back to text-only.",
                    e
                );
                None
            }
        }
    } else {
        None
    };

    // Capture text backup for:
    // - RestorePlainText mode (existing behavior)
    // - RestoreAdvanced fallback when rich-format restore is partial/failed
    let text_backup = if matches!(
        clipboard_handling,
        ClipboardHandling::RestorePlainText
            | ClipboardHandling::RestoreAdvanced
            | ClipboardHandling::RestoreAdvancedOwned
    ) {
        clipboard.read_text().unwrap_or_default()
    } else {
        String::new()
    };
    #[cfg(not(target_os = "windows"))]
    let image_backup = backup_clipboard_image(app_handle, &text_backup, clipboard_handling);

    #[cfg(target_os = "linux")]
    {
        let converted = convert_text_for_clipboard(text, convert_lf_to_crlf);
        let use_primary = crate::primary_selection::uses_primary_selection(*paste_method);
        return paste_with_primary_and_clipboard(
            &converted,
            use_primary,
            &crate::primary_selection::LinuxPrimaryBackend,
            || {
                paste_via_clipboard_no_restore_guarded(
                    text,
                    app_handle,
                    paste_method,
                    paste_delay_ms,
                    convert_lf_to_crlf,
                    exclude_final_from_history,
                    can_continue,
                )
            },
            wait_for_clipboard_consumer,
            || {
                if restores_clipboard_contents(clipboard_handling) {
                    restore_clipboard_backup(app_handle, &text_backup, &image_backup)
                } else {
                    Ok(())
                }
            },
            |error| warn!("Clipboard restoration failed after paste attempt: {}", error),
        );
    }

    #[cfg(not(target_os = "linux"))]
    {
        // The non-streaming paste write is also the final write.
        #[cfg(target_os = "windows")]
        let sequence_before_write = win_clipboard::last_write_sequence();
        let paste_result = paste_via_clipboard_no_restore_guarded(
            text,
            app_handle,
            paste_method,
            paste_delay_ms,
            convert_lf_to_crlf,
            exclude_final_from_history,
            can_continue,
        );
        if let Ok(Some(paste_sent_at)) = &paste_result {
            wait_for_clipboard_consumer(Some(*paste_sent_at));
        }

        // Restore clipboard based on handling mode.
        #[cfg(target_os = "windows")]
        let expected = {
            let sequence = win_clipboard::last_write_sequence();
            if sequence == sequence_before_write {
                // Opening the clipboard failed before we wrote anything.
                return paste_result.map(|sent_at| sent_at.is_some());
            }
            Some(sequence)
        };
        #[cfg(target_os = "windows")]
        if let Some(backup) = advanced_backup {
            let restore_result = restore_advanced_clipboard_with_text_fallback(
                app_handle,
                backup,
                &text_backup,
                uses_documented_clipboard_owner(clipboard_handling),
                expected,
            );
            return delivery_after_clipboard_cleanup(
                paste_result.map(|sent_at| sent_at.is_some()), restore_result,
                |error| warn!("Clipboard restoration failed after paste attempt: {}", error),
            );
        }

        // Text-only restore for RestorePlainText and as the fallback when an advanced
        // backup could not be created (including non-Windows platforms).
        let restore_result = if matches!(
            clipboard_handling,
            ClipboardHandling::RestorePlainText
                | ClipboardHandling::RestoreAdvanced
                | ClipboardHandling::RestoreAdvancedOwned
        ) {
            #[cfg(target_os = "windows")]
            {
                win_clipboard::write_text_if_unchanged(&text_backup, true, expected).map(|_| ())
            }
            #[cfg(not(target_os = "windows"))]
            {
                restore_clipboard_backup(app_handle, &text_backup, &image_backup)
            }
        } else {
            Ok(())
        };

        delivery_after_clipboard_cleanup(
            paste_result.map(|sent_at| sent_at.is_some()), restore_result,
            |error| warn!("Clipboard restoration failed after paste attempt: {}", error),
        )
    }
}

/// Sends the paste key combination with the first Linux-native tool that works.
/// A tool that is installed but fails (ydotool without its daemon, wtype on a
/// compositor without the virtual-keyboard protocol) hands over to the next one.
/// Returns `false` when none of them sent it, so the caller falls back to enigo.
#[cfg(target_os = "linux")]
fn try_send_key_combo_linux(paste_method: &PasteMethod) -> bool {
    type SendKeyCombo = fn(&PasteMethod) -> Result<(), String>;
    let mut tools: Vec<(&str, SendKeyCombo)> = Vec::new();
    if is_wayland() {
        // Wayland: prefer wtype (but not on KDE or GNOME), then dotool, then ydotool
        // Note: wtype doesn't work on KDE (no zwp_virtual_keyboard_manager_v1 support)
        // or on GNOME/Mutter (same reason — Mutter deliberately does not implement
        // the virtual-keyboard-v1 protocol).
        if !is_kde_wayland() && !is_gnome_wayland() && is_wtype_available() {
            tools.push(("wtype", send_key_combo_via_wtype));
        }
        if is_dotool_available() {
            tools.push(("dotool", send_key_combo_via_dotool));
        }
    } else if is_xdotool_available() {
        // X11: prefer xdotool, then ydotool
        tools.push(("xdotool", send_key_combo_via_xdotool));
    }
    if is_ydotool_available() {
        tools.push(("ydotool", send_key_combo_via_ydotool));
    }

    for (name, send) in tools {
        info!("Using {} for key combo", name);
        match send(paste_method) {
            Ok(()) => return true,
            Err(e) => log::warn!("{} could not send the paste keys: {}", name, e),
        }
    }

    false
}

/// Attempts to type text directly using Linux-native tools.
/// Returns `Ok(true)` if a native tool handled it, `Ok(false)` to fall back to enigo.
#[cfg(target_os = "linux")]
fn try_direct_typing_linux(text: &str, preferred_tool: TypingTool) -> Result<bool, String> {
    // If user specified a tool, try only that one
    if preferred_tool != TypingTool::Auto {
        return match preferred_tool {
            TypingTool::Wtype if is_wtype_available() => {
                info!("Using user-specified wtype");
                type_text_via_wtype(text)?;
                Ok(true)
            }
            TypingTool::Kwtype if is_kwtype_available() => {
                info!("Using user-specified kwtype");
                type_text_via_kwtype(text)?;
                Ok(true)
            }
            TypingTool::Dotool if is_dotool_available() => {
                info!("Using user-specified dotool");
                type_text_via_dotool(text)?;
                Ok(true)
            }
            TypingTool::Ydotool if is_ydotool_available() => {
                info!("Using user-specified ydotool");
                type_text_via_ydotool(text)?;
                Ok(true)
            }
            TypingTool::Xdotool if is_xdotool_available() => {
                info!("Using user-specified xdotool");
                type_text_via_xdotool(text)?;
                Ok(true)
            }
            _ => Err(format!(
                "Typing tool {:?} is not available on this system",
                preferred_tool
            )),
        };
    }

    // Auto mode - existing fallback chain
    if is_wayland() {
        // KDE Wayland: prefer kwtype (uses KDE Fake Input protocol, supports umlauts)
        if is_kde_wayland() && is_kwtype_available() {
            info!("Using kwtype for direct text input on KDE Wayland");
            type_text_via_kwtype(text)?;
            return Ok(true);
        }
        // Wayland: prefer wtype, then dotool, then ydotool
        // Note: wtype doesn't work on KDE (no zwp_virtual_keyboard_manager_v1 support)
        // or on GNOME/Mutter (same reason — Mutter deliberately does not implement
        // the virtual-keyboard-v1 protocol).
        if !is_kde_wayland() && !is_gnome_wayland() && is_wtype_available() {
            info!("Using wtype for direct text input");
            type_text_via_wtype(text)?;
            return Ok(true);
        }
        if is_dotool_available() {
            info!("Using dotool for direct text input");
            type_text_via_dotool(text)?;
            return Ok(true);
        }
        if is_ydotool_available() {
            info!("Using ydotool for direct text input");
            type_text_via_ydotool(text)?;
            return Ok(true);
        }
    } else {
        // X11: prefer xdotool, then ydotool
        if is_xdotool_available() {
            info!("Using xdotool for direct text input");
            type_text_via_xdotool(text)?;
            return Ok(true);
        }
        if is_ydotool_available() {
            info!("Using ydotool for direct text input");
            type_text_via_ydotool(text)?;
            return Ok(true);
        }
    }

    Ok(false)
}

/// Returns the list of available typing tools on this system.
/// Always includes "auto" as the first entry.
#[cfg(target_os = "linux")]
pub fn get_available_typing_tools() -> Vec<String> {
    let mut tools = vec!["auto".to_string()];
    if is_wtype_available() {
        tools.push("wtype".to_string());
    }
    if is_kwtype_available() {
        tools.push("kwtype".to_string());
    }
    if is_dotool_available() {
        tools.push("dotool".to_string());
    }
    if is_ydotool_available() {
        tools.push("ydotool".to_string());
    }
    if is_xdotool_available() {
        tools.push("xdotool".to_string());
    }
    tools
}

/// Check if wtype is available (Wayland text input tool)
#[cfg(target_os = "linux")]
fn is_wtype_available() -> bool {
    Command::new("which")
        .arg("wtype")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Check if dotool is available (another Wayland text input tool)
#[cfg(target_os = "linux")]
fn is_dotool_available() -> bool {
    Command::new("which")
        .arg("dotool")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum YdotoolKeySyntax {
    Symbolic,
    RawKeycodes,
}

#[cfg(target_os = "linux")]
const YDOTOOL_UNKNOWN_HELP_FALLBACK: YdotoolKeySyntax = YdotoolKeySyntax::RawKeycodes;

#[cfg(target_os = "linux")]
static YDOTOOL_KEY_SYNTAX: OnceLock<YdotoolKeySyntax> = OnceLock::new();

/// Classifies `ydotool key --help` output without relying on version or distro metadata.
#[cfg(target_os = "linux")]
fn classify_ydotool_key_syntax(help: &str) -> Option<YdotoolKeySyntax> {
    let help = help.to_ascii_lowercase();

    // Check modern markers first in case a future help message mentions the legacy syntax.
    if help.contains("syntax: <keycode>:<pressed>")
        || help.contains("[keycodes]")
        || help.contains("using raw keycodes")
    {
        Some(YdotoolKeySyntax::RawKeycodes)
    } else if help.contains("separated by plus (+)")
        || (help.contains("<key sequence>") && help.contains("alt+r"))
    {
        Some(YdotoolKeySyntax::Symbolic)
    } else {
        None
    }
}

/// A `ydotool` command that can reach ydotoold when `YDOTOOL_SOCKET` is not set
/// (autostart, desktop launcher): distro packages put the socket in different
/// places, such as /tmp on Fedora and /run/ydotoold on NixOS.
#[cfg(target_os = "linux")]
fn ydotool_command() -> Command {
    let mut command = Command::new("ydotool");
    if std::env::var_os("YDOTOOL_SOCKET").is_none_or(|v| v.is_empty()) {
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
        let candidates = [
            format!("{runtime_dir}/.ydotool_socket"),
            "/tmp/.ydotool_socket".to_string(),
            "/run/ydotoold/socket".to_string(),
        ];
        // Only trust sockets owned by root or by us: /tmp is world-writable.
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::getuid() };
        if let Some(socket) = candidates
            .iter()
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.uid() == 0 || m.uid() == uid))
        {
            command.env("YDOTOOL_SOCKET", socket);
        }
    }
    command
}

/// Detects and caches a recognized ydotool key syntax. Unknown or failed probes are not cached,
/// allowing a transient daemon or PATH problem to recover on a later paste attempt.
#[cfg(target_os = "linux")]
fn detect_ydotool_key_syntax() -> YdotoolKeySyntax {
    if let Some(syntax) = YDOTOOL_KEY_SYNTAX.get() {
        return *syntax;
    }

    match ydotool_command().args(["key", "--help"]).output() {
        Ok(output) => {
            // ydotool 0.x writes help to stderr and its exit status varies by build.
            let mut help = String::from_utf8_lossy(&output.stdout).into_owned();
            if !help.is_empty() && !output.stderr.is_empty() {
                help.push('\n');
            }
            help.push_str(&String::from_utf8_lossy(&output.stderr));

            if let Some(syntax) = classify_ydotool_key_syntax(&help) {
                *YDOTOOL_KEY_SYNTAX.get_or_init(|| {
                    info!("Detected ydotool key syntax: {:?}", syntax);
                    syntax
                })
            } else {
                // Preserve Handy's existing behavior and compatibility with current ydotool.
                log::warn!(
                    "Could not recognize ydotool key --help output (exit status {:?}); using raw-keycode syntax",
                    output.status.code()
                );
                YDOTOOL_UNKNOWN_HELP_FALLBACK
            }
        }
        Err(error) => {
            log::warn!(
                "Could not query ydotool key syntax: {}; using raw-keycode syntax",
                error
            );
            YDOTOOL_UNKNOWN_HELP_FALLBACK
        }
    }
}

/// ydotool prints its errors, such as a missing ydotoold, on stdout rather than stderr.
#[cfg(target_os = "linux")]
fn ydotool_error(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    format!("ydotool failed ({}): {}", output.status, message)
}

/// Check if ydotool is available (uinput-based, works on both Wayland and X11)
#[cfg(target_os = "linux")]
fn is_ydotool_available() -> bool {
    Command::new("which")
        .arg("ydotool")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn is_xdotool_available() -> bool {
    Command::new("which")
        .arg("xdotool")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Check if kwtype is available (KDE Wayland virtual keyboard input tool)
#[cfg(target_os = "linux")]
fn is_kwtype_available() -> bool {
    Command::new("which")
        .arg("kwtype")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Check if wl-copy is available (Wayland clipboard tool)
#[cfg(target_os = "linux")]
fn is_wl_copy_available() -> bool {
    Command::new("which")
        .arg("wl-copy")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// Type text directly via wtype on Wayland.
#[cfg(target_os = "linux")]
fn type_text_via_wtype(text: &str) -> Result<(), String> {
    let output = Command::new("wtype")
        .arg("--") // Protect against text starting with -
        .arg(text)
        .output()
        .map_err(|e| format!("Failed to execute wtype: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("wtype failed: {}", stderr));
    }

    Ok(())
}

/// Type text directly via xdotool on X11.
#[cfg(target_os = "linux")]
fn type_text_via_xdotool(text: &str) -> Result<(), String> {
    let output = Command::new("xdotool")
        .arg("type")
        .arg("--clearmodifiers")
        .arg("--")
        .arg(text)
        .output()
        .map_err(|e| format!("Failed to execute xdotool: {}", e))?;

    // `--clearmodifiers` restores the modifiers that were held when xdotool
    // started. If the user releases one while xdotool is typing, that synthetic
    // restore can leave the modifier latched on the XTEST keyboard (#1817).
    // Release both sides of Handy's supported push-style modifiers to clear any
    // stale restore. Lock keys are intentionally excluded because key events
    // toggle them.
    //
    // The release is unconditional, so it can make a modifier that is still
    // physically held appear released until the next physical event. This is
    // preferable to leaving a synthetic modifier latched system-wide.
    //
    // Clean up before checking the typing status because xdotool may have
    // changed modifier state before returning an error. Cleanup remains
    // best-effort because the text may already have been partially or fully
    // typed, but failures are logged so they can be diagnosed.
    match Command::new("xdotool")
        .arg("keyup")
        .args([
            "Control_L",
            "Control_R",
            "Shift_L",
            "Shift_R",
            "Alt_L",
            "Alt_R",
            "Super_L",
            "Super_R",
        ])
        .output()
    {
        Ok(cleanup_output) if !cleanup_output.status.success() => {
            let stderr = String::from_utf8_lossy(&cleanup_output.stderr);
            log::warn!(
                "xdotool modifier cleanup failed with status {:?}: {}",
                cleanup_output.status.code(),
                stderr.trim()
            );
        }
        Err(error) => log::warn!("Failed to execute xdotool modifier cleanup: {}", error),
        _ => {}
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("xdotool failed: {}", stderr));
    }

    Ok(())
}

/// dotool reads one command per line, so text containing a newline would run its
/// later lines as commands. Type each line on its own and press Enter between them.
#[cfg(target_os = "linux")]
fn dotool_script(text: &str) -> String {
    let mut script = String::new();
    for (index, line) in text.replace('\r', "").split('\n').enumerate() {
        if index > 0 {
            script.push_str("key enter\n");
        }
        if !line.is_empty() {
            script.push_str("type ");
            script.push_str(line);
            script.push('\n');
        }
    }
    script
}

/// Type text directly via dotool (works on both Wayland and X11 via uinput).
#[cfg(target_os = "linux")]
fn type_text_via_dotool(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new("dotool")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn dotool: {}", e))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(dotool_script(text).as_bytes())
            .map_err(|e| format!("Failed to write to dotool stdin: {}", e))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed to wait for dotool: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("dotool failed: {}", stderr));
    }

    Ok(())
}

/// Type text directly via ydotool (uinput-based, requires ydotoold daemon).
#[cfg(target_os = "linux")]
fn type_text_via_ydotool(text: &str) -> Result<(), String> {
    let output = ydotool_command()
        .arg("type")
        .arg("--")
        .arg(text)
        .output()
        .map_err(|e| format!("Failed to execute ydotool: {}", e))?;

    if !output.status.success() {
        return Err(ydotool_error(&output));
    }

    Ok(())
}

/// Type text directly via kwtype (KDE Wayland virtual keyboard, uses KDE Fake Input protocol).
#[cfg(target_os = "linux")]
fn type_text_via_kwtype(text: &str) -> Result<(), String> {
    let output = Command::new("kwtype")
        .arg("--")
        .arg(text)
        .output()
        .map_err(|e| format!("Failed to execute kwtype: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("kwtype failed: {}", stderr));
    }

    Ok(())
}

/// Write text to clipboard via wl-copy (Wayland clipboard tool).
/// Uses Stdio::null() to avoid blocking on repeated calls — wl-copy forks a
/// daemon that inherits piped fds, causing read_to_end to hang indefinitely.
#[cfg(target_os = "linux")]
fn write_clipboard_via_wl_copy(text: &str) -> Result<(), String> {
    use std::process::Stdio;
    let status = Command::new("wl-copy")
        .arg("--")
        .arg(text)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("Failed to execute wl-copy: {}", e))?;

    if !status.success() {
        return Err("wl-copy failed".into());
    }

    Ok(())
}

/// Send a key combination (e.g., Ctrl+V) via wtype on Wayland.
#[cfg(target_os = "linux")]
fn send_key_combo_via_wtype(paste_method: &PasteMethod) -> Result<(), String> {
    let args: Vec<&str> = match paste_method {
        PasteMethod::CtrlV => vec!["-M", "ctrl", "-k", "v", "-m", "ctrl"],
        PasteMethod::ShiftInsert => vec!["-M", "shift", "-k", "Insert", "-m", "shift"],
        PasteMethod::CtrlShiftV => vec![
            "-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl",
        ],
        _ => return Err("Unsupported paste method".into()),
    };

    let output = Command::new("wtype")
        .args(&args)
        .output()
        .map_err(|e| format!("Failed to execute wtype: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("wtype failed: {}", stderr));
    }

    Ok(())
}

/// Send a key combination (e.g., Ctrl+V) via dotool.
#[cfg(target_os = "linux")]
fn send_key_combo_via_dotool(paste_method: &PasteMethod) -> Result<(), String> {
    let command;
    match paste_method {
        PasteMethod::CtrlV => command = "echo key ctrl+v | dotool",
        PasteMethod::ShiftInsert => command = "echo key shift+insert | dotool",
        PasteMethod::CtrlShiftV => command = "echo key ctrl+shift+v | dotool",
        _ => return Err("Unsupported paste method".into()),
    }
    use std::process::Stdio;
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("Failed to execute dotool: {}", e))?;
    if !status.success() {
        return Err("dotool failed".into());
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn ydotool_key_args(
    paste_method: &PasteMethod,
    syntax: YdotoolKeySyntax,
) -> Result<&'static [&'static str], String> {
    let args = match (paste_method, syntax) {
        (PasteMethod::CtrlV, YdotoolKeySyntax::Symbolic) => &["key", "ctrl+v"][..],
        (PasteMethod::CtrlShiftV, YdotoolKeySyntax::Symbolic) => &["key", "ctrl+shift+v"][..],
        (PasteMethod::ShiftInsert, YdotoolKeySyntax::Symbolic) => &["key", "shift+insert"][..],
        (PasteMethod::CtrlV, YdotoolKeySyntax::RawKeycodes) => {
            &["key", "29:1", "47:1", "47:0", "29:0"][..]
        }
        (PasteMethod::CtrlShiftV, YdotoolKeySyntax::RawKeycodes) => {
            &["key", "29:1", "42:1", "47:1", "47:0", "42:0", "29:0"][..]
        }
        (PasteMethod::ShiftInsert, YdotoolKeySyntax::RawKeycodes) => {
            &["key", "42:1", "110:1", "110:0", "42:0"][..]
        }
        _ => return Err("Unsupported paste method".into()),
    };

    Ok(args)
}

/// Send a key combination (e.g., Ctrl+V) via ydotool (requires ydotoold daemon).
#[cfg(target_os = "linux")]
fn send_key_combo_via_ydotool(paste_method: &PasteMethod) -> Result<(), String> {
    let syntax = detect_ydotool_key_syntax();
    let args = ydotool_key_args(paste_method, syntax)?;

    let output = ydotool_command()
        .args(args)
        .output()
        .map_err(|e| format!("Failed to execute ydotool: {}", e))?;

    if !output.status.success() {
        return Err(ydotool_error(&output));
    }

    Ok(())
}

/// Send a key combination (e.g., Ctrl+V) via xdotool on X11.
#[cfg(target_os = "linux")]
fn send_key_combo_via_xdotool(paste_method: &PasteMethod) -> Result<(), String> {
    let key_combo = match paste_method {
        PasteMethod::CtrlV => "ctrl+v",
        PasteMethod::CtrlShiftV => "ctrl+shift+v",
        PasteMethod::ShiftInsert => "shift+Insert",
        _ => return Err("Unsupported paste method".into()),
    };

    let output = Command::new("xdotool")
        .arg("key")
        .arg("--clearmodifiers")
        .arg(key_combo)
        .output()
        .map_err(|e| format!("Failed to execute xdotool: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("xdotool failed: {}", stderr));
    }

    Ok(())
}

/// Longest an external paste script may run before it is killed.
const EXTERNAL_SCRIPT_TIMEOUT: Duration = Duration::from_millis(crate::settings::EXTERNAL_SCRIPT_TIMEOUT_MS);

/// Pastes text by invoking an external script.
/// The script receives the text to paste as a single argument.
fn paste_via_external_script(
    text: &str,
    script_path: &str,
    timeout: Duration,
    can_continue: impl Fn() -> bool,
) -> Result<bool, String> {
    info!("Pasting via external script: {}", script_path);

    // Do not capture the script's stdio. Wayland clipboard helpers such as
    // wl-copy may fork a background selection daemon that inherits those file
    // descriptors; waiting for captured output would then block until the
    // clipboard selection is replaced instead of returning after the script
    // itself exits.
    use std::process::Stdio;
    if !can_continue() { return Ok(false); }
    let mut command = Command::new(script_path);
    command.arg(text)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()
        .map_err(|e| format!("Failed to execute external script '{}': {}", script_path, e))?;

    // A hung script must not block output (and the input system) forever.
    let deadline = Instant::now() + timeout;
    let status = loop {
        if !can_continue() || crate::output_dispatch::is_cancelled() {
            terminate_external_script(&mut child);
            return Ok(false);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                terminate_external_script(&mut child);
                return Err(format!(
                    "External script '{}' did not finish within {} seconds",
                    script_path,
                    timeout.as_secs_f64()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                terminate_external_script(&mut child);
                return Err(format!(
                    "Failed to wait for external script '{}': {}",
                    script_path, e
                ))
            }
        }
    };

    if !status.success() {
        return Err(format!(
            "External script '{}' failed with exit code {:?}",
            script_path,
            status.code()
        ));
    }

    Ok(true)
}

fn terminate_external_script(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // The script may have spawned a delayed paste helper. Kill the whole
        // process group so it cannot insert after cancellation or a timeout.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Types text directly by simulating individual key presses.
fn paste_direct(app_handle: &AppHandle, text: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if try_direct_typing_linux(text, get_settings(app_handle).typing_tool)? {
            return Ok(());
        }
        info!("Falling back to enigo for direct text input");
    }

    let text = text.to_string();
    with_enigo(app_handle, move |enigo| input::paste_text_direct(enigo, &text))
}

/// Captures stdout without blocking cancellation on a full pipe or inherited fd.
/// The argument contract stays the same as the existing external paste mode.
fn capture_external_script(
    text: &str,
    script_path: &str,
    timeout: Duration,
    can_continue: impl Fn() -> bool,
) -> Result<Option<String>, String> {
    use std::io::Read;
    use std::process::Stdio;
    use std::sync::mpsc;
    const MAX_OUTPUT_BYTES: u64 = 8 * 1024 * 1024;
    if !can_continue() { return Ok(None); }
    let mut command = Command::new(script_path);
    command.arg(text).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()
        .map_err(|e| format!("Failed to execute external script '{}': {}", script_path, e))?;
    let stdout = child.stdout.take().expect("stdout was piped");
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::Builder::new().name("script-stdout".into()).spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(MAX_OUTPUT_BYTES + 1).read_to_end(&mut bytes)
            .map_err(|e| format!("Failed to read external script output: {}", e))
            .and_then(|_| {
                if bytes.len() as u64 > MAX_OUTPUT_BYTES {
                    Err("External script output exceeds 8 MiB".to_string())
                } else {
                    String::from_utf8(bytes).map_err(|_| "External script output is not valid UTF-8".to_string())
                }
            });
        let _ = sender.send(result);
    });
    if let Err(error) = reader {
        terminate_external_script(&mut child);
        return Err(format!("Failed to read external script output: {}", error));
    }
    let deadline = Instant::now() + timeout;
    let mut exited = false;
    let mut output = None;
    loop {
        if !can_continue() || crate::output_dispatch::is_cancelled() {
            terminate_external_script(&mut child);
            return Ok(None);
        }
        match receiver.try_recv() {
            Ok(Ok(text)) => output = Some(text),
            Ok(Err(error)) => {
                terminate_external_script(&mut child);
                return Err(error);
            }
            Err(mpsc::TryRecvError::Disconnected) if output.is_none() => {
                terminate_external_script(&mut child);
                return Err("External script output reader stopped unexpectedly".to_string());
            }
            _ => {}
        }
        if !exited {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => exited = true,
                Ok(Some(status)) => {
                    terminate_external_script(&mut child);
                    return Err(format!("External script '{}' failed with exit code {:?}", script_path, status.code()));
                }
                Ok(None) => {}
                Err(error) => {
                    terminate_external_script(&mut child);
                    return Err(format!("Failed to wait for external script: {}", error));
                }
            }
        }
        if exited && output.is_some() {
            let mut text = output.take().unwrap();
            // Remove one shell-print newline, preserving intentional whitespace.
            if text.ends_with('\n') {
                text.pop();
                if text.ends_with('\r') { text.pop(); }
            }
            return Ok(Some(text));
        }
        // This also bounds a descendant that keeps stdout open after its parent exits.
        if Instant::now() >= deadline {
            terminate_external_script(&mut child);
            return Err(format!("External script '{}' did not finish within {} seconds", script_path, timeout.as_secs_f64()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

enum ExternalScriptDelivery { Cancelled, Empty, Delivered }

/// Hands text to the script, or inserts its stdout when explicitly enabled.
fn paste_external_script(app_handle: &AppHandle, text: &str, can_continue: impl Fn() -> bool) -> Result<ExternalScriptDelivery, String> {
    let settings = get_settings(app_handle);
    let script_path = settings.external_script_path
        .filter(|path| !path.trim().is_empty())
        .ok_or("External script path is not configured")?;
    if !settings.external_script_capture_stdout {
        return paste_via_external_script(text, &script_path, EXTERNAL_SCRIPT_TIMEOUT, can_continue)
            .map(|delivered| if delivered { ExternalScriptDelivery::Delivered } else { ExternalScriptDelivery::Cancelled });
    }
    let Some(output) = capture_external_script(text, &script_path, EXTERNAL_SCRIPT_TIMEOUT, &can_continue)? else {
        return Ok(ExternalScriptDelivery::Cancelled);
    };
    if !can_continue() || crate::output_dispatch::is_cancelled() { return Ok(ExternalScriptDelivery::Cancelled); }
    if output.is_empty() { return Ok(ExternalScriptDelivery::Empty); }
    paste_direct(app_handle, &output)?;
    Ok(ExternalScriptDelivery::Delivered)
}

fn send_return_key(app: &AppHandle, key_type: AutoSubmitKey) -> Result<(), String> {
    send_output_key(app, match key_type {
        AutoSubmitKey::Enter => "enter",
        AutoSubmitKey::CtrlEnter => "ctrl+enter",
        AutoSubmitKey::CmdEnter => "meta+enter",
    })
}

fn should_send_auto_submit(auto_submit: bool, paste_method: PasteMethod) -> bool {
    auto_submit && paste_method != PasteMethod::None
}

pub(crate) fn output_foreground_window() -> Option<usize> {
    #[cfg(target_os = "windows")]
    {
        let hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        (!hwnd.0.is_null()).then_some(hwnd.0 as usize)
    }
    #[cfg(not(target_os = "windows"))]
    { None }
}

/// Restores focus to a previously captured foreground window handle.
/// Returns true if the target window is now (or was already) the foreground window.
pub(crate) fn restore_foreground_window(target_window: Option<usize>) -> bool {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
            SetForegroundWindow, ShowWindow, SW_RESTORE,
        };

        let Some(raw_hwnd) = target_window else {
            return false;
        };
        let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
        if hwnd.0.is_null() {
            return false;
        }

        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                debug!("Target window handle is no longer valid; skipping focus restore");
                return false;
            }
            if GetForegroundWindow() == hwnd {
                return true;
            }
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd).as_bool() {
                return true;
            }

            // Fallback when focus already left our overlay process: briefly attach
            // input queues to transfer activation back to the saved window.
            let current_thread = GetCurrentThreadId();
            let fg_hwnd = GetForegroundWindow();
            let fg_thread = if fg_hwnd.0.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg_hwnd, None)
            };
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            let attached_fg = fg_thread != 0
                && fg_thread != current_thread
                && AttachThreadInput(current_thread, fg_thread, true).as_bool();
            let attached_target = target_thread != 0
                && target_thread != current_thread
                && target_thread != fg_thread
                && AttachThreadInput(current_thread, target_thread, true).as_bool();

            let restored = SetForegroundWindow(hwnd).as_bool();

            if attached_target {
                let _ = AttachThreadInput(current_thread, target_thread, false);
            }
            if attached_fg {
                let _ = AttachThreadInput(current_thread, fg_thread, false);
            }

            restored || GetForegroundWindow() == hwnd
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = target_window;
        false
    }
}

/// Encodes an RGBA8 image into a bottom-up 32-bit BGRA Windows `CF_DIB` buffer
/// (40-byte `BITMAPINFOHEADER` with `BI_RGB` compression followed by pixel rows).
pub(crate) fn encode_rgba_to_dib(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<Vec<u8>, String> {
    const BITMAPINFOHEADER_SIZE: usize = 40;
    if width == 0 || height == 0 {
        return Err("Cannot encode empty image to DIB".to_string());
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "Image dimensions overflow DIB buffer calculation".to_string())?;
    let expected_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| "Image byte size overflows DIB buffer calculation".to_string())?;
    if rgba.len() != expected_len {
        return Err(format!(
            "RGBA buffer length mismatch: expected {} bytes for {}x{}, got {}",
            expected_len,
            width,
            height,
            rgba.len()
        ));
    }
    let width_i32 = i32::try_from(width)
        .map_err(|_| "Image width exceeds Windows BITMAPINFOHEADER limit".to_string())?;
    let height_i32 = i32::try_from(height)
        .map_err(|_| "Image height exceeds Windows BITMAPINFOHEADER limit".to_string())?;
    let image_size_u32 = u32::try_from(expected_len)
        .map_err(|_| "Image byte size exceeds Windows BITMAPINFOHEADER limit".to_string())?;

    let mut dib = Vec::with_capacity(BITMAPINFOHEADER_SIZE + expected_len);
    // BITMAPINFOHEADER (40 bytes, little-endian)
    dib.extend_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize
    dib.extend_from_slice(&width_i32.to_le_bytes()); // biWidth
    dib.extend_from_slice(&height_i32.to_le_bytes()); // biHeight (>0 = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&image_size_u32.to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let row_bytes = (width as usize) * 4;
    for y in (0..height as usize).rev() {
        let row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            dib.push(px[2]); // B
            dib.push(px[1]); // G
            dib.push(px[0]); // R
            dib.push(px[3]); // A
        }
    }

    Ok(dib)
}

/// Resolves the OS shortcut used to paste an image attachment.
/// `Ctrl+Shift+V` strips images in many Chromium/Electron apps, so clipboard image
/// delivery uses standard `Ctrl+V` for all active paste methods except `None`.
fn annotated_image_paste_method(paste_method: PasteMethod) -> Option<PasteMethod> {
    match paste_method {
        PasteMethod::None => None,
        PasteMethod::CtrlV
        | PasteMethod::CtrlShiftV
        | PasteMethod::ShiftInsert
        | PasteMethod::Direct
        | PasteMethod::ExternalScript => Some(PasteMethod::CtrlV),
    }
}

/// Resolves how dictated text is pasted after an annotated screenshot image.
fn annotated_text_paste_method(paste_method: PasteMethod) -> PasteMethod {
    match paste_method {
        PasteMethod::ExternalScript => PasteMethod::CtrlV,
        other => other,
    }
}

fn output_target_is_current(target_window: Option<usize>, current_window: Option<usize>) -> bool {
    (!cfg!(target_os = "windows") || target_window.is_some())
        && target_window == current_window
}

fn output_target_allows_delivery(
    check_active_window: bool,
    target_window: Option<usize>,
    current_window: impl FnOnce() -> Option<usize>,
) -> bool {
    !check_active_window || output_target_is_current(target_window, current_window())
}

fn wait_for_output_delay(delay_ms: u64, can_continue: &impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(delay_ms.min(5000));
    while Instant::now() < deadline {
        if !can_continue() { return false; }
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(10)));
    }
    can_continue()
}

fn parse_output_key(value: &str) -> Result<(Vec<Key>, Key), String> {
    let parts: Vec<_> = value.split('+').map(str::trim).collect();
    let (last, modifiers) = parts.split_last().ok_or("An opening key is required")?;
    let mut keys = Vec::new();
    for modifier in modifiers {
        let key = match *modifier {
            "ctrl" | "control" => Key::Control,
            "shift" => Key::Shift,
            "alt" | "option" => Key::Alt,
            "win" | "super" | "meta" | "command" | "cmd" => Key::Meta,
            _ => return Err(format!("Unsupported opening-key modifier: {}", modifier)),
        };
        if !keys.contains(&key) { keys.push(key); }
    }
    let key = match *last {
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "space" => Key::Space,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "capslock" => Key::CapsLock,
        "delete" => Key::Delete,
        #[cfg(not(target_os = "macos"))]
        "insert" => Key::Insert,
        #[cfg(not(target_os = "macos"))]
        "printscreen" => Key::PrintScr,
        #[cfg(not(target_os = "macos"))]
        "pause" => Key::Pause,
        #[cfg(not(target_os = "macos"))]
        "numlock" => Key::Numlock,
        #[cfg(target_os = "windows")]
        "scrolllock" => Key::Scroll,
        #[cfg(target_os = "linux")]
        "scrolllock" => Key::ScrollLock,
        #[cfg(target_os = "windows")]
        "menu" => Key::Apps,
        #[cfg(target_os = "linux")]
        "menu" => Key::LMenu,
        "numpad 0" => Key::Numpad0, "numpad 1" => Key::Numpad1,
        "numpad 2" => Key::Numpad2, "numpad 3" => Key::Numpad3,
        "numpad 4" => Key::Numpad4, "numpad 5" => Key::Numpad5,
        "numpad 6" => Key::Numpad6, "numpad 7" => Key::Numpad7,
        "numpad 8" => Key::Numpad8, "numpad 9" => Key::Numpad9,
        "numpad *" => Key::Multiply,
        "numadd" => Key::Add,
        "numpad -" => Key::Subtract,
        "numpad ." => Key::Decimal,
        "numpad /" => Key::Divide,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "up" | "arrowup" => Key::UpArrow,
        "down" | "arrowdown" => Key::DownArrow,
        "left" | "arrowleft" => Key::LeftArrow,
        "right" | "arrowright" => Key::RightArrow,
        "f1" => Key::F1, "f2" => Key::F2, "f3" => Key::F3, "f4" => Key::F4,
        "f5" => Key::F5, "f6" => Key::F6, "f7" => Key::F7, "f8" => Key::F8,
        "f9" => Key::F9, "f10" => Key::F10, "f11" => Key::F11, "f12" => Key::F12,
        "f13" => Key::F13, "f14" => Key::F14, "f15" => Key::F15, "f16" => Key::F16,
        "f17" => Key::F17, "f18" => Key::F18, "f19" => Key::F19, "f20" => Key::F20,
        #[cfg(not(target_os = "macos"))]
        "f21" => Key::F21,
        #[cfg(not(target_os = "macos"))]
        "f22" => Key::F22,
        #[cfg(not(target_os = "macos"))]
        "f23" => Key::F23,
        #[cfg(not(target_os = "macos"))]
        "f24" => Key::F24,
        // Browser capture identifies the physical punctuation key. Preserve
        // that key on Windows so games receive a key event, not Unicode input.
        name if matches!(name, ";" | "=" | "," | "-" | "." | "/" | "`" | "[" | "\\" | "]" | "'") => {
            #[cfg(target_os = "windows")]
            {
                let virtual_key = match name {
                    ";" => 0xBA, "=" => 0xBB, "," => 0xBC, "-" => 0xBD,
                    "." => 0xBE, "/" => 0xBF, "`" => 0xC0, "[" => 0xDB,
                    "\\" => 0xDC, "]" => 0xDD, "'" => 0xDE,
                    _ => unreachable!(),
                };
                Key::Other(virtual_key)
            }
            #[cfg(not(target_os = "windows"))]
            { Key::Unicode(name.chars().next().unwrap()) }
        }
        name if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() => {
            let character = name.chars().next().unwrap();
            #[cfg(target_os = "windows")]
            { Key::Other(character.to_ascii_uppercase() as u32) }
            #[cfg(not(target_os = "windows"))]
            { Key::Unicode(character) }
        }
        _ => return Err(format!("Unsupported opening key: {}", last)),
    };
    Ok((keys, key))
}

pub(crate) fn validate_output_key(value: &str) -> Result<(), String> {
    parse_output_key(value).map(|_| ())
}

fn send_output_key(app: &AppHandle, value: &str) -> Result<(), String> {
    let (modifiers, key) = parse_output_key(value)?;
    with_enigo(app, move |enigo| {
        let mut pressed = Vec::new();
        let result = (|| {
            for modifier in modifiers {
                enigo.key(modifier, Direction::Press).map_err(|error| error.to_string())?;
                pressed.push(modifier);
            }
            enigo.key(key, Direction::Click).map_err(|error| error.to_string())
        })();
        let mut release_error = None;
        for modifier in pressed.into_iter().rev() {
            if let Err(error) = enigo.key(modifier, Direction::Release) {
                release_error = Some(error.to_string());
            }
        }
        result.and_then(|_| release_error.map_or(Ok(()), Err))
    })
}

/// Presses a validated key combination with the managed keyboard (opening/cancel keys).
pub(crate) fn press_output_key_now(app: &AppHandle, value: &str) -> Result<(), String> {
    let _output_guard = lock_output();
    send_output_key(app, value)
}

/// After-insertion key for a recording whose opening key was pressed at start. The text
/// went in live, so this runs only when all of it was delivered and the key's window is
/// still in front.
pub(crate) fn send_early_session_submit(
    app: &AppHandle,
    settings: &ResolvedOutputSettings,
    target_window: Option<usize>,
    can_continue: &impl Fn() -> bool,
) {
    let target_is_current = || output_target_allows_delivery(
        settings.check_active_window, target_window, output_foreground_window);
    let output_can_continue = || can_continue() && target_is_current();
    if !should_send_auto_submit(settings.auto_submit, settings.paste_method)
        || !output_can_continue()
        || !wait_for_output_delay(settings.auto_submit_delay_ms, &output_can_continue)
    {
        return;
    }
    let _output_guard = lock_output();
    if let Err(error) = send_return_key(app, settings.auto_submit_key) {
        warn!("Text was inserted, but the submit key failed: {}", error);
    }
}

/// After finalization released the streaming clipboard session, trailing
/// whitespace or a delayed protected suffix must preserve the complete transcript
/// already published to the clipboard instead of replacing it with that suffix.
fn streaming_fallback_output(settings: &ResolvedOutputSettings) -> ResolvedOutputSettings {
    let mut output = settings.clone();
    if !restores_clipboard_contents(output.clipboard_handling) {
        output.clipboard_handling = ClipboardHandling::RestorePlainText;
    }
    output
}

/// Called once at the final delivery boundary, after all queued live chunks.
pub(crate) fn complete_dictation_output(
    app: &AppHandle,
    operation_id: u64,
    final_text: &str,
    can_continue: impl Fn() -> bool,
) -> Result<bool, String> {
    // Consume the configuration before delivery so every return path,
    // including an interrupted delay or clipboard error, releases it.
    let config = lock_dictation_output_sessions().take(operation_id);
    let Some(DictationOutputSession { settings, mut delivered, failed, chunk_error, live_buffer_required, mut held_whitespace, .. }) = config else {
        return finalize_streaming_paste_session_if_matches(app, operation_id, final_text);
    };
    if !can_continue() || final_text.trim().is_empty() {
        // Any held trailing whitespace is dropped with the session.
        crate::live_output_buffer::cancel_unfinished(operation_id);
        end_streaming_paste_session_if_matches(app, operation_id)?;
        return Ok(false);
    }
    if settings.buffers_live_session_output() {
        crate::live_output_buffer::cancel_unfinished(operation_id);
        return paste_dictation_output(final_text.to_string(), app.clone(), &settings, can_continue,
            operation_id);
    }
    // Opening key pressed at recording start: live text went into the opened chat. Only
    // its delay and the after-insertion key remain. If the key was never pressed, nothing
    // was inserted and the text stays in History.
    let early_press = match settings.early_opening_key.settled_state() {
        crate::early_open::EarlyKeyState::Idle => None,
        crate::early_open::EarlyKeyState::Pressed { at, window } => Some((at, window)),
        state => {
            warn!("Live output skipped: the opening key was not pressed at recording start ({:?})", state);
            crate::live_output_buffer::cancel_unfinished(operation_id);
            end_streaming_paste_session_if_matches(app, operation_id)?;
            return Err(OPENING_KEY_NOT_PRESSED_ERROR.to_string());
        }
    };
    if let Some((at, _)) = early_press {
        // Held live text is released only after the key's delay; wait it out before `finish`.
        let remaining = crate::early_open::remaining_delay_ms(settings.recording_start_delay_ms, at.elapsed());
        if !wait_for_output_delay(remaining, &can_continue) {
            crate::live_output_buffer::cancel_unfinished(operation_id);
            end_streaming_paste_session_if_matches(app, operation_id)?;
            return Ok(false);
        }
    }
    // Manual clipboard fallback follows the same opening-key and pinned-window
    // gates as live text. Decide under the output locks before removing either
    // session, and query elevation once so a negative decision cannot destroy a
    // protected remainder or the streaming clipboard backup.
    if uses_elevated_clipboard_fallback(&settings) {
        let _clipboard_guard = lock_clipboard_transaction("copying for an elevated window")?;
        let mut streaming = STREAMING_PASTE_SESSION.lock()
            .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
        let _output_guard = lock_output();
        let early_target_current = early_press.is_none_or(|(_, window)|
            output_target_allows_delivery(settings.check_active_window, window, output_foreground_window));
        if can_continue() && early_target_current
            && crate::live_output_buffer::target_allows_clipboard_fallback(operation_id)
            && crate::utils::foreground_window_is_elevated()
        {
            crate::live_output_buffer::cancel_unfinished(operation_id);
            if streaming.as_ref().is_some_and(|session| session.operation_id == operation_id) {
                if let Some(session) = streaming.take() {
                    restore_streaming_session(session, app)?;
                }
            }
            copy_for_elevated_window(final_text, &settings, || true,
                |text, excluded| write_transcription_text(app, text, excluded))?;
        }
    }
    // Same route as chunks, and before `finish`, so ordering and window protection hold.
    let trailing = fitted_live_trailing(operation_id, settings.trailing_whitespace_mode, final_text,
        held_whitespace.resolve(settings.trailing_whitespace_mode));
    if !trailing.is_empty() && settings.paste_method != PasteMethod::None {
        let protected = route_live_buffer_chunk(live_buffer_required, ||
            crate::live_output_buffer::enqueue(app, operation_id, trailing.clone())).is_some();
        if !protected {
            // Only trailing whitespace: the dictated text itself is already in, so a failure
            // here is logged and does not mark the dictation as undelivered.
            let output = streaming_fallback_output(&settings);
            match paste_stream_chunk_with_output(trailing, app.clone(), Some(&output), Some(operation_id), None, None, || true) {
                Ok(()) => delivered = true,
                Err(error) => warn!("Trailing whitespace after live dictation was not inserted: {}", error),
            }
        }
    }
    // A failed chunk leaves the target incomplete. Still publish the complete
    // transcript so the clipboard/history fallback holds the full text.
    let cleanup_result = finalize_streaming_paste_session_if_matches(app, operation_id, final_text)
        .map(|_| ());
    let live_finish = crate::live_output_buffer::finish_detailed(app, operation_id);
    let retained_live_output = live_finish.is_some();
    let delivered_to_target = retained_live_output || streaming_delivery_succeeded(
        delivered, failed, settings.paste_method, can_continue());
    let delivery_result = match chunk_error.filter(|_| !retained_live_output) {
        Some(error) => Err(error),
        None => Ok(delivered_to_target),
    };
    let result = delivery_after_clipboard_cleanup(delivery_result, cleanup_result, |error| {
        warn!("Streaming dictation final clipboard update or restoration failed after chunk delivery: {}", error);
    });
    if let Some((_, window)) = early_press {
        settings.early_opening_key.mark_completed();
        // Pressed only after the trailing-whitespace tail above was delivered, and only if
        // everything reached the window that received the opening key.
        if live_finish.unwrap_or(!failed) {
            send_early_session_submit(app, &settings, window, &can_continue);
        }
    }
    result
}

/// Override only this paste operation, without changing saved settings.
pub(crate) fn paste_with_method_override(
    text: String,
    app_handle: AppHandle,
    method: Option<PasteMethod>,
) -> Result<(), String> {
    let output = generic_paste_output(&get_settings(&app_handle), method);
    paste_with_resolved_output(text, app_handle, output)
}

fn generic_paste_output(
    settings: &crate::settings::AppSettings,
    method: Option<PasteMethod>,
) -> ResolvedOutputSettings {
    let mut output = ResolvedOutputSettings::resolve(settings, None);
    output.paste_method = method.unwrap_or(settings.paste_method);
    // Generic pastes skip opening keys but retain the configured submit action.
    output.before_insert_key.clear();
    output.recording_start_key.clear();
    output
}

// Keep capture and delivery paired even if the user changes settings during the LLM request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiReplaceMode {
    CopyOnly,
    Protected { window: usize },
    Replace { restore_on_error: bool },
}

impl AiReplaceMode {
    pub(crate) fn new(method: PasteMethod, restore_on_error: bool) -> Self {
        match method {
            PasteMethod::None => Self::CopyOnly,
            _ => Self::Replace { restore_on_error },
        }
    }

    pub(crate) fn restore_on_error(self) -> bool {
        matches!(self, Self::Replace { restore_on_error: true })
    }

    pub(crate) fn capture(self, app: &AppHandle, allow_no_selection: bool, target: Option<usize>) -> Result<String, String> {
        let window = output_foreground_window();
        let copied = capture_selection_copy_after_release(input::wait_for_modifiers_released, || {
            capture_selection_text_copy_ready(app, target)
        })?;
        self.capture_after_copy(copied, allow_no_selection, || capture_selection_text(app, window))
    }

    fn capture_after_copy(
        self,
        copied: String,
        allow_no_selection: bool,
        cut: impl FnOnce() -> Result<String, String>,
    ) -> Result<String, String> {
        if copied.is_empty() && allow_no_selection {
            return Ok(copied);
        }
        if copied.trim().is_empty() {
            return Err("Could not capture selection.".to_string());
        }
        if !matches!(self, Self::Replace { .. }) {
            return Ok(copied);
        }
        cut()
    }

    // False means no text was inserted and the result needs manual review.
    pub(crate) fn apply(
        self, text: String, original: &str, app: AppHandle, cancelled: impl Fn() -> bool,
    ) -> Result<bool, String> {
        match self {
            Self::Protected { window } => {
                let current = || !cancelled() && output_foreground_window() == Some(window);
                let output = generic_paste_output(&get_settings(&app), None);
                if matches!(output.paste_method, PasteMethod::None | PasteMethod::ExternalScript)
                    || !ai_replace_selection_matches(original, &current, || {
                        capture_selection_copy_after_release(input::wait_for_modifiers_released, || {
                            capture_selection_text_copy_ready(&app, Some(window))
                        })
                    })
                {
                    return Ok(false);
                }
                paste_with_output_settings(text, app, &output, current)
            }
            Self::CopyOnly => {
                let settings = ResolvedOutputSettings::resolve(&get_settings(&app), None);
                let _clipboard_guard = lock_clipboard_transaction("copying AI Replace result")?;
                let _output_guard = lock_output();
                write_transcription_text(
                    &app,
                    &convert_text_for_clipboard(&text, settings.convert_lf_to_crlf),
                    exclude_final_write_from_history(&settings),
                ).map(|_| true)
            }
            Self::Replace { .. } => paste_with_method_override(text, app, None).map(|_| true),
        }
    }
}

fn ai_replace_selection_matches(
    original: &str,
    current: impl Fn() -> bool,
    read: impl FnOnce() -> Result<String, String>,
) -> bool {
    !original.is_empty() && current() && read().is_ok_and(|text| text == original) && current()
}

fn ai_replace_restore_output(settings: &crate::settings::AppSettings) -> ResolvedOutputSettings {
    ResolvedOutputSettings::resolve(settings, None).without_key_actions()
}

pub(crate) fn restore_ai_replace_selection(text: String, app_handle: AppHandle) -> Result<(), String> {
    let output = ai_replace_restore_output(&get_settings(&app_handle));
    paste_with_resolved_output(text, app_handle, output)
}

fn paste_with_resolved_output(
    text: String,
    app_handle: AppHandle,
    output: ResolvedOutputSettings,
) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    if !paste_with_output_settings(text, app_handle, &output, || true)? {
        return Err("Paste was cancelled because the target window changed or could not be identified".to_string());
    }
    Ok(())
}

/// Returns false when the text did not reach the target. `PasteMethod::None`
/// completes without inserting, matching the legacy successful paste result.
pub(crate) fn paste_with_output_settings(
    text: String,
    app_handle: AppHandle,
    settings: &ResolvedOutputSettings,
    can_continue: impl Fn() -> bool,
) -> Result<bool, String> {
    paste_fitted(text, app_handle, settings, can_continue, None)
}

/// [`paste_with_output_settings`] for a finished dictation: with Smart Spacing on, the
/// inserted text is fitted to the text around the caret.
pub(crate) fn paste_dictation_output(
    text: String,
    app_handle: AppHandle,
    settings: &ResolvedOutputSettings,
    can_continue: impl Fn() -> bool,
    operation_id: u64,
) -> Result<bool, String> {
    let app_settings = get_settings(&app_handle);
    let mut fitted = None;
    if app_settings.smart_spacing_enabled && !text.trim().is_empty() {
        if smart_spacing_applies(settings) {
            // A held hotkey would turn Backspace into "delete word".
            let can_erase = input::wait_for_modifiers_released(Duration::from_millis(300));
            fitted = smart_spacing::prepare_for_operation(
                &app_handle, operation_id, &text, can_erase,
                &dictation_spacing_language(operation_id), &app_settings.custom_words,
            );
        } else {
            smart_spacing::forget_last_paste();
        }
    }
    paste_fitted(text, app_handle, settings, can_continue, fitted)
}

/// `fitted` reshapes only what goes into the field; clipboard copies keep `text`.
fn paste_fitted(
    text: String,
    app_handle: AppHandle,
    settings: &ResolvedOutputSettings,
    can_continue: impl Fn() -> bool,
    fitted: Option<smart_spacing::Fitted>,
) -> Result<bool, String> {
    if text.is_empty() || !can_continue() {
        return Ok(false);
    }
    if settings.paste_method == PasteMethod::None {
        info!("PasteMethod::None selected - skipping paste action");
        return Ok(true);
    }
    // Opening key pressed at recording start: it is not pressed again, the target is the
    // window that received it, and only the rest of its delay is waited. A key that was
    // never pressed (failed, or the recording ended first) means nothing is inserted.
    let early_press = match settings.early_opening_key.settled_state() {
        crate::early_open::EarlyKeyState::Idle => None,
        crate::early_open::EarlyKeyState::Pressed { at, window } => Some((at, window)),
        state => {
            warn!("Insertion skipped: the opening key was not pressed at recording start ({:?})", state);
            return Err(OPENING_KEY_NOT_PRESSED_ERROR.to_string());
        }
    };
    let paste_method = settings.paste_method;
    let clipboard_handling = settings.clipboard_handling;
    let exclude_final_from_history = exclude_final_write_from_history(settings);
    let paste_delay_ms = settings.paste_delay_ms;

    info!(
        "Using paste method: {:?}, clipboard handling: {:?}, delay: {}ms",
        paste_method, clipboard_handling, paste_delay_ms
    );

    let _clipboard_guard = matches!(
        paste_method,
        PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert
    )
    .then(|| lock_clipboard_transaction("pasting text"))
    .transpose()?;

    // The input system is taken lazily, on each key press that needs it.
    let _output_guard = lock_output();

    let target_window = match early_press {
        Some((_, window)) => window,
        None => settings.check_active_window.then(output_foreground_window).flatten(),
    };
    let target_is_current = || output_target_allows_delivery(
        settings.check_active_window, target_window, output_foreground_window);
    let output_can_continue = || can_continue() && target_is_current();
    if let Some((at, _)) = early_press {
        let remaining = crate::early_open::remaining_delay_ms(settings.recording_start_delay_ms, at.elapsed());
        if !wait_for_output_delay(remaining, &output_can_continue) { return Ok(false); }
    }
    if !output_can_continue() { return Ok(false); }
    copy_for_elevated_window(&text, settings,
        crate::utils::foreground_window_is_elevated,
        |text, excluded| write_transcription_text(&app_handle, text, excluded))?;
    if !settings.before_insert_key.is_empty() {
        if !output_can_continue() { return Ok(false); }
        send_output_key(&app_handle, &settings.before_insert_key)?;
        if !wait_for_output_delay(settings.before_insert_delay_ms, &output_can_continue) {
            return Ok(false);
        }
    }
    if !output_can_continue() { return Ok(false); }
    let remember = fitted.is_some();
    let mut spaced = None;
    if let Some(mut fitted) = fitted.filter(|fitted| fitted.known) {
        if smart_spacing::still_aimed_at_reading() {
            send_smart_spacing_keys(&app_handle, &mut fitted)?;
            spaced = Some(fitted.text);
        } else {
            smart_spacing::clear_pending_target();
        }
    }
    let paste_text = spaced.as_deref().unwrap_or(&text);
    // Perform the paste operation
    match paste_method {
        PasteMethod::None => {
            info!("PasteMethod::None selected - skipping paste action");
        }
        PasteMethod::Direct => {
            paste_direct(&app_handle, paste_text)?;
        }
        PasteMethod::ExternalScript => {
            match paste_external_script(&app_handle, &text, &output_can_continue)? {
                ExternalScriptDelivery::Cancelled => return Ok(false),
                ExternalScriptDelivery::Empty => {
                    settings.early_opening_key.mark_completed();
                    return Ok(true); // Do not send auto-submit for deliberately empty output.
                }
                ExternalScriptDelivery::Delivered => {}
            }
        }
        PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert => {
            // A kept transcript must not carry the spacing made for this one field.
            let keep_transcript =
                paste_text != text && !restores_clipboard_contents(clipboard_handling);
            if !paste_via_clipboard_guarded(
                paste_text,
                &app_handle,
                &paste_method,
                paste_delay_ms,
                settings.convert_lf_to_crlf,
                clipboard_handling,
                exclude_final_from_history || keep_transcript,
                &output_can_continue,
            )? {
                return Ok(false);
            }
            if keep_transcript {
                let transcript = convert_text_for_clipboard(&text, settings.convert_lf_to_crlf);
                #[cfg(target_os = "windows")]
                let result = win_clipboard::write_text_if_unchanged(
                    &transcript, exclude_final_from_history, Some(win_clipboard::last_write_sequence()),
                );
                #[cfg(not(target_os = "windows"))]
                let result = write_transcription_text(&app_handle, &transcript, exclude_final_from_history);
                if let Err(error) = result {
                    warn!("Text was inserted, but the transcript was not left on the clipboard: {}", error);
                }
            }
        }
    }

    settings.early_opening_key.mark_completed();
    if remember {
        smart_spacing::remember_paste(
            paste_text, should_send_auto_submit(settings.auto_submit, paste_method));
    }
    if should_send_auto_submit(settings.auto_submit, paste_method) {
        if !wait_for_output_delay(settings.auto_submit_delay_ms, &output_can_continue) {
            // Text already reached the target. Do not retain a preview buffer
            // that could insert the same text again after a cancelled submit.
            return Ok(true);
        }
        if let Err(error) = send_return_key(&app_handle, settings.auto_submit_key) {
            // Delivery succeeded: retaining Preview here would duplicate text
            // on the next insertion attempt.
            warn!("Text was inserted, but the submit key failed: {}", error);
        }
    }

    Ok(true)
}

const ANNOTATE_FOCUS_SETTLE_DELAY: Duration = Duration::from_millis(80);
const NOTHING_PASTED: &str = "The window you started from is no longer in front, so nothing was pasted. The screenshot is on the clipboard, and any dictated text is in History.";
#[cfg(target_os = "windows")]
const CLIPBOARD_OPEN_ATTEMPTS: u32 = 10;
#[cfg(target_os = "windows")]
const CLIPBOARD_RETRY_DELAY: Duration = Duration::from_millis(40);

/// Delivers an annotated screenshot PNG followed by optional dictated text into
/// the previously focused target window, preserving and restoring the user's
/// prior clipboard unless `KeepTranscription` is configured.
///
/// Every keystroke requires `target_window` to be in front and `can_continue` to
/// hold. If the window is not in front before anything was pasted, the picture is
/// left on the clipboard instead. A cancelled delivery stops quietly.
pub fn paste_annotated_screenshot_and_text(
    app_handle: &AppHandle,
    png_bytes: &[u8],
    text: Option<&str>,
    settings: &ResolvedOutputSettings,
    image_to_text_delay_ms: u32,
    target_window: Option<usize>,
    can_continue: impl Fn() -> bool,
) -> Result<(), String> {
    let _clipboard_guard = lock_clipboard_transaction("pasting annotated screenshot")?;
    let _output_guard = lock_output();

    if !can_continue() {
        return Ok(());
    }

    let clipboard_handling = settings.clipboard_handling;
    let paste_delay_ms = settings.paste_delay_ms;
    let exclude_from_history = exclude_final_write_from_history(settings);
    let image_method = annotated_image_paste_method(settings.paste_method);
    // Kept untrimmed: the trailing space setting is already applied.
    let text_to_paste = text.filter(|t| !t.trim().is_empty());
    let write_image = |exclude: bool| -> Result<Option<u32>, String> {
        #[cfg(target_os = "windows")]
        {
            win_clipboard::write_png_image_with_history_policy(png_bytes, exclude).map(Some)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = exclude;
            let image = tauri::image::Image::from_bytes(png_bytes)
                .map_err(|e| format!("Failed to decode annotated PNG for clipboard: {}", e))?;
            app_handle
                .clipboard()
                .write_image(&image)
                .map_err(|e| format!("Failed to write annotated image to clipboard: {}", e))?;
            Ok(None)
        }
    };

    // Without a paste method the clipboard is the delivery: the picture stays
    // there, and the text is in History.
    if image_method.is_none() {
        return write_image(exclude_from_history).map(|_| ());
    }

    let target_in_front =
        || output_target_is_current(target_window, output_foreground_window());
    let ready = || can_continue() && target_in_front();
    let _ = restore_foreground_window(target_window);
    std::thread::sleep(ANNOTATE_FOCUS_SETTLE_DELAY);
    if !can_continue() {
        return Ok(());
    }
    if !target_in_front() {
        write_image(exclude_from_history)?;
        return Err(NOTHING_PASTED.to_string());
    }
    // Whether to go on: Ok(false) after a cancel, an error once the window changed.
    let wait_until_ready = |delay_ms: u64| -> Result<bool, String> {
        if wait_for_output_delay(delay_ms, &ready) {
            Ok(true)
        } else if can_continue() {
            Err("The active window changed, so the rest was not pasted. Any dictated text is in History.".to_string())
        } else {
            Ok(false)
        }
    };

    // Back up the user's current clipboard once before image + text delivery.
    #[cfg(target_os = "windows")]
    let advanced_backup = if restores_all_clipboard_formats(clipboard_handling) {
        match win_clipboard::backup_all_formats() {
            Ok(entries) => {
                info!(
                    "Annotated screenshot advanced clipboard backup: {} formats saved",
                    entries.len()
                );
                Some(entries)
            }
            Err(e) => {
                warn!(
                    "Annotated screenshot advanced clipboard backup failed: {}. Falling back to text-only.",
                    e
                );
                None
            }
        }
    } else {
        None
    };

    let text_backup = if restores_clipboard_contents(clipboard_handling) {
        app_handle.clipboard().read_text().unwrap_or_default()
    } else {
        String::new()
    };
    #[cfg(not(target_os = "windows"))]
    let image_backup = backup_clipboard_image(app_handle, &text_backup, clipboard_handling);

    let mut last_paste_sent_at: Option<Instant> = None;
    #[cfg(target_os = "windows")]
    let sequence_before_write = win_clipboard::last_write_sequence();
    let mut keep_picture = false;

    let delivery_result: Result<(), String> = (|| {
        // Step 1: Write annotated PNG image to clipboard and paste it.
        // Exclude transient image write from Win+V history when text will immediately replace it
        // or when history capture is disabled.
        let mut image_error = None;
        match write_image(exclude_from_history || text_to_paste.is_some()) {
            Ok(_) => {
                match wait_until_ready(paste_delay_ms) {
                    Ok(true) => {}
                    Ok(false) => return Ok(()),
                    Err(_) => {
                        keep_picture = true;
                        return Err(NOTHING_PASTED.to_string());
                    }
                }
                #[cfg(target_os = "windows")]
                win_clipboard::check_paste_source()?;
                send_paste_shortcut(app_handle, &PasteMethod::CtrlV)?;
                last_paste_sent_at = Some(Instant::now());
                smart_spacing::forget_last_paste();
            }
            // The dictated text is still worth delivering.
            Err(error) => image_error = Some(error),
        }

        // Step 2: If non-empty transcribed text is present, wait for the target app
        // to ingest the image attachment, then paste the text.
        if let Some(final_text) = text_to_paste {
            let clamped_delay = crate::settings::clamp_annotate_screenshot_paste_delay_ms(
                image_to_text_delay_ms,
            );
            let image_delay = if image_error.is_none() { clamped_delay as u64 } else { 0 };
            if !wait_until_ready(image_delay)? {
                return Ok(());
            }

            let text_method = annotated_text_paste_method(settings.paste_method);
            match text_method {
                PasteMethod::Direct => {
                    paste_direct(app_handle, final_text)?;
                    smart_spacing::forget_last_paste();
                }
                PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert => {
                    let converted =
                        convert_text_for_clipboard(final_text, settings.convert_lf_to_crlf);
                    #[cfg(target_os = "windows")]
                    {
                        let sequence = win_clipboard::last_write_sequence();
                        let expected = (sequence != sequence_before_write).then_some(sequence);
                        let mut attempt = 1;
                        let written = loop {
                            match win_clipboard::write_text_if_unchanged(
                                &converted,
                                exclude_from_history,
                                expected,
                            ) {
                                Err(_) if attempt < CLIPBOARD_OPEN_ATTEMPTS => {
                                    attempt += 1;
                                    std::thread::sleep(CLIPBOARD_RETRY_DELAY);
                                }
                                result => break result?,
                            }
                        };
                        if written.is_none() {
                            return Err(win_clipboard::CLIPBOARD_CHANGED.to_string());
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        write_transcription_text(app_handle, &converted, exclude_from_history)?;
                    }

                    if !wait_until_ready(paste_delay_ms)? {
                        return Ok(());
                    }
                    #[cfg(target_os = "windows")]
                    win_clipboard::check_paste_source()?;
                    send_paste_shortcut(app_handle, &text_method)?;
                    last_paste_sent_at = Some(Instant::now());
                    smart_spacing::forget_last_paste();
                }
                PasteMethod::None | PasteMethod::ExternalScript => {
                    unreachable!("resolved above")
                }
            }

            // Never submit a message that is missing its picture.
            if image_error.is_none() && should_send_auto_submit(settings.auto_submit, text_method) {
                if !wait_until_ready(settings.auto_submit_delay_ms)? {
                    return Ok(());
                }
                if let Err(error) = send_return_key(app_handle, settings.auto_submit_key) {
                    warn!(
                        "Annotated screenshot and text were inserted, but submit key failed: {}",
                        error
                    );
                }
            }
        }

        image_error.map_or(Ok(()), Err)
    })();

    // Give the target app time to finish reading the clipboard before restoring.
    if last_paste_sent_at.is_some() {
        wait_for_clipboard_consumer(last_paste_sent_at);
    }
    if delivery_result.is_ok() {
        wait_for_clipboard_history_capture(exclude_from_history, clipboard_handling);
    }

    // Restore previous clipboard unless KeepTranscription is active.
    if restores_clipboard_contents(clipboard_handling) && !keep_picture {
        #[cfg(target_os = "windows")]
        let last_clipboard_sequence = {
            let sequence = win_clipboard::last_write_sequence();
            if sequence == sequence_before_write {
                return delivery_result;
            }
            Some(sequence)
        };
        #[cfg(target_os = "windows")]
        let restore_result = if let Some(backup) = advanced_backup {
            restore_advanced_clipboard_with_text_fallback(
                app_handle,
                backup,
                &text_backup,
                uses_documented_clipboard_owner(clipboard_handling),
                last_clipboard_sequence,
            )
        } else {
            win_clipboard::write_text_if_unchanged(&text_backup, true, last_clipboard_sequence)
                .map(|_| ())
        };

        #[cfg(not(target_os = "windows"))]
        let restore_result = restore_clipboard_backup(app_handle, &text_backup, &image_backup);

        if let Err(error) = restore_result {
            warn!(
                "Clipboard restoration failed after annotated screenshot paste: {}",
                error
            );
        }
    }

    delivery_result
}

/// Pastes a streaming chunk without appending trailing space and without
/// restoring clipboard contents until the session ends.
pub fn paste_stream_chunk(text: String, app_handle: AppHandle) -> Result<(), String> {
    let output = current_dictation_output();
    paste_stream_chunk_for_output(text, app_handle, output, None)
}

/// Deliver a queued chunk using only the settings captured by its recording.
/// A missing session must not fall back to current settings or a newer profile.
pub(crate) fn paste_stream_chunk_for_operation(
    text: String,
    app_handle: AppHandle,
    operation_id: u64,
) -> Result<(), String> {
    let output = lock_dictation_output_sessions().output_for_chunk(Some(operation_id))
        .ok_or_else(|| format!("Dictation output settings for operation {} are no longer available", operation_id))?;
    paste_stream_chunk_for_output(text, app_handle, Some(output), Some(operation_id))
}

/// Deliver a queued chunk of one recording without borrowing a newer recording's
/// session. Without a session the unscoped fallback path applies, but only while
/// the recording is still the current one.
pub(crate) fn paste_stream_chunk_for_recording(
    text: String,
    app_handle: AppHandle,
    operation_id: u64,
) -> Result<(), String> {
    let output = {
        let sessions = lock_dictation_output_sessions();
        let found = sessions.output_for_chunk(Some(operation_id));
        if found.is_none() && sessions.current_operation_id != Some(operation_id) {
            return Err(format!(
                "Dictation output settings for operation {} are no longer available",
                operation_id
            ));
        }
        found
    };
    let scope = output.as_ref().map(|_| operation_id);
    paste_stream_chunk_for_output(text, app_handle, output, scope)
}

/// A missing protected buffer means this operation ended, never permission to
/// fall back to the current foreground window.
fn route_live_buffer_chunk(
    required: bool,
    enqueue: impl FnOnce() -> Option<Result<(), String>>,
) -> Option<Result<(), String>> {
    required.then(|| enqueue().unwrap_or_else(|| Err(TARGET_WINDOW_CHANGED_ERROR.to_string())))
}

fn streaming_output_allows_delivery(
    can_continue: &impl Fn() -> bool,
    check_active_window: bool,
    target_window: Option<usize>,
    current_window: impl FnOnce() -> Option<usize>,
) -> bool {
    can_continue() && output_target_allows_delivery(check_active_window, target_window, current_window)
}

fn paste_stream_chunk_for_output(
    text: String,
    app_handle: AppHandle,
    output: Option<(u64, ResolvedOutputSettings, bool)>,
    operation_id: Option<u64>,
) -> Result<(), String> {
    if output.as_ref().is_some_and(|(_, settings, _)| settings.buffers_live_session_output()) {
        return Ok(());
    }
    // Opening key pressed at start: chunks wait in the live buffer for the key and its
    // delay. If the key failed or the recording ended, nothing is inserted (History keeps it).
    if let Some((operation_id, settings, _)) = output.as_ref() {
        match settings.early_opening_key.settled_state() {
            crate::early_open::EarlyKeyState::Idle | crate::early_open::EarlyKeyState::Pressed { .. } => {}
            crate::early_open::EarlyKeyState::Waiting
                if crate::live_output_buffer::enabled(*operation_id) => {}
            _ => return Ok(()),
        }
    }
    // Hold back trailing whitespace before any protected-window redirect.
    // Without a session there is no finalizer, so the chunk is inserted whole.
    let text = match output.as_ref() {
        Some((operation_id, settings, _)) => match lock_dictation_output_sessions().get_mut(*operation_id) {
            Some(session) => session.held_whitespace.push(settings.trailing_whitespace_mode, text),
            None => text,
        },
        None => text,
    };
    if text.is_empty() {
        return Ok(());
    }
    if let Some((operation_id, _, required)) = output.as_ref() {
        if let Some(result) = route_live_buffer_chunk(*required, ||
            crate::live_output_buffer::enqueue(&app_handle, *operation_id, text.clone())) {
            return result;
        }
    }
    let has_text = !text.is_empty();
    let spacing_operation = output.as_ref().map(|(id, _, _)| *id);
    let result = paste_stream_chunk_with_output(text, app_handle, output.as_ref().map(|(_, settings, _)| settings), operation_id, spacing_operation, None, || true);
    if let Some((operation_id, _, _)) = output {
        if let Some(session) = lock_dictation_output_sessions().get_mut(operation_id) {
            session.record_chunk_result(&result, has_text);
        }
    }
    result
}

pub(crate) fn paste_live_buffer_text(
    text: String,
    app: AppHandle,
    settings: &ResolvedOutputSettings,
    operation_id: u64,
    target_window: Option<usize>,
) -> Result<(), String> {
    let output = streaming_fallback_output(settings);
    paste_stream_chunk_with_output(text, app, Some(&output), Some(operation_id), Some(operation_id), target_window,
        || crate::live_output_buffer::allows_delivery(operation_id))
}

pub(crate) fn mark_live_buffer_delivered(operation_id: u64) {
    if let Some(session) = lock_dictation_output_sessions().get_mut(operation_id) {
        session.delivered = true;
    }
}

fn paste_stream_chunk_with_output(
    text: String,
    app_handle: AppHandle,
    output: Option<&ResolvedOutputSettings>,
    operation_id: Option<u64>,
    // The dictation this chunk may open, for Smart Spacing.
    spacing_operation: Option<u64>,
    pinned_target_window: Option<usize>,
    can_continue: impl Fn() -> bool,
) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }

    let _clipboard_guard = lock_clipboard_transaction("pasting streaming text")?;

    // Keep the session locked until the target application has received the
    // paste shortcut. This prevents a concurrent stop/error path from
    // restoring the previous clipboard during paste_delay_ms.
    let mut stream_session_guard = STREAMING_PASTE_SESSION
        .lock()
        .map_err(|_| "Streaming clipboard session lock poisoned".to_string())?;
    // A late chunk may arrive while a newer recording owns this clipboard
    // session. Use the old operation's captured fallback settings in that case.
    let active_stream_config = stream_session_guard.as_ref()
        .filter(|session| operation_id.map_or(true, |id| session.operation_id == id))
        .map(|session| {
            (
                session.paste_method,
                session.paste_delay_ms,
                session.convert_lf_to_crlf,
                session.check_active_window,
            )
        });

    let fallback_settings = active_stream_config.is_none().then(|| {
        output.cloned()
            .unwrap_or_else(|| ResolvedOutputSettings::resolve(&get_settings(&app_handle), None))
    });
    if active_stream_config.as_ref().is_some_and(|(method, _, _, _)| *method == PasteMethod::None)
        || fallback_settings.as_ref().is_some_and(|settings| settings.paste_method == PasteMethod::None)
    {
        info!("PasteMethod::None selected - skipping streaming chunk paste");
        return Ok(());
    }
    let _output_guard = lock_output();

    let check_active_window = active_stream_config.as_ref()
        .map(|(_, _, _, check_active_window)| *check_active_window)
        .unwrap_or_else(|| fallback_settings.as_ref().is_some_and(|settings| settings.check_active_window));
    let target_window = if check_active_window {
        pinned_target_window.or_else(output_foreground_window)
    } else { None };
    let target_is_current = || streaming_output_allows_delivery(
        &can_continue, check_active_window, target_window, output_foreground_window);
    if !target_is_current() {
        return Err(TARGET_WINDOW_CHANGED_ERROR.to_string());
    }
    let text = match spacing_operation {
        Some(id) => fit_first_live_chunk(&app_handle, id, output, &text)?.unwrap_or(text),
        None => text,
    };

    if let Some((paste_method, paste_delay_ms, convert_lf_to_crlf, _)) = active_stream_config {
        match paste_method {
            PasteMethod::None => {
                info!("PasteMethod::None selected - skipping streaming chunk paste");
            }
            PasteMethod::Direct => {
                paste_direct(&app_handle, &text)?;
            }
            PasteMethod::ExternalScript => {
                if matches!(paste_external_script(&app_handle, &text, &target_is_current)?, ExternalScriptDelivery::Cancelled) {
                    return Err(TARGET_WINDOW_CHANGED_ERROR.to_string());
                }
            }
            PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert => {
                // Do not overwrite a previous chunk until the target has had a
                // chance to read it from the clipboard.
                wait_for_clipboard_consumer(
                    stream_session_guard
                        .as_ref()
                        .and_then(|session| session.last_clipboard_paste_sent_at),
                );
                // Streaming chunks are always excluded from the clipboard
                // history; only the final full-text write may be captured.
                #[cfg(target_os = "windows")]
                let sequence_before_write = win_clipboard::last_write_sequence();
                // Cancellation or a failed shortcut can follow a successful write.
                #[cfg(not(target_os = "windows"))]
                if let Some(session) = stream_session_guard.as_mut() {
                    session.clipboard_paste_attempted = true;
                }
                let paste_result = {
                    #[cfg(target_os = "linux")]
                    if let Some(session) = stream_session_guard.as_mut() {
                        let converted = convert_text_for_clipboard(&text, convert_lf_to_crlf);
                        let use_primary =
                            crate::primary_selection::uses_primary_selection(paste_method);
                        streaming_chunk_with_primary(
                            &mut session.primary_backup,
                            use_primary,
                            &crate::primary_selection::LinuxPrimaryBackend,
                            &converted,
                            || {
                                paste_via_clipboard_no_restore_guarded(
                                    &text,
                                    &app_handle,
                                    &paste_method,
                                    paste_delay_ms,
                                    convert_lf_to_crlf,
                                    true,
                                    &target_is_current,
                                )
                            },
                        )
                    } else {
                        paste_via_clipboard_no_restore_guarded(
                            &text,
                            &app_handle,
                            &paste_method,
                            paste_delay_ms,
                            convert_lf_to_crlf,
                            true,
                            &target_is_current,
                        )
                    }
                    #[cfg(not(target_os = "linux"))]
                    {
                        paste_via_clipboard_no_restore_guarded(
                            &text,
                            &app_handle,
                            &paste_method,
                            paste_delay_ms,
                            convert_lf_to_crlf,
                            true,
                            &target_is_current,
                        )
                    }
                };
                if let Some(session) = stream_session_guard.as_mut() {
                    if let Ok(Some(paste_sent_at)) = &paste_result {
                        session.last_clipboard_paste_sent_at = Some(*paste_sent_at);
                    }
                    #[cfg(target_os = "windows")]
                    {
                        // A blocked keystroke or interrupted delay may still
                        // follow a successful write. Track it before returning
                        // the error so cleanup can restore the saved formats.
                        let sequence = win_clipboard::last_write_sequence();
                        if sequence != sequence_before_write {
                            session.last_clipboard_sequence = Some(sequence);
                        }
                    }
                }
                let paste_sent_at = paste_result?;
                if paste_sent_at.is_none() {
                    return Err(TARGET_WINDOW_CHANGED_ERROR.to_string());
                }
            }
        }
    } else if let Some(settings) = fallback_settings {
        // No active streaming session: preserve safe fallback behavior.
        match settings.paste_method {
            PasteMethod::None => {
                info!("PasteMethod::None selected - skipping streaming chunk paste");
            }
            PasteMethod::Direct => {
                paste_direct(&app_handle, &text)?;
            }
            PasteMethod::ExternalScript => {
                if matches!(paste_external_script(&app_handle, &text, &target_is_current)?, ExternalScriptDelivery::Cancelled) {
                    return Err(TARGET_WINDOW_CHANGED_ERROR.to_string());
                }
            }
            PasteMethod::CtrlV | PasteMethod::CtrlShiftV | PasteMethod::ShiftInsert => {
                // Streaming chunks are always excluded from the clipboard history.
                if !paste_via_clipboard_guarded(
                    &text,
                    &app_handle,
                    &settings.paste_method,
                    settings.paste_delay_ms,
                    settings.convert_lf_to_crlf,
                    settings.clipboard_handling,
                    true,
                    &target_is_current,
                )? {
                    return Err(TARGET_WINDOW_CHANGED_ERROR.to_string());
                }
            }
        }
    }

    drop(stream_session_guard);
    if let Some(id) = spacing_operation {
        record_live_delivery(id, &text);
    }

    Ok(())
}

/// The user's clipboard, saved before a selection capture replaces it.
struct SelectionClipboardBackup {
    text: String,
    #[cfg(target_os = "windows")]
    formats: Option<win_clipboard::ClipboardBackup>,
    #[cfg(target_os = "windows")]
    use_documented_owner: bool,
}

impl SelectionClipboardBackup {
    fn take(app_handle: &AppHandle) -> Self {
        Self {
            text: app_handle.clipboard().read_text().unwrap_or_default(),
            #[cfg(target_os = "windows")]
            use_documented_owner: uses_documented_clipboard_owner(
                get_settings(app_handle).clipboard_handling,
            ),
            #[cfg(target_os = "windows")]
            formats: win_clipboard::backup_all_formats()
                .inspect(|backup| {
                    info!("Selection capture clipboard backup: {} formats saved", backup.len())
                })
                .map_err(|error| {
                    warn!(
                        "Selection capture clipboard backup failed: {}. Falling back to text-only restore.",
                        error
                    )
                })
                .ok(),
        }
    }

    fn restore(self, app_handle: &AppHandle) {
        #[cfg(target_os = "windows")]
        let result = match self.formats {
            Some(formats) => restore_advanced_clipboard_with_text_fallback(
                app_handle,
                formats,
                &self.text,
                self.use_documented_owner,
                None,
            ),
            None => write_plain_clipboard_text(app_handle, &self.text),
        };
        #[cfg(not(target_os = "windows"))]
        let result = write_plain_clipboard_text(app_handle, &self.text);
        if let Err(error) = result {
            warn!("Failed to restore clipboard after selection capture: {}", error);
        }
    }
}

fn capture_selection_text(app_handle: &AppHandle, window: Option<usize>) -> Result<String, String> {
    let _capture_guard = lock_clipboard_transaction("capturing selected text")?;
    let clipboard = app_handle.clipboard();
    let backup = SelectionClipboardBackup::take(app_handle);

    // Old content must be gone, or it would be taken for the cut selection.
    if let Err(error) = clipboard.write_text("") {
        backup.restore(app_handle);
        return Err(format!("Failed to clear clipboard: {}", error));
    }
    let capture_result = (|| -> Result<String, String> {
        if !output_target_is_current(window, output_foreground_window()) {
            return Err("The active window changed before cutting the selection.".to_string());
        }
        with_enigo(app_handle, input::send_cut_ctrl_x)?;
        std::thread::sleep(std::time::Duration::from_millis(80));

        clipboard
            .read_text()
            .map_err(|e| format!("Failed to read clipboard: {}", e))
    })();

    // The selection may have changed between copy and cut.
    let put_back = capture_result.as_ref().is_ok_and(|text| !text.is_empty() && text.trim().is_empty());
    #[cfg(target_os = "windows")]
    let put_back = put_back || (capture_result.as_ref().map_or(true, |text| text.is_empty())
        && win_clipboard::holds_cut_object());
    if put_back {
        let _output_guard = lock_output();
        if output_target_is_current(window, output_foreground_window()) {
            match send_paste_shortcut(app_handle, &PasteMethod::CtrlV) {
                Ok(()) => std::thread::sleep(CLIPBOARD_CONSUMER_GRACE),
                Err(error) => warn!("Failed to put the cut selection back: {}", error),
            }
        }
    }

    backup.restore(app_handle);
    capture_result.and_then(|text| {
        if text.trim().is_empty() {
            Err("Could not capture selection.".to_string())
        } else {
            Ok(text)
        }
    })
}

pub fn capture_selection_text_copy(app_handle: &AppHandle) -> Result<String, String> {
    capture_selection_copy_after_release(input::wait_for_modifiers_released, || {
        capture_selection_text_copy_ready(app_handle, None)
    })
}

fn capture_selection_copy_after_release(
    wait_for_release: impl FnOnce(Duration) -> bool,
    capture: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    // A modifier-only hotkey releases when its first key is lifted. Copying
    // while Win is still held turns Ctrl+C into Ctrl+Win and can trigger a
    // different application's shortcut before the selection is captured.
    if !wait_for_release(Duration::from_secs(3)) {
        return Err("Release the shortcut keys before copying selected text.".to_string());
    }
    capture()
}

fn capture_selection_text_copy_ready(app_handle: &AppHandle, target: Option<usize>) -> Result<String, String> {
    let _capture_guard = lock_clipboard_transaction("copying selected text")?;
    let clipboard = app_handle.clipboard();
    let backup = SelectionClipboardBackup::take(app_handle);

    let capture_result = (|| -> Result<String, String> {
        // A no-op Ctrl+C must never pass old clipboard text to the caller.
        clipboard
            .write_text("")
            .map_err(|error| format!("Failed to clear clipboard: {}", error))?;

        if target.is_some() && target != output_foreground_window() {
            return Err("The active window changed before copying the selection.".to_string());
        }
        with_enigo(app_handle, input::send_copy_ctrl_c)?;
        std::thread::sleep(std::time::Duration::from_millis(80));

        clipboard
            .read_text()
            .map_err(|e| format!("Failed to read clipboard: {}", e))
    })();

    backup.restore(app_handle);
    capture_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_copy_waits_for_hotkey_release_before_touching_the_clipboard() {
        let calls = std::cell::RefCell::new(Vec::new());
        let result = capture_selection_copy_after_release(
            |timeout| {
                assert_eq!(timeout, Duration::from_secs(3));
                calls.borrow_mut().push("release");
                true
            },
            || {
                calls.borrow_mut().push("copy");
                Ok("selected text".to_string())
            },
        );
        assert_eq!(result.unwrap(), "selected text");
        assert_eq!(*calls.borrow(), vec!["release", "copy"]);
    }

    #[test]
    fn selection_copy_keeps_the_clipboard_untouched_when_modifiers_stay_held() {
        let result = capture_selection_copy_after_release(
            |_| false,
            || panic!("Held hotkey modifiers must not trigger clipboard changes or Ctrl+C"),
        );
        assert_eq!(result.unwrap_err(), "Release the shortcut keys before copying selected text.");
    }

    #[test]
    fn selection_copy_preserves_capture_errors_after_release() {
        assert_eq!(capture_selection_copy_after_release(
            |_| true,
            || Err("clipboard unavailable".to_string()),
        ), Err("clipboard unavailable".to_string()));
    }

    #[test]
    fn elevated_fallback_is_opt_in_and_preserves_clipboard_policy() {
        let mut output = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        output.paste_method = PasteMethod::CtrlV;
        assert!(copy_for_elevated_window("full transcript", &output,
            || panic!("Disabled fallback must not query the foreground window"),
            |_, _| panic!("Disabled fallback must preserve clipboard formats")).is_ok());

        output.copy_on_elevated_window = true;
        for handling in [ClipboardHandling::RestorePlainText, ClipboardHandling::RestoreAdvanced,
            ClipboardHandling::RestoreAdvancedOwned, ClipboardHandling::KeepTranscription]
        {
            for history_allowed in [false, true] {
                output.clipboard_handling = handling;
                output.clipboard_history_allowed = history_allowed;
                let mut written = None;
                let error = copy_for_elevated_window("first chunk\nfinal chunk", &output, || true,
                    |text, excluded| { written = Some((text.to_string(), excluded)); Ok(()) }).unwrap_err();
                let expected_text = if cfg!(target_os = "windows") {
                    "first chunk\r\nfinal chunk"
                } else { "first chunk\nfinal chunk" };
                assert_eq!(written, Some((expected_text.to_string(),
                    handling != ClipboardHandling::KeepTranscription && !history_allowed)));
                assert_eq!(error, ELEVATED_CLIPBOARD_FALLBACK_NOTICE);
            }
        }
    }

    #[test]
    fn elevated_fallback_never_claims_a_failed_copy_succeeded() {
        let mut output = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        output.paste_method = PasteMethod::CtrlV;
        output.copy_on_elevated_window = true;
        assert_eq!(copy_for_elevated_window("text", &output, || true,
            |_, _| Err("clipboard busy".into())), Err("clipboard busy".into()));
        assert!(copy_for_elevated_window("text", &output, || false,
            |_, _| panic!("Normal windows must use ordinary insertion")).is_ok());
        for method in [PasteMethod::Direct, PasteMethod::None, PasteMethod::ExternalScript] {
            output.paste_method = method;
            assert!(copy_for_elevated_window("text", &output,
                || panic!("Non-clipboard output must not query the window"),
                |_, _| panic!("Non-clipboard output must not write the clipboard")).is_ok());
        }
    }

    #[cfg(target_os = "linux")]
    const YDOTOOL_0_1_8_HELP: &str = r#"
Usage: key [--delay <ms>] [--key-delay <ms>] [--repeat <times>] [--repeat-delay <ms>] <key sequence> ...
Each key sequence can be any number of modifiers and keys, separated by plus (+)
For example: alt+r Alt+F4 CTRL+alt+f3 aLT+1+2+3 ctrl+Backspace
"#;

    #[cfg(target_os = "linux")]
    const YDOTOOL_1_0_4_HELP: &str = r#"
Usage: key [OPTION]... [KEYCODES]...
Since there's no way to know how many keyboard layouts are there in the world,
we're using raw keycodes now.
Syntax: <keycode>:<pressed>
e.g. 28:1 28:0 means pressing on the Enter button on a standard US keyboard.
"#;

    #[cfg(target_os = "linux")]
    #[test]
    fn classifies_ydotool_0_1_8_symbolic_help() {
        assert_eq!(
            classify_ydotool_key_syntax(YDOTOOL_0_1_8_HELP),
            Some(YdotoolKeySyntax::Symbolic)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn classifies_ydotool_1_0_4_raw_keycode_help() {
        assert_eq!(
            classify_ydotool_key_syntax(YDOTOOL_1_0_4_HELP),
            Some(YdotoolKeySyntax::RawKeycodes)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unknown_ydotool_help_falls_back_to_raw_keycodes() {
        let syntax = classify_ydotool_key_syntax("unrecognized help output")
            .unwrap_or(YDOTOOL_UNKNOWN_HELP_FALLBACK);

        assert_eq!(syntax, YdotoolKeySyntax::RawKeycodes);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn generates_symbolic_ydotool_arguments_for_all_paste_methods() {
        assert_eq!(
            ydotool_key_args(&PasteMethod::CtrlV, YdotoolKeySyntax::Symbolic).unwrap(),
            ["key", "ctrl+v"]
        );
        assert_eq!(
            ydotool_key_args(&PasteMethod::CtrlShiftV, YdotoolKeySyntax::Symbolic).unwrap(),
            ["key", "ctrl+shift+v"]
        );
        assert_eq!(
            ydotool_key_args(&PasteMethod::ShiftInsert, YdotoolKeySyntax::Symbolic).unwrap(),
            ["key", "shift+insert"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn generates_raw_ydotool_arguments_for_all_paste_methods() {
        assert_eq!(
            ydotool_key_args(&PasteMethod::CtrlV, YdotoolKeySyntax::RawKeycodes).unwrap(),
            ["key", "29:1", "47:1", "47:0", "29:0"]
        );
        assert_eq!(
            ydotool_key_args(&PasteMethod::CtrlShiftV, YdotoolKeySyntax::RawKeycodes).unwrap(),
            ["key", "29:1", "42:1", "47:1", "47:0", "42:0", "29:0"]
        );
        assert_eq!(
            ydotool_key_args(&PasteMethod::ShiftInsert, YdotoolKeySyntax::RawKeycodes).unwrap(),
            ["key", "42:1", "110:1", "110:0", "42:0"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dotool_script_never_turns_text_lines_into_commands() {
        assert_eq!(
            dotool_script("hello\nkey ctrl+c"),
            "type hello\nkey enter\ntype key ctrl+c\n"
        );
        assert_eq!(
            dotool_script("a\r\n\r\nb"),
            "type a\nkey enter\nkey enter\ntype b\n"
        );
    }

    #[test]
    fn delivered_paste_keeps_success_when_clipboard_cleanup_fails() {
        let mut warnings = Vec::new();
        let result = delivery_after_clipboard_cleanup(
            Ok(true), Err("clipboard restoration failed".to_string()),
            |error| warnings.push(error.to_string()),
        );
        assert_eq!(result, Ok(true));
        assert_eq!(warnings, vec!["clipboard restoration failed".to_string()]);
    }

    #[test]
    fn failed_paste_keeps_its_delivery_error_when_clipboard_cleanup_fails() {
        let mut warnings = Vec::new();
        let result = delivery_after_clipboard_cleanup(
            Err("paste shortcut failed".to_string()),
            Err("clipboard restoration failed".to_string()),
            |error| warnings.push(error.to_string()),
        );
        assert_eq!(result, Err("paste shortcut failed".to_string()));
        assert_eq!(warnings, vec!["clipboard restoration failed".to_string()]);
    }

    #[test]
    fn cancelled_paste_stays_cancelled_when_clipboard_cleanup_fails() {
        let mut warnings = Vec::new();
        let result = delivery_after_clipboard_cleanup(
            Ok(false), Err("clipboard restoration failed".to_string()),
            |error| warnings.push(error.to_string()),
        );
        assert_eq!(result, Ok(false));
        assert_eq!(warnings, vec!["clipboard restoration failed".to_string()]);
    }

    #[test]
    fn failed_or_partial_streaming_delivery_stays_failed_after_cleanup_error() {
        for (delivered, failed, can_continue) in
            [(false, false, true), (true, true, true), (true, false, false)]
        {
            let mut warnings = Vec::new();
            let delivery = streaming_delivery_succeeded(
                delivered, failed, PasteMethod::CtrlV, can_continue);
            let result = delivery_after_clipboard_cleanup(
                Ok(delivery), Err("final clipboard write failed".to_string()),
                |error| warnings.push(error.to_string()),
            );
            assert_eq!(result, Ok(false));
            assert_eq!(warnings, vec!["final clipboard write failed".to_string()]);
        }
        assert!(!streaming_delivery_succeeded(false, true, PasteMethod::None, true));
    }

    #[test]
    fn completed_streaming_delivery_stays_successful_after_cleanup_error() {
        let delivery = streaming_delivery_succeeded(true, false, PasteMethod::CtrlV, true);
        let mut warnings = Vec::new();
        let result = delivery_after_clipboard_cleanup(
            Ok(delivery), Err("final clipboard write failed".to_string()),
            |error| warnings.push(error.to_string()),
        );
        assert_eq!(result, Ok(true));
        assert_eq!(warnings, vec!["final clipboard write failed".to_string()]);
    }

    #[test]
    fn finishing_dictation_output_removes_buffered_configuration_once() {
        let mut settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        settings.before_insert_key = "enter".to_string();
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings), false);
        sessions.get_mut(7).unwrap().delivered = true;

        let finished = sessions.take(7).unwrap();
        assert!(finished.settings.buffers_external_output());
        assert!(finished.delivered);
        assert!(sessions.current().is_none());
        assert!(sessions.take(7).is_none());
    }

    #[test]
    fn streaming_error_keeps_its_reason_after_later_chunks_and_session_cleanup() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings), false);
        let session = sessions.get_mut(7).unwrap();
        session.record_chunk_result(&Err(ELEVATION_BLOCKED_ERROR.to_string()), true);
        session.record_chunk_result(&Err("Later clipboard failure".to_string()), true);
        session.record_chunk_result(&Ok(()), true);
        let finished = sessions.take(7).unwrap();
        assert!(finished.failed);
        assert_eq!(finished.chunk_error.as_deref(), Some(ELEVATION_BLOCKED_ERROR));
        assert!(!streaming_delivery_succeeded(finished.delivered, finished.failed,
            finished.settings.paste_method, true));
        assert!(sessions.take(7).is_none());
    }

    #[test]
    fn stale_dictation_output_cleanup_preserves_the_new_operation() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(8, Some(settings), false);
        sessions.get_mut(8).unwrap().failed = true;

        assert!(sessions.take(7).is_none());
        assert_eq!(sessions.current().unwrap().operation_id, 8);
        let cancelled = sessions.take(8).unwrap();
        assert!(cancelled.failed);
        assert!(sessions.current().is_none());
    }

    #[test]
    fn new_recording_keeps_the_queued_output_of_the_previous_operation() {
        let mut buffered = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        buffered.auto_submit = true;
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(buffered), false);
        sessions.begin(8, None, false);

        // Live chunks follow the newest recording; 7 keeps its final delivery.
        assert!(sessions.current().is_none());
        assert!(sessions.take(7).unwrap().settings.buffers_external_output());

        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        for operation_id in 10..20 {
            sessions.begin(operation_id, Some(settings.clone()), false);
        }
        assert_eq!(sessions.sessions.len(), MAX_DICTATION_OUTPUT_SESSIONS);
        assert_eq!(sessions.current().unwrap().operation_id, 19);
        assert!(sessions.get(10).is_none());
    }

    #[test]
    fn releasing_cloud_live_buffering_for_llm_stream_preserves_key_action_buffering() {
        let mut sessions = DictationOutputSessions::default();
        let mut cloud_buffered = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        cloud_buffered.paste_method = PasteMethod::CtrlV;
        cloud_buffered.buffer_live_output_until_stop = true;
        cloud_buffered.active_cloud_live_buffering = true;

        sessions.begin(9001, Some(cloud_buffered.clone()), false);
        assert!(sessions.get(9001).unwrap().settings.buffers_live_session_output());
        sessions.release_cloud_live_buffering_for_llm_stream(9001, true);
        assert!(!sessions.get(9001).unwrap().settings.buffers_live_session_output());
        assert!(sessions.get(9001).unwrap().live_buffer_required);

        cloud_buffered.before_insert_key = "enter".into();
        sessions.begin(9002, Some(cloud_buffered), false);
        assert!(sessions.get(9002).unwrap().settings.buffers_live_session_output());
        sessions.release_cloud_live_buffering_for_llm_stream(9002, false);
        assert!(sessions.get(9002).unwrap().settings.buffers_live_session_output());
    }

    #[test]
    fn late_chunk_keeps_its_profile_after_a_new_recording_starts() {
        let mut old_settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        old_settings.paste_method = PasteMethod::None;
        let mut new_settings = old_settings.clone();
        new_settings.paste_method = PasteMethod::CtrlV;

        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(old_settings), false);
        // Background finalization keeps 7's settings while 8 becomes current.
        sessions.begin(8, Some(new_settings), false);

        assert_eq!(sessions.output_for_chunk(Some(7)).unwrap().1.paste_method, PasteMethod::None);
        assert_eq!(sessions.output_for_chunk(None).unwrap().1.paste_method, PasteMethod::CtrlV);
        sessions.take(7);
        assert!(sessions.output_for_chunk(Some(7)).is_none());
    }

    #[test]
    fn cancel_skips_queued_chunks_but_not_the_next_recording() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings.clone()), false);
        sessions.cancel_current();
        assert!(sessions.output_for_chunk(Some(7)).is_none(), "a chunk of the cancelled recording must be skipped");

        // The clipboard restore runs later on the output worker and must not touch 8.
        sessions.begin(8, Some(settings), false);
        assert_eq!(sessions.output_for_chunk(Some(8)).unwrap().0, 8);
        assert_eq!(sessions.output_for_chunk(None).unwrap().0, 8);
    }

    #[test]
    fn cancel_clears_current_operation_so_queued_chunks_cannot_fall_back() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings), true);
        sessions.cancel_current();
        assert_eq!(sessions.current_operation_id, None);
        assert!(sessions.output_for_chunk(None).is_none());
    }

    #[test]
    fn protected_chunk_snapshot_cannot_fall_back_after_cancel_or_replacement() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings.clone()), true);
        let old_chunk = sessions.output_for_chunk(Some(7)).unwrap();
        sessions.cancel_current();
        sessions.begin(8, Some(settings), false);
        // The callback already captured 7 before Cancel cleared its buffer.
        // A missing buffer must return an interruption, never ordinary-paste routing.
        assert!(route_live_buffer_chunk(old_chunk.2, || None).unwrap().is_err());
        assert!(route_live_buffer_chunk(old_chunk.2, || Some(Ok(()))).unwrap().is_ok());
        assert!(route_live_buffer_chunk(sessions.output_for_chunk(Some(8)).unwrap().2,
            || panic!("ordinary output has no protected-buffer dependency")).is_none());
    }

    #[test]
    fn buffered_paste_delay_observes_cancel_even_without_active_window_checks() {
        let checks = std::cell::Cell::new(0);
        assert!(!wait_for_output_delay(5000, &|| streaming_output_allows_delivery(
            &|| { checks.set(checks.get() + 1); checks.get() < 3 },
            false, None, || panic!("window checks are disabled"),
        )));
        assert_eq!(checks.get(), 3);
        assert!(!streaming_output_allows_delivery(&|| false, true, Some(1),
            || panic!("cancelled output must not query the foreground window")));
        assert!(streaming_output_allows_delivery(&|| true, false, None,
            || panic!("window checks are disabled")));
    }

    #[test]
    fn late_finalization_types_no_trailing_space_into_a_newer_recording() {
        let settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        let mut sessions = DictationOutputSessions::default();
        sessions.begin(7, Some(settings.clone()), false);
        sessions.get_mut(7).unwrap().held_whitespace.push(OutputWhitespaceMode::AddIfMissing, "done".to_string());
        sessions.begin(8, Some(settings), false);
        sessions.get_mut(8).unwrap().held_whitespace.push(OutputWhitespaceMode::AddIfMissing, "new ".to_string());

        sessions.drop_held_whitespace(7);
        assert_eq!(sessions.take(7).unwrap().held_whitespace.resolve(OutputWhitespaceMode::AddIfMissing), "");
        assert_eq!(sessions.take(8).unwrap().held_whitespace.resolve(OutputWhitespaceMode::AddIfMissing), " ");
    }

    #[test]
    fn trailing_whitespace_never_replaces_the_clipboard() {
        let mut settings = ResolvedOutputSettings::resolve(&crate::settings::get_default_settings(), None);
        settings.clipboard_handling = ClipboardHandling::KeepTranscription;
        assert_eq!(streaming_fallback_output(&settings).clipboard_handling, ClipboardHandling::RestorePlainText);
        settings.clipboard_handling = ClipboardHandling::RestoreAdvancedOwned;
        assert_eq!(streaming_fallback_output(&settings).clipboard_handling, ClipboardHandling::RestoreAdvancedOwned);
    }

    fn pushed(held: &mut HeldTrailingWhitespace, mode: OutputWhitespaceMode, chunks: &[&str]) -> Vec<String> {
        chunks.iter().map(|chunk| held.push(mode, chunk.to_string())).collect()
    }

    #[test]
    fn held_trailing_space_is_prepended_to_the_next_chunk() {
        let mut held = HeldTrailingWhitespace::default();
        let inserted = pushed(&mut held, OutputWhitespaceMode::RemoveIfPresent, &["Hello ", "world "]);
        assert_eq!(inserted, ["Hello", " world"]);
        assert_eq!(held.tail, " ");
    }

    #[test]
    fn whitespace_only_chunk_extends_the_held_tail() {
        let mut held = HeldTrailingWhitespace::default();
        let inserted = pushed(&mut held, OutputWhitespaceMode::RemoveIfPresent, &["Hi", " ", "\n", "there"]);
        assert_eq!(inserted, ["Hi", "", "", " \nthere"]);
        assert!(held.tail.is_empty());
        pushed(&mut held, OutputWhitespaceMode::RemoveIfPresent, &[" ", "\t"]);
        assert_eq!(held.tail, " \t");
    }

    #[test]
    fn newline_and_unicode_whitespace_tails_are_held_whole() {
        let mut held = HeldTrailingWhitespace::default();
        assert_eq!(held.push(OutputWhitespaceMode::AddIfMissing, "line\n\n".to_string()), "line");
        assert_eq!(held.tail, "\n\n");
        assert_eq!(held.push(OutputWhitespaceMode::AddIfMissing, "текст\u{00A0}\u{3000}".to_string()), "\n\nтекст");
        assert_eq!(held.tail, "\u{00A0}\u{3000}");
        assert_eq!(held.resolve(OutputWhitespaceMode::AddIfMissing), "\u{00A0}\u{3000}");
    }

    #[test]
    fn finalization_applies_each_trailing_mode_to_the_held_tail() {
        for (mode, text, expected) in [
            (OutputWhitespaceMode::RemoveIfPresent, "done ", ""),
            (OutputWhitespaceMode::RemoveIfPresent, "done", ""),
            (OutputWhitespaceMode::AddIfMissing, "done ", " "),
            (OutputWhitespaceMode::AddIfMissing, "done\n", "\n"),
            (OutputWhitespaceMode::AddIfMissing, "done", " "),
        ] {
            let mut held = HeldTrailingWhitespace::default();
            held.push(mode, text.to_string());
            assert_eq!(held.resolve(mode), expected, "{mode:?} {text:?}");
            assert!(held.tail.is_empty());
        }
        let mut held = HeldTrailingWhitespace::default();
        held.tail = " ".to_string();
        assert_eq!(held.resolve(OutputWhitespaceMode::Preserve), " ");
    }

    #[test]
    fn nothing_is_added_or_inserted_when_no_text_was_delivered() {
        for mode in [OutputWhitespaceMode::RemoveIfPresent, OutputWhitespaceMode::AddIfMissing, OutputWhitespaceMode::Preserve] {
            let mut held = HeldTrailingWhitespace::default();
            assert_eq!(held.push(mode, String::new()), "");
            assert_eq!(held.resolve(mode), "");
        }
    }

    #[test]
    fn preserve_passes_chunks_through_unchanged_without_holding() {
        let mut held = HeldTrailingWhitespace::default();
        let inserted = pushed(&mut held, OutputWhitespaceMode::Preserve, &["a ", " ", "b\n"]);
        assert_eq!(inserted, ["a ", " ", "b\n"]);
        assert!(held.tail.is_empty());
        assert_eq!(held.resolve(OutputWhitespaceMode::Preserve), "");
    }

    #[test]
    fn opening_key_accepts_chat_keys_and_rejects_ambiguous_chords() {
        assert!(validate_output_key("enter").is_ok());
        assert!(validate_output_key("ctrl+enter").is_ok());
        assert!(validate_output_key("shift+t").is_ok());
        assert!(validate_output_key("/").is_ok());
        assert!(validate_output_key("ctrl+;").is_ok());
        assert!(validate_output_key("f20").is_ok());
        assert!(validate_output_key("").is_err());
        assert!(validate_output_key("ctrl").is_err());
        assert!(validate_output_key("t+y").is_err());
        assert!(validate_output_key("ctrl+").is_err());
    }

    #[test]
    fn opening_key_deduplicates_modifiers_and_delay_checks_cancellation() {
        let (modifiers, key) = parse_output_key("ctrl+control+enter").unwrap();
        assert_eq!(modifiers, vec![Key::Control]);
        assert_eq!(key, Key::Return);
        assert!(!wait_for_output_delay(5000, &|| false));
        assert!(!wait_for_output_delay(0, &|| false));
    }

    #[test]
    fn opening_key_accepts_browser_captured_lock_and_numpad_keys() {
        for (value, expected) in [
            ("capslock", Key::CapsLock), ("numpad 0", Key::Numpad0),
            ("numpad 9", Key::Numpad9), ("numpad *", Key::Multiply),
            ("numadd", Key::Add), ("numpad -", Key::Subtract),
            ("numpad .", Key::Decimal), ("numpad /", Key::Divide),
        ] {
            let (modifiers, key) = parse_output_key(&format!("ctrl+{}", value)).unwrap();
            assert_eq!(modifiers, vec![Key::Control]);
            assert_eq!(key, expected);
        }
        for value in ["audiovolumeup", "numpadenter", "capslock+t", "numpad 10"] {
            assert!(validate_output_key(value).is_err(), "{}", value);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn opening_key_accepts_browser_captured_desktop_keys() {
        assert_eq!(parse_output_key("printscreen").unwrap().1, Key::PrintScr);
        assert_eq!(parse_output_key("pause").unwrap().1, Key::Pause);
        assert_eq!(parse_output_key("numlock").unwrap().1, Key::Numlock);
        assert!(validate_output_key("scrolllock").is_ok());
        assert!(validate_output_key("menu").is_ok());
    }

    #[test]
    fn output_delay_stops_when_permission_is_revoked_after_waiting_begins() {
        let checks = std::cell::Cell::new(0);
        assert!(!wait_for_output_delay(5000, &|| {
            checks.set(checks.get() + 1);
            checks.get() < 3
        }));
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn output_target_guard_does_not_query_windows_when_disabled() {
        for target in [None, Some(1)] {
            assert!(output_target_allows_delivery(false, target,
                || panic!("Disabled window check must not query Windows")));
        }
    }

    #[test]
    fn output_target_guard_rejects_changed_and_missing_windows() {
        assert!(output_target_allows_delivery(true, Some(1), || Some(1)));
        assert!(!output_target_allows_delivery(true, Some(1), || Some(2)));
        assert!(!output_target_allows_delivery(true, Some(1), || None));
        assert_eq!(output_target_allows_delivery(true, None, || None), !cfg!(target_os = "windows"));
    }

    #[test]
    fn output_target_guard_interrupts_delay_if_windows_loses_focus() {
        let current_window = std::cell::Cell::new(Some(1));
        assert!(!wait_for_output_delay(5000, &|| {
            output_target_allows_delivery(true, Some(1), || current_window.replace(None))
        }));
        assert!(wait_for_output_delay(0, &|| {
            output_target_allows_delivery(false, Some(1), || panic!("Window checking is disabled"))
        }));
    }

    #[test]
    fn output_delay_stops_when_the_target_window_changes() {
        let current_window = std::cell::Cell::new(1);
        assert!(!wait_for_output_delay(5000, &|| {
            let current = current_window.replace(2);
            output_target_is_current(Some(1), Some(current))
        }));
        assert!(output_target_is_current(Some(1), Some(1)));
        assert!(!output_target_is_current(Some(1), None));
        assert_eq!(output_target_is_current(None, None), !cfg!(target_os = "windows"));
    }

    #[test]
    fn convert_text_for_clipboard_keeps_text_when_conversion_disabled() {
        let input = "line1\nline2\r\nline3";
        assert_eq!(convert_text_for_clipboard(input, false), input);
    }

    #[test]
    fn convert_text_for_clipboard_normalizes_lf_to_crlf_when_enabled() {
        let input = "line1\nline2\nline3";

        #[cfg(target_os = "windows")]
        assert_eq!(
            convert_text_for_clipboard(input, true),
            "line1\r\nline2\r\nline3"
        );

        #[cfg(not(target_os = "windows"))]
        assert_eq!(convert_text_for_clipboard(input, true), input);
    }

    #[test]
    fn convert_text_for_clipboard_does_not_double_existing_crlf_when_enabled() {
        let input = "line1\r\nline2\nline3\r\n";

        #[cfg(target_os = "windows")]
        assert_eq!(
            convert_text_for_clipboard(input, true),
            "line1\r\nline2\r\nline3\r\n"
        );

        #[cfg(not(target_os = "windows"))]
        assert_eq!(convert_text_for_clipboard(input, true), input);
    }

    #[test]
    fn protected_ai_replace_keeps_the_original_and_never_restores() {
        let mode = AiReplaceMode::Protected { window: 42 };
        assert!(!mode.restore_on_error());
        assert_eq!(mode.capture_after_copy(" original ".into(), false, || panic!("cut")).unwrap(), " original ");
    }

    #[test]
    fn protected_ai_replace_requires_the_same_window_and_exact_selection() {
        assert!(ai_replace_selection_matches("abc", || true, || Ok("abc".into())));
        assert!(!ai_replace_selection_matches("abc", || false, || panic!("read another window")));
        assert!(!ai_replace_selection_matches("", || true, || panic!("no selection")));
        for text in ["", "abc ", "xyz"] {
            assert!(!ai_replace_selection_matches("abc", || true, || Ok(text.into())));
        }
        assert!(!ai_replace_selection_matches("abc", || true, || Err("busy".into())));
        let current = std::cell::Cell::new(true);
        assert!(!ai_replace_selection_matches("abc", || current.get(), || {
            current.set(false);
            Ok("abc".into())
        }));
    }

    #[test]
    fn ai_replace_does_not_cut_blank_selections() {
        for method in [PasteMethod::CtrlV, PasteMethod::None] {
            let mode = AiReplaceMode::new(method, false);
            for allow_empty in [true, false] {
                for text in ["", " ", "\t", "\r\n", " \n\t\u{a0}"] {
                    let captured = mode.capture_after_copy(text.to_string(), allow_empty, || panic!("unexpected cut"));
                    assert_eq!(captured.is_ok(), text.is_empty() && allow_empty);
                }
            }
        }
    }

    #[test]
    fn ai_replace_preserves_whitespace_around_text() {
        let text = " \tHello\r\n";
        for method in [PasteMethod::CtrlV, PasteMethod::None] {
            let mode = AiReplaceMode::new(method, true);
            let mut cut = false;
            let result = mode.capture_after_copy(text.to_string(), true, || {
                cut = true;
                Ok(text.to_string())
            });
            assert_eq!(result.unwrap(), text);
            assert_eq!(cut, method == PasteMethod::CtrlV);
        }
    }

    #[test]
    fn ai_replace_none_only_copies_and_never_restores() {
        for restore in [true, false] {
            let mode = AiReplaceMode::new(PasteMethod::None, restore);
            assert_eq!(mode, AiReplaceMode::CopyOnly);
            assert!(!mode.restore_on_error());

            let normal = AiReplaceMode::new(PasteMethod::CtrlV, restore);
            assert_eq!(normal, AiReplaceMode::Replace { restore_on_error: restore });
            assert_eq!(normal.restore_on_error(), restore);
        }
    }

    #[test]
    fn ai_replace_restore_never_auto_submits() {
        let mut settings = crate::settings::get_default_settings();
        settings.auto_submit = true;
        settings.paste_method = PasteMethod::CtrlV;

        let normal = generic_paste_output(&settings, None);
        assert!(should_send_auto_submit(normal.auto_submit, normal.paste_method));
        let restore = ai_replace_restore_output(&settings);
        assert_eq!(restore.paste_method, PasteMethod::CtrlV);
        assert!(!should_send_auto_submit(restore.auto_submit, restore.paste_method));
    }

    #[test]
    fn auto_submit_requires_setting_enabled() {
        assert!(!should_send_auto_submit(false, PasteMethod::CtrlV));
        assert!(!should_send_auto_submit(false, PasteMethod::Direct));
    }

    #[test]
    fn auto_submit_skips_none_paste_method() {
        assert!(!should_send_auto_submit(true, PasteMethod::None));
    }

    #[test]
    fn auto_submit_runs_for_active_paste_methods() {
        assert!(should_send_auto_submit(true, PasteMethod::CtrlV));
        assert!(should_send_auto_submit(true, PasteMethod::Direct));
        assert!(should_send_auto_submit(true, PasteMethod::CtrlShiftV));
        assert!(should_send_auto_submit(true, PasteMethod::ShiftInsert));
    }

    #[test]
    fn both_advanced_modes_restore_all_supported_formats() {
        assert!(restores_all_clipboard_formats(
            ClipboardHandling::RestoreAdvanced
        ));
        assert!(restores_all_clipboard_formats(
            ClipboardHandling::RestoreAdvancedOwned
        ));
        assert!(!restores_all_clipboard_formats(
            ClipboardHandling::RestorePlainText
        ));
    }

    #[test]
    fn only_owned_mode_requests_a_documented_clipboard_owner() {
        assert!(!uses_documented_clipboard_owner(
            ClipboardHandling::RestoreAdvanced
        ));
        assert!(uses_documented_clipboard_owner(
            ClipboardHandling::RestoreAdvancedOwned
        ));
    }

    #[test]
    fn clipboard_consumer_grace_is_full_immediately_after_paste() {
        let paste_sent_at = Instant::now();
        assert_eq!(
            remaining_clipboard_consumer_grace(Some(paste_sent_at), paste_sent_at),
            CLIPBOARD_CONSUMER_GRACE
        );
    }

    #[test]
    fn clipboard_consumer_grace_counts_down_and_expires() {
        let paste_sent_at = Instant::now();
        assert_eq!(
            remaining_clipboard_consumer_grace(
                Some(paste_sent_at),
                paste_sent_at + Duration::from_millis(75),
            ),
            Duration::from_millis(125)
        );
        assert_eq!(
            remaining_clipboard_consumer_grace(
                Some(paste_sent_at),
                paste_sent_at + CLIPBOARD_CONSUMER_GRACE,
            ),
            Duration::ZERO
        );
        assert_eq!(
            remaining_clipboard_consumer_grace(None, paste_sent_at),
            Duration::ZERO
        );
    }

    #[cfg(unix)]
    fn stdout_script(body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("aivorelay-stdout-{}-{}.sh", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::write(&path, format!("#!/bin/sh\n{}\n", body)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn external_stdout_preserves_argument_unicode_and_multiline_text() {
        let script = stdout_script("printf '%s\\n' \"$1\"");
        let text = "Привет\nsecond line";
        let result = capture_external_script(text, script.to_str().unwrap(), Duration::from_secs(2), || true);
        std::fs::remove_file(script).unwrap();
        assert_eq!(result.unwrap(), Some(text.to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn external_stdout_distinguishes_empty_success_from_failure() {
        for (body, succeeds) in [("exit 0", true), ("printf partial; exit 3", false)] {
            let script = stdout_script(body);
            let result = capture_external_script("input", script.to_str().unwrap(), Duration::from_secs(2), || true);
            std::fs::remove_file(script).unwrap();
            if succeeds { assert_eq!(result.unwrap(), Some(String::new())); }
            else { assert!(result.is_err()); }
        }
    }

    #[cfg(unix)]
    #[test]
    fn external_stdout_drains_more_than_a_pipe_buffer() {
        let script = stdout_script("head -c 262144 /dev/zero | tr '\\000' x");
        let result = capture_external_script("input", script.to_str().unwrap(), Duration::from_secs(2), || true);
        std::fs::remove_file(script).unwrap();
        assert_eq!(result.unwrap().unwrap(), "x".repeat(262144));
    }

    #[cfg(unix)]
    #[test]
    fn external_stdout_cancellation_interrupts_a_running_script() {
        let script = stdout_script("sleep 5; printf late");
        let started = Instant::now();
        let result = capture_external_script("input", script.to_str().unwrap(), Duration::from_secs(2),
            || started.elapsed() < Duration::from_millis(60));
        std::fs::remove_file(script).unwrap();
        assert_eq!(result.unwrap(), None);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn external_stdout_timeout_includes_inherited_pipe_after_parent_exits() {
        let script = stdout_script("sleep 5 &\nexit 0");
        let started = Instant::now();
        let result = capture_external_script("input", script.to_str().unwrap(), Duration::from_millis(80), || true);
        std::fs::remove_file(script).unwrap();
        assert!(result.unwrap_err().contains("did not finish"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    fn delayed_external_script() -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("aivorelay-script-{}-{}.sh", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::write(&path, "#!/bin/sh\n(sleep 0.4; printf late > \"$1\") &\nwait\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let marker = path.with_extension("late");
        (path, marker)
    }

    #[cfg(unix)]
    #[test]
    fn external_script_timeout_stops_delayed_child_insertion() {
        let (script, marker) = delayed_external_script();
        let result = paste_via_external_script(marker.to_str().unwrap(), script.to_str().unwrap(),
            Duration::from_millis(80), || true);
        assert!(result.is_err());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!marker.exists(), "a descendant inserted after the script timed out");
        std::fs::remove_file(script).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn external_script_cancellation_stops_delayed_child_insertion() {
        let (script, marker) = delayed_external_script();
        let started = Instant::now();
        let result = paste_via_external_script(marker.to_str().unwrap(), script.to_str().unwrap(),
            EXTERNAL_SCRIPT_TIMEOUT, || started.elapsed() < Duration::from_millis(80));
        assert_eq!(result.unwrap(), false);
        std::thread::sleep(Duration::from_millis(500));
        assert!(!marker.exists(), "a descendant inserted after cancellation");
        std::fs::remove_file(script).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn external_script_does_not_wait_for_inherited_stdio() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::mpsc;
        use std::thread;

        let script_path = std::env::temp_dir().join(format!(
            "handy-external-script-{}-{}.sh",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock should be after UNIX_EPOCH")
                .as_nanos()
        ));
        fs::write(&script_path, "#!/bin/sh\nsleep 3 &\nexit 0\n").expect("write external script");
        let mut permissions = fs::metadata(&script_path)
            .expect("read external script metadata")
            .permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&script_path, permissions).expect("make external script executable");

        let (sender, receiver) = mpsc::channel();
        let script_path_for_thread = script_path.clone();
        thread::spawn(move || {
            let result =
                paste_via_external_script("test", script_path_for_thread.to_str().unwrap(), EXTERNAL_SCRIPT_TIMEOUT, || true);
            sender.send(result).expect("send script result");
        });

        let result = receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("external script should return without waiting for its child");
        fs::remove_file(script_path).expect("remove external script");
        assert!(result.is_ok());
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum PrimaryMockOp {
        Read,
        Write(String),
        Clear,
    }

    struct MockPrimaryBackend {
        reads: std::cell::RefCell<std::collections::VecDeque<crate::primary_selection::PrimaryRead>>,
        writes: std::cell::RefCell<std::collections::VecDeque<Result<(), String>>>,
        clear_result: std::cell::RefCell<Result<(), String>>,
        ops: std::cell::RefCell<Vec<PrimaryMockOp>>,
    }

    impl MockPrimaryBackend {
        fn new(
            reads: impl IntoIterator<Item = crate::primary_selection::PrimaryRead>,
            writes: impl IntoIterator<Item = Result<(), String>>,
        ) -> Self {
            Self {
                reads: std::cell::RefCell::new(reads.into_iter().collect()),
                writes: std::cell::RefCell::new(writes.into_iter().collect()),
                clear_result: std::cell::RefCell::new(Ok(())),
                ops: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn with_clear_result(self, result: Result<(), String>) -> Self {
            *self.clear_result.borrow_mut() = result;
            self
        }

        fn ops(&self) -> Vec<PrimaryMockOp> {
            self.ops.borrow().clone()
        }
    }

    impl crate::primary_selection::PrimarySelectionBackend for MockPrimaryBackend {
        fn read_status(&self) -> crate::primary_selection::PrimaryRead {
            self.ops.borrow_mut().push(PrimaryMockOp::Read);
            self.reads
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected read_status call"))
        }

        fn write(&self, text: &str) -> Result<(), String> {
            self.ops
                .borrow_mut()
                .push(PrimaryMockOp::Write(text.to_string()));
            self.writes
                .borrow_mut()
                .pop_front()
                .unwrap_or(Ok(()))
        }

        fn clear(&self) -> Result<(), String> {
            self.ops.borrow_mut().push(PrimaryMockOp::Clear);
            self.clear_result.borrow().clone()
        }
    }

    #[test]
    fn primary_selection_routing_matrix_covers_all_paste_methods_and_platforms() {
        use crate::primary_selection::uses_primary_selection_on_platform;

        let all_methods = [
            PasteMethod::CtrlV,
            PasteMethod::Direct,
            PasteMethod::None,
            PasteMethod::ExternalScript,
            PasteMethod::CtrlShiftV,
            PasteMethod::ShiftInsert,
        ];

        for method in all_methods {
            assert_eq!(
                uses_primary_selection_on_platform(true, method),
                method == PasteMethod::ShiftInsert,
                "Linux routing mismatch for {method:?}"
            );
            assert!(
                !uses_primary_selection_on_platform(false, method),
                "Non-Linux platforms must never use PRIMARY for {method:?}"
            );
        }

        let no_primary = MockPrimaryBackend::new([], []);
        let mut shortcut_called = false;
        let result = paste_with_primary_and_clipboard(
            "hello",
            false,
            &no_primary,
            || {
                shortcut_called = true;
                Ok(Some(Instant::now()))
            },
            |_| {},
            || Ok(()),
            |err| panic!("unexpected cleanup error: {err}"),
        );
        assert_eq!(result, Ok(true));
        assert!(shortcut_called);
        assert!(no_primary.ops().is_empty());
    }

    #[test]
    fn primary_initial_read_or_write_failure_prevents_clipboard_and_shortcut() {
        use crate::primary_selection::PrimaryRead;

        let unavailable_backend = MockPrimaryBackend::new(
            [PrimaryRead::Unavailable("wl-paste timed out".to_string())],
            [],
        );
        let mut clipboard_or_shortcut_ran = false;
        let mut restore_ran = false;
        let err = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &unavailable_backend,
            || {
                clipboard_or_shortcut_ran = true;
                Ok(Some(Instant::now()))
            },
            |_| panic!("grace wait must not run when shortcut was never sent"),
            || {
                restore_ran = true;
                Ok(())
            },
            |_| {},
        )
        .unwrap_err();
        assert!(err.contains("PRIMARY selection is unavailable"));
        assert!(!clipboard_or_shortcut_ran);
        assert!(!restore_ran);
        assert_eq!(unavailable_backend.ops(), vec![PrimaryMockOp::Read]);

        let write_fail_backend = MockPrimaryBackend::new(
            [PrimaryRead::Text("user highlight".to_string())],
            [Err("compositor rejected primary write".to_string())],
        );
        let mut shortcut_ran = false;
        let err = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &write_fail_backend,
            || {
                shortcut_ran = true;
                Ok(Some(Instant::now()))
            },
            |_| {},
            || Ok(()),
            |_| {},
        )
        .unwrap_err();
        assert!(err.contains("PRIMARY selection could not be written"));
        assert!(!shortcut_ran);
        assert_eq!(
            write_fail_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("dictated".to_string()),
            ]
        );
    }

    #[test]
    fn primary_unchanged_restores_previous_text_and_clears_when_empty() {
        use crate::primary_selection::PrimaryRead;

        let non_empty_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("old selection".to_string()),
                PrimaryRead::Text("dictated".to_string()),
            ],
            [Ok(()), Ok(())],
        );
        let mut grace_waited = false;
        let result = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &non_empty_backend,
            || Ok(Some(Instant::now())),
            |sent_at| grace_waited = sent_at.is_some(),
            || Ok(()),
            |err| panic!("unexpected warning: {err}"),
        );
        assert_eq!(result, Ok(true));
        assert!(grace_waited);
        assert_eq!(
            non_empty_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("dictated".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("old selection".to_string()),
            ]
        );

        let empty_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Empty,
                PrimaryRead::Text("dictated".to_string()),
            ],
            [Ok(())],
        );
        let result = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &empty_backend,
            || Ok(Some(Instant::now())),
            |_| {},
            || Ok(()),
            |err| panic!("unexpected warning: {err}"),
        );
        assert_eq!(result, Ok(true));
        assert_eq!(
            empty_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("dictated".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Clear,
            ]
        );
    }

    #[test]
    fn primary_restore_skips_overwrite_when_changed_cleared_or_unknown() {
        use crate::primary_selection::PrimaryRead;

        let restore_reads = [
            PrimaryRead::Text("user selected something else".to_string()),
            PrimaryRead::Empty,
            PrimaryRead::Unavailable("wl-paste timed out".to_string()),
            PrimaryRead::Unavailable("X11 read error".to_string()),
            PrimaryRead::Unavailable("compositor lacks primary".to_string()),
        ];

        for restore_read in restore_reads {
            let backend = MockPrimaryBackend::new(
                [PrimaryRead::Text("original".to_string()), restore_read],
                [Ok(())],
            );
            let result = paste_with_primary_and_clipboard(
                "dictated",
                true,
                &backend,
                || Ok(Some(Instant::now())),
                |_| {},
                || Ok(()),
                |err| panic!("skipping restore must not fail: {err}"),
            );
            assert_eq!(result, Ok(true));
            assert_eq!(
                backend.ops(),
                vec![
                    PrimaryMockOp::Read,
                    PrimaryMockOp::Write("dictated".to_string()),
                    PrimaryMockOp::Read,
                ]
            );
        }
    }

    #[test]
    fn primary_restore_error_is_nonfatal_and_independent_of_clipboard_restore() {
        use crate::primary_selection::PrimaryRead;

        // 1. Delivered paste succeeds even when PRIMARY clear/restore fails.
        let primary_err_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Empty,
                PrimaryRead::Text("dictated".to_string()),
            ],
            [Ok(())],
        )
        .with_clear_result(Err("wl-copy clear failed".to_string()));
        let mut warnings = Vec::new();
        let res = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &primary_err_backend,
            || Ok(Some(Instant::now())),
            |_| {},
            || Ok(()),
            |w| warnings.push(w.to_string()),
        );
        assert_eq!(res, Ok(true));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("wl-copy clear failed"));

        // 2. CLIPBOARD restore error does not skip PRIMARY restore, and delivery stays Ok(true).
        let primary_ok_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("old".to_string()),
                PrimaryRead::Text("dictated".to_string()),
            ],
            [Ok(()), Ok(())],
        );
        let mut warnings = Vec::new();
        let res = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &primary_ok_backend,
            || Ok(Some(Instant::now())),
            |_| {},
            || Err("clipboard restore failed".to_string()),
            |w| warnings.push(w.to_string()),
        );
        assert_eq!(res, Ok(true));
        assert_eq!(warnings, vec!["clipboard restore failed".to_string()]);
        assert_eq!(
            primary_ok_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("dictated".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("old".to_string()),
            ]
        );

        // 3. Failed shortcut preserves delivery error even when PRIMARY restore also fails.
        let both_fail_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("old".to_string()),
                PrimaryRead::Text("dictated".to_string()),
            ],
            [Ok(()), Err("primary restore failed".to_string())],
        );
        let mut warnings = Vec::new();
        let res = paste_with_primary_and_clipboard(
            "dictated",
            true,
            &both_fail_backend,
            || Err("shortcut failed".to_string()),
            |_| {},
            || Ok(()),
            |w| warnings.push(w.to_string()),
        );
        assert_eq!(res, Err("shortcut failed".to_string()));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("primary restore failed"));
    }

    #[test]
    fn streaming_primary_multi_chunk_cancel_failure_stale_and_keep_transcription() {
        use crate::primary_selection::PrimaryRead;

        // 1. Multi-chunk retains original snapshot, final full-text CLIPBOARD publish does not touch PRIMARY,
        //    and KeepTranscription still restores PRIMARY once.
        let multi_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("user original".to_string()),
                PrimaryRead::Text("chunk two".to_string()),
            ],
            [Ok(()), Ok(()), Ok(())],
        );
        let mut session_primary_backup = None;
        assert!(streaming_chunk_with_primary(
            &mut session_primary_backup,
            true,
            &multi_backend,
            "chunk one",
            || Ok(Some(Instant::now())),
        )
        .unwrap()
        .is_some());
        assert_eq!(
            session_primary_backup.as_ref().unwrap().saved.as_deref(),
            Some("user original")
        );

        // Chunk 2 failure does not send shortcut and preserves chunk 1 snapshot/last_written.
        let fail_chunk2_backend = MockPrimaryBackend::new(
            [],
            [Err("primary update failed".to_string())],
        );
        let mut chunk2_shortcut_called = false;
        let chunk2_err = streaming_chunk_with_primary(
            &mut session_primary_backup,
            true,
            &fail_chunk2_backend,
            "chunk two failed",
            || {
                chunk2_shortcut_called = true;
                Ok(Some(Instant::now()))
            },
        )
        .unwrap_err();
        assert!(chunk2_err.contains("could not be updated"));
        assert!(!chunk2_shortcut_called);
        assert_eq!(
            session_primary_backup.as_ref().unwrap().last_written,
            "chunk one"
        );

        // Successful chunk 2 updates last_written while keeping original snapshot.
        assert!(streaming_chunk_with_primary(
            &mut session_primary_backup,
            true,
            &multi_backend,
            "chunk two",
            || Ok(Some(Instant::now())),
        )
        .unwrap()
        .is_some());
        assert_eq!(
            session_primary_backup.as_ref().unwrap().saved.as_deref(),
            Some("user original")
        );
        assert_eq!(
            session_primary_backup.as_ref().unwrap().last_written,
            "chunk two"
        );

        // KeepTranscription keeps CLIPBOARD untouched (no-op restore_clipboard) while restoring PRIMARY once.
        let handling = ClipboardHandling::KeepTranscription;
        let restore_res = finish_streaming_backup_restore(
            session_primary_backup.take(),
            &multi_backend,
            || {
                assert!(!restores_clipboard_contents(handling));
                Ok(())
            },
            |err| panic!("unexpected restore error: {err}"),
        );
        assert!(restore_res.is_ok());
        assert!(session_primary_backup.is_none());
        assert_eq!(
            multi_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("chunk one".to_string()),
                PrimaryMockOp::Write("chunk two".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("user original".to_string()),
            ]
        );

        // 2. Cancellation before first chunk never reads, writes, or clears PRIMARY.
        let untouched_backend = MockPrimaryBackend::new([], []);
        let mut empty_backup = None;
        assert!(finish_streaming_backup_restore(
            empty_backup.take(),
            &untouched_backend,
            || Ok(()),
            |err| panic!("unexpected error: {err}"),
        )
        .is_ok());
        assert!(untouched_backend.ops().is_empty());

        // 3. Failure AFTER PRIMARY write (e.g. CLIPBOARD write or keystroke failed) retains backup and restores both.
        let post_write_fail_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("before failure".to_string()),
                PrimaryRead::Text("chunk after primary write".to_string()),
            ],
            [Ok(()), Ok(())],
        );
        let mut tracked_backup = None;
        let chunk_err = streaming_chunk_with_primary(
            &mut tracked_backup,
            true,
            &post_write_fail_backend,
            "chunk after primary write",
            || Err("clipboard write or shortcut failed".to_string()),
        )
        .unwrap_err();
        assert_eq!(chunk_err, "clipboard write or shortcut failed");
        assert!(tracked_backup.is_some());
        let mut clipboard_restored = false;
        assert!(finish_streaming_backup_restore(
            tracked_backup.take(),
            &post_write_fail_backend,
            || {
                clipboard_restored = true;
                Ok(())
            },
            |err| panic!("unexpected error: {err}"),
        )
        .is_ok());
        assert!(clipboard_restored);
        assert_eq!(
            post_write_fail_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("chunk after primary write".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("before failure".to_string()),
            ]
        );

        // 4. Stale session replacement restores previous PRIMARY even if CLIPBOARD restore fails.
        let stale_backend = MockPrimaryBackend::new(
            [
                PrimaryRead::Text("stale original".to_string()),
                PrimaryRead::Text("stale chunk".to_string()),
            ],
            [Ok(()), Ok(())],
        );
        let mut stale_backup = None;
        streaming_chunk_with_primary(
            &mut stale_backup,
            true,
            &stale_backend,
            "stale chunk",
            || Ok(Some(Instant::now())),
        )
        .unwrap();
        let stale_clipboard_err = finish_streaming_backup_restore(
            stale_backup.take(),
            &stale_backend,
            || Err("stale clipboard restore failed".to_string()),
            |err| panic!("unexpected primary error: {err}"),
        )
        .unwrap_err();
        assert_eq!(stale_clipboard_err, "stale clipboard restore failed");
        assert_eq!(
            stale_backend.ops(),
            vec![
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("stale chunk".to_string()),
                PrimaryMockOp::Read,
                PrimaryMockOp::Write("stale original".to_string()),
            ]
        );
    }

    #[test]
    fn encode_rgba_to_dib_writes_valid_bottom_up_bgra_header_and_pixels() {
        // 2x2 RGBA image:
        // Row 0 (top):    (10, 20, 30, 255),  (40, 50, 60, 200)
        // Row 1 (bottom): (70, 80, 90, 150),  (100, 110, 120, 100)
        let rgba = vec![
            10, 20, 30, 255, 40, 50, 60, 200,
            70, 80, 90, 150, 100, 110, 120, 100,
        ];
        let dib = encode_rgba_to_dib(2, 2, &rgba).unwrap();
        assert_eq!(dib.len(), 40 + 16);

        // Check BITMAPINFOHEADER fields
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[12..14].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 32);
        assert_eq!(u32::from_le_bytes(dib[16..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 16);

        // Bottom-up BGRA pixels: row 1 first, then row 0
        assert_eq!(
            &dib[40..],
            &[
                90, 80, 70, 150, 120, 110, 100, 100,
                30, 20, 10, 255, 60, 50, 40, 200,
            ]
        );
    }

    #[test]
    fn encode_rgba_to_dib_rejects_empty_and_mismatched_buffers() {
        assert!(encode_rgba_to_dib(0, 1, &[]).is_err());
        assert!(encode_rgba_to_dib(1, 0, &[]).is_err());
        assert!(encode_rgba_to_dib(2, 2, &[0u8; 12]).is_err());
    }

    #[test]
    fn annotated_paste_method_selection_uses_ctrl_v_for_images_and_preserves_text_method() {
        assert_eq!(annotated_image_paste_method(PasteMethod::None), None);
        assert_eq!(
            annotated_image_paste_method(PasteMethod::CtrlV),
            Some(PasteMethod::CtrlV)
        );
        assert_eq!(
            annotated_image_paste_method(PasteMethod::CtrlShiftV),
            Some(PasteMethod::CtrlV)
        );
        assert_eq!(
            annotated_image_paste_method(PasteMethod::Direct),
            Some(PasteMethod::CtrlV)
        );
        assert_eq!(
            annotated_text_paste_method(PasteMethod::CtrlShiftV),
            PasteMethod::CtrlShiftV
        );
        assert_eq!(
            annotated_text_paste_method(PasteMethod::Direct),
            PasteMethod::Direct
        );
        assert_eq!(
            annotated_text_paste_method(PasteMethod::ExternalScript),
            PasteMethod::CtrlV
        );
    }
}
