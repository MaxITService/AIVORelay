//! Warm Codex app-server sessions for dictation.
//!
//! When a dictation recording starts on the Codex route, the app-server is
//! spawned (or the idle one is reused), initialized and given a fresh ephemeral
//! thread with the recording's prompt while the user is still speaking. Audio is
//! sent with `turn/start` only after release. A warm thread belongs to exactly
//! one recording and one prompt; anything else falls back to on-demand setup.
//!
//! With keep-alive enabled, one initialized app-server without any thread is
//! kept idle between dictations. Threads are never reused: after each turn the
//! thread is unsubscribed and only the process goes back to idle.

use anyhow::{anyhow, Result};
use once_cell::sync::Lazy;
use std::future::Future;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::codex::{check_login_with, codex_path, Session};

/// Warm-ups for at most this many recordings are kept; older ones are dropped.
const MAX_PENDING: usize = 2;
/// Upper bound for login check + spawn + initialize + thread/start.
const WARMUP_TIMEOUT: Duration = Duration::from_secs(60);
/// A warm thread nobody claimed is released after this long (longest
/// recording plus processing allowance).
const UNCLAIMED_TTL: Duration = Duration::from_secs(12 * 60);

tokio::task_local! {
    /// Recording whose transcription is running in the current task.
    static DICTATION_RECORDING: u64;
}

struct WarmThread {
    session: Session,
    thread_id: String,
}

/// A warm-up started for one recording. Dropping it cancels the warm-up, and a
/// finished but unclaimed warm thread is dropped (its process is killed) with it.
struct Pending {
    recording_id: u64,
    prompt: String,
    cancel: CancellationToken,
    result: Option<oneshot::Receiver<Result<WarmThread>>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
struct Pool {
    keep_alive: bool,
    shut_down: bool,
    /// Last login check failed: no idle refills until a check succeeds again.
    signed_out: bool,
    idle: Option<Session>,
    /// Idle refill in progress: generation and its cancellation.
    idle_warming: Option<(u64, CancellationToken)>,
    next_generation: u64,
    /// Finished dictation sessions still releasing their thread.
    recycling: usize,
    pending: Vec<Pending>,
}

static POOL: Lazy<Mutex<Pool>> = Lazy::new(|| Mutex::new(Pool::default()));

/// The lock is never held across an await or a blocking wait.
fn pool() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Enables or disables the always-on idle app-server. Never touches dictations
/// in progress or their warm threads.
pub(crate) fn set_codex_keep_alive(enabled: bool) {
    let released = {
        let mut p = pool();
        p.keep_alive = enabled;
        if enabled {
            p.signed_out = false;
            None
        } else {
            if let Some((_, token)) = p.idle_warming.take() {
                token.cancel();
            }
            p.idle.take()
        }
    };
    drop(released);
    if enabled {
        schedule_idle_refill();
    }
}

/// Stops every owned app-server at app exit. Later warm-ups are refused.
pub(crate) fn shutdown_codex() {
    let (pending, idle) = {
        let mut p = pool();
        p.shut_down = true;
        p.keep_alive = false;
        if let Some((_, token)) = p.idle_warming.take() {
            token.cancel();
        }
        (std::mem::take(&mut p.pending), p.idle.take())
    };
    drop(pending);
    if let Some(session) = idle {
        session.kill_now();
    }
}

/// Starts preparing a warm thread for `recording_id`. Returns immediately.
pub(crate) fn begin_dictation_warmup(
    recording_id: u64,
    settings: &crate::settings::RemoteSttSettings,
    prompt: String,
) {
    if !super::is_codex_route(settings) {
        return;
    }
    let cancel = CancellationToken::new();
    let (tx, rx) = oneshot::channel();
    let (evicted, idle) = {
        let mut p = pool();
        if p.shut_down {
            return;
        }
        let mut evicted = Vec::new();
        if let Some(index) = p.pending.iter().position(|w| w.recording_id == recording_id) {
            evicted.push(p.pending.remove(index));
        }
        while p.pending.len() >= MAX_PENDING {
            evicted.push(p.pending.remove(0));
        }
        p.pending.push(Pending {
            recording_id,
            prompt: prompt.clone(),
            cancel: cancel.clone(),
            result: Some(rx),
        });
        (evicted, p.idle.take())
    };
    drop(evicted);

    let token = cancel.clone();
    tauri::async_runtime::spawn(async move {
        let warm = tokio::select! {
            _ = token.cancelled() => return,
            warm = tokio::time::timeout(WARMUP_TIMEOUT, prepare(idle, &prompt)) => warm
                .unwrap_or_else(|_| Err(anyhow!("Codex warm-up timed out"))),
        };
        // A dropped receiver drops the session, which kills its process.
        let _ = tx.send(warm);
    });
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = tokio::time::sleep(UNCLAIMED_TTL) => release_dictation_warmup(recording_id),
        }
    });
}

