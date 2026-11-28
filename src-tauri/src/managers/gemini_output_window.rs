use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How long past the deadline delivery may wait for words Gemini has shown but not stabilized.
pub(crate) const PENDING_WORDS_GRACE: Duration = Duration::from_millis(3_000);

#[derive(Default)]
struct WindowState {
    deadline: Option<Instant>,
    held_separator: String,
    words_pending: bool,
    unfinalized_interim: String,
    late_chunks: String,
}

impl WindowState {
    fn closes_at(&self) -> Option<Instant> {
        self.deadline.map(|deadline| match self.words_pending {
            true => deadline + PENDING_WORDS_GRACE,
            false => deadline,
        })
    }
}

/// One recording's delivery deadline; never shared with its successor.
#[derive(Default)]
pub(crate) struct GeminiOutputWindow {
    state: Mutex<WindowState>,
    cancelled: AtomicBool,
    settled: Notify,
}

impl GeminiOutputWindow {
    /// Also invalidates queued chunks when Clear restarts the same recording.
    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.settled.notify_one();
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn finish_at(&self, deadline: Instant) {
        self.state.lock().unwrap().deadline = Some(deadline);
    }

    /// Gemini stabilizes the last words only after Stop, often after a slow network
    /// round trip. While shown words are unstable, delivery stays open past the deadline.
    pub(crate) fn set_words_pending(&self, pending: bool) {
        self.state.lock().unwrap().words_pending = pending;
        if !pending {
            self.settled.notify_one();
        }
    }

    /// Google Direct interim words of the current segment that no final fragment confirmed yet.
    pub(crate) fn set_unfinalized_interim(&self, text: &str) {
        let mut state = self.state.lock().unwrap();
        state.unfinalized_interim.clear();
        state.unfinalized_interim.push_str(text);
    }

    pub(crate) fn unfinalized_interim(&self) -> String {
        self.state.lock().unwrap().unfinalized_interim.clone()
    }

    /// Text the provider produced that direct output never received: chunks that arrived
    /// after the window closed, then the cut-off interim, behind any held separator.
    pub(crate) fn take_undelivered_tail(&self) -> String {
        let mut state = self.state.lock().unwrap();
        let late = std::mem::take(&mut state.late_chunks);
        let interim = std::mem::take(&mut state.unfinalized_interim);
        if late.trim().is_empty() && interim.is_empty() {
            return String::new();
        }
        let mut tail = std::mem::take(&mut state.held_separator);
        tail.push_str(&late);
        if !interim.is_empty()
            && tail.chars().last().is_some_and(|ch| !ch.is_whitespace())
            && interim.chars().next().is_some_and(|ch| !ch.is_whitespace())
        {
            tail.push(' ');
        }
        tail.push_str(&interim);
        tail
    }

    pub(crate) fn closes_at(&self) -> Option<Instant> {
        self.state.lock().unwrap().closes_at()
    }

    pub(crate) async fn settled(&self) {
        self.settled.notified().await;
    }

    pub(crate) fn allows_delivery(&self) -> bool {
        self.allows_delivery_at(Instant::now())
    }

    fn allows_delivery_at(&self, now: Instant) -> bool {
        !self.is_cancelled() && self.closes_at().is_none_or(|closes_at| now < closes_at)
    }

    pub(crate) fn accept_chunk(&self, chunk: String) -> String {
        self.accept_chunk_at(chunk, Instant::now())
    }

