use super::{catalog::{self, CliError}, child, discovery::Identity};
use crate::settings::CliKind;
use serde_json::{json, Value};
use std::{ffi::OsString, path::Path, time::Instant};
use tokio::{io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, BufReader}, sync::mpsc};
use tokio_util::sync::CancellationToken;

pub(super) struct Session {
    child: child::OwnedChild,
    identity: Identity,
    pub model: String,
}

// Claude Code 2.1.351 keeps builtins in safe mode. These user-scope IDs come
// from plugin list --json. Managed settings take precedence and init remains authoritative.
const SETTINGS: &str = r#"{"disableAllHooks":true,"enabledPlugins":{
    "cc-plugin-agents-md@builtin":false,
    "cc-plugin-flag-gate@builtin":false,
    "cc-plugin-flag@builtin":false,
    "cc-plugin-plugin-authoring@builtin":false,
    "cc-plugin-privacy@builtin":false,
    "cc-plugin-telemetry@builtin":false,
    "cc-plugin-verbs@builtin":false,
    "cc-plugin-you-should-know@builtin":false
}}"#;

fn args(model: &str) -> Result<Vec<OsString>, CliError> {
    let model = catalog::model_id(model).map_err(|_| CliError::Unsafe)?;
    let mut args: Vec<OsString> = [
        "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--include-partial-messages", "--no-session-persistence", "--tools", "", "--strict-mcp-config",
        "--safe-mode", "--restricted", "--disable-slash-commands", "--no-chrome",
        // Restricted mode accepts inline settings without loading user/project settings.
        "--settings", SETTINGS,
        "--permission-mode", "dontAsk", "--permission-prompts", "none", "--system-prompt-snapshot",
        "off", "--prompt-suggestions", "false",
    ].into_iter().map(Into::into).collect();
    if model != "default" {
        args.extend(["--model".into(), model.into()]);
    }
    Ok(args)
}

impl Session {
    pub async fn start(exe: &Path, model: &str) -> Result<Self, CliError> {
        let resolved = super::resolved(CliKind::Claude)?;
        if resolved.path != exe { return Err(CliError::Unsafe); }
        let identity = resolved.identity()?;
        let child = child::spawn_owned(&resolved, &args(model)?, child::Purpose::Worker).await?;
        Ok(Self { child, identity, model: model.trim().into() })
    }

    pub fn compatible(&self) -> bool {
        self.child.is_alive() && super::resolved(CliKind::Claude)
            .and_then(|exe| exe.identity()).as_ref() == Ok(&self.identity)
    }

    pub fn pid(&self) -> Option<u32> { self.child.pid }
    pub fn exited(&self) -> CancellationToken { self.child.exited.clone() }

    // The dispatcher aborts this future on cancellation. Dropping OwnedChild
    // terminates its tree even while we're blocked on a pipe or the sink.
    pub async fn run_text(mut self, system: Option<&str>, user: &str, stream: bool,
        tx: &mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<Instant>, bool, Option<String>), CliError> {
        if !self.compatible() {
            #[cfg(test)]
            eprintln!("Claude before submit: alive={} identity check failed or child exited", self.child.is_alive());
            return Err(CliError::Unsafe);
        }
        let stdin = self.child.stdin.take().ok_or(CliError::Protocol)?;
        let stdout = self.child.stdout.take().ok_or(CliError::Protocol)?;
        let mut reader = BufReader::new(stdout);
        submit(stdin, &mut reader, system, user).await?;
        #[cfg(test)]
        eprintln!("Claude input submitted");
        let result = read_turn(reader, stream, tx, &self.model).await;
        if matches!(result, Err(CliError::FoundNotSignedIn)) {
            super::pool::text_auth_failed(CliKind::Claude);
        }
        let answer = result?;
        self.child.wait_success().await?;
        Ok(answer)
    }
}

