use super::*;
use super::super::{catalog::{self, CliError}, require_live_test, status, Config, CONFIG};
use crate::llm_dispatch::{complete, DispatchSettings, Request, Sink};
use crate::settings::{get_default_settings, AppSettings, CliApiFallback, LlmFeature, PostProcessProvider};
use std::sync::Arc;

const SYSTEM: &str = "Uppercase the supplied text. Return only the result.";
const INPUT: &str = "red pear";

#[derive(Clone)]
struct Memory {
    settings: Arc<AppSettings>,
    expected: Option<u64>,
    cancel_on_checkout: bool,
    acquired: Arc<Mutex<Vec<u64>>>,
}

impl DispatchSettings for Memory {
    fn current(&self) -> AppSettings { (*self.settings).clone() }

    fn key(_: &AppSettings, _: LlmFeature, provider: &PostProcessProvider) -> String {
        assert_eq!(provider.id, "custom");
        assert!(provider.base_url.starts_with("http://127.0.0.1:"));
        String::new()
    }

    fn acquired(&self, lease: &Lease, cancel: &CancellationToken) {
        let id = lease.reservation.id;
        self.acquired.lock().unwrap().push(id);
        if self.cancel_on_checkout || Some(id) != self.expected {
            cancel.cancel();
        }
    }
}

#[derive(Default)]
struct Output {
    text: String,
    chunks: usize,
    discarded: usize,
}

impl Sink for Output {
    fn push(&mut self, text: &str) -> bool {
        self.chunks += 1;
        self.text.push_str(text);
        true
    }
    fn committed(&self) -> bool { !self.text.is_empty() }
    fn discard_uncommitted(&mut self) {
        assert_eq!(self.chunks, 0);
        self.discarded += 1;
    }
}

