use super::catalog::CliError;
use super::profiles::{self, Profile};
use crate::settings::CliKind;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CliSource {
    Manual,
    Path,
    Npm,
    Pnpm,
    Bun,
    Vendor,
    VsCode,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedExe {
    pub profile: Option<Profile>,
    pub path: PathBuf,
    pub source: CliSource,
}

fn name(kind: CliKind) -> &'static str {
    match kind {
        CliKind::Codex => "codex",
        CliKind::Claude => "claude",
        CliKind::Antigravity => "agy",
    }
}

fn directories(env: impl Fn(&str) -> Option<PathBuf>) -> Vec<(CliSource, PathBuf)> {
    use CliSource::*;
    let mut dirs = Vec::new();
    if let Some(path) = env("PATH") {
        dirs.extend(std::env::split_paths(&path).map(|dir| (Path, dir)));
    }
    let home = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let mut add = |source, base: Option<PathBuf>, suffix: &str| {
        if let Some(dir) = base {
            dirs.push((source, dir.join(suffix)));
        }
    };
    add(Npm, env("APPDATA"), "npm");
    add(Npm, env("LOCALAPPDATA"), "npm");
    let prefix = env("NPM_CONFIG_PREFIX").or_else(|| env("npm_config_prefix"));
    if cfg!(windows) {
        add(Npm, prefix.clone(), "");
    }
    add(Npm, prefix, "bin");
    add(Npm, home.clone(), ".npm-global/bin");
    add(Pnpm, env("PNPM_HOME"), "");
    add(Pnpm, env("LOCALAPPDATA"), "pnpm");
    add(Bun, env("BUN_INSTALL"), "bin");
    add(Bun, home.clone(), ".bun/bin");
    add(Vendor, home, ".local/bin");
    add(Vendor, env("LOCALAPPDATA"), "agy/bin");
    #[cfg(unix)]
    dirs.extend([Vendor; 2].into_iter().zip(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]));
    dirs
}

#[cfg(windows)]
fn vscode_dirs(home: &Path) -> Vec<(CliSource, PathBuf)> {
    let (suffix, bin) = if cfg!(target_arch = "aarch64") {
        ("-win32-arm64", "bin/windows-aarch64")
    } else {
        ("-win32-x64", "bin/windows-x86_64")
    };
    let mut versions = Vec::new();
    for entry in fs::read_dir(home.join(".vscode/extensions")).into_iter().flatten().flatten() {
        let file = entry.file_name();
        let Some(version) = file.to_str().and_then(|s| s.strip_prefix("openai.chatgpt-"))
            .and_then(|s| s.strip_suffix(suffix)).and_then(|s| semver::Version::parse(s).ok())
        else { continue };
        versions.push((version, entry.path().join(bin)));
    }
    versions.sort_unstable_by(|a, b| b.cmp(a));
    versions.into_iter().map(|(_, dir)| (CliSource::VsCode, dir)).collect()
}

fn search_dirs(_kind: CliKind) -> Vec<(CliSource, PathBuf)> {
    let dirs = directories(|key| std::env::var_os(key).map(PathBuf::from));
    #[cfg(windows)]
    let mut dirs = dirs;
    #[cfg(windows)]
    if _kind == CliKind::Codex {
        if let Some(home) = std::env::var_os("USERPROFILE") {
            dirs.extend(vscode_dirs(Path::new(&home)));
        }
    }
    dirs
}

fn file_error(err: std::io::Error) -> CliError {
    if err.kind() == std::io::ErrorKind::NotFound {
        CliError::NotFound
    } else {
        CliError::FoundNotRunnable
    }
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|s| s.eq_ignore_ascii_case(ext))
}

fn native(path: &Path) -> Result<PathBuf, CliError> {
    let path = path.canonicalize().map_err(file_error)?;
    let meta = path.metadata().map_err(file_error)?;
    #[cfg(windows)]
    let executable = extension(&path, "exe");
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0 && !extension(&path, "cmd")
    };
    if meta.is_file() && executable {
        Ok(path)
    } else {
        Err(CliError::FoundNotRunnable)
    }
}

