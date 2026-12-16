use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::managers::provider_error::{parse_provider_error_value, redact_secrets};
use crate::url_security::ASTRA_MODEL;

const LOGIN_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const THREAD_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const CHILD_EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ERROR_CHARS: usize = 250;
/// With an API fallback ready, Codex is abandoned at this many "error, will
/// retry" notices: one quick recovery is allowed, repeated failures are not.
const RETRY_NOTICES_BEFORE_FALLBACK: u32 = 2;

pub(crate) fn codex_path() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        resolve_codex_windows()
    }
    #[cfg(not(windows))]
    {
        resolve_codex_unix()
    }
}

pub(crate) async fn check_login() -> Result<()> {
    let exe = codex_path()?;
    check_login_with(&exe).await
}

/// One-shot transcription: fresh app-server, one ephemeral thread, then shutdown.
/// Used outside dictation (file transcription, benchmark, retries).
pub(super) async fn transcribe(
    wav: &[u8],
    prompt: &str,
    effort: &str,
    fast: bool,
    fallback_ready: bool,
) -> Result<String> {
    if wav.is_empty() {
        bail!("Audio input is empty");
    }

    let exe = codex_path()?;
    check_login_with(&exe).await?;

    let mut session = Session::start(&exe).await?;
    let result = async {
        let thread_id = session.start_thread(prompt).await?;
        let audio_path = session.attach_audio(wav)?;
        session
            .run_turn(&thread_id, &audio_path, effort, fast, fallback_ready)
            .await
    }
    .await;
    // Ends the process before its working directory and audio are removed.
    session.shutdown().await;
    result
}

