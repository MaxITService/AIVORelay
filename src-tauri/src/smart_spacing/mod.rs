//! Smart Spacing & Capitalization: fit each dictation onto the text already in
//! the target field.
//!
//! Adapted from SpeakoFlow's `smart_spacing` module (MIT License).
//! Copyright (c) 2026 Abhishek Barali
//! Copyright (c) 2025 CJ Pais
//!
//! # Lifecycle
//!
//! The field is read asynchronously off the UI and paste threads:
//! * when normal dictation starts (`begin_for_operation`), before any
//!   AivoRelay overlay or window can affect focus;
//! * when recording stops (`refresh_for_operation`), while STT/LLM
//!   runs, in case the caret moved while speaking.
//!
//! At paste time (`prepare_for_operation`), the newest informative
//! reading is consumed (waiting at most `PASTE_WAIT` for an in-flight read).
//!
//! # Privacy
//!
//! Password fields, terminals, and AivoRelay's own windows are never read.
//! No text from another application is ever logged or persisted; in-memory
//! `LastPaste` retains only the last 48 characters of AivoRelay's own last
//! paste for 45 s (remembered fallback) / 90 s (stray-period joining).

mod reading;
mod rules;

#[cfg(target_os = "windows")]
mod windows;

pub use rules::Fitted;

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use log::{debug, info};
use tauri::AppHandle;

use crate::settings::get_settings;
use reading::{Reading, Snapshot};

/// Maximum budget for one background field read (leaves room for the single
/// cold-Chromium retry on Windows).
const READ_BUDGET: Duration = Duration::from_millis(500);

/// Budget for the read that confirms our own text right before Backspace.
const ERASE_CHECK_BUDGET: Duration = Duration::from_millis(200);

/// Maximum wait at paste time for a read still in flight.
const PASTE_WAIT: Duration = Duration::from_millis(100);

/// How long AivoRelay's own last paste is trusted as "text before caret" when
/// a field cannot be read.
const REMEMBER_FOR: Duration = Duration::from_secs(45);

/// How long after a paste its stray trailing period may still be removed.
const JOIN_FOR: Duration = Duration::from_secs(90);

/// Readings older than this are discarded instead of risking a stale caret.
const READING_FRESH_FOR: Duration = Duration::from_secs(120);

/// Tail length of AivoRelay's own last paste retained in memory.
const REMEMBERED_CHARS: usize = 48;

/// Result of fitting the first chunk of a live-streaming dictation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFirstChunkFit {
    pub fitted: Fitted,
    /// Text immediately after the caret at recording start, used once the
    /// stream finishes to decide whether a single trailing space is needed.
    pub after: String,
}

struct LastPaste {
    target: String,
    text: String,
    at: Instant,
}

struct State {
    /// Monotonic generation bumped on every `begin` / `prepare`, discarding
    /// late reads from earlier dictations.
    generation: u64,
    /// Optional operation ID owning the current generation so a late background
    /// completion of an earlier dictation cannot consume a newer recording's read.
    operation_id: Option<u64>,
    /// Reads started for the current generation and not yet stored.
    pending: u32,
    /// Sequence of the read that produced `snapshot`, so a slower earlier read
    /// cannot overwrite a newer informative one.
    snapshot_seq: u64,
    next_seq: u64,
    snapshot: Option<Snapshot>,
    /// When `snapshot` was stored.
    snapshot_at: Option<Instant>,
    /// Target window/app of the dictation currently being pasted, for
    /// [`remember_paste`] and [`still_aimed_at_reading`].
    pasting_into: Option<String>,
    last_paste: Option<LastPaste>,
}

static STATE: Mutex<State> = Mutex::new(State {
    generation: 0,
    operation_id: None,
    pending: 0,
    snapshot_seq: 0,
    next_seq: 0,
    snapshot: None,
    snapshot_at: None,
    pasting_into: None,
    last_paste: None,
});
static SETTLED: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Start a background field read for the dictation `operation_id`.
pub fn begin_for_operation(app: &AppHandle, operation_id: u64) {
    let enabled = get_settings(app).smart_spacing_enabled;
    let (generation, seq) = {
        let mut state = state();
        state.generation += 1;
        state.operation_id = enabled.then_some(operation_id);
        state.pending = 0;
        state.snapshot = None;
        state.snapshot_at = None;
        state.snapshot_seq = 0;
        state.pasting_into = None;
        if !enabled {
            return;
        }
        state.pending += 1;
        state.next_seq += 1;
        (state.generation, state.next_seq)
    };
    spawn_read(generation, seq);
}

