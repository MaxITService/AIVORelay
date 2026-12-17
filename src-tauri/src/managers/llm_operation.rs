//! LLM Operation Tracker
//!
//! Provides cancellation tracking for LLM requests (AI Replace, etc.)
//! Similar pattern to RemoteSttManager's operation tracking.

use std::sync::atomic::{AtomicU64, Ordering};

use tokio_util::sync::CancellationToken;

/// Tracks LLM operations and allows cancellation.
/// When cancel() is called, all operations started before that point are marked as cancelled.
pub struct LlmOperationTracker {
    /// Monotonically increasing operation ID
    current_operation_id: AtomicU64,
    epoch: std::sync::Mutex<CancellationToken>,
    /// Operations with ID less than this value are considered cancelled
    cancelled_before_id: AtomicU64,
}

impl LlmOperationTracker {
    pub fn new() -> Self {
        Self {
            epoch: Default::default(),
            current_operation_id: AtomicU64::new(0),
            cancelled_before_id: AtomicU64::new(0),
        }
    }

    /// Returns a new operation ID for tracking cancellation.
    pub fn start_operation(&self) -> u64 {
        self.current_operation_id.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn token_for(&self, id: u64) -> CancellationToken {
        let epoch = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        let token = epoch.child_token();
        if self.is_cancelled(id) { token.cancel(); }
        token
    }

    /// Marks all operations started before now as cancelled.
    pub fn cancel(&self) {
        let mut epoch = self.epoch.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.current_operation_id.load(Ordering::SeqCst);
        self.cancelled_before_id
            .store(current + 1, Ordering::SeqCst);
        let old = std::mem::take(&mut *epoch);
        drop(epoch);
        old.cancel();
        log::info!(
            "LlmOperationTracker: cancelled all operations up to id {}",
            current + 1
        );
    }

    /// Returns true if the given operation ID has been cancelled.
    pub fn is_cancelled(&self, operation_id: u64) -> bool {
        operation_id < self.cancelled_before_id.load(Ordering::SeqCst)
    }
}

impl Default for LlmOperationTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[test]
fn cancellation_covers_existing_and_late_tokens_only_in_old_epoch() {
    let tracker = LlmOperationTracker::new();
    let id = tracker.start_operation();
    let token = tracker.token_for(id);
    tracker.cancel();
    assert!(token.is_cancelled());
    assert!(tracker.token_for(id).is_cancelled());
    assert!(!tracker.token_for(tracker.start_operation()).is_cancelled());
}
