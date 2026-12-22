use super::catalog::{self, CliError};
use super::discovery::{configured, CliSource, Identity, ResolvedExe};
use crate::settings::{AppSettings, CliKind, TranscriptionProvider};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio::time::{timeout, Instant};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CliSurface {
    PostProcessing,
    Astra,
    GeminiStt,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CliStatus {
    NotFound,
    FoundNotRunnable,
    FoundNotSignedIn,
    VersionTooOld,
    Ready,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
pub struct CliReport {
    pub kind: CliKind,
    pub status: CliStatus,
    pub path: Option<String>,
    pub profile: Option<String>,
    pub source: Option<CliSource>,
    pub version: Option<String>,
    pub reason: Option<CliError>,
}

impl CliReport {
    fn new(kind: CliKind, exe: Option<&ResolvedExe>, reason: Option<CliError>) -> Self {
        let status = match reason {
            None => CliStatus::Ready,
            Some(CliError::NotFound) => CliStatus::NotFound,
            Some(CliError::FoundNotSignedIn) => CliStatus::FoundNotSignedIn,
            Some(CliError::VersionTooOld) => CliStatus::VersionTooOld,
            Some(_) => CliStatus::FoundNotRunnable,
        };
        Self {
            kind, status, reason,
            path: exe.map(|e| super::discovery::display_path(&e.path)),
            profile: exe.and_then(|e| e.profile.as_ref()).map(|p| super::discovery::display_path(&p.path)),
            source: exe.map(|e| e.source),
            version: None,
        }
    }
}

// Only the owned child implementation may supply production output. It must enforce
// this combined limit while draining the pipes and tear down on future drop.
pub const OUTPUT_LIMIT: usize = 256 * 1024;
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

type Args = &'static [&'static str];

pub trait Runner: Sync {
    fn run(&self, exe: &ResolvedExe, args: Args) -> impl Future<Output = Result<Output, CliError>> + Send;
}

async fn run(runner: &impl Runner, exe: &ResolvedExe, args: Args, seconds: u64) -> Result<Output, CliError> {
    let output = timeout(Duration::from_secs(seconds), runner.run(exe, args))
        .await.map_err(|_| CliError::Timeout)??;
    if output.stdout.len() + output.stderr.len() > OUTPUT_LIMIT {
        return Err(CliError::Protocol);
    }
    Ok(output)
}

fn version(output: &Output) -> Result<semver::Version, CliError> {
    if output.code != Some(0) {
        return Err(CliError::FoundNotRunnable);
    }
    for word in output.stdout.split_whitespace().chain(output.stderr.split_whitespace()) {
        if let Ok(parsed) = semver::Version::parse(word.strip_prefix('v').unwrap_or(word)) {
            return Ok(parsed);
        }
    }
    Err(CliError::Protocol)
}

fn requirements(kind: CliKind) -> ([u32; 3], &'static [(Args, Args)]) {
    match kind {
        CliKind::Codex => ([0, 178, 0], &[
            (&["app-server", "--help"], &["--stdio", "-c"]),
            (&["login", "--help"], &["status"]),
        ]),
        CliKind::Claude => ([2, 1, 351], &[
            (&["--help"], &[
                "--print", "--input-format", "--output-format", "--verbose",
                "--include-partial-messages", "--no-session-persistence", "--tools",
                "--strict-mcp-config", "--safe-mode", "--restricted", "--disable-slash-commands",
                "--no-chrome", "--settings", "--permission-mode", "--permission-prompts",
                "--system-prompt-snapshot", "--prompt-suggestions", "--model",
            ]),
            (&["auth", "status", "--help"], &["--json"]),
        ]),
        CliKind::Antigravity => ([1, 5, 32], &[
            (&["help", "acp"], &["--stdio", "--disable-telemetry", "--include-default-customizations", "--sandbox"]),
            (&["help", "login"], &["--status"]),
        ]),
    }
}

async fn capabilities(
    runner: &impl Runner, exe: &ResolvedExe, kind: CliKind, surface: CliSurface,
    parsed: &mut Option<String>,
) -> Result<(), CliError> {
    let numbers = version(&run(runner, exe, &["--version"], 5).await?)?;
    *parsed = Some(numbers.to_string());
    if surface == CliSurface::Astra {
        return Ok(());
    }
    let (floor, checks) = requirements(kind);
    let [a, b, c] = floor;
    if numbers.cmp_precedence(&semver::Version::new(a.into(), b.into(), c.into())).is_lt() {
        return Err(CliError::VersionTooOld);
    }
    for &(args, flags) in checks {
        let output = run(runner, exe, args, 5).await?;
        if output.code != Some(0) {
            return Err(CliError::FoundNotRunnable);
        }
        if output.stdout.trim().is_empty() && output.stderr.trim().is_empty() {
            return Err(CliError::Protocol);
        }
        let tokens = output.stdout.split_whitespace().chain(output.stderr.split_whitespace())
            .map(|word| word.trim_matches(&['[', ']', ','][..]).split('=').next().unwrap_or_default());
        if !flags.iter().all(|flag| tokens.clone().any(|token| token == *flag)) {
            return Err(CliError::VersionTooOld);
        }
    }
    Ok(())
}

pub(super) fn login(kind: CliKind, output: Output) -> Result<(), CliError> {
    let success = output.code == Some(0);
    let signed_in = match kind {
        CliKind::Codex => {
            let text = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
            if text.contains("not logged in") || (success && text.contains("api key")) {
                false
            } else if success && text.contains("chatgpt") {
                true
            } else {
                return Err(if success { CliError::Protocol } else { CliError::FoundNotRunnable });
            }
        }
        CliKind::Claude => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Auth {
                logged_in: bool,
                auth_method: Option<String>,
                api_provider: Option<String>,
            }
            let auth: Auth = serde_json::from_str(&output.stdout).map_err(|_| CliError::Protocol)?;
            // Provisional until confirmed against a redacted installed-version fixture.
            if !auth.logged_in {
                false
            } else {
                auth.auth_method.as_deref().ok_or(CliError::Protocol)? == "claude.ai"
                    && auth.api_provider.as_deref().is_none_or(|p| p == "firstParty")
            }
        }
        CliKind::Antigravity => match output.code {
            Some(0) => true,
            Some(1) => false,
            _ => return Err(CliError::FoundNotRunnable),
        },
    };
    if !signed_in {
        Err(CliError::FoundNotSignedIn)
    } else if !success {
        Err(CliError::FoundNotRunnable)
    } else {
        Ok(())
    }
}

