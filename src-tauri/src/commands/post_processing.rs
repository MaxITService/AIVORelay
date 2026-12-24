use crate::llm_client::{
    self, ConnectionTestErrorKind, CONNECTION_TEST_TIMEOUT,
};
use crate::managers::subscription_cli::{
    catalog::{self, CliError},
    child::StatusRunner,
    pool,
    status::{CliReport, CliStatus, CliSurface},
    CHECKS,
};
use crate::settings::{
    get_settings, AppSettings, PostProcessProvider, APPLE_INTELLIGENCE_PROVIDER_ID,
};
use crate::url_security::canonical_llm_provider_base_url;
use serde::Serialize;
use specta::Type;
use std::time::{Duration, Instant};
use tauri::AppHandle;

const CLI_CONNECTION_TEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Type)]
#[serde(rename_all = "camelCase")]
pub struct PostProcessConnectionTestResult {
    pub ok: bool,
    pub message: String,
    pub latency_ms: u64,
    pub model: Option<String>,
    pub error_kind: Option<ConnectionTestErrorKind>,
}

impl PostProcessConnectionTestResult {
    fn success(message: impl Into<String>, latency_ms: u64, model: Option<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            latency_ms,
            model,
            error_kind: None,
        }
    }

    fn failure(
        kind: ConnectionTestErrorKind,
        message: impl Into<String>,
        latency_ms: u64,
        model: Option<String>,
    ) -> Self {
        Self {
            ok: false,
            message: message.into(),
            latency_ms,
            model,
            error_kind: Some(kind),
        }
    }
}

#[cfg_attr(test, derive(Debug))]
struct PreparedHttpConnectionTest {
    provider: PostProcessProvider,
    model: String,
    api_key: String,
}

fn resolve_effective_provider_id(
    settings: &AppSettings,
    provider_id: Option<&str>,
) -> String {
    provider_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| settings.post_process_provider_id.trim().to_string())
}

fn resolve_effective_model(
    settings: &AppSettings,
    provider_id: &str,
    model: Option<&str>,
) -> String {
    model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            settings
                .post_process_models
                .get(provider_id)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default()
}

fn prepare_http_connection_test(
    settings: &AppSettings,
    provider_id: Option<&str>,
    model: Option<&str>,
    base_url: Option<&str>,
    api_key: String,
) -> Result<PreparedHttpConnectionTest, PostProcessConnectionTestResult> {
    let effective_provider_id = resolve_effective_provider_id(settings, provider_id);
    if effective_provider_id.is_empty() {
        return Err(PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::Config,
            "No post-processing provider is selected.",
            0,
            None,
        ));
    }

    let Some(saved_provider) = settings.post_process_provider(&effective_provider_id) else {
        return Err(PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::Config,
            format!("Post-processing provider '{effective_provider_id}' was not found."),
            0,
            None,
        ));
    };

    let mut provider = saved_provider.clone();
    let saved_base_url = saved_provider.base_url.trim().to_string();
    let requested_override = base_url
        .map(str::trim)
        .filter(|value| !value.is_empty());

    // Only the Custom provider accepts caller-supplied Base URL overrides.
    // Known providers stay locked to their canonical HTTPS endpoints.
    if provider.id == "custom" {
        if let Some(override_url) = requested_override {
            provider.base_url = override_url.to_string();
        }
    }

    let validated_base_url = match canonical_llm_provider_base_url(&provider) {
        Ok(url) => url,
        Err(message) => {
            return Err(PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Config,
                message,
                0,
                None,
            ));
        }
    };
    provider.base_url = validated_base_url.clone();

    let effective_model = resolve_effective_model(settings, &provider.id, model);
    if effective_model.is_empty() {
        return Err(PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::Config,
            format!(
                "No model is configured for {}. Select or enter a model ID first.",
                provider.label
            ),
            0,
            None,
        ));
    }

    let trimmed_key = api_key.trim();
    if provider.id != "custom" && trimmed_key.is_empty() {
        return Err(PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::Auth,
            format!(
                "No API key is configured for {}. Add an API key before testing the connection.",
                provider.label
            ),
            0,
            Some(effective_model),
        ));
    }

    // Never send a stored Custom API key to a different, unsaved host origin.
    if provider.id == "custom" && !trimmed_key.is_empty() {
        let saved_origin = llm_client::origin_key(&saved_base_url);
        let tested_origin = llm_client::origin_key(&validated_base_url);
        if saved_origin != tested_origin {
            return Err(PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Config,
                "The Base URL has unsaved changes. Save the new Base URL before testing with a stored API key.",
                0,
                Some(effective_model),
            ));
        }
    }

    Ok(PreparedHttpConnectionTest {
        provider,
        model: effective_model,
        api_key: trimmed_key.to_string(),
    })
}

