use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use super::child::{self, OwnedChild, Purpose, StatusRunner};
use super::status::Runner;
use super::{catalog::CliError, pool::SessionSpec};
use crate::managers::stt_audio::AudioClip;
use crate::settings::CliKind;
use tokio::sync::mpsc;

#[derive(Debug)]
pub(crate) struct TextError(pub CliError);

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "Codex {:?}", self.0) }
}

impl std::error::Error for TextError {}

// Only workers eligible for text processing require the extra app-server flags.
fn launch_args(hardened: bool) -> Vec<std::ffi::OsString> {
    let mut args = vec!["app-server".into()];
    if hardened {
        args.push("--stdio".into());
        // Override both names for hooks and apps, as in T3 Code's CodexTextGeneration.ts.
        for setting in ["features.shell_tool=false", "features.codex_hooks=false", "features.hooks=false",
            "features.multi_agent=false", "features.connectors=false", "features.apps=false",
            "features.plugins=false", "apps._default.enabled=false", "mcp_servers={}", r#"history.persistence="none""#] {
            args.extend(["-c".into(), setting.into()]);
        }
    }
    args
}

use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncBufRead, BufReader};
use tokio::process::{ChildStdin, ChildStdout};

use crate::managers::provider_error::{parse_provider_error_value, redact_secrets};

const LOGIN_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const THREAD_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const RATE_LIMIT_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ERROR_CHARS: usize = 250;
/// With an API fallback ready, Codex is abandoned at this many "error, will
/// retry" notices: one quick recovery is allowed, repeated failures are not.
const RETRY_NOTICES_BEFORE_FALLBACK: u32 = 2;

#[derive(Debug)]
pub(crate) struct CodexRateLimitReset {
    pub reason: CliError,
    pub reset_at_ms: i64,
    pub message: String,
}

impl std::fmt::Display for CodexRateLimitReset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodexRateLimitReset {}

// Reset metadata is optional. A stalled app-server must not consume the
// transcription deadline or replace the original quota error with a timeout.
async fn lookup_rate_limit_reset(
    request: impl std::future::Future<Output = Result<Value>>,
) -> Option<i64> {
    let limits = tokio::time::timeout(RATE_LIMIT_LOOKUP_TIMEOUT, request).await.ok()?.ok()?;
    codex_rate_limit_reset_ms(&limits, chrono::Utc::now().timestamp())
}

fn codex_rate_limit_reset_ms(limits: &Value, now_seconds: i64) -> Option<i64> {
    const MAX_RESET_AHEAD_SECONDS: i64 = 30 * 24 * 60 * 60;
    let codex = limits.pointer("/rateLimitsByLimitId/codex")
        .or_else(|| limits.get("rateLimits"))
        .unwrap_or(limits);
    [codex.get("primary"), codex.get("secondary")]
        .into_iter()
        .flatten()
        .filter(|window| window.get("usedPercent").and_then(Value::as_f64).is_some_and(|used| used >= 100.0))
        .filter_map(|window| window.get("resetsAt").and_then(Value::as_i64))
        .filter(|reset| *reset > now_seconds && reset.saturating_sub(now_seconds) <= MAX_RESET_AHEAD_SECONDS)
        // If both Codex windows are exhausted, the route is usable again only
        // after the later window resets.
        .max()
        .map(|reset| reset.saturating_mul(1_000))
}

pub(crate) fn codex_path() -> Result<PathBuf> {
    crate::managers::subscription_cli::resolve_codex().map_err(|error| match error {
        crate::managers::subscription_cli::catalog::CliError::NotFound =>
            anyhow!("Codex CLI was not found. Install @openai/codex and sign in with ChatGPT."),
        CliError::ProfileUnavailable => anyhow!("Codex profile unavailable. Check the selected folder."),
        _ => anyhow!("Codex CLI is not runnable. Check the selected executable."),
    })
}

pub(crate) async fn check_login() -> Result<()> {
    let exe = codex_path()?;
    check_login_with(&exe).await.map(|_| ())
}

pub(crate) async fn check_login_with(exe: &Path) -> Result<super::discovery::ResolvedExe> {
    let resolved = super::resolved_codex().map_err(TextError)?;
    if resolved.path != exe { return Err(TextError(CliError::Unsafe).into()); }
    check_login_with_resolved(&resolved).await?;
    Ok(resolved)
}