struct ProbeResult {
    report: CliReport,
    text_supported: bool,
}

/// Sign-in probe alone, for callers outside the selected-provider checks.
pub(super) async fn require_login(runner: &impl Runner, exe: &ResolvedExe, kind: CliKind) -> Result<(), CliError> {
    let args: Args = match kind {
        CliKind::Codex => &["login", "status"],
        CliKind::Claude => &["auth", "status", "--json"],
        CliKind::Antigravity => &["login", "--status"],
    };
    login(kind, run(runner, exe, args, 15).await?)
}

async fn probe(runner: &impl Runner, exe: &ResolvedExe, kind: CliKind, surface: CliSurface) -> ProbeResult {
    let mut parsed = None;
    let mut text_supported = false;
    let result = timeout(Duration::from_secs(30), async {
        capabilities(runner, exe, kind, surface, &mut parsed).await?;
        text_supported = surface == CliSurface::PostProcessing;
        require_login(runner, exe, kind).await
    }).await.unwrap_or(Err(CliError::Timeout));
    let mut report = CliReport::new(kind, Some(exe), result.err());
    report.version = parsed;
    ProbeResult { report, text_supported }
}

// Live tests have no GUI selection. Probe the discovered native executable with
// the same environment, version checks and login parser used by the status UI.
#[cfg(test)]
pub(super) async fn live_preflight(kind: CliKind) -> Result<ResolvedExe, CliError> {
    let exe = super::resolved(kind)?;
    let identity = exe.identity()?;
    let result = probe(&super::child::StatusRunner, &exe, kind, CliSurface::PostProcessing).await;
    eprintln!("{kind:?} source={:?} version={:?} status={:?}", exe.source,
        result.report.version, result.report.status);
    if let Some(reason) = result.report.reason { return Err(reason); }
    if super::resolved(kind)?.identity()? != identity { return Err(CliError::Unsafe); }
    Ok(exe)
}

