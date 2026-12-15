//! Connection warm-up: endpoint choice, request shape, pool reuse and cooldown.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn provider(id: &str, base_url: &str, models_endpoint: Option<&str>) -> PostProcessProvider {
    PostProcessProvider {
        id: id.to_string(),
        label: id.to_string(),
        base_url: base_url.to_string(),
        allow_base_url_edit: false,
        allow_insecure_http: false,
        models_endpoint: models_endpoint.map(str::to_string),
    }
}

struct SeenRequest {
    line: String,
    headers: Vec<(String, String)>,
}

impl SeenRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

struct MockServer {
    base_url: String,
    accepts: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<SeenRequest> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 2048];
    let header_end = loop {
        let bytes_read = stream.read(&mut chunk).await.ok()?;
        if bytes_read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..bytes_read]);
        if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8(request[..header_end].to_vec()).unwrap();
    let mut lines = head.lines();
    let line = lines.next().unwrap().to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect();
    let content_length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map(|(_, value)| value.parse::<usize>().unwrap())
        .unwrap_or(0);
    while request.len() < header_end + content_length {
        let bytes_read = stream.read(&mut chunk).await.ok()?;
        if bytes_read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..bytes_read]);
    }
    Some(SeenRequest { line, headers })
}

/// HTTP/1.1 keep-alive server: answers each request on a connection with the
/// next queued response and counts accepted connections.
async fn serve_keep_alive(responses: Vec<(&'static str, String)>) -> MockServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));

    let (accepts_seen, requests_seen) = (Arc::clone(&accepts), Arc::clone(&requests));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            accepts_seen.fetch_add(1, Ordering::SeqCst);
            let (requests, queue) = (Arc::clone(&requests_seen), Arc::clone(&queue));
            tokio::spawn(async move {
                while let Some(request) = read_request(&mut stream).await {
                    requests.lock().unwrap().push(request);
                    let Some((status, body)) = queue.lock().unwrap().pop_front() else {
                        break;
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    if stream.write_all(head.as_bytes()).await.is_err()
                        || stream.write_all(body.as_bytes()).await.is_err()
                    {
                        break;
                    }
                }
            });
        }
    });

    MockServer {
        base_url: format!("http://{address}"),
        accepts,
        requests,
    }
}

const MODELS_BODY: &str = r#"{"data":[]}"#;
const COMPLETION_BODY: &str = r#"{"choices":[{"message":{"content":"done"}}]}"#;

