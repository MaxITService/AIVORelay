use super::{catalog::{self, CliError}, child, discovery::Identity};
use crate::settings::CliKind;
use serde_json::{json, Value};
use std::{path::Path, time::Instant};
use tokio::{io::{AsyncBufRead, AsyncWrite, BufReader}, process::{ChildStdin, ChildStdout}, sync::mpsc};
use tokio_util::sync::CancellationToken;

const KIND: CliKind = CliKind::Antigravity;

pub(super) struct Session {
    child: child::OwnedChild,
    identity: Identity,
    rpc: Rpc<BufReader<ChildStdout>, ChildStdin>,
}

struct Rpc<R, W> {
    reader: R,
    writer: W,
    next: u64,
    can_close: bool,
    active: Option<(String, tempfile::TempDir)>,
}

struct Turn<'a> {
    id: &'a str,
    tx: &'a mpsc::Sender<Option<String>>,
    stream: bool,
    answer: String,
    first: Option<Instant>,
}

fn checked<T>(result: Result<T, CliError>) -> Result<T, CliError> {
    if matches!(result, Err(CliError::FoundNotSignedIn)) {
        super::pool::text_auth_failed(KIND);
    }
    result
}

impl Session {
    pub async fn start(exe: &Path) -> Result<Self, CliError> {
        // Sandbox and session/close establish neither tool isolation nor non-persistence.
        if !catalog::released(KIND) { return Err(CliError::Disabled); }
        let resolved = super::resolved(KIND)?;
        if resolved.path != exe { return Err(CliError::Unsafe); }
        let identity = resolved.identity()?;
        let args = ["acp", "--stdio", "--disable-telemetry", "--include-default-customizations=false",
            "--sandbox"].map(Into::into);
        let mut child = child::spawn_owned(exe, &args, child::Purpose::Worker).await?;
        let mut rpc = Rpc::new(BufReader::new(child.stdout.take().ok_or(CliError::Protocol)?),
            child.stdin.take().ok_or(CliError::Protocol)?);
        checked(rpc.initialize().await)?;
        Ok(Self { child, identity, rpc })
    }

    pub fn compatible(&self) -> bool {
        self.child.is_alive() && super::resolved(KIND)
            .and_then(|exe| exe.identity()).as_ref() == Ok(&self.identity)
    }

    pub fn pid(&self) -> Option<u32> { self.child.pid }
    pub fn exited(&self) -> CancellationToken { self.child.exited.clone() }

    pub async fn prepare(&mut self, model: &str) -> Result<String, CliError> {
        checked(self.rpc.prepare(&self.child.workdir, model).await)
    }

    pub async fn run_text(&mut self, id: &str, system: Option<&str>, user: &str, stream: bool,
        tx: &mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<Instant>, bool), CliError> {
        if !self.compatible() { return Err(CliError::Unsafe); }
        checked(self.rpc.run_text(id, system, user, stream, tx).await)
    }

    pub async fn close(&mut self, id: &str) -> Result<(), CliError> {
        self.rpc.close(id).await
    }
}

