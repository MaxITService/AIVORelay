//! Backup API routes behind the key-less Antigravity route, mirroring Astra's
//! Codex chain. Antigravity has no CLI profiles, so every backup step is an API
//! route with the user's saved key. Keys are read only after the user opts in.

use anyhow::{anyhow, Result};
use tauri::AppHandle;

use super::{log_request, transcribe_antigravity, transcribe_api, RouteFailure};
use crate::managers::astra_stt::{
    self,
    fallback::{self as cooldowns, FallbackStatus},
    request_timeout,
};
use crate::managers::history::RequestRoute;
use crate::managers::remote_stt::record_astra_remote_stt_debug;
use crate::managers::remote_stt_keys::{get_remote_stt_api_key_for_request, key_id, request_key_name};
use crate::managers::subscription_cli::{self, catalog::CliError};
use crate::settings::{
    AppSettings, GeminiLlmFallbackRoute, GeminiLlmFallbackStep, RemoteSttSettings,
};
use crate::url_security::{
    GEMINI_HELIUM_MODEL, GEMINI_NEON_MODEL, LLM_OPENROUTER_BASE_URL, REMOTE_STT_GOOGLE_BASE_URL,
    REMOTE_STT_PRESET_GOOGLE, ROUTER_GEMINI_HELIUM_MODEL, ROUTER_GEMINI_NEON_MODEL,
};

const PRIMARY_STEP_ID: &str = "gemini:antigravity";

struct Stage {
    /// None is the primary Antigravity route.
    route: Option<GeminiLlmFallbackRoute>,
    step_id: String,
    cooldown_hours: u32,
    /// Request-local fingerprint of the key that existed when the chain started.
    initial_key_id: Option<String>,
}

fn configured_chain(settings: &AppSettings) -> Vec<GeminiLlmFallbackStep> {
    settings.gemini_llm_fallback_chain.clone().unwrap_or_else(|| {
        [GeminiLlmFallbackRoute::Google, GeminiLlmFallbackRoute::OpenRouter]
            .into_iter()
            .map(|route| GeminiLlmFallbackStep {
                route,
                cooldown_hours: crate::settings::default_astra_fallback_cooldown_hours(),
            })
            .collect()
    })
}

/// The same Gemini model through an API route, if a key is saved for it.
fn api_candidate(
    remote: &RemoteSttSettings,
    route: GeminiLlmFallbackRoute,
) -> Option<(RemoteSttSettings, String)> {
    let model = remote.model_id.trim();
    let (preset, base_url, model) = match route {
        GeminiLlmFallbackRoute::Google => {
            (REMOTE_STT_PRESET_GOOGLE, REMOTE_STT_GOOGLE_BASE_URL, model)
        }
        GeminiLlmFallbackRoute::OpenRouter => {
            ("openrouter", LLM_OPENROUTER_BASE_URL, router_model(model)?)
        }
    };
    let candidate = RemoteSttSettings {
        provider_preset: preset.to_string(),
        base_url: base_url.to_string(),
        model_id: model.to_string(),
        ..remote.clone()
    };
    get_remote_stt_api_key_for_request(&candidate)
        .ok()
        .map(|key| (candidate, key.value))
}

fn router_model(model: &str) -> Option<&'static str> {
    match model {
        GEMINI_NEON_MODEL => Some(ROUTER_GEMINI_NEON_MODEL),
        GEMINI_HELIUM_MODEL => Some(ROUTER_GEMINI_HELIUM_MODEL),
        _ => None,
    }
}

/// Cooldown id of an API route. A replaced key gets a new id, so a limit of the
/// old account does not pause the new one.
fn api_step_id(route: GeminiLlmFallbackRoute, key_id: Option<&str>) -> String {
    let name = match route {
        GeminiLlmFallbackRoute::Google => "google",
        GeminiLlmFallbackRoute::OpenRouter => "openrouter",
    };
    match key_id {
        Some(id) => format!("gemini:{name}:{}", cooldowns::fingerprint(id)),
        None => format!("gemini:{name}"),
    }
}

