use anyhow::{bail, Result};
use crate::managers::stt_audio::AudioClip;
use crate::managers::subscription_cli::codex::{check_login_with, check_login_with_resolved, Session};
use crate::managers::subscription_cli::discovery::ResolvedExe;
pub(crate) use crate::managers::subscription_cli::codex::{check_login, codex_path};

/// One-shot transcription: fresh app-server, one ephemeral thread, then shutdown.
/// Used outside dictation (file transcription, benchmark, retries).
pub(super) async fn transcribe(
    clip: &AudioClip,
    prompt: &str,
    effort: &str,
    fast: bool,
    fallback_ready: bool,
) -> Result<String> {
    if clip.bytes().is_empty() {
        bail!("Audio input is empty");
    }

    let exe = codex_path()?;
    let checked = check_login_with(&exe).await?;

    let mut session = Session::start(&checked, None).await?;
    let result = async {
        let thread_id = session.start_thread(prompt).await?;
        let audio_path = session.attach_audio(clip)?;
        session
            .run_turn(&thread_id, &audio_path, effort, fast, fallback_ready)
            .await
    }
    .await;
    // Ends the process before its working directory and audio are removed.
    session.shutdown().await;
    result
}

/// A secondary Codex profile is deliberately run outside the shared selected
/// profile pool. Its resolved executable and CODEX_HOME remain request-local.
pub(super) async fn transcribe_with_profile(
    exe: &ResolvedExe,
    clip: &AudioClip,
    prompt: &str,
    effort: &str,
    fast: bool,
    fallback_ready: bool,
) -> Result<String> {
    if clip.bytes().is_empty() {
        bail!("Audio input is empty");
    }

    check_login_with_resolved(exe).await?;
    let mut session = Session::start_for_profile(exe).await?;
    let result = async {
        let thread_id = session.start_thread(prompt).await?;
        let audio_path = session.attach_audio(clip)?;
        session.run_turn(&thread_id, &audio_path, effort, fast, fallback_ready).await
    }
    .await;
    session.shutdown().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use crate::url_security::ASTRA_MODEL;
    use crate::managers::subscription_cli::codex::{thread_start_params, turn_start_params};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use crate::managers::subscription_cli::codex::{is_for_thread, is_retry_notice, read_turn_result};

    #[test]
    fn thread_is_ephemeral_with_the_exact_prompt_and_no_tools() {
        let params = thread_start_params(Some(ASTRA_MODEL), "Only this prompt.");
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
        assert_eq!(on["input"][1], json!({"type":"localAudio","path":"a.wav"}));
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
        let script = format!("{}\n{script}", json!({"id":1,"result":{"turn":{"id":"v"}}}));
        read_turn_result(&mut BufReader::new(script.as_bytes()), "t1", fallback_ready, 1).await
    }

    #[tokio::test]
    async fn early_transcript_and_completion_wait_for_start_reply() {
        let mut messages = vec![
            agent_message("t1", "Hello"),
            agent_message("t2", "foreign"),
            agent_message("t1", "world"),
            completed("t1"),
            json!({"id":1,"result":{"turn":{"id":"v"}}}),
        ];
        let script = ndjson(&messages);
        assert_eq!(read_turn_result(&mut script.as_bytes(), "t1", false, 1).await.unwrap(), "Hello world");
        messages[4] = json!({"id":1,"error":{"message":"failed"}});
        let script = ndjson(&messages);
        assert!(read_turn_result(&mut script.as_bytes(), "t1", false, 1).await.is_err());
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
    async fn last_profile_can_recover_when_the_only_later_route_is_disabled() {
        use super::super::{any_usable_after, Stage, StageTarget};
        use crate::settings::{get_default_settings, AstraFallbackRoute};

        let settings = get_default_settings();
        let stages = [
            Stage {
                target: StageTarget::Fallback(AstraFallbackRoute::CodexProfile { profile: "secondary".into() }),
                step_id: "secondary".into(),
                initial_key_id: None,
                key_slot: None,
                cooldown_hours: 0,
            },
            Stage {
                target: StageTarget::Fallback(AstraFallbackRoute::OpenAi),
                step_id: "api-openai".into(),
                initial_key_id: None,
                key_slot: None,
                cooldown_hours: 0,
            },
        ];
        let ready = any_usable_after(&stages, 0, &settings, &settings.remote_stt, false);
        let script = ndjson(&[
            retry_notice("t1"), retry_notice("t1"),
            agent_message("t1", "Recovered"), completed("t1"),
        ]);
        assert_eq!(turn_result(&script, ready).await.unwrap(), "Recovered");
    }

    #[tokio::test]
    async fn early_fallback_exit_leaves_the_rest_of_the_stream_unread() {
        let script = ndjson(&[
            json!({"id":1,"result":{"turn":{"id":"v"}}}),
            retry_notice("t1"),
            retry_notice("t1"),
            agent_message("t1", "Recovered"),
        ]);
        let mut reader = BufReader::new(script.as_bytes());
        assert!(read_turn_result(&mut reader, "t1", true, 1).await.is_err());
        let mut rest = String::new();
        reader.read_line(&mut rest).await.unwrap();
        assert!(rest.contains("Recovered"), "{rest}");
    }

    #[tokio::test]
    async fn transcript_excludes_commentary_even_when_only_announced_at_start() {
        let script = ndjson(&[
            json!({"method":"item/started","params":{"threadId":"t1","item":{
                "type":"agentMessage","id":"a","phase":"commentary"
            }}}),
            json!({"method":"item/completed","params":{"threadId":"t1","item":{
                "type":"agentMessage","id":"a","text":"Checking audio"
            }}}),
            json!({"method":"item/completed","params":{"threadId":"t1","item":{
                "type":"agentMessage","phase":"commentary","text":"Almost done"
            }}}),
            json!({"method":"item/completed","params":{"threadId":"t1","item":{
                "type":"agentMessage","phase":"final_answer","text":"Hello"
            }}}),
            agent_message("t1", "world"),
            completed("t1"),
        ]);
        assert_eq!(turn_result(&script, false).await.unwrap(), "Hello world");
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
