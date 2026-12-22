use super::catalog::CliError;
use super::status::{Output, Runner, OUTPUT_LIMIT};
use std::ffi::OsString;
use super::discovery::ResolvedExe;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const FAILED: CliError = CliError::FoundNotRunnable;
const STDERR_LIMIT: usize = 8192;
const REAP: Duration = Duration::from_secs(10);
static EXIT: LazyLock<CancellationToken> = LazyLock::new(CancellationToken::new);
static TASKS: LazyLock<TaskTracker> = LazyLock::new(TaskTracker::new);

pub fn shutdown() {
    EXIT.cancel();
    TASKS.close();
    tauri::async_runtime::block_on(async {
        let _ = tokio::time::timeout(REAP, TASKS.wait()).await;
    });
}

const ENV: &[&str] = &[
    "PATH", "SystemRoot", "WINDIR", "SystemDrive", "PATHEXT", "ComSpec",
    "USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData", "ProgramFiles",
    "HOMEDRIVE", "HOMEPATH", "HOME", "USER", "USERNAME", "TMP", "TEMP", "TMPDIR",
    "LANG", "LC_ALL", "LC_CTYPE", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY",
];

#[derive(Clone, Copy)]
pub enum Purpose {
    Probe,
    #[allow(dead_code)]
    Worker,
}

struct Lease(CancellationToken);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub struct OwnedChild {
    pub pid: Option<u32>,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub exited: CancellationToken,
    pub workdir: std::path::PathBuf,
    _lease: Lease,
    exit: JoinHandle<Result<Option<i32>, CliError>>,
    stderr: JoinHandle<Result<Vec<u8>, CliError>>,
    budget: Option<Arc<AtomicUsize>>,
}

// Shared by the worker adapters. Protocol-specific terminal markers are
// checked by the adapter, never inferred from EOF.
const FRAME_LIMIT: usize = 4 * 1024 * 1024;