pub(super) async fn check_login_with(exe: &Path) -> Result<()> {
    let mut command = Command::new(exe);
    command
        .args(["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_window(&mut command);

    let output = tokio::time::timeout(LOGIN_STATUS_TIMEOUT, command.output())
        .await
        .map_err(|_| anyhow!("Timed out checking Codex login status"))?
        .map_err(|err| anyhow!("Failed to run Codex login status ({:?})", err.kind()))?;

    // Codex prints login status to stderr (and may use stdout in other builds).
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let lower = combined.to_ascii_lowercase();

    if output.status.success() && lower.contains("chatgpt") && !lower.contains("not logged in") {
        return Ok(());
    }

    if output.status.success() {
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
/// audio lives in a separate temporary directory. Both are removed only after
/// the process has exited, also when the session is dropped mid-request.
pub(super) struct Session {
    child: Option<Child>,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
    workdir: Option<TempDir>,
    audio_dirs: Vec<TempDir>,
}

impl Session {
    /// Spawns the app-server and completes `initialize`.
    pub(super) async fn start(exe: &Path) -> Result<Self> {
        let workdir = tempfile::Builder::new()
            .prefix("aivorelay-codex-")
            .tempdir()
            .map_err(|err| anyhow!("Failed to create temporary directory ({:?})", err.kind()))?;

        let mut command = Command::new(exe);
        command
            .arg("app-server")
            .current_dir(workdir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        hide_window(&mut command);

        let mut child = command
            .spawn()
            .map_err(|err| anyhow!("Failed to start Codex app-server ({:?})", err.kind()))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill().await;
            bail!("Codex app-server pipes unavailable");
        };

        let mut session = Self {
            child: Some(child),
            stdin,
            reader: BufReader::new(stdout),
            next_id: 1,
            workdir: Some(workdir),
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
        Ok(session)
    }

    /// True while the child process has not exited.
    pub(super) fn is_alive(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// Starts a new ephemeral thread with `prompt` as its base instructions.
    pub(super) async fn start_thread(&mut self, prompt: &str) -> Result<String> {
        let thread = self.call("thread/start", thread_start_params(prompt)).await?;
        thread
            .pointer("/thread/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Codex app-server returned no thread id"))
    }

    /// Writes the recording to a fresh temporary directory and returns its path.
    pub(super) fn attach_audio(&mut self, wav: &[u8]) -> Result<String> {
        let dir = tempfile::Builder::new()
            .prefix("aivorelay-codex-audio-")
            .tempdir()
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
    pub(super) fn release_audio(&mut self) {
        self.audio_dirs.clear();
    }

    /// Submits one turn (text + local audio) and waits for its completion.
    /// With `fallback_ready`, repeated internal retries end the turn early so
    /// the caller can switch to its API fallback.
    pub(super) async fn run_turn(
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
    pub(super) async fn unsubscribe(&mut self, thread_id: &str) -> Result<()> {
        tokio::time::timeout(
            THREAD_RELEASE_TIMEOUT,
            self.call("thread/unsubscribe", json!({ "threadId": thread_id })),
        )
        .await
        .map_err(|_| anyhow!("Timed out releasing the Codex thread"))?
        .map(|_| ())
    }

    /// Stops the process, waits for it, then removes its directories.
    pub(super) async fn shutdown(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
        }
        self.audio_dirs.clear();
        self.workdir.take();
    }

    /// Synchronous shutdown for app exit: kill, wait briefly, remove directories.
    pub(super) fn kill_now(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            for _ in 0..25 {
                if !matches!(child.try_wait(), Ok(None)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        self.audio_dirs.clear();
        self.workdir.take();
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        rpc_call(&mut self.stdin, &mut self.reader, id, method, params).await
    }
}

impl Drop for Session {
    /// Dropped mid-request (timeout, cancel, error): kill now and remove the
    /// directories once the process has exited, so Windows can delete them.
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let _ = child.start_kill();
        let dirs = (self.workdir.take(), std::mem::take(&mut self.audio_dirs));
        tauri::async_runtime::spawn(async move {
            let _ = tokio::time::timeout(CHILD_EXIT_TIMEOUT, child.wait()).await;
            drop(dirs);
        });
    }
}

/// `serviceTierForTurn` applies to this turn only, so a warm thread prepared
/// before the user changed Fast mode still follows the current setting.
fn turn_start_params(thread_id: &str, audio_path: &str, effort: &str, fast: bool) -> Value {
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

fn thread_start_params(prompt: &str) -> Value {
    json!({
        "model": ASTRA_MODEL,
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
    })
}

/// Notifications naming another thread (e.g. a released earlier one) are ignored.
/// An `error` notification after which Codex retries the turn on its own.
fn is_retry_notice(msg: &Value) -> bool {
    msg.pointer("/params/willRetry").and_then(Value::as_bool) == Some(true)
}

fn is_for_thread(msg: &Value, thread_id: &str) -> bool {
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

    let mut encoded = serde_json::to_string(&msg)
        .map_err(|_| anyhow!("Failed to serialize Codex RPC request"))?;
    encoded.push('\n');

    stdin
        .write_all(encoded.as_bytes())
        .await
        .map_err(|err| anyhow!("Failed to write to Codex app-server ({:?})", err.kind()))?;
    stdin
        .flush()
        .await
        .map_err(|err| anyhow!("Failed to flush Codex app-server input ({:?})", err.kind()))?;
    Ok(())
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
        if msg.get("id").and_then(Value::as_u64) == Some(id) {
            if let Some(err) = msg.get("error").filter(|v| !v.is_null()) {
                let detail = sanitize_error_value(Some(err));
                if detail.is_empty() {
                    bail!("Codex RPC '{method}' failed");
                }
                bail!("Codex RPC '{method}' failed: {detail}");
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }

        reject_server_request(&msg)?;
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
async fn read_turn_result<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    thread_id: &str,
    fallback_ready: bool,
) -> Result<String> {
    let mut out = Vec::new();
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
                            out.push(text.to_string());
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
                return Ok(out.join(" ").trim().to_string());
            }
            _ => {}
        }
    }
}

async fn read_json_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .await
            .map_err(|err| anyhow!("Failed to read Codex app-server output ({:?})", err.kind()))?;
        if bytes == 0 {
            bail!("Codex app-server exited unexpectedly");
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return serde_json::from_str::<Value>(trimmed)
            .map_err(|_| anyhow!("Codex app-server returned malformed JSON"));
    }
}

fn is_disallowed_tool_item(item_type: &str) -> bool {
    item_type.ends_with("Call")
        || matches!(item_type, "commandExecution" | "fileChange" | "webSearch")
}

#[cfg(windows)]
fn resolve_codex_windows() -> Result<PathBuf> {
    let mut npm_openai_dirs = Vec::new();

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let native = dir.join("codex.exe");
            if native.is_file() {
                return Ok(native);
            }
            if dir.join("codex.cmd").is_file() {
                npm_openai_dirs.push(dir.join("node_modules").join("@openai"));
            }
        }
    }

    for env_key in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(env_key) {
            let candidate = PathBuf::from(base)
                .join("npm")
                .join("node_modules")
                .join("@openai");
            if !npm_openai_dirs.contains(&candidate) {
                npm_openai_dirs.push(candidate);
            }
        }
    }

    for openai_dir in npm_openai_dirs {
        if let Some(found) = resolve_windows_npm_codex(&openai_dir) {
            return Ok(found);
        }
    }

    bail!("Codex CLI was not found. Install @openai/codex and sign in with ChatGPT.")
}

#[cfg(windows)]
fn resolve_windows_npm_codex(openai_dir: &Path) -> Option<PathBuf> {
    if !openai_dir.is_dir() {
        return None;
    }

    let (pkg, triple) = if cfg!(target_arch = "aarch64") {
        ("codex-win32-arm64", "aarch64-pc-windows-msvc")
    } else {
        ("codex-win32-x64", "x86_64-pc-windows-msvc")
    };

    let direct_candidates = [
        openai_dir
            .join("codex")
            .join("node_modules")
            .join("@openai")
            .join(pkg)
            .join("vendor")
            .join(triple)
            .join("bin")
            .join("codex.exe"),
        openai_dir
            .join(pkg)
            .join("vendor")
            .join(triple)
            .join("bin")
            .join("codex.exe"),
    ];

    for candidate in direct_candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let codex_pkg = openai_dir.join("codex");
    if codex_pkg.is_dir() {
        if let Some(found) = find_codex_exe(&codex_pkg, 8) {
            return Some(found);
        }
    }

    find_codex_exe(openai_dir, 6)
}

#[cfg(windows)]
fn find_codex_exe(root: &Path, max_depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("codex.exe"))
        {
            return Some(path);
        }
        if file_type.is_dir() && max_depth > 0 {
            subdirs.push(path);
        }
    }

    for dir in subdirs {
        if let Some(found) = find_codex_exe(&dir, max_depth - 1) {
            return Some(found);
        }
    }
    None
}

