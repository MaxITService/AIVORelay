use crate::managers::subscription_cli::{
    catalog, discovery, profiles, child::StatusRunner, status::{selected, CliReport, CliSurface}, CHECKS,
};
use crate::settings::{get_settings, write_settings_checked, AppSettings, CliKind, CliOptions};
use tauri::AppHandle;

fn save(app: &AppHandle, settings: AppSettings) -> Result<(), String> {
    write_settings_checked(app, settings).map_err(|_| "api_failed".into())
}

fn path_option(path: Option<String>) -> Result<Option<String>, String> {
    Ok(catalog::manual_path(path.as_deref().unwrap_or_default())?.map(str::to_owned))
}

#[tauri::command]
#[specta::specta]
pub fn cli_requires_opt_in(_app: AppHandle) -> bool {
    crate::distribution::cli_requires_opt_in()
}

#[tauri::command]
#[specta::specta]
pub fn change_beta_cli_post_processing_enabled_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = get_settings(&app);
    settings.beta_cli_post_processing_enabled = enabled;
    save(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn set_post_process_cli_options(app: AppHandle, kind: CliKind, mut options: CliOptions) -> Result<(), String> {
    let mut settings = get_settings(&app);
    selected(&settings, CliSurface::PostProcessing, kind).map_err(|_| "disabled")?;
    options.path = path_option(options.path)?;
    options.profile = if kind == CliKind::Antigravity { None } else { path_option(options.profile)? };
    if let Some(api) = &options.api_fallback {
        catalog::require_api(&api.provider_id)?;
        catalog::model_id(&api.model)?;
        if api.provider_id.trim().is_empty() { return Err("unsafe".into()); }
    }
    let cli = &mut settings.post_process_cli;
    match kind {
        CliKind::Codex => cli.codex = options,
        CliKind::Claude => cli.claude = options,
        CliKind::Antigravity => cli.antigravity = options,
    }
    save(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn set_astra_codex_path(app: AppHandle, path: Option<String>, profile: Option<String>) -> Result<(), String> {
    let mut settings = get_settings(&app);
    selected(&settings, CliSurface::Astra, CliKind::Codex).map_err(|_| "disabled")?;
    settings.post_process_cli.codex.path = path_option(path)?;
    settings.post_process_cli.codex.profile = path_option(profile)?;
    save(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub fn set_antigravity_stt_path(app: AppHandle, path: Option<String>) -> Result<(), String> {
    let mut settings = get_settings(&app);
    selected(&settings, CliSurface::GeminiStt, CliKind::Antigravity).map_err(|_| "disabled")?;
    settings.post_process_cli.antigravity.path = path_option(path)?;
    save(&app, settings)
}

#[tauri::command]
#[specta::specta]
pub async fn discover_subscription_cli(
    app: AppHandle, surface: CliSurface, kind: CliKind,
) -> Result<(Vec<String>, Vec<String>), String> {
    selected(&get_settings(&app), surface, kind).map_err(|_| "disabled")?;
    tokio::task::spawn_blocking(move || (discovery::installations(kind), profiles::list(kind)))
        .await.map_err(|_| "cancelled".to_owned())
}

#[tauri::command]
#[specta::specta]
pub async fn check_subscription_cli(
    app: AppHandle, surface: CliSurface, kind: CliKind, force: bool,
) -> Result<CliReport, String> {
    let report = CHECKS.check(|| get_settings(&app), surface, kind, force, &StatusRunner).await
        .map_err(|error| match error {
            catalog::CliError::Disabled => "disabled".to_owned(),
            _ => "cancelled".to_owned(),
        })?;
    if force && report.status == crate::managers::subscription_cli::status::CliStatus::Ready {
        use crate::managers::subscription_cli::pool::{auth_restored, Owner};
        auth_restored(kind, match surface {
            CliSurface::Astra => Owner::Astra,
            CliSurface::PostProcessing => Owner::PostProcess,
            CliSurface::GeminiStt => Owner::GeminiStt,
        });
    }
    Ok(report)
}