pub(crate) async fn check_login_with_resolved(
    resolved: &super::discovery::ResolvedExe,
) -> Result<()> {
    let output = tokio::time::timeout(LOGIN_STATUS_TIMEOUT, StatusRunner.run(&resolved, &["login", "status"]))
        .await
        .map_err(|_| anyhow!("Timed out checking Codex login status"))?
        .map_err(|_| anyhow!("Failed to run Codex login status"))?;
    if output.code == Some(0) {
        // A ChatGPT hint alongside an API-key login is not subscription consent.
        if super::status::login(CliKind::Codex, output).is_ok() {
            return Ok(());
        }
        bail!("Codex requires a ChatGPT login. Run `codex login` and sign in with ChatGPT.");
    }

    let combined = format!("{}\n{}", output.stdout, output.stderr);
    let detail = sanitize_text(&combined);
    if detail.is_empty() {
        bail!("Codex is not logged in with ChatGPT. Run `codex login` and sign in with ChatGPT.");
    }
    bail!(
        "Codex is not logged in with ChatGPT ({detail}). Run `codex login` and sign in with ChatGPT."
    );
}

fn require_checked_profile(
    checked: &super::discovery::ResolvedExe,
    current: Result<super::discovery::ResolvedExe, CliError>,
) -> Result<(), CliError> {
    if current.as_ref() != Ok(checked) { return Err(CliError::Cancelled); }
    Ok(())
}

/// One `codex app-server` child owned by AIVORelay.
///
/// The process runs in its own empty temporary working directory; each turn's
/// audio lives in a subdirectory. The supervisor retains the parent directory
/// through process exit, including when a request is dropped.
pub(crate) struct Session {
    pub(crate) executable: PathBuf,
    identity: super::discovery::Identity,
    hardened: bool,
    authorized: bool,
    pub(crate) thread_model: Option<String>,
    pub(super) audio_checked: bool,
    child: OwnedChild,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
    audio_dirs: Vec<TempDir>,
}

impl Session {
    /// Spawns the app-server and completes `initialize`.
    pub(crate) async fn start(checked: &super::discovery::ResolvedExe, instance: Option<u64>) -> Result<Self> {
        // The same executable can be signed into a different account by the
        // time the login probe completes. Launch only the profile we checked.
        require_checked_profile(checked, super::resolved_codex()).map_err(TextError)?;
        Self::launch_resolved(checked, instance, false, true).await
    }

    /// Starts a profile-isolated one-shot session without joining the shared
    /// Codex process pool or changing its configured profile.
    pub(crate) async fn start_for_profile(
        resolved: &super::discovery::ResolvedExe,
    ) -> Result<Self> {
        Self::launch_resolved(resolved, None, false, false).await
    }

    pub(super) async fn start_text(exe: &Path, instance: u64) -> Result<Self> {
        let resolved = super::resolved_codex().map_err(TextError)?;
        if resolved.path != exe { return Err(TextError(CliError::Unsafe).into()); }
        Self::launch_resolved(&resolved, Some(instance), true, true).await
    }

    pub(super) fn supports_text(&self) -> bool {
        self.hardened
    }

