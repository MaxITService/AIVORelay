//! Spoken end-word: a phrase such as "over" at the end of live dictation finishes a
//! hands-free recording and is removed from the transcript.
//!
//! Three separate jobs:
//! - **Detection**: each live manager reports text through [`Observer`]. The
//!   accumulated *finalized* tail triggers, except for Gemini and native local
//!   streaming, which report the whole current hypothesis. Either way only after
//!   [`SETTLE`] without further words, so "over there" does not stop mid-sentence.
//! - **Holding**: with stripping on, [`Gate`] keeps a possible end phrase (and a
//!   partly heard one) away from direct live insertion until later text decides.
//! - **Final stripping**: [`strip_final`] trims the finished transcript.
//!
//! Recordings held by a key (push-to-talk, or a hold in hold-or-toggle) are ignored.

use crate::settings::AppSettings;
use std::sync::Mutex;
use std::time::Duration;
use tauri::AppHandle;

/// Released text kept to judge word boundaries across chunks.
const CONTEXT_CHARS: usize = 64;

struct Word {
    start: usize,
    end: usize,
    folded: String,
}

/// Scripts written without spaces: each character counts as a word.
fn is_spaceless(ch: char) -> bool {
    matches!(ch,
        '\u{0E01}'..='\u{0E4E}'
        | '\u{3041}'..='\u{309F}'
        | '\u{30A1}'..='\u{30FA}'
        | '\u{30FC}'..='\u{30FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// Combining accents and Indic viramas, which are not alphanumeric.
fn is_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0300}'..='\u{036F}'
            | '\u{094D}'
            | '\u{09CD}'
            | '\u{0A4D}'
            | '\u{0ACD}'
            | '\u{0B4D}'
            | '\u{0BCD}'
            | '\u{0C4D}'
            | '\u{0CCD}'
            | '\u{0D4D}'
    )
}

/// Keeps "pull-over" and "don't" single words.
fn is_joiner(ch: char) -> bool {
    matches!(ch, '\'' | '’' | '-' | '‐' | '‑' | '_')
}

/// Punctuation that may sit inside a phrase, or be left dangling before it.
/// Sentence terminators are deliberately absent.
fn is_soft(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ',' | ';' | ':' | '-' | '‐' | '–' | '—' | '，' | '、' | '；' | '：' | '،'
        )
}

fn trim_dangling(text: &str) -> &str {
    text.trim_end_matches(|ch| {
        is_soft(ch) || matches!(ch, '(' | '[' | '{' | '«' | '（' | '「' | '『' | '¿' | '¡')
    })
}

fn fold(word: &str) -> String {
    word.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| match ch {
            'ё' => 'е',
            '’' => '\'',
            '‐' | '‑' => '-',
            other => other,
        })
        .collect()
}

fn words(text: &str) -> Vec<Word> {
    let word = |start: usize, end: usize| Word {
        start,
        end,
        folded: fold(&text[start..end]),
    };
    let mut words = Vec::new();
    let mut start = None;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if is_spaceless(ch) {
            if let Some(begin) = start.take() {
                words.push(word(begin, index));
            }
            words.push(word(index, index + ch.len_utf8()));
        } else if ch.is_alphanumeric() || is_mark(ch) {
            start.get_or_insert(index);
        } else if let Some(begin) = start {
            let continues = is_joiner(ch)
                && chars
                    .peek()
                    .is_some_and(|&(_, next)| next.is_alphanumeric() && !is_spaceless(next));
            if !continues {
                words.push(word(begin, index));
                start = None;
            }
        }
    }
    if let Some(begin) = start {
        words.push(word(begin, text.len()));
    }
    words
}

/// Whether only soft punctuation separates neighbouring words.
fn joined(text: &str, words: &[Word]) -> bool {
    words
        .windows(2)
        .all(|pair| text[pair[0].end..pair[1].start].chars().all(is_soft))
}