#[allow(dead_code)]
pub async fn read_frame(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<serde_json::Value, CliError> {
    let frame = read_line_bounded(reader).await?;
    serde_json::from_slice(&frame).map_err(|_| CliError::Protocol)
}

pub(super) async fn read_line_bounded(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Vec<u8>, CliError> {
    let mut frame = Vec::new();
    loop {
        let bytes = reader.fill_buf().await.map_err(|_| FAILED)?;
        if bytes.is_empty() {
            return Err(CliError::Protocol);
        }
        let end = bytes.iter().position(|&b| b == b'\n');
        let n = end.unwrap_or(bytes.len());
        if n > FRAME_LIMIT - frame.len() {
            return Err(CliError::Protocol);
        }
        frame.extend_from_slice(&bytes[..n]);
        reader.consume(n + usize::from(end.is_some()));
        if end.is_some() {
            return Ok(frame);
        }
    }
}

#[allow(dead_code)]
pub async fn write_frame(writer: &mut (impl AsyncWrite + Unpin), frame: &[u8]) -> Result<(), CliError> {
    write_frame_bounded(writer, frame, FRAME_LIMIT).await
}

/// `write_frame` with a caller-chosen size cap, for requests that embed audio.
pub(super) async fn write_frame_bounded(
    writer: &mut (impl AsyncWrite + Unpin), frame: &[u8], limit: usize,
) -> Result<(), CliError> {
    if frame.len() > limit || frame.contains(&b'\n') {
        return Err(CliError::Unsafe);
    }
    writer.write_all(frame).await.map_err(|_| FAILED)?;
    writer.write_all(b"\n").await.map_err(|_| FAILED)?;
    writer.flush().await.map_err(|_| FAILED)
}

#[allow(dead_code)]
pub fn append_answer(answer: &mut String, delta: &str) -> Result<(), CliError> {
    if answer.len().saturating_add(delta.len()) > FRAME_LIMIT {
        return Err(CliError::Protocol);
    }
    answer.push_str(delta);
    Ok(())
}

#[allow(dead_code)]
impl OwnedChild {
    pub fn is_alive(&self) -> bool {
        !self.exit.is_finished() && !self._lease.0.is_cancelled()
    }

    pub(super) async fn wait_success(self) -> Result<(), CliError> {
        match self.exit.await.map_err(|_| FAILED)?? {
            Some(0) => Ok(()),
            _ => Err(FAILED),
        }
    }

    pub async fn shutdown(self) -> Result<(), CliError> {
        self._lease.0.cancel();
        tokio::time::timeout(REAP, self.exit).await.map_err(|_| CliError::Timeout)?
            .map_err(|_| FAILED)??;
        Ok(())
    }
}

// A single shared byte budget covers both probe pipes, including discarded stderr.
async fn drain(
    mut pipe: impl AsyncRead + Unpin, budget: Option<Arc<AtomicUsize>>, tail: bool,
) -> Result<Vec<u8>, CliError> {
    let mut output = Vec::new();
    let mut block = [0; 4096];
    loop {
        let n = pipe.read(&mut block).await.map_err(|_| FAILED)?;
        if n == 0 {
            return Ok(output);
        }
        if let Some(left) = &budget {
            left.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_sub(n))
                .map_err(|_| CliError::Protocol)?;
        }
        if tail {
            output.drain(..(output.len() + n).saturating_sub(STDERR_LIMIT));
        }
        output.extend_from_slice(&block[..n]);
    }
}

// The tree guard kills descendants even on normal root exit. The detached
// supervisor retains the directory through a late reap after a caller times out.
async fn supervise(
    wait: impl std::future::Future<Output = std::io::Result<std::process::ExitStatus>>,
    tree: impl Send, dir: tempfile::TempDir, cancel: CancellationToken,
) -> Result<Option<i32>, CliError> {
    tokio::pin!(wait);
    let status = tokio::select! {
        result = &mut wait => {
            drop(tree);
            result
        }
        _ = cancel.cancelled() => {
            drop(tree);
            wait.await
        }
    };
    drop(dir);
    status.map(|s| s.code()).map_err(|_| FAILED)
}

pub async fn spawn_owned(
    exe: &ResolvedExe, args: &[OsString], purpose: Purpose,
) -> Result<OwnedChild, CliError> {
    let token = TASKS.token();
    if EXIT.is_cancelled() {
        return Err(CliError::Cancelled);
    }
    let profile = exe.profile.as_ref();
    let exe = &exe.path;
    if !exe.is_absolute() || (cfg!(windows) && !exe.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe"))) {
        return Err(CliError::Unsafe);
    }
    let dir = tempfile::tempdir().map_err(|_| FAILED)?;
    let mut command = Command::new(exe);
    command.args(args).current_dir(dir.path()).env_clear()
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for &key in ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    if let Some(profile) = profile {
        command.env(profile.key, &profile.path);
    }
    let mut child = platform::launch(&mut command)?;
    let tree = match platform::attach(&child) {
        Ok(tree) => tree,
        Err(err) => {
            let _ = child.start_kill();
            tokio::spawn(async move {
                let _ = child.wait().await;
                drop((dir, token));
            });
            return Err(err);
        }
    };
    let pid = child.id();
    let lease = Lease(EXIT.child_token());
    let cancel = lease.0.clone();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let workdir = dir.path().to_owned();
    let exited = CancellationToken::new();
    let signal = exited.clone();
    let exit = tokio::spawn(async move {
        let _signal = signal.drop_guard();
        let result = supervise(child.wait(), tree, dir, cancel).await;
        drop(token);
        result
    });
    let budget = matches!(purpose, Purpose::Probe).then(|| Arc::new(AtomicUsize::new(OUTPUT_LIMIT)));
    let stderr = tokio::spawn(drain(stderr.ok_or(FAILED)?, budget.clone(), true));
    Ok(OwnedChild { pid, stdin, stdout, exited, workdir, _lease: lease, exit, stderr, budget })
}

pub struct StatusRunner;

impl Runner for StatusRunner {
    async fn run(&self, exe: &ResolvedExe, args: &'static [&'static str]) -> Result<Output, CliError> {
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        let child = spawn_owned(exe, &args, Purpose::Probe).await?;
        drop(child.stdin);
        let (stdout, stderr, code) = tokio::try_join!(
            drain(child.stdout.ok_or(FAILED)?, child.budget, false),
            async { child.stderr.await.map_err(|_| FAILED)? },
            async { child.exit.await.map_err(|_| FAILED)? },
        )?;
        Ok(Output {
            code,
            stdout: String::from_utf8(stdout).map_err(|_| CliError::Protocol)?,
            stderr: String::from_utf8(stderr).map_err(|_| CliError::Protocol)?,
        })
    }
}

#[cfg(unix)]
mod platform {
    use super::*;

    pub struct Tree(i32);

    impl Drop for Tree {
        fn drop(&mut self) {
            unsafe { libc::kill(-self.0, libc::SIGKILL); }
        }
    }

    pub fn launch(command: &mut Command) -> Result<Child, CliError> {
        command.process_group(0).spawn().map_err(|_| FAILED)
    }

    pub fn attach(child: &Child) -> Result<Tree, CliError> {
        Ok(Tree(child.id().ok_or(FAILED)? as i32))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*};