fn classify_cli_report(
    provider_label: &str,
    model: Option<String>,
    report: &CliReport,
    latency_ms: u64,
) -> PostProcessConnectionTestResult {
    match report.status {
        CliStatus::Ready => {
            let message = match report.version.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                Some(version) => format!("{provider_label} CLI is ready (v{version})."),
                None => format!("{provider_label} CLI is ready."),
            };
            PostProcessConnectionTestResult::success(message, latency_ms, model)
        }
        CliStatus::NotFound => PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::CliUnavailable,
            format!(
                "{provider_label} CLI was not found. Install it or choose its executable path."
            ),
            latency_ms,
            model,
        ),
        CliStatus::FoundNotSignedIn => PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::Auth,
            format!(
                "{provider_label} CLI is not signed in. Sign in via terminal and try again."
            ),
            latency_ms,
            model,
        ),
        CliStatus::VersionTooOld => PostProcessConnectionTestResult::failure(
            ConnectionTestErrorKind::CliUnavailable,
            format!("{provider_label} CLI version is too old. Update the CLI and try again."),
            latency_ms,
            model,
        ),
        CliStatus::FoundNotRunnable => match report.reason {
            Some(CliError::ProfileUnavailable) => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Config,
                format!(
                    "{provider_label} CLI profile folder is unavailable. Check the configured profile path."
                ),
                latency_ms,
                model,
            ),
            Some(CliError::Timeout) => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Timeout,
                format!("{provider_label} CLI readiness check timed out."),
                latency_ms,
                model,
            ),
            _ => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::CliUnavailable,
                format!(
                    "{provider_label} CLI could not be run. Check the configured executable path."
                ),
                latency_ms,
                model,
            ),
        },
    }
}