/// Trims, drops entries without any word, and removes duplicates.
pub fn normalize_phrases(phrases: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut result = Vec::new();
    for phrase in phrases {
        let key: Vec<String> = words(&phrase).into_iter().map(|w| w.folded).collect();
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        result.push(phrase.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    result
}

#[derive(Clone)]
pub struct Matcher {
    phrases: Vec<Vec<String>>,
}

impl Matcher {
    pub fn new(phrases: &[String]) -> Option<Self> {
        let phrases: Vec<Vec<String>> = phrases
            .iter()
            .map(|phrase| words(phrase).into_iter().map(|w| w.folded).collect())
            .filter(|phrase: &Vec<String>| !phrase.is_empty())
            .collect();
        (!phrases.is_empty()).then_some(Self { phrases })
    }

    /// Byte offset of the longest configured phrase that ends `text`.
    fn match_start(&self, text: &str, words: &[Word]) -> Option<usize> {
        self.phrases
            .iter()
            .filter_map(|phrase| {
                let tail = &words[words.len().checked_sub(phrase.len())?..];
                (tail.iter().zip(phrase).all(|(w, p)| w.folded == *p) && joined(text, tail))
                    .then(|| tail[0].start)
            })
            .min()
    }

    pub fn matches(&self, text: &str) -> bool {
        self.match_start(text, &words(text)).is_some()
    }

    /// `text` without its trailing end phrase, or `None` when it has none.
    pub fn strip<'a>(&self, text: &'a str) -> Option<&'a str> {
        let start = self.match_start(text, &words(text))?;
        Some(trim_dangling(&text[..start]))
    }

    /// Byte offset from which `text` may still turn out to be the end phrase.
    fn hold_from(&self, text: &str) -> usize {
        let words = words(text);
        // A complete short command can also end a longer, unfinished prefix.
        let end = self
            .match_start(text, &words)
            .into_iter()
            .chain(self.partial_start(text, &words))
            .min()
            .unwrap_or(text.len());
        trim_dangling(&text[..end]).len()
    }

    /// Start of a phrase that later chunks may still complete.
    fn partial_start(&self, text: &str, words: &[Word]) -> Option<usize> {
        let after = &text[words.last()?.end..];
        // A trailing apostrophe or hyphen may join the next chunk to this word.
        let open = after.is_empty() || after.strip_prefix(is_joiner) == Some("");
        if !open && !after.chars().all(is_soft) {
            return None;
        }
        self.phrases
            .iter()
            .flat_map(|phrase| {
                (1..=phrase.len().min(words.len())).filter_map(move |count| {
                    let tail = &words[words.len() - count..];
                    let last = &tail[count - 1].folded;
                    let last_fits = if open {
                        phrase[count - 1].starts_with(last.as_str())
                    } else {
                        count < phrase.len() && *last == phrase[count - 1]
                    };
                    (last_fits
                        && tail[..count - 1]
                            .iter()
                            .zip(phrase)
                            .all(|(w, p)| w.folded == *p)
                        && joined(text, tail))
                    .then(|| tail[0].start)
                })
            })
            .min()
    }
}

fn tail_chars(text: &str, count: usize) -> &str {
    match text.char_indices().rev().nth(count - 1) {
        Some((index, _)) => &text[index..],
        None => text,
    }
}

/// Holds back text that may be the end phrase from live insertion.
#[derive(Clone)]
pub struct Gate {
    matcher: Matcher,
    /// Tail of the released text.
    context: String,
    /// Received but not yet released.
    pending: String,
}

impl Gate {
    pub fn new(matcher: Matcher) -> Self {
        Self {
            matcher,
            context: String::new(),
            pending: String::new(),
        }
    }

    fn release(&mut self, combined: String, cut: usize) -> String {
        let released = combined[self.context.len()..cut].to_string();
        self.pending = combined[cut..].to_string();
        self.context = tail_chars(&combined[..cut], CONTEXT_CHARS).to_string();
        released
    }

    /// Returns the text that can no longer be part of the end phrase. `bypass`
    /// releases everything, for key-held recordings.
    pub fn push(&mut self, chunk: &str, bypass: bool) -> String {
        let combined = format!("{}{}{}", self.context, self.pending, chunk);
        let cut = if bypass {
            combined.len()
        } else {
            self.matcher.hold_from(&combined).max(self.context.len())
        };
        self.release(combined, cut)
    }

    /// Ends the stream: drops a held end phrase and returns everything else.
    pub fn flush(&mut self, bypass: bool) -> String {
        let combined = format!("{}{}", self.context, self.pending);
        let cut = match self.matcher.strip(&combined) {
            Some(kept) if !bypass => kept.len().max(self.context.len()),
            _ => combined.len(),
        };
        let released = self.release(combined, cut);
        self.pending.clear();
        released
    }
}

