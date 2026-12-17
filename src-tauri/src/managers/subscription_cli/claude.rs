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

fn args(model: &str) -> Result<Vec<OsString>, CliError> {
    let model = catalog::model_id(model).map_err(|_| CliError::Unsafe)?;
    let mut args: Vec<OsString> = [
        "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--include-partial-messages", "--no-session-persistence", "--tools", "", "--strict-mcp-config",
        "--safe-mode", "--restricted", "--disable-slash-commands", "--no-chrome",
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
        let child = child::spawn_owned(exe, &args(model)?, child::Purpose::Worker).await?;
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
    ) -> Result<(String, Option<Instant>, bool), CliError> {
        if !self.compatible() { return Err(CliError::Unsafe); }
        let stdin = self.child.stdin.take().ok_or(CliError::Protocol)?;
        let stdout = self.child.stdout.take().ok_or(CliError::Protocol)?;
        submit(stdin, system, user).await?;
        let result = read_turn(BufReader::new(stdout), stream, tx).await;
        if matches!(result, Err(CliError::FoundNotSignedIn)) {
            super::pool::text_auth_failed(CliKind::Claude);
        }
        let answer = result?;
        self.child.wait_success().await?;
        Ok(answer)
    }
}

async fn submit(mut stdin: impl AsyncWrite + Unpin, system: Option<&str>, user: &str) -> Result<(), CliError> {
    let content: Vec<_> = system.filter(|s| !s.trim().is_empty()).into_iter().chain([user])
        .map(|text| json!({"type":"text","text":text})).collect();
    let frame = json!({"type":"user","message":{"role":"user","content":content}});
    child::write_frame(&mut stdin, frame.to_string().as_bytes()).await
}

fn failure(frame: &Value) -> CliError {
    let error = frame["error"].as_str().or_else(|| frame["result"].as_str()).unwrap_or_default();
    if error == "authentication_failed" || error.to_ascii_lowercase().contains("not logged in") {
        return CliError::FoundNotSignedIn;
    }
    crate::llm_dispatch::limit_kind(error).unwrap_or(CliError::Protocol)
}

fn safe_block(block: &Value) -> bool {
    matches!(block["type"].as_str(), Some("text" | "thinking" | "redacted_thinking"))
}

