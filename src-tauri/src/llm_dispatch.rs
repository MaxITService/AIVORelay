use crate::llm_client::{self, ReasoningConfig};
use crate::managers::{history::RequestRoute, llm_operation::LlmOperationTracker,
    subscription_cli::catalog::{self, CliError}};
use crate::settings::{get_settings, AppSettings, CliKind, LlmFeature, PostProcessProvider};
use crate::url_security::canonical_llm_provider_base_url;
use std::{future::Future, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

pub struct Request {
    pub provider: PostProcessProvider,
    pub model: String,
    pub system: Option<String>,
    pub user: String,
    pub reasoning: ReasoningConfig,
    pub feature: LlmFeature,
    pub recording: Option<u64>,
    pub profile: Option<String>,
    pub stream: bool,
    pub cancel: CancellationToken,
}

pub fn admit(app: &AppHandle) -> CancellationToken {
    let tracker = app.state::<Arc<LlmOperationTracker>>();
    tracker.token_for(tracker.start_operation())
}

#[derive(Clone, Debug)]
pub struct Route {
    pub provider: PostProcessProvider,
    pub model: String,
    pub history: RequestRoute,
}

impl Route {
    fn new(provider: PostProcessProvider, model: String) -> Self {
        let id = catalog::kind(&provider.id).map(|k| catalog::descriptor(k).id.as_str()).unwrap_or("api");
        let history = RequestRoute::new(id, &provider.label);
        Self { provider, model, history }
    }

    fn fail(&self, code: CliError, detail: Option<String>) -> Failure {
        let mut route = self.clone();
        route.history.error = Some(code);
        Failure { route, code, detail }
    }
}

pub struct Answer {
    pub route: Route,
    pub content: Option<String>,
    pub streamed: bool,
    pub first_token_at: Option<Instant>,
    pub truncated: bool,
    pub effective_reasoning: Option<String>,
}

#[derive(Debug)]
pub struct Failure {
    pub route: Route,
    pub code: CliError,
    detail: Option<String>,
}

pub fn limit_kind(message: &str) -> Option<CliError> {
    let message = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| message.contains(w));
    if has(&["spend_limit", "spend limit", "spending limit", "billing_hard_limit", "budget exceeded", "insufficient credits", "credit balance"]) {
        Some(CliError::SpendLimit)
    } else if has(&["insufficient_quota", "quota exceeded", "exceeded your current quota", "quota exhausted", "usage limit", "usage_limit", "usagelimitexceeded"]) {
        Some(CliError::QuotaExceeded)
    } else if has(&["http 429", "status 429", "429 too many", "rate_limit", "rate limit", "too many requests"])
        || message.starts_with("429 ") {
        Some(CliError::RateLimited)
    } else {
        None
    }
}

pub fn error_message(provider: &str, code: CliError) -> String {
    use CliError::*;
    let message = match code {
        Disabled => "provider disabled",
        NotFound => "CLI not found",
        ProfileUnavailable => "CLI profile unavailable",
        ModelUnavailable => "this CLI account or version does not offer the model",
        FoundNotRunnable => "CLI cannot run",
        FoundNotSignedIn => "sign in to the CLI",
        VersionTooOld => "update the CLI",
        Timeout => "request timed out",
        RateLimited => "rate limit reached. Wait before retrying",
        QuotaExceeded => "usage quota exhausted. Check your plan and usage limits",
        SpendLimit => "spending limit reached. Check your billing settings",
        RetryLimit => "retry limit reached",
        Empty => "empty response",
        Protocol => "invalid response",
        Unsafe => "unsafe request blocked",
        Cancelled => "cancelled",
        ApiFailed => "API request failed",
    };
    format!("{provider}: {message}")
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(from) = &self.route.history.fallback_from {
            let label = catalog::kind(from).map(|k| catalog::descriptor(k).label.as_str()).unwrap_or(from);
            write!(f, "{label} → ")?;
            if self.detail.is_some() { write!(f, "{}: ", self.route.provider.label)?; }
        }
        match &self.detail {
            Some(detail) => f.write_str(detail),
            None => f.write_str(&error_message(&self.route.provider.label, self.code)),
        }
    }
}