// Only known native layouts. Never interpret a wrapper or scan arbitrary subtrees.
fn npm_codex(dir: &Path, arm: bool) -> [PathBuf; 2] {
    let (pkg, triple) = if arm {
        ("codex-win32-arm64", "aarch64-pc-windows-msvc")
    } else {
        ("codex-win32-x64", "x86_64-pc-windows-msvc")
    };
    let root = dir.join("node_modules/@openai");
    [root.join("codex/node_modules/@openai"), root].map(|base| {
        base.join(pkg).join("vendor").join(triple).join("bin/codex.exe")
    })
}

fn candidate(kind: CliKind, path: &Path) -> Result<PathBuf, CliError> {
    if !extension(path, "cmd") {
        return native(path);
    }
    if !path.metadata().map_err(file_error)?.is_file()
        || !cfg!(windows)
        || !path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(name(kind)))
    {
        return Err(CliError::FoundNotRunnable);
    }
    if let Ok(exe) = native(&path.with_extension("exe")) {
        return Ok(exe);
    }
    if kind == CliKind::Codex {
        let dir = path.parent().ok_or(CliError::FoundNotRunnable)?;
        for exe in npm_codex(dir, cfg!(target_arch = "aarch64")) {
            if let Ok(exe) = native(&exe) {
                return Ok(exe);
            }
        }
    }
    Err(CliError::FoundNotRunnable)
}

pub fn configured(kind: CliKind, options: &crate::settings::CliOptions) -> Result<ResolvedExe, CliError> {
    let mut exe = resolve(kind, options.path.as_deref().map(Path::new))?;
    exe.profile = profiles::resolve(kind, options.profile.as_deref())?;
    Ok(exe)
}

pub fn resolve(kind: CliKind, manual: Option<&Path>) -> Result<ResolvedExe, CliError> {
    resolve_in(kind, manual, || search_dirs(kind))
}

fn resolve_in(
    kind: CliKind,
    manual: Option<&Path>,
    search: impl FnOnce() -> Vec<(CliSource, PathBuf)>,
) -> Result<ResolvedExe, CliError> {
    if let Some(path) = manual {
        if !path.is_absolute() {
            return Err(CliError::FoundNotRunnable);
        }
        return candidate(kind, path).map(|path| ResolvedExe { profile: None, path, source: CliSource::Manual });
    }
    let mut first = None;
    visit(kind, search(), |exe| {
        first = Some(exe);
        true
    })?;
    first.ok_or(CliError::NotFound)
}

pub fn installations(kind: CliKind) -> Vec<String> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let _ = visit(kind, search_dirs(kind), |exe| {
        if seen.insert(exe.path.clone()) {
            paths.push(display_path(&exe.path));
        }
        false
    });
    paths
}

pub fn display_path(path: &Path) -> String {
    let value = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(local) = value.strip_prefix(r"\\?\").filter(|p| p.as_bytes().get(1) == Some(&b':')) {
        return local.to_owned();
    }
    value.into_owned()
}