async fn read_turn(mut reader: impl AsyncBufRead + Unpin, stream: bool,
    tx: &mpsc::Sender<Option<String>>,
) -> Result<(String, Option<Instant>, bool), CliError> {
    let mut answer = String::new();
    let mut first = None;
    let mut truncated = false;
    loop {
        let frame = child::read_frame(&mut reader).await?;
        let event = &frame["event"];
        let message = &frame["message"];
        let mut text = "";
        let mut stop = &Value::Null;
        let mut done = false;
        match frame["type"].as_str() {
            Some("system") if frame["subtype"] == "init" => {
                for key in ["tools", "hooks", "plugins", "mcp_servers"] {
                    if frame.get(key).is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty)) {
                        return Err(CliError::Unsafe);
                    }
                }
            }
            Some("stream_event") => match event["type"].as_str() {
                Some("content_block_delta") => match event["delta"]["type"].as_str() {
                    Some("text_delta") => text = event["delta"]["text"].as_str().ok_or(CliError::Protocol)?,
                    Some("thinking_delta" | "signature_delta") => {}
                    _ => return Err(CliError::Unsafe),
                },
                Some("content_block_start") if safe_block(&event["content_block"]) => {}
                Some("message_delta") => stop = &event["delta"]["stop_reason"],
                Some("message_start") if event["message"]["content"].as_array()
                    .is_some_and(|blocks| blocks.iter().all(safe_block)) => {}
                Some("message_stop" | "content_block_stop") => {}
                _ => return Err(CliError::Unsafe),
            },
            Some("assistant") => {
                if !frame["error"].is_null() { return Err(failure(&frame)); }
                if !message["content"].as_array().is_some_and(|blocks| blocks.iter().all(safe_block)) {
                    return Err(CliError::Unsafe);
                }
                stop = &message["stop_reason"];
            }
            Some("rate_limit_event") => {}
            Some("result") => {
                if frame.get("permission_denials").is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty)) {
                    return Err(CliError::Unsafe);
                }
                if frame["subtype"] != "success" || frame["is_error"] != false {
                    return Err(failure(&frame));
                }
                let result = frame["result"].as_str().ok_or(CliError::Protocol)?;
                text = result.strip_prefix(&answer).ok_or(CliError::Protocol)?;
                done = true;
            }
            Some("error") => return Err(failure(&frame)),
            _ => return Err(CliError::Unsafe),
        }
        match stop.as_str() {
            Some("max_tokens") => truncated = true,
            Some("end_turn" | "stop_sequence") | None => {}
            _ => return Err(CliError::Unsafe),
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
            return Ok((answer, first, truncated));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn registered_but_gated_pending_installed_version_verification() {
        assert_eq!(catalog::kind("cli_claude"), Some(CliKind::Claude));
        assert!(!catalog::released(CliKind::Claude));
    }

    #[test]
    fn exact_argv_and_model_only() {
        let expected = "-p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --no-session-persistence --tools  --strict-mcp-config --safe-mode --restricted --disable-slash-commands --no-chrome --permission-mode dontAsk --permission-prompts none --system-prompt-snapshot off --prompt-suggestions false";
        let mut argv: Vec<_> = expected.split(' ').map(OsString::from).collect();
        assert_eq!(args("default").unwrap(), argv);
        argv.extend(["--model".into(), "opus".into()]);
        assert_eq!(args("opus").unwrap(), argv);
        assert!(args("--resume").is_err());
    }

    #[tokio::test]
    async fn sole_input_is_ndjson_then_eof() {
        for system in [Some("private instructions"), Some(" "), None] {
            let (stdin, mut peer) = tokio::io::duplex(1024);
            let user = "private\n\"dictation";
            submit(stdin, system, user).await.unwrap();
            let mut input = String::new();
            peer.read_to_string(&mut input).await.unwrap();
            assert_eq!(input.lines().count(), 1);
            assert!(input.ends_with('\n'));
            let mut blocks = vec![json!({"type":"text","text":user})];
            if system == Some("private instructions") {
                blocks.insert(0, json!({"type":"text","text":system}));
            }
            assert_eq!(serde_json::from_str::<Value>(&input).unwrap(),
                json!({"type":"user","message":{"role":"user","content":blocks}}));
            assert!(!args("default").unwrap().iter().any(|a| a.to_string_lossy().contains("private")));
        }
    }

    const FINAL: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"hello"}"#;
    const DELTA: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hel"}}}"#;
    const SNAP: &str = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hello"}],"stop_reason":"max_tokens"}}"#;

    async fn parse(lines: &[&str]) -> Result<(String, bool), CliError> {
        let (tx, mut rx) = mpsc::channel(16);
        let input = format!("{}\n", lines.join("\n"));
        let (answer, first, truncated) = read_turn(input.as_bytes(), true, &tx).await?;
        let mut streamed = String::new();
        while let Ok(piece) = rx.try_recv() { streamed.push_str(&piece.unwrap_or_default()); }
        assert_eq!(streamed, answer);
        assert!(first.is_some());
        Ok((answer, truncated))
    }

    #[tokio::test]
    async fn reconcile_once_and_require_explicit_token_limit_and_success() {
        assert_eq!(parse(&[FINAL]).await.unwrap(), ("hello".into(), false));
        assert_eq!(parse(&[DELTA, SNAP, FINAL]).await.unwrap(), ("hello".into(), true));
        let stop = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}}"#;
        assert!(parse(&[stop, FINAL]).await.unwrap().1);
        assert!(parse(&[DELTA, SNAP]).await.is_err());
        assert!(parse(&[DELTA, &FINAL.replace("hello", "other")]).await.is_err());
        assert!(parse(&[stop, &FINAL.replace("false", "true")]).await.is_err());
        assert!(parse(&[stop, &FINAL.replace("success", "error_max_turns")]).await.is_err());
        assert!(parse(&[stop, &FINAL.replace("hello", "")]).await.is_err());
        assert!(parse(&[FINAL, FINAL]).await.is_err());
    }

    #[tokio::test]
    async fn reject_tools_hooks_plugins_permissions() {
        for line in [
            r#"{"type":"system","subtype":"init","tools":["Read"]}"#,
            r#"{"type":"system","subtype":"init","plugins":[{}]}"#,
            r#"{"type":"system","subtype":"hook_started"}"#,
            r#"{"type":"control_request","request":{"subtype":"can_use_tool"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use"}]}}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{"content":[{"type":"tool_use"}]}}}"#,
            r#"{"type":"result","permission_denials":[{}]}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use"}}}"#,
        ] {
            assert_eq!(parse(&[line, FINAL]).await, Err(CliError::Unsafe));
        }
    }

    #[tokio::test]
    async fn cancelled_reader_closes_pipe_and_sink() {
        let (tx, mut rx) = mpsc::channel(1);
        let (pipe, mut peer) = tokio::io::duplex(1024);
        let task = tokio::spawn(async move { read_turn(BufReader::new(pipe), true, &tx).await });
        child::write_frame(&mut peer, DELTA.as_bytes()).await.unwrap();
        assert_eq!(rx.recv().await.unwrap().unwrap(), "hel");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(child::write_frame(&mut peer, FINAL.as_bytes()).await.is_err());
        assert!(rx.recv().await.is_none());
    }
}
