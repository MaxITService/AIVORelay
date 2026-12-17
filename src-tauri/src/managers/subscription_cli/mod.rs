mod acp;
pub(crate) mod catalog;
pub(crate) mod child;
pub(crate) mod codex;
pub(crate) mod claude;
pub(crate) mod pool;
pub(crate) mod discovery;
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
    claude_model: String,
    astra: bool,
}

// Shared by GUI and headless startup, then updated only after a successful save.
pub(crate) fn configure(s: &AppSettings) {
    let next = Config {
        claude_model: s.post_process_models.get("cli_claude").cloned().unwrap_or_else(|| "default".into()),
        options: s.post_process_cli.clone(),
        provider: catalog::kind(&s.post_process_provider_id),
        opt_in: s.beta_cli_post_processing_enabled,
        astra: status::selected(s, CliSurface::Astra, CliKind::Codex).is_ok(),
    };
    let mut config = CONFIG.write().unwrap();
    let changed = config.as_ref().is_none_or(|old| old.options != next.options || old.claude_model != next.claude_model
        || old.provider != next.provider || old.opt_in != next.opt_in);
    let agy_changed = config.as_ref().is_some_and(|old| old.options.antigravity.path != next.options.antigravity.path);
    let claude_changed = config.as_ref().is_some_and(|old| old.options.claude.path != next.options.claude.path
        || old.claude_model != next.claude_model);
    let initial = config.is_none();
    let path_changed = config.as_ref().is_some_and(|old| old.options.codex.path != next.options.codex.path);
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
        if !changed || !catalog::released(kind) { continue; }
        use crate::settings::AstraCodexProcessMode as Mode;
        let mode = match options.process_mode {
            Mode::OnPress => pool::ProcessMode::OnPress,
            Mode::Always => pool::ProcessMode::Always,
            Mode::IdleTimeout => pool::ProcessMode::IdleTimeout(std::time::Duration::from_secs(
                options.idle_timeout_minutes.clamp(1, 240) as u64 * 60)),
        };
        pool::cancel_kind(kind, pool::Owner::PostProcess);
        pool::configure(kind, pool::Owner::PostProcess, mode,
            status::selected(s, CliSurface::PostProcessing, kind).is_ok(),
            if initial { pool::Trigger::AppStart } else { pool::Trigger::SettingsChange });
    }
    if agy_changed {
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

fn resolved_codex() -> Result<discovery::ResolvedExe, catalog::CliError> {
    resolved(CliKind::Codex)
}

fn resolved(kind: CliKind) -> Result<discovery::ResolvedExe, catalog::CliError> {
    let path = CONFIG.read().unwrap().as_ref()
        .and_then(|c| match kind {
            CliKind::Codex => c.options.codex.path.clone(),
            CliKind::Claude => c.options.claude.path.clone(),
            CliKind::Antigravity => c.options.antigravity.path.clone(),
        });
    discovery::resolve(kind, path.as_deref().map(std::path::Path::new))
}