fn visit(kind: CliKind, dirs: Vec<(CliSource, PathBuf)>, mut accept: impl FnMut(ResolvedExe) -> bool)
    -> Result<(), CliError>
{
    let mut seen = HashSet::new();
    let mut failure = CliError::NotFound;
    for (source, dir) in dirs {
        if !dir.is_absolute() {
            continue;
        }
        let Ok(dir) = dir.canonicalize() else { continue };
        if !seen.insert(dir.clone()) {
            continue;
        }
        let base = dir.join(name(kind));
        #[cfg(windows)]
        let paths = [base.with_extension("exe"), base.with_extension("cmd")];
        #[cfg(unix)]
        let paths = [base];
        for path in paths {
            if source == CliSource::VsCode && extension(&path, "cmd") { continue; }
            match candidate(kind, &path) {
                Ok(path) => if accept(ResolvedExe { profile: None, path, source }) { return Ok(()); },
                Err(CliError::NotFound) => (),
                Err(err) => failure = err,
            }
        }
        #[cfg(windows)]
        if kind == CliKind::Codex && source != CliSource::VsCode {
            for exe in npm_codex(&dir, cfg!(target_arch = "aarch64")) {
                if let Ok(path) = native(&exe) {
                    if accept(ResolvedExe { profile: None, path, source }) { return Ok(()); }
                }
            }
        }
    }
    Err(failure)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Identity {
    profile: Option<Profile>,
    path: PathBuf,
    file_id: (u64, u64),
    size: u64,
    modified: std::time::SystemTime,
}

impl ResolvedExe {
    pub fn identity(&self) -> Result<Identity, CliError> {
        let file = fs::File::open(&self.path).map_err(file_error)?;
        let meta = file.metadata().map_err(file_error)?;
        #[cfg(unix)]
        let file_id = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        };
        #[cfg(windows)]
        let file_id = {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            };
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // The file owns the borrowed handle throughout this synchronous call.
            unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
                .map_err(|_| CliError::FoundNotRunnable)?;
            (info.dwVolumeSerialNumber.into(),
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow))
        };
        Ok(Identity {
            profile: self.profile.clone(),
            path: self.path.clone(),
            file_id,
            size: meta.len(),
            modified: meta.modified().map_err(file_error)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CliKind::Codex;

    fn fake(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        fs::write(&path, b"fake").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path.canonicalize().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn vscode_prefers_latest_installed_native_version() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let bin = if arch == "arm64" { "windows-aarch64" } else { "windows-x86_64" };
        let install = |v| fake(&root.join(format!(".vscode/extensions/openai.chatgpt-{v}-win32-{arch}/bin/{bin}")));
        let auto = || resolve_in(Codex, None, || vscode_dirs(root)).unwrap().path;
        let old = install("26.9.9");
        assert_eq!(auto(), old);
        let new = install("26.10.1");
        install("unknown");
        assert_eq!(auto(), new);
        fs::remove_file(new).unwrap();
        assert_eq!(auto(), old);
    }

    #[test]
    fn explicit_path_never_falls_through() {
        let temp = tempfile::tempdir().unwrap();
        let exe = fake(temp.path());
        let manual = |p: &Path| resolve_in(Codex, Some(p), || panic!("unexpected search"));
        assert_eq!(manual(&exe).unwrap().source, CliSource::Manual);
        assert_eq!(manual(Path::new("codex")), Err(CliError::FoundNotRunnable));
        assert_eq!(manual(&temp.path().join("missing.exe")), Err(CliError::NotFound));
        assert_eq!(manual(temp.path()), Err(CliError::FoundNotRunnable));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(manual(&exe), Err(CliError::FoundNotRunnable));
        }
    }

    #[test]
    fn absolute_search_order_and_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = std::env::join_paths([Path::new("."), &root.join("first"), &root.join("second")]).unwrap();
        let dirs = directories(|key| match key {
            "PATH" => Some(path.clone().into()),
            "APPDATA" | "LOCALAPPDATA" | "BUN_INSTALL" | "HOME" | "USERPROFILE" => Some(root.into()),
            "PNPM_HOME" => Some(root.join("pnpm")),
            _ => None,
        });
        let mut dirs = dirs;
        dirs.retain(|(_, dir)| !dir.is_absolute() || dir.starts_with(root));
        let files = ["first", "second", "npm", "pnpm", "bin", ".local/bin"].map(|d| fake(&root.join(d)));
        use CliSource::{Bun, Npm, Path as OnPath, Pnpm, Vendor};
        for (file, expected) in files.into_iter().zip([OnPath, OnPath, Npm, Pnpm, Bun, Vendor]) {
            let resolved = resolve_in(Codex, None, || dirs.clone()).unwrap();
            assert_eq!(resolved.source, expected);
            assert_eq!(resolved.path, file);
            fs::remove_file(file).unwrap();
        }
        assert_eq!(resolve_in(Codex, None, || dirs), Err(CliError::NotFound));
    }

    #[cfg(windows)]
    #[test]
    fn shim_requires_matching_native_target() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let shim = dir.join("codex.cmd");
        fs::write(&shim, b"never interpreted").unwrap();
        let manual = || resolve(Codex, Some(&shim));
        assert_eq!(manual(), Err(CliError::FoundNotRunnable));
        for arm in [true, false] {
            let paths = npm_codex(dir, arm);
            for path in paths {
                let native = fake(path.parent().unwrap());
                if arm == cfg!(target_arch = "aarch64") {
                    assert_eq!(manual().unwrap().path, native);
                } else {
                    assert_eq!(manual(), Err(CliError::FoundNotRunnable));
                }
                fs::remove_file(native).unwrap();
            }
        }
        let sibling = fake(dir);
        assert_eq!(manual().unwrap().path, sibling);
        assert_eq!(resolve(CliKind::Claude, Some(&shim)), Err(CliError::FoundNotRunnable));
    }
}