// --- Recording sessions ---

/// Quiet time after the end phrase before the recording stops.
const SETTLE: Duration = Duration::from_millis(1200);
/// Tries to stop while something else briefly controls the recording.
const STOP_ATTEMPTS: u32 = 5;
const STOP_RETRY_DELAY: Duration = Duration::from_millis(300);
/// Older recordings may still be finalizing while newer ones record.
const KEPT_SESSIONS: usize = 4;

struct Session {
    app: AppHandle,
    binding_id: String,
    operation_id: u64,
    matcher: Matcher,
    strip: bool,
    /// Tail of the finalized live text.
    heard: String,
    /// Words the running settle timer was started for.
    pending: Option<String>,
    generation: u64,
    /// The recording ended in silence, so a trailing phrase was meant as a command.
    fired: bool,
    /// Gate for native local streaming, which has no stream chunk processor.
    native_gate: Gate,
}

struct Sessions {
    list: Vec<Session>,
    /// The operation of the latest recording start, when it listens.
    current: Option<u64>,
}

static SESSIONS: Mutex<Sessions> = Mutex::new(Sessions {
    list: Vec::new(),
    current: None,
});

fn sessions() -> std::sync::MutexGuard<'static, Sessions> {
    SESSIONS.lock().unwrap_or_else(|error| error.into_inner())
}

fn with_session<T>(operation_id: u64, f: impl FnOnce(&mut Session) -> T) -> Option<T> {
    sessions()
        .list
        .iter_mut()
        .find(|session| session.operation_id == operation_id)
        .map(f)
}

fn is_held(operation_id: u64) -> bool {
    crate::platform_shortcuts::recording_is_key_held(operation_id)
}

/// Call for every recording start. `live` is whether it uses live/streaming STT.
pub fn arm(
    app: &AppHandle,
    settings: &AppSettings,
    binding_id: &str,
    operation_id: u64,
    live: bool,
) {
    let dictation = binding_id == "transcribe" || binding_id.starts_with("transcribe_");
    let matcher = (live && dictation && settings.recording_spoken_end_word_enabled)
        .then(|| Matcher::new(&settings.recording_spoken_end_word_phrases))
        .flatten();
    let mut sessions = sessions();
    sessions.current = matcher.is_some().then_some(operation_id);
    let Some(matcher) = matcher else {
        return;
    };
    if sessions.list.len() >= KEPT_SESSIONS {
        sessions.list.remove(0);
    }
    sessions.list.push(Session {
        app: app.clone(),
        binding_id: binding_id.to_string(),
        operation_id,
        strip: settings.recording_spoken_end_word_strip,
        heard: String::new(),
        pending: None,
        generation: 0,
        fired: false,
        native_gate: Gate::new(matcher.clone()),
        matcher,
    });
}

/// Gate for the direct live insertion of this recording, when stripping applies.
pub fn gate(operation_id: u64) -> Option<Gate> {
    with_session(operation_id, |session| {
        session.strip.then(|| Gate::new(session.matcher.clone()))
    })
    .flatten()
}

/// Whether a [`Gate`] of this recording should currently hold nothing back.
pub fn gate_bypassed(operation_id: u64) -> bool {
    is_held(operation_id)
}

/// Whether a trailing phrase stays in the text: "The game is over" ended with the
/// shortcut is ordinary speech, and a key-held recording never ends by phrase.
pub fn keeps_phrase(operation_id: u64) -> bool {
    !with_session(operation_id, |session| session.fired).unwrap_or(false)
}

/// Silence auto-stop ended the recording before the phrase could.
pub fn note_silence_stop(operation_id: u64) {
    with_session(operation_id, |session| session.fired = true);
}

/// Filters a native local streaming insertion chunk.
pub fn push_native(operation_id: u64, chunk: String) -> String {
    let bypass = is_held(operation_id);
    with_session(operation_id, |session| {
        session
            .strip
            .then(|| session.native_gate.push(&chunk, bypass))
    })
    .flatten()
    .unwrap_or(chunk)
}

/// Text still held by the native gate once the stream has finished.
pub fn flush_native(operation_id: u64) -> String {
    with_session(operation_id, |session| session.native_gate.flush(!session.fired))
        .unwrap_or_default()
}

