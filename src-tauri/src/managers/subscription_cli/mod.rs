mod acp;
#[cfg(test)]
mod paid_antigravity;

// Only an explicit single-test invocation may use the local subscription or
// configure the global process pool. A blanket --ignored run is insufficient.
#[cfg(test)]
fn single_live_test(args: &[&str], name: &str) -> bool {
    args.contains(&"--exact") && args.contains(&"--ignored")
        && args.iter().copied().filter(|arg| !arg.starts_with('-')).eq([name])
}

#[cfg(test)]
fn require_live_test(name: &str) {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert!(single_live_test(&args.iter().map(String::as_str).collect::<Vec<_>>(), name),
        "Run this live test alone: ./test-local.ps1 -LibOnly -Exact -Filter @('{name}','--ignored','--nocapture')");
}

#[test]
fn live_tests_require_a_single_explicit_selection() {
    let name = "module::live";
    assert!(single_live_test(&["--exact", name, "--ignored", "--nocapture"], name));
    for args in [&["--ignored"][..], &["--include-ignored", name], &["--ignored", name],
        &["--ignored", "--exact", "other"], &["--ignored", "--exact", name, "other"]] {
        assert!(!single_live_test(args, name));
    }
}

#[cfg(test)]
fn live_sink() -> tokio::sync::mpsc::Sender<Option<String>> {
    // Even non-streaming requests send a heartbeat for each protocol event.
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    tx
}

#[tokio::test]
async fn nonstreaming_live_sink_drains_beyond_capacity() {
    let tx = live_sink();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        for _ in 0..100 { tx.send(None).await.unwrap(); }
    }).await.unwrap();
}

pub(crate) use acp::{is_quota_notice, QUOTA_NOTICE_MAX_CHARS};
pub(crate) mod catalog;
pub(crate) mod child;
pub(crate) mod codex;
pub(crate) mod claude;
pub(crate) mod pool;
pub(crate) mod discovery;
pub(crate) mod profiles;
pub(crate) mod status;

use crate::settings::{AppSettings, CliKind, CliSettings};
use status::{Checks, CliSurface};
use std::path::PathBuf;
use std::sync::{LazyLock, RwLock};

pub(crate) static CHECKS: LazyLock<Checks> = LazyLock::new(Checks::default);
static CONFIG: RwLock<Option<Config>> = RwLock::new(None);

struct Config {
    options: CliSettings,
    provider: Option<CliKind>,
    opt_in: bool,
    codex_post_active: bool,
    claude_model: String,
    astra: bool,
}

fn codex_post_active(s: &AppSettings) -> bool {
    catalog::kind(&s.post_process_provider_id) == Some(CliKind::Codex)
        && s.transcription_profile(&s.active_profile_id)
            .filter(|_| s.active_profile_id != "default")
            .map_or(s.post_process_enabled, |profile| profile.llm_post_process_enabled)
}

#[test]
fn codex_post_retention_requires_the_provider_and_active_profile_toggle() {
    let mut s = crate::settings::get_default_settings();
    s.active_profile_id = "default".into();
    s.post_process_provider_id = "cli_codex".into();
    s.post_process_enabled = false;
    assert!(!codex_post_active(&s));
    s.post_process_enabled = true;
    assert!(codex_post_active(&s));
    s.post_process_provider_id = "openai".into();
    assert!(!codex_post_active(&s));
    s.post_process_provider_id = "cli_codex".into();
    assert!(codex_post_active(&s));

    s.transcription_profiles.push(serde_json::from_value(serde_json::json!({
        "id": "post-off", "name": "Post off", "language": "auto",
        "translate_to_english": false, "llm_post_process_enabled": false
    })).unwrap());
    s.active_profile_id = "post-off".into();
    assert!(!codex_post_active(&s));
    s.post_process_enabled = false;
    s.transcription_profiles.last_mut().unwrap().llm_post_process_enabled = true;
    assert!(codex_post_active(&s));
}