    pub fn launch(command: &mut Command) -> Result<Child, CliError> {
        command.creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0).spawn().map_err(|_| FAILED)
    }

    pub fn attach(child: &Child) -> Result<OwnedHandle, CliError> {
        let pid = child.id().ok_or(FAILED)?;
        let process = HANDLE(child.raw_handle().ok_or(FAILED)?);
        // All owned handles below come from successful Win32 create/open calls.
        // Never allow a shim or launcher to run before containment is installed.
        unsafe {
            let job = CreateJobObjectW(None, None).map_err(|_| FAILED)?;
            let guard = OwnedHandle::from_raw_handle(job.0);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation,
                (&raw const limits).cast(), std::mem::size_of_val(&limits) as u32).map_err(|_| FAILED)?;
            AssignProcessToJobObject(job, process).map_err(|_| FAILED)?;
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(|_| FAILED)?;
            let _snapshot = OwnedHandle::from_raw_handle(snapshot.0);
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            Thread32First(snapshot, &mut entry).map_err(|_| FAILED)?;
            let mut tid = None;
            loop {
                if entry.th32OwnerProcessID == pid && tid.replace(entry.th32ThreadID).is_some() {
                    return Err(FAILED);
                }
                if let Err(err) = Thread32Next(snapshot, &mut entry) {
                    if err.code() != windows::Win32::Foundation::ERROR_NO_MORE_FILES.to_hresult() {
                        return Err(FAILED);
                    }
                    break;
                }
            }
            let thread = OpenThread(THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
                false, tid.ok_or(FAILED)?).map_err(|_| FAILED)?;
            let thread = OwnedHandle::from_raw_handle(thread.0);
            let handle = HANDLE(thread.as_raw_handle());
            if GetProcessIdOfThread(handle) != pid || ResumeThread(handle) != 1 {
                return Err(FAILED);
            }
            Ok(guard)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::ExitStatus;
    use tokio::sync::oneshot;

    struct FakeTree(Option<oneshot::Sender<()>>);

    impl Drop for FakeTree {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn abort_timeout_and_app_exit_kill_tree_before_late_reap() {
        for cause in ["abort", "timeout", "exit"] {
            let app = CancellationToken::new();
            let lease = Lease(app.child_token());
            let cancel = lease.0.clone();
            let (kill, killed) = oneshot::channel();
            let (finish, finished) = oneshot::channel();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().to_owned();
            let mut supervisor = tokio::spawn(supervise(async move {
                finished.await.unwrap();
                Ok(ExitStatus::default())
            }, FakeTree(Some(kill)), dir, cancel.clone()));
            let owner = tokio::spawn(async move {
                let _lease = lease;
                std::future::pending::<()>().await;
            });
            match cause {
                "exit" => app.cancel(),
                "timeout" => {
                    let _ = tokio::time::timeout(Duration::from_secs(5), async {
                        let _owner = tokio_util::task::AbortOnDropHandle::new(owner);
                        std::future::pending::<()>().await
                    }).await;
                }
                _ => owner.abort(),
            }
            killed.await.unwrap();
            assert!(cancel.is_cancelled());
            assert!(tokio::time::timeout(REAP, &mut supervisor).await.is_err());
            assert!(path.exists());
            finish.send(()).unwrap();
            supervisor.await.unwrap().unwrap();
            assert!(!path.exists());
        }
    }

    #[tokio::test]
    async fn unexpected_root_exit_retires_descendants_without_waiting_for_pipes() {
        let (kill, killed) = oneshot::channel();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        supervise(async { Ok(ExitStatus::default()) }, FakeTree(Some(kill)), dir,
            CancellationToken::new()).await.unwrap();
        killed.await.unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn worker_limits_reject_bad_frames_and_partial_answers() {
        let mut reader = tokio::io::BufReader::with_capacity(2, &b"{}\n{bad}\n{}"[..]);
        assert_eq!(read_frame(&mut reader).await.unwrap(), serde_json::json!({}));
        assert_eq!(read_frame(&mut reader).await, Err(CliError::Protocol));
        assert_eq!(read_frame(&mut reader).await, Err(CliError::Protocol));
        let oversized = "x".repeat(FRAME_LIMIT + 1);
        assert_eq!(read_frame(&mut oversized.as_bytes()).await, Err(CliError::Protocol));
        let mut sent = Vec::new();
        assert_eq!(write_frame(&mut sent, oversized.as_bytes()).await, Err(CliError::Unsafe));
        assert!(sent.is_empty());
        let mut answer = String::new();
        append_answer(&mut answer, &oversized[..FRAME_LIMIT]).unwrap();
        assert_eq!(append_answer(&mut answer, "x"), Err(CliError::Protocol));
        assert_eq!(answer.len(), FRAME_LIMIT);
    }

    #[tokio::test]
    async fn combined_limit_counts_discarded_stderr_and_rejects_before_growth() {
        let budget = Some(Arc::new(AtomicUsize::new(OUTPUT_LIMIT)));
        let mut bytes = vec![b'x'; OUTPUT_LIMIT - 1];
        bytes.extend_from_slice(b"y");
        let tail = drain(bytes.as_slice(), budget.clone(), true).await.unwrap();
        assert_eq!(tail.len(), STDERR_LIMIT);
        assert_eq!(tail.last(), Some(&b'y'));
        assert_eq!(drain(&b"x"[..], budget, false).await, Err(CliError::Protocol));
        for key in ["OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN", "NODE_OPTIONS", "RUST_LOG", "OPENAI_BASE_URL"] {
            assert!(!ENV.contains(&key));
        }
    }
}