pub(crate) fn selected(s: &AppSettings, surface: CliSurface, kind: CliKind) -> Result<&crate::settings::CliOptions, CliError> {
    let allowed = match surface {
        CliSurface::PostProcessing => catalog::kind(&s.post_process_provider_id) == Some(kind)
            && catalog::allowed(s, kind),
        CliSurface::Astra => kind == CliKind::Codex
            && s.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
            && s.remote_stt.provider_preset == "codex",
        // Independent of the post-processing provider and its opt-in, like the route itself.
        CliSurface::GeminiStt => kind == CliKind::Antigravity && catalog::released(kind)
            && s.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible
            && s.remote_stt.provider_preset == "antigravity",
    };
    if !allowed {
        return Err(CliError::Disabled);
    }
    let options = match kind {
        CliKind::Codex => &s.post_process_cli.codex,
        CliKind::Claude => &s.post_process_cli.claude,
        CliKind::Antigravity => &s.post_process_cli.antigravity,
    };
    Ok(options)
}

struct Entry {
    kind: CliKind,
    identity: Identity,
    source: CliSource,
    result: OnceCell<(Instant, ProbeResult)>,
    cancelled: CancellationToken,
}

#[derive(Default)]
struct Slot {
    generation: u64,
    current: Option<Arc<Entry>>,
}

impl Slot {
    fn clear(&mut self) {
        if let Some(entry) = self.current.take() {
            entry.cancelled.cancel();
        }
    }
}

#[derive(Default)]
pub struct Checks {
    slots: Mutex<HashMap<CliSurface, Slot>>,
    // No sign-in data or TTL here. Cold text startup only needs to establish
    // that this exact binary supports the requested transport.
    supported: Mutex<HashMap<CliKind, (Identity, String)>>,
}