pub trait Sink {
    fn push(&mut self, text: &str) -> bool;
    fn committed(&self) -> bool;
    fn discard_uncommitted(&mut self);
}

pub struct Collect;
impl Sink for Collect {
    fn push(&mut self, _: &str) -> bool { true }
    fn committed(&self) -> bool { false }
    fn discard_uncommitted(&mut self) {}
}

fn resolve_fallback(s: &AppSettings, k: CliKind) -> Option<Route> {
    let cli = &s.post_process_cli;
    let options = match k {
        CliKind::Codex => &cli.codex,
        CliKind::Claude => &cli.claude,
        CliKind::Antigravity => &cli.antigravity,
    };
    let choice = options.api_fallback.as_ref()?;
    let provider = s.post_process_provider(&choice.provider_id)?;
    if !matches!(provider.id.as_str(), "openai" | "zai" | "openrouter" | "anthropic" | "groq" | "cerebras" | "custom") {
        return None;
    }
    canonical_llm_provider_base_url(provider).ok()?;
    Some(Route::new(provider.clone(), catalog::model_id(&choice.model).ok()?.into()))
}

/// Check only changed choices so an unavailable credential cannot block unrelated settings.
pub(crate) fn validate_fallback_changes(s: &AppSettings, previous: Option<&serde_json::Value>) -> Result<(), String> {
    let cli = &s.post_process_cli;
    for (kind, name, options) in [
        (CliKind::Codex, "codex", &cli.codex),
        (CliKind::Claude, "claude", &cli.claude),
        (CliKind::Antigravity, "antigravity", &cli.antigravity),
    ] {
        let Some(choice) = &options.api_fallback else { continue; };
        let old = previous.and_then(|v| v.get("post_process_cli")?.get(name)?.get("api_fallback"));
        if old == serde_json::to_value(choice).ok().as_ref() { continue; }
        let route = resolve_fallback(s, kind).ok_or("Invalid API fallback provider or model")?;
        if route.provider.id != "custom" && !s.api_llm_config(LlmFeature::PostProcessing, &route.provider)
            .is_some_and(|config| !config.api_key.trim().is_empty()) {
            return Err(format!("No API key configured for {}", route.provider.label));
        }
    }
    Ok(())
}

fn may_retry(code: CliError, committed: bool, cancelled: bool) -> bool {
    use CliError::*;
    !committed && !cancelled && matches!(code, NotFound | FoundNotRunnable | ProfileUnavailable | FoundNotSignedIn |
        VersionTooOld | Timeout | RateLimited | QuotaExceeded | SpendLimit | RetryLimit | Empty | Protocol)
}

fn ready(provider: &PostProcessProvider, key: &str) -> bool {
    provider.id == "custom" || !key.trim().is_empty()
}

fn fallback_key_unchanged(provider: &PostProcessProvider, initial: &str, current: &str) -> bool {
    initial == current && ready(provider, current)
}

fn prepare_fallback(
    current: &AppSettings, k: CliKind, mut api: Route, reason: CliError,
    cancel: &CancellationToken, sink: &mut dyn Sink,
) -> Option<Route> {
    let now = resolve_fallback(current, k)?;
    if now.provider.id != api.provider.id || now.model != api.model ||
        canonical_llm_provider_base_url(&now.provider) != canonical_llm_provider_base_url(&api.provider) ||
        !may_retry(reason, sink.committed(), cancel.is_cancelled()) {
        return None;
    }
    sink.discard_uncommitted();
    api.history.fallback(&catalog::descriptor(k).id, reason);
    Some(api)
}

pub(crate) trait DispatchSettings: Clone + Send + Sync + 'static {
    fn current(&self) -> AppSettings;
    fn key(settings: &AppSettings, feature: LlmFeature, provider: &PostProcessProvider) -> String;

    #[cfg(test)]
    fn acquired(&self, _: &crate::managers::subscription_cli::pool::Lease, _: &CancellationToken) {}
}

impl DispatchSettings for AppHandle {
    fn current(&self) -> AppSettings { get_settings(self) }

    fn key(settings: &AppSettings, feature: LlmFeature, provider: &PostProcessProvider) -> String {
        settings.api_llm_config(feature, provider).map(|c| c.api_key).unwrap_or_default()
    }
}