async fn exercise(kind: CliKind, model: &str, live: bool) {
    use axum::{http::HeaderMap, routing::post, Json, Router};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    let router = Router::new().route("/v1/chat/completions", post(
        move |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
            let anonymous = ["authorization", "api-key", "x-api-key"].iter().all(|h| !headers.contains_key(*h));
            log.lock().unwrap().push((anonymous, body));
            ([("content-type", "text/event-stream")],
                "data: {\"choices\":[{\"delta\":{\"content\":\"local\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let mut s = get_default_settings();
    let id = &catalog::descriptor(kind).id;
    s.beta_cli_post_processing_enabled = true;
    s.post_process_provider_id = id.clone();
    s.post_process_models.insert(id.clone(), model.into());
    s.post_process_provider_mut("custom").unwrap().base_url = url;
    let options = match kind {
        CliKind::Codex => &mut s.post_process_cli.codex,
        CliKind::Claude => &mut s.post_process_cli.claude,
        _ => unreachable!(),
    };
    options.api_fallback = Some(CliApiFallback { provider_id: "custom".into(), model: "local-test".into() });
    let dir = tempfile::tempdir().unwrap();
    if live {
        status::live_preflight(kind).await.expect("native CLI and subscription login");
    } else {
        options.path = Some(dir.path().join("missing.exe").to_str().unwrap().into());
    }
    // Only configure the selected pool in this isolated test process.
    *CONFIG.write().unwrap() = Some(Config {
        options: s.post_process_cli.clone(), provider: Some(kind), opt_in: true,
        codex_post_active: super::super::codex_post_active(&s),
        claude_model: s.post_process_models.get("cli_claude").cloned().unwrap_or_default(), astra: false,
    });
    let owner = Owner::PostProcess;
    configure(kind, owner, ProcessMode::OnPress, true, Trigger::SettingsChange);
    let s = Arc::new(s);
    for recording in if live { 1..=2 } else { 2..=2 } {
        let start = Instant::now();
        let req = Request {
            provider: s.post_process_provider(&s.post_process_provider_id).unwrap().clone(),
            model: s.post_process_models[&s.post_process_provider_id].clone(),
            system: Some(SYSTEM.into()), user: INPUT.into(), reasoning: Default::default(),
            feature: LlmFeature::PostProcessing, recording: Some(recording), profile: None,
            stream: true, cancel: CancellationToken::new(),
        };
        let expected = if live {
            let key = text_key(recording);
            begin(key, SessionSpec::text(kind, req.model.clone(), None, true),
                StartReason { owner, trigger: Trigger::Dictation, profile: None });
            Some(live_ready_worker(kind, key).await)
        } else { None };
        let app = Memory { settings: s.clone(), expected, cancel_on_checkout: recording == 1,
            acquired: Default::default() };
        let mut sink = Output::default();
        let setup = start.elapsed();
        eprintln!("{model} ready={expected:?} setup={setup:?} cancel={}", app.cancel_on_checkout);
        let result = complete(&app, &s, req, &mut sink).await;
        let elapsed = start.elapsed();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !state(kind, |p| p.active.is_empty() && p.pending.is_empty() && p.processes.is_empty()
                && p.refill.is_none() && p.idle.is_none()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("pool did not drain");
        let acquired = app.acquired.lock().unwrap();
        let requests = calls.lock().unwrap();
        eprintln!("{model} acquired={acquired:?} chunks={} elapsed={elapsed:?} drained={:?} http={}",
            sink.chunks, start.elapsed(), requests.len());
        assert!(acquired.iter().copied().eq(expected));
        if live { assert!(requests.is_empty()); }
        if app.cancel_on_checkout {
            let err = result.err().expect("cancelled checkout succeeded");
            assert_eq!(err.code, CliError::Cancelled);
            assert_eq!(err.route.history.error, Some(CliError::Cancelled));
            assert_eq!(&err.route.history.route, id);
            assert!(err.route.history.fallback_from.is_none());
            assert_eq!((sink.chunks, sink.discarded), (0, 0));
            continue;
        }
        let answer = result.unwrap_or_else(|e| panic!("dispatch failed: {:?}", e.code));
        assert!(answer.streamed && !answer.truncated && answer.first_token_at.is_some());
        assert!(sink.chunks > 0 && answer.content.as_deref() == Some(sink.text.as_str()));
        let history = answer.route.history;
        assert!(history.error.is_none() && history.key_name.is_none());
        if live {
            assert!(sink.text.trim() == "RED PEAR");
            assert_eq!(sink.discarded, 0);
            assert_eq!(&answer.route.provider.id, id);
            assert_eq!(answer.route.model, model);
            assert_eq!(&history.route, id);
            assert!(history.fallback_from.is_none() && history.fallback_to.is_none() && history.fallback_reason.is_none());
        } else {
            assert_eq!(requests.len(), 1);
            let (anonymous, body) = &requests[0];
            assert!(*anonymous && body["model"] == "local-test" && body["stream"] == true);
            assert_eq!(body["messages"], serde_json::json!([
                {"role":"system","content":SYSTEM}, {"role":"user","content":INPUT}
            ]));
            assert_eq!(sink.text, "local");
            assert_eq!(sink.discarded, 1);
            assert_eq!(answer.route.provider.id, "custom");
            assert_eq!(answer.route.model, "local-test");
            assert_eq!(history.route, "api");
            assert_eq!(history.fallback_from.as_ref(), Some(id));
            assert_eq!(history.fallback_to.as_deref(), Some("api"));
            assert_eq!(history.fallback_reason, Some(CliError::NotFound));
        }
    }
    configure(kind, owner, ProcessMode::OnPress, false, Trigger::SettingsChange);
    *CONFIG.write().unwrap() = None;
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test]
#[ignore = "Isolated process pool and anonymous loopback HTTP"]
async fn local_fallback() {
    require_live_test("managers::subscription_cli::pool::paid_dispatch::local_fallback");
    exercise(CliKind::Codex, "gpt-6-luna", false).await;
    exercise(CliKind::Claude, "claude-haiku-4-5-20251001", false).await;
}

#[tokio::test]
#[ignore = "One paid Codex turn using the local ChatGPT login"]
async fn codex_live() {
    require_live_test("managers::subscription_cli::pool::paid_dispatch::codex_live");
    exercise(CliKind::Codex, "gpt-6-luna", true).await;
}

#[tokio::test]
#[ignore = "One paid Claude Code turn using the local subscription"]
async fn claude_live() {
    require_live_test("managers::subscription_cli::pool::paid_dispatch::claude_live");
    exercise(CliKind::Claude, "claude-haiku-4-5-20251001", true).await;
}