/// Drops the unclaimed warm thread of `recording_id`, if any.
pub(crate) fn release_dictation_warmup(recording_id: u64) {
    let released = {
        let mut p = pool();
        p.pending
            .iter()
            .position(|w| w.recording_id == recording_id)
            .map(|index| p.pending.remove(index))
    };
    drop(released);
    schedule_idle_refill();
}

/// Drops every unclaimed warm thread (user cancelled the operation).
pub(crate) fn cancel_dictation_warmups() {
    let released = std::mem::take(&mut pool().pending);
    drop(released);
    schedule_idle_refill();
}

/// Runs a dictation transcription with its recording id available to the
/// Codex route, then releases that recording's warm thread if still unclaimed.
pub(crate) async fn with_dictation_recording<F: Future>(recording_id: u64, fut: F) -> F::Output {
    let out = DICTATION_RECORDING.scope(recording_id, fut).await;
    release_dictation_warmup(recording_id);
    out
}

pub(super) fn current_recording() -> Option<u64> {
    DICTATION_RECORDING.try_with(|id| *id).ok()
}

/// Transcribes on the recording's warm thread, or on a session prepared now.
/// Runs on the app runtime that owns the child pipes; dropping the returned
/// future (timeout, cancel) aborts the task, which kills the process.
pub(super) async fn transcribe_dictation(
    recording_id: u64,
    wav: Vec<u8>,
    prompt: String,
    effort: &'static str,
    fast: bool,
) -> Result<String> {
    let task = tauri::async_runtime::spawn(run_dictation(recording_id, wav, prompt, effort, fast));
    let _abort = AbortOnDrop(task.inner().abort_handle());
    task.await
        .map_err(|_| anyhow!("Codex transcription task stopped"))?
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run_dictation(
    recording_id: u64,
    wav: Vec<u8>,
    prompt: String,
    effort: &'static str,
    fast: bool,
) -> Result<String> {
    let warm = match claim(recording_id, &prompt) {
        Some(mut pending) => match pending.result.take() {
            // `pending` stays alive while awaiting so the warm-up is not cancelled.
            Some(rx) => rx.await.ok().and_then(Result::ok),
            None => None,
        },
        None => None,
    };
    let warm = warm.and_then(|mut w| if w.session.is_alive() { Some(w) } else { None });
    let WarmThread {
        mut session,
        thread_id,
    } = match warm {
        Some(warm) => warm,
        None => {
            let idle = pool().idle.take();
            prepare(idle, &prompt).await?
        }
    };

    // Nothing below is retried: once turn/start is sent, an error is final.
    let result = async {
        let audio_path = session.attach_audio(&wav)?;
        session.run_turn(&thread_id, &audio_path, effort, fast).await
    }
    .await;
    match result {
        Ok(text) => {
            session.release_audio();
            pool().recycling += 1;
            tauri::async_runtime::spawn(recycle(session, thread_id));
            Ok(text)
        }
        Err(error) => {
            session.shutdown().await;
            Err(error)
        }
    }
}

/// Takes the warm-up of `recording_id`; one prepared for another prompt is dropped.
fn claim(recording_id: u64, prompt: &str) -> Option<Pending> {
    let pending = {
        let mut p = pool();
        let index = p.pending.iter().position(|w| w.recording_id == recording_id)?;
        p.pending.remove(index)
    };
    prompt_matches(&pending.prompt, prompt).then_some(pending)
}

fn prompt_matches(warm_prompt: &str, prompt: &str) -> bool {
    warm_prompt == prompt
}

/// Login check, then the idle process (if alive) or a new one, then a new thread.
async fn prepare(idle: Option<Session>, prompt: &str) -> Result<WarmThread> {
    let exe = codex_path()?;
    let login = check_login_with(&exe).await;
    pool().signed_out = login.is_err();
    login?;
    let idle = idle.and_then(|mut s| if s.is_alive() { Some(s) } else { None });
    let mut session = match idle {
        Some(session) => session,
        None => Session::start(&exe).await?,
    };
    let thread_id = session.start_thread(prompt).await?;
    Ok(WarmThread { session, thread_id })
}

/// Releases the finished thread; the process goes back to idle only when
/// keep-alive wants it, otherwise it is stopped right away.
async fn recycle(mut session: Session, thread_id: String) {
    let healthy = wants_idle()
        && session.unsubscribe(&thread_id).await.is_ok()
        && session.is_alive();
    let rejected = {
        let mut p = pool();
        p.recycling = p.recycling.saturating_sub(1);
        if healthy && accepts_idle(&p) {
            if let Some((_, token)) = p.idle_warming.take() {
                token.cancel();
            }
            p.idle = Some(session);
            None
        } else {
            Some(session)
        }
    };
    if let Some(session) = rejected {
        session.shutdown().await;
        schedule_idle_refill();
    }
}

fn wants_idle() -> bool {
    let p = pool();
    p.keep_alive && !p.shut_down && !p.signed_out
}

fn accepts_idle(p: &Pool) -> bool {
    p.keep_alive && !p.shut_down && !p.signed_out && p.idle.is_none()
}

/// Starts one idle app-server when keep-alive wants one and none exists or is
/// on its way. A failed start is not retried until the next dictation ends.
fn schedule_idle_refill() {
    let (generation, token) = {
        let mut p = pool();
        if !accepts_idle(&p) || p.idle_warming.is_some() || p.recycling > 0 {
            return;
        }
        p.next_generation += 1;
        let token = CancellationToken::new();
        p.idle_warming = Some((p.next_generation, token.clone()));
        (p.next_generation, token)
    };
    tauri::async_runtime::spawn(async move {
        let started = tokio::select! {
            _ = token.cancelled() => None,
            started = tokio::time::timeout(WARMUP_TIMEOUT, start_idle()) => started.ok().flatten(),
        };
        let rejected = {
            let mut p = pool();
            let current = p.idle_warming.as_ref().is_some_and(|(g, _)| *g == generation);
            if current {
                p.idle_warming = None;
            }
            match started {
                Some(session) if current && accepts_idle(&p) => {
                    p.idle = Some(session);
                    None
                }
                other => other,
            }
        };
        if let Some(session) = rejected {
            session.shutdown().await;
        }
    });
}

async fn start_idle() -> Option<Session> {
    let exe = codex_path().ok()?;
    if check_login_with(&exe).await.is_err() {
        pool().signed_out = true;
        return None;
    }
    Session::start(&exe).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_thread_is_used_only_for_the_same_prompt() {
        assert!(prompt_matches("Transcribe.", "Transcribe."));
        assert!(!prompt_matches("Transcribe.", "Transcribe. "));
        assert!(!prompt_matches("Profile prompt", "Global prompt"));
    }

    #[test]
    fn idle_is_accepted_only_when_keep_alive_wants_one() {
        let mut p = Pool::default();
        assert!(!accepts_idle(&p));
        p.keep_alive = true;
        assert!(accepts_idle(&p));
        p.signed_out = true;
        assert!(!accepts_idle(&p));
        p.signed_out = false;
        p.shut_down = true;
        assert!(!accepts_idle(&p));
    }

    #[test]
    fn dropping_a_pending_warmup_cancels_it() {
        let cancel = CancellationToken::new();
        drop(Pending {
            recording_id: 7,
            prompt: String::new(),
            cancel: cancel.clone(),
            result: None,
        });
        assert!(cancel.is_cancelled());
    }

    #[tokio::test]
    async fn recording_id_is_visible_only_inside_the_dictation_scope() {
        assert_eq!(current_recording(), None);
        let seen = DICTATION_RECORDING
            .scope(42, async { current_recording() })
            .await;
        assert_eq!(seen, Some(42));
        assert_eq!(current_recording(), None);
    }
}
