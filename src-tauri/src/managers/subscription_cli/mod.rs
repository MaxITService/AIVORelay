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
    let Some(old) = config.as_ref() else {
        *config = Some(next);
        return;
    };
    let path_changed = old.options.codex.path != next.options.codex.path;
    if path_changed || old.astra != next.astra {
        CHECKS.invalidate(CliSurface::Astra);
    }
    if old.options != next.options || old.provider != next.provider || old.opt_in != next.opt_in {
        CHECKS.invalidate(CliSurface::PostProcessing);
    }
    *config = Some(next);
    drop(config);
    if path_changed {
        super::astra_stt::invalidate_codex_path();
    }
}

pub(crate) fn resolve_codex() -> Result<PathBuf, catalog::CliError> {
    let path = CONFIG.read().unwrap().as_ref()
        .and_then(|c| c.options.codex.path.as_deref().map(PathBuf::from));
    discovery::resolve(CliKind::Codex, path.as_deref()).map(|exe| exe.path)
}
