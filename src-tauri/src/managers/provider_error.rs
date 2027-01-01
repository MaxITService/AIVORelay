use reqwest::StatusCode;
use serde_json::Value;

const MAX_SAFE_ERROR_CHARS: usize = 2_000;
const MAX_CODE_BYTES: usize = 128;

/// Keep the transport status distinct from a gateway's upstream error code.
pub(crate) fn parse_provider_error(body: &[u8], status: StatusCode, api_key: &str) -> String {
    let body = String::from_utf8_lossy(body);
    let json = serde_json::from_str::<Value>(&body).ok();
    let (message, code) = match &json {
        Some(json) => provider_details(json, Some(api_key)),
        // A truncated JSON response can still contain private metadata.
        None if body.trim_start().starts_with(['{', '[']) => (String::new(), None),
        None => (safe_text(&redact_secrets(&body, Some(api_key))), None),
    };
    let http = format!("HTTP {}", status.as_u16());
    let code = code.filter(|code| code != status.as_str());
    let detail = if message.is_empty() {
        http
    } else if message.starts_with(&status.to_string()) {
        // A bare status line such as "401 Unauthorized" already has the number.
        format!("HTTP {message}")
    } else if contains_http_status(
        &bounded_text(&message, message_limit(code.as_deref())),
        status.as_str(),
    ) {
        message
    } else {
        format!("{http}: {message}")
    };
    with_provider_code(detail, code)
}

/// WebSocket and CLI errors have no transport status.
pub(crate) fn parse_provider_error_value(json: &Value, fallback: &str, api_key: Option<&str>) -> String {
    let (mut message, code) = provider_details(json, api_key);
    if message.is_empty() {
        message = safe_text(&redact_secrets(fallback, api_key));
    }
    with_provider_code(message, code)
}

// Redact decoded fields before any limit can split an echoed key.
fn provider_details(json: &Value, api_key: Option<&str>) -> (String, Option<String>) {
    let code = [
        "/error/type",
        "/error/code",
        "/detail/code",
        "/detail/status",
        "/code",
        "/error_code",
        "/err_code",
        "/message_type",
    ]
    .into_iter()
    .find_map(|pointer| match json.pointer(pointer)? {
        // Keep the permanent quota signal even when the gateway code is just 429.
        value if pointer == "/error/type" => value
            .as_str()
            .filter(|kind| *kind == "insufficient_quota")
            .map(str::to_owned),
        Value::Number(number) => {
            let code = number.to_string();
            (code.len() <= MAX_CODE_BYTES && redact_secrets(&code, api_key) == code).then_some(code)
        }
        Value::String(value) => {
            let code = safe_text(&redact_secrets(value, api_key));
            if code.is_empty()
                || code.len() > MAX_CODE_BYTES
                || (pointer == "/message_type" && code == "error")
                || code.contains(['{', '}', '[', ']', '\n', '\t'])
            {
                None
            } else {
                Some(code)
            }
        }
        _ => None,
    });

    // Never stringify an error object: it can include raw gateway metadata.
    let message = [
        "/error/message",
        "/detail/message",
        "/error_message",
        "/message",
        "/detail",
        "/error",
        "/title",
        "/err_msg",
        "",
    ]
    .into_iter()
    .filter_map(|pointer| json.pointer(pointer)?.as_str())
    .map(|text| safe_text(&redact_secrets(text, api_key)))
    .find(|text| !text.is_empty())
    .unwrap_or_default();
    (message, code)
}

// A count such as "max 500 characters" doesn't identify the HTTP status.
fn contains_http_status(message: &str, status: &str) -> bool {
    static STATUS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:http(?:/\d(?:\.\d)?)?|status(?: code)?)\s*[:=]?\s*([0-9]{3})\b")
            .expect("valid HTTP status pattern")
    });
    STATUS.captures_iter(message).any(|found| &found[1] == status)
}

fn contains_code(message: &str, code: &str) -> bool {
    let is_identifier = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    message.match_indices(code).any(|(start, _)| {
        !message[..start].ends_with(is_identifier)
            && !message[start + code.len()..].starts_with(is_identifier)
    })
}

fn message_limit(code: Option<&str>) -> usize {
    MAX_SAFE_ERROR_CHARS - code.map_or(0, |code| " (code: )".len() + code.chars().count())
}

fn with_provider_code(message: String, code: Option<String>) -> String {
    let message = safe_text(&message);
    let Some(code) = code.filter(|code| !contains_code(&message, code)) else {
        return message;
    };
    if message.is_empty() {
        return format!("code: {code}");
    }
    let detail = bounded_text(&message, message_limit(Some(&code)));
    format!("{detail} (code: {code})")
}