/// The finished transcript without its end phrase, or `None` to keep it as is.
pub fn strip_final(operation_id: u64, text: &str) -> Option<String> {
    with_session(operation_id, |session| {
        (session.strip && session.fired)
            .then(|| session.matcher.strip(text).map(str::to_string))
            .flatten()
    })
    .flatten()
}

/// Reports live text of one recording; captured when its stream starts.
#[derive(Clone, Copy)]
pub struct Observer {
    operation_id: u64,
    settle: Duration,
}

/// Observer for the latest recording; `binding_id` of `None` accepts any.
pub fn observer(binding_id: Option<&str>) -> Option<Observer> {
    let sessions = sessions();
    let operation_id = sessions.current?;
    sessions
        .list
        .iter()
        .any(|session| {
            session.operation_id == operation_id
                && binding_id.is_none_or(|binding| binding == session.binding_id)
        })
        .then_some(Observer {
            operation_id,
            settle: SETTLE,
        })
}

impl Observer {
    /// For providers that transcribe only every `interval`: words following the
    /// phrase cannot show up sooner.
    pub fn with_commit_interval(mut self, interval: Duration) -> Self {
        self.settle = SETTLE + interval;
        self
    }

    /// Newly finalized text plus the current unfinalized text.
    pub fn observe(&self, finalized: &str, interim: &str) {
        with_session(self.operation_id, |session| {
            session.heard.push_str(finalized);
            let start = session.heard.len() - tail_chars(&session.heard, CONTEXT_CHARS * 4).len();
            session.heard.drain(..start);
            evaluate(session, interim.chars().any(char::is_alphanumeric), self.settle);
        });
    }

    /// The whole current hypothesis, for providers that rewrite it.
    pub fn observe_text(&self, text: &str) {
        with_session(self.operation_id, |session| {
            session.heard.clear();
            session.heard.push_str(tail_chars(text, CONTEXT_CHARS * 4));
            evaluate(session, false, self.settle);
        });
    }
}

/// Starts, keeps or cancels the settle timer for the current live tail.
fn evaluate(session: &mut Session, more_words_coming: bool, settle: Duration) {
    let spoken = (!session.fired && !more_words_coming && session.matcher.matches(&session.heard))
        .then(|| {
            session
                .heard
                .trim_end_matches(|ch: char| !ch.is_alphanumeric())
                .to_string()
        });
    if spoken == session.pending {
        return;
    }
    session.pending = spoken;
    session.generation += 1;
    if session.pending.is_some() {
        let (operation_id, generation) = (session.operation_id, session.generation);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(settle).await;
            for _ in 0..STOP_ATTEMPTS {
                if stop_recording(operation_id, generation) {
                    return;
                }
                tokio::time::sleep(STOP_RETRY_DELAY).await;
            }
            // Let the next live update try again.
            with_session(operation_id, |session| {
                if session.generation == generation {
                    session.pending = None;
                }
            });
        });
    }
}

/// Returns false when another attempt may still stop the recording.
fn stop_recording(operation_id: u64, generation: u64) -> bool {
    let Some(Some((app, binding_id))) = with_session(operation_id, |session| {
        (session.generation == generation && !session.fired)
            .then(|| (session.app.clone(), session.binding_id.clone()))
    }) else {
        return true;
    };
    // The guard admits only this recording, and blocks a replacement meanwhile.
    let guard = (!is_held(operation_id))
        .then(|| {
            crate::session_manager::try_begin_operation_control(
                &app,
                Some((&binding_id, operation_id)),
            )
        })
        .flatten();
    let action = crate::actions::transcribe_action_for_binding(&binding_id);
    let (Some(_guard), Some(action)) = (guard, action) else {
        return false;
    };
    with_session(operation_id, |session| session.fired = true);
    log::info!("Spoken end-word: stopping '{binding_id}' (operation {operation_id})");
    action.stop(&app, &binding_id, "spoken_end_word");
    crate::actions::reset_toggle_state(&app, &binding_id);
    true
}

#[cfg(test)]
mod tests {
    use super::{normalize_phrases, Gate, Matcher};