async fn credential<S: DispatchSettings>(s: &AppSettings, route: &mut Route, feature: LlmFeature) -> Result<String, Failure> {
    let settings = s.clone();
    let provider = route.provider.clone();
    let (key, name) = tauri::async_runtime::spawn_blocking(move || {
        let key = S::key(&settings, feature, &provider);
        let name = crate::managers::remote_stt_keys::request_key_name(&key);
        (key, name)
    }).await.map_err(|_| route.fail(CliError::ApiFailed, None))?;
    route.history.key_name = name;
    Ok(key)
}

async fn http(req: &Request, route: &Route, key: String, sink: &mut (dyn Sink + Send)) -> Result<Answer, Failure> {
    let provider = &route.provider;
    let model = &route.model;
    if req.cancel.is_cancelled() { return Err(route.fail(CliError::Cancelled, None)); }
    let reasoning = req.reasoning.clone();
    let user = req.user.clone();
    let failure = |message: String| match limit_kind(&message) {
        Some(code) => route.fail(code, None),
        None => route.fail(CliError::ApiFailed, Some(message)),
    };
    let result = if req.stream {
        let mut push = |text: &str| !req.cancel.is_cancelled() && sink.push(text);
        match req.system.clone() {
            Some(system) => llm_client::stream_chat_completion_with_system_and_reasoning(
                provider, key, model, system, user, reasoning, &mut push).await,
            None => llm_client::stream_chat_completion_with_reasoning(
                provider, key, model, user, reasoning, &mut push).await,
        }.map_err(failure)?
    } else {
        let answer = match req.system.clone() {
            Some(system) => llm_client::send_chat_completion_with_system_details(
                provider, key, model, system, user, reasoning).await,
            None => llm_client::send_chat_completion_with_reasoning_details(
                provider, key, model, user, reasoning).await,
        }.map_err(failure)?;
        llm_client::StreamedCompletion {
            content: answer.content, truncated: answer.truncated,
            effective_reasoning: answer.effective_reasoning, ..Default::default()
        }
    };
    if result.stopped || req.cancel.is_cancelled() {
        return Err(route.fail(CliError::Cancelled, None));
    }
    Ok(Answer { route: route.clone(), content: result.content, streamed: result.streamed,
        first_token_at: result.first_token_at, truncated: result.truncated,
        effective_reasoning: result.effective_reasoning })
}

// A None marks submission or a protocol frame without answer text. Only a
// frame resets inactivity. Neither frames nor retries renew the hard deadline.
type Frame = Option<String>;

/// Relays the streamed pieces of an Antigravity answer. Text is held while the
/// whole answer could still be a quota notice, so a notice is never inserted.
/// Returns the text still held when the turn ends.
async fn hold_quota_notice(mut rx: tokio::sync::mpsc::Receiver<Frame>, out: &tokio::sync::mpsc::Sender<Frame>)
    -> Result<String, CliError>
{
    use crate::managers::subscription_cli::QUOTA_NOTICE_MAX_CHARS;
    let mut held = Some(String::new());
    while let Some(frame) = rx.recv().await {
        let frame = match (held.take(), frame) {
            (Some(mut text), Some(piece)) => {
                text.push_str(&piece);
                if text.trim().chars().count() < QUOTA_NOTICE_MAX_CHARS {
                    held = Some(text);
                    None
                } else {
                    Some(text)
                }
            }
            (keep, frame) => {
                held = keep;
                frame
            }
        };
        out.send(frame).await.map_err(|_| CliError::Cancelled)?;
    }
    Ok(held.unwrap_or_default())
}