impl Checks {
    // Reuse the short-lived sign-in check, never the capability cache.
    pub(crate) async fn require_text_login(
        &self, settings: impl FnOnce() -> AppSettings, kind: CliKind, runner: &impl Runner,
    ) -> Result<(), CliError> {
        let report = self.check(settings, CliSurface::PostProcessing, kind, false, runner).await?;
        if report.status != CliStatus::Ready {
            return Err(report.reason.unwrap_or(CliError::Protocol));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn text_capabilities(
        &self, kind: CliKind, exe: &ResolvedExe, runner: &impl Runner,
    ) -> Result<String, CliError> {
        let identity = exe.identity()?;
        if let Some((known, version)) = self.supported.lock().unwrap().get(&kind) {
            if *known == identity {
                return Ok(version.clone());
            }
        }
        let mut parsed = None;
        capabilities(runner, exe, kind, CliSurface::PostProcessing, &mut parsed).await?;
        if exe.identity()? != identity {
            return Err(CliError::Cancelled);
        }
        let version = parsed.ok_or(CliError::Protocol)?;
        self.supported.lock().unwrap().insert(kind, (identity, version.clone()));
        Ok(version)
    }

    // Call on selection, policy and path changes (both surfaces for a Codex path edit).
    pub fn invalidate(&self, surface: CliSurface) {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.entry(surface).or_default();
        slot.generation += 1;
        slot.clear();
    }

    pub async fn check(
        &self, settings: impl FnOnce() -> AppSettings, surface: CliSurface, kind: CliKind,
        force: bool, runner: &impl Runner,
    ) -> Result<CliReport, CliError> {
        let generation = self.slots.lock().unwrap().entry(surface).or_default().generation;
        let options = selected(&settings(), surface, kind)?.clone();
        let resolved = tokio::task::spawn_blocking(move || {
            let exe = configured(kind, &options)?;
            let identity = exe.identity()?;
            Ok((exe, identity))
        }).await.map_err(|_| CliError::Cancelled)?;
        let (exe, entry) = {
            let mut slots = self.slots.lock().unwrap();
            let slot = slots.entry(surface).or_default();
            if slot.generation != generation {
                return Err(CliError::Cancelled);
            }
            let (exe, identity) = match resolved {
                Ok(pair) => pair,
                Err(err) => {
                    slot.clear();
                    return Ok(CliReport::new(kind, None, Some(err)));
                }
            };
            let reuse = slot.current.as_ref().is_some_and(|entry| {
                entry.kind == kind && entry.identity == identity && entry.source == exe.source
                    && entry.result.get().is_none_or(|(at, _)| !force && at.elapsed() < Duration::from_secs(30))
            });
            if !reuse {
                slot.clear();
                slot.current = Some(Arc::new(Entry {
                    kind, identity, source: exe.source, result: OnceCell::new(),
                    cancelled: CancellationToken::new(),
                }));
            }
            (exe, slot.current.clone().unwrap())
        };
        let result = entry.result.get_or_init(|| async {
            let report = probe(runner, &exe, kind, surface).await;
            (Instant::now(), report)
        });
        let (_, outcome) = tokio::select! {
            biased;
            _ = entry.cancelled.cancelled() => return Err(CliError::Cancelled),
            result = result => result,
        };
        if exe.identity().as_ref() != Ok(&entry.identity) {
            return Err(CliError::Cancelled);
        }
        let slots = self.slots.lock().unwrap();
        if !slots[&surface].current.as_ref().is_some_and(|e| Arc::ptr_eq(e, &entry)) {
            return Err(CliError::Cancelled);
        }
        if surface == CliSurface::PostProcessing {
            let mut supported = self.supported.lock().unwrap();
            match (&outcome.report.version, outcome.text_supported) {
                (Some(version), true) => {
                    supported.insert(kind, (entry.identity.clone(), version.clone()));
                }
                _ => {
                    supported.remove(&kind);
                }
            }
        }
        Ok(outcome.report.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::get_default_settings;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use CliKind::*;
    use CliSurface::*;

    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        Output { code: Some(code), stdout: stdout.into(), stderr: stderr.into() }
    }

    #[test]
    fn auth_requires_positive_evidence() {
        for (out, err) in [
            (output(0, "", "Logged in using ChatGPT"), None),
            (output(0, "Logged in using ChatGPT", ""), None),
            (output(1, "", "Not logged in"), Some(CliError::FoundNotSignedIn)),
            (output(0, "Logged in using an API key", ""), Some(CliError::FoundNotSignedIn)),
            (output(0, "Logged in using an API key", "Sign in with ChatGPT instead"), Some(CliError::FoundNotSignedIn)),
            (output(2, "", "I/O error"), Some(CliError::FoundNotRunnable)),
            (output(0, "", ""), Some(CliError::Protocol)),
        ] {
            assert_eq!(login(Codex, out).err(), err);
        }
        for (json, err) in [
            (r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty"}"#, None),
            (r#"{"loggedIn":true,"authMethod":"api_key"}"#, Some(CliError::FoundNotSignedIn)),
            (r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"thirdParty"}"#, Some(CliError::FoundNotSignedIn)),
            (r#"{"loggedIn":false}"#, Some(CliError::FoundNotSignedIn)),
            ("{}", Some(CliError::Protocol)),
        ] {
            assert_eq!(login(Claude, output(0, json, "")).err(), err);
        }
        assert!(login(Antigravity, output(0, "", "")).is_ok());
        assert_eq!(login(Antigravity, output(1, "", "")), Err(CliError::FoundNotSignedIn));
        assert_eq!(login(Antigravity, output(2, "", "")), Err(CliError::FoundNotRunnable));
    }

    #[derive(Default)]
    struct Fake<'a> {
        calls: AtomicUsize,
        version: Option<&'static str>,
        help: Option<&'a str>,
        delays: [u64; 4],
    }

    impl Runner for Fake<'_> {
        async fn run(&self, _: &ResolvedExe, args: Args) -> Result<Output, CliError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(self.delays[n % 4])).await;
            Ok(match args {
                ["--version"] => output(0, self.version.unwrap_or("codex-cli 0.178.0"), "private"),
                ["--help"] => output(0, self.help.unwrap(), ""),
                ["auth", "status", "--help"] => output(0, "--json", ""),
                ["auth", "status", "--json"] => output(0, r#"{"loggedIn":true,"authMethod":"api_key"}"#, ""),
                ["help", "acp"] => output(0, self.help.unwrap(), ""),
                ["help", "login"] => output(0, "--status", ""),
                ["login", "--status"] => output(1, "", ""),
                ["app-server", "--help"] => output(0, self.help.unwrap_or("-c, --config --stdio"), ""),
                ["login", "--help"] => output(0, "status", ""),
                ["login", "status"] => output(0, "", "Logged in using ChatGPT private"),
                _ => panic!("unexpected args"),
            })
        }
    }

    #[test]
    fn gemini_stt_setup_needs_only_the_antigravity_route() {
        let mut s = get_default_settings();
        s.beta_cli_post_processing_enabled = false;
        s.post_process_provider_id = "openai".into();
        s.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        s.remote_stt.provider_preset = "antigravity".into();
        assert!(selected(&s, GeminiStt, Antigravity).is_ok());
        assert!(selected(&s, GeminiStt, Codex).is_err());
        assert!(selected(&s, PostProcessing, Antigravity).is_err());
        s.remote_stt.provider_preset = "codex".into();
        assert!(selected(&s, GeminiStt, Antigravity).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn supported_binary_alone_does_not_authorize_text() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fake.exe");
        std::fs::write(&path, b"fake").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for (kind, id, version) in [(Claude, "cli_claude", "2.1.351"), (Antigravity, "cli_antigravity", "1.6.0")] {
            let checks = Checks::default();
            let mut s = get_default_settings();
            s.post_process_provider_id = id.into();
            s.beta_cli_post_processing_enabled = true;
            s.post_process_cli.claude.profile = Some(temp.path().to_string_lossy().into_owned());
            s.post_process_cli.claude.path = Some(path.to_string_lossy().into_owned());
            s.post_process_cli.antigravity.path = s.post_process_cli.claude.path.clone();
            let help = requirements(kind).1[0].1.join(" ");
            let fake = Fake { version: Some(version), help: Some(&help), ..Fake::default() };
            for _ in 0..2 {
                assert_eq!(checks.require_text_login(|| s.clone(), kind, &fake).await, Err(CliError::FoundNotSignedIn));
            }
            assert_eq!(fake.calls.load(Ordering::SeqCst), 4);
            assert!(checks.supported.lock().unwrap().contains_key(&kind));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn claude_requires_inline_settings_support() {
        let flags = requirements(Claude).1[0].1;
        let without_settings = flags.iter().copied().filter(|flag| *flag != "--settings")
            .collect::<Vec<_>>().join(" ");
        let fake = Fake { version: Some("2.1.351"), help: Some(&without_settings), ..Fake::default() };
        assert_eq!(capabilities(&fake, &ResolvedExe { profile: None, path: "fake".into(), source: CliSource::Manual }, Claude, PostProcessing, &mut None).await,
            Err(CliError::VersionTooOld));
        let help = flags.join(" ");
        let supported = Fake { help: Some(&help), ..fake };
        assert_eq!(capabilities(&supported, &ResolvedExe { profile: None, path: "fake".into(), source: CliSource::Manual }, Claude, PostProcessing, &mut None).await, Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn text_requirements_redaction_and_deadlines() {
        let exe = ResolvedExe { profile: None, path: "fake".into(), source: CliSource::Manual };
        for (fake, expected, calls) in [
            (Fake::default(), None, 4),
            (Fake { version: Some("codex-cli 0.179.0-alpha.5.1+build"), ..Fake::default() }, None, 4),
            (Fake { version: Some("v0.178.0+build"), ..Fake::default() }, None, 4),
            (Fake { version: Some("0.178.0-alpha.5.1+build"), ..Fake::default() }, Some(CliError::VersionTooOld), 1),
            (Fake { version: Some("0.177.99"), ..Fake::default() }, Some(CliError::VersionTooOld), 1),
            (Fake { version: Some("0.178"), ..Fake::default() }, Some(CliError::Protocol), 1),
            (Fake { help: Some("-c --stdio-other"), ..Fake::default() }, Some(CliError::VersionTooOld), 2),
            (Fake { delays: [6, 0, 0, 0], ..Fake::default() }, Some(CliError::Timeout), 1),
            (Fake { delays: [0, 6, 0, 0], ..Fake::default() }, Some(CliError::Timeout), 2),
            (Fake { delays: [0, 0, 0, 16], ..Fake::default() }, Some(CliError::Timeout), 4),
        ] {
            let outcome = probe(&fake, &exe, Codex, PostProcessing).await;
            let report = outcome.report;
            assert_eq!(report.reason, expected);
            assert_eq!(fake.calls.load(Ordering::SeqCst), calls);
            assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn login_timeout_preserves_text_support_and_astra_never_grants_it() {
        let exe = ResolvedExe { profile: None, path: "fake".into(), source: CliSource::Manual };
        let fake = Fake { delays: [0, 0, 0, 16], ..Fake::default() };
        let text = probe(&fake, &exe, Codex, PostProcessing).await;
        assert_eq!(text.report.reason, Some(CliError::Timeout));
        assert!(text.text_supported);
        let audio = probe(&fake, &exe, Codex, Astra).await;
        assert_eq!(audio.report.status, CliStatus::Ready);
        assert!(!audio.text_supported);
    }

    #[tokio::test(start_paused = true)]
    async fn cold_capabilities_skip_login_and_expire_on_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let mut exe = ResolvedExe { profile: None, path: temp.path().join("fake.exe"), source: CliSource::Manual };
        let checks = Checks::default();
        let fake = Fake::default();
        std::fs::write(&exe.path, b"first").unwrap();
        for _ in 0..2 {
            assert_eq!(checks.text_capabilities(Codex, &exe, &fake).await.unwrap(), "0.178.0");
        }
        assert_eq!(fake.calls.load(Ordering::SeqCst), 3);
        std::fs::write(&exe.path, b"second").unwrap();
        checks.text_capabilities(Codex, &exe, &fake).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 6);
        exe.profile = super::super::profiles::resolve(Codex, temp.path().to_str()).unwrap();
        checks.text_capabilities(Codex, &exe, &fake).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 9);
    }

    #[tokio::test(start_paused = true)]
    async fn selection_cache_recheck_replacement_and_stale_completion() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fake.exe");
        let write = || {
            std::fs::write(&path, b"fake").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        };
        let checks = Checks::default();
        let fake = Fake { version: Some("0.100.0"), delays: [1; 4], ..Fake::default() };
        let mut s = get_default_settings();
        s.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        s.remote_stt.provider_preset = "codex".into();
        s.post_process_cli.codex.profile = Some(temp.path().to_string_lossy().into_owned());
        s.post_process_cli.codex.path = Some(path.to_string_lossy().into_owned());
        s.post_process_provider_id = "cli_codex".into();
        s.beta_cli_post_processing_enabled = true;
        assert_eq!(selected(&s, PostProcessing, Codex).unwrap().path.as_deref(), path.to_str());
        for (surface, kind) in [(Astra, Claude), (PostProcessing, Antigravity), (PostProcessing, Claude)] {
            assert_eq!(checks.check(|| s.clone(), surface, kind, false, &fake).await.unwrap_err(), CliError::Disabled);
        }
        let check = |force| checks.check(|| s.clone(), Astra, Codex, force, &fake);
        assert_eq!(check(false).await.unwrap().status, CliStatus::NotFound);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        write();
        let (a, b) = tokio::join!(check(false), check(false));
        assert_eq!(a.unwrap().status, CliStatus::Ready);
        assert_eq!(b.unwrap().version.as_deref(), Some("0.100.0"));
        check(false).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
        check(true).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 4);
        tokio::time::advance(Duration::from_secs(31)).await;
        check(false).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 6);
        std::fs::rename(&path, temp.path().join("old.exe")).unwrap();
        write();
        check(false).await.unwrap();
        assert_eq!(fake.calls.load(Ordering::SeqCst), 8);
        let (stale, _) = tokio::join!(check(true), async {
            while fake.calls.load(Ordering::SeqCst) == 8 {
                tokio::task::yield_now().await;
            }
            checks.invalidate(Astra);
        });
        assert_eq!(stale.unwrap_err(), CliError::Cancelled);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 9);
    }
}
