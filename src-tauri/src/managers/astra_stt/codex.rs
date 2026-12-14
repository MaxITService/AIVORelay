use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::managers::provider_error::{parse_provider_error_value, redact_secrets};
use crate::url_security::ASTRA_MODEL;

const LOGIN_STATUS_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ERROR_CHARS: usize = 250;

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

pub(super) async fn transcribe(wav: &[u8], prompt: &str, effort: &str) -> Result<String> {
    if wav.is_empty() {
        bail!("Audio input is empty");
    }

    let exe = codex_path()?;
    check_login_with(&exe).await?;

    let tempdir = tempfile::Builder::new()
        .prefix("aivorelay-codex-")
        .tempdir()
        .map_err(|err| anyhow!("Failed to create temporary directory ({:?})", err.kind()))?;

    let audio_path = tempdir.path().join("audio.wav");
    std::fs::write(&audio_path, wav)
        .map_err(|err| anyhow!("Failed to write temporary audio file ({:?})", err.kind()))?;
    let audio_path_str = audio_path
        .to_str()
        .ok_or_else(|| anyhow!("Temporary audio path is not valid UTF-8"))?
        .to_string();

    let mut command = Command::new(&exe);
    command
        .arg("app-server")
        .current_dir(tempdir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    hide_window(&mut command);

    let mut child = command
        .spawn()
        .map_err(|err| anyhow!("Failed to start Codex app-server ({:?})", err.kind()))?;

    let result = run_session(&mut child, &audio_path_str, prompt, effort).await;

    // Release the working-directory handle before tempdir cleanup on Windows.
    let _ = child.kill().await;
    drop(child);
    drop(tempdir);

    result
}

async fn check_login_with(exe: &Path) -> Result<()> {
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

async fn run_session(
    child: &mut Child,
    audio_path: &str,
    prompt: &str,
    effort: &str,
) -> Result<String> {
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Codex app-server stdin unavailable"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Codex app-server stdout unavailable"))?;
    let mut reader = BufReader::new(stdout);

    rpc_call(
        &mut stdin,
        &mut reader,
        1,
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

    send_rpc_message(&mut stdin, None, "initialized", json!({})).await?;

    let thread = rpc_call(
        &mut stdin,
        &mut reader,
        2,
        "thread/start",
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
        }),
    )
    .await?;

    let thread_id = thread
        .pointer("/thread/id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Codex app-server returned no thread id"))?;

    rpc_call(
        &mut stdin,
        &mut reader,
        3,
        "turn/start",
        json!({
            "threadId": thread_id,
            "input": [
                { "type": "text", "text": "Transcribe the audio verbatim." },
                { "type": "localAudio", "path": audio_path },
            ],
            "effort": effort,
        }),
    )
    .await?;

    let mut out = Vec::new();
    loop {
        let msg = read_json_line(&mut reader).await?;
        reject_server_request(&msg)?;

        match msg.get("method").and_then(Value::as_str) {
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

async fn read_json_line(reader: &mut BufReader<ChildStdout>) -> Result<Value> {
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
