# Build Environment
Branch tags: #branch/main #branch/release-microsoft-store #branch/integration-cuda #branch/integration-combined

Read this file only when the task needs build, toolchain, bindings, or verification rules.

## Environment

- Windows 11
- PowerShell (`pwsh`) host
- Visual Studio 2022 build tools are required for Rust/Cargo build work and are not in PATH by default
- Native Windows tools are available on PATH, including `rg`, `sg`, and `sd`

## Visual Studio Environment Setup

Prefer the checked-in setup helper for agent-run Rust verification. It loads Visual Studio, bindgen include paths, LLVM/libclang, and a short Cargo target dir:

```powershell
. .\scripts\setup-rust-build-env.ps1
$ctx = Initialize-RustBuildEnvironment -PreferredCargoTargetDir "Q:\t\c"
try {
  cargo check --manifest-path src-tauri/Cargo.toml
} finally {
  Restore-RustBuildEnvironment $ctx
}
```

Do not run bare `cargo check` from a fresh no-profile shell. In Codex/tool shells, environment changes may not survive into the next command, so initialize and run Cargo in the same PowerShell command unless you are using a persistent terminal session.

Use the user's interactive dev functions for full dev builds instead of reproducing them manually. See [[.AGENTS/USERs_BUILD_FUNCTIONS|USERs_BUILD_FUNCTIONS.md]] for `Dev-AivoRelay` and `Fast-Dev-AivoRelay`.

## Build and Test Workflows Are Separate

- `Dev-AivoRelay` and `Fast-Dev-AivoRelay` run the interactive dev build with `CARGO_TARGET_DIR=Q:\t\d`.
- `build-local.ps1` creates an unsigned local app build and normally uses `Q:\b`.
- `test-local.ps1` runs `cargo test` in an isolated test cache and normally uses `Q:\t\c`.
- The GitHub `Build Test` and release workflows create Tauri application packages; they do not run the Rust test suite.

A native dependency failure while preparing `cargo test` in `Q:\t\c` does not by itself show that the dev build, release build, or a GitHub package build is broken. Identify which workflow and target directory failed before changing build scripts or dependencies.

Use `test-local.ps1` for backend tests. `-LibOnly` runs isolated library unit tests alongside a running AivoRelay; `-List` and `-NoRun` are also allowed because they do not execute test bodies. Unrestricted runs still require closing the app. Keep the same-target build guard enabled; do not use `-SkipChecks` merely to work around a running production instance.

Non-ignored library unit tests must not open microphone capture, modify the real clipboard, register global shortcuts, or read/write the user's app settings, history, credentials, or model cache. Use injected state/transports, unique temporary directories, and ephemeral loopback ports. Tests requiring real hardware, downloaded models, or live services must remain explicitly ignored smoke tests; run them separately after checking their resource requirements. See [[TESTING|Testing]].

`-Filter` accepts one or more Rust test-name filters. Pass an array with `-Exact` to compile once and run several exact tests through one test-runner process; call the script in-process as below, because `pwsh -File` mis-binds the array:

```powershell
$tests = @(
  "module::tests::first_test"
  "module::tests::second_test"
)
.\test-local.ps1 -LibOnly -Exact -Filter $tests
```

### Agent-shell junction caveat

`transcribe-cpp-sys` uses a short junction under `%LOCALAPPDATA%\tcs` while compiling on Windows. An agent-hosted/tool shell may be unable to create files through that junction even when the same checkout and command work in the user's interactive PowerShell. A characteristic false failure is `transcribe-cpp-sys` stopping before the test binaries run with `The directory name is invalid. (os error 267)`.

If this exact failure occurs, ask the user to run `pwsh -NoProfile -File .\test-local.ps1` from the repository root in their ordinary interactive PowerShell before diagnosing the source tree or toolchain. If that run compiles and starts the Rust tests, treat the earlier result as an agent-shell limitation. Do not change Windows policy, ACLs, security software, Cargo dependencies, the junction implementation, or production code to work around it.

## Concurrent Build Process Rules

`Initialize-RustBuildEnvironment` (and so `test-local.ps1`) refuses to start only on a real conflict: another build whose compilers, test binaries, or app run in or write into the same Cargo target dir. It reports that build's owning command (for example `cargo test` or `bun x tauri dev`). Check manually with `Get-CargoTargetDirUsers -CargoTargetDir "Q:\t\c"`.

Rules:

- Unrelated `bun`/`cargo` processes, `bun test`, and a dev session in `Q:\t\d` do not block Rust tests in `Q:\t\c`; frontend and Rust checks may run in parallel.
- When the guard reports a conflict, wait for that build to finish. If it looks stale, stop and ask the user before killing it.

## User-Run Dev Build as Live Verification