async fn run_cli(app: impl DispatchSettings, req: Arc<Request>, fallback_ready: Arc<AtomicBool>, pieces: tokio::sync::mpsc::Sender<Frame>)
    -> Result<Answer, CliError>
{
    use crate::managers::subscription_cli::{child::StatusRunner, is_quota_notice, pool, codex::TextError, status, CHECKS};
    let kind = catalog::kind(&req.provider.id).ok_or(CliError::Disabled)?;
    let check = || {
        if req.cancel.is_cancelled() { return Err(CliError::Cancelled); }
        status::selected(&app.current(), status::CliSurface::PostProcessing, kind).map(|_| ())
    };
    check()?;
    let spec = pool::SessionSpec::text(kind, req.model.trim().into(), req.system.clone(), false);
    let reason = pool::StartReason { owner: pool::Owner::PostProcess, trigger: pool::Trigger::OnDemand,
        profile: req.profile.clone() };
    let mut lease = pool::acquire(req.recording.map(pool::text_key), spec, reason, req.cancel.clone()).await
        .map_err(|e| e.downcast_ref::<TextError>().map_or(CliError::Protocol, |e| e.0))?;
    #[cfg(test)]
    app.acquired(&lease, &req.cancel);
    check()?;
    // Codex checks account/read on its own worker. Check the other CLIs even
    // when the user has never opened the status panel or the worker was warm.
    if kind != CliKind::Codex {
        if let Err(err) = CHECKS.require_text_login(|| app.current(), kind, &StatusRunner).await {
            if err == CliError::FoundNotSignedIn { pool::text_auth_failed(kind); }
            return Err(err);
        }
        check()?;
    }
    pieces.send(None).await.map_err(|_| CliError::Cancelled)?;
    let (content, first_token_at, truncated, actual) = if kind == CliKind::Claude {
        lease.run_claude(req.system.as_deref(), &req.user, req.stream, &pieces).await?
    } else if kind == CliKind::Antigravity {
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let turn = async {
            let tx = tx;
            lease.run_acp(req.system.as_deref(), &req.user, req.stream, &tx).await
        };
        let (answer, held) = tokio::join!(turn, hold_quota_notice(rx, &pieces));
        let (answer, held) = (answer?, held?);
        pool::recycle(lease).await;
        if is_quota_notice(&answer.0) {
            return Err(CliError::QuotaExceeded);
        }
        if !held.is_empty() {
            pieces.send(Some(held)).await.map_err(|_| CliError::Cancelled)?;
        }
        answer
    } else {
        let (session, thread) = lease.text().map_err(|_| CliError::Unsafe)?;
        let (content, first) = session.run_text(thread, &req.user, fallback_ready.load(Ordering::Acquire), req.stream, &pieces).await?;
        let model = session.thread_model.clone();
        pool::recycle(lease).await;
        (content, first, false, model)
    };
    Ok(Answer { route: Route::new(req.provider.clone(), actual.unwrap_or_else(|| req.model.clone())), content: Some(content),
        streamed: req.stream, first_token_at, truncated, effective_reasoning: None })
}

struct Turn(tauri::async_runtime::JoinHandle<Result<Answer, CliError>>);
impl Drop for Turn {
    fn drop(&mut self) { self.0.abort(); }
}

struct FallbackPreparation<T>(tokio::task::JoinHandle<Option<T>>);
impl<T> Drop for FallbackPreparation<T> {
    fn drop(&mut self) { self.0.abort(); }
}
impl<T> FallbackPreparation<T> {
    fn spawn<F>(future: F, ready: Arc<AtomicBool>) -> Self
    where F: Future<Output = Option<T>> + Send + 'static, T: Send + 'static {
        Self(tokio::spawn(async move {
            let result = future.await;
            ready.store(result.is_some(), Ordering::Release);
            result
        }))
    }

    async fn wait(&mut self) -> Option<T> {
        (&mut self.0).await.ok().flatten()
    }
}

async fn drain(mut rx: tokio::sync::mpsc::Receiver<Frame>, cancel: &CancellationToken,
    sink: &mut (dyn Sink + Send), mut deadline: tokio::time::Instant) -> Result<(), CliError>
{
    loop {
        let frame = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(CliError::Cancelled),
            result = tokio::time::timeout_at(deadline, rx.recv()) => result.map_err(|_| CliError::Timeout)?,
        };
        let Some(piece) = frame else { return Ok(()); };
        deadline = tokio::time::Instant::now() + Duration::from_secs(45);
        if let Some(text) = piece {
            if cancel.is_cancelled() || !sink.push(&text) { return Err(CliError::Cancelled); }
        }
    }
}