// Claude Agent SDK 0.3.351 sends custom system instructions in initialize.
// Wait for the matching response before sending any user data on this worker.
async fn submit(mut stdin: impl AsyncWrite + Unpin, reader: &mut (impl AsyncBufRead + Unpin),
    system: Option<&str>, user: &str,
) -> Result<(), CliError> {
    if let Some(system) = system.filter(|s| !s.trim().is_empty()) {
        let init = json!({"type":"control_request","request_id":"init",
            "request":{"subtype":"initialize","systemPrompt":[system],"systemPromptSnapshot":false}});
        child::write_frame(&mut stdin, init.to_string().as_bytes()).await?;
        let ack = child::read_frame(reader).await?;
        let response = &ack["response"];
        if ack["type"] != "control_response" || response["request_id"] != "init"
            || response["subtype"] != "success" || !response["response"].is_object()
        {
            return Err(CliError::Unsafe);
        }
    }
    let frame = json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":user}]}});
    child::write_frame(&mut stdin, frame.to_string().as_bytes()).await
}

fn matches_model(requested: &str, actual: &str) -> bool {
    let requested = requested.strip_suffix("[1m]").unwrap_or(requested);
    let actual = actual.strip_suffix("[1m]").unwrap_or(actual);
    if requested == "default" || actual == requested { return true; }
    // dontAsk is execution mode, so opusplan runs the turn on Sonnet.
    let family = match requested {
        "opusplan" => "sonnet",
        "sonnet" | "opus" | "haiku" | "fable" => requested,
        _ => return false,
    };
    actual.strip_prefix("claude-").and_then(|id| id.strip_prefix(family))
        .and_then(|suffix| suffix.strip_prefix('-')).is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
}

fn observe_model(requested: &str, actual: &mut Option<String>, value: &Value) -> Result<(), CliError> {
    if value.is_null() { return Ok(()); }
    let id = value.as_str().and_then(|s| catalog::model_id(s).ok()).ok_or(CliError::Unsafe)?;
    if !matches_model(requested, id) || actual.as_deref().is_some_and(|old| !matches_model(old, id)) {
        return Err(CliError::Unsafe);
    }
    *actual = Some(id.into());
    Ok(())
}

fn failure(frame: &Value) -> CliError {
    let error = frame["error"].as_str().or_else(|| frame["result"].as_str()).unwrap_or_default();
    if error == "authentication_failed" || error.to_ascii_lowercase().contains("not logged in") {
        return CliError::FoundNotSignedIn;
    }
    if let Some(limit) = crate::llm_dispatch::limit_kind(error) { return limit; }
    // Failed results can mix CLI telemetry with errors (pingdotgg/t3code@5ad3975,
    // ClaudeTextGeneration.ts, MIT). Never forward these strings to the caller.
    if frame["type"] == "result" && frame["is_error"] == true {
        if let Some(errors) = frame["errors"].as_array() {
            return errors.iter().filter_map(Value::as_str)
                .filter(|line| !line.starts_with("[ede_diagnostic]"))
                .find_map(crate::llm_dispatch::limit_kind).unwrap_or(CliError::Protocol);
        }
    }
    CliError::Protocol
}

fn unsafe_frame(_stage: &'static str) -> CliError {
    #[cfg(test)]
    eprintln!("Claude rejected frame: {_stage}");
    CliError::Unsafe
}

// Only the two metadata shapes observed with --include-partial-messages.
// Exact field counts exclude embedded actions, permission changes and payloads.
fn progress(frame: &Value, session: Option<&str>) -> bool {
    let Some(session) = session else { return false };
    if frame["session_id"] != session || !frame["uuid"].as_str().is_some_and(|id| !id.is_empty()) {
        return false;
    }
    let Some(fields) = frame.as_object() else { return false };
    match frame["subtype"].as_str() {
        Some("status") => fields.len() == 6 && frame["status"] == "requesting"
            && frame["written_at"].as_str().is_some_and(|s| !s.is_empty()),
        Some("thinking_tokens") => fields.len() == 6 && frame["estimated_tokens"].is_u64()
            && frame["estimated_tokens_delta"].is_u64(),
        _ => false,
    }
}

fn safe_block(block: &Value) -> bool {
    matches!(block["type"].as_str(), Some("text" | "thinking" | "redacted_thinking"))
}