    async fn launch_resolved(
        resolved: &super::discovery::ResolvedExe,
        instance: Option<u64>,
        hardened: bool,
        track_in_pool: bool,
    ) -> Result<Self> {
        let identity = resolved.identity().map_err(TextError)?;
        let mut child = child::spawn_owned(&resolved, &launch_args(hardened), Purpose::Worker)
            .await.map_err(|_| anyhow!("Failed to start Codex app-server"))?;
        let id = track_in_pool.then(|| super::pool::spawned(
            crate::settings::CliKind::Codex,
            instance,
            child.pid,
            child.exited.clone(),
        ));
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            bail!("Codex app-server pipes unavailable");
        };
        let mut session = Self {
            executable: resolved.path.clone(),
            identity, hardened, authorized: false, audio_checked: false,
            thread_model: None,
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            audio_dirs: Vec::new(),
        };
        session
            .call(
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "aivorelay",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "capabilities": {
                        "experimentalApi": true,
                    },
                }),
            )
            .await?;
        send_rpc_message(&mut session.stdin, None, "initialized", json!({})).await?;
        if let Some(id) = id.filter(|_| instance.is_none()) { super::pool::one_shot_ready(id); }
        Ok(session)
    }

    pub(super) fn same_binary(&self) -> bool {
        super::resolved_codex().and_then(|e| e.identity()).as_ref() == Ok(&self.identity)
    }

    pub(super) async fn authorize_text(&mut self) -> Result<()> {
        if !self.supports_text() || !self.same_binary() { return Err(TextError(CliError::Unsafe).into()); }
        if !self.authorized {
            let exe = super::resolved_codex().map_err(TextError)?;
            super::CHECKS.text_capabilities(CliKind::Codex, &exe, &StatusRunner).await.map_err(TextError)?;
            let account = self.call("account/read", json!({"refreshToken":false})).await?;
            if account.pointer("/account/type").and_then(Value::as_str) != Some("chatgpt") {
                super::pool::text_auth_failed(crate::settings::CliKind::Codex);
                return Err(TextError(CliError::FoundNotSignedIn).into());
            }
            self.authorized = true;
        }
        Ok(())
    }

    pub(super) async fn start_text_thread(&mut self, spec: &SessionSpec) -> Result<String> {
        if !self.authorized { return Err(TextError(CliError::Unsafe).into()); }
        let result = self.call("thread/start", text_thread(&spec.model, &spec.instructions)).await?;
        self.thread_model = confirmed_model(&spec.model, &result).map_err(TextError)?;
        result.pointer("/thread/id").and_then(Value::as_str).filter(|s| !s.is_empty())
            .map(str::to_owned).ok_or_else(|| TextError(CliError::Protocol).into())
    }

    pub(crate) async fn run_text(&mut self, thread: &str, user: &str, fallback: bool,
        stream: bool, tx: &mpsc::Sender<Option<String>>) -> Result<(String, Option<std::time::Instant>), CliError>
    {
        if !self.authorized || !self.same_binary() { return Err(CliError::Unsafe); }
        let id = self.next_id;
        self.next_id += 1;
        send_rpc_message(&mut self.stdin, Some(id), "turn/start", text_turn(thread, user))
            .await.map_err(|_| CliError::Protocol)?;
        read_text(&mut self.reader, id, thread, fallback, stream, tx).await
    }

    /// True while the child process has not exited.
    pub(crate) fn is_alive(&mut self) -> bool {
        self.child.is_alive()
    }

    pub(super) fn exited(&self) -> tokio_util::sync::CancellationToken {
        self.child.exited.clone()
    }

    /// Starts a new ephemeral thread with `prompt` as its base instructions.
    pub(crate) async fn start_thread(&mut self, prompt: &str) -> Result<String> {
        let thread = self.call("thread/start", thread_start_params(Some(crate::url_security::ASTRA_MODEL), prompt)).await?;
        thread
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Codex app-server returned no thread id"))
    }

    /// Writes the recording to a fresh temporary directory and returns its path.
    pub(crate) fn attach_audio(&mut self, clip: &AudioClip) -> Result<String> {
        let dir = tempfile::Builder::new()
            .prefix("aivorelay-codex-audio-")
            .tempdir_in(&self.child.workdir)
            .map_err(|err| anyhow!("Failed to create temporary directory ({:?})", err.kind()))?;
        let audio_path = dir.path().join(clip.file_name());
        std::fs::write(&audio_path, clip.bytes())
            .map_err(|err| anyhow!("Failed to write temporary audio file ({:?})", err.kind()))?;
        let audio_path = audio_path
            .to_str()
            .ok_or_else(|| anyhow!("Temporary audio path is not valid UTF-8"))?
            .to_string();
        self.audio_dirs.push(dir);
        Ok(audio_path)
    }

    /// Deletes attached audio. Only call after the turn using it has completed.
    pub(crate) fn release_audio(&mut self) {
        self.audio_dirs.clear();
    }

    /// Submits one turn (text + local audio) and waits for its completion.
    /// With `fallback_ready`, repeated internal retries end the turn early so
    /// the caller can switch to its API fallback.
    pub(crate) async fn run_turn(
        &mut self,
        thread_id: &str,
        audio_path: &str,
        effort: &str,
        fast: bool,
        fallback_ready: bool,
    ) -> Result<String> {
        let id = self.next_id;
        self.next_id += 1;
        send_rpc_message(
            &mut self.stdin, Some(id),
            "turn/start",
            turn_start_params(thread_id, audio_path, effort, fast),
        )
        .await?;

        let error = match read_turn_result(&mut self.reader, thread_id, fallback_ready, id).await {
            Ok(transcript) => return Ok(transcript),
            Err(error) => error,
        };
        let error_text = error.to_string();
        let reason = error
            .downcast_ref::<TextError>()
            .map(|error| error.0)
            .or_else(|| crate::llm_dispatch::limit_kind(&error_text));
        if matches!(reason, Some(CliError::RateLimited | CliError::QuotaExceeded)) {
            if let Some(reset_at_ms) = lookup_rate_limit_reset(
                self.call("account/rateLimits/read", json!({})),
            ).await {
                return Err(CodexRateLimitReset { reason: reason.unwrap(), reset_at_ms, message: error_text }.into());
            }
        }
        Err(error)
    }

    /// Releases a finished thread so the process keeps no transcription context.
    pub(crate) async fn unsubscribe(&mut self, thread_id: &str) -> Result<()> {
        tokio::time::timeout(
            THREAD_RELEASE_TIMEOUT,
            self.call("thread/unsubscribe", json!({ "threadId": thread_id })),
        )
        .await
        .map_err(|_| anyhow!("Timed out releasing the Codex thread"))?
        .map(|_| ())
    }

    /// Stops the process, waits for it, then removes its directories.
    pub(crate) async fn shutdown(self) {
        let _ = self.child.shutdown().await;
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        #[cfg(test)]
        eprintln!("Codex RPC {method}");
        rpc_call(&mut self.stdin, &mut self.reader, id, method, params).await
    }
}