/// Refresh the reading of `operation_id` when its recording stops, while STT/LLM runs.
pub fn refresh_for_operation(app: &AppHandle, operation_id: u64) {
    if !get_settings(app).smart_spacing_enabled {
        return;
    }
    let (generation, seq) = {
        let mut state = state();
        if state.operation_id != Some(operation_id) {
            return;
        }
        state.pending += 1;
        state.next_seq += 1;
        (state.generation, state.next_seq)
    };
    spawn_read(generation, seq);
}

fn spawn_read(generation: u64, seq: u64) {
    let spawned = std::thread::Builder::new()
        .name("smart-spacing-read".into())
        .spawn(move || {
            let started = Instant::now();
            let snapshot = platform_read(READ_BUDGET);
            debug!(
                "Smart spacing: read the field as {} in {} ms",
                snapshot.reading.kind(),
                started.elapsed().as_millis()
            );
            store(generation, seq, snapshot);
        });
    if spawned.is_err() {
        store(generation, seq, Snapshot::unknown(None));
    }
}

fn store(generation: u64, seq: u64, snapshot: Snapshot) {
    let mut state = state();
    if generation != state.generation {
        return;
    }
    state.pending = state.pending.saturating_sub(1);
    let replace = match &state.snapshot {
        None => true,
        Some(current) => {
            if snapshot.reading.is_informative() {
                seq > state.snapshot_seq || !current.reading.is_informative()
            } else if !current.reading.is_informative()
                && current.target.is_none()
                && snapshot.target.is_some()
            {
                // Keep a newer unknown reading when it at least identifies the target window.
                true
            } else {
                // Learned nothing: keep whatever the other read found.
                false
            }
        }
    };
    if replace {
        state.snapshot = Some(snapshot);
        state.snapshot_seq = seq;
        state.snapshot_at = Some(Instant::now());
    }
    SETTLED.notify_all();
}

#[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
fn platform_read(budget: Duration) -> Snapshot {
    #[cfg(target_os = "windows")]
    {
        windows::read(budget)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Snapshot::unknown(None)
    }
}

/// Fit a finished dictation onto the field, or return `None` to paste as-is.
pub fn prepare_for_operation(
    app: &AppHandle,
    operation_id: u64,
    transcript: &str,
    can_erase: bool,
    language: &str,
    dictionary: &[String],
) -> Option<Fitted> {
    prepare_inner(
        app,
        operation_id,
        transcript,
        can_erase,
        language,
        dictionary,
        false,
    )
    .map(|res| res.fitted)
}

/// Fit the first non-blank chunk of a live-streaming dictation scoped to `operation_id`.
pub fn prepare_stream_first_chunk_for_operation(
    app: &AppHandle,
    operation_id: u64,
    chunk: &str,
    can_erase: bool,
    language: &str,
    dictionary: &[String],
) -> Option<StreamFirstChunkFit> {
    prepare_inner(
        app,
        operation_id,
        chunk,
        can_erase,
        language,
        dictionary,
        true,
    )
}