#[cfg(not(windows))]
fn resolve_codex_unix() -> Result<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("codex");
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
    }

    let mut fallbacks = vec![
        PathBuf::from("/opt/homebrew/bin/codex"),
        PathBuf::from("/usr/local/bin/codex"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        fallbacks.push(home.join(".npm-global").join("bin").join("codex"));
        fallbacks.push(home.join(".local").join("bin").join("codex"));
    }

    for candidate in fallbacks {
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }

    bail!("Codex CLI was not found. Install @openai/codex and sign in with ChatGPT.")
}

#[cfg(not(windows))]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_is_ephemeral_with_the_exact_prompt_and_no_tools() {
        let params = thread_start_params("Only this prompt.");
        assert_eq!(params["baseInstructions"], "Only this prompt.");
        assert_eq!(params["model"], ASTRA_MODEL);
        assert_eq!(params["ephemeral"], true);
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(params["environments"], json!([]));
        assert_eq!(params["config"]["web_search"], "disabled");
        assert_eq!(params["useSearchMcp"], false);
    }

    #[test]
    fn fast_mode_sets_the_service_tier_for_the_turn_only_when_on() {
        let on = turn_start_params("t1", "a.wav", "low", true);
        assert_eq!(on["serviceTierForTurn"], "priority");
        assert_eq!(on["effort"], "low");
        let off = turn_start_params("t1", "a.wav", "low", false);
        assert!(off.get("serviceTierForTurn").is_none());
        assert!(off.get("serviceTier").is_none());
    }

    #[test]
    fn events_of_other_threads_are_ignored() {
        let own = json!({ "method": "turn/completed", "params": { "threadId": "t2" } });
        let other = json!({ "method": "turn/completed", "params": { "threadId": "t1" } });
        let untagged = json!({ "method": "item/completed", "params": {} });
        assert!(is_for_thread(&own, "t2"));
        assert!(!is_for_thread(&other, "t2"));
        assert!(is_for_thread(&untagged, "t2"));
    }

    #[test]
    fn only_errors_codex_will_retry_count_as_retry_notices() {
        let retry = json!({ "method": "error", "params": { "willRetry": true, "error": {} } });
        let fatal = json!({ "method": "error", "params": { "willRetry": false, "error": {} } });
        let bare = json!({ "method": "error", "params": {} });
        assert!(is_retry_notice(&retry));
        assert!(!is_retry_notice(&fatal));
        assert!(!is_retry_notice(&bare));
    }

    fn ndjson(messages: &[Value]) -> String {
        messages.iter().map(|m| format!("{m}\n")).collect()
    }

    fn retry_notice(thread: &str) -> Value {
        json!({ "method": "error", "params": { "threadId": thread, "willRetry": true, "error": "temporary" } })
    }

    fn agent_message(thread: &str, text: &str) -> Value {
        json!({ "method": "item/completed", "params": { "threadId": thread, "item": { "type": "agentMessage", "text": text } } })
    }

    fn item_completed(thread: &str, item_type: &str) -> Value {
        json!({ "method": "item/completed", "params": { "threadId": thread, "item": { "type": item_type } } })
    }

    fn turn_completed(thread: &str, turn: Value) -> Value {
        json!({ "method": "turn/completed", "params": { "threadId": thread, "turn": turn } })
    }

    fn completed(thread: &str) -> Value {
        turn_completed(thread, json!({ "status": "completed" }))
    }

    async fn turn_result(script: &str, fallback_ready: bool) -> Result<String> {
        read_turn_result(&mut BufReader::new(script.as_bytes()), "t1", fallback_ready).await
    }

    #[tokio::test]
    async fn retry_threshold_requires_a_ready_fallback() {
        for (notices, fallback_ready, aborts) in
            [(1, true, false), (2, true, true), (2, false, false), (3, false, false)]
        {
            let mut messages = vec![retry_notice("t1"); notices];
            messages.push(agent_message("t1", "Recovered"));
            messages.push(completed("t1"));
            let result = turn_result(&ndjson(&messages), fallback_ready).await;
            if aborts {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("Codex kept retrying"), "{error}");
                assert!(error.contains("temporary"), "{error}");
            } else {
                assert_eq!(result.unwrap(), "Recovered", "{notices} notices, ready={fallback_ready}");
            }
        }
    }

    #[tokio::test]
    async fn early_fallback_exit_leaves_the_rest_of_the_stream_unread() {
        let script = ndjson(&[
            retry_notice("t1"),
            retry_notice("t1"),
            agent_message("t1", "Recovered"),
        ]);
        let mut reader = BufReader::new(script.as_bytes());
        assert!(read_turn_result(&mut reader, "t1", true).await.is_err());
        let mut rest = String::new();
        reader.read_line(&mut rest).await.unwrap();
        assert!(rest.contains("Recovered"), "{rest}");
    }

    #[tokio::test]
    async fn unrelated_events_cannot_trigger_fallback_or_pollute_transcript() {
        let script = ndjson(&[
            retry_notice("t2"),
            retry_notice("t2"),
            agent_message("t2", "FOREIGN"),
            completed("t2"),
            retry_notice("t1"),
            json!({ "method": "error", "params": { "threadId": "t1", "willRetry": false, "error": "fatal" } }),
            agent_message("t1", "Hello"),
            agent_message("t1", ""),
            agent_message("t1", "world"),
            completed("t1"),
        ]);
        assert_eq!(turn_result(&script, true).await.unwrap(), "Hello world");
    }

    #[tokio::test]
    async fn incomplete_turn_never_returns_partial_text() {
        let partial = agent_message("t1", "partial");
        let cases = [
            ("\n\n\n".to_string(), vec!["Codex app-server exited unexpectedly"]),
            ("not json\n".to_string(), vec!["malformed JSON"]),
            (
                format!("{}\n", turn_completed("t1", json!({ "status": "failed", "error": "quota" }))),
                vec!["Codex transcription failed", "failed", "quota"],
            ),
            (
                format!("{}\n", turn_completed("t1", json!({}))),
                vec!["Codex transcription failed"],
            ),
        ];
        for (ending, expected) in cases {
            let script = format!("{partial}\n{ending}");
            let error = turn_result(&script, true).await.unwrap_err().to_string();
            assert!(!error.contains("partial"), "{error}");
            for text in expected {
                assert!(error.contains(text), "{text:?} not in {error:?}");
            }
        }
    }

    #[tokio::test]
    async fn turn_rejects_server_requests_and_tool_activity() {
        let request = json!({
            "id": 7,
            "method": "item/commandExecution/requestApproval",
            "params": { "threadId": "t2" },
        });
        let error = turn_result(&ndjson(&[request, completed("t1")]), true)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("disallowed action"), "{error}");
        assert!(error.contains("item/commandExecution/requestApproval"), "{error}");

        for item_type in ["commandExecution", "fileChange", "webSearch", "mcpToolCall"] {
            let script = ndjson(&[
                agent_message("t1", "partial"),
                item_completed("t1", item_type),
                completed("t1"),
            ]);
            let error = turn_result(&script, true).await.unwrap_err().to_string();
            assert!(error.contains("disallowed tool activity"), "{error}");
            assert!(error.contains(item_type), "{error}");
        }

        let control = ndjson(&[
            item_completed("t1", "reasoning"),
            agent_message("t1", "Fine"),
            completed("t1"),
        ]);
        assert_eq!(turn_result(&control, true).await.unwrap(), "Fine");
    }
}