async fn dispatch<S: DispatchSettings>(app: &S, s: &AppSettings, req: Arc<Request>, mut route: Route,
    sink: &mut (dyn Sink + Send)) -> Result<Answer, Failure>
{
    let kind = catalog::checked_kind(s, &route.provider.id).map_err(|_| route.fail(CliError::Disabled, None))?;
    let Some(k) = kind else {
        let key = credential::<S>(s, &mut route, req.feature).await?;
        if req.feature == LlmFeature::AiReplace && key.trim().is_empty() && route.provider.id != "custom" {
            return Err(route.fail(CliError::ApiFailed, Some(format!("No API key configured for provider '{}'", route.provider.label))));
        }
        return http(&req, &route, key, sink).await;
    };
    catalog::model_id(&req.model).map_err(|_| route.fail(CliError::Unsafe, None))?;
    let start = tokio::time::Instant::now();
    let deadline = start + Duration::from_secs(120);
    let prepare_by = start + Duration::from_secs(60);
    let fallback_ready = Arc::new(AtomicBool::new(false));
    let mut fallback = resolve_fallback(s, k).map(|mut api| {
        let settings = s.clone();
        FallbackPreparation::spawn(async move {
            let key = tokio::time::timeout_at(prepare_by,
                credential::<S>(&settings, &mut api, LlmFeature::PostProcessing)).await.ok()?.ok()?;
            ready(&api.provider, &key).then_some((api, key))
        }, fallback_ready.clone())
    });
    if !catalog::allowed(&app.current(), k) { return Err(route.fail(CliError::Disabled, None)); }
    if req.cancel.is_cancelled() { return Err(route.fail(CliError::Cancelled, None)); }
    let attempt = async {
        if tokio::time::Instant::now() >= prepare_by { return Err(CliError::Timeout); }
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let mut turn = Turn(tauri::async_runtime::spawn(run_cli(app.clone(), req.clone(), fallback_ready.clone(), tx)));
        drain(rx, &req.cancel, sink, prepare_by).await?;
        (&mut turn.0).await.map_err(|_| CliError::Protocol)?
    };
    let code = match tokio::time::timeout_at(deadline, attempt).await.unwrap_or(Err(CliError::Timeout)) {
        Ok(answer) if !answer.truncated && answer.content.as_deref().is_none_or(|s| s.trim().is_empty()) => CliError::Empty,
        Ok(answer) => return Ok(answer),
        Err(code) => code,
    };
    if !may_retry(code, sink.committed(), req.cancel.is_cancelled()) {
        return Err(route.fail(code, None));
    }
    let Some(preparation) = fallback.as_mut() else { return Err(route.fail(code, None)); };
    let Some((mut api, initial_key)) = preparation.wait().await else { return Err(route.fail(code, None)); };
    // Never replay a request with a removed key or charge a newly selected account.
    let retry_deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    let key = tokio::time::timeout_at(retry_deadline,
        credential::<S>(&app.current(), &mut api, LlmFeature::PostProcessing))
        .await.ok().and_then(Result::ok)
        .filter(|key| fallback_key_unchanged(&api.provider, &initial_key, key))
        .ok_or_else(|| route.fail(code, None))?;
    let current = app.current();
    if catalog::kind(&current.post_process_provider_id) != Some(k) || !catalog::allowed(&current, k) { return Err(route.fail(CliError::Disabled, None)); }
    let api = prepare_fallback(&current, k, api, code, &req.cancel, sink)
        .ok_or_else(|| route.fail(code, None))?;
    tokio::time::timeout_at(retry_deadline, http(&req, &api, key, sink)).await
        .unwrap_or_else(|_| Err(api.fail(CliError::Timeout, None)))
}