fn chain_stages(settings: &AppSettings, remote: &RemoteSttSettings) -> Vec<Stage> {
    let mut stages = vec![Stage {
        route: None,
        step_id: PRIMARY_STEP_ID.to_string(),
        cooldown_hours: crate::settings::clamp_astra_fallback_cooldown_hours(
            settings.gemini_llm_antigravity_fallback_cooldown_hours,
        ),
        initial_key_id: None,
    }];
    for step in configured_chain(settings) {
        if stages.iter().any(|stage| stage.route == Some(step.route)) {
            continue;
        }
        let initial_key_id = settings
            .gemini_llm_antigravity_api_fallback
            .then(|| api_candidate(remote, step.route))
            .flatten()
            .map(|(_, key)| key_id(&key));
        stages.push(Stage {
            route: Some(step.route),
            step_id: api_step_id(step.route, initial_key_id.as_deref()),
            cooldown_hours: crate::settings::clamp_astra_fallback_cooldown_hours(step.cooldown_hours),
            initial_key_id,
        });
    }
    stages
}

/// The candidate of an API stage, only with the key the chain started with.
fn checked_candidate(
    stage: &Stage,
    remote: &RemoteSttSettings,
) -> Option<(RemoteSttSettings, String)> {
    let initial = stage.initial_key_id.as_deref()?;
    api_candidate(remote, stage.route?).filter(|(_, key)| key_id(key) == initial)
}

fn stage_enabled(stage: &Stage, settings: &AppSettings) -> bool {
    stage.route.is_none_or(|route| {
        settings.gemini_llm_antigravity_api_fallback
            && configured_chain(settings).iter().any(|step| step.route == route)
    })
}

fn stage_usable(
    stage: &Stage,
    settings: &AppSettings,
    remote: &RemoteSttSettings,
    consent: bool,
) -> bool {
    stage.route.is_none()
        || (consent && stage_enabled(stage, settings) && checked_candidate(stage, remote).is_some())
}

fn stage_cooldown_hours(stage: &Stage, settings: &AppSettings) -> u32 {
    let hours = match stage.route {
        None => settings.gemini_llm_antigravity_fallback_cooldown_hours,
        Some(route) => configured_chain(settings)
            .iter()
            .find(|step| step.route == route)
            .map_or(stage.cooldown_hours, |step| step.cooldown_hours),
    };
    crate::settings::clamp_astra_fallback_cooldown_hours(hours)
}

fn any_usable_after(
    stages: &[Stage],
    current_index: usize,
    settings: &AppSettings,
    remote: &RemoteSttSettings,
    consent: bool,
) -> bool {
    let now_ms = chrono::Utc::now().timestamp_millis();
    stages.iter().skip(current_index + 1).any(|stage| {
        stage_usable(stage, settings, remote, consent)
            && cooldowns::remaining_ms(
                settings,
                &stage.step_id,
                stage_cooldown_hours(stage, settings),
                now_ms,
            )
            .is_none()
    })
}

/// True when backup routes are configured, but none of them has a key.
fn lacks_backup_key(stages: &[Stage], settings: &AppSettings) -> bool {
    !configured_chain(settings).is_empty()
        && stages
            .iter()
            .all(|stage| stage.route.is_none() || stage.initial_key_id.is_none())
}

/// Only limits and missing capacity pause a route; other failures are retried.
fn pauses_route(reason: CliError) -> bool {
    matches!(
        reason,
        CliError::RateLimited
            | CliError::QuotaExceeded
            | CliError::SpendLimit
            | CliError::RetryLimit
    )
}

/// Cooldown end reported by the route, never later than the configured pause.
fn reset_at_ms(now_ms: i64, reset_in_ms: Option<i64>, cooldown_hours: u32) -> Option<i64> {
    let cap = i64::from(cooldown_hours).saturating_mul(3_600_000);
    reset_in_ms.map(|reset| now_ms.saturating_add(reset.min(cap)))
}

fn stage_label(route: Option<GeminiLlmFallbackRoute>) -> &'static str {
    match route {
        None => "Antigravity",
        Some(GeminiLlmFallbackRoute::Google) => "Google API",
        Some(GeminiLlmFallbackRoute::OpenRouter) => "OpenRouter API",
    }
}

