use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use super::child::{self, OwnedChild, Purpose, StatusRunner};
use super::status::Runner;
use super::{catalog::{self, CliError}, pool::SessionSpec};
use crate::settings::CliKind;
use tokio::sync::mpsc;

#[derive(Debug)]
pub(crate) struct TextError(pub CliError);

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "Codex {:?}", self.0) }
}

impl std::error::Error for TextError {}

// Candidate for codex-cli 0.178.0. Activate only after effective isolation is verified.
fn launch_args(hardened: bool) -> Vec<std::ffi::OsString> {
    let mut args = vec!["app-server".into()];
    if hardened {
        args.push("--stdio".into());
        for setting in ["features.shell_tool=false", "features.hooks=false", "features.multi_agent=false",
            "features.plugins=false", "apps._default.enabled=false", "mcp_servers={}", r#"history.persistence="none""#] {
            args.extend(["-c".into(), setting.into()]);
        }
    }
    args
}

use crate::managers::astra_stt::codex::{thread_start_params, turn_start_params};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncBufRead, BufReader};
use tokio::process::{ChildStdin, ChildStdout};

use crate::managers::provider_error::{parse_provider_error_value, redact_secrets};

const LOGIN_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const THREAD_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ERROR_CHARS: usize = 250;
/// With an API fallback ready, Codex is abandoned at this many "error, will
/// retry" notices: one quick recovery is allowed, repeated failures are not.
const RETRY_NOTICES_BEFORE_FALLBACK: u32 = 2;

pub(crate) fn codex_path() -> Result<PathBuf> {
    crate::managers::subscription_cli::resolve_codex().map_err(|error| match error {
        crate::managers::subscription_cli::catalog::CliError::NotFound =>
            anyhow!("Codex CLI was not found. Install @openai/codex and sign in with ChatGPT."),
        _ => anyhow!("Codex CLI is not runnable. Check the selected executable."),
    })
}

pub(crate) async fn check_login() -> Result<()> {
    let exe = codex_path()?;
    check_login_with(&exe).await
}

pub(crate) async fn check_login_with(exe: &Path) -> Result<()> {
    let output = tokio::time::timeout(LOGIN_STATUS_TIMEOUT, StatusRunner.run(exe, &["login", "status"]))
        .await
        .map_err(|_| anyhow!("Timed out checking Codex login status"))?
        .map_err(|_| anyhow!("Failed to run Codex login status"))?;
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    let lower = combined.to_ascii_lowercase();

    if output.code == Some(0) && lower.contains("chatgpt") && !lower.contains("not logged in") {
        return Ok(());
    }

    if output.code == Some(0) {
        bail!("Codex requires a ChatGPT login. Run `codex login` and sign in with ChatGPT.");
    }

    let detail = sanitize_text(&combined);
    if detail.is_empty() {
        bail!("Codex is not logged in with ChatGPT. Run `codex login` and sign in with ChatGPT.");
    }
    bail!(
        "Codex is not logged in with ChatGPT ({detail}). Run `codex login` and sign in with ChatGPT."
    );
}

/// One `codex app-server` child owned by AIVORelay.
///
/// The process runs in its own empty temporary working directory; each turn's
/// audio lives in a subdirectory. The supervisor retains the parent directory
/// through process exit, including when a request is dropped.
pub(crate) struct Session {
    pub(crate) executable: PathBuf,
    identity: Option<super::discovery::Identity>,
    authorized: bool,
    pub(super) audio_checked: bool,
    child: OwnedChild,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
    audio_dirs: Vec<TempDir>,
}

impl Session {
    /// Spawns the app-server and completes `initialize`.
    pub(crate) async fn start(exe: &Path, instance: Option<u64>) -> Result<Self> {
        let hardened = catalog::released(CliKind::Codex);
        let identity = if hardened {
            let resolved = super::resolved_codex().map_err(TextError)?;
            if resolved.path != exe { return Err(TextError(CliError::Unsafe).into()); }
            Some(resolved.identity().map_err(TextError)?)
        } else { None };
        let mut child = child::spawn_owned(exe, &launch_args(hardened), Purpose::Worker)
            .await.map_err(|_| anyhow!("Failed to start Codex app-server"))?;
        let id = super::pool::spawned(crate::settings::CliKind::Codex, instance, child.pid, child.exited.clone());
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            bail!("Codex app-server pipes unavailable");
        };
        let mut session = Self {
            executable: exe.to_owned(),
            identity, authorized: false, audio_checked: false,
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
        if instance.is_none() { super::pool::one_shot_ready(id); }
        Ok(session)
    }

    pub(super) fn same_binary(&self) -> bool {
        self.identity.as_ref().is_none_or(|id| super::resolved_codex().and_then(|e| e.identity()).as_ref() == Ok(id))
    }

    pub(super) async fn authorize_text(&mut self) -> Result<()> {
        if self.identity.is_none() || !self.same_binary() { return Err(TextError(CliError::Unsafe).into()); }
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
        let thread = self.call("thread/start", thread_start_params(prompt)).await?;
        thread
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Codex app-server returned no thread id"))
    }

