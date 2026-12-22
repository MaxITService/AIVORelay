use crate::distribution;
use crate::settings::{
    clamp_astra_codex_idle_timeout_minutes, AppSettings, CliKind, PostProcessProvider,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CliError {
    Disabled,
    NotFound,
    FoundNotRunnable,
    ProfileUnavailable,
    /// The CLI works but does not offer the requested model.
    ModelUnavailable,
    FoundNotSignedIn,
    VersionTooOld,
    Timeout,
    RateLimited,
    QuotaExceeded,
    SpendLimit,
    RetryLimit,
    Empty,
    Protocol,
    Unsafe,
    Cancelled,
    ApiFailed,
}

const KINDS: [CliKind; 3] = [CliKind::Codex, CliKind::Claude, CliKind::Antigravity];

pub fn reserved(id: &str) -> bool {
    id.trim_start().starts_with("cli_")
}

pub fn require_api(id: &str) -> Result<(), String> {
    if reserved(id) {
        return Err("disabled".into());
    }
    Ok(())
}

pub fn kind(id: &str) -> Option<CliKind> {
    KINDS.into_iter().find(|&k| descriptor(k).id == id)
}

pub fn released(k: CliKind) -> bool {
    matches!(k, CliKind::Codex | CliKind::Claude | CliKind::Antigravity)
}

fn policy(released: bool, requires_opt_in: bool, enabled: bool) -> bool {
    released && (!requires_opt_in || enabled)
}

pub fn allowed(s: &AppSettings, k: CliKind) -> bool {
    policy(released(k), distribution::cli_requires_opt_in(), s.beta_cli_post_processing_enabled)
}

pub fn checked_kind(s: &AppSettings, id: &str) -> Result<Option<CliKind>, String> {
    if !reserved(id) {
        return Ok(None);
    }
    kind(id).filter(|&k| allowed(s, k)).map(Some).ok_or_else(|| "disabled".into())
}

pub fn descriptor(k: CliKind) -> &'static PostProcessProvider {
    fn provider(id: &str, label: &str) -> PostProcessProvider {
        PostProcessProvider {
            id: id.into(),
            label: label.into(),
            base_url: String::new(),
            allow_base_url_edit: false,
            allow_insecure_http: false,
            models_endpoint: None,
        }
    }
    static CODEX: LazyLock<PostProcessProvider> = LazyLock::new(|| provider("cli_codex", "Codex"));
    static CLAUDE: LazyLock<PostProcessProvider> = LazyLock::new(|| provider("cli_claude", "Claude Code"));
    static ANTIGRAVITY: LazyLock<PostProcessProvider> = LazyLock::new(|| provider("cli_antigravity", "Antigravity"));
    match k {
        CliKind::Codex => &CODEX,
        CliKind::Claude => &CLAUDE,
        CliKind::Antigravity => &ANTIGRAVITY,
    }
}

pub fn models(k: CliKind) -> Vec<String> {
    match k {
        CliKind::Claude => vec!["default".into(), "sonnet".into(), "opus".into()],
        _ => vec!["default".into()],
    }
}

pub fn model_id(value: &str) -> Result<&str, String> {
    let model = value.trim();
    if model.is_empty() || model.len() > 256 || model.starts_with('-') || value.chars().any(char::is_control) {
        return Err("unsafe".into());
    }
    Ok(model)
}

pub fn manual_path(value: &str) -> Result<Option<&str>, String> {
    let path = value.trim();
    if path.is_empty() {
        Ok(None)
    } else if Path::new(path).is_absolute() {
        Ok(Some(path))
    } else {
        Err("unsafe".into())
    }
}

pub fn sanitize(s: &mut AppSettings) -> bool {
    let count = s.post_process_providers.len();
    s.post_process_providers.retain(|p| !reserved(&p.id));
    let mut changed = count != s.post_process_providers.len();
    let cli = &mut s.post_process_cli;
    for options in [&mut cli.codex, &mut cli.claude, &mut cli.antigravity] {
        let minutes = clamp_astra_codex_idle_timeout_minutes(options.idle_timeout_minutes);
        changed |= minutes != options.idle_timeout_minutes;
        options.idle_timeout_minutes = minutes;
        if let Some(raw) = &options.path {
            let path = manual_path(raw).unwrap_or(None);
            changed |= Some(raw.as_str()) != path;
            options.path = path.map(str::to_owned);
        }
        if let Some(fallback) = &mut options.api_fallback {
            match model_id(&fallback.model) {
                Ok(model) if !fallback.provider_id.trim().is_empty() && !reserved(&fallback.provider_id) => {
                    changed |= model != fallback.model;
                    fallback.model = model.to_owned();
                }
                _ => {
                    options.api_fallback = None;
                    changed = true;
                }
            }
        }
    }
    changed
}