/// Tests the currently configured (or overridden) LLM Post-Processing connection.
///
/// - HTTP/API providers: validates Base URL via `url_security`, checks key availability
///   via `secure_keys` (allowing keyless local Custom endpoints such as Ollama / LM Studio),
///   and performs a minimal bounded-timeout completion request to verify reachability,
///   authentication, and model ID validity.
/// - Subscription CLI providers (`cli_*`): runs the bounded CLI availability and sign-in check.
/// - Apple Intelligence: checks on-device availability.
#[tauri::command]
#[specta::specta]
pub async fn test_post_process_connection(
    app: AppHandle,
    provider_id: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
) -> Result<PostProcessConnectionTestResult, String> {
    let settings = get_settings(&app);
    let effective_provider_id =
        resolve_effective_provider_id(&settings, provider_id.as_deref());

    if catalog::reserved(&effective_provider_id) {
        let started = Instant::now();
        let kind = match catalog::checked_kind(&settings, &effective_provider_id) {
            Ok(Some(kind)) => kind,
            _ => {
                return Ok(PostProcessConnectionTestResult::failure(
                    ConnectionTestErrorKind::CliUnavailable,
                    "This CLI provider is disabled. Enable experimental CLI post-processing in Debug settings.",
                    0,
                    None,
                ));
            }
        };

        let descriptor = catalog::descriptor(kind);
        let effective_model = resolve_effective_model(
            &settings,
            &effective_provider_id,
            model.as_deref(),
        );
        let validated_model = if effective_model.is_empty() {
            "default".to_string()
        } else {
            match catalog::model_id(&effective_model) {
                Ok(valid) => valid.to_string(),
                Err(_) => {
                    return Ok(PostProcessConnectionTestResult::failure(
                        ConnectionTestErrorKind::Config,
                        "The configured CLI model ID is invalid.",
                        0,
                        Some(effective_model),
                    ));
                }
            }
        };

        let mut settings_for_check = settings.clone();
        settings_for_check.post_process_provider_id = effective_provider_id.clone();

        let check_result = tokio::time::timeout(
            CLI_CONNECTION_TEST_TIMEOUT,
            CHECKS.check(
                || settings_for_check.clone(),
                CliSurface::PostProcessing,
                kind,
                true,
                &StatusRunner,
            ),
        )
        .await;

        let latency_ms = started.elapsed().as_millis() as u64;
        return Ok(match check_result {
            Ok(Ok(report)) => {
                if report.status == CliStatus::Ready {
                    pool::auth_restored(kind, pool::Owner::PostProcess);
                }
                classify_cli_report(
                    &descriptor.label,
                    Some(validated_model),
                    &report,
                    latency_ms,
                )
            }
            Ok(Err(CliError::Disabled)) => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::CliUnavailable,
                "This CLI provider is disabled. Enable experimental CLI post-processing in Debug settings.",
                latency_ms,
                Some(validated_model),
            ),
            Ok(Err(CliError::Timeout)) | Err(_) => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Timeout,
                format!("{} CLI readiness check timed out.", descriptor.label),
                latency_ms,
                Some(validated_model),
            ),
            Ok(Err(_)) => PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::CliUnavailable,
                format!("{} CLI readiness check was interrupted. Try again.", descriptor.label),
                latency_ms,
                Some(validated_model),
            ),
        });
    }

    if effective_provider_id == APPLE_INTELLIGENCE_PROVIDER_ID {
        let started = Instant::now();
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let available = crate::apple_intelligence::check_apple_intelligence_availability();
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let available = false;

        let latency_ms = started.elapsed().as_millis() as u64;
        return Ok(if available {
            PostProcessConnectionTestResult::success(
                "Apple Intelligence is available on this device.",
                latency_ms,
                Some("Apple Intelligence".to_string()),
            )
        } else {
            PostProcessConnectionTestResult::failure(
                ConnectionTestErrorKind::Config,
                "Apple Intelligence is not available on this device.",
                latency_ms,
                None,
            )
        });
    }

    let key_provider_id = effective_provider_id.clone();
    let api_key = tauri::async_runtime::spawn_blocking(move || {
        crate::secure_keys::get_post_process_api_key(&key_provider_id)
    })
    .await
    .map_err(|err| format!("Failed to read API key storage: {err}"))?;

    let prepared = match prepare_http_connection_test(
        &settings,
        Some(&effective_provider_id),
        model.as_deref(),
        base_url.as_deref(),
        api_key,
    ) {
        Ok(prepared) => prepared,
        Err(failure) => return Ok(failure),
    };

    let test_result =
        llm_client::test_chat_completion(&prepared.provider, prepared.api_key, &prepared.model)
            .await;

    Ok(match test_result {
        Ok(outcome) => PostProcessConnectionTestResult::success(
            "Connected",
            outcome.latency_ms,
            Some(outcome.model),
        ),
        Err(failure) => PostProcessConnectionTestResult::failure(
            failure.kind,
            failure.message,
            failure.latency_ms.min(CONNECTION_TEST_TIMEOUT.as_millis() as u64 * 2),
            Some(prepared.model),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{get_default_settings, CliKind};

    fn cli_report(
        kind: CliKind,
        status: CliStatus,
        version: Option<&str>,
        reason: Option<CliError>,
    ) -> CliReport {
        CliReport {
            kind,
            status,
            path: Some("/usr/local/bin/codex".to_string()),
            profile: None,
            source: None,
            version: version.map(str::to_string),
            reason,
        }
    }

    #[test]
    fn preflight_requires_api_key_for_builtin_providers_and_locks_base_url() {
        let mut settings = get_default_settings();
        settings.post_process_provider_id = "openai".to_string();
        settings
            .post_process_models
            .insert("openai".to_string(), "gpt-4o-mini".to_string());

        let missing_key = prepare_http_connection_test(
            &settings,
            Some("openai"),
            None,
            Some("https://evil.example.test/v1"),
            String::new(),
        )
        .unwrap_err();
        assert!(!missing_key.ok);
        assert_eq!(missing_key.error_kind, Some(ConnectionTestErrorKind::Auth));

        let prepared = prepare_http_connection_test(
            &settings,
            Some("openai"),
            Some("gpt-4.1-mini"),
            Some("https://evil.example.test/v1"),
            "sk-valid".to_string(),
        )
        .unwrap();
        assert_eq!(prepared.provider.base_url, crate::url_security::LLM_OPENAI_BASE_URL);
        assert_eq!(prepared.model, "gpt-4.1-mini");
        assert_eq!(prepared.api_key, "sk-valid");
    }

    #[test]
    fn preflight_requires_model_id() {
        let mut settings = get_default_settings();
        settings.post_process_models.remove("groq");

        let failure = prepare_http_connection_test(
            &settings,
            Some("groq"),
            Some("   "),
            None,
            "gsk-valid".to_string(),
        )
        .unwrap_err();
        assert!(!failure.ok);
        assert_eq!(failure.error_kind, Some(ConnectionTestErrorKind::Config));
        assert!(failure.message.contains("No model is configured"));
    }

    #[test]
    fn preflight_allows_keyless_localhost_custom_endpoints() {
        let mut settings = get_default_settings();
        settings.post_process_provider_id = "custom".to_string();
        settings
            .post_process_models
            .insert("custom".to_string(), "llama3.2".to_string());

        for url in ["http://localhost:11434/v1/", "http://127.0.0.1:1234/v1"] {
            let prepared = prepare_http_connection_test(
                &settings,
                Some("custom"),
                None,
                Some(url),
                String::new(),
            )
            .unwrap();
            assert_eq!(prepared.api_key, "");
            assert_eq!(prepared.model, "llama3.2");
            assert_eq!(prepared.provider.base_url, url.trim_end_matches('/'));
        }
    }

    #[test]
    fn preflight_blocks_insecure_remote_http_unless_override_enabled() {
        let mut settings = get_default_settings();
        settings.post_process_provider_id = "custom".to_string();
        settings
            .post_process_models
            .insert("custom".to_string(), "my-model".to_string());

        let blocked = prepare_http_connection_test(
            &settings,
            Some("custom"),
            None,
            Some("http://192.168.1.50:8000/v1"),
            String::new(),
        )
        .unwrap_err();
        assert_eq!(blocked.error_kind, Some(ConnectionTestErrorKind::Config));
        assert!(blocked.message.contains("must use HTTPS"));

        settings
            .post_process_provider_mut("custom")
            .unwrap()
            .allow_insecure_http = true;

        let allowed = prepare_http_connection_test(
            &settings,
            Some("custom"),
            None,
            Some("http://192.168.1.50:8000/v1/"),
            String::new(),
        )
        .unwrap();
        assert_eq!(allowed.provider.base_url, "http://192.168.1.50:8000/v1");
    }

    #[test]
    fn preflight_prevents_sending_saved_custom_key_to_unsaved_different_origin() {
        let mut settings = get_default_settings();
        settings.post_process_provider_id = "custom".to_string();
        settings
            .post_process_provider_mut("custom")
            .unwrap()
            .base_url = "https://saved.example.com/v1".to_string();
        settings
            .post_process_models
            .insert("custom".to_string(), "custom-model".to_string());

        let blocked = prepare_http_connection_test(
            &settings,
            Some("custom"),
            None,
            Some("https://other.example.com/v1"),
            "sk-custom-secret".to_string(),
        )
        .unwrap_err();
        assert_eq!(blocked.error_kind, Some(ConnectionTestErrorKind::Config));
        assert!(blocked.message.contains("unsaved changes"));

        // A stored key with no saved Base URL must not go to an unsaved host either.
        let mut no_saved_url = settings.clone();
        no_saved_url
            .post_process_provider_mut("custom")
            .unwrap()
            .base_url = String::new();
        assert!(prepare_http_connection_test(
            &no_saved_url,
            Some("custom"),
            None,
            Some("https://other.example.com/v1"),
            "sk-custom-secret".to_string(),
        )
        .is_err());

        // Same origin with a different path is permitted.
        let allowed = prepare_http_connection_test(
            &settings,
            Some("custom"),
            None,
            Some("https://saved.example.com/v2"),
            "sk-custom-secret".to_string(),
        )
        .unwrap();
        assert_eq!(allowed.provider.base_url, "https://saved.example.com/v2");
    }

    #[test]
    fn classify_cli_report_maps_every_readiness_state() {
        let ready = classify_cli_report(
            "Codex",
            Some("default".to_string()),
            &cli_report(CliKind::Codex, CliStatus::Ready, Some("0.178.0"), None),
            210,
        );
        assert!(ready.ok);
        assert_eq!(ready.latency_ms, 210);
        assert!(ready.message.contains("v0.178.0"));

        let signed_out = classify_cli_report(
            "Claude Code",
            Some("sonnet".to_string()),
            &cli_report(
                CliKind::Claude,
                CliStatus::FoundNotSignedIn,
                Some("2.1.351"),
                Some(CliError::FoundNotSignedIn),
            ),
            120,
        );
        assert!(!signed_out.ok);
        assert_eq!(signed_out.error_kind, Some(ConnectionTestErrorKind::Auth));

        let not_found = classify_cli_report(
            "Antigravity",
            Some("default".to_string()),
            &cli_report(
                CliKind::Antigravity,
                CliStatus::NotFound,
                None,
                Some(CliError::NotFound),
            ),
            15,
        );
        assert!(!not_found.ok);
        assert_eq!(
            not_found.error_kind,
            Some(ConnectionTestErrorKind::CliUnavailable)
        );

        let profile_missing = classify_cli_report(
            "Codex",
            Some("default".to_string()),
            &cli_report(
                CliKind::Codex,
                CliStatus::FoundNotRunnable,
                None,
                Some(CliError::ProfileUnavailable),
            ),
            40,
        );
        assert_eq!(
            profile_missing.error_kind,
            Some(ConnectionTestErrorKind::Config)
        );

        let timed_out = classify_cli_report(
            "Codex",
            Some("default".to_string()),
            &cli_report(
                CliKind::Codex,
                CliStatus::FoundNotRunnable,
                None,
                Some(CliError::Timeout),
            ),
            15_000,
        );
        assert_eq!(
            timed_out.error_kind,
            Some(ConnectionTestErrorKind::Timeout)
        );
    }
}