pub(crate) fn api_key_redaction_marker(api_key: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(api_key.trim().as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("[redacted key, SHA-256: {}]", &digest[..16])
}

/// Redacts a literal API key (with its deterministic SHA-256 marker), ElevenLabs
/// single-use tokens (`sutkn_*`), and `xi-api-key` header/query values from
/// user-facing or logged error strings.
pub(crate) fn redact_secrets(value: &str, api_key: Option<&str>) -> String {
    if value.is_empty() {
        return String::new();
    }

    let mut redacted = value.to_string();
    if let Some(raw_key) = api_key {
        let trimmed = raw_key.trim();
        if !trimmed.is_empty() {
            let marker = api_key_redaction_marker(trimmed);
            if raw_key != trimmed && !raw_key.is_empty() {
                redacted = redacted.replace(raw_key, &marker);
            }
            redacted = redacted.replace(trimmed, &marker);
        }
    }

    // Redact any ElevenLabs single-use token (`sutkn_<token>`) that may appear in URLs or payloads.
    redacted = redact_prefixed_token(&redacted, "sutkn_", "sutkn_[REDACTED]");
    // Redact any residual `xi-api-key` header or query parameter values not already replaced above.
    redacted = redact_xi_api_key_patterns(&redacted);
    redacted
}

fn redact_prefixed_token(input: &str, prefix: &str, replacement: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        output.push_str(&rest[..idx]);
        let after_prefix = &rest[idx + prefix.len()..];
        let token_len = after_prefix
            .bytes()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'-' | b'.')
            })
            .count();
        if token_len > 0 && !after_prefix.starts_with("[REDACTED]") {
            output.push_str(replacement);
            rest = &after_prefix[token_len..];
        } else {
            output.push_str(prefix);
            rest = after_prefix;
        }
    }
    output.push_str(rest);
    output
}

fn redact_xi_api_key_patterns(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let needle = "xi-api-key";
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;

    while let Some(rel_idx) = lower[cursor..].find(needle) {
        let key_start = cursor + rel_idx;
        let after_name = key_start + needle.len();
        output.push_str(&input[cursor..after_name]);

        let remainder = &input[after_name..];
        let mut chars = remainder.char_indices().peekable();
        let mut sep_end = 0;
        let mut saw_delimiter = false;

        while let Some(&(idx, ch)) = chars.peek() {
            if ch.is_whitespace() || ch == '"' || ch == '\'' {
                sep_end = idx + ch.len_utf8();
                chars.next();
            } else if !saw_delimiter && (ch == ':' || ch == '=') {
                saw_delimiter = true;
                sep_end = idx + ch.len_utf8();
                chars.next();
            } else {
                break;
            }
        }

        if !saw_delimiter {
            cursor = after_name;
            continue;
        }

        output.push_str(&remainder[..sep_end]);
        let value_part = &remainder[sep_end..];
        if value_part.starts_with("[redacted key,") || value_part.starts_with("[REDACTED]") {
            cursor = after_name + sep_end;
            continue;
        }

        let secret_len = value_part
            .bytes()
            .take_while(|byte| {
                !byte.is_ascii_whitespace()
                    && !matches!(
                        *byte,
                        b'"' | b'\'' | b',' | b';' | b'&' | b')' | b']' | b'}'
                    )
            })
            .count();
        if secret_len > 0 {
            output.push_str("[REDACTED]");
            cursor = after_name + sep_end + secret_len;
        } else {
            cursor = after_name + sep_end;
        }
    }

    output.push_str(&input[cursor..]);
    output
}

pub(crate) fn safe_text(value: &str) -> String {
    bounded_text(value, MAX_SAFE_ERROR_CHARS)
}