/// Notifications naming another thread (e.g. a released earlier one) are ignored.
/// An `error` notification after which Codex retries the turn on its own.
pub(crate) fn is_retry_notice(msg: &Value) -> bool {
    msg.pointer("/params/willRetry").and_then(Value::as_bool) == Some(true)
}

pub(crate) fn is_for_thread(msg: &Value, thread_id: &str) -> bool {
    match msg.pointer("/params/threadId").and_then(Value::as_str) {
        Some(other) => other == thread_id,
        None => true,
    }
}

async fn send_rpc_message(
    stdin: &mut ChildStdin,
    id: Option<u64>,
    method: &str,
    params: Value,
) -> Result<()> {
    let mut msg = json!({
        "method": method,
        "params": params,
    });
    if let Some(id) = id {
        msg["id"] = json!(id);
    }

    let encoded = serde_json::to_vec(&msg)
        .map_err(|_| anyhow!("Failed to serialize Codex RPC request"))?;
    child::write_frame(stdin, &encoded).await
        .map_err(|_| anyhow!("Failed to write to Codex app-server"))
}

async fn rpc_call(
    stdin: &mut ChildStdin,
    reader: &mut BufReader<ChildStdout>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value> {
    send_rpc_message(stdin, Some(id), method, params).await?;

    loop {
        let msg = read_json_line(reader).await?;
        check_event(&msg).map_err(TextError)?;
        if msg.get("id").and_then(Value::as_u64) == Some(id) {
            if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                if method == "account/read" { return Err(TextError(text_error(err)).into()); }
                let detail = sanitize_error_value(Some(err));
                if detail.is_empty() {
                    bail!("Codex RPC '{method}' failed");
                }
                bail!("Codex RPC '{method}' failed: {detail}");
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

fn reject_server_request(msg: &Value) -> Result<()> {
    if msg.get("id").is_some() && msg.get("method").is_some() {
        let req_method = msg
            .get("method")
            .and_then(Value::as_str)
            .map(sanitize_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        bail!("Codex requested disallowed action ({req_method})");
    }
    Ok(())
}

// Notifications may arrive before the turn/start reply. Replay them in wire
// order only after the caller has accepted the reply.
async fn await_turn_start(
    reader: &mut (impl AsyncBufRead + Unpin),
    id: u64,
    progress: Option<&mpsc::Sender<Option<String>>>,
) -> Result<(Value, VecDeque<Value>), CliError> {
    let mut early = VecDeque::new();
    let mut buffered = 0;
    loop {
        let msg = if progress.is_some() {
            child::read_frame(reader).await?
        } else {
            read_json_line(reader).await.map_err(|_| CliError::Protocol)?
        };
        check_event(&msg)?;
        if let Some(tx) = progress {
            tx.send(None).await.map_err(|_| CliError::Cancelled)?;
        }
        if msg["id"].as_u64() == Some(id) {
            return Ok((msg, early));
        }
        buffered += msg.to_string().len();
        if buffered > 4 * 1024 * 1024 || early.len() >= 4096 { return Err(CliError::Protocol); }
        early.push_back(msg);
    }
}

/// Reads app-server messages until the turn of `thread_id` completes. Only a
/// completed turn returns text; every other ending is an error.
pub(crate) async fn read_turn_result<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    thread_id: &str,
    fallback_ready: bool,
    start_id: u64,
) -> Result<String> {
    let (reply, mut early) = await_turn_start(reader, start_id, None).await.map_err(TextError)?;
    if !reply["error"].is_null() {
        let detail = sanitize_error_value(reply.get("error"));
        bail!("Codex RPC 'turn/start' failed: {detail}");
    }
    let mut out = String::new();
    let mut retry_notices = 0;
    let mut phases = std::collections::HashMap::<String, AnswerPhase>::new();
    loop {
        let msg = match early.pop_front() {
            Some(msg) => msg,
            None => read_json_line(reader).await?,
        };
        reject_server_request(&msg)?;
        if !is_for_thread(&msg, thread_id) {
            continue;
        }

        match msg.get("method").and_then(Value::as_str) {
            Some("error") if fallback_ready && is_retry_notice(&msg) => {
                retry_notices += 1;
                if retry_notices >= RETRY_NOTICES_BEFORE_FALLBACK {
                    let detail = sanitize_error_value(msg.pointer("/params/error"));
                    bail!("Codex kept retrying after an error: {detail}");
                }
            }
            Some("item/started") => {
                let item = &msg["params"]["item"];
                if item["type"] == "agentMessage" {
                    if let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) {
                        if id.len() > 256 || phases.len() >= 4096 {
                            bail!("Invalid Codex transcript item count or ID");
                        }
                        phases.entry(id.to_owned()).or_default().observe(item, false);
                    }
                }
            }
            Some("item/completed") => {
                let Some(item) = msg.pointer("/params/item") else {
                    continue;
                };
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                if item_type == "agentMessage" {
                    let mut phase = item["id"].as_str()
                        .and_then(|id| phases.remove(id)).unwrap_or_default();
                    phase.observe(item, true);
                    if phase != AnswerPhase::Final { continue; }
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            if !out.is_empty() {
                                out.push(' ');
                            }
                            child::append_answer(&mut out, text)
                                .map_err(|_| anyhow!("Codex transcript too large"))?;
                        }
                    }
                } else if is_disallowed_tool_item(item_type) {
                    bail!(
                        "Codex attempted disallowed tool activity ({})",
                        sanitize_text(item_type)
                    );
                }
            }
            Some("turn/completed") => {
                let turn = msg.pointer("/params/turn");
                let status = turn
                    .and_then(|t| t.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if interrupted(status) {
                    return Err(TextError(CliError::Cancelled).into());
                }
                if status != "completed" {
                    let safe_status = sanitize_text(status);
                    let detail = sanitize_error_value(turn.and_then(|t| t.get("error")));
                    if detail.is_empty() {
                        bail!("Codex transcription failed (status: {safe_status})");
                    }
                    bail!("Codex transcription failed (status: {safe_status}): {detail}");
                }
                return Ok(out.trim().to_string());
            }
            _ => {}
        }
    }
}

async fn read_json_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Value> {
    loop {
        let line = child::read_line_bounded(reader).await
            .map_err(|_| anyhow!("Codex app-server exited unexpectedly or exceeded the frame limit"))?;
        if !line.iter().all(u8::is_ascii_whitespace) {
            return serde_json::from_slice(&line)
                .map_err(|_| anyhow!("Codex app-server returned malformed JSON"));
        }
    }
}

fn is_disallowed_tool_item(item_type: &str) -> bool {
    item_type.ends_with("Call")
        || matches!(item_type, "commandExecution" | "fileChange" | "webSearch")
}

fn sanitize_error_value(value: Option<&Value>) -> String {
    let Some(val) = value.filter(|v| !v.is_null()) else {
        return String::new();
    };
    let extracted = if let Some(text) = val.as_str() {
        text.to_string()
    } else {
        parse_provider_error_value(val, "", None)
    };
    sanitize_text(&extracted)
}

fn sanitize_text(raw: &str) -> String {
    let stripped = strip_ansi_and_controls(raw);
    let redacted = redact_tokens(&redact_secrets(&stripped, None));
    truncate_chars(&redacted, MAX_ERROR_CHARS)
}

fn strip_ansi_and_controls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch.is_control() {
            if matches!(ch, '\n' | '\r' | '\t') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn redact_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_was_bearer = false;

    for (idx, word) in input.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let trimmed = word.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}')
        });
        if prev_was_bearer
            || trimmed.starts_with("sk-")
            || trimmed.starts_with("sess-")
            || (trimmed.starts_with("eyJ") && trimmed.matches('.').count() >= 2)
        {
            out.push_str("[REDACTED]");
            prev_was_bearer = false;
        } else {
            out.push_str(word);
            prev_was_bearer = trimmed.eq_ignore_ascii_case("bearer");
        }
    }
    out
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// `serviceTierForTurn` applies to this turn only, so a warm thread prepared
/// before the user changed Fast mode still follows the current setting.
pub(crate) fn turn_start_params(thread_id: &str, audio_path: &str, effort: &str, fast: bool) -> Value {
    let mut params = json!({
        "threadId": thread_id,
        "input": [
            { "type": "text", "text": "Transcribe the audio verbatim." },
            { "type": "localAudio", "path": audio_path },
        ],
        "effort": effort,
    });
    if fast {
        params["serviceTierForTurn"] = json!("priority");
    }
    params
}