// Shared by GUI and headless startup, then updated only after a successful save.
pub(crate) fn configure(s: &AppSettings) {
    let codex_post_active = codex_post_active(s);
    let next = Config {
        codex_post_active,
        claude_model: s.post_process_models.get("cli_claude").cloned().unwrap_or_else(|| "default".into()),
        options: s.post_process_cli.clone(),
        provider: catalog::kind(&s.post_process_provider_id),
        opt_in: s.beta_cli_post_processing_enabled,
        astra: status::selected(s, CliSurface::Astra, CliKind::Codex).is_ok(),
    };
    let mut config = CONFIG.write().unwrap();
    let changed = config.as_ref().is_none_or(|old| old.options != next.options || old.claude_model != next.claude_model
        || old.provider != next.provider || old.opt_in != next.opt_in);
    let codex_activity_changed = config.as_ref().is_some_and(|old| old.codex_post_active != codex_post_active);
    let agy_changed = config.as_ref().is_some_and(|old| old.options.antigravity.path != next.options.antigravity.path);
    let claude_changed = config.as_ref().is_some_and(|old| old.options.claude.path != next.options.claude.path
        || old.options.claude.profile != next.options.claude.profile || old.claude_model != next.claude_model);
    let initial = config.is_none();
    let path_changed = config.as_ref().is_some_and(|old| old.options.codex.path != next.options.codex.path
        || old.options.codex.profile != next.options.codex.profile);
    if let Some(old) = config.as_ref() {
        if path_changed || old.astra != next.astra {
            CHECKS.invalidate(CliSurface::Astra);
        }
        if changed {
            CHECKS.invalidate(CliSurface::PostProcessing);
        }
    }
    *config = Some(next);
    drop(config);
    for (kind, options) in [(CliKind::Codex, &s.post_process_cli.codex), (CliKind::Claude, &s.post_process_cli.claude),
        (CliKind::Antigravity, &s.post_process_cli.antigravity)] {
        if !catalog::released(kind) || !(changed || (kind == CliKind::Codex && codex_activity_changed)) { continue; }
        // Keep explicit requests and other profiles available without retaining
        // an idle worker when the active profile has post-processing off.
        let mode = if kind == CliKind::Codex && !codex_post_active {
            pool::ProcessMode::OnPress
        } else {
            pool::ProcessMode::from_settings(Some(options.process_mode), options.idle_timeout_minutes)
        };
        if changed { pool::cancel_kind(kind, pool::Owner::PostProcess); }
        pool::configure(kind, pool::Owner::PostProcess, mode,
            status::selected(s, CliSurface::PostProcessing, kind).is_ok(),
            if initial { pool::Trigger::AppStart } else { pool::Trigger::SettingsChange });
    }
    if agy_changed {
        CHECKS.invalidate(CliSurface::GeminiStt);
        pool::invalidate_path(CliKind::Antigravity);
    }
    if claude_changed {
        pool::invalidate_path(CliKind::Claude);
    }
    if path_changed {
        super::astra_stt::invalidate_codex_path();
    }
}

pub(crate) fn resolve_codex() -> Result<PathBuf, catalog::CliError> {
    Ok(resolved_codex()?.path)
}

pub(crate) fn resolve_codex_profile(
    options: &crate::settings::CliOptions,
    profile: &str,
) -> Result<discovery::ResolvedExe, catalog::CliError> {
    let mut profile_options = options.clone();
    profile_options.profile = Some(profile.to_owned());
    discovery::configured(CliKind::Codex, &profile_options)
}

/// The `agy` executable for key-less speech-to-text. Like the Codex STT route,
/// it does not depend on the post-processing provider selection.
pub(crate) fn antigravity_stt_exe() -> Result<discovery::ResolvedExe, catalog::CliError> {
    if !catalog::released(CliKind::Antigravity) {
        return Err(catalog::CliError::Disabled);
    }
    resolved(CliKind::Antigravity)
}

pub(crate) async fn require_antigravity_stt_login() -> Result<(), catalog::CliError> {
    let exe = antigravity_stt_exe()?;
    let result = status::require_login(&child::StatusRunner, &exe, CliKind::Antigravity).await;
    if result == Err(catalog::CliError::FoundNotSignedIn) {
        pool::text_auth_failed(CliKind::Antigravity);
    }
    result
}

fn resolved_codex() -> Result<discovery::ResolvedExe, catalog::CliError> {
    resolved(CliKind::Codex)
}

fn resolved(kind: CliKind) -> Result<discovery::ResolvedExe, catalog::CliError> {
    let options = CONFIG.read().unwrap().as_ref()
        .map(|c| match kind {
            CliKind::Codex => c.options.codex.clone(),
            CliKind::Claude => c.options.claude.clone(),
            CliKind::Antigravity => c.options.antigravity.clone(),
        }).unwrap_or_default();
    discovery::configured(kind, &options)
}
