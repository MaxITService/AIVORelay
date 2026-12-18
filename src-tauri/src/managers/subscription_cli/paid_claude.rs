// Run alone. Claude Code consumes one child per turn, including prestarted turns.
use super::*;

#[tokio::test]
#[ignore = "Two paid Claude Code turns using the local subscription"]
async fn claude_text_live() {
    super::super::require_live_test("managers::subscription_cli::pool::paid_claude::claude_text_live");
    let kind = CliKind::Claude;
    super::super::status::live_preflight(kind).await.expect("native CLI and subscription login");
    let owner = Owner::PostProcess;
    let model = "claude-haiku-4-5-20251001";
    let system = "Uppercase the supplied text. Return only the result.";
    configure(kind, owner, ProcessMode::OnPress, true, Trigger::SettingsChange);
    for (warm, input) in [(false, "red pear"), (true, "green fig")] {
        let spec = SessionSpec::text(kind, model.into(), Some(system.into()), false);
        let reason = || StartReason { owner, trigger: Trigger::Dictation, profile: None };
        let key = warm.then(|| text_key(2));
        let start = Instant::now();
        let prestarted = if let Some(key) = key {
            begin(key, SessionSpec::text(kind, model.into(), None, true), reason());
            Some(live_ready_worker(kind, key).await)
        } else {
            None
        };
        let request = Instant::now();
        let lease = tokio::time::timeout(Duration::from_secs(75),
            acquire(key, spec, reason(), CancellationToken::new())).await.expect("checkout timeout")
            .unwrap_or_else(|err| panic!("checkout failed: {:?}", err.downcast_ref::<super::super::codex::TextError>()));
        if let Some(id) = prestarted {
            assert_eq!(lease.reservation.id, id);
        }
        let Worker::Claude(session) = &lease.prepared.worker else { panic!("wrong worker") };
        assert_eq!(session.model, model);
        let exit = session.exited();
        eprintln!("{model} warm={warm} pid={:?} checkout={:?}", session.pid(), request.elapsed());
        let tx = super::super::live_sink();
        let result = tokio::time::timeout(Duration::from_secs(90),
            lease.run_claude(Some(system), input, false, &tx)).await;
        let latency = request.elapsed();
        tokio::time::timeout(Duration::from_secs(10), exit.cancelled()).await.unwrap();
        eprintln!("warm={warm} request={latency:?} total_with_exit={:?}", start.elapsed());
        let (answer, _, truncated, actual) = result.unwrap().unwrap();
        assert_eq!(actual.as_deref(), Some(model));
        assert!(!truncated);
        assert!(answer.trim() == input.to_uppercase(), "unexpected answer");
    }
}
