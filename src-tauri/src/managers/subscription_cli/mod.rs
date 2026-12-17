pub(crate) mod catalog;
pub(crate) mod child;
pub(crate) mod codex;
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
    astra: bool,
}

// Shared by GUI and headless startup, then updated only after a successful save.
pub(crate) fn configure(s: &AppSettings) {
    let next = Config {
        options: s.post_process_cli.clone(),
        provider: catalog::kind(&s.post_process_provider_id),
        opt_in: s.beta_cli_post_processing_enabled,
        astra: status::selected(s, CliSurface::Astra, CliKind::Codex).is_ok(),
    };
    let mut config = CONFIG.write().unwrap();
    let changed = config.as_ref().is_none_or(|old| old.options.codex != next.options.codex
        || old.provider != next.provider || old.opt_in != next.opt_in);
    let initial = config.is_none();
    let path_changed = config.as_ref().is_some_and(|old| old.options.codex.path != next.options.codex.path);
    if let Some(old) = config.as_ref() {
        if path_changed || old.astra != next.astra {
            CHECKS.invalidate(CliSurface::Astra);
        }
        if changed || old.options != next.options {
            CHECKS.invalidate(CliSurface::PostProcessing);
        }
    }
    *config = Some(next);
    drop(config);
    if changed && catalog::released(CliKind::Codex) {
        use crate::settings::AstraCodexProcessMode as Mode;
        let options = &s.post_process_cli.codex;
        let mode = match options.process_mode {
            Mode::OnPress => pool::ProcessMode::OnPress,
            Mode::Always => pool::ProcessMode::Always,
            Mode::IdleTimeout => pool::ProcessMode::IdleTimeout(std::time::Duration::from_secs(
                options.idle_timeout_minutes.clamp(1, 240) as u64 * 60)),
        };
        pool::cancel_pending(pool::Owner::PostProcess);
        pool::configure(CliKind::Codex, pool::Owner::PostProcess, mode,
            status::selected(s, CliSurface::PostProcessing, CliKind::Codex).is_ok(),
            if initial { pool::Trigger::AppStart } else { pool::Trigger::SettingsChange });
    }
    if path_changed {
        super::astra_stt::invalidate_codex_path();
    }
}

pub(crate) fn resolve_codex() -> Result<PathBuf, catalog::CliError> {
    Ok(resolved_codex()?.path)
}

fn resolved_codex() -> Result<discovery::ResolvedExe, catalog::CliError> {
    let path = CONFIG.read().unwrap().as_ref()
        .and_then(|c| c.options.codex.path.as_deref().map(PathBuf::from));
    discovery::resolve(CliKind::Codex, path.as_deref())
}