`Dev-AivoRelay` and `Fast-Dev-AivoRelay` are interactive, user-owned dev sessions. Their console is the authoritative source for the rebuild triggered by an agent's source edits.

- When the user says one of these sessions is running, do not launch another build, test, formatter, or dev server unless the user explicitly asks.
- After editing frontend files, inspect the next Vite update or error. After editing Rust files, inspect the complete Cargo rebuild and the subsequent app launch/runtime lines. Do not judge the result from process existence alone.
- Read the live console through the current task terminal when it is available, or analyze output pasted by the user. A process listing cannot recover an interactive console's text; if the console is inaccessible, state that limitation and ask the user for the relevant tail only when it is needed.
- Attribute diagnostics carefully: report errors introduced by the current edit separately from warnings that were already present, such as an existing `dead_code` warning.
- Do not send input to, terminate, restart, or otherwise take ownership of the user's dev session.
- A clean dev rebuild establishes that the affected dev configuration compiles and starts. It does not replace targeted tests or release-build verification when those are separately requested.

## Safe Frontend Commands

These are normally safe when only frontend verification is needed:

- `bun run test:frontend`
- `bun run test:frontend:coverage`
- `bun x tsc --noEmit`
- `bun run lint`
- `bun run format:frontend`
- `bun run check:translations`

## Rust Verification

Rust verification is allowed only when no other build uses the same Cargo target dir (see the guard above).

Typical commands, wrapped in the helper above:

- `cargo check`
- `cargo clippy`
- `cargo fmt`

For formatting only, prefer `rustfmt <touched files>` when a full Cargo command would conflict with a running dev/build process.

## Known Rust Build Failure Signatures

- `stdbool.h file not found` from `whisper-rs-sys` / bindgen usually means the MSVC and Windows SDK include paths were not exported. Re-run through `scripts/setup-rust-build-env.ps1`; do not retry bare Cargo.
- `FileTracker : error FTK1011` or missing `.tlog` files under `src-tauri\target\debug\build\whisper-rs-sys...` usually means the target path is too deep, a previous native build is still running, or MSBuild scratch dirs are corrupted. Use the short `CARGO_TARGET_DIR` from the helper (`Q:\t\c`) and wait for all Cargo/Tauri/MSBuild work to finish before retrying.
- If a short target dir itself appears corrupted, ask before deleting build cache directories.
- `FTK1011` with `The file exists` under `%LOCALAPPDATA%\tcs` can also be a junction-path FileTracker failure, not cache corruption. Confirmed locally: the same native target fails with tracking logs addressed through the junction and succeeds through the real path. For this signature, a process-local `$env:TrackFileAccess = 'false'` allows `test-local.ps1 -LibOnly` to compile and run tests without changing compiler settings. Restore the previous environment value afterward. This disables MSBuild file-access tracking for that invocation; do not persist it globally or use a shared `TLogLocation` across projects. Keep all process and running-app guards enabled.
- A successful `npm run typecheck` does not prove Rust command bindings are regenerated; it only proves the current checked-in `src/bindings.ts` is type-compatible.
- `CVTRES : fatal error CVT1101` / `LINK : fatal error LNK1123` on Windows MSVC can be caused by stale `%TEMP%\bunx-*` caches when running `bun x tauri dev`. Always invoke Tauri dev via `bun run tauri dev` (project-local binary), never `bun x tauri dev`.
- Blank dev window with a missing `chunk-*.js` error after clearing `node_modules/.vite`: clear the WebView2 disk cache at `%LOCALAPPDATA%\fi.maxits.aivorelay\EBWebView\Default\Cache` (do not delete user settings/DB files) so WebView2 stops serving stale immutable Vite dep URLs.

## Output Markers

Wrap long-running commands with clear markers:

```powershell
Write-Host "--- START TASK ---"
<command>
Write-Host "--- END TASK ---"
```

## TypeScript Bindings

`src/bindings.ts` rules:

- Bindings are generated when the debug app actually runs, not at compile time.
- CI compiles the app but does not run it, so CI cannot generate bindings.
- The file must stay in git so CI has it during build.
- Do not hand-edit `src/bindings.ts`.
- After changing any `#[tauri::command]` in Rust, ask the user to run `bun tauri dev` to regenerate `src/bindings.ts`, unless the user explicitly asks the agent to do it.
- If `src/bindings.ts` was already dirty before the task, call that out and avoid mixing unrelated generated churn into the change.
- Only commit an updated `src/bindings.ts` when the user explicitly asks for that commit.

## What user uses? (read only if discussing user's path to build)

User uses dev build via following functions, described in [[.AGENTS/USERs_BUILD_FUNCTIONS|USERs_BUILD_FUNCTIONS.md]].