pub(crate) fn thread_start_params(model: Option<&str>, prompt: &str) -> Value {
    let mut params = json!({
        "ephemeral": true,
        "baseInstructions": prompt,
        "approvalPolicy": "never",
        "sandbox": "read-only",
        "environments": [],
        "config": {
            "web_search": "disabled",
            "project_doc_max_bytes": 0,
        },
        "useSearchMcp": false,
    });
    if let Some(model) = model { params["model"] = json!(model); }
    params
}

fn confirmed_model(requested: &str, result: &Value) -> Result<Option<String>, CliError> {
    let actual = result["model"].as_str().and_then(|id| super::catalog::model_id(id).ok());
    if requested != "default" && actual != Some(requested) {
        return Err(CliError::Unsafe);
    }
    Ok(actual.map(str::to_owned))
}

fn text_thread(model: &str, instructions: &str) -> Value {
    let mut params = thread_start_params((model != "default").then_some(model), instructions);
    params["dynamicTools"] = json!([]);
    params
}

fn text_turn(thread: &str, user: &str) -> Value {
    json!({"threadId":thread,"input":[{"type":"text","text":user}]})
}

fn check_event(msg: &Value) -> Result<(), CliError> {
    if !msg.is_object() || (msg.get("id").is_none() && !msg["method"].is_string()) {
        return Err(CliError::Protocol);
    }
    let method = msg["method"].as_str().unwrap_or_default();
    if (msg.get("id").is_some() && msg.get("method").is_some())
        || msg.pointer("/params/item/type").and_then(Value::as_str).is_some_and(is_disallowed_tool_item)
        || msg.pointer("/params/turn/items").and_then(Value::as_array).is_some_and(|items|
            items.iter().any(|i| i["type"].as_str().is_some_and(is_disallowed_tool_item)))
        || ["item/commandExecution", "item/fileChange", "item/mcpToolCall", "item/dynamicTool", "hook/"]
            .iter().any(|prefix| method.starts_with(prefix))
    {
        return Err(CliError::Unsafe);
    }
    Ok(())
}