fn prepare_inner(
    app: &AppHandle,
    operation_id: u64,
    transcript: &str,
    can_erase: bool,
    language: &str,
    dictionary: &[String],
    stream_first_chunk: bool,
) -> Option<StreamFirstChunkFit> {
    let settings = get_settings(app);
    if !settings.smart_spacing_enabled {
        return None;
    }

    let mut state = state();
    if state.operation_id != Some(operation_id) {
        return None;
    }
    let deadline = Instant::now() + PASTE_WAIT;
    while state.pending > 0 {
        let now = Instant::now();
        if now >= deadline {
            debug!("Smart spacing: a read was still running at paste time; using the earlier one");
            break;
        }
        state = SETTLED
            .wait_timeout(state, deadline - now)
            .map(|(guard, _)| guard)
            .unwrap_or_else(|poisoned| poisoned.into_inner().0);
        if state.operation_id != Some(operation_id) {
            return None;
        }
    }
    let snapshot = state.snapshot.take()?;
    let stored_at = state.snapshot_at.take();
    // Any read still running belongs to this dictation and is no longer wanted.
    state.generation += 1;
    state.operation_id = None;
    state.pending = 0;
    if stored_at.map_or(true, |at| at.elapsed() > READING_FRESH_FOR) {
        debug!("Smart spacing: the field was read too long ago; pasting as is");
        return None;
    }

    let now = Instant::now();
    let remembered = state
        .last_paste
        .as_ref()
        .filter(|last| snapshot.target.as_deref() == Some(last.target.as_str()))
        .map(|last| (last.text.clone(), now.duration_since(last.at)));

    let previous_is_ours = match (&snapshot.reading, &remembered) {
        (Reading::Text { before, .. }, Some((last, age))) => {
            *age <= JOIN_FOR && rules::ends_with_pasted(before, last)
        }
        _ => false,
    };

    let after_for_stream = match &snapshot.reading {
        Reading::Text { after, .. } => after.clone(),
        _ => String::new(),
    };

    let context = match &snapshot.reading {
        Reading::Text {
            before,
            after,
            selected,
        } => rules::Context::Field {
            before,
            after,
            selected,
        },
        Reading::Empty => rules::Context::EmptyField,
        Reading::Unknown => match &remembered {
            Some((last, age)) if *age <= REMEMBER_FOR => rules::Context::Remembered { last },
            _ => rules::Context::Nothing,
        },
        // A command line may have been submitted since; a guessed space would lead it.
        Reading::Secret | Reading::Terminal => rules::Context::Nothing,
    };

    let options = rules::Options {
        fix_case: settings.smart_spacing_fix_case,
        join_sentences: settings.smart_spacing_join_sentences && can_erase,
        previous_is_ours,
        language,
        dictionary,
    };
    let fit = |options: &rules::Options<'_>| {
        let mut fitted = if stream_first_chunk {
            rules::fit_stream_first_chunk(transcript, context, options)
        } else {
            rules::fit(transcript, context, options)
        };
        fitted.type_leading_space = fitted.decision.leading_space && snapshot.trims_pasted_spaces;
        fitted
    };
    let mut fitted = fit(&options);
    if fitted.erase_before > 0 {
        fitted.without_erase = Some(Box::new(fit(&rules::Options {
            join_sentences: false,
            ..options
        })));
    }

    let source = match context {
        rules::Context::Field { .. } => "field",
        rules::Context::EmptyField => "empty field",
        rules::Context::Remembered { .. } => "last paste",
        rules::Context::Nothing => "nothing",
    };
    let d = fitted.decision;
    info!(
        "Smart spacing{}: from {} ({}): space before {}{}, space after {}, lowercased {}, \
         selection case {}, final mark dropped {}, own period removed {}",
        if stream_first_chunk { " (stream)" } else { "" },
        source,
        snapshot.reading.kind(),
        d.leading_space,
        if fitted.type_leading_space {
            " (typed)"
        } else {
            ""
        },
        d.trailing_space,
        d.lowercased,
        d.matched_selection_case,
        d.dropped_final_mark,
        d.erased_own_period
    );

    state.pasting_into = match snapshot.reading {
        Reading::Secret => None,
        _ => snapshot.target,
    };
    Some(StreamFirstChunkFit {
        fitted,
        after: after_for_stream,
    })
}

/// Whether a finished streamed dictation needs one trailing space before `after`.
pub fn needs_trailing_space_after(text: &str, after: &str) -> bool {
    rules::needs_trailing_space_after(text, after)
}

/// Whether the foreground window is still the one this dictation's field was
/// read from, guarding Backspace and typed leading spaces against window switches.
pub fn still_aimed_at_reading() -> bool {
    let Some(read_from) = state().pasting_into.clone() else {
        return false;
    };
    match current_target() {
        Some(now) => now == read_from,
        None => false,
    }
}

/// Reads the field again right before Backspace: whether AivoRelay's own last
/// paste still ends at the caret. The user may have typed or moved since the
/// first reading, and an unreadable field counts as changed.
pub fn own_text_still_before_caret() -> bool {
    let (Some(target), Some(last)) = ({
        let state = state();
        (
            state.pasting_into.clone(),
            state.last_paste.as_ref().map(|last| last.text.clone()),
        )
    }) else {
        return false;
    };
    confirms_own_text(&platform_read(ERASE_CHECK_BUDGET), &target, &last)
}