async fn read_turn(mut reader: impl AsyncBufRead + Unpin, stream: bool,
    tx: &mpsc::Sender<Option<String>>,
    expected_model: &str,
) -> Result<(String, Option<Instant>, bool, Option<String>), CliError> {
    let mut answer = String::new();
    let mut first = None;
    let mut truncated = false;
    let mut session = None::<String>;
    let mut actual = None;
    loop {
        let frame = child::read_frame(&mut reader).await?;
        let event = &frame["event"];
        let message = &frame["message"];
        let mut text = "";
        let mut stop = &Value::Null;
        let mut done = false;
        match frame["type"].as_str() {
            Some("system") if frame["subtype"] == "init" => {
                if session.is_some() { return Err(unsafe_frame("duplicate init")); }
                for key in ["tools", "hooks", "plugins", "mcp_servers"] {
                    if frame.get(key).is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty)) {
                        #[cfg(test)]
                        eprintln!("Claude init rejected: {key} count={:?}", frame[key].as_array().map(Vec::len));
                        #[cfg(test)]
                        if key == "plugins" {
                            let builtin = frame[key].as_array().into_iter().flatten().filter(|p|
                                p["name"].as_str().is_some_and(|s| s.ends_with("@builtin"))
                                || p["path"].as_str().is_some_and(|s| s.starts_with("builtin"))).count();
                            eprintln!("Claude init plugin entries marked builtin: {builtin}");
                        }
                        return Err(CliError::Unsafe);
                    }
                }
                let id = frame["session_id"].as_str().filter(|s| !s.is_empty()).ok_or(CliError::Protocol)?;
                session = Some(id.to_owned());
                #[cfg(test)]
                eprintln!("Claude init passed capability checks");
            }
            Some("system") if progress(&frame, session.as_deref()) => {}
            Some("stream_event") if session.is_none() => return Err(unsafe_frame("stream before init")),
            Some("stream_event") => match event["type"].as_str() {
                Some("content_block_delta") => match event["delta"]["type"].as_str() {
                    Some("text_delta") => text = event["delta"]["text"].as_str().ok_or(CliError::Protocol)?,
                    Some("thinking_delta" | "signature_delta") => {}
                    _ => return Err(unsafe_frame("stream.delta")),
                },
                Some("content_block_start") if safe_block(&event["content_block"]) => {}
                Some("message_delta") => stop = &event["delta"]["stop_reason"],
                Some("message_start") if event["message"]["content"].as_array()
                    .is_some_and(|blocks| blocks.iter().all(safe_block)) => {
                        observe_model(expected_model, &mut actual, &event["message"]["model"])?;
                    }
                Some("message_stop" | "content_block_stop") => {}
                _ => return Err(unsafe_frame("stream.event")),
            },
            Some("assistant") => {
                if !frame["error"].is_null() { return Err(failure(&frame)); }
                if session.is_none() { return Err(unsafe_frame("assistant before init")); }
                if !message["content"].as_array().is_some_and(|blocks| blocks.iter().all(safe_block)) {
                    return Err(unsafe_frame("assistant.content"));
                }
                observe_model(expected_model, &mut actual, &message["model"])?;
                stop = &message["stop_reason"];
            }
            Some("rate_limit_event") => {}
            Some("result") => {
                if frame.get("permission_denials").is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty)) {
                    return Err(unsafe_frame("result.permission_denials"));
                }
                if frame["subtype"] != "success" || frame["is_error"] != false {
                    return Err(failure(&frame));
                }
                if session.is_none() { return Err(unsafe_frame("success before init")); }
                // Usage can include auxiliary calls. Only an unambiguous entry can
                // stand in for assistant metadata. Unsafe never triggers API fallback.
                if let Some(usage) = frame["modelUsage"].as_object() {
                    if usage.len() == 1 {
                        let (model, stats) = usage.iter().next().unwrap();
                        if !stats.is_object() { return Err(CliError::Unsafe); }
                        observe_model(expected_model, &mut actual, &json!(model))?;
                    } else if !usage.is_empty() && !actual.as_ref().is_some_and(|id|
                        usage.get(id).is_some_and(Value::is_object))
                    {
                        return Err(CliError::Unsafe);
                    }
                }
                if actual.is_none() && expected_model != "default" { return Err(CliError::Unsafe); }
                let result = frame["result"].as_str().ok_or(CliError::Protocol)?;
                text = result.strip_prefix(&answer).ok_or(CliError::Protocol)?;
                done = true;
            }
            Some("error") => return Err(failure(&frame)),
            Some("system") => return Err(unsafe_frame("system.subtype")),
            _ => return Err(unsafe_frame("frame.type")),
        }
        match stop.as_str() {
            Some("max_tokens") => truncated = true,
            Some("end_turn" | "stop_sequence") | None => {}
            _ => return Err(unsafe_frame("stop_reason")),
        }
        if !text.is_empty() {
            child::append_answer(&mut answer, text)?;
            first.get_or_insert_with(Instant::now);
        }
        let piece = (stream && !text.is_empty()).then(|| text.to_owned());
        tx.send(piece).await.map_err(|_| CliError::Cancelled)?;
        if done {
            if answer.trim().is_empty() { return Err(CliError::Empty); }
            if !reader.fill_buf().await.map_err(|_| CliError::Protocol)?.is_empty() {
                return Err(CliError::Protocol);
            }
            return Ok((answer, first, truncated, actual));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn registered_for_experimental_text_processing() {
        assert_eq!(catalog::kind("cli_claude"), Some(CliKind::Claude));
        assert!(catalog::released(CliKind::Claude));
    }

    #[test]
    fn exact_argv_and_model_only() {
        let expected = r#"-p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --no-session-persistence --tools  --strict-mcp-config --safe-mode --restricted --disable-slash-commands --no-chrome --settings SETTINGS --permission-mode dontAsk --permission-prompts none --system-prompt-snapshot off --prompt-suggestions false"#;
        let mut argv: Vec<_> = expected.split(' ').map(|arg|
            OsString::from(if arg == "SETTINGS" { SETTINGS } else { arg })).collect();
        let settings: Value = serde_json::from_str(SETTINGS).unwrap();
        assert_eq!(settings["disableAllHooks"], true);
        let plugins = settings["enabledPlugins"].as_object().unwrap();
        assert_eq!(plugins.len(), 8);
        assert!(plugins.iter().all(|(id, enabled)| id.ends_with("@builtin") && enabled == false));
        assert_eq!(args("default").unwrap(), argv);
        argv.extend(["--model".into(), "opus".into()]);
        assert_eq!(args("opus").unwrap(), argv);
        assert!(args("--resume").is_err());
    }

    #[tokio::test]
    async fn initialize_before_user_then_eof() {
        let ack = br#"{"type":"control_response","response":{"request_id":"init","subtype":"success","response":{}}}
"#;
        for system in [Some("private instructions"), Some(" "), None] {
            let (stdin, mut peer) = tokio::io::duplex(1024);
            let user = "private\n\"dictation";
            submit(stdin, &mut &ack[..], system, user).await.unwrap();
            let mut input = String::new();
            peer.read_to_string(&mut input).await.unwrap();
            let mut frames = input.lines().map(|s| serde_json::from_str::<Value>(s).unwrap());
            if system == Some("private instructions") {
                assert_eq!(frames.next().unwrap(), json!({"type":"control_request","request_id":"init",
                    "request":{"subtype":"initialize","systemPrompt":[system],"systemPromptSnapshot":false}}));
            }
            assert_eq!(frames.next().unwrap(),
                json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":user}]}}));
            assert!(frames.next().is_none());
            assert!(!args("default").unwrap().iter().any(|a| a.to_string_lossy().contains("private")));
        }
        let mut sent = Vec::new();
        let bad = String::from_utf8(ack.to_vec()).unwrap().replace("init", "wrong");
        assert_eq!(submit(&mut sent, &mut bad.as_bytes(), Some("instructions"), "private").await,
            Err(CliError::Unsafe));
        assert!(!String::from_utf8(sent).unwrap().contains("private"));
    }

    #[tokio::test]
    async fn cancellation_during_initialize_never_submits_user() {
        let (stdin, mut peer) = tokio::io::duplex(1024);
        let (stdout, _writer) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move {
            submit(stdin, &mut BufReader::new(stdout), Some("instructions"), "private").await
        });
        let mut reader = BufReader::new(&mut peer);
        assert_eq!(child::read_frame(&mut reader).await.unwrap()["type"], "control_request");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(reader.fill_buf().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn conflicting_usage_blocks_fallback_even_without_streaming() {
        let (tx, _rx) = mpsc::channel(16);
        let start = json!({"type":"stream_event","event":{"type":"message_start",
            "message":{"model":"claude-sonnet-4-6","content":[]}}});
        let mut result: Value = serde_json::from_str(FINAL).unwrap();
        result["modelUsage"] = json!({"claude-opus-4-7":{}});
        let input = format!("{INIT}\n{start}\n{result}\n");
        assert_eq!(read_turn(input.as_bytes(), false, &tx, "default").await, Err(CliError::Unsafe));
        result["modelUsage"]["claude-sonnet-4-6"] = json!({});
        let input = format!("{INIT}\n{start}\n{result}\n");
        let out = read_turn(input.as_bytes(), false, &tx, "sonnet").await.unwrap();
        assert_eq!(out.3.as_deref(), Some("claude-sonnet-4-6"));
    }

    #[tokio::test]
    async fn aliases_require_matching_answer_metadata() {
        let (tx, _rx) = mpsc::channel(32);
        let assistant = json!({"type":"assistant","message":{"model":"claude-sonnet-4-6","content":[]}});
        let input = format!("{INIT}\n{assistant}\n{FINAL}\n");
        for model in ["default", "sonnet", "sonnet[1m]", "opusplan", "claude-sonnet-4-6"] {
            let out = read_turn(input.as_bytes(), false, &tx, model).await.unwrap();
            assert_eq!(out.3.as_deref(), Some("claude-sonnet-4-6"));
        }
        for model in ["opus", "claude-sonnet-4-5"] {
            assert_eq!(read_turn(input.as_bytes(), false, &tx, model).await, Err(CliError::Unsafe));
        }
        assert!(matches_model("opus", "claude-opus-4-7"));
        assert!(!matches_model("opus", "claude-opus-fake"));
    }

    const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"s","tools":[],"plugins":[],"mcp_servers":[]}"#;
    const FINAL: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"hello"}"#;
    const DELTA: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hel"}}}"#;
    const SNAP: &str = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hello"}],"stop_reason":"max_tokens"}}"#;

    async fn parse(lines: &[&str]) -> Result<(String, bool), CliError> {
        let (tx, mut rx) = mpsc::channel(16);
        let input = format!("{}\n", lines.join("\n"));
        let (answer, first, truncated, _) = read_turn(input.as_bytes(), true, &tx, "default").await?;
        let mut streamed = String::new();
        while let Ok(piece) = rx.try_recv() { streamed.push_str(&piece.unwrap_or_default()); }
        assert_eq!(streamed, answer);
        assert!(first.is_some());
        Ok((answer, truncated))
    }

    #[tokio::test]
    async fn failed_results_ignore_telemetry_and_classify_limits() {
        let mut frame = json!({"type":"result","subtype":"error_during_execution","is_error":true,
            "errors":["[ede_diagnostic] rate limit", "quota exceeded"]});
        assert_eq!(parse(&[&frame.to_string()]).await, Err(CliError::QuotaExceeded));
        frame["errors"] = json!(["[ede_diagnostic] rate limit"]);
        assert_eq!(parse(&[&frame.to_string()]).await, Err(CliError::Protocol));
    }

    #[tokio::test]
    async fn live_model_check_requires_provider_confirmation() {
        let (tx, _rx) = mpsc::channel(16);
        for (usage, valid) in [
            (json!({"chosen":{}}), true), (json!({"other":{}}), false),
            (json!({"chosen":{}, "other":{}}), false), (Value::Null, false),
        ] {
            let mut result: Value = serde_json::from_str(FINAL).unwrap();
            result["modelUsage"] = usage;
            let input = format!("{INIT}\n{result}\n");
            let outcome = read_turn(input.as_bytes(), false, &tx, "chosen").await;
            assert_eq!(outcome.is_ok(), valid);
        }
    }

    #[tokio::test]
    async fn reconcile_once_and_require_explicit_token_limit_and_success() {
        assert_eq!(parse(&[FINAL]).await, Err(CliError::Unsafe));
        assert_eq!(parse(&[DELTA, INIT, FINAL]).await, Err(CliError::Unsafe));
        assert_eq!(parse(&[INIT, INIT, FINAL]).await, Err(CliError::Unsafe));
        assert_eq!(parse(&[INIT, FINAL]).await.unwrap(), ("hello".into(), false));
        assert_eq!(parse(&[INIT, DELTA, SNAP, FINAL]).await.unwrap(), ("hello".into(), true));
        let stop = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}}"#;
        assert!(parse(&[INIT, stop, FINAL]).await.unwrap().1);
        assert!(parse(&[INIT, DELTA, SNAP]).await.is_err());
        assert!(parse(&[INIT, DELTA, &FINAL.replace("hello", "other")]).await.is_err());
        assert!(parse(&[INIT, stop, &FINAL.replace("false", "true")]).await.is_err());
        assert!(parse(&[INIT, stop, &FINAL.replace("success", "error_max_turns")]).await.is_err());
        assert!(parse(&[INIT, stop, &FINAL.replace("hello", "")]).await.is_err());
        assert!(parse(&[INIT, FINAL, FINAL]).await.is_err());
    }

    #[tokio::test]
    async fn progress_is_session_bound_and_metadata_only() {
        let status = json!({"type":"system","subtype":"status","status":"requesting",
            "session_id":"s","uuid":"u","written_at":"2026-12-18T10:00:00Z"});
        let tokens = json!({"type":"system","subtype":"thinking_tokens","estimated_tokens":4,
            "estimated_tokens_delta":2,"session_id":"s","uuid":"v"});
        assert_eq!(parse(&[INIT, &status.to_string(), &tokens.to_string(), FINAL]).await.unwrap(),
            ("hello".into(), false));
        assert_eq!(parse(&[&status.to_string(), FINAL]).await, Err(CliError::Unsafe));
        for (frame, key, value) in [
            (&status, "status", json!("compacting")), (&status, "permissionMode", json!("acceptEdits")),
            (&status, "written_at", Value::Null), (&tokens, "session_id", json!("other")),
            (&tokens, "estimated_tokens", json!(-1)), (&tokens, "estimated_tokens_delta", json!("2")),
            (&tokens, "tool_use", json!({})), (&tokens, "uuid", Value::Null),
        ] {
            let mut bad = frame.clone();
            bad[key] = value;
            assert_eq!(parse(&[INIT, &bad.to_string(), FINAL]).await, Err(CliError::Unsafe));
        }
    }

    #[tokio::test]
    async fn reject_tools_hooks_plugins_permissions() {
        for line in [
            r#"{"type":"system","subtype":"init","tools":["Read"]}"#,
            r#"{"type":"system","subtype":"init","plugins":[{}]}"#,
            r#"{"type":"system","subtype":"init","tools":[],"plugins":[{"name":"example@builtin"}]}"#,
            r#"{"type":"system","subtype":"init","hooks":[{}]}"#,
            r#"{"type":"system","subtype":"init","mcp_servers":[{}]}"#,
        ] {
            assert_eq!(parse(&[line, FINAL]).await, Err(CliError::Unsafe));
        }
        for line in [
            r#"{"type":"system","subtype":"hook_started"}"#,
            r#"{"type":"control_request","request":{"subtype":"can_use_tool"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use"}]}}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"content":[{"type":"tool_use"}]}}}"#,
            r#"{"type":"result","permission_denials":[{}]}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use"}}}"#,
        ] {
            assert_eq!(parse(&[INIT, line, FINAL]).await, Err(CliError::Unsafe));
        }
    }

    #[tokio::test]
    async fn cancelled_reader_closes_pipe_and_sink() {
        let (tx, mut rx) = mpsc::channel(1);
        let (pipe, mut peer) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { read_turn(BufReader::new(pipe), true, &tx, "default").await });
        child::write_frame(&mut peer, INIT.as_bytes()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), None);
        child::write_frame(&mut peer, DELTA.as_bytes()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap().unwrap(), "hel");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(child::write_frame(&mut peer, FINAL.as_bytes()).await.is_err());
        assert!(rx.recv().await.is_none());
    }
}
