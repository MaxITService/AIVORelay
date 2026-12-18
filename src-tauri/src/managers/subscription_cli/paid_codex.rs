// Run alone in a fresh test process. Uses the installed CLI and subscription.
use super::*;

#[tokio::test]
#[ignore = "Two paid Codex turns using the local ChatGPT login"]
async fn codex_text_live() {
    super::super::require_live_test("managers::subscription_cli::pool::paid_codex::codex_text_live");
    let kind = CliKind::Codex;
    super::super::status::live_preflight(kind).await.expect("native CLI and subscription login");
    let owner = Owner::PostProcess;
    let model = "gpt-6-luna";
    let mode = ProcessMode::IdleTimeout(Duration::from_secs(60));
    configure(kind, owner, mode, true, Trigger::SettingsChange);
    let mut previous = None;
    for (recording, input) in [(1, "red pear"), (2, "green fig")] {
        let start = Instant::now();
        let spec = SessionSpec::text(kind, model.into(),
            Some("Uppercase the supplied text. Return only the result.".into()), false);
        let reason = || StartReason { owner, trigger: Trigger::Dictation, profile: None };
        let key = text_key(recording);
        begin(key, spec.clone(), reason());
        let prepared = live_ready_worker(kind, key).await;
        let mut lease = tokio::time::timeout(Duration::from_secs(75),
            acquire(Some(key), spec, reason(), CancellationToken::new())).await.expect("checkout timeout")
            .unwrap_or_else(|err| panic!("checkout failed: {:?}", err.downcast_ref::<super::super::codex::TextError>()));
        let setup = start.elapsed();
        let id = lease.reservation.id;
        assert_eq!(id, prepared, "checkout replaced the prepared worker");
        let (session, thread) = lease.text().unwrap();
        assert!(session.thread_model.as_deref() == Some(model), "thread/start did not confirm the requested model");
        let exit = session.exited();
        if let Some((old_id, old_thread)) = previous {
            assert_eq!(id, old_id);
            assert!(thread != old_thread, "reused Codex thread");
        }
        previous = Some((id, thread.to_owned()));
        let tx = super::super::live_sink();
        let result = tokio::time::timeout(Duration::from_secs(90),
            session.run_text(thread, input, false, false, &tx)).await;
        eprintln!("{model} turn={recording} instance={id} setup={setup:?} total={:?}", start.elapsed());
        let correct = matches!(&result, Ok(Ok((answer, _))) if answer.trim() == input.to_uppercase());
        if correct { recycle(lease).await; } else { drop(lease); }
        let idle = state(kind, |p| p.idle.as_ref().map(|(id, _)| *id));
        if recording == 2 || !correct || idle != Some(id) {
            let stop = Instant::now();
            configure(kind, owner, mode, false, Trigger::SettingsChange);
            tokio::time::timeout(Duration::from_secs(10), exit.cancelled()).await.unwrap();
            eprintln!("Codex exit={:?}", stop.elapsed());
        }
        result.expect("Codex turn timed out").expect("Codex turn failed");
        assert!(correct, "unexpected answer");
        assert_eq!(idle, Some(id));
    }
}
