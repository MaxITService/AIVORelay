use super::catalog::CliError;
use super::discovery::display_path;
use crate::settings::CliKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Profile {
    pub key: &'static str,
    pub path: PathBuf,
}

fn spec(kind: CliKind) -> Option<(&'static str, &'static str)> {
    match kind {
        CliKind::Codex => Some(("CODEX_HOME", ".codex")),
        CliKind::Claude => Some(("CLAUDE_CONFIG_DIR", ".claude")),
        CliKind::Antigravity => None,
    }
}

fn candidates(home: &Path, base: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if !home.is_absolute() { return paths; }
    let standard = home.join(base);
    if standard.is_dir() { paths.push(standard); }
    let mut extras = Vec::new();
    for entry in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix(base)) else { continue };
        if !suffix.starts_with(['_', '-']) || suffix.len() < 2 || suffix.len() > 64
            || !entry.file_type().is_ok_and(|t| t.is_dir()) { continue; }
        // Check only metadata for known CLI markers. Never inspect credentials.
        let dir = entry.path();
        let matches = if base == ".codex" {
            dir.join("config.toml").is_file()
        } else {
            dir.join("settings.json").is_file() || dir.join("projects").is_dir()
        };
        if matches { extras.push(dir); }
    }
    extras.sort();
    paths.extend(extras);
    paths
}

fn local(base: &str) -> Vec<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| candidates(Path::new(&home), base)).unwrap_or_default()
}

fn environment(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn list(kind: CliKind) -> Vec<String> {
    let Some((key, base)) = spec(kind) else { return Vec::new() };
    let mut seen = std::collections::HashSet::new();
    environment(key).into_iter().chain(local(base))
        .filter(|p| p.is_absolute() && p.is_dir())
        .filter(|p| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())))
        .map(|p| display_path(&p)).collect()
}

pub fn resolve(kind: CliKind, manual: Option<&str>) -> Result<Option<Profile>, CliError> {
    let Some((key, base)) = spec(kind) else { return Ok(None) };
    let path = manual.map(PathBuf::from).or_else(|| environment(key)).or_else(|| {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        let standard = PathBuf::from(home).join(base);
        if standard.is_dir() { Some(standard) } else { local(base).into_iter().next() }
    });
    let Some(path) = path else { return Ok(None) };
    if !path.is_absolute() || !path.is_dir() { return Err(CliError::ProfileUnavailable); }
    Ok(Some(Profile { key, path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_cli_profiles_and_provider_specific_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for dir in [".codex", ".codex_2", ".codex-chatgpt-web", ".claude_personal/projects"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join(".codex_2/config.toml"), "").unwrap();
        assert_eq!(candidates(root, ".codex"), [root.join(".codex"), root.join(".codex_2")]);
        assert_eq!(candidates(root, ".claude"), [root.join(".claude_personal")]);
        for (kind, key) in [(CliKind::Claude, "CLAUDE_CONFIG_DIR"), (CliKind::Codex, "CODEX_HOME")] {
            assert_eq!(resolve(kind, root.to_str()).unwrap().unwrap().key, key);
            assert_eq!(resolve(kind, root.join("missing").to_str()), Err(CliError::ProfileUnavailable));
        }
        assert_eq!(resolve(CliKind::Antigravity, root.to_str()), Ok(None));
    }
}