fn confirms_own_text(snapshot: &Snapshot, target: &str, last: &str) -> bool {
    snapshot.target.as_deref() == Some(target)
        && matches!(
            &snapshot.reading,
            Reading::Text { before, selected, .. }
                if selected.is_empty() && rules::ends_with_pasted(before, last)
        )
}

fn current_target() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows::current_target()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Record the tail of AivoRelay's own paste for the next dictation.
///
/// `submitted` is true when auto-submit pressed Enter after pasting: the field
/// was submitted and is now empty, so there is nothing to continue.
pub fn remember_paste(pasted: &str, submitted: bool) {
    let mut state = state();
    let target = state.pasting_into.take();
    state.last_paste = match target {
        Some(target) if !submitted && !pasted.trim().is_empty() => Some(LastPaste {
            target,
            text: reading::tail_chars(pasted, REMEMBERED_CHARS),
            at: Instant::now(),
        }),
        _ => None,
    };
}

/// Record what a live dictation has inserted so far; more chunks may follow.
pub fn remember_stream_paste(pasted: &str) {
    let mut state = state();
    let Some(target) = state.pasting_into.clone() else {
        return;
    };
    if !pasted.trim().is_empty() {
        state.last_paste = Some(LastPaste {
            target,
            text: reading::tail_chars(pasted, REMEMBERED_CHARS),
            at: Instant::now(),
        });
    }
}

/// Clear only the pending paste target after a failed or cancelled paste,
/// without erasing a previous valid `last_paste`.
pub fn clear_pending_target() {
    let mut state = state();
    state.pasting_into = None;
}

/// Forget the last paste memory completely.
pub fn forget_last_paste() {
    let mut state = state();
    state.last_paste = None;
    state.pasting_into = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_prefers_newer_informative_snapshot_over_unknown() {
        let generation = {
            let mut s = state();
            s.generation += 1;
            s.pending = 3;
            s.snapshot = None;
            s.snapshot_seq = 0;
            s.generation
        };
        store(generation, 2, Snapshot::unknown(None));
        store(
            generation,
            1,
            Snapshot {
                reading: Reading::Empty,
                target: Some("app".to_string()),
                trims_pasted_spaces: false,
            },
        );
        // A newer read that learned nothing must not replace what an older one found.
        store(generation, 3, Snapshot::unknown(None));
        let s = state();
        assert!(matches!(s.snapshot.as_ref().map(|s| &s.reading), Some(Reading::Empty)));
        assert_eq!(s.snapshot_seq, 1);
        assert_eq!(s.pending, 0);
    }

    #[test]
    fn backspace_needs_our_text_right_before_the_caret() {
        let field = |before: &str, selected: &str| Snapshot {
            reading: Reading::Text {
                before: before.into(),
                after: String::new(),
                selected: selected.into(),
            },
            target: Some("hwnd:1".into()),
            trims_pasted_spaces: false,
        };
        let last = "I went to the.";
        assert!(confirms_own_text(&field("I went to the.", ""), "hwnd:1", last));
        assert!(!confirms_own_text(&field("I went to the. x", ""), "hwnd:1", last));
        assert!(!confirms_own_text(&field("I went to the.", "word"), "hwnd:1", last));
        assert!(!confirms_own_text(&field("I went to the.", ""), "hwnd:2", last));
        assert!(!confirms_own_text(&Snapshot::unknown(Some("hwnd:1".into())), "hwnd:1", last));
    }

    #[test]
    fn remember_paste_truncates_tail_and_clears_on_submit() {
        // Use a dedicated mutex-safe state test through the public API.
        {
            let mut s = state();
            s.pasting_into = Some("hwnd:99".into());
            s.last_paste = None;
        }
        let long = "a".repeat(80);
        remember_paste(&long, false);
        {
            let s = state();
            let last = s.last_paste.as_ref().expect("last_paste should be recorded");
            assert_eq!(last.target, "hwnd:99");
            assert_eq!(last.text.chars().count(), REMEMBERED_CHARS);
        }

        // Submitting clears last_paste.
        {
            let mut s = state();
            s.pasting_into = Some("hwnd:99".into());
        }
        remember_paste("sent message", true);
        {
            let s = state();
            assert!(s.last_paste.is_none());
        }
    }
}
