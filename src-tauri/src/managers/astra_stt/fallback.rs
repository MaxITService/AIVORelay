use crate::settings::{AppSettings, AstraFallbackCooldown, AstraFallbackRoute, AstraFallbackStep};
use crate::managers::subscription_cli::catalog::CliError;
use tauri::AppHandle;
use sha2::{Digest, Sha256};

const MAX_RATE_RESET_AHEAD_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_STORED_COOLDOWNS: usize = 32;
const COOLDOWN_HOUR_MS: i64 = 60 * 60 * 1000;

#[derive(serde::Serialize, specta::Type)]
pub(crate) struct FallbackStatus {
    pub step_id: String,
    pub kind: String,
    /// Slot of the additional API key this route uses; `None` is the main key.
    pub key: Option<u32>,
    pub available: bool,
    pub remaining_ms: Option<u64>,
    pub reason: Option<CliError>,
}

pub(crate) fn primary_step_id(settings: &AppSettings) -> String {
    let options = &settings.post_process_cli.codex;
    let path = options.path.as_deref().unwrap_or_default();
    let profile = options.profile.clone()
        .or_else(|| crate::managers::subscription_cli::profiles::resolve(
            crate::settings::CliKind::Codex,
            None,
        ).ok().flatten().map(|profile| profile.path.to_string_lossy().into_owned()))
        .or_else(|| std::env::var("CODEX_HOME").ok())
        .unwrap_or_default();
    fingerprint(&format!("primary\0{}\0{}", normalize_identity(path), normalize_identity(&profile)))
}

pub(crate) fn step_id(settings: &AppSettings, route: &AstraFallbackRoute, key: Option<u32>) -> String {
    let suffix = key.map(|slot| format!("#{slot}")).unwrap_or_default();
    match route {
        AstraFallbackRoute::CodexProfile { profile } => {
            let path = settings.post_process_cli.codex.path.as_deref().unwrap_or_default();
            fingerprint(&format!("codex-profile\0{}\0{}", normalize_identity(path), normalize_identity(profile)))
        }
        AstraFallbackRoute::OpenAi => format!("api-openai{suffix}"),
        AstraFallbackRoute::OpenRouter => format!("api-openrouter{suffix}"),
    }
}

/// Binds an API route to its current key, so a replacement key starts unpaused.
pub(crate) fn bound_step_id(step_id: &str, key_id: &str) -> String {
    format!("{step_id}:{}", fingerprint(key_id))
}

pub(crate) fn fingerprint(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    format!("route-{}", digest[..12].iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

fn normalize_identity(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    let path = std::path::Path::new(value);
    let normalized = path.canonicalize().unwrap_or_else(|_| path.to_owned())
        .to_string_lossy().replace('\\', "/");
    if cfg!(windows) { normalized.to_lowercase() } else { normalized }
}

pub(crate) fn cooldown_until_ms(cooldown: &AstraFallbackCooldown, hours: u32) -> Option<i64> {
    if hours == 0 {
        return None;
    }
    if matches!(cooldown.reason, CliError::RateLimited | CliError::QuotaExceeded) {
        if let Some(reset) = cooldown.reset_at_ms.filter(|reset| {
            *reset > cooldown.failed_at_ms
                && reset.saturating_sub(cooldown.failed_at_ms) <= MAX_RATE_RESET_AHEAD_MS
        }) {
            return Some(reset);
        }
    }
    Some(cooldown.failed_at_ms.saturating_add(i64::from(hours).saturating_mul(COOLDOWN_HOUR_MS)))
}

pub(crate) fn cooldown_for<'a>(
    settings: &'a AppSettings,
    step_id: &str,
) -> Option<&'a AstraFallbackCooldown> {
    settings.astra_fallback_cooldowns.iter().find(|item| item.step_id == step_id)
}