fn interrupted(status: &str) -> bool {
    matches!(status, "interrupted" | "cancelled" | "canceled")
}

fn text_error(value: &Value) -> CliError {
    let message = value.to_string().to_ascii_lowercase();
    if message.contains("unauthorized") || message.contains("not logged in") || message.contains("401") {
        super::pool::text_auth_failed(crate::settings::CliKind::Codex);
        return CliError::FoundNotSignedIn;
    }
    if let Some(limit) = crate::llm_dispatch::limit_kind(&message) { return limit; }
    // App-server error variants observed in pingdotgg/t3code@5ad3975, CodexAdapter.ts (MIT).
    let info = &value["codexErrorInfo"];
    if info == "rateLimitExceeded" || info.get("rateLimitExceeded").is_some()
        || info["responseTooManyFailedAttempts"]["httpStatusCode"] == 429
    {
        return CliError::RateLimited;
    }
    CliError::Protocol
}

#[derive(Default, PartialEq, Eq)]
enum AnswerPhase {
    #[default]
    Pending,
    Commentary,
    Final,
}

impl AnswerPhase {
    fn observe(&mut self, item: &Value, completed: bool) {
        // A completion can omit the phase announced at item/started.
        // Older Codex versions also send unphased completed answers.
        if item["phase"] == "commentary" {
            *self = Self::Commentary;
        } else if *self != Self::Commentary
            && (item["phase"] == "final_answer" || (completed && item["phase"].is_null()))
        {
            *self = Self::Final;
        }
    }
}

#[derive(Default)]
struct Item {
    text: String,
    sent: usize,
    phase: AnswerPhase,
    completed: bool,
}

