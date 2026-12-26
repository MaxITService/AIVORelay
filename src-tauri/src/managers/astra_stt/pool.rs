//! Recording-scoped Astra facade over shared Codex leases.
use anyhow::{anyhow, Result};
use std::future::Future;
use tokio_util::sync::CancellationToken;

use crate::managers::stt_audio::AudioClip;
use crate::managers::subscription_cli::pool::{self, Owner, SessionSpec, StartReason, Trigger, WarmKey};
use crate::settings::{AppSettings, CliKind, TranscriptionProvider};
pub(crate) use crate::managers::subscription_cli::pool::{
    invalidate_codex_path, shutdown_all as shutdown_codex, ProcessMode,
};

tokio::task_local! {
    /// Recording whose transcription is running in the current task.
    static DICTATION_RECORDING: u64;
}

pub(crate) fn configure_codex_process(settings: &AppSettings, trigger: Trigger) {
    pool::configure_astra(
        super::codex_process_mode(settings),
        super::codex_selected_for_idle(settings),
        super::primary_cooldown_until_ms(settings),
        trigger,
    );
}

fn key(recording_id: u64) -> WarmKey {
    WarmKey { owner: Owner::Astra, recording_id }
}

fn spec(prompt: String) -> SessionSpec {
    SessionSpec::new(CliKind::Codex, crate::url_security::ASTRA_MODEL.into(), prompt)
}

pub(crate) fn begin_dictation_warmup(
    recording_id: u64,
    profile: Option<String>,
    settings: &AppSettings,
    prompt: String,
) {
    if settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
        && super::is_codex_route(&settings.remote_stt)
    {
        pool::begin(key(recording_id), spec(prompt), StartReason {
            owner: Owner::Astra, trigger: Trigger::Dictation, profile,
        });
    }
}

/// Also releases the Gemini speech-to-text worker of the same recording.
pub(crate) fn release_dictation_warmup(recording_id: u64) {
    super::live_upload::release(recording_id);
    pool::release_unclaimed(key(recording_id));
    pool::release_unclaimed(WarmKey { owner: Owner::GeminiStt, recording_id });
}

pub(crate) fn cancel_dictation_warmups() {
    super::live_upload::cancel();
    pool::cancel_pending(Owner::Astra);
    pool::cancel_pending(Owner::GeminiStt);
}

/// Runs a dictation transcription with its recording id available to the
/// Codex route, then releases that recording's warm thread if still unclaimed.
pub(crate) async fn with_dictation_recording<F: Future>(recording_id: u64, fut: F) -> F::Output {
    let out = DICTATION_RECORDING.scope(recording_id, fut).await;
    release_dictation_warmup(recording_id);
    out
}

pub(crate) fn current_recording() -> Option<u64> {
    DICTATION_RECORDING.try_with(|id| *id).ok()
}

/// Transcribes on the recording's warm thread, or on a session prepared now.
/// Runs on the app runtime that owns the child pipes; dropping the returned
/// future (timeout, cancel) aborts the task, which kills the process.
pub(super) async fn transcribe_dictation(
    recording_id: u64,
    clip: AudioClip,
    prompt: String,
    effort: &'static str,
    fast: bool,
    fallback_ready: bool,
) -> Result<String> {
    let task = tauri::async_runtime::spawn(run_dictation(
        recording_id,
        clip,
        prompt,
        effort,
        fast,
        fallback_ready,
    ));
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
    clip: AudioClip,
    prompt: String,
    effort: &'static str,
    fast: bool,
    fallback_ready: bool,
) -> Result<String> {
    let reason = StartReason { owner: Owner::Astra, trigger: Trigger::OnDemand, profile: None };
    let mut lease = pool::acquire(Some(key(recording_id)), spec(prompt), reason, CancellationToken::new()).await?;
    let (session, thread_id) = lease.audio()?;
    let path = session.attach_audio(&clip)?;
    let text = session.run_turn(thread_id, &path, effort, fast, fallback_ready).await?;
    session.release_audio();
    tauri::async_runtime::spawn(pool::recycle(lease));
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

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
