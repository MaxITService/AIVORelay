// Run alone. This exercises the real ACP adapter, with production transport and login checks.
use super::acp::Session;
use tokio::time::{timeout, Duration, Instant};

#[tokio::test]
#[ignore = "Local Antigravity login and ACP initialization, no prompt"]
async fn antigravity_initialize_live() {
    super::require_live_test("managers::subscription_cli::paid_antigravity::antigravity_initialize_live");
    let worker = timeout(Duration::from_secs(60), Session::start_live()).await.unwrap().unwrap();
    assert!(worker.compatible());
    let exit = worker.exited();
    drop(worker);
    timeout(Duration::from_secs(10), exit.cancelled()).await.unwrap();
}

#[tokio::test]
#[ignore = "Two paid Antigravity turns using the local CLI login"]
async fn antigravity_text_live() {
    super::require_live_test("managers::subscription_cli::paid_antigravity::antigravity_text_live");
    let model = "gemini-4-hydrogen-low";
    let start = Instant::now();
    let worker = timeout(Duration::from_secs(60), Session::start_live()).await.unwrap();
    eprintln!("ACP start including discovery: {:?}", start.elapsed());
    let mut worker = worker.expect("start Antigravity ACP");
    let exit = worker.exited();
    let mut previous = None;
    for input in ["red pear", "green fig"] {
        let request = Instant::now();
        let id = timeout(Duration::from_secs(30), worker.prepare(model)).await.unwrap().unwrap();
        assert!(previous.as_ref() != Some(&id), "reused ACP session");
        let setup = request.elapsed();
        let tx = super::live_sink();
        let (answer, _, truncated) = timeout(Duration::from_secs(90),
            worker.run_text(&id, Some("Uppercase the supplied text. Return only the result."),
                input, false, &tx)).await.unwrap().unwrap();
        eprintln!("{model} warm={} setup={setup:?} request={:?} elapsed={:?}",
            previous.is_some(), request.elapsed(), start.elapsed());
        timeout(Duration::from_secs(5), worker.close(&id)).await.unwrap().unwrap();
        assert!(!truncated);
        assert!(answer.trim() == input.to_uppercase(), "unexpected answer");
        previous = Some(id);
    }
    let stop = Instant::now();
    drop(worker);
    timeout(Duration::from_secs(10), exit.cancelled()).await.unwrap();
    eprintln!("ACP exit={:?}", stop.elapsed());
}