async fn read_text(reader: &mut (impl AsyncBufRead + Unpin), id: u64, thread: &str,
    fallback: bool, stream: bool, tx: &mpsc::Sender<Option<String>>)
    -> Result<(String, Option<std::time::Instant>), CliError>
{
    let (reply, mut early) = await_turn_start(reader, id, Some(tx)).await?;
    if !reply["error"].is_null() { return Err(text_error(&reply["error"])); }
    let turn = reply["result"]["turn"]["id"].as_str().filter(|v| !v.is_empty())
        .ok_or(CliError::Protocol)?;
    let mut items = std::collections::HashMap::<String, Item>::new();
    let mut answer = String::new();
    let mut first = None;
    let mut retries = 0;
    let mut total = 0;
    loop {
        let msg = if let Some(msg) = early.pop_front() {
            msg
        } else {
            let msg = child::read_frame(reader).await?;
            check_event(&msg)?;
            tx.send(None).await.map_err(|_| CliError::Cancelled)?;
            msg
        };
        let p = &msg["params"];
        if p["threadId"] != thread || p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str()) != Some(turn) {
            continue;
        }
        let method = msg["method"].as_str().ok_or(CliError::Protocol)?;
        match method {
            "error" if is_retry_notice(&msg) => {
                retries += 1;
                if fallback && retries >= RETRY_NOTICES_BEFORE_FALLBACK { return Err(CliError::RetryLimit); }
            }
            "error" => return Err(text_error(&p["error"])),
            "turn/completed" => {
                if interrupted(p["turn"]["status"].as_str().unwrap_or_default()) {
                    return Err(CliError::Cancelled);
                }
                if p["turn"]["status"] != "completed" { return Err(text_error(&p["turn"]["error"])); }
                if items.values().any(|i| !i.completed) { return Err(CliError::Protocol); }
                if answer.trim().is_empty() { return Err(CliError::Empty); }
                return Ok((answer, first));
            }
            "item/started" | "item/completed" | "item/agentMessage/delta" => {
                let delta = method == "item/agentMessage/delta";
                let item = &p["item"];
                if !delta && item["type"] != "agentMessage" { continue; }
                let key = if delta { &p["itemId"] } else { &item["id"] };
                let key = key.as_str().filter(|s| !s.is_empty()).ok_or(CliError::Protocol)?;
                if key.len() > 256 || items.len() >= 4096 { return Err(CliError::Protocol); }
                let entry = items.entry(key.to_owned()).or_default();
                if entry.completed { return Err(CliError::Protocol); }
                let before = entry.text.len();
                if delta {
                    child::append_answer(&mut entry.text, p["delta"].as_str().ok_or(CliError::Protocol)?)?;
                } else {
                    entry.phase.observe(item, method == "item/completed");
                    if method == "item/completed" {
                        entry.completed = true;
                        let full = item["text"].as_str().ok_or(CliError::Protocol)?;
                        if !full.starts_with(&entry.text) { return Err(CliError::Protocol); }
                        entry.text = full.to_owned();
                        if entry.phase == AnswerPhase::Commentary && entry.sent > 0 {
                            return Err(CliError::Protocol);
                        }
                    }
                }
                total += entry.text.len() - before;
                if total > 4 * 1024 * 1024 { return Err(CliError::Protocol); }
                if entry.phase == AnswerPhase::Final && entry.sent < entry.text.len() {
                    let piece = &entry.text[entry.sent..];
                    child::append_answer(&mut answer, piece)?;
                    if stream {
                        first.get_or_insert_with(std::time::Instant::now);
                        tx.send(Some(piece.to_owned())).await.map_err(|_| CliError::Cancelled)?;
                    }
                    entry.sent = entry.text.len();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stalled_reset_lookup_falls_back_to_configured_cooldown() {
        let started = tokio::time::Instant::now();
        assert_eq!(lookup_rate_limit_reset(std::future::pending()).await, None);
        assert_eq!(started.elapsed(), RATE_LIMIT_LOOKUP_TIMEOUT);
        assert_eq!(lookup_rate_limit_reset(async { Err(anyhow!("unavailable")) }).await, None);
    }

    #[test]
    fn login_does_not_authorize_another_profile_of_the_same_installation() {
        use super::super::{discovery::{CliSource, ResolvedExe}, profiles::Profile};
        let checked = ResolvedExe {
            path: "codex.exe".into(), source: CliSource::Manual,
            profile: Some(Profile { key: "CODEX_HOME", path: "first".into() }),
        };
        assert_eq!(require_checked_profile(&checked, Ok(checked.clone())), Ok(()));
        let mut changed = checked.clone();
        changed.profile.as_mut().unwrap().path = "second".into();
        assert_eq!(require_checked_profile(&checked, Ok(changed)), Err(CliError::Cancelled));
        assert_eq!(require_checked_profile(&checked, Err(CliError::ProfileUnavailable)), Err(CliError::Cancelled));
    }

    #[test]
    fn structured_limits_require_a_limit_code_or_exhausted_429() {
        for info in [json!("rateLimitExceeded"), json!({"rateLimitExceeded":{}}),
            json!({"responseTooManyFailedAttempts":{"httpStatusCode":429}})] {
            assert_eq!(text_error(&json!({"codexErrorInfo":info})), CliError::RateLimited);
        }
        assert_eq!(text_error(&json!({"codexErrorInfo":"usageLimitExceeded"})), CliError::QuotaExceeded);
        let failed = json!({"codexErrorInfo":{"responseTooManyFailedAttempts":{"httpStatusCode":503}}});
        assert_eq!(text_error(&failed), CliError::Protocol);
    }

    #[test]
    fn rate_limit_reset_uses_only_a_future_exhausted_codex_window() {
        let response = json!({
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": { "usedPercent": 100, "resetsAt": 1_700_100_000 },
                    "secondary": { "usedPercent": 42, "resetsAt": 1_700_200_000 }
                },
                "other": { "primary": { "usedPercent": 100, "resetsAt": 1_700_100_001 } }
            }
        });
        assert_eq!(codex_rate_limit_reset_ms(&response, 1_700_000_000), Some(1_700_100_000_000));
        assert_eq!(codex_rate_limit_reset_ms(&response, 1_700_100_000), None);

        let incomplete = json!({
            "rateLimits": {
                "primary": { "usedPercent": 99, "resetsAt": 1_700_100_000 },
                "secondary": { "usedPercent": 99, "resetsAt": 1_700_200_000 }
            }
        });
        assert_eq!(codex_rate_limit_reset_ms(&incomplete, 1_700_000_000), None);

        let both_exhausted = json!({
            "rateLimits": {
                "primary": { "usedPercent": 100, "resetsAt": 1_700_100_000 },
                "secondary": { "usedPercent": 100, "resetsAt": 1_700_200_000 }
            }
        });
        assert_eq!(codex_rate_limit_reset_ms(&both_exhausted, 1_700_000_000), Some(1_700_200_000_000));
    }

    #[test]
    fn thread_model_precedes_turn() {
        let reply = json!({"model":"chosen"});
        assert_eq!(confirmed_model("chosen", &reply).unwrap().as_deref(), Some("chosen"));
        assert_eq!(confirmed_model("default", &reply).unwrap().as_deref(), Some("chosen"));
        assert_eq!(confirmed_model("default", &Value::Null), Ok(None));
        assert_eq!(confirmed_model("other", &reply), Err(CliError::Unsafe));
        assert_eq!(confirmed_model("chosen", &Value::Null), Err(CliError::Unsafe));
    }

    #[test]
    fn text_contract() {
        let p = text_thread("default", "instructions");
        assert!(p.get("model").is_none());
        assert_eq!(p["ephemeral"], true);
        assert_eq!(p["dynamicTools"], json!([]));
        assert_eq!(text_thread("custom", "prompt")["model"], "custom");
        assert_eq!(text_turn("t", "abc"), json!({"threadId":"t","input":[{"type":"text","text":"abc"}]}));
        assert!(launch_args(true).contains(&r#"history.persistence="none""#.into()));
        let hardened = launch_args(true);
        for key in ["codex_hooks", "hooks", "connectors", "apps", "plugins"] {
            let setting = std::ffi::OsString::from(format!("features.{key}=false"));
            assert!(hardened.windows(2).any(|pair| pair[0] == "-c" && pair[1] == setting));
        }
        assert_eq!(launch_args(false), vec![std::ffi::OsString::from("app-server")]);
    }

    async fn fixture(lines: &[Value]) -> Result<String, CliError> {
        let mut bytes = String::new();
        for line in lines { bytes.push_str(&format!("{line}\n")); }
        let (tx, mut rx) = mpsc::channel(32);
        let (answer, _) = read_text(&mut bytes.as_bytes(), 1, "t", true, true, &tx).await?;
        let mut stream = String::new();
        while let Ok(piece) = rx.try_recv() { stream.push_str(&piece.unwrap_or_default()); }
        assert_eq!(stream, answer);
        Ok(answer)
    }

    fn event(method: &str, mut params: Value) -> Value {
        params["threadId"] = json!("t");
        params["turnId"] = json!("v");
        json!({"method":method,"params":params})
    }

    #[tokio::test]
    async fn early_deltas_and_final_suffix() {
        let mut lines = [
            event("item/agentMessage/delta", json!({"itemId":"i","delta":"a"})),
            json!({"id":1,"result":{"turn":{"id":"v"}}}),
            event("item/completed", json!({"item":{"type":"agentMessage","id":"j","phase":"commentary","text":"omit"}})),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"other","status":"failed"}}}),
            event("item/started", json!({"item":{"type":"agentMessage","id":"i","phase":"final_answer"}})),
            event("item/completed", json!({"item":{"type":"agentMessage","id":"i","text":"abc"}})),
            event("turn/completed", json!({"turn":{"id":"v","status":"completed"}})),
        ];
        assert_eq!(fixture(&lines).await.unwrap(), "abc");
        let mut commentary = lines.to_vec();
        commentary.insert(2, event("item/started", json!({"item":{"type":"agentMessage","id":"j","phase":"commentary"}})));
        commentary[3]["params"]["item"]["phase"] = Value::Null;
        assert_eq!(fixture(&commentary).await.unwrap(), "abc");
        assert_eq!(fixture(&lines[..6]).await, Err(CliError::Protocol));
        lines[5]["params"]["item"]["text"] = json!("conflict");
        assert_eq!(fixture(&lines).await, Err(CliError::Protocol));
    }

    #[tokio::test]
    async fn interrupted_turns_do_not_request_paid_retries() {
        for status in ["interrupted", "cancelled", "canceled"] {
            let lines = [
                event("turn/completed", json!({"turn":{"id":"v","status":status}})),
                json!({"id":1,"result":{"turn":{"id":"v"}}}),
            ];
            assert_eq!(fixture(&lines).await, Err(CliError::Cancelled));
            let script = format!("{}\n{}\n", lines[0], lines[1]);
            let error = read_turn_result(&mut script.as_bytes(), "t", true, 1).await.unwrap_err();
            assert_eq!(error.downcast_ref::<TextError>().unwrap().0, CliError::Cancelled);
        }
    }

    #[tokio::test]
    async fn tools_and_retries() {
        assert_eq!(fixture(&[json!({"id":1,"method":"approval"})]).await, Err(CliError::Unsafe));
        assert_eq!(fixture(&[event("item/started", json!({"item":{"type":"commandExecution"}}))]).await,
            Err(CliError::Unsafe));
        let retry = event("error", json!({"willRetry":true}));
        assert_eq!(fixture(&[retry.clone(), retry, json!({"id":1,"result":{"turn":{"id":"v"}}})]).await,
            Err(CliError::RetryLimit));
    }
}