    /// Writes the recording to a fresh temporary directory and returns its path.
    pub(crate) fn attach_audio(&mut self, wav: &[u8]) -> Result<String> {
        let dir = tempfile::Builder::new()
            .prefix("aivorelay-codex-audio-")
            .tempdir_in(&self.child.workdir)
            .map_err(|err| anyhow!("Failed to create temporary directory ({:?})", err.kind()))?;
        let audio_path = dir.path().join("audio.wav");
        std::fs::write(&audio_path, wav)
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
        self.call(
            "turn/start",
            turn_start_params(thread_id, audio_path, effort, fast),
        )
        .await?;

        read_turn_result(&mut self.reader, thread_id, fallback_ready).await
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

/// Reads app-server messages until the turn of `thread_id` completes. Only a
/// completed turn returns text; every other ending is an error.
pub(crate) async fn read_turn_result<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    thread_id: &str,
    fallback_ready: bool,
) -> Result<String> {
    let mut out = String::new();
    let mut retry_notices = 0;
    loop {
        let msg = read_json_line(reader).await?;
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
            Some("item/completed") => {
                let Some(item) = msg.pointer("/params/item") else {
                    continue;
                };
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                if item_type == "agentMessage" {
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
        parse_provider_error_value(val, "")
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

fn text_thread(model: &str, instructions: &str) -> Value {
    let mut params = thread_start_params(instructions);
    params["dynamicTools"] = json!([]);
    if model == "default" {
        params.as_object_mut().unwrap().remove("model");
    } else {
        params["model"] = json!(model);
    }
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

fn text_error(value: &Value) -> CliError {
    let message = value.to_string().to_ascii_lowercase();
    if message.contains("unauthorized") || message.contains("not logged in") || message.contains("401") {
        super::pool::text_auth_failed(crate::settings::CliKind::Codex);
        return CliError::FoundNotSignedIn;
    }
    crate::llm_dispatch::limit_kind(&message).unwrap_or(CliError::Protocol)
}

#[derive(Default)]
struct Item {
    text: String,
    sent: usize,
    final_answer: bool,
    commentary: bool,
    completed: bool,
}

async fn read_text(reader: &mut (impl AsyncBufRead + Unpin), id: u64, thread: &str,
    fallback: bool, stream: bool, tx: &mpsc::Sender<Option<String>>)
    -> Result<(String, Option<std::time::Instant>), CliError>
{
    let mut early = std::collections::VecDeque::new();
    let mut buffered = 0;
    let mut turn = None;
    let mut items = std::collections::HashMap::<String, Item>::new();
    let mut answer = String::new();
    let mut first = None;
    let mut retries = 0;
    let mut total = 0;
    loop {
        let msg = if turn.is_some() && !early.is_empty() {
            early.pop_front().unwrap()
        } else {
            let msg = child::read_frame(reader).await?;
            check_event(&msg)?;
            tx.send(None).await.map_err(|_| CliError::Cancelled)?;
            msg
        };
        if turn.is_none() {
            if msg["id"].as_u64() == Some(id) {
                if !msg["error"].is_null() { return Err(text_error(&msg["error"])); }
                turn = Some(msg["result"]["turn"]["id"].as_str().filter(|v| !v.is_empty())
                    .ok_or(CliError::Protocol)?.to_owned());
            } else {
                buffered += msg.to_string().len();
                if buffered > 4 * 1024 * 1024 || early.len() >= 4096 { return Err(CliError::Protocol); }
                early.push_back(msg);
            }
            continue;
        }
        let p = &msg["params"];
        if p["threadId"] != thread || p["turnId"].as_str().or_else(|| p["turn"]["id"].as_str()) != turn.as_deref() {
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
                    if item["phase"] == "commentary" { entry.commentary = true; }
                    if item["phase"] == "final_answer" { entry.final_answer = true; }
                    if method == "item/completed" {
                        entry.completed = true;
                        let full = item["text"].as_str().ok_or(CliError::Protocol)?;
                        if !full.starts_with(&entry.text) { return Err(CliError::Protocol); }
                        entry.text = full.to_owned();
                        if item["phase"].is_null() { entry.final_answer = true; }
                        if entry.commentary {
                            if entry.sent > 0 { return Err(CliError::Protocol); }
                            entry.final_answer = false;
                        }
                    }
                }
                total += entry.text.len() - before;
                if total > 4 * 1024 * 1024 { return Err(CliError::Protocol); }
                if !entry.commentary && entry.final_answer && entry.sent < entry.text.len() {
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

    #[test]
    fn text_contract() {
        let p = text_thread("default", "instructions");
        assert!(p.get("model").is_none());
        assert_eq!(p["ephemeral"], true);
        assert_eq!(p["dynamicTools"], json!([]));
        assert_eq!(text_thread("custom", "prompt")["model"], "custom");
        assert_eq!(text_turn("t", "abc"), json!({"threadId":"t","input":[{"type":"text","text":"abc"}]}));
        assert!(launch_args(true).contains(&r#"history.persistence="none""#.into()));
        assert_eq!(launch_args(false).len(), 1);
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
    async fn tools_and_retries() {
        assert_eq!(fixture(&[json!({"id":1,"method":"approval"})]).await, Err(CliError::Unsafe));
        assert_eq!(fixture(&[event("item/started", json!({"item":{"type":"commandExecution"}}))]).await,
            Err(CliError::Unsafe));
        let retry = event("error", json!({"willRetry":true}));
        assert_eq!(fixture(&[retry.clone(), retry, json!({"id":1,"result":{"turn":{"id":"v"}}})]).await,
            Err(CliError::RetryLimit));
    }
}
