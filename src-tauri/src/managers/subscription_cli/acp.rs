use super::{catalog::{self, CliError}, child, discovery::Identity};
use crate::managers::astra_stt::USER_INSTRUCTION;
use crate::settings::CliKind;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Value};
use std::{path::Path, time::Instant};
use tokio::{io::{AsyncBufRead, AsyncWrite, BufReader}, process::{ChildStdin, ChildStdout}, sync::mpsc};
use tokio_util::sync::CancellationToken;

const KIND: CliKind = CliKind::Antigravity;
// Request caps: text prompts, and seven minutes of 16 kHz mono WAV in base64.
const TEXT_LIMIT: usize = 4 * 1024 * 1024;
const AUDIO_LIMIT: usize = 24 * 1024 * 1024;
// agy thinks at "high" by default, which only slows a transcription down.
const AUDIO_THOUGHT_LEVEL: &str = "low";

/// Antigravity takes the uncompressed recording only.
fn wav_base64(wav: &[u8]) -> String {
    BASE64_STANDARD.encode(wav)
}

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
    audio: bool,
    model: Option<String>,
    // Config id of the session's thought level selector, when audio turns should lower it.
    thought_level: Option<String>,
    active: Option<(String, tempfile::TempDir)>,
}

struct Turn<'a> {
    id: &'a str,
    tx: Option<&'a mpsc::Sender<Option<String>>>,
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
        Self::launch(exe).await
    }

    #[cfg(test)]
    pub(super) async fn start_live() -> Result<Self, CliError> {
        let exe = super::status::live_preflight(KIND).await?;
        Self::start(&exe.path).await
    }

    async fn launch(exe: &Path) -> Result<Self, CliError> {
        let resolved = super::resolved(KIND)?;
        if resolved.path != exe { return Err(CliError::Unsafe); }
        let identity = resolved.identity()?;
        let args = ["acp", "--stdio", "--disable-telemetry", "--include-default-customizations=false",
            "--sandbox"].map(Into::into);
        let mut child = child::spawn_owned(&resolved, &args, child::Purpose::Worker).await?;
        let mut rpc = Rpc::new(BufReader::new(child.stdout.take().ok_or(CliError::Protocol)?),
            child.stdin.take().ok_or(CliError::Protocol)?);
        checked(rpc.initialize().await)?;
        Ok(Self { child, identity, rpc })
    }

    pub(super) fn model(&self) -> Option<String> { self.rpc.model.clone() }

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

    /// One transcription turn over a complete WAV; returns the text and whether
    /// the model stopped at its output limit.
    pub async fn run_audio(&mut self, id: &str, system: Option<&str>, wav: &[u8])
        -> Result<(String, bool), CliError>
    {
        if !self.compatible() { return Err(CliError::Unsafe); }
        checked(self.rpc.run_audio(id, system, wav).await)
    }

    pub async fn close(&mut self, id: &str) -> Result<(), CliError> {
        self.rpc.close(id).await
    }
}

/// A limit notice is short. A longer answer is never taken for one.
pub(crate) const QUOTA_NOTICE_MAX_CHARS: usize = 300;

/// An exhausted quota does not fail an `agy` turn: the turn ends normally and
/// this notice is its whole answer. It must never become a transcript or be pasted.
pub(crate) fn is_quota_notice(answer: &str) -> bool {
    let answer = answer.trim();
    if answer.chars().count() >= QUOTA_NOTICE_MAX_CHARS {
        return false;
    }
    let answer = answer.to_lowercase();
    // Dictated text can hold the same words, so the start must look like the notice too.
    let markers = ["quota reached", "upgrade your subscription", "resets in "];
    let found = markers.iter().filter(|marker| answer.contains(*marker)).count();
    (found >= 1 && answer.starts_with('\u{26A0}'))
        || (found >= 2 && answer.starts_with("individual quota reached"))
}

