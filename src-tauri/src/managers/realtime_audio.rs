use tokio::sync::mpsc::{error::TrySendError, Sender};

/// Keep startup frames and their destination under the same manager lock.
/// A producer must either join the pending batch or follow the complete batch
/// into the channel. It must never append to a batch that was already drained.
pub(super) struct RealtimeAudio<T> {
    pub active: Option<T>,
    pending: Vec<Vec<u8>>,
}

impl<T> RealtimeAudio<T> {
    pub fn new() -> Self {
        Self { active: None, pending: Vec::new() }
    }

    pub fn push(
        &mut self,
        frame: Vec<u8>,
        capacity: usize,
        sender: impl FnOnce(&T) -> &Sender<Vec<u8>>,
    ) -> Result<(), TrySendError<Vec<u8>>> {
        if let Some(active) = &self.active {
            return sender(active).try_send(frame);
        }
        if self.pending.len() >= capacity {
            return Err(TrySendError::Full(frame));
        }
        self.pending.push(frame);
        Ok(())
    }

    pub fn publish(&mut self, session: T, tx: &Sender<Vec<u8>>) {
        for frame in self.pending.drain(..) {
            if tx.try_send(frame).is_err() { break; }
        }
        self.active = Some(session);
    }

    pub fn take(&mut self) -> Option<T> {
        self.pending.clear();
        self.active.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    #[test]
    fn startup_audio_precedes_active_frames_and_is_never_replayed() {
        let mut audio = RealtimeAudio::new();
        let (tx, mut rx) = mpsc::channel(3);
        audio.push(vec![1], 3, |s| s).unwrap();
        audio.push(vec![2], 3, |s| s).unwrap();
        audio.publish(tx.clone(), &tx);
        audio.push(vec![3], 3, |s| s).unwrap();
        for frame in 1..=3 { assert_eq!(rx.try_recv().unwrap(), [frame]); }
        audio.take();
        audio.push(vec![4], 3, |s| s).unwrap();
        audio.take();
        audio.publish(tx.clone(), &tx);
        audio.push(vec![5], 3, |s| s).unwrap();
        assert_eq!(rx.try_recv().unwrap(), [5]);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn full_pending_queue_keeps_the_beginning_and_fits_the_channel() {
        let mut audio = RealtimeAudio::new();
        let (tx, mut rx) = mpsc::channel(1);
        audio.push(vec![1], 1, |s| s).unwrap();
        assert!(matches!(audio.push(vec![2], 1, |s| s), Err(TrySendError::Full(_))));
        audio.publish(tx.clone(), &tx);
        assert_eq!(rx.try_recv().unwrap(), [1]);
    }
}