#[tokio::test]
async fn warm_up_and_completion_share_one_connection() {
    let server = serve_keep_alive(vec![
        ("200 OK", MODELS_BODY.to_string()),
        ("200 OK", COMPLETION_BODY.to_string()),
    ])
    .await;
    let provider = provider("groq", "https://unused.example.com/v1", Some("/models"));

    let outcome =
        warm_connection_at_base_url(&provider, "warm-key", &server.base_url, WARMUP_TIMEOUT)
            .await
            .unwrap();
    assert_eq!(
        outcome,
        WarmupOutcome::Sent {
            status: 200,
            drained_bytes: MODELS_BODY.len()
        }
    );
    tokio::time::sleep(Duration::from_millis(30)).await;

    let answer = send_chat_completion_with_messages_at_base_url(
        &provider,
        "warm-key".to_string(),
        "some/model",
        vec![user_message("hello".to_string())],
        ReasoningConfig::from_user_toggle(false, 2048),
        &server.base_url,
    )
    .await
    .unwrap();
    assert_eq!(answer.as_deref(), Some("done"));

    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].line, "GET /models HTTP/1.1");
    assert_eq!(requests[1].line, "POST /chat/completions HTTP/1.1");
    assert_eq!(requests[0].header("authorization"), Some("Bearer warm-key"));
    assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn http_errors_are_not_failures_and_their_body_is_read() {
    let error_body = "x".repeat(300);
    let server = serve_keep_alive(vec![
        ("401 Unauthorized", error_body.clone()),
        ("200 OK", COMPLETION_BODY.to_string()),
    ])
    .await;
    let provider = provider("groq", "https://unused.example.com/v1", Some("/models"));

    let outcome = warm_connection_at_base_url(&provider, "bad", &server.base_url, WARMUP_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        WarmupOutcome::Sent {
            status: 401,
            drained_bytes: error_body.len()
        }
    );
    tokio::time::sleep(Duration::from_millis(30)).await;

    // The fully read error response left the connection reusable.
    send_chat_completion_with_messages_at_base_url(
        &provider,
        "bad".to_string(),
        "some/model",
        vec![user_message("hello".to_string())],
        ReasoningConfig::from_user_toggle(false, 2048),
        &server.base_url,
    )
    .await
    .unwrap();
    assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn oversized_response_is_read_only_up_to_the_cap() {
    let body_len = WARMUP_MAX_DRAINED_BYTES + 2 * 1024 * 1024;
    let server = serve_keep_alive(vec![("200 OK", "x".repeat(body_len))]).await;
    let provider = provider("groq", "https://unused.example.com/v1", Some("/models"));

    let outcome =
        warm_connection_at_base_url(&provider, "key", &server.base_url, Duration::from_secs(20))
            .await
            .unwrap();
    let WarmupOutcome::Sent { drained_bytes, .. } = outcome else {
        panic!("expected a sent warm-up, got {outcome:?}");
    };
    assert!(drained_bytes >= WARMUP_MAX_DRAINED_BYTES);
    assert!(drained_bytes < body_len);
}

#[tokio::test]
async fn silent_server_times_out_with_an_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let _held = tokio::spawn(async move {
        let _connection = listener.accept().await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let provider = provider("groq", "https://unused.example.com/v1", Some("/models"));

    let result =
        warm_connection_at_base_url(&provider, "key", &base_url, Duration::from_millis(150)).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn auth_headers_follow_the_provider() {
    let server = serve_keep_alive(vec![
        ("200 OK", MODELS_BODY.to_string()),
        ("200 OK", MODELS_BODY.to_string()),
        ("200 OK", MODELS_BODY.to_string()),
    ])
    .await;
    for id in ["anthropic", "openrouter", "groq"] {
        let provider = provider(id, "https://unused.example.com/v1", Some("/models"));
        warm_connection_at_base_url(&provider, "secret", &server.base_url, WARMUP_TIMEOUT)
            .await
            .unwrap();
    }
    let requests = server.requests.lock().unwrap();

    assert_eq!(requests[0].line, "GET /models?limit=1 HTTP/1.1");
    assert_eq!(requests[0].header("x-api-key"), Some("secret"));
    assert_eq!(requests[0].header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(requests[0].header("authorization"), None);

    assert_eq!(requests[1].line, "GET /key HTTP/1.1");
    assert_eq!(requests[1].header("authorization"), Some("Bearer secret"));
    assert_eq!(requests[1].header("x-openrouter-title"), Some("AivoRelay"));

    assert_eq!(requests[2].line, "GET /models HTTP/1.1");
    assert_eq!(requests[2].header("authorization"), Some("Bearer secret"));
    assert_eq!(requests[2].header("x-openrouter-title"), None);
}

#[test]
fn endpoint_is_chosen_per_provider() {
    let openrouter = provider("openrouter", "https://openrouter.ai/api/v1", Some("/models"));
    assert_eq!(
        warmup_url(&openrouter, "https://openrouter.ai/api/v1").unwrap(),
        "https://openrouter.ai/api/v1/key"
    );
    let custom_openrouter = provider("custom", "https://openrouter.ai/api/v1/", None);
    assert_eq!(
        warmup_url(&custom_openrouter, "https://openrouter.ai/api/v1").unwrap(),
        "https://openrouter.ai/api/v1/key"
    );
    let anthropic = provider("anthropic", "https://api.anthropic.com/v1", Some("/models"));
    assert_eq!(
        warmup_url(&anthropic, "https://api.anthropic.com/v1").unwrap(),
        "https://api.anthropic.com/v1/models?limit=1"
    );
    let groq = provider("groq", "https://api.groq.com/openai/v1", Some("/models"));
    assert_eq!(
        warmup_url(&groq, "https://api.groq.com/openai/v1").unwrap(),
        "https://api.groq.com/openai/v1/models"
    );
    let custom = provider("custom", "https://llm.example.com/v1", Some("catalog"));
    assert_eq!(
        warmup_url(&custom, "https://llm.example.com/v1").unwrap(),
        "https://llm.example.com/v1/catalog"
    );
}

#[test]
fn models_endpoint_on_another_origin_is_never_contacted() {
    for endpoint in [
        "https://models.example.com/catalog",
        "http://llm.example.com/v1/models",
        "https://llm.example.com:8443/v1/models",
    ] {
        let custom = provider("custom", "https://llm.example.com/v1", Some(endpoint));
        assert!(
            warmup_url(&custom, "https://llm.example.com/v1").is_err(),
            "{endpoint} must be rejected"
        );
    }
    let same_origin = provider(
        "custom",
        "https://llm.example.com/v1",
        Some("https://LLM.example.com:443/other/models"),
    );
    assert_eq!(
        warmup_url(&same_origin, "https://llm.example.com/v1").unwrap(),
        "https://LLM.example.com:443/other/models"
    );
}

#[tokio::test]
async fn cross_origin_models_endpoint_sends_nothing() {
    let provider = provider(
        "custom",
        "https://llm.example.com/v1",
        Some("https://elsewhere.example.com/models"),
    );
    let outcome =
        warm_connection_at_base_url(&provider, "key", "https://llm.example.com/v1", WARMUP_TIMEOUT)
            .await
            .unwrap();
    assert!(matches!(outcome, WarmupOutcome::Skipped(_)));
}

#[tokio::test]
async fn warm_up_is_skipped_without_network_when_not_useful() {
    // Apple Intelligence is on-device.
    let apple = provider(
        crate::settings::APPLE_INTELLIGENCE_PROVIDER_ID,
        "",
        None,
    );
    assert!(matches!(
        warm_post_process_connection(&apple, "key".into()).await,
        Ok(WarmupOutcome::Skipped(_))
    ));
    // A local server is not worth warming (and bypasses the proxy pool).
    for base in ["http://127.0.0.1:1/v1", "http://localhost:11434/v1"] {
        let local = provider("custom", base, None);
        assert_eq!(
            warm_post_process_connection(&local, String::new())
                .await
                .unwrap(),
            WarmupOutcome::Skipped("local server")
        );
    }
    // Built-in providers need a key; blank counts as missing.
    let openai = provider("openai", "https://api.openai.com/v1", Some("/models"));
    assert_eq!(
        warm_post_process_connection(&openai, "  ".into())
            .await
            .unwrap(),
        WarmupOutcome::Skipped("no API key")
    );
    // An invalid custom URL is an error, not a request.
    let invalid = provider("custom", "not a url", None);
    assert!(warm_post_process_connection(&invalid, String::new())
        .await
        .is_err());
}

#[test]
fn origin_keys_ignore_case_path_and_default_ports() {
    assert_eq!(
        origin_key("https://API.Example.com/v1/models"),
        origin_key("https://api.example.com:443/other")
    );
    assert_ne!(
        origin_key("https://api.example.com/v1"),
        origin_key("http://api.example.com/v1")
    );
    assert_ne!(
        origin_key("https://api.example.com/v1"),
        origin_key("https://api.example.com:8443/v1")
    );
    assert_eq!(origin_key("not a url"), None);
}

#[test]
fn warm_up_cooldown_is_per_origin_and_expires() {
    let start = Instant::now();
    let mut activity = HashMap::new();
    let a = "https://a.example.com:443";
    let b = "https://b.example.com:443";

    assert!(reserve_warmup(&mut activity, a, start));
    assert!(!reserve_warmup(&mut activity, a, start + Duration::from_secs(29)));
    assert!(reserve_warmup(&mut activity, b, start + Duration::from_secs(29)));
    assert!(reserve_warmup(&mut activity, a, start + Duration::from_secs(31)));
    // The window restarts from the newer claim.
    assert!(!reserve_warmup(&mut activity, a, start + Duration::from_secs(60)));
}

#[test]
fn real_requests_postpone_the_warm_up_and_old_entries_are_pruned() {
    let start = Instant::now();
    let mut activity = HashMap::new();
    let origin = "https://a.example.com:443";

    record_origin_activity(&mut activity, origin.to_string(), start);
    assert!(!reserve_warmup(&mut activity, origin, start + Duration::from_secs(10)));
    assert!(reserve_warmup(&mut activity, origin, start + Duration::from_secs(40)));

    record_origin_activity(
        &mut activity,
        "https://b.example.com:443".to_string(),
        start + Duration::from_secs(200),
    );
    assert_eq!(activity.len(), 1, "expired origins are dropped");
}

#[test]
fn building_a_provider_request_records_origin_activity() {
    let url = "https://activity-test.invalid:9443/v1/models";
    let provider = provider("groq", "https://activity-test.invalid:9443/v1", None);
    let client = create_client(&provider, "key").unwrap();
    let _request = client.get(url);

    let origin = origin_key(url).unwrap();
    let mut activity = ORIGIN_ACTIVITY.lock().unwrap();
    assert!(!reserve_warmup(&mut activity, &origin, Instant::now()));
}