/// True for a well-formed option list, flat or with one level of groups.
fn is_model_list(items: &[Value]) -> bool {
    let flat = |values: &[Value]| values.iter().all(|v| v["value"].is_string() && v.get("options").is_none());
    !items.is_empty() && (flat(items) || items.iter().all(|group| {
        group.get("value").is_none() && group["group"].is_string() && group["name"].is_string()
            && group["options"].as_array().is_some_and(|values| flat(values))
    }))
}

/// The error for a model that no selector lists: a readable list without it means
/// that this `agy` account or version does not offer it.
fn unlisted_model(result: &Value) -> CliError {
    let mut selectors = result["configOptions"].as_array().into_iter().flatten()
        .filter(|opt| opt["category"] == "model" && opt["type"] == "select").peekable();
    if selectors.peek().is_some()
        && selectors.all(|opt| opt["options"].as_array().is_some_and(|items| is_model_list(items)))
    {
        CliError::ModelUnavailable
    } else {
        CliError::Unsafe
    }
}

// ACP selects contain either flat values or one level of groups (T3 Code runtimeModel.ts).
fn lists_model(items: &[Value], model: &str) -> bool {
    let flat = |values: &[Value]| values.iter().all(|v| v["value"].is_string() && v.get("options").is_none());
    if flat(items) { return items.iter().any(|v| v["value"] == model); }
    let mut found = false;
    for group in items {
        let Some(values) = group["options"].as_array() else { return false; };
        if group.get("value").is_some() || !group["group"].is_string() || !group["name"].is_string()
            || !flat(values) { return false; }
        found |= values.iter().any(|v| v["value"] == model);
    }
    found
}