fn bounded_text(value: &str, limit: usize) -> String {
    let mut output = String::new();
    let mut count = 0;
    for ch in value.chars() {
        if count >= limit {
            output.push('…');
            break;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            output.push(ch);
            count += 1;
        }
    }
    output.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::{parse_provider_error, parse_provider_error_value, redact_secrets};
    use reqwest::StatusCode;
    use serde_json::json;

    #[test]
    fn openrouter_generic_error_keeps_distinct_upstream_and_http_codes() {
        let body = br#"{"error":{"message":"Provider returned an error","code":401,
            "metadata":{"raw":"private upstream response"}}}"#;
        assert_eq!(
            parse_provider_error(body, StatusCode::UNAUTHORIZED, ""),
            "HTTP 401: Provider returned an error"
        );
        assert_eq!(
            parse_provider_error(body, StatusCode::BAD_GATEWAY, ""),
            "HTTP 502: Provider returned an error (code: 401)"
        );
    }

    #[test]
    fn unrelated_counts_do_not_hide_the_http_status() {
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        assert_eq!(
            parse_provider_error(b"max 500 characters", status, ""),
            "HTTP 500: max 500 characters"
        );
        assert_eq!(
            parse_provider_error(b"401 Unauthorized", StatusCode::UNAUTHORIZED, ""),
            "HTTP 401 Unauthorized"
        );
        for message in ["HTTP 500", "server status=500", "HTTP/1.1 500 Server Error"] {
            assert_eq!(parse_provider_error(message.as_bytes(), status, ""), message);
        }
    }

    #[test]
    fn codes_already_visible_are_not_repeated_or_matched_inside_larger_numbers() {
        assert_eq!(
            parse_provider_error(br#"{"message":"HTTP 401 Unauthorized","code":"401"}"#, StatusCode::UNAUTHORIZED, ""),
            "HTTP 401 Unauthorized"
        );
        assert_eq!(
            parse_provider_error(br#"{"message":"Request 14012 failed","code":"401"}"#, StatusCode::BAD_GATEWAY, ""),
            "HTTP 502: Request 14012 failed (code: 401)"
        );
        assert_eq!(
            parse_provider_error_value(&json!({"message":"Denied (code: invalid_key)", "code":"invalid_key"}), "", None),
            "Denied (code: invalid_key)"
        );
    }

    #[test]
    fn code_only_and_unknown_errors_never_dump_raw_metadata() {
        let body = br#"{"error":{"code":null,"metadata":{"raw":"private"}},"code":401}"#;
        assert_eq!(
            parse_provider_error(body, StatusCode::BAD_GATEWAY, ""),
            "HTTP 502 (code: 401)"
        );
        assert_eq!(
            parse_provider_error_value(&json!({"error":{"code":-32000}}), "RPC error", None),
            "RPC error (code: -32000)"
        );
        assert_eq!(
            parse_provider_error_value(&json!({"detail":[{"raw":"private"}]}), "Unknown", None),
            "Unknown"
        );
        assert_eq!(
            parse_provider_error(br#"{"metadata":{"raw":"private"#, StatusCode::BAD_GATEWAY, ""),
            "HTTP 502"
        );
    }

    #[test]
    fn long_messages_keep_codes_and_redact_known_secrets() {
        let body = json!({"message": format!("xi-api-key: secret sutkn_private {}", "界".repeat(2200)), "code":401});
        let text = parse_provider_error(body.to_string().as_bytes(), StatusCode::BAD_GATEWAY, "");
        assert!(text.starts_with("HTTP 502: xi-api-key: [REDACTED] sutkn_[REDACTED]"));
        assert!(text.ends_with("… (code: 401)"));
        assert_eq!(text.chars().count(), 2001);
    }

    #[test]
    fn deepgram_errors_keep_their_message_and_code() {
        let body = br#"{"err_code":"INVALID_AUTH","err_msg":"Invalid credentials.","request_id":"private"}"#;
        assert_eq!(
            parse_provider_error(body, StatusCode::UNAUTHORIZED, ""),
            "HTTP 401: Invalid credentials. (code: INVALID_AUTH)"
        );
    }

    #[test]
    fn quota_type_survives_http_429_without_exposing_other_metadata() {
        let status = StatusCode::TOO_MANY_REQUESTS;
        for body in [
            r#"{"error":{"type":"insufficient_quota"}}"#,
            r#"{"error":{"type":"insufficient_quota","metadata":{"raw":"private"}},"code":429}"#,
        ] {
            assert_eq!(
                parse_provider_error(body.as_bytes(), status, ""),
                "HTTP 429 (code: insufficient_quota)"
            );
        }
        assert_eq!(
            parse_provider_error(
                br#"{"error":{"type":"private","code":"rate_limit_exceeded"}}"#,
                status,
                "",
            ),
            "HTTP 429 (code: rate_limit_exceeded)"
        );
    }

    #[test]
    fn echoed_keys_are_redacted_before_reserving_space_for_codes() {
        let key = "PRIVATE-\"synthetic-key";
        let message = format!("{}{key}", "界".repeat(1970));
        let payload = json!({"error": {"message": message, "code": 401, "metadata": {"raw": "hidden"}}});
        let http = parse_provider_error(payload.to_string().as_bytes(), StatusCode::BAD_GATEWAY, key);
        assert!(http.starts_with("HTTP 502: "));
        let realtime = parse_provider_error_value(&payload, "", Some(key));
        for text in [http, realtime] {
            assert!(text.contains("[redact"));
            assert!(!text.contains("PRIVATE"));
            assert!(!text.contains("hidden"));
            assert!(text.ends_with("… (code: 401)"));
            assert_eq!(text.chars().count(), 2001);
        }
    }

    #[test]
    fn plain_text_and_fallback_redact_before_the_character_limit() {
        let key = "PRIVATE-synthetic-key";
        let message = format!("{}{key}", "x".repeat(1982));
        let http = parse_provider_error(message.as_bytes(), StatusCode::BAD_GATEWAY, key);
        let fallback = parse_provider_error_value(&json!({"code": key}), &message, Some(key));
        for text in [http, fallback] {
            assert!(!text.contains("PRIVATE"));
            assert!(text.ends_with('…'));
            assert_eq!(text.chars().count(), 2001);
        }
    }

    #[test]
    fn extracts_openai_message_and_code() {
        let body = br#"{
            "error": {
                "message": "You exceeded your current quota.",
                "code": "insufficient_quota"
            }
        }"#;

        assert_eq!(
            parse_provider_error(body, StatusCode::TOO_MANY_REQUESTS, ""),
            "HTTP 429: You exceeded your current quota. (code: insufficient_quota)"
        );
    }

    #[test]
    fn extracts_elevenlabs_detail_object_and_realtime_error_frames() {
        let detail_body = br#"{
            "detail": {
                "status": "invalid_api_key",
                "message": "Invalid API key provided."
            }
        }"#;
        assert_eq!(
            parse_provider_error(detail_body, StatusCode::UNAUTHORIZED, ""),
            "HTTP 401: Invalid API key provided. (code: invalid_api_key)"
        );

        let ws_error = json!({
            "message_type": "commit_throttled",
            "error": "Commit throttled due to insufficient audio."
        });
        assert_eq!(
            parse_provider_error_value(&ws_error, "ElevenLabs Realtime error", None),
            "Commit throttled due to insufficient audio. (code: commit_throttled)"
        );
    }

    #[test]
    fn redacts_literal_api_keys_single_use_tokens_and_xi_api_key_headers() {
        let key = "xi-secret-12345";
        let raw = format!(
            "Failed with key {key}, header xi-api-key: another-secret-token and token=sutkn_abc123XYZ_99"
        );
        let safe = redact_secrets(&raw, Some(key));
        assert!(!safe.contains(key));
        assert!(!safe.contains("another-secret-token"));
        assert!(!safe.contains("sutkn_abc123XYZ_99"));
        assert!(safe.contains("[redacted key, SHA-256:"));
        assert!(safe.contains("xi-api-key: [REDACTED]"));
        assert!(safe.contains("sutkn_[REDACTED]"));
    }

    #[test]
    fn preserves_plain_provider_errors() {
        assert_eq!(
            parse_provider_error(b"upstream unavailable", StatusCode::BAD_GATEWAY, ""),
            "HTTP 502: upstream unavailable"
        );
    }

    #[test]
    fn empty_provider_responses_preserve_the_http_status() {
        assert_eq!(
            parse_provider_error(b" \r\n\t ", StatusCode::UNAUTHORIZED, ""),
            "HTTP 401"
        );
        assert_eq!(
            parse_provider_error(b"{}", StatusCode::SERVICE_UNAVAILABLE, ""),
            "HTTP 503"
        );
    }

    #[test]
    fn nested_provider_details_take_precedence_over_generic_gateway_errors() {
        let payload = json!({
            "error": { "message": "Model is unavailable", "code": "model_not_found" },
            "message": "Gateway request failed",
            "code": "gateway_error"
        });

        assert_eq!(
            parse_provider_error_value(&payload, "HTTP 502", None),
            "Model is unavailable (code: model_not_found)"
        );
    }

    #[test]
    fn provider_messages_strip_control_characters_but_keep_readable_layout() {
        let payload = json!({ "message": " \u{0000}Retry\u{0007}\n\tafter 30 seconds\r " });

        assert_eq!(
            parse_provider_error_value(&payload, "HTTP 429", None),
            "Retry\n\tafter 30 seconds"
        );
    }

    #[test]
    fn unicode_provider_errors_are_bounded_without_splitting_characters() {
        let message = "界".repeat(2_000);
        assert_eq!(
            parse_provider_error_value(&json!({ "message": &message }), "HTTP 500", None),
            message
        );

        let oversized = format!("{}界", message);
        assert_eq!(
            parse_provider_error_value(&json!({ "message": oversized }), "HTTP 500", None),
            format!("{}…", message)
        );
    }

    #[test]
    fn websocket_errors_use_the_same_shape() {
        let payload = json!({
            "type": "error",
            "error": {
                "message": "Invalid language code.",
                "code": "invalid_value"
            }
        });

        assert_eq!(
            parse_provider_error_value(&payload, "Provider returned an error", None),
            "Invalid language code. (code: invalid_value)"
        );
    }
}