pub(crate) async fn complete(app: &impl DispatchSettings, s: &AppSettings, req: Request,
    sink: &mut (dyn Sink + Send)) -> Result<Answer, Failure>
{
    let route = Route::new(req.provider.clone(), req.model.clone());
    let cancel = req.cancel.clone();
    let _guard = cancel.clone().drop_guard();
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(route.fail(CliError::Cancelled, None)),
        result = dispatch(app, s, Arc::new(req), route.clone(), sink) => {
            if cancel.is_cancelled() { Err(route.fail(CliError::Cancelled, None)) } else { result }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{get_default_settings, CliApiFallback};

    #[test]
    fn fallback_requires_explicit_http_route_and_model() {
        let mut s = get_default_settings();
        assert!(resolve_fallback(&s, CliKind::Codex).is_none());
        for (id, model, valid) in [
            ("openai", "gpt", true), ("openai", "", false), ("openai", "-flag", false),
            ("cli_claude", "default", false), ("cli_codex", "default", false),
            ("apple_intelligence", "default", false), ("unknown", "foo", false),
        ] {
            s.post_process_cli.codex.api_fallback = Some(CliApiFallback { provider_id: id.into(), model: model.into() });
            assert_eq!(resolve_fallback(&s, CliKind::Codex).is_some(), valid);
        }
    }

    #[test]
    fn never_replay_after_commit_cancellation_or_policy_failure() {
        use CliError::*;
        for error in [Disabled, Cancelled, Unsafe, ModelUnavailable, ApiFailed] {
            assert!(!may_retry(error, false, false));
        }
        for error in [NotFound, ProfileUnavailable, Timeout, Protocol, RateLimited, QuotaExceeded, SpendLimit, Empty, RetryLimit] {
            assert!(may_retry(error, false, false));
            assert!(!may_retry(error, true, false));
            assert!(!may_retry(error, false, true));
        }
    }

    #[test]
    fn fallback_rejects_key_removal_and_account_changes() {
        let s = get_default_settings();
        let api = s.post_process_provider("openai").unwrap();
        assert!(fallback_key_unchanged(api, "original", "original"));
        assert!(!fallback_key_unchanged(api, "original", ""));
        assert!(!fallback_key_unchanged(api, "original", "replacement"));
        let custom = s.post_process_provider("custom").unwrap();
        assert!(fallback_key_unchanged(custom, "", ""));
        assert!(!fallback_key_unchanged(custom, "original", ""));
        assert!(!fallback_key_unchanged(custom, "", "replacement"));
    }

    #[test]
    fn only_unchanged_consent_resets_held_output_and_records_actual_route() {
        struct Held(String);
        impl Sink for Held {
            fn push(&mut self, text: &str) -> bool { self.0.push_str(text); true }
            fn committed(&self) -> bool { false }
            fn discard_uncommitted(&mut self) { self.0.clear(); }
        }
        let mut s = get_default_settings();
        let k = CliKind::Codex;
        let mut sink = Held("failed tail".into());
        let cancel = CancellationToken::new();
        s.post_process_cli.codex.api_fallback = Some(CliApiFallback {
            provider_id: "openai".into(), model: "test".into(),
        });
        let mut api = resolve_fallback(&s, k).unwrap();
        assert!(!ready(&api.provider, "  "));
        api.history.key_name = Some("Work".into());
        let reason = CliError::RateLimited;
        let old = s.post_process_cli.codex.api_fallback.take();
        assert!(prepare_fallback(&s, k, api.clone(), reason, &cancel, &mut sink).is_none());
        s.post_process_cli.codex.api_fallback = old;
        let stopped = CancellationToken::new();
        stopped.cancel();
        assert!(prepare_fallback(&s, k, api.clone(), reason, &stopped, &mut sink).is_none());
        assert_eq!(sink.0, "failed tail");
        let actual = prepare_fallback(&s, k, api, reason, &cancel, &mut sink).unwrap();
        sink.push("new");
        assert_eq!(sink.0, "new");
        assert_eq!(actual.history.fallback_from.as_deref(), Some("cli_codex"));
        assert_eq!(actual.history.fallback_to.as_deref(), Some("api"));
        assert_eq!(actual.history.fallback_reason, Some(reason));
        assert_eq!(actual.history.key_name.as_deref(), Some("Work"));
    }

    #[test]
    fn inherited_cli_routes_never_resolve_an_http_key() {
        let mut s = get_default_settings();
        s.beta_cli_post_processing_enabled = true;
        s.post_process_provider_id = "cli_codex".into();
        for feature in [LlmFeature::PostProcessing, LlmFeature::AiReplace, LlmFeature::VoiceCommand] {
            let config = s.resolve_llm_config(feature, |_| panic!("credential read")).unwrap();
            assert_eq!(catalog::checked_kind(&s, &config.provider_id), Ok(Some(CliKind::Codex)));
        }
    }

    #[tokio::test]
    async fn streamed_text_is_held_while_it_could_be_a_quota_notice() {
        let notice = "\u{26A0} Individual quota reached.";
        let long = "x".repeat(crate::managers::subscription_cli::QUOTA_NOTICE_MAX_CHARS);
        for (pieces, sent, held) in [
            (vec![notice], vec![None], notice),
            (vec![long.as_str(), "tail"], vec![Some(long.clone()), Some("tail".into())], ""),
        ] {
            let (tx, rx) = tokio::sync::mpsc::channel(4);
            let (out, mut received) = tokio::sync::mpsc::channel(4);
            for piece in pieces {
                tx.send(Some(piece.to_string())).await.unwrap();
            }
            drop(tx);
            assert_eq!(hold_quota_notice(rx, &out).await.unwrap(), held);
            drop(out);
            let mut frames = Vec::new();
            while let Some(frame) = received.recv().await {
                frames.push(frame);
            }
            assert_eq!(frames, sent);
        }
    }

    #[test]
    fn limits_are_specific_even_with_http_429() {
        assert_eq!(limit_kind("429 insufficient_quota"), Some(CliError::QuotaExceeded));
        assert_eq!(limit_kind("429 spending limit"), Some(CliError::SpendLimit));
        assert_eq!(limit_kind("HTTP 429"), Some(CliError::RateLimited));
        assert_eq!(limit_kind("output token limit"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn preparation_and_frame_deadlines_are_distinct() {
        for (submitted, seconds) in [(false, 60), (true, 45)] {
            let (tx, rx) = tokio::sync::mpsc::channel(16);
            if submitted { tx.send(None).await.unwrap(); }
            let start = tokio::time::Instant::now();
            let result = drain(rx, &CancellationToken::new(), &mut Collect, start + Duration::from_secs(60)).await;
            assert_eq!(result, Err(CliError::Timeout));
            assert_eq!(start.elapsed(), Duration::from_secs(seconds));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fallback_key_preparation_does_not_consume_cli_startup_time() {
        let start = tokio::time::Instant::now();
        let ready = Arc::new(AtomicBool::new(false));
        let mut fallback = FallbackPreparation::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Some("initial key")
        }, ready.clone());

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let cli_started = Arc::new(AtomicBool::new(false));
        let observed_start = cli_started.clone();
        let cli = async move {
            observed_start.store(true, Ordering::Release);
            tokio::time::sleep(Duration::from_secs(59)).await;
            tx.send(Some("primary CLI started".into())).await.unwrap();
        };
        let cancel = CancellationToken::new();
        let mut sink = Collect;
        let drain = drain(rx, &cancel, &mut sink, start + Duration::from_secs(60));
        let (result, ()) = tokio::join!(drain, cli);

        assert_eq!(result, Ok(()));
        assert!(cli_started.load(Ordering::Acquire));
        assert!(!ready.load(Ordering::Acquire));
        assert_eq!(start.elapsed(), Duration::from_secs(59));
        assert_eq!(fallback.wait().await, Some("initial key"));
        assert!(ready.load(Ordering::Acquire));
        assert_eq!(start.elapsed(), Duration::from_secs(60));
    }

    #[tokio::test]
    async fn queued_output_is_committed_before_retry_decision() {
        struct Fake(String);
        impl Sink for Fake {
            fn push(&mut self, text: &str) -> bool { self.0.push_str(text); true }
            fn committed(&self) -> bool { !self.0.is_empty() }
            fn discard_uncommitted(&mut self) { panic!() }
        }
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        tx.send(Some("a".into())).await.unwrap();
        tx.send(Some("b".into())).await.unwrap();
        drop(tx);
        let mut sink = Fake(String::new());
        drain(rx, &CancellationToken::new(), &mut sink, tokio::time::Instant::now() + Duration::from_secs(60)).await.unwrap();
        assert_eq!(sink.0, "ab");
        assert!(!may_retry(CliError::Protocol, sink.committed(), false));
    }
}
