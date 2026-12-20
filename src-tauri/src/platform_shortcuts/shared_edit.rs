use super::{Command, Coordinator};
use std::collections::HashMap;
use std::sync::{mpsc::Sender, Mutex};
use std::time::Instant;

/// Short critical sections only. Never hold this mutex while reading settings,
/// waiting for the session, registering shortcuts or running an action.
#[derive(Default)]
pub(super) struct Gate {
    starting: Option<String>,
    invalidations: HashMap<String, usize>,
    last_edit: Option<Instant>,
}

impl Gate {
    fn invalidate(&mut self, affected: &[String]) -> bool {
        if self.starting.as_ref().is_some_and(|id| affected.contains(id)) { return false; }
        for id in affected {
            *self.invalidations.entry(id.clone()).or_default() += 1;
        }
        true
    }

    pub(super) fn drained(&mut self, affected: &[String], finished: Instant) {
        self.last_edit = Some(self.last_edit.map_or(finished, |last| last.max(finished)));
        for id in affected {
            if let Some(count) = self.invalidations.get_mut(id) {
                *count -= 1;
                if *count == 0 { self.invalidations.remove(id); }
            }
        }
    }

    pub(super) fn blocked(&self, binding: &str) -> bool {
        self.invalidations.contains_key(binding)
    }

    // A producer can read the old settings and enqueue after the marker.
    // Only a new gesture needs a fresh settings snapshot. Never drop the
    // release or X11 repeat of another pair that is already being tracked.
    pub(super) fn accepts_down(&self, binding: &str, received: Instant) -> bool {
        !self.blocked(binding) && self.last_edit.is_none_or(|last| received > last)
    }
}

/// Delay the queue marker until the registration/settings transaction has
/// finished (including rollback). A timer may fire before that marker, so
/// admission closes synchronously and stays closed until the marker drains.
pub(crate) struct Edit {
    sender: Sender<Command>,
    affected: Vec<String>,
}

impl Drop for Edit {
    fn drop(&mut self) {
        let _ = self.sender.send(Command::Invalidate(std::mem::take(&mut self.affected), Instant::now()));
    }
}

pub(super) struct Start<'a>(&'a Mutex<Gate>);

impl Drop for Start<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).starting = None;
    }
}

impl Coordinator {
    pub(super) fn edit(&self, affected: Vec<String>) -> Option<Edit> {
        if !self.gate.lock().unwrap_or_else(|e| e.into_inner()).invalidate(&affected) {
            return None;
        }
        Some(Edit { sender: self.sender.clone(), affected })
    }

    pub(super) fn claim(&self, binding: &str) -> Option<Start<'_>> {
        let mut gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        if gate.blocked(binding) || gate.starting.is_some() { return None; }
        gate.starting = Some(binding.to_string());
        Some(Start(&self.gate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn edit_and_queue_marker_both_block_stale_timers_and_remembered_starts() {
        let (tx, rx) = mpsc::channel();
        let coordinator = Coordinator { sender: tx, gate: Mutex::default() };
        let ids = vec!["hold".into(), "tap".into()];
        let edit = coordinator.edit(ids.clone()).unwrap();
        assert!(coordinator.claim("hold").is_none());
        assert!(coordinator.claim("tap").is_none());
        assert!(coordinator.claim("unrelated").is_some());
        assert!(rx.try_recv().is_err());
        drop(edit);
        assert!(coordinator.claim("hold").is_none());
        let second = coordinator.edit(ids).unwrap();
        let Command::Invalidate(first, at) = rx.try_recv().unwrap() else { panic!() };
        coordinator.gate.lock().unwrap().drained(&first, at);
        assert!(coordinator.claim("tap").is_none());
        drop(second);
        let Command::Invalidate(second, end) = rx.try_recv().unwrap() else { panic!() };
        coordinator.gate.lock().unwrap().drained(&second, end);
        assert!(!coordinator.gate.lock().unwrap().accepts_down("hold", at));
        assert!(coordinator.gate.lock().unwrap().accepts_down("hold", end + std::time::Duration::from_millis(1)));
        let starting = coordinator.claim("hold").unwrap();
        assert!(coordinator.edit(second.clone()).is_none());
        drop(starting);
        assert!(coordinator.edit(second).is_some());
    }
}
