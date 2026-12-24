use super::{drain_available_samples, Consumer};

/// Keep the beginning of a physical press in the existing two-second SPSC
/// ring. The callback remains wait-free. No resampling, levels, VAD, history
/// or provider callbacks run until the matching recording takes ownership.
#[derive(Default)]
pub(super) struct PreRoll(Option<u64>);

impl PreRoll {
    pub(super) fn pending(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn arm(&mut self, id: u64, fresh_stream: bool, input: &mut Consumer<f32>) {
        // A newly opened device belongs wholly to this press, including
        // callbacks between play() and the consumer's first command.
        if !fresh_stream || self.pending() {
            discard(input);
        }
        self.0 = Some(id);
    }

    pub(super) fn cancel(&mut self, id: u64, input: &mut Consumer<f32>) {
        if self.0 == Some(id) {
            self.0 = None;
            discard(input);
        }
    }

    pub(super) fn start(&mut self, id: Option<u64>, input: &mut Consumer<f32>) -> bool {
        let Some(owner) = self.0.take() else { return false };
        if id != Some(owner) {
            // Tap, CLI, or another recording won. None can inherit this audio.
            discard(input);
            return false;
        }
        true
    }
}

fn discard(input: &mut Consumer<f32>) {
    // Commit one snapshot. Do not chase an actively writing producer.
    drain_available_samples(input, usize::MAX, |_| {});
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{run_consumer, AudioCaptureSource, Cmd, StreamFrameCallback};
    use rtrb::RingBuffer;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    #[test]
    fn cold_press_stays_private_until_start_then_reaches_live_and_local_once() {
        let (mut tx, rx) = RingBuffer::new(32_000);
        for _ in 0..4_800 { tx.push(0.25).unwrap(); }
        let live = Arc::new(Mutex::new(Vec::new()));
        let (done, delivered) = mpsc::channel();
        let callback: StreamFrameCallback = Arc::new({
            let live = live.clone();
            move |samples| {
                let mut live = live.lock().unwrap();
                live.extend(samples);
                if live.len() == 5_280 { done.send(()).unwrap(); }
            }
        });
        let (send, commands) = mpsc::channel();
        send.send(Cmd::ArmPreRoll { id: 8, fresh_stream: true }).unwrap();
        let worker = std::thread::spawn(move || {
            run_consumer(
                16_000, None, rx, commands, None, Arc::new(Mutex::new(Some(callback))), Default::default(),
                AudioCaptureSource::Microphone, Arc::new(Mutex::new(1.0)), Default::default(),
                Default::default(), Default::default(), |_| {},
            );
        });
        let flush = || {
            let (reply_tx, reply) = mpsc::channel();
            send.send(Cmd::Flush { keep_samples: 0, min_samples: 0, reply_tx }).unwrap();
            reply.recv_timeout(Duration::from_secs(2)).unwrap()
        };
        assert!(flush().is_empty());
        assert_eq!(tx.slots(), 32_000 - 4_800);
        assert!(live.lock().unwrap().is_empty());
        for _ in 0..480 { tx.push(0.5).unwrap(); }
        let (ready, first) = mpsc::channel();
        send.send(Cmd::Start(Instant::now(), ready, Some(8), None)).unwrap();
        first.recv_timeout(Duration::from_secs(2)).unwrap();
        delivered.recv_timeout(Duration::from_secs(2)).unwrap();
        let local = flush();
        send.send(Cmd::Shutdown).unwrap();
        worker.join().unwrap();
        let mut expected = vec![0.25; 4_800];
        expected.resize(5_280, 0.5);
        assert_eq!(local, expected);
        assert_eq!(*live.lock().unwrap(), expected);
    }

    #[test]
    fn warm_press_excludes_backlog_and_transfers_once_across_wrap() {
        let (mut tx, mut rx) = RingBuffer::new(4);
        let mut roll = PreRoll::default();
        for _ in 0..3 { tx.push(-1.0).unwrap(); }
        roll.arm(11, false, &mut rx);
        for i in 1..=4 { tx.push(i as f32).unwrap(); }
        assert!(tx.push(5.0).is_err());
        assert!(roll.start(Some(11), &mut rx));
        assert!(!roll.start(Some(11), &mut rx));
        let mut out = Vec::new();
        drain_available_samples(&mut rx, usize::MAX, |data| out.extend_from_slice(data));
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn tap_cancel_and_competing_starts_discard_only_their_own_audio() {
        let (mut tx, mut rx) = RingBuffer::new(8);
        let mut roll = PreRoll::default();
        for start in [None, Some(99)] {
            roll.arm(1, false, &mut rx);
            tx.push(1.0).unwrap();
            assert!(!roll.start(start, &mut rx));
            assert!(rx.is_empty());
        }
        roll.arm(2, false, &mut rx);
        tx.push(2.0).unwrap();
        roll.cancel(2, &mut rx);
        assert!(!roll.pending());
        assert!(rx.is_empty());
        roll.arm(3, false, &mut rx);
        tx.push(3.0).unwrap();
        roll.arm(4, false, &mut rx);
        tx.push(4.0).unwrap();
        roll.cancel(3, &mut rx);
        assert!(roll.start(Some(4), &mut rx));
        assert_eq!(rx.pop(), Ok(4.0));
        assert!(rx.is_empty());
    }
}