pub(crate) fn remaining_ms(
    settings: &AppSettings,
    step_id: &str,
    hours: u32,
    now_ms: i64,
) -> Option<u64> {
    let cooldown = cooldown_for(settings, step_id)?;
    let remaining = cooldown_until_ms(cooldown, hours)?.saturating_sub(now_ms);
    (remaining > 0).then_some(remaining as u64)
}

pub(crate) fn failure_record(
    settings: &mut AppSettings,
    step_id: &str,
    hours: u32,
    reason: CliError,
    reset_at_ms: Option<i64>,
    now_ms: i64,
) -> bool {
    if hours == 0 || reason == CliError::Cancelled {
        return false;
    }
    if remaining_ms(settings, step_id, hours, now_ms).is_some() {
        return false;
    }

    settings.astra_fallback_cooldowns.retain(|entry| entry.step_id != step_id);
    settings.astra_fallback_cooldowns.push(AstraFallbackCooldown {
        step_id: step_id.to_owned(),
        failed_at_ms: now_ms,
        reset_at_ms,
        reason,
    });
    settings.astra_fallback_cooldowns.sort_by_key(|entry| entry.failed_at_ms);
    if settings.astra_fallback_cooldowns.len() > MAX_STORED_COOLDOWNS {
        let excess = settings.astra_fallback_cooldowns.len() - MAX_STORED_COOLDOWNS;
        settings.astra_fallback_cooldowns.drain(..excess);
    }
    true
}

pub(crate) fn persist_failure(
    app: &AppHandle,
    step_id: &str,
    hours: u32,
    reason: CliError,
    reset_at_ms: Option<i64>,
) -> Result<(), String> {
    if hours == 0 || reason == CliError::Cancelled {
        return Ok(());
    }
    let _guard = crate::settings::lock_settings_mutation("recording an Astra fallback cooldown")?;
    let mut settings = crate::settings::get_settings(app);
    let now_ms = chrono::Utc::now().timestamp_millis();
    if failure_record(&mut settings, step_id, hours, reason, reset_at_ms, now_ms) {
        crate::settings::write_settings_checked(app, settings)?;
    }
    Ok(())
}

pub(crate) fn reset(app: &AppHandle, step_id: &str) -> Result<(), String> {
    let _guard = crate::settings::lock_settings_mutation("resetting an Astra fallback cooldown")?;
    let mut settings = crate::settings::get_settings(app);
    let previous_len = settings.astra_fallback_cooldowns.len();
    settings.astra_fallback_cooldowns.retain(|entry| entry.step_id != step_id);
    if settings.astra_fallback_cooldowns.len() != previous_len {
        crate::settings::write_settings_checked(app, settings)?;
    }
    Ok(())
}

/// Record recovery using the existing cooldown entry. Leave a newer failure
/// alone if another request reached the same profile concurrently.
pub(super) fn clear_recovered_primary(
    app: &AppHandle,
    step_id: &str,
    failed_at_ms: i64,
) -> Result<(), String> {
    let _guard = crate::settings::lock_settings_mutation("clearing a recovered Astra cooldown")?;
    let mut settings = crate::settings::get_settings(app);
    let hours = crate::settings::clamp_astra_fallback_cooldown_hours(
        settings.astra_codex_fallback_cooldown_hours,
    );
    if cooldown_for(&settings, step_id).is_some_and(|entry| entry.failed_at_ms == failed_at_ms)
        && remaining_ms(&settings, step_id, hours, chrono::Utc::now().timestamp_millis()).is_none()
    {
        settings.astra_fallback_cooldowns.retain(|entry| entry.step_id != step_id);
        crate::settings::write_settings_checked(app, settings)?;
    }
    Ok(())
}