fn selector<'a>(result: &'a Value, category: &str, value: &str) -> Result<&'a Value, CliError> {
    result["configOptions"].as_array().into_iter().flatten().find(|opt| {
        opt["category"] == category && opt["type"] == "select"
            && opt["id"].as_str().is_some_and(|id| !id.is_empty())
            && opt["options"].as_array().is_some_and(|items| lists_model(items, value))
    }).ok_or(CliError::Unsafe)
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Rpc<R, W> {
    fn new(reader: R, writer: W) -> Self {
        Self { reader, writer, next: 0, can_close: false, audio: false, model: None,
            thought_level: None, active: None }
    }

    async fn call(&mut self, method: &str, params: Value, turn: Option<&mut Turn<'_>>) -> Result<Value, CliError> {
        self.call_bounded(method, params, turn, TEXT_LIMIT).await
    }

    async fn call_bounded(&mut self, method: &str, params: Value, mut turn: Option<&mut Turn<'_>>, limit: usize)
        -> Result<Value, CliError>
    {
        #[cfg(test)]
        eprintln!("ACP RPC {method}");
        self.next += 1;
        let request = json!({"jsonrpc":"2.0","id":self.next,"method":method,"params":params});
        child::write_frame_bounded(&mut self.writer, request.to_string().as_bytes(), limit).await?;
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
                let params = &frame["params"];
                let update = &params["update"];
                // Session metadata agy pushes at any time; it carries no action or answer.
                let benign = method == "session/update" && matches!(update["sessionUpdate"].as_str(),
                    Some("available_commands_update" | "session_info_update" | "config_option_update"
                        | "current_mode_update"));
                let Some(t) = turn.as_deref_mut() else {
                    if benign { continue; }
                    return Err(CliError::Unsafe);
                };
                if method != "session/update" || params["sessionId"] != t.id { return Err(CliError::Unsafe); }
                if benign { continue; }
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
                if let Some(tx) = t.tx {
                    tx.send(piece).await.map_err(|_| CliError::Cancelled)?;
                }
                continue;
            }
            if frame["id"] != self.next { return Err(CliError::Protocol); }
            if let Some(error) = frame.get("error") {
                let message = error["message"].as_str().unwrap_or_default();
                return Err(match error["code"].as_i64() {
                    Some(-32000 | 401) => CliError::FoundNotSignedIn,
                    // Google status formats from pingdotgg/t3code@5ad3975, AntigravityTurnOutcome.ts (MIT).
                    _ if message.contains("RESOURCE_EXHAUSTED (code 429): Individual quota reached") =>
                        CliError::QuotaExceeded,
                    code => crate::llm_dispatch::limit_kind(message).unwrap_or_else(|| {
                        if code == Some(429) || message.contains("RESOURCE_EXHAUSTED (code 429):")
                            || message.contains(", Status: RESOURCE_EXHAUSTED")
                            // Model capacity: another route can answer now.
                            || message.contains("UNAVAILABLE (code 503)")
                            || message.contains("MODEL_CAPACITY_EXHAUSTED")
                        {
                            CliError::RateLimited
                        } else {
                            CliError::Protocol
                        }
                    }),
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
        self.audio = result["agentCapabilities"]["promptCapabilities"]["audio"] == true;
        Ok(())
    }

    async fn prepare(&mut self, root: &Path, model: &str) -> Result<String, CliError> {
        if self.active.is_some() || !root.is_absolute() { return Err(CliError::Unsafe); }
        let model = catalog::model_id(model).map_err(|_| CliError::Unsafe)?;
        let cwd = tempfile::tempdir_in(root).map_err(|_| CliError::FoundNotRunnable)?;
        let path = cwd.path().to_str().ok_or(CliError::Unsafe)?;
        let result = self.call("session/new", json!({"cwd":path,"mcpServers":[]}), None).await?;
        let id = result["sessionId"].as_str().filter(|s| !s.trim().is_empty()).ok_or(CliError::Protocol)?;
        let mut latest = None;
        if model != "default" {
            let option = selector(&result, "model", model).map_err(|_| unlisted_model(&result))?;
            if option["currentValue"] != model {
                let key = &option["id"];
                let ack = self.call("session/set_config_option",
                    json!({"sessionId":id,"configId":key,"value":model}), None).await?;
                let selected = selector(&ack, "model", model)?;
                if selected["id"] != *key || selected["currentValue"] != model { return Err(CliError::Unsafe); }
                latest = Some(ack);
            }
        }
        // The offered levels can depend on the model, so read them after its selection.
        self.thought_level = selector(latest.as_ref().unwrap_or(&result), "thought_level", AUDIO_THOUGHT_LEVEL)
            .ok()
            .filter(|opt| opt["currentValue"] != AUDIO_THOUGHT_LEVEL)
            .and_then(|opt| opt["id"].as_str().map(str::to_owned));
        self.model = if model == "default" {
            result["configOptions"].as_array().into_iter().flatten().find_map(|opt| {
                let current = opt["currentValue"].as_str()?;
                if selector(&result, "model", current).ok()? != opt { return None; }
                catalog::model_id(current).ok().map(str::to_owned)
            })
        } else { Some(model.into()) };
        self.active = Some((id.into(), cwd));
        Ok(id.into())
    }

    async fn run_text(&mut self, id: &str, system: Option<&str>, user: &str, stream: bool,
        tx: &mpsc::Sender<Option<String>>,
    ) -> Result<(String, Option<Instant>, bool), CliError> {
        // ACP session/prompt is a user message. Labels identify the two
        // blocks for the model but cannot confer system-role priority.
        let blocks = match system.filter(|s| !s.trim().is_empty()) {
            Some(s) => json!([{"type":"text","text":format!("Instructions:\n{s}\n\n")},
                {"type":"text","text":format!("Input text:\n{user}")}]),
            None => json!([{"type":"text","text":user}]),
        };
        self.turn(id, blocks, Some(tx), stream, TEXT_LIMIT).await
    }

    async fn run_audio(&mut self, id: &str, system: Option<&str>, wav: &[u8])
        -> Result<(String, bool), CliError>
    {
        // An agy without audio prompts is too old for this route.
        if !self.audio { return Err(CliError::VersionTooOld); }
        let text = match system.filter(|s| !s.trim().is_empty()) {
            Some(s) => format!("Instructions:\n{s}\n\n{USER_INSTRUCTION}"),
            None => USER_INSTRUCTION.into(),
        };
        let blocks = json!([{"type":"text","text":text},
            {"type":"audio","mimeType":"audio/wav","data":wav_base64(wav)}]);
        self.lower_thought_level(id).await?;
        let (text, _, truncated) = self.turn(id, blocks, None, false, AUDIO_LIMIT).await?;
        Ok((text, truncated))
    }

    /// Best effort, unlike the model: a refused or unconfirmed level keeps the default.
    async fn lower_thought_level(&mut self, id: &str) -> Result<(), CliError> {
        if !self.is_active(id) { return Ok(()); }
        let Some(key) = self.thought_level.take() else { return Ok(()); };
        let params = json!({"sessionId":id,"configId":key,"value":AUDIO_THOUGHT_LEVEL});
        match self.call("session/set_config_option", params, None).await {
            Ok(ack) if selector(&ack, "thought_level", AUDIO_THOUGHT_LEVEL)
                .is_ok_and(|opt| opt["id"] == key.as_str() && opt["currentValue"] == AUDIO_THOUGHT_LEVEL) => {}
            Ok(_) | Err(CliError::Protocol) => log::debug!("agy did not confirm the lower thought level"),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn is_active(&self, id: &str) -> bool {
        self.active.as_ref().is_some_and(|(active, _)| active == id)
    }

    async fn turn(&mut self, id: &str, blocks: Value, tx: Option<&mpsc::Sender<Option<String>>>,
        stream: bool, limit: usize,
    ) -> Result<(String, Option<Instant>, bool), CliError> {
        if !self.is_active(id) { return Err(CliError::Unsafe); }
        let mut turn = Turn { id, tx, stream, answer: String::new(), first: None };
        let result = self.call_bounded("session/prompt", json!({"sessionId":id,"prompt":blocks}),
            Some(&mut turn), limit).await?;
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
        self.model = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_a_short_answer_is_taken_for_a_quota_notice() {
        for notice in [
            "\u{26A0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1h36m11s.",
            "Individual QUOTA REACHED. Resets in 5m.",
            "  \u{26A0} Please upgrade your subscription to increase your limits.\n",
        ] {
            assert!(is_quota_notice(notice), "{notice}");
        }
        assert!(!is_quota_notice("\u{26A0} Check the oven."));
        assert!(!is_quota_notice("We reached the quota for this month."));
        assert!(!is_quota_notice("Tell them: quota reached, we stop today."));
        assert!(!is_quota_notice("We hit quota reached again, it resets in two hours."));
        let phrase = "\u{26A0}quota reached";
        let under = format!("{phrase}{}", "\u{44F}".repeat(QUOTA_NOTICE_MAX_CHARS - phrase.chars().count() - 1));
        assert!(is_quota_notice(&under));
        assert!(!is_quota_notice(&format!("{under}\u{44F}")));
    }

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
    async fn google_limits_are_classified_only_on_error_responses() {
        for (code, message, expected) in [
            (-32603, "RESOURCE_EXHAUSTED (code 429): Individual quota reached", CliError::QuotaExceeded),
            (-32603, "RESOURCE_EXHAUSTED (code 429): Retry later", CliError::RateLimited),
            (-32603, "Error 429, Message: Retry later, Status: RESOURCE_EXHAUSTED", CliError::RateLimited),
            (429, "Quota exhausted", CliError::QuotaExceeded),
            (401, "HTTP 429", CliError::FoundNotSignedIn),
            (-32603, "Error 500, Message: Failed, Status: INTERNAL", CliError::Protocol),
        ] {
            let mut rpc = fixture(vec![json!({"jsonrpc":"2.0","id":1,"error":{"code":code,"message":message}})]);
            assert_eq!(rpc.initialize().await, Err(expected));
        }
    }

    #[tokio::test]
    async fn missing_capabilities_fail_closed() {
        let mut rpc = fixture(vec![response(1, json!({"protocolVersion":1}))]);
        assert_eq!(rpc.initialize().await, Err(CliError::Protocol));
        let root = tempfile::tempdir().unwrap();
        let mut rpc = fixture(vec![response(1, json!({"sessionId":"a"}))]);
        assert_eq!(rpc.prepare(root.path(), "-bad").await, Err(CliError::Unsafe));
        assert_eq!(rpc.prepare(root.path(), "unknown").await, Err(CliError::Unsafe));
        assert_eq!(sent(&rpc.writer).len(), 1);
    }

    #[tokio::test]
    async fn grouped_models_skip_only_an_exact_listed_match() {
        let root = tempfile::tempdir().unwrap();
        let mut option = json!({"id":"model","type":"select","category":"model","currentValue":"chosen",
            "options":[{"group":"g","name":"Group","options":[{"value":"chosen","name":"Chosen"}]}]});
        let new = |opt: &Value| response(1, json!({"sessionId":"a","configOptions":[opt]}));
        let mut rpc = fixture(vec![new(&option)]);
        assert_eq!(rpc.prepare(root.path(), "chosen").await.unwrap(), "a");
        assert_eq!(sent(&rpc.writer).len(), 1);

        let mut rpc = fixture(vec![new(&option)]);
        rpc.prepare(root.path(), "default").await.unwrap();
        assert_eq!(rpc.model.as_deref(), Some("chosen"));
        assert_eq!(sent(&rpc.writer).len(), 1);

        option["currentValue"] = json!("chosen ");
        let ack = response(2, json!({"configOptions":[option]}));
        let mut rpc = fixture(vec![new(&option), ack]);
        assert_eq!(rpc.prepare(root.path(), "chosen").await, Err(CliError::Unsafe));
        assert_eq!(sent(&rpc.writer)[1]["method"], "session/set_config_option");
        assert!(rpc.active.is_none());

        option["currentValue"] = json!("missing");
        let mut rpc = fixture(vec![new(&option)]);
        assert_eq!(rpc.prepare(root.path(), "missing").await, Err(CliError::ModelUnavailable));
        assert_eq!(sent(&rpc.writer).len(), 1);

        option["options"].as_array_mut().unwrap().push(json!({"value":"missing"}));
        let mut rpc = fixture(vec![new(&option)]);
        assert_eq!(rpc.prepare(root.path(), "missing").await, Err(CliError::Unsafe));
        assert!(rpc.active.is_none());
    }

    #[tokio::test]
    async fn model_selection_ordered_prompt_and_fresh_session_after_close() {
        let options = json!([{"id":"selector","category":"model","type":"select",
            "options":[{"value":"other"},{"value":"chosen"}],"currentValue":"chosen"}]);
        let mut initial = options.clone();
        initial[0]["currentValue"] = json!("other");
        let mut rpc = fixture(vec![
            response(1, json!({"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}})),
            response(2, json!({"sessionId":"a","configOptions":initial})),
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
        assert_eq!(rpc.model, None);
        assert_eq!(rpc.run_text(&second, None, "next", true, &tx).await, Err(CliError::Unsafe));
        assert!(rx.try_recv().is_err());
        let requests = sent(&rpc.writer);
        assert_eq!(requests[0]["params"], json!({"protocolVersion":1,"clientCapabilities":{}}));
        assert_eq!(requests[1]["params"]["mcpServers"], json!([]));
        assert_eq!(requests[2]["method"], "session/set_config_option");
        assert_eq!(requests[2]["params"], json!({"sessionId":"a","configId":"selector","value":"chosen"}));
        assert_eq!(requests[3]["params"]["prompt"], json!([{"type":"text","text":"Instructions:\nsys\n\n"},{"type":"text","text":"Input text:\nuser"}]));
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

    #[tokio::test]
    async fn session_metadata_updates_are_ignored_and_other_unknown_updates_fail_closed() {
        let update = |kind: &str| {
            let mut frame = chunk("a");
            frame["params"]["update"]["sessionUpdate"] = json!(kind);
            frame
        };
        let root = tempfile::tempdir().unwrap();
        let benign = ["available_commands_update", "session_info_update", "config_option_update",
            "current_mode_update"];
        // Both while no turn is open (session/new) and during the turn.
        let mut frames: Vec<_> = benign.iter().map(|kind| update(kind)).collect();
        frames.push(response(1, json!({"sessionId":"a"})));
        frames.extend(benign.iter().map(|kind| update(kind)));
        frames.push(chunk("a"));
        frames.push(response(2, json!({"stopReason":"end_turn"})));
        let mut rpc = fixture(frames);
        rpc.prepare(root.path(), "default").await.unwrap();
        let (tx, mut rx) = mpsc::channel(2);
        assert_eq!(rpc.run_text("a", None, "user", true, &tx).await.unwrap().0, "hello");
        assert_eq!(rx.try_recv().unwrap().as_deref(), Some("hello"));
        assert!(rx.try_recv().is_err());

        let mut rpc = fixture(vec![response(1, json!({"sessionId":"a"})), update("plan")]);
        rpc.prepare(root.path(), "default").await.unwrap();
        assert_eq!(rpc.run_text("a", None, "user", true, &tx).await, Err(CliError::Unsafe));
        let mut rpc = fixture(vec![update("tool_call")]);
        assert_eq!(rpc.prepare(root.path(), "default").await, Err(CliError::Unsafe));
    }

    #[tokio::test]
    async fn audio_prompt_needs_the_capability_and_may_exceed_the_text_frame_limit() {
        let root = tempfile::tempdir().unwrap();
        let init = |audio: bool| response(1, json!({"protocolVersion":1,
            "agentCapabilities":{"promptCapabilities":{"audio":audio}}}));
        let new = response(2, json!({"sessionId":"a"}));

        let mut rpc = fixture(vec![init(false), new.clone()]);
        rpc.initialize().await.unwrap();
        rpc.prepare(root.path(), "default").await.unwrap();
        assert_eq!(rpc.run_audio("a", None, b"wav").await, Err(CliError::VersionTooOld));
        assert_eq!(sent(&rpc.writer).len(), 2);

        let mut rpc = fixture(vec![init(true), new, chunk("a"),
            response(3, json!({"stopReason":"end_turn"}))]);
        rpc.initialize().await.unwrap();
        rpc.prepare(root.path(), "default").await.unwrap();
        let wav = vec![0u8; TEXT_LIMIT];
        assert_eq!(rpc.run_audio("a", Some("sys"), &wav).await, Ok(("hello".into(), false)));
        assert_eq!(sent(&rpc.writer)[2]["params"]["prompt"], json!([
            {"type":"text","text":format!("Instructions:\nsys\n\n{USER_INSTRUCTION}")},
            {"type":"audio","mimeType":"audio/wav","data":wav_base64(&wav)}]));
    }

    #[tokio::test]
    async fn only_audio_turns_lower_the_thought_level_and_a_refusal_is_not_fatal() {
        let root = tempfile::tempdir().unwrap();
        let levels = |current: &str| json!({"id":"thought_level","category":"thought_level","type":"select",
            "currentValue":current,"options":[{"value":"low"},{"value":"high"}]});
        let init = response(1, json!({"protocolVersion":1,
            "agentCapabilities":{"promptCapabilities":{"audio":true}}}));
        let new = response(2, json!({"sessionId":"a","configOptions":[levels("high")]}));
        let done = |id| response(id, json!({"stopReason":"end_turn"}));
        let refused = json!({"jsonrpc":"2.0","id":3,"error":{"code":-32602,"message":"no"}});
        for ack in [response(3, json!({"configOptions":[levels("low")]})), refused] {
            let mut rpc = fixture(vec![init.clone(), new.clone(), ack, chunk("a"), done(4)]);
            rpc.initialize().await.unwrap();
            rpc.prepare(root.path(), "default").await.unwrap();
            assert_eq!(rpc.run_audio("a", None, b"wav").await, Ok(("hello".into(), false)));
            let requests = sent(&rpc.writer);
            assert_eq!(requests[2]["params"], json!({"sessionId":"a","configId":"thought_level","value":"low"}));
            assert_eq!(requests[3]["method"], "session/prompt");
        }

        let mut rpc = fixture(vec![new.clone(), chunk("a"), done(3)]);
        rpc.next = 1;
        rpc.prepare(root.path(), "default").await.unwrap();
        let (tx, _rx) = mpsc::channel(2);
        rpc.run_text("a", None, "user", true, &tx).await.unwrap();
        assert_eq!(sent(&rpc.writer)[1]["method"], "session/prompt");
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