/// History route id and provider name.
pub(super) fn history_ids(route: Option<GeminiLlmFallbackRoute>) -> (&'static str, &'static str) {
    match route {
        None => ("cli_antigravity", "Antigravity"),
        Some(GeminiLlmFallbackRoute::Google) => ("api_gemini_google", "Google"),
        Some(GeminiLlmFallbackRoute::OpenRouter) => ("api_gemini_openrouter", "OpenRouter"),
    }
}

/// Transcribes through Antigravity, then through the allowed backup routes.
pub(super) async fn transcribe_chain(
    client: &reqwest::Client,
    app: &AppHandle,
    remote: &RemoteSttSettings,
    wav: &[u8],
    sample_count: usize,
    prompt: &str,
) -> Result<String> {
    let initial = Box::new(crate::settings::get_settings(app));
    let chain_deadline = astra_stt::fallback_chain_deadline(
        initial.gemini_llm_fallback_chain_timeout_minutes,
        tokio::time::Instant::now(),
    );
    let stages = chain_stages(&initial, remote);
    let timeout = request_timeout(sample_count);
    let mut attempted = Vec::new();
    let mut origin: Option<(&'static str, CliError)> = None;
    let mut last_error = None;
    let mut notice_shown = false;

    for (index, stage) in stages.iter().enumerate() {
        if chain_deadline.is_some_and(|deadline| deadline <= tokio::time::Instant::now()) {
            break;
        }
        let current = crate::settings::get_settings(app);
        let consent = initial.gemini_llm_antigravity_api_fallback
            && current.gemini_llm_antigravity_api_fallback;
        if !stage_usable(stage, &current, remote, consent) {
            continue;
        }
        let label = stage_label(stage.route);
        let (route_id, provider) = history_ids(stage.route);
        let paused = cooldowns::remaining_ms(
            &current,
            &stage.step_id,
            stage_cooldown_hours(stage, &current),
            chrono::Utc::now().timestamp_millis(),
        );
        // A paused primary stays usable when no backup route can take over.
        if let Some(remaining) = paused {
            if stage.route.is_some()
                || any_usable_after(&stages, index, &current, remote, consent)
            {
                if let Some(cooldown) = cooldowns::cooldown_for(&current, &stage.step_id) {
                    origin = Some((route_id, cooldown.reason));
                }
                record_astra_remote_stt_debug(
                    app,
                    remote,
                    format!(
                        "Gemini {label} route is cooling down (about {} seconds remain); skipping it.",
                        remaining / 1_000,
                    ),
                    false,
                );
                continue;
            }
        }
        let Some(deadline) =
            astra_stt::stage_deadline(chain_deadline, timeout, tokio::time::Instant::now())
        else {
            break;
        };
        // A paid retry requires consent both at the start and right before it.
        let candidate = if stage.route.is_some() {
            let candidate = astra_stt::confirmed_fallback(checked_candidate(stage, remote), || {
                let latest = crate::settings::get_settings(app);
                latest.gemini_llm_antigravity_api_fallback && stage_enabled(stage, &latest)
            });
            if candidate.is_none() {
                continue;
            }
            candidate
        } else {
            None
        };

        let mut history = RequestRoute::new(route_id, provider);
        history.key_name = candidate.as_ref().and_then(|(_, key)| request_key_name(key));
        attempted.push(route_id.to_string());
        history.attempted_routes = attempted.clone();
        if let Some((from, reason)) = origin.take() {
            history.fallback(from, reason);
        }
        astra_stt::record(history.clone(), None);
        if stage.route.is_some() && !notice_shown {
            notice_shown = true;
            if let Some(recording_id) = astra_stt::current_recording() {
                crate::overlay::show_astra_fallback_overlay(app, recording_id);
            }
        }

        let request = async {
            match &candidate {
                Some((settings, key)) => {
                    log_request(app, settings, label, sample_count);
                    transcribe_api(client, settings, key, wav, prompt, timeout).await
                }
                None => {
                    log_request(app, remote, label, sample_count);
                    transcribe_antigravity(remote.model_id.trim(), prompt, wav).await
                }
            }
        };
        let result = tokio::time::timeout_at(deadline, request)
            .await
            .unwrap_or_else(|_| {
                Err(RouteFailure {
                    reason: CliError::Timeout,
                    message: format!("Gemini through {label} timed out."),
                    reset_in_ms: None,
                })
            });

        let failure = match result {
            Ok(text) => {
                if notice_shown {
                    if let Some(recording_id) = astra_stt::current_recording() {
                        crate::overlay::clear_astra_fallback_overlay(app, recording_id);
                    }
                }
                return Ok(text);
            }
            Err(failure) => failure,
        };
        history.error = Some(failure.reason);
        astra_stt::record(history, None);
        record_astra_remote_stt_debug(app, remote, failure.message.clone(), true);
        let error = anyhow!(failure.message);
        if astra_stt::is_input_or_cancel_error(&error, failure.reason) {
            return Err(error);
        }

        let latest = crate::settings::get_settings(app);
        let consent = initial.gemini_llm_antigravity_api_fallback
            && latest.gemini_llm_antigravity_api_fallback;
        let next_available = any_usable_after(&stages, index, &latest, remote, consent);
        // The primary is paused only when the failure opens a usable backup.
        if pauses_route(failure.reason) && (stage.route.is_some() || next_available) {
            let hours = stage_cooldown_hours(stage, &latest);
            let now_ms = chrono::Utc::now().timestamp_millis();
            if let Err(save_error) = cooldowns::persist_failure(
                app,
                &stage.step_id,
                hours,
                failure.reason,
                reset_at_ms(now_ms, failure.reset_in_ms, hours),
            ) {
                log::warn!("Could not persist Gemini fallback cooldown: {save_error}");
            }
        }
        if !next_available {
            return Err(if consent && lacks_backup_key(&stages, &latest) {
                anyhow!("{error} The API backup is on, but no Google or OpenRouter speech-to-text key is saved.")
            } else {
                error
            });
        }
        log::warn!(
            "Gemini {label} route failed (code: {}); moving to the next configured route.",
            astra_stt::safe_error_code(failure.reason),
        );
        origin = Some((route_id, failure.reason));
        last_error = Some(error);
    }

    Err(last_error.unwrap_or_else(|| {
        if chain_deadline.is_some_and(|deadline| deadline <= tokio::time::Instant::now()) {
            anyhow!("The Gemini fallback chain timed out.")
        } else {
            anyhow!("No available Gemini fallback route remains.")
        }
    }))
}

pub(crate) fn fallback_status(app: &AppHandle) -> Vec<FallbackStatus> {
    let settings = crate::settings::get_settings(app);
    chain_stages(&settings, &settings.remote_stt)
        .into_iter()
        .map(|stage| {
            let (available, unavailable) = match stage.route {
                None => subscription_cli::antigravity_stt_exe()
                    .map(|_| (true, None))
                    .unwrap_or_else(|error| (false, Some(error))),
                Some(_) if !settings.gemini_llm_antigravity_api_fallback => {
                    (false, Some(CliError::Disabled))
                }
                Some(_) if stage.initial_key_id.is_some() => (true, None),
                Some(_) => (false, Some(CliError::NotFound)),
            };
            let remaining_ms = cooldowns::remaining_ms(
                &settings,
                &stage.step_id,
                stage_cooldown_hours(&stage, &settings),
                chrono::Utc::now().timestamp_millis(),
            );
            let reason = unavailable.or_else(|| {
                remaining_ms.and_then(|_| {
                    cooldowns::cooldown_for(&settings, &stage.step_id).map(|item| item.reason)
                })
            });
            FallbackStatus {
                kind: match stage.route {
                    None => "primary_antigravity",
                    Some(GeminiLlmFallbackRoute::Google) => "google",
                    Some(GeminiLlmFallbackRoute::OpenRouter) => "open_router",
                }
                .to_string(),
                step_id: stage.step_id,
                available,
                remaining_ms,
                reason,
            }
        })
        .collect()
}

pub(crate) fn validate_chain(chain: &[GeminiLlmFallbackStep]) -> Result<(), String> {
    for (index, step) in chain.iter().enumerate() {
        if step.cooldown_hours > crate::settings::ASTRA_FALLBACK_COOLDOWN_HOURS_MAX {
            return Err("Gemini fallback cooldown is out of range".into());
        }
        if chain[..index].iter().any(|earlier| earlier.route == step.route) {
            return Err("Gemini fallback chain cannot contain duplicate routes".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    fn routes(settings: &AppSettings) -> Vec<Option<GeminiLlmFallbackRoute>> {
        // Without the opt-in no API key is read.
        chain_stages(settings, &settings.remote_stt)
            .iter()
            .map(|stage| stage.route)
            .collect()
    }

    #[test]
    fn default_chain_is_google_then_openrouter_and_an_empty_one_has_no_backup() {
        let mut settings = get_default_settings();
        assert_eq!(
            routes(&settings),
            [
                None,
                Some(GeminiLlmFallbackRoute::Google),
                Some(GeminiLlmFallbackRoute::OpenRouter)
            ]
        );
        settings.gemini_llm_fallback_chain = Some(Vec::new());
        assert_eq!(routes(&settings), [None]);
    }

    #[test]
    fn api_stages_need_the_opt_in() {
        let settings = get_default_settings();
        let stages = chain_stages(&settings, &settings.remote_stt);
        assert!(stage_enabled(&stages[0], &settings));
        assert!(!stage_enabled(&stages[1], &settings));
        assert!(!stage_usable(&stages[1], &settings, &settings.remote_stt, true));
    }

    #[test]
    fn a_missing_backup_key_is_reported_only_for_a_configured_chain() {
        let mut settings = get_default_settings();
        let mut stages = chain_stages(&settings, &settings.remote_stt);
        assert!(lacks_backup_key(&stages, &settings));
        stages[1].initial_key_id = Some("id".into());
        assert!(!lacks_backup_key(&stages, &settings));
        settings.gemini_llm_fallback_chain = Some(Vec::new());
        assert!(!lacks_backup_key(&chain_stages(&settings, &settings.remote_stt), &settings));
    }

    #[test]
    fn a_model_the_cli_lacks_moves_on_but_a_policy_stop_does_not() {
        let error = anyhow!("failed");
        assert!(!astra_stt::is_input_or_cancel_error(&error, CliError::ModelUnavailable));
        assert!(!pauses_route(CliError::ModelUnavailable));
        for reason in [CliError::Unsafe, CliError::Disabled, CliError::Cancelled] {
            assert!(astra_stt::is_input_or_cancel_error(&error, reason));
        }
    }

    #[test]
    fn chain_rejects_duplicate_routes() {
        assert!(validate_chain(&[]).is_ok());
        let duplicate = [
            GeminiLlmFallbackStep { route: GeminiLlmFallbackRoute::Google, cooldown_hours: 5 },
            GeminiLlmFallbackStep { route: GeminiLlmFallbackRoute::Google, cooldown_hours: 0 },
        ];
        assert!(validate_chain(&duplicate).is_err());
    }

    #[test]
    fn api_step_ids_follow_the_key_without_storing_it() {
        let id = api_step_id(GeminiLlmFallbackRoute::Google, Some(&key_id("secret-key")));
        assert!(id.starts_with("gemini:google:"));
        assert!(!id.contains("secret"));
        assert_ne!(id, api_step_id(GeminiLlmFallbackRoute::Google, Some(&key_id("other-key"))));
    }

    #[test]
    fn reported_reset_is_capped_by_the_configured_pause() {
        assert_eq!(reset_at_ms(1_000, Some(5_000), 5), Some(6_000));
        assert_eq!(reset_at_ms(1_000, Some(10 * 3_600_000), 5), Some(1_000 + 5 * 3_600_000));
        assert_eq!(reset_at_ms(1_000, None, 5), None);
    }

    #[test]
    fn only_limit_failures_pause_a_route() {
        assert!(pauses_route(CliError::RateLimited));
        assert!(pauses_route(CliError::QuotaExceeded));
        assert!(!pauses_route(CliError::Timeout));
        assert!(!pauses_route(CliError::ApiFailed));
    }
}