/// Drops the steps and pauses of a removed additional key.
pub(crate) fn forget_key(settings: &mut AppSettings, preset: &str, slot: u32) {
    let route = match preset {
        crate::url_security::REMOTE_STT_PRESET_OPENAI => AstraFallbackRoute::OpenAi,
        "openrouter" => AstraFallbackRoute::OpenRouter,
        _ => return,
    };
    let id = step_id(settings, &route, Some(slot));
    let bound = format!("{id}:");
    settings.astra_fallback_cooldowns
        .retain(|entry| entry.step_id != id && !entry.step_id.starts_with(&bound));
    if let Some(chain) = &mut settings.astra_fallback_chain {
        chain.retain(|step| step.route != route || step.key != Some(slot));
    }
}

pub(crate) fn validate_chain(settings: &AppSettings, chain: &[AstraFallbackStep]) -> Result<(), String> {
    use std::collections::HashSet;
    use std::path::Path;

    if chain.len() > crate::settings::ASTRA_FALLBACK_MAX_STEPS {
        return Err("Astra fallback chain has too many steps".into());
    }
    let primary_profile = settings.post_process_cli.codex.profile.clone()
        .or_else(|| crate::managers::subscription_cli::profiles::resolve(
            crate::settings::CliKind::Codex,
            None,
        ).ok().flatten().map(|profile| profile.path.to_string_lossy().into_owned()))
        .map(|profile| {
            let path = Path::new(&profile);
            normalize_identity(path.canonicalize().unwrap_or_else(|_| path.to_owned()).to_string_lossy().as_ref())
        });
    let mut seen = HashSet::new();
    for step in chain {
        if step.cooldown_hours > crate::settings::ASTRA_FALLBACK_COOLDOWN_HOURS_MAX {
            return Err("Astra fallback cooldown is out of range".into());
        }
        let identity = match &step.route {
            AstraFallbackRoute::CodexProfile { profile } => {
                let path = Path::new(profile);
                if step.key.is_some() {
                    return Err("A Codex fallback profile cannot use an API key".into());
                }
                if profile.trim().is_empty() || !path.is_absolute() {
                    return Err("A Codex fallback profile must be an absolute folder path".into());
                }
                if !path.is_dir() {
                    return Err("A Codex fallback profile folder is unavailable".into());
                }
                let normalized = normalize_identity(path.canonicalize().unwrap_or_else(|_| path.to_owned()).to_string_lossy().as_ref());
                if primary_profile.as_deref() == Some(normalized.as_str()) {
                    return Err("The primary Codex profile cannot also appear in its fallback chain".into());
                }
                format!("codex:{normalized}")
            }
            AstraFallbackRoute::OpenAi => format!("api:openai:{:?}", step.key),
            AstraFallbackRoute::OpenRouter => format!("api:openrouter:{:?}", step.key),
        };
        if !seen.insert(identity) {
            return Err("Astra fallback chain cannot contain duplicate routes".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;

    fn cooldown(reason: CliError, reset_at_ms: Option<i64>) -> AstraFallbackCooldown {
        AstraFallbackCooldown {
            step_id: "route-test".into(),
            failed_at_ms: 10_000,
            reset_at_ms,
            reason,
        }
    }

    #[test]
    fn configured_hours_apply_when_no_rate_limit_reset_is_known() {
        assert_eq!(cooldown_until_ms(&cooldown(CliError::Timeout, None), 5), Some(18_010_000));
        assert_eq!(cooldown_until_ms(&cooldown(CliError::Timeout, None), 0), None);
    }

    #[test]
    fn reliable_rate_limit_reset_replaces_configured_hours() {
        let limit = cooldown(CliError::RateLimited, Some(99_000));
        assert_eq!(cooldown_until_ms(&limit, 5), Some(99_000));
        assert_eq!(cooldown_until_ms(&limit, 0), None);
        assert_eq!(cooldown_until_ms(&cooldown(CliError::Timeout, Some(99_000)), 5), Some(18_010_000));
    }

    #[test]
    fn expired_or_unreasonable_reset_falls_back_to_configured_hours() {
        assert_eq!(cooldown_until_ms(&cooldown(CliError::RateLimited, Some(9_000)), 5), Some(18_010_000));
        assert_eq!(cooldown_until_ms(&cooldown(CliError::RateLimited, Some(i64::MAX)), 5), Some(18_010_000));
    }

    #[test]
    fn cooldown_record_does_not_extend_an_active_route() {
        let mut settings = get_default_settings();
        assert!(failure_record(&mut settings, "route-test", 5, CliError::RateLimited, None, 10_000));
        assert!(!failure_record(&mut settings, "route-test", 5, CliError::Timeout, None, 20_000));
        let stored = cooldown_for(&settings, "route-test").unwrap();
        assert_eq!(stored.failed_at_ms, 10_000);
        assert_eq!(stored.reason, CliError::RateLimited);
    }

    #[test]
    fn route_fingerprints_do_not_store_codex_profile_paths() {
        let settings = get_default_settings();
        let route = AstraFallbackRoute::CodexProfile { profile: r"C:\Users\person\.codex_personal".into() };
        let id = step_id(&settings, &route, None);
        assert!(id.starts_with("route-"));
        assert!(!id.contains("person"));
        assert_eq!(id, step_id(&settings, &route, None));
    }

    #[test]
    fn chain_rejects_duplicate_api_routes_but_allows_an_empty_chain() {
        let settings = get_default_settings();
        assert!(validate_chain(&settings, &[]).is_ok());
        let duplicate = [
            AstraFallbackStep { route: AstraFallbackRoute::OpenAi, key: None, cooldown_hours: 5 },
            AstraFallbackStep { route: AstraFallbackRoute::OpenAi, key: None, cooldown_hours: 0 },
        ];
        assert!(validate_chain(&settings, &duplicate).is_err());
        let mut keys = duplicate;
        keys[1].key = Some(1);
        assert!(validate_chain(&settings, &keys).is_ok());
        assert_eq!(step_id(&settings, &keys[0].route, None), "api-openai");
        assert_eq!(step_id(&settings, &keys[1].route, Some(1)), "api-openai#1");
    }

    #[test]
    fn a_pause_belongs_to_the_key_that_failed() {
        let mut settings = get_default_settings();
        let route = step_id(&settings, &AstraFallbackRoute::OpenAi, Some(1));
        let (old, new) = (bound_step_id(&route, "old"), bound_step_id(&route, "new"));
        assert!(failure_record(&mut settings, &old, 5, CliError::QuotaExceeded, None, 10_000));
        assert!(remaining_ms(&settings, &old, 5, 20_000).is_some());
        assert!(remaining_ms(&settings, &new, 5, 20_000).is_none());

        let other = bound_step_id("api-openai#11", "old");
        assert!(failure_record(&mut settings, &other, 5, CliError::QuotaExceeded, None, 10_000));
        forget_key(&mut settings, crate::url_security::REMOTE_STT_PRESET_OPENAI, 1);
        assert!(cooldown_for(&settings, &old).is_none());
        assert!(cooldown_for(&settings, &other).is_some());
    }

    #[test]
    fn a_step_saved_before_additional_keys_uses_the_main_key() {
        let step: AstraFallbackStep = serde_json::from_str(r#"{"route":{"type":"open_ai"}}"#).unwrap();
        assert_eq!(step.key, None);
    }

    #[test]
    fn chain_rejects_the_effective_primary_profile() {
        let profile = tempfile::tempdir().unwrap();
        let mut settings = get_default_settings();
        settings.post_process_cli.codex.profile = Some(profile.path().to_string_lossy().into_owned());
        let duplicate = [AstraFallbackStep {
            route: AstraFallbackRoute::CodexProfile {
                profile: profile.path().to_string_lossy().into_owned(),
            },
            key: None,
            cooldown_hours: 5,
        }];
        assert!(validate_chain(&settings, &duplicate).is_err());
    }
}