    fn matcher(phrases: &[&str]) -> Matcher {
        Matcher::new(&phrases.iter().map(|p| p.to_string()).collect::<Vec<_>>()).unwrap()
    }

    fn strip<'a>(phrases: &[&str], text: &'a str) -> Option<&'a str> {
        matcher(phrases).strip(text)
    }

    /// Released live text and the flushed remainder for a chunked stream.
    fn stream(phrases: &[&str], chunks: &[&str]) -> String {
        let mut gate = Gate::new(matcher(phrases));
        let mut out: String = chunks.iter().map(|c| gate.push(c, false)).collect();
        out.push_str(&gate.flush(false));
        out
    }

    #[test]
    fn strips_trailing_english_and_punctuation() {
        assert_eq!(
            strip(&["over"], "Please send the report, over."),
            Some("Please send the report")
        );
        assert_eq!(strip(&["over"], "Send it. Over."), Some("Send it."));
        assert_eq!(strip(&["over"], "send it — OVER!  "), Some("send it"));
    }

    #[test]
    fn strips_cyrillic_and_folds_yo() {
        assert_eq!(
            strip(&["отбой"], "Отправь отчёт отбой!"),
            Some("Отправь отчёт")
        );
        assert_eq!(strip(&["все"], "Это всё."), Some("Это"));
    }

    #[test]
    fn strips_cjk_without_spaces() {
        assert_eq!(
            strip(&["完毕"], "请发送报告，完毕。"),
            Some("请发送报告")
        );
        assert_eq!(strip(&["以上"], "報告を送ってください以上"), Some("報告を送ってください"));
    }

    #[test]
    fn matches_multi_word_phrases() {
        let phrases = &["stop recording"];
        assert_eq!(strip(phrases, "Done. Stop, recording."), Some("Done."));
        assert_eq!(strip(phrases, "done stop recording"), Some("done"));
        assert_eq!(strip(phrases, "Please stop. Recording."), None);
        assert_eq!(strip(&["over", "over and out"], "ok over and out"), Some("ok"));
    }

    #[test]
    fn never_matches_inside_words_or_mid_sentence() {
        for text in [
            "moreover",
            "Take cover.",
            "a discovery",
            "pull-over",
            "over there",
            "over's",
            "overs",
        ] {
            assert_eq!(strip(&["over"], text), None, "{text}");
        }
    }

    #[test]
    fn phrase_only_utterance_is_empty() {
        assert_eq!(strip(&["over"], "over."), Some(""));
        assert_eq!(strip(&["отбой"], " Отбой! "), Some(""));
    }

    #[test]
    fn gate_holds_split_and_partial_phrases() {
        assert_eq!(stream(&["over"], &["send it", ",", " o", "ver."]), "send it");
        assert_eq!(
            stream(&["stop recording"], &["done ", "stop", " recording."]),
            "done"
        );
        assert_eq!(stream(&["over"], &["more", "over"]), "moreover");
        assert_eq!(stream(&["over"], &["it is over", " there."]), "it is over there.");
        assert_eq!(
            stream(&["stop recording"], &["please stop", " now"]),
            "please stop now"
        );
    }

    #[test]
    fn gate_holds_the_longest_possible_phrase_across_chunk_boundaries() {
        for (phrases, text) in [
            (&["stop", "please stop recording"][..], "Done, please stop recording."),
            (&["sign-off"][..], "Done, sign-off."),
            (&["that's all"][..], "Done, that’s all."),
        ] {
            for (split, _) in text.char_indices() {
                let (left, right) = text.split_at(split);
                assert_eq!(stream(phrases, &[left, right]), "Done", "{left:?} + {right:?}");
            }
        }
    }

    #[test]
    fn gate_releases_text_once_it_cannot_match() {
        let mut gate = Gate::new(matcher(&["over"]));
        assert_eq!(gate.push("Hello world.", false), "Hello world.");
        assert_eq!(gate.push(" Over", false), "");
        assert_eq!(gate.push(" there", false), " Over there");
        assert_eq!(gate.push(" over", true), " over");
    }

    #[test]
    fn normalizes_phrase_list() {
        assert_eq!(
            normalize_phrases(
                [" over ", "Over.", "", "...", "stop   recording", "отбой"]
                    .map(String::from)
                    .to_vec()
            ),
            ["over", "stop recording", "отбой"]
        );
    }
}