fn selector<'a>(result: &'a Value, model: &str) -> Result<&'a Value, CliError> {
    result["configOptions"].as_array().into_iter().flatten().find(|opt| {
        opt["category"] == "model" && opt["type"] == "select"
            && opt["id"].as_str().is_some_and(|id| !id.is_empty())
            && opt["options"].as_array().is_some_and(|items| items.iter().any(|v| v["value"] == model))
    }).ok_or(CliError::Unsafe)
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Rpc<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self { reader, writer, next: 0, can_close: false, active: None }
    }

    async fn call(&mut self, method: &str, params: Value, mut turn: Option<&mut Turn<'_>>) -> Result<Value, CliError> {
        self.next += 1;
        let request = json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params});
        child::write_frame(&mut self.writer, request.to_string().as_bytes()).await?;
        loop {
            let mut frame = child::read_frame(&mut self.reader).await?;
            if frame["jsonrpc"] != "2.0" { return Err(CliError::Protocol); }
            if let Some(method) = frame.get("method") {
                if let Some(id) = frame.get("id") {
                    let reply = if method == "session/request_permission" {
                        json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                    };
                    // A broken denial pipe must never turn a security failure into API fallback.
                    let _ = child::write_frame(&mut self.writer, reply.to_string().as_bytes()).await;
                    return Err(CliError::Unsafe);
                }
                let t = turn.as_deref_mut().ok_or(CliError::Unsafe)?;
                let params = &frame["params"];
                if method != "session/update" || params["sessionId"] != t.id { return Err(CliError::Unsafe); }
                let update = &params["update"];
                let piece = match update["sessionUpdate"].as_str() {
                    Some("agent_message_chunk") if update["content"]["type"] == "text" => {
                        let text = update["content"]["text"].as_str().ok_or(CliError::Protocol)?;
                        child::append_answer(&mut t.answer, text)?;
                        if !text.is_empty() { t.first.get_or_insert_with(Instant::now); }
                        (t.stream && !text.is_empty()).then(|| text.to_owned())
                    }
                    Some("agent_thought_chunk" | "usage_update") => None,
                    _ => return Err(CliError::Unsafe),
                };
                t.tx.send(piece).await.map_err(|_| CliError::Cancelled)?;
                continue;
            }
            if frame["id"] != self.next { return Err(CliError::Protocol); }
            if let Some(error) = frame.get("error") {
                return Err(match error["code"].as_i64() {
                    Some(-32000 | 401) => CliError::FoundNotSignedIn,
                    Some(429) => CliError::RateLimited,
                    _ => crate::llm_dispatch::limit_kind(error["message"].as_str().unwrap_or_default())
                        .unwrap_or(CliError::Protocol),
                });
            }
            if !frame["result"].is_object() { return Err(CliError::Protocol); }
            return Ok(frame["result"].take());
        }
    }

    async fn initialize(&mut self) -> Result<(), CliError> {
        let result = self.call("initialize", json!({"protocolVersion":1,"clientCapabilities":{}}), None).await?;
        if result["protocolVersion"] != 1 || !result["agentCapabilities"].is_object() {
            return Err(CliError::Protocol);
        }
        self.can_close = result["agentCapabilities"]["sessionCapabilities"]["close"].is_object();
        Ok(())
    }

    async fn prepare(&mut self, root: &Path, model: &str) -> Result<String, CliError> {
        if self.active.is_some() || !root.is_absolute() { return Err(CliError::Unsafe); }
        let model = catalog::model_id(model).map_err(|_| CliError::Unsafe)?;
        let cwd = tempfile::tempdir_in(root).map_err(|_| CliError::FoundNotRunnable)?;
        let path = cwd.path().to_str().ok_or(CliError::Unsafe)?;
        let result = self.call("session/new", json!({"cwd":path,"mcpServers":[]}), None).await?;
        let id = result["sessionId"].as_str().filter(|s| !s.trim().is_empty()).ok_or(CliError::Protocol)?;
        if model != "default" {
            let key = &selector(&result, model)?["id"];
            let ack = self.call("session/set_config_option",
                json!({"sessionId":id,"configId":key,"value":model}), None).await?;
            let selected = selector(&ack, model)?;
            if selected["id"] != *key || selected["currentValue"] != model { return Err(CliError::Unsafe); }
        }
        self.active = Some((id.into(), cwd));
        Ok(id.into())
    }

    async fn run_text(&mut self, id: &str, system: Option<&str>, user: &str, stream: bool,
        tx: &mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<Instant>, bool), CliError> {
        if !self.active.as_ref().is_some_and(|(active, _)| active == id) { return Err(CliError::Unsafe); }
        let blocks: Vec<_> = system.filter(|s| !s.trim().is_empty()).into_iter().chain([user])
            .map(|text| json!({"type":"text","text":text})).collect();
        let mut turn = Turn { id, tx, stream, answer: String::new(), first: None };
        let result = self.call("session/prompt", json!({"sessionId":id,"prompt":blocks}), Some(&mut turn)).await?;
        let truncated = match result["stopReason"].as_str() {
            Some("end_turn") => false,
            Some("max_tokens") => true,
            Some("cancelled") => return Err(CliError::Cancelled),
            _ => return Err(CliError::Protocol),
        };
        if turn.answer.trim().is_empty() { return Err(CliError::Empty); }
        Ok((turn.answer, turn.first, truncated))
    }

    async fn close(&mut self, id: &str) -> Result<(), CliError> {
        if !self.can_close || !self.active.as_ref().is_some_and(|(active, _)| active == id) {
            return Err(CliError::Unsafe);
        }
        self.call("session/close", json!({"sessionId":id}), None).await?;
        self.active = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn response(id: u64, result: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    fn chunk(session: &str) -> Value {
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}}})
    }

    fn fixture(frames: Vec<Value>) -> Rpc<std::io::Cursor<Vec<u8>>, Vec<u8>> {
        let bytes = frames.into_iter().map(|f| format!("{f}\n")).collect::<String>().into_bytes();
        Rpc::new(std::io::Cursor::new(bytes), Vec::new())
    }

    fn sent(bytes: &[u8]) -> Vec<Value> {
        serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap).collect()
    }

    #[tokio::test]
    async fn blocked_before_discovery_and_missing_capabilities_fail_closed() {
        assert!(matches!(Session::start(Path::new("unused")).await, Err(CliError::Disabled)));
        let mut rpc = fixture(vec![response(1, json!({"protocolVersion":1}))]);
        assert_eq!(rpc.initialize().await, Err(CliError::Protocol));
        let root = tempfile::tempdir().unwrap();
        let mut rpc = fixture(vec![response(1, json!({"sessionId":"a"}))]);
        assert_eq!(rpc.prepare(root.path(), "-bad").await, Err(CliError::Unsafe));
        assert_eq!(rpc.prepare(root.path(), "unknown").await, Err(CliError::Unsafe));
        assert_eq!(sent(&rpc.writer).len(), 1);
    }

    #[tokio::test]
    async fn model_selection_ordered_prompt_and_fresh_session_after_close() {
        let options = json!([{"id":"selector","category":"model","type":"select",
            "options":[{"value":"chosen"}],"currentValue":"chosen"}]);
        let mut rpc = fixture(vec![
            response(1, json!({"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}})),
            response(2, json!({"sessionId":"a","configOptions":options})),
            response(3, json!({"configOptions":options})), chunk("a"),
            response(4, json!({"stopReason":"end_turn"})), response(5, json!({})),
            response(6, json!({"sessionId":"b"})), chunk("a"),
        ]);
        let root = tempfile::tempdir().unwrap();
        rpc.initialize().await.unwrap();
        let id = rpc.prepare(root.path(), "chosen").await.unwrap();
        let (tx, mut rx) = mpsc::channel(4);
        let (text, first, truncated) = rpc.run_text(&id, Some("sys"), "user", true, &tx).await.unwrap();
        assert_eq!(text, "hello");
        assert!(first.is_some() && !truncated);
        assert_eq!(rx.try_recv().unwrap().as_deref(), Some("hello"));
        rpc.close(&id).await.unwrap();
        let second = rpc.prepare(root.path(), "default").await.unwrap();
        assert_eq!(second, "b");
        assert_eq!(rpc.run_text(&second, None, "next", true, &tx).await, Err(CliError::Unsafe));
        assert!(rx.try_recv().is_err());
        let requests = sent(&rpc.writer);
        assert_eq!(requests[0]["params"], json!({"protocolVersion":1,"clientCapabilities":{}}));
        assert_eq!(requests[1]["params"]["mcpServers"], json!([]));
        assert_eq!(requests[2]["method"], "session/set_config_option");
        assert_eq!(requests[2]["params"], json!({"sessionId":"a","configId":"selector","value":"chosen"}));
        assert_eq!(requests[3]["params"]["prompt"], json!([{"type":"text","text":"sys"},{"type":"text","text":"user"}]));
        assert_eq!(requests[4]["method"], "session/close");
        assert_eq!(requests[5]["method"], "session/new");
        let old = Path::new(requests[1]["params"]["cwd"].as_str().unwrap());
        let new = Path::new(requests[5]["params"]["cwd"].as_str().unwrap());
        assert!(old.is_absolute() && !old.exists() && new.is_absolute() && new.is_dir());
        assert_eq!(new.read_dir().unwrap().count(), 0);
        drop(rpc);
        assert!(!new.exists());
    }

    #[tokio::test]
    async fn deny_permissions_and_server_methods_and_abort_tools() {
        for method in ["session/request_permission", "fs/read_text_file", "terminal/create"] {
            let mut rpc = fixture(vec![json!({"jsonrpc":"2.0","id":"server","method":method})]);
            assert_eq!(rpc.initialize().await, Err(CliError::Unsafe));
            let reply = &sent(&rpc.writer)[1];
            assert_eq!(reply["id"], "server");
            if method == "session/request_permission" {
                assert_eq!(reply["result"], json!({"outcome":{"outcome":"cancelled"}}));
            } else {
                assert_eq!(reply["error"]["code"], -32601);
            }
        }
        let root = tempfile::tempdir().unwrap();
        for kind in ["tool_call", "tool_call_update"] {
            let mut tool = chunk("a");
            tool["params"]["update"]["sessionUpdate"] = json!(kind);
            let mut rpc = fixture(vec![response(1, json!({"sessionId":"a"})), tool]);
            rpc.prepare(root.path(), "default").await.unwrap();
            let (tx, mut rx) = mpsc::channel(1);
            assert_eq!(rpc.run_text("a", None, "user", true, &tx).await, Err(CliError::Unsafe));
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn explicit_stops_only_and_no_reuse_without_close() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(fixture(vec![]).initialize().await, Err(CliError::Protocol));
        for (stop, text, expected) in [
            ("max_tokens", true, Ok(true)), ("max_tokens", false, Err(CliError::Empty)),
            ("end_turn", false, Err(CliError::Empty)), ("cancelled", true, Err(CliError::Cancelled)),
            ("refusal", true, Err(CliError::Protocol)), ("EOF", true, Err(CliError::Protocol)),
        ] {
            let mut frames = vec![response(1, json!({"sessionId":"a"}))];
            if text { frames.push(chunk("a")); }
            if stop != "EOF" { frames.push(response(2, json!({"stopReason":stop}))); }
            let mut rpc = fixture(frames);
            rpc.prepare(root.path(), "default").await.unwrap();
            let (tx, _rx) = mpsc::channel(2);
            assert_eq!(rpc.run_text("a", None, "user", false, &tx).await.map(|r| r.2), expected);
            assert_eq!(rpc.close("a").await, Err(CliError::Unsafe));
            assert_eq!(sent(&rpc.writer).len(), 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn hung_worker_timeout_and_abort_release_both_pipes_and_session_directory() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for abort in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let (mut peer, client) = tokio::io::duplex(2048);
            let (reader, writer) = tokio::io::split(client);
            let mut rpc = Rpc::new(BufReader::new(reader), writer);
            child::write_frame(&mut peer, response(1, json!({"sessionId":"a"})).to_string().as_bytes()).await.unwrap();
            rpc.prepare(root.path(), "default").await.unwrap();
            let path = rpc.active.as_ref().unwrap().1.path().to_owned();
            let task = tokio::spawn(async move {
                let (tx, _rx) = mpsc::channel(1);
                tokio::time::timeout(Duration::from_secs(45), rpc.run_text("a", None, "user", true, &tx)).await
            });
            let mut peer = BufReader::new(peer);
            child::read_frame(&mut peer).await.unwrap();
            assert_eq!(child::read_frame(&mut peer).await.unwrap()["method"], "session/prompt");
            if abort {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                assert!(task.await.unwrap().is_err());
            }
            assert!(!path.exists());
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            assert!(peer.get_mut().write_all(b"late").await.is_err());
        }
    }
}