    fn accept_chunk_at(&self, chunk: String, now: Instant) -> String {
        let mut state = self.state.lock().unwrap();
        if self.is_cancelled() { return String::new(); }
        let Some(closes_at) = state.closes_at() else { return chunk; };
        if now >= closes_at {
            state.late_chunks.push_str(&chunk);
            return String::new();
        }
        // During the grace period, attach separators to the next real chunk.
        // Never send an isolated segment-completion space to a new selection.
        if chunk.trim().is_empty() {
            state.held_separator.push_str(&chunk);
            return String::new();
        }
        let mut pending = std::mem::take(&mut state.held_separator);
        pending.push_str(&chunk);
        pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn disabled_option_preserves_recording_chunks() {
        let window = GeminiOutputWindow::default();
        assert_eq!(window.accept_chunk("Sentence.".into()), "Sentence.");
        assert_eq!(window.accept_chunk(" ".into()), " ");
        assert!(window.allows_delivery());
    }

    #[test]
    fn grace_period_attaches_separator_to_next_words() {
        let window = GeminiOutputWindow::default();
        let now = Instant::now();
        window.finish_at(now + Duration::from_millis(500));
        assert_eq!(window.accept_chunk_at(" ".into(), now), "");
        assert_eq!(window.accept_chunk_at("Next sentence.".into(), now), " Next sentence.");
        assert_eq!(window.accept_chunk_at(" ".into(), now), "");
    }

    #[test]
    fn deadline_blocks_late_text_and_segment_space() {
        let window = GeminiOutputWindow::default();
        let deadline = Instant::now();
        window.finish_at(deadline);
        assert_eq!(window.accept_chunk_at(" ".into(), deadline), "");
        assert_eq!(window.accept_chunk_at("Late words".into(), deadline), "");
        assert!(!window.allows_delivery_at(deadline));
    }

    #[test]
    fn chunk_queued_before_deadline_cannot_deliver_after_it() {
        let window = GeminiOutputWindow::default();
        let now = Instant::now();
        let deadline = now + Duration::from_millis(500);
        window.finish_at(deadline);
        assert_eq!(window.accept_chunk_at("Words".into(), now), "Words");
        assert!(!window.allows_delivery_at(deadline + Duration::from_millis(1)));
    }

    #[test]
    fn new_recording_does_not_inherit_pending_space() {
        let old = GeminiOutputWindow::default();
        let now = Instant::now();
        old.finish_at(now + Duration::from_secs(1));
        assert_eq!(old.accept_chunk_at(" ".into(), now), "");
        let new = GeminiOutputWindow::default();
        assert_eq!(new.accept_chunk("New field".into()), "New field");
    }

    #[test]
    fn grace_period_keeps_unicode_separators_and_consumes_them_only_once() {
        let window = GeminiOutputWindow::default();
        let now = Instant::now();
        window.finish_at(now + Duration::from_secs(1));
        assert_eq!(window.accept_chunk_at("\t".into(), now), "");
        assert_eq!(window.accept_chunk_at("\u{2003}\n".into(), now), "");
        assert_eq!(window.accept_chunk_at("Привет!".into(), now), "\t\u{2003}\nПривет!");
        assert_eq!(window.accept_chunk_at("Next".into(), now), "Next");
    }

    #[test]
    fn last_nanosecond_is_deliverable_but_exact_cutoff_and_later_are_blocked() {
        let window = GeminiOutputWindow::default();
        let deadline = Instant::now() + Duration::from_secs(1);
        window.finish_at(deadline);
        let before = deadline - Duration::from_nanos(1);
        assert!(window.allows_delivery_at(before));
        assert_eq!(window.accept_chunk_at("last accepted".into(), before), "last accepted");
        for late in [deadline, deadline + Duration::from_secs(1)] {
            assert!(!window.allows_delivery_at(late));
            assert_eq!(window.accept_chunk_at("late revision".into(), late), "");
            assert_eq!(window.accept_chunk_at(" ".into(), late), "");
        }
    }

    #[test]
    fn buffered_separator_dies_with_old_window_after_cutoff() {
        let old = GeminiOutputWindow::default();
        let new = GeminiOutputWindow::default();
        let now = Instant::now();
        let deadline = now + Duration::from_millis(500);
        old.finish_at(deadline);
        assert_eq!(old.accept_chunk_at(" ".into(), now), "");
        assert_eq!(old.accept_chunk_at("late text".into(), deadline), "");
        assert_eq!(new.accept_chunk_at("new target".into(), deadline), "new target");
        assert_eq!(old.accept_chunk_at("still late".into(), deadline + Duration::from_secs(10)), "");
    }

    #[test]
    fn pending_words_keep_delivery_open_past_deadline_until_they_settle() {
        let window = GeminiOutputWindow::default();
        let deadline = Instant::now();
        window.finish_at(deadline);
        window.set_words_pending(true);
        let late = deadline + Duration::from_secs(1);
        assert!(window.allows_delivery_at(late));
        assert_eq!(window.accept_chunk_at(" ".into(), late), "");
        assert_eq!(window.accept_chunk_at("late tail".into(), late), " late tail");
        window.set_words_pending(false);
        assert_eq!(window.closes_at(), Some(deadline));
        assert!(!window.allows_delivery_at(late));
        assert_eq!(window.accept_chunk_at(" ".into(), late), "");
    }

    #[test]
    fn pending_words_wait_is_bounded_by_the_grace() {
        let window = GeminiOutputWindow::default();
        window.set_words_pending(true);
        assert_eq!(window.closes_at(), None);
        let deadline = Instant::now();
        window.finish_at(deadline);
        let cap = deadline + PENDING_WORDS_GRACE;
        assert_eq!(window.closes_at(), Some(cap));
        assert!(window.allows_delivery_at(cap - Duration::from_nanos(1)));
        assert!(!window.allows_delivery_at(cap));
        assert_eq!(window.accept_chunk_at("too late".into(), cap), "");
    }

    #[test]
    fn punctuation_is_real_output_and_receives_held_separator_during_grace() {
        let window = GeminiOutputWindow::default();
        let now = Instant::now();
        window.finish_at(now + Duration::from_secs(1));
        assert_eq!(window.accept_chunk_at(" ".into(), now), "");
        assert_eq!(window.accept_chunk_at("…".into(), now), " …");
        assert_eq!(window.accept_chunk_at(String::new(), now), "");
        assert_eq!(window.accept_chunk_at("!".into(), now), "!");
    }

    #[test]
    fn cancelled_transport_stays_closed_without_affecting_its_replacement() {
        let old = GeminiOutputWindow::default();
        assert!(old.allows_delivery());
        old.cancel();
        // A late words_pending/setup event cannot reopen an invalidated lease.
        old.set_words_pending(true);
        old.finish_at(Instant::now() + Duration::from_secs(60));
        assert!(!old.allows_delivery());
        assert_eq!(old.accept_chunk("old words".into()), "");
        assert_eq!(old.accept_chunk(" ".into()), "");
        let replacement = GeminiOutputWindow::default();
        assert!(replacement.allows_delivery());
        assert_eq!(replacement.accept_chunk("new words".into()), "new words");
    }

}