pub fn inject_allowed(s: &mut AppSettings) {
    for k in KINDS {
        if allowed(s, k) {
            let providers = &mut s.post_process_providers;
            let index = providers.iter().position(|p| p.id == "custom").unwrap_or(providers.len());
            providers.insert(index, descriptor(k).clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{get_default_settings, AstraCodexProcessMode, CliSettings, LlmFeature};

    #[test]
    fn defaults_roundtrip_and_limits() {
        let mut s = get_default_settings();
        assert!(!s.beta_cli_post_processing_enabled);
        s.post_process_cli = serde_json::from_str(r#"{"claude":{"idle_timeout_minutes":0,"path":" "},"codex":{"idle_timeout_minutes":999}}"#).unwrap();
        assert!(sanitize(&mut s));
        assert!(!sanitize(&mut s));
        let json = serde_json::to_string(&s.post_process_cli).unwrap();
        let cli: CliSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(cli.codex.idle_timeout_minutes, 240);
        assert_eq!(cli.claude.idle_timeout_minutes, 1);
        assert_eq!(cli.claude.path, None);
        assert_eq!(cli.antigravity.idle_timeout_minutes, 10);
        assert_eq!(cli.antigravity.process_mode, AstraCodexProcessMode::OnPress);
        assert!(cli.antigravity.api_fallback.is_none());
        assert!(manual_path("relative/path").is_err());
        assert_eq!(model_id(" opus ").unwrap(), "opus");
        for bad in [" ", " --help", "a\nb", &"é".repeat(129)] {
            assert!(model_id(bad).is_err());
        }
        assert_eq!(serde_json::to_string(&CliError::RetryLimit).unwrap(), r#""retry_limit""#);
    }

    #[test]
    fn edition_package_and_toggle() {
        use distribution::{AppEdition::*, WindowsPackageIdentity::*};
        for edition in [Standard, Store] {
            for identity in [Unpackaged, Packaged, UnexpectedError(-1)] {
                let requires = !distribution::allows_unmanaged_features(edition, identity);
                for enabled in [false, true] {
                    assert_eq!(policy(true, requires, enabled), enabled || (edition == Standard && identity == Unpackaged));
                    assert!(!policy(false, requires, enabled));
                }
            }
        }
    }

    #[test]
    fn experimental_providers_follow_edition_opt_in_without_changing_selection() {
        for enabled in [false, true] {
            let mut s = get_default_settings();
            s.beta_cli_post_processing_enabled = enabled;
            let original = s.post_process_provider_id.clone();
            inject_allowed(&mut s);
            assert_eq!(s.post_process_provider_id, original);
            let visible = enabled || !distribution::cli_requires_opt_in();
            for kind in KINDS {
                let id = &descriptor(kind).id;
                assert_eq!(s.post_process_providers.iter().filter(|p| p.id == *id).count(), usize::from(visible));
                assert_eq!(checked_kind(&s, id).is_ok(), visible);
            }
        }
    }

    #[test]
    fn forged_descriptors_are_replaced_by_builtin_entries_only() {
        let mut s = get_default_settings();
        s.beta_cli_post_processing_enabled = true;
        for id in ["cli_unknown", "cli_codex", "cli_claude", "cli_antigravity"] {
            let mut forged = descriptor(CliKind::Codex).clone();
            forged.id = id.into();
            forged.base_url = "https://example.invalid".into();
            assert!(crate::url_security::canonical_llm_provider_base_url(&forged).is_err());
            s.post_process_providers.push(forged);
            s.post_process_provider_id = id.into();
            assert_eq!(checked_kind(&s, id).ok().flatten(), kind(id));
            assert!(require_api(id).is_err());
            assert!(s.post_process_provider_mut(id).is_none());
            assert_eq!(s.active_post_process_provider().map(|p| p.base_url.as_str()), kind(id).map(|_| ""));
            assert!(sanitize(&mut s));
            inject_allowed(&mut s);
            assert_eq!(s.post_process_provider_id, id);
            let entries: Vec<_> = s.post_process_providers.iter().filter(|p| reserved(&p.id)).collect();
            assert_eq!(entries.len(), KINDS.len());
            assert!(entries.iter().all(|p| kind(&p.id).is_some() && p.base_url.is_empty()));
        }
    }

    #[test]
    fn inherited_configs_bypass_keys_and_reject_explicit_cli() {
        let mut s = get_default_settings();
        let id = "cli_claude";
        s.post_process_provider_id = id.into();
        s.post_process_models.insert(id.into(), "opus".into());
        s.post_process_api_keys.insert(id.into(), "forged".into());
        for feature in [LlmFeature::PostProcessing, LlmFeature::AiReplace, LlmFeature::VoiceCommand] {
            let config = s.resolve_llm_config(feature, |_| panic!("unexpected API key lookup")).unwrap();
            assert_eq!(config.model, "opus");
            assert!(config.api_key.is_empty() && config.base_url.is_empty());
        }
        s.ai_replace_provider_id = Some(id.into());
        s.voice_command_provider_id = Some(id.into());
        assert!(s.llm_config_for(LlmFeature::AiReplace).is_none());
        assert!(s.llm_config_for(LlmFeature::VoiceCommand).is_none());
        s.ai_replace_provider_id = Some("openai".into());
        assert_eq!(s.active_ai_replace_provider().unwrap().id, "openai");
    }
}
