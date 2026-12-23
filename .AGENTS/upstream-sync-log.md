# Upstream Sync Log
Branch tags: #branch/main

Small rolling log of upstream commits integrated into `main`.

This file is maintained from `main` only.
Non-`main` branches must not carry or update independent copies.

Reviewed intake (2026-12-23)

- Safe review cursor `cbde284ec` — fix: keep model table column headers inside
  their columns (#2692). Reviewed the five ordinary commits after `da0efb5e43`;
  no merges.
- `589def054` (tao TaskbarCreated deadlock) and `ff5915b18` (tauri-build 2.7)
  were adapted together in `4b2a25a08`. Cargo.lock was resolved locally and
  pinned to upstream's tauri-build 2.7.0, tauri-utils 2.10.4 and tauri-winres
  0.3.5. Not compiled.
- Skipped `53d5f00ee` and `cbde284ec` (the fork has no shared ModelTable) and
  `1726a6d5b` (sponsor).

Reviewed intake (2026-12-20)

- Safe review cursor `da0efb5e43` — fix: sign RPM packages for RPM 6 / Fedora 45
  (#2624). Reviewed the nine ordinary commits after `ac669351b6`; there are no
  merge commits in the corridor.
- `81acb85ccc` was adapted in `cc047e5dd` — log the bound physical GPU UUID
  through the supervisor. Existing device-selection keys are unchanged. Its
  transcribe-cpp 0.5.2 bump was superseded by 0.6.0 below.
- `f33718bef7` was adapted in `5017436a2` — accept `granite_speech5_ctc`.
- `fd9136726a` was adapted in `70dbf4970` — update transcribe-cpp to 0.6.0 and
  `@handy-computer/models` to 0.5.0. Cargo.lock was resolved locally; no
  upstream Cargo.lock was copied. The package catalog is synchronized without
  source-policy filtering in `85c76fce8`.
- `9052b74c28` was adapted in `7eef17217` — accept `cohere_v2`.
- GigaAM v4 E2E-RNN-T and GigaAM Multilingual v2 E2E-RNN-T were restored by the
  standard package sync in `85c76fce8`. Both package entries declare MIT and
  identify their `handy-computer` repositories. Q8_0 is pinned at revision
  `442d9ac7b0e71f6db48ad8021600a51bf48509c8` (255,076,352 bytes; SHA-256
  `debd6179b9948beba5c60c0944285e577f732610dd50dee1233884e4b46e3e29`) for
  GigaAM v4, and revision `900498822f139362454a97a487a9e9778ca57b01`
  (827,548,800 bytes; SHA-256
  `7918692c4479aef98a73df426df7d0487919676880f5ce667d8c484413cfaf03`) for
  Multilingual v2. A separate review traced delivery through
  `huggingface.co` to `us.aws.cdn.hf.co`; no Russian-hosted source is required.
  No model files were downloaded, so hashes were checked against pinned package
  metadata, not against downloaded bytes.
- The previous mirror files for Whisper Large v3 Turbo and 12 revised Moonshine
  Q8_0 entries have different hashes and sizes from their current package
  metadata. The 12 Moonshine entries also changed their package license value
  from `mit` to `other`. Current revisions, hashes, sizes and license values
  were kept; no old-revision mirror fallback was added because it would serve
  different content. This remains for follow-up with matching mirror content.
- Follow-up verification: `bun run check:catalog` passed, six focused frontend
  tests passed, and 20 Rust catalog tests passed. The focused GigaAM test checks
  MIT declarations, repository IDs, revisions, Q8_0 sizes and SHA-256 values.
- Skipped `8de12e54` (WASAPI fallback): already covered. Skipped `7f9626b3`
  (macOS color-mix fallback), `c271a64a` (tray-off/start-hidden), `bd77b22e`
  (release version bump), and `da0efb5e` (RPM signing) per scope.
- Targeted Windows Rust and frontend tests, TypeScript, catalog sync check,
  Cargo metadata, and the production frontend build passed. No Vulkan loader
  update was needed: the existing app-local loader staging covers portable and
  Microsoft Store Windows packaging, and these changes add no loader API need.
  No multi-GPU hardware run or Nix build was performed.

Reviewed intake (2026-12-03)

- Safe review cursor `ac669351` — fix(macos): mute faster through CoreAudio
  (#2443). Reviewed the two commits after `e95d4888`. The range has no merges.
- `48b327ab` was adapted in `d3dfd8561` (localized overlay cancel label).
- `ac669351` was adapted in `d21fe2231` (CoreAudio mute). Its macOS-only test
  was not ported because the fork's `audio.rs` has no test module. Not compiled.

Reviewed intake (2026-11-28)

- Safe review cursor `e95d4888` — fix: connect directly to loopback
  post-processing providers (#2580). Reviewed the four commits after
  `1f2e9ea9`. The range has no merges.
- `e95d4888` was adapted in `da1853c7c` — fix(llm): connect directly to local
  post-processing providers. It reuses `url_security::is_loopback_host`.
- `792625e9` was adapted in `1b7f09d16` — chore(deps): update transcribe-cpp to
  0.5.0. The Rust API change is additive. Only the two lock entries changed.
- Skipped `05efc5fc` (pulseaudio 0.3.2): the crate is not in the fork graph.
  Skipped `f236901e` (BUILD.md): the fork has no BUILD.md.
- Not built or tested. `cargo metadata --locked` passed.

Reviewed intake (2026-11-25)

- Safe review cursor `1f2e9ea9` — build(linux): drop the OpenBLAS dependency (#2565).
  Reviewed the three commits after `a822741f9`. The range has no merges.
- `ca2334c9` was adapted in `a6e2f061c` — fix(cli): honor recording commands on
  a cold start. The app dispatches start and toggle after initialization.
- `bdb68c85` was adapted in `c447e7170` — fix(linux): keep a stable tray icon ID.
- Deferred `1f2e9ea9`. It changes Linux build and package dependencies together
  and needs its own package verification. It has no Windows runtime change.

Reviewed intake (2026-11-24)

- Safe review cursor `a822741f9` — feat: add Armenian translation (#2550).
  Reviewed all six ordinary commits after `aca898519`. The range has no merges.
- Adapted `b14583ae0` — revert: stop resetting macOS permissions before asking
  (#2546) (#2552) in `4c76b3dd4` — fix(macos): request onboarding permissions
  without resetting them. The permission checks remain in place. Regenerated
  the TypeScript bindings in `931baa9c5` — chore(bindings): remove the retired
  macOS permission reset command. The Store export matched byte for byte.
- `939c9573a` — fix: let the output device pick the feedback sound buffer size
  (#2525) is already covered on both branches. The pinned Rodio 0.20.1 fork uses
  `BufferSize::Default` through `from_device` and `from_default_device`, including
  the selected-device fast path.
- Deferred `4807c21a7` (Thai), `bebbb962d` (Hungarian), and `a822741f9` (Armenian).
  Each has 195 keys with identical English source text in the 4,369-key fork
  catalog. Skipped the Handy version bump `f63ca141c` — release v0.10.2 (#2553).
- Windows verification passed on both branches with 1,439 Rust library tests
  (28 ignored), 433 frontend tests, TypeScript, and the release translation
  check. macOS compilation and permission prompts are unverified.

Reviewed intake (2026-11-14):
- Completion follow-up: Windows ARM64 Opus flags and Linux Shift+Insert PRIMARY
  ownership/restore are now adapted. Combined Windows x64 verification passed:
  1249 library tests (25 ignored), 387 frontend tests and TypeScript typecheck.
  Pure/injected PRIMARY tests do not access the real desktop. Linux compilation
  and X11/Wayland runtime, ARM64 compilation/runtime and real elevated-window
  interaction remain unverified. The running app was not stopped or restarted.
- User-output review fixes: manual clipboard fallback honors opening-key and
  protected-window gates, reports localized manual Ctrl+V guidance, and retains
  the first streaming paste error through cleanup. Repaste/CLI share that
  feedback. Gemini/Reson8 paste failures no longer replace the recording overlay
  with a remote-transcription error before final output handling.
- Windows elevation follow-up: manual-copy fallback is now opt-in per profile
  (`copy_on_elevated_window`, default off). Disabled fallback preserves the
  selected restore policy, including after a live chunk's blocked keystroke.
  Enabled fallback copies the complete transcript and retains the captured
  clipboard-history policy; its notice does not imply automatic delivery.
  Combined Windows verification: 1235 library tests and 387 frontend tests
  passed, plus TypeScript typecheck. No real elevated-window input was tested.
- Safe review cursor: `aca89851` — release v0.10.1. All 32 ordinary commits
  after `82dfab9f` were reviewed; this corridor contains no merge commits.
- Integrated or adapted 22 commits:
  - `1fe3ae27` — feat(audio): decode Opus files with the vendored codec.
    Streaming Ogg/Opus/WebM input reuses the fork's libopus and 16 kHz
    resampler; existing duration checks and non-Opus decoding are preserved.
    Added Opus/OGA to GUI and CLI imports. The upstream mono and stereo
    120 ms fixtures pass in an isolated native codec harness; cargo check and
    the frontend incoming-audio tests pass. No upstream lockfile import.
  - `2696c497`, `1472087b` — Windows ARM64 Opus build fixes adapted to the
    fork's verified vendored libopus, without adding a second codec dependency.
    CMake disables intrinsics only for the Windows/aarch64 target, including
    cross-compiles; other targets retain their optimizations. The new mono and
    stereo in-memory codec round-trip test passes on Windows x64. ARM64
    compilation, linking and runtime still require ARM64 CI or hardware.
  - `73cc8579` in `569089770` — fix(deps): update TLS dependencies for security
    advisories. Targeted Cargo resolution, preserving the fork graph; the new
    rustls also requires a newer AWS-LC backend. No upstream lockfile import.
  - `40b8e722` in `468ae690d` — fix(overlay): disable WebView2 context menu on
    the recording overlay (#2403).
  - `bd87c72c`, `e2861031`, `310749bd` in `6cba15143` — fix(linux): respect
    display overrides and package update support. Fork-prefixed AppImage
    backend override, Gamescope WSI policy before workers, package-aware updater.
  - `c530a49c` in `c8d8e1058` — fix: keep X11 overlay resizable so Bottom stays
    on screen (#2447); fork dynamic window geometry retained.
  - `dce29768` in `2619ab27f` — fix(macos): reset stale grants when requesting
    permissions. Recheck grants before resetting only this app's permissions.
  - `ca4a6116` in `d2a65af45` — fix(transcription): discard punctuation-only
    local results, after the fork's language-aware cleanup.
  - `d6543027`, `70f490ec` in `404250daf` — fix(notices): explain missing
    models and silent microphones. Reuse pre-VAD capture reports and existing
    notice generations/settings navigation; keep onboarding diagnostics.
  - `2eab8fc2` in `e9aab187e` — fix: replace the transcription worker after a
    backend error (#2485). Retain fork partial-result recovery and safe abort
    fault injection instead of undefined null-pointer writes.
  - `f2483011` in `7629dd4e8` — fix(download): use hf-hub Range fallback for
    filtering proxies. Compared the pinned fork's tokio source against the
    upstream final tree: cancellation and x-linked-size behavior are preserved.
  - `0ff1ce1e`, `f01b807e` in `3139f69ef` — fix(deps): update native
    transcription and shortcut libraries. Native ModelOptions updated in both
    the worker and in-process language detector; backend features retained.
  - `3c7a538a` in `6302bb6cd` — fix: find the ydotoold socket when
    YDOTOOL_SOCKET is not set (#2427).
  - `bd4b0271` in `db95a8b4c` — fix: try the next paste tool when one fails on
    Linux (#2495), adapted to the fork's shared paste-key dispatcher.
  - `e5294479` in `2653f5e58` — fix(windows): report blocked input into
    elevated windows. Query at shared Enigo dispatch; retain existing error
    reporting and clipboard/session cleanup. Unknown integrity stays fail-open.
  - `d2ee8717` in `5e28277ff` — fix(overlay): don't steal focus when the overlay
    falls back to X11 (#2488).
  - `4a096e35` — Linux Shift+Insert keysym and PRIMARY selection support.
    `37f465693` supplied the Insert keysym; completion adds lazy streaming
    backup and selection ownership with independent restore, including
    KeepTranscription. Failed preparation blocks the shortcut; unknown or
    changed selection state is never blindly restored. Wayland uses bounded
    wl-clipboard helpers, X11 a persistent arboard owner. The existing locked
    arboard package is now a direct Linux dependency; no package updates,
    defaults/delay changes or settings migration were added.
- Retained existing fork behavior: `88185c8b` (the recursive WebView log target
  is absent); `0911f2b9` (bounded 600-second LLM requests and cancellation,
  preserving long reasoning rather than imposing upstream's 60-second limit);
  `27322df7` (model-list requests already have a 60-second timeout);
  `c67ec6a8`, `b5920f25` (evidence-aware Chinese conversion and Japanese/Korean
  protection); `56c7e217` (event timestamps already captured before dequeue).
- Intentionally excluded: `d628da4c`
  (handy-recorder is absent); `1e10e719` (the fork does not send custom words in
  native RunOptions.vocabulary); `7102b634` (upstream build-guide housekeeping);
  `aca89851` (upstream release version).
- Initial intake verification used source/diff review and JSON/TOML parsing only. Cargo update resolved selected
  dependency versions without compiling. No builds, tests, typechecks,
  formatters, app/dev-process actions or pushes were run. Generated bindings
  require the user's next dev launch. Linux/macOS and runtime behavior remain
  unverified. Work stayed on `main`; release/frozen branches were not changed.

Completed intake and consolidation (2026-11-03):
- Safe review cursor for the next intake: `82dfab9f` — Merge branch 'main' of
  github.com:cjpais/Handy. All 28 commits after `7bfb2e2c`, including both
  parents and resolutions of the two merges, have been classified.
- Source integration is complete on `main`, including `db2d8943` — merge:
  consolidate 1.0.52 source changes into main. There are no deferred source
  adaptations in this reviewed corridor. This is not runtime verification.
- `693aa634` — better pref languages: adapted as the profile-aware searchable
  language picker in `dfd10cc6` — feat(language): configure profile detection
  with visible downloads and recording gates.
- `3d940311` — feat(tray): add language switching submenu (#1319): adapted in
  `001987f2` — feat(tray): switch languages for the active transcription profile.
- The five existing equivalents were checked by the requested Claude Sonnet
  review: failed History deletion reporting, seek start position, late audio
  cleanup, multi-line dotool, and visible file preparation. The late-source
  hardening is `1abac7f6` — fix(audio): release sources resolved after player
  cleanup. These are not five additional pending cherry-picks.
- Intentional exclusions: `e4869fc0` — chore: cargo fmt; `4c811d7e` — chore:
  bump Playwright to 1.64.1 so CI can install Chromium on Ubuntu 26.04 runners
  (the upstream dependency/CI path is absent here); `4fd7ac49` — 0.10.0 release
  notes; `69420ed7` — release v0.10.0. The fork's Linux shortcut defaults are
  retained for `298653c8` — fix(shortcuts): avoid the ibus hotkey on Linux
  defaults (#2367), because upstream's proposed combination conflicts here.
- `033c627c` — Add transcription hook (#930): only the explicitly requested
  opt-in External Script stdout insertion was adapted. The implicit hook
  directory and upstream stdin protocol are deliberately excluded.
- No builds, tests, typechecks, formatters, app/dev-process actions or pushes
  were run. Release version/copy and generated bindings remain pending the
  user's post-consolidation build. macOS/AirPods and Linux remain unverified.

Platform follow-up committed (2026-11-02):
- `8c293dd4` (`fix(macos): prevent silent AirPods recordings when also playing
  audio from iPhone (#1991)`) is adapted by `b99e4337`
  (`fix(macos): take Bluetooth headsets during recording in AirPods mode`).
  The experimental setting defaults off. The fork's CPAL worker owns silent
  output only during capture, uses CoreAudio related-device lookup, and refuses
  ambiguous device names. Warm capture does not hold the headset while idle.
- `ef3086eb` (`fix(linux): add 'None' keyboard implementation for Wayland
  compositors (#1300)`) is adapted by `1c385b2c`
  (`feat(linux): allow compositor-controlled dictation without global shortcuts`).
  None skips the X11 hotkey plugin, normal/dynamic shortcuts and passive key
  listeners. Saved bindings are retained, CLI/tray control remains, and the
  Linux-only selector reports the active backend and required restart.
- Both adaptations are committed on `main` and propagated to Store. They
  supersede their initial deferred classification below.
  Static source/diff review and JSON/TOML parsing only; no builds, tests,
  typechecks, formatters, app/dev-process actions or pushes were performed.
  macOS/AirPods and Linux/Wayland runtime behavior remains unverified.

Intake implementation (2026-11-02; committed 2026-11-03):
- Fetched through `82dfab9f` (`Merge branch 'main' of github.com:cjpais/Handy`),
  28 commits after the previous cursor `7bfb2e2c`. The completed intake and
  current cursor are recorded above.
- Ten ordinary upstream commits were adapted into focused `main` commits:
  - `0ed36e11` (`fix: reuse one HTTP client for post-processing requests`):
    shared connections with per-request provider headers, retaining the
    fork's connection/request/model-list timeouts.
  - `16073813` (`docs: stale user manager can keep sessions without the new
    input group`): Ubuntu guide and README link; fork-specific Direct typing,
    user-manager restart impact, actual Linux Tauri backend and CLI fallback.
    Upstream's Handy Keys selector advice does not apply on fork Linux.
  - `889fca0d` (`fix: preserve dictation when post-processing returns blank
    text`): retain the original transcript for a blank normal LLM answer
    after optional invisible-character cleanup; existing live paths retained.
  - `a537ec4e` (`fix: identify the setting each reset button affects`):
    named microphone, output, clamshell and shortcut reset controls, EN/RU.
  - `8fd85aa8` (`fix: let Escape dismiss dropdown menus`): retain existing
    navigation and restore trigger focus while consuming Escape.
  - `090b370b` (`fix: ignore IME confirmation Enter in text inputs`):
    composition boundary guard for Custom Words, Dropdown and model choices.
  - `77ad9550` (`fix: name the audio playback position control`): EN/RU label.
  - `3b60fc71` (`fix: dismiss focused setting tooltips with Escape`):
    consume dismissal only while open and outside composition.
  - `8020c873` (`fix: restore shortcut fallback when manager startup fails`):
    extend the fork readiness channel to Windows; preserve thread ownership.
  - `f3d8b876` (`fix(linux): keep transparent overlay painting on WebKitGTK
    2.54`): runtime renderer policy, explicit overrides and Nix adaptation.
    Direct sys dependency reuses existing locked 2.0.2; no upstream lock import.
- `b99b9af2` (`error notices framework`): fork adaptation in `4dc8b223`
  (`feat(notices): retain active failures in the footer and tray`).
  Backend-owned active notices feed a dismissible footer panel and tray status;
  existing transient toasts, operation-owned overlays/retries and session
  history remain. Dictation, model-load, file-transcription and LLM failures
  are retained. Successful newer operations clear older source-specific
  failures; unique row IDs and revisions protect dismissal/reconciliation.
  Generic frontend warnings/errors remain until dismissed. This is not an
  exact copy of upstream's error categories or provider integrations.
- Existing equivalents retained: `0685192c` (failed History deletion reports),
  `26d20030` (seek start position), `a1cb29d7` (late audio source cleanup),
  `4ec61f05` (multi-line dotool) and `815e73f6` (visible file preparation).
- `298653c8` (`avoid the ibus hotkey on Linux defaults`): fork defaults
  retained because the suggested Ctrl+Alt+Space collides with Send. The guide
  explains selecting an unused combination; no migration was introduced.
- Platform adaptations are committed above. The requested subset of
  `033c627c` is committed as `a2afd43c` (`feat(output): insert captured stdout
  from external paste scripts`); the implicit hook protocol is excluded.
  `693aa634` (language picker) and `3d940311` (tray language) are implemented
  in `main` after the consolidation recorded above.
- Excluded: `e4869fc0` (formatting), `4c811d7e` (unused Playwright path),
  `4fd7ac49` (Handy release notes) and `69420ed7` (Handy release version).
- Both parents, final trees, parent-relative, combined and remerge diffs were
  inspected for `1b13488c` and `82dfab9f` (both `Merge branch 'main' of
  github.com:cjpais/Handy`); no resolution-only behavior was found.
- Static JSON/TOML parsing and git diff whitespace inspection passed. No builds,
  tests, typecheck, formatters, installs or dev processes were run. Platform
  runtime behavior is unverified. Source changes were committed locally; no
  pushes were made. The active release-preparation checkout remains separate.

Audit and fixes (2026-10-27):
- The review cursor remains `7bfb2e2c`. Integrated fixes repair detector
  download URLs and checksums, dependent-download ordering, unsupported engine
  handling, VAD configuration, status refresh, and file-history null handling.
- Frontend tests: 366 passed; TypeScript check passed. Rust tests: 1178 passed
  and 23 ignored before the final download synchronization change; the final
  Rust changes compiled, but a repeat run was blocked by the running app.
  The pinned detector was downloaded from Hugging Face and its size and SHA-256
  verified; GET range requests succeeded for both download sources.
- Translation-scope check passed. Catalog consistency check could not pass:
  installed `@handy-computer/models` is 0.2.2 while the lockfile requires 0.2.3.
  Targeted ESLint reported three pre-existing literal-string violations.
- Native streaming still uses the model's own detection or fallback, and History
  does not capture languages independently reported by auto-detecting models.
Review completed (2026-10-27):
- Reviewed `73c09585..7bfb2e2c` (three ordinary commits). The safe review
  cursor for the next intake is `7bfb2e2c`. No builds or tests were run for
  this intake at the user's request.
- `126bed73` language detection: **adapted** local CPU detector, catalog,
  verified on-demand and dependent model download, preferred-language policy,
  settings and detection-window controls, dictation and file transcription,
  profile/operation snapshots, model status and history language/source. Main
  commits range from `c259f0a0` (`chore(models): update language detector
  catalog`) through `db32d142` (`feat(history): record language selection
  source`). The database change is additive and keeps existing history and
  schema version. Empty spoken-language preferences preserve old behavior.
  **Fork retained:** the existing remote provider and native-stream paths;
  native streams do not buffer audio for the separate detector and use native
  detection or the first compatible language. History records decisions passed
  to local batch models; it does not currently capture a language independently
  reported by an auto-detecting model. The upstream model-mirror script does
  not exist in this fork; download uses its existing Hugging Face and mirror
  infrastructure. UI uses this fork's settings layout. Runtime, migration,
  UI, download and platform behavior remain untested.
- `2b3f7c81` Debian OpenSSL dependency: **adapted** by `6cc1075f`
  (`fix(linux): declare OpenSSL runtime dependency`).
- `7bfb2e2c` Intel macOS Metal fix: **adapted** by `1ae04b83`
  (`fix(macos): disable Metal on Intel Macs`). Linux and macOS builds were
  not verified on this Windows machine.

Review completed (2026-10-27):
- Reviewed the locally fetched `5a9451e7..73c09585` corridor (three ordinary
  commits); the safe review cursor is `73c09585`. No newer fetched commits were
  present. Tests and builds for this session are deferred to the user.
- `0e5e9ca9`, onboarding: **adapted** shortcut guidance, optional practice,
  actual silent-microphone guidance and device choice, slow local-model
  guidance, resumable setup, system language suggestions, independent saved
  comparison languages, model recommendations and measured language grades,
  download ETA, macOS permission guidance, language aliases, and explicit
  regional Chinese conversion/defaults with existing-setting compatibility.
  **Fork retained:** existing remote-provider setup, per-profile language and
  shortcut controls, and the fork's wizard and visual style. Comparison
  preferences do not silently change recognition language; upstream's
  one-spoken-language inference fallback is intentionally not applied.
  Local streaming and remote inference are not speed-rated by the practice
  hint. New device behavior and the newest tests remain unverified.
- `f81e7e70`, Windows grade-chip centering: **fork retained**; this UI displays
  benchmark grades as text and does not use the affected upstream GradeChip.
- `73c09585`, file transcription to History: **adapted** file drop routing,
  History navigation, explicit single-file saving and optional batch saving
  with separate managed audio, existing retention, replay and re-transcription.
  **Fork retained:** provider-aware file transcription and persistent batch
  queue with cancellation, retries and live-recording priority. Unlike
  upstream, jobs run in the file workflow and History receives completed
  results. History copying incrementally decodes/downmixes to a 16 kHz buffer;
  in-History job progress is not included in this adaptation.

Audit note (2026-10-27):
- `perf(files): decode History copies in bounded input chunks` keeps only the
  converted 16 kHz audio in memory, retains WAV sample errors and validates
  channel frames. Chunk/downmix/resampling coverage was added but not run.
- `fix(language): use regional Chinese defaults for new settings` chooses
  Taiwan or Hong Kong forms from the system locale, while preserving existing
  saved settings and profile migrations. The locale test was expanded but not
  run. This completes another part of `0e5e9ca9`.
- `fix(tests): use Bun for onboarding timing coverage` aligns the new test
  with this repository's test runner; it remains unrun at the user's request.
- `feat(onboarding): select microphone after silent input` refreshes the device
  list and reuses the fork's existing microphone control when the practice
  diagnostic reports silence. Desktop interaction remains untested; partial
  `0e5e9ca9`.
- `feat(onboarding): flag slow local dictation` compares completed local
  non-streaming inference with the catalog speed budget for takes of at least
  five seconds. It excludes remote, streaming, failed and stale results; its
  threshold test was added but not run. Partial `0e5e9ca9`; cursor unchanged.
- `feat(onboarding): explain silent microphone input` reports actual all-zero
  microphone samples before processing while the practice field is focused;
  cancellation and missing samples do not trigger it. A raw-capture test was
  added but not run; desktop event delivery still needs testing. This adapts
  part of `0e5e9ca9`; cursor unchanged.
- `feat(models): remember languages for model comparison` keeps explicit
  comparison choices in local storage, preserves an intentional empty list,
  and shows measured per-language grades on the Models page without changing
  profile recognition settings. Preference parsing tests were added but not
  run. This partially adapts `0e5e9ca9`; cursor unchanged.
- `feat(onboarding): suggest system languages for model comparison` reads
  Windows preferred languages and Linux LANGUAGE, falling back to webview
  languages. It never overwrites a manual selection or dictation settings.
  Locale-normalization coverage was added but not run. macOS uses webview
  languages; all platform behavior awaits testing. Partial `0e5e9ca9`.
- `feat(files): optionally save batch results to history` keeps successful
  document output even if a History copy fails, reports the copy error, and
  never retries transcription for that failure. The option applies only to
  the current run; its IPC-boundary test was added but not run. Partial
  adaptation of `73c09585`; cursor unchanged.
- `feat(history): link to file transcription` gives History a direct route to
  the fork's existing file and batch workflows; no test was run at the user's
  request. This is another partial adaptation of `73c09585`.
- Partial adaptation of `73c09585`: `feat(files): save completed transcripts
  to history` adds an explicit action for a finished single-file transcript.
  It stores an independent mono WAV, retains the source filename as the title,
  and uses existing History retention and replay. The in-memory database and
  failed-insert cleanup test was added but not run at the user's request; batch
  integration and desktop behavior remain to be reviewed. Cursor unchanged.
- Further partial adaptations of `0e5e9ca9` (`new onboarding (#2303)`):
  `25725b3b` (`feat(onboarding): compare model language coverage`),
  `60c82c77` (`feat(onboarding): recommend models for selected languages`),
  and `feat(onboarding): show language benchmark grades`. The comparison
  languages do not alter saved dictation settings; catalog recommendations
  and grades apply only to the offered, benchmarked default files. Six
  targeted frontend tests and TypeScript checking passed; the desktop wizard
  was not exercised. The safe review cursor remains `5a9451e7`.
- Further partial adaptations: `85123630` (`feat(onboarding): explain active
  shortcut mode`), `4d7c89e7` (`feat(onboarding): add optional dictation
  practice`) from `0e5e9ca9`, and `feat(files): route dropped audio to file
  transcription` from `73c09585` (`feat: transcribe files into history
  (#2315)`). Drops reuse the fork's file workflow and do not start a
  transcription. Targeted frontend tests and TypeScript checks passed; live
  desktop drag-and-drop and practice were not exercised. The safe review
  cursor remains `5a9451e7` because this intake is incomplete.
- Further partial adaptations of `0e5e9ca9` (`new onboarding (#2303)`):
  `4416765b` (`feat(models): estimate remaining download time`) and
  `feat(onboarding): resume interrupted first-start setup`. The wizard restores
  its local or remote step without saving credentials; interrupted local
  downloads can be resumed by selecting the model again. Five targeted tests
  for each change and TypeScript checking passed; the complete desktop restart
  flow was not exercised. The safe review cursor remains `5a9451e7`.

Audit note (2026-10-26):
- Partial intake of upstream `0e5e9ca9` (`new onboarding (#2303)`):
  Hebrew/Javanese language aliases in `1955a07f` (`fix(language): match
  Hebrew and Javanese aliases`), macOS permission guidance in `cb20b31a`
  (`feat(onboarding): guide macOS permission setup`), and explicit Taiwan and
  Hong Kong Traditional Chinese choices in `feat(language): add regional
  Traditional Chinese output`. Existing Traditional settings and profile
  snapshots retain their prior variety-dependent conversion.
- The user ran the `chinese_script` Rust filter: 13 tests passed. TypeScript
  checking passed; macOS permission guidance has not been verified on macOS.
- The safe review cursor remains `5a9451e7` (`fix: stop blocking the main
  thread during paste (#2302)`); the subsequent intake is only partially
  integrated and the cursor has not been advanced.

Audit note (2026-10-23):
- Reviewed `93c9ee05..5a9451e7` (1 commit); cursor is now `5a9451e7`. Adapted it
  as `27df9c71`: all output (dictation and streaming pastes, Preview and
  live-window delivery, opening/cancel/submit keys, remote-control pastes, tray
  copy, clipboard sessions) runs on one ordered worker off the main thread,
  replacing the main-thread queue and the Linux script worker. Follow-up
  `dcc2f197`: a cancel no longer waits on an opening-key press.
- Covered: upstream's guard against a late paste resetting a newer session's
  overlay and tray (the overlay generation check already does it).
- Neither commit records a build or test run; the macOS/Linux main-thread hop
  is unverified.

Audit note (2026-10-21):
- Reviewed `9e57a0d7..93c9ee05` (1 commit); cursor is now `93c9ee05`. Ported:
  the `@handy-computer/models` 0.2.2 catalog (schema 2, Q8_0 defaults,
  `sync-catalog` and the `check:catalog` CI step; `gen_catalog.py` removed),
  cache lookup at any snapshot revision, catalog quants in the cache or models
  folder listed with catalog metadata, deletion of every active-cache copy, and
  removal of blobs no other file uses.
- Kept fork behaviour: whisper-large-v3-turbo translation, read-only legacy cache
  with active-cache priority, shared local-mirror checks, SHA256, zh-Hans/zh-Hant,
  native streaming latency kinds; deletes follow links only into `blobs/`;
  settings saved under a v1.0.49 file-stem id move to the quant's catalog id.
- Skipped: the `portable.rs` comment (legacy cache stays read-only),
  `mirror_models.py` and the retired-ONNX test (neither exists in the fork), the
  case-folder discovery test (no synthetic GGUF helper; exact-case match
  ported). Nix lock hash updated but not built; Windows unit tests pass, but
  their symlinked-blob cases skip without Developer Mode and stay unverified.

Audit note (2026-10-17):
- Lifted the Linux/macOS skip rule and replayed every upstream Linux/macOS commit
  since the fork base as its final state (cursor unchanged, `9e57a0d7`). Nothing
  here compiled on Windows for Linux/macOS: all of it is unverified there.
- Taken: Linux typing tools, `wl-copy`, ydotool syntax, xdotool latch fix,
  External Script paste, Typing Tool setting, X11 auto-repeat release grace
  (`3bd2ad84` `0afd5ec0` `b02873da` `b90077b2` `07a54e29` `e449f69c` `c7a68fed`
  `fe5b23c4` `99052eef` `438582fc`); layer-shell overlay on the fork's geometry
  model (`9e538b1c` `9bcb6d9d` `f26fe0dc` `11311bee`); History blob playback
  (`246fb4e7`); runtime-lib staging and deb/rpm/AppImage mapping (`d1180c42`
  `66e57ca8`); ARM64 Linux CI (`7e2760ea`); macOS login item, layout-aware Cmd+V,
  deferred Enigo/shortcut init, activation policy, Reopen, Metal residency, stub
  fallback, scrollbars, Apple Intelligence alert (`0902937b` `aefc1319`
  `9b361f66` `e1c6007f` `fbd4e15f` `1d4d6820` `98a4d80c` `485f4ade` `330b2ddb`
  `5da49515`). Keys: Windows keeps Credential Manager; Linux/macOS use the
  settings store file for the cloud/TTS keys.
- Covered or skipped: Secure Input (`d001fcd9` `00d25549`: macOS keyed shortcuts
  already use Carbon via Tauri global-shortcut here; detection UI not ported),
  `5a7c0eac`, `96afb0cf`, `133c50c6`, tray commits; appearance theming; Handy-only
  docs and Homebrew; coordinator (`438582fc` adapted into the shortcut handler).
  Also ported: AppImage via linuxdeploy plus a package audit (`b428ae4c`
  `d7fc6a07` `eba5d9e2`), Nix flake and modules (all `nix` commits,
  `b0266607` as `AIVORELAY_DISABLE_UPDATER`), and the `cf49ab35` main-thread
  rule for the delayed overlay reassert. Deferred: reliable paste `a70ac84f`
  (cross-platform beta), transcribe-file preview playback on Linux.
- Hardening beyond upstream: Linux CI gets no secrets or write token, the
  settings store and its backups are owner-only on Unix, and a manual
  `Platform check` workflow compiles and tests Linux and macOS read-only.
- Cargo.lock regenerated for `objc2`, `objc2-service-management`, `gtk` and
  `gtk-layer-shell` (`toml_parser` moves to 1.1.5).
- Verified on GitHub Actions (manual `Platform check`, `Package check`, `nix build
  check` on a throwaway branch): Rust compile and tests on Linux, macOS and
  Windows; deb, rpm and AppImage on Ubuntu 24.04 (x64, ARM64) with the package
  audit; an unsigned macOS bundle; the Nix package. Linux packages need glibc
  2.39 (24.04+) because the prebuilt ONNX Runtime does. Not tested on real
  desktops: hotkeys, paste tools and the layer-shell overlay.
- Found and fixed by those runs and by file-by-file review: Apple Intelligence
  provider rewritten on every macOS settings load, macOS 10.15 deployment target,
  lazy input system for Linux paste, image clipboard restore, key-store hardening,
  remote STT enabled outside Windows (keys in the key store).
- Still deferred: SIGUSR2 via the session arbiter, Apple system-prompt API
  (`0cb8ab21`), reliable paste (`a70ac84f`), Toggle/Auto activation under X11
  auto-repeat.

Audit note (2026-10-16):
- Reviewed the 12-commit linear corridor after `f6b3f829` through `9e57a0d7`;
  cursor is now `9e57a0d7`. Took `1b011a19` (exact `=0.4.0` pins; fallible
  capability reads) and `7b2a28a3` (pre-roll dedup, with a regression test).
- Deferred `4150a4a8` (vocabulary cannot combine with the fork's whisper base
  prompt), `14ae9c6b` (fork streams and only warns on `length`; native
  Anthropic format needs a settings migration), `3985508a`/`9e57a0d7` (fork VAD
  and file chunking), and `a42131d2` (handy-recorder). Skipped ONNX removal
  `cfcb6507`/`5197faf0`, covered `57324065`/`53db4cb6`, and Linux-only `48a3d8e9`.

Audit note (2026-10-09):
- Reviewed the complete 16-commit linear corridor after `29bd2c0d` through
  `f6b3f829` (`docs: keep translation contribution guidance aligned with supported
  locales (#2235)`); there are no merges. The safe review cursor is now `f6b3f829`.
- Adapted seven items: separate Chinese recognition/script
  selection (`0bb0428e`), refresh custom sounds (`345caa8f`), the native runtime
  update (`ffbc9504`), legacy portable-cache discovery (`a94b403e`), native worker
  isolation (`c8262ab3`), and the final combined loading-feedback behavior
  (`20a6685e`, `417dc6ac`), grouped under
  `feat(transcription): isolate native engine and adapt upstream updates`.
  Soniox authentication and dev-launch confirmation have separate commits.
- Pinned all five native dependency declarations to exact `0.3.1` with serde,
  including `0.3.0` improvements and the worker's CPU-only backend allowlist.
  Regenerated the fork lock locally. Kept the fork's model metadata, explicit CLI
  device selection, native stream callbacks/latency settings, file chunking,
  ONNX paths, x64 dynamic runtime staging, and ARM64 static CPU configuration.
- Native backend initialization, device enumeration, loading, inference and
  streaming now run in hidden child processes; cancellation and model ownership
  prevent a late engine return or unload from displacing newer work. Retained
  remote-provider startup deferral and background Local prewarm.
- Chinese settings preserve legacy profile/snapshot intent and use output-language
  evidence before custom-word correction. Soniox async language metadata permits
  conversion only for a verified single-language output; mixed output stays intact.
  Loading feedback follows the recording's captured provider/model, including
  recovered previews and retries. Legacy caches are lookup-only.
- `b38987a9` is already covered by the fork's cancel-shortcut ownership logic.
  Skipped eight contribution-policy, version, NSIS-only and Linux-documentation
  commits. Separately migrated all four Soniox WebSocket connections to sensitive
  Bearer headers and removed credentials from their start payloads.
- Verification passed: 50 targeted Rust tests, 207 frontend tests, TypeScript,
  and 16 fixture-only launcher checks. The 16 worker integration tests remain
  explicitly ignored pending real worker/model/audio/GPU fixtures. User manual
  checks confirmed repeated dictation, cancel/retry, and remote STT continuing
  after local-model unload. Pre-existing unrelated edits remain outside this
  intake, and older history rows were retained. No push was performed.

Audit note (2026-09-30):
- Refreshed `upstream/main` and reviewed the complete six-commit linear corridor
  after `8f9cf53c` through `29bd2c0d`; there are no merges. The safe review
  cursor is now `29bd2c0d`.
- Integrated five items on 2026-10-01 as `fix: adapt upstream
  text, recording, and startup fixes`: preserve English Ha names (`8ef8dd43`),
  restore sentence capitals after filler removal (`eb49dc02`), pin transcribe.cpp
  to exact `0.2.4` (`2d526b15`), reject invalid/unavailable local recording
  selections (`eea1f5f4`), and report compute devices from Local background
  prewarm instead of backend initialization (`29bd2c0d`).
- Retained opt-in/language-safe/custom filler filtering, independent
  decapitalization, profile-resolved settings, download-on-use catalog models,
  loaded matching models, remote-provider deferral, initialization error caching,
  CLI device behavior, x64 dynamic backends, and ARM64 static CPU packaging.
- `f5c27e69` is already covered on Windows by the fork's parser-based Tauri
  validation, engine-switch clearing, and registration compatibility checks.
- Reviewed official `0.2.4` crate sources: Rust wrapper source, sys bindings,
  sys build script, and top-level CMake configuration are unchanged; native ggml
  moves to `0.25.3`. Cargo.lock was regenerated locally and changes only the two
  transcribe-cpp package versions/checksums. Added text regressions; user chose
  to handle builds/tests. No app console is attached, so compilation is unverified.
- Existing and concurrent unrelated work remains outside this intake. Older
  table entries were retained because automatic approval review rejected trimming
  them as a loss of project history.

Audit note (2026-09-25):
- Reviewed the complete six-commit corridor after `05e0aedd` through upstream
  HEAD `8f9cf53c`; there are no merge commits. The safe review cursor is now
  `8f9cf53c`.
- Adapted `dc5bdc9d` for operation-owned local recording cleanup when the user
  selects immediate model unloading, `a6eed754` for unknown reset binding IDs,
  `496a80cc` for copy-success feedback with the fork's 14 translations, and
  `141f981d` for parser-compatible captured key names with readable labels.
- Rejected `7c31572d` because AivoRelay remembers each settings section's own
  scroll position instead of resetting every section to the top. Skipped
  Linux/Omarchy README-only `8f9cf53c`.

Audit note (2026-09-18):
- Refreshed `upstream/main` and reviewed the complete linear corridor after
  `ba10ce19` through upstream HEAD `05e0aedd` (5 commits); the safe review
  cursor is now `05e0aedd`. There are no merge commits in this corridor.
- Skipped everything: three README-only edits (`53c55d70`, `53766a27`,
  `055c7a5e`), the Canty Digital sponsor addition (`69175114`), and the
  upstream `0.9.7` release bump (`05e0aedd`). Nothing was integrated.

Audit note (2026-09-15):
- Reviewed the complete linear corridor after `bc7facea` through upstream HEAD
  `ba10ce19` (14 commits); the safe review cursor is now `ba10ce19`. There are
  no merge commits in this corridor.
- Integrated six items in one `main` commit, `4d1ce0bb` (`fix: stabilize
  audio, model, and overlay behavior`): the `w-screen` -> `w-full` onboarding
  overflow fix from `1cd92662`; Windows text-scaling support for the overlay
  from `e29520d6`, adapted to the fork's dynamic frame/error layouts, manual
  and automatic placement, native `SetWindowPos`, and mixed-DPI coordinates;
  the real-time-safe `rtrb` capture transport from `d54c88eb`, retaining
  loopback capture, `Flush`, input boost, noise suppression, boundary/tail
  delivery, and worker recovery; missing-model-file recovery from `e4ae0d44`
  with stale-path reconciliation, terminal `loading_failed`, and idempotent
  deletion; the Windows `VK_LOADER_LAYERS_DISABLE=~implicit~` default from
  `2c5c7601`, with a pre-set value preserved and an
  `AIVORELAY_KEEP_VULKAN_IMPLICIT_LAYERS` opt-out; and the transcribe.cpp
  `0.2.3` pin from `db1aaac7`. `Cargo.lock` was regenerated locally.
- `bf8756c3` (WebView2 accelerator keys) was already covered by `cb3b916e`
  and `b33879bf`, which harden every production WebView.
- Skipped macOS-only `330b2ddb`, the contributor-only onboarding debug UI
  `988521f8`, upstream-specific clipboard docs `42afd1bf`, upstream CI fix
  `14cfed8a`, Fedora/Ubuntu install notes `ba10ce19`, and the Catalan and
  Indonesian locales (`ed1bfb9b`, `2bdf9ac0`) whose 443 keys overlap only
  8.3% of the fork's English keys and retain Handy branding.

Audit note (2026-09-06):
- Refreshed `Q:\Handy-upstream` and reviewed the complete two-commit corridor
  after `00d25549` through upstream HEAD `bc7facea`; there are no merge commits.
- Skipped macOS-only `fbd4e15f`. Adapted `bc7facea` to AivoRelay's shared Paste
  Method control, allowing delays up to 5000 ms while retaining the existing
  10 ms step and backend timeout handling.

Audit note (2026-08-31):
- Reviewed the complete linear corridor after `c6fa60da` through upstream HEAD
  `00d25549`; the safe review cursor is now `00d25549`. There are no merge
  commits in this corridor.
- Manually adapted `6fa85061` so Norwegian (`no`/`nb`) and Filipino/Tagalog
  (`fil`/`tl`) intent survives model-family switches, OS-language resolution,
  output-language evidence, and profile filtering. Added a fork-aware catalog
  coverage check that retains AivoRelay's explicit model codes and Chinese
  script choices.
- Skipped Nix-only `b0266607` and macOS-only `00d25549`. Manually adapted Auto
  push-to-talk from `c62a5fcd` as an opt-in, fixed-threshold option hidden per
  profile; it applies only to keyboard shortcuts and leaves external profile
  calls and the Voice Activation Button unchanged.

Audit note (2026-08-27):
- Reviewed the complete linear corridor after `af48dd68` through upstream HEAD
  `c6fa60da`; the safe review cursor is now `c6fa60da`. There are no merge
  commits in this corridor.
- Manually adapted `df216832` with both boundary-block delivery and a bounded
  Rubato delay drain, including 44.1 kHz, unaligned-tail, padding, reset, and
  no-input coverage.
- Manually adapted `20ada47` as a selectable experimental Earshot backend. The
  fork keeps its enhanced 480-sample streaming pipeline and adds a separate
  256-sample VAD framer, duration-based smoothing, and transactional live
  backend replacement with rollback.
- Adapted `258899a` so release logs redact recognized speech by default while
  an independent, confirmed Debug toggle can reveal it. Skipped Linux-only
  `c7a68fe` and `fe5b23c`. Deferred `c6fa60d`: its coordinator cannot be copied
  over the fork's stronger operation ownership; toggle parity needs a small
  fork-native follow-up if selected later.

Audit note (2026-08-24):
- Reviewed the complete linear corridor from `0e503672` through upstream HEAD
  `af48dd68`; the safe review cursor is now `af48dd68`. There are no merge
  commits in this corridor.
- Manually adapted `5ec2276a` so all native tray icon and menu changes use one
  coalescing main-thread writer while retaining AivoRelay's microphone picker,
  local and remote model menus, shortcut guide, and troubleshooting action.
- Updated both updater packages to 2.10.1 from `f6fac42e`, regenerating Bun and
  Cargo locks locally. Skipped `286e66cb` (generated-binding whitespace),
  `8fd66912` (Nix-only), and `af48dd68` (upstream release bump).

Audit note (2026-08-21):
- Reviewed the complete corridor after `99052ee`: `afbf44cd` (`transcribe.cpp
  0.2.0 (#1924)`), the parallel `d55ea7ef` (`drop 'gpu' accelerator selector`),
  and their conflict-resolution merge `0e503672`. The safe review cursor is now
  `0e503672`.
- Manually adapted the merge's final tree as `2e8ce179` (`feat(transcription):
  migrate to transcribe.cpp 0.2`). Both Rust crates are pinned to exact `0.2.0`;
  device selection now persists stable identities, migrates legacy indexes,
  reports requested and bound devices, and treats CLI registry index zero as an
  exact selection.
- Updated the v2 catalog generator to require pinned revisions and SHA-256
  metadata, enabled MOSS and PrimeLine, and kept transcription-less Sortformer
  models hidden. Deferred Multitalker's ambiguous nested bundle entries and
  duplicate quant names. Follow-up intake added Windows x64 dynamic-runtime
  staging/package audits and restored native ARM64's static CPU-only posture.
- Audited all six merge commits reachable from `upstream/main` in 2026. Five
  reproduce their automatic merge trees with no resolution-only behavior;
  `0e503672` is the only substantive merge resolution and is covered above.

Audit note (2026-08-18):
- Refreshed `Q:\Handy-upstream` and reviewed all 11 non-merge commits from
  `549cbde3` through upstream HEAD `99052ee`; the safe review cursor is now
  `99052ee`.
- Manually adapted `9e534a3` so portable builds keep default hf-hub model
  caches under `Data/huggingface` while retaining the fork's explicit local-TTS
  cache locations.
- Manually adapted `2cf157d` so the Custom Words UI accepts normalized
  multi-word phrases while retaining the fork's opt-in n-gram and ampersand
  correction behavior.
- Updated `handy-keys` from 0.3.3 to 0.3.4 for Pause/Break, PrintScreen,
  Context Menu, and additional keypad-key coverage on Windows.
- Manually adapted `c89b7bf` so asynchronous CPAL stream errors trigger a
  rebuild and a missing regular microphone falls back to the system default
  without disturbing clamshell, loopback, auto-switch, input-boost, noise-
  cancellation, or first-sample readiness behavior.
- Skipped optional Turkish translation cleanup, macOS-only input/runtime/docs,
  Bluetooth/macOS documentation, and the Linux/X11 modifier-latch fix.

Audit note (2026-08-17):
- Refreshed `Q:\Handy-upstream`; upstream HEAD is `8758dcc`, but this targeted
  review covers only `549cbde3`. The safe review cursor is now `549cbde3`.
- Manually adapted `549cbde3`: recording startup now waits for the first audio
  chunk before showing reactive levels, playing the start cue, or applying
  recording mute. A generation guard suppresses late readiness after Stop or
  Cancel, and the existing AivoRelay overlay shows a theme-compatible arming
  pulse while hardware is still starting.
- Retained AivoRelay's session ownership, input boost, noise cancellation,
  loopback capture, live-provider routing, custom overlay appearance system,
  and reduced-motion behavior. Skipped upstream's overlay replacement and
  development-only artificial readiness delay.

Audit note (2026-08-13):
- Reviewed the 11 non-merge commits from `db003f38` through `37a26fd6`; the safe
  review cursor is now `37a26fd6`. A later fetch advanced `upstream/main` to
  `549cbde3`, but that newer commit is outside this intake.
- Manually adapted `1bcbfc4c` by enabling reqwest gzip, Brotli, and deflate
  response decoding while retaining the fork's multipart support.
- Manually adapted the correctness portions of `4cd49950` and `80995b53`:
  filler removal now uses the actual requested, constrained, detected, or
  translated output language across local, remote, realtime, segmented, and
  diarized file paths. Retained the fork's opt-in default, custom n-grams, and
  hallucination cleanup policy; skipped upstream's default-on setting/UI,
  translations, and generated bindings.
- Skipped Linux-only input/paste/overlay work, Ubuntu documentation, optional
  translation and typo changes, upstream appearance theming, and macOS-only
  Secure Input/tray behavior.

Audit note (2026-08-08):
- Refreshed `Q:\Handy-upstream`; current upstream HEAD is `db003f38`.
- Safe review cursor for the next `upstream -> main` intake is now `db003f38`.
- Reviewed the full corridor from `76736d5` to `db003f38` (21 non-merge commits).
- Integrated or manually adapted nine Windows/core fixes: capture-worker recovery,
  non-blocking CPAL access and lock-free recording status, explicit non-streaming
  post-processing requests, preserved HTTP error causes, hidden-overlay rendering,
  Windows microphone-permission precedence, multi-channel microphone selection,
  the `js-yaml` security update, and idle always-on audio processing.
- `09aaf4d3` was already covered by the fork's authoritative final-text handling.
  `b1b2d9f9` targets an upstream paste subsystem absent from this fork, and
  `6d3239e0` targets an absent What's New screen. Skipped Linux/Nix/AppImage,
  upstream housekeeping/release commits, and the optional model-filter UX.

Audit note (2026-08-01):
- Refreshed `Q:\Handy-upstream`; current upstream HEAD is `76736d5`.
- Safe review cursor for the next `upstream -> main` intake is now `76736d5`.
- Reviewed the full corridor from `8a362e9` to `76736d5` (21 non-merge commits).
- Manually adapted `292db647` as `55176cae` (pinned catalog revisions,
  mirror metadata, SHA-256 verification, resumable/stall-aware downloads) and
  `16e5d48e` as `310c8619` (suspend all active bindings during shortcut
  capture).
- `70327582` and `76b44d83` are included in `6dfe700b`; `148e5492` is already
  covered independently. Skipped macOS-only `d001fcd9`, `0902937b`, and
  `f602ef4f` because AIVORelay does not ship macOS. Deferred `a70ac84f` and
  `cf49ab35` for workflow/platform-specific follow-up.

Audit note (2026-07-22):
- Current fetched `upstream/main` head checked locally: `8a362e9`.
- Safe review cursor for the next `upstream -> main` intake: `8a362e9`.
- The table below logs integrated upstream commits only; the review cursor may be newer because it also accounts for explicitly skipped commits.
- Reviewed corridor from `dad37baa` to `0a59e1f3`: manually adapted `0a59e1f3` (custom words with ampersands); skipped `45e3eed8` (Italian locale plus formatting-only Rust diff) and `cdb46339` (does not fit the fork preview-output architecture).
- Reviewed corridor from `0a59e1f3` to `bf258d10`: manually adapted `a201be91` (Handy Keys 0.3.0), `e2c72a25` (mic-level IPC throttling), `87c45f81` (transcribe.cpp 0.1.2), and the remaining tray package portions from `2dd35bbb`/`bf258d10`; already covered `eb9301e0` (resampler reset), `a6df7428` (poisoned-mutex recovery), `5464bfaa` (tray-state tracking), and `f79a907f` (fork session-generation/stale-result cancellation); treated `cd040d93` as superseded by the fork's backup/reset/user-notice recovery policy; skipped `66e57ca8` (Linux packaging), `485f4ade` (macOS build fallback), `58760b22` (optional translation), `11c2bb1e` (not needed with fork settings contract), `07637ea9` (logging-only), and `f0f7e7ff` (optional split paste-delay UX).
- Reviewed corridor from `bf258d10` to `38825767`: adapted `8c46721a` (Moonshine language descriptions) and `38825767` (onboarding download cancellation); already covered `1fd3f912` by the fork's global root Toaster; skipped `438582fc` (X11-only), `15816898` (upstream build documentation), `d1bc82a0` (merge commit), `d929a946` (appearance selector not needed for the fork's fixed dark UI), and `1c4f21ac` (release bump).
- Pre-adapted open upstream PRs on 2026-07-12: `#1645` (`3ddf255c`, Windows mixed-DPI monitor selection) into the fork's native overlay geometry path and `#1662` (`bb3fdda3`, active-model reselection guard) into the fork's compact model dropdown. Re-review both PRs after upstream merges in case their final patches change.
- Pre-adapted open upstream PR on 2026-07-22: `#1740` (`e9934a6e`, persistent audio-feedback stream with bounded playback waits) while retaining the fork's independent result-ready cue. Re-review after merge in case the final patch changes.
- Pre-adapted open upstream PR on 2026-07-22: `#1753` (`931ac27d`, direct portable-update installer link) using AivoRelay's signed x64 MSI asset naming and existing portable `Data` contract. Re-review after merge in case the final patch changes.
- Explicitly skipped `fc465b49` (default LLM prompt injection defense) by product decision; no code port was made.
- Re-triaged corridor up to `fdc8cb71`: taken/logged `84d88f91`, `30b57c42`, `b123c1e`, `4609db7f`, `d1d33932`, `557d274d`, `17277cf6`, `58cda3f3`, `e35f0a71`, `cb32d35b`; already covered `095f4ac4`; skipped `fdc8cb71`, `c1697b2a`, `39e855de`, `743d8a54`, `8836d455`, `1a95c9c4`, `cd3ec3ab`, `c5ec92b3`, `e3c9f581`, `075a5887`, `012e0666`, `d33535cf`; treated `a3015026` as separate research / split adaptation, not a normal intake row.
- Re-triaged corridor from `fdc8cb71` to `564fbc84`: already covered `966ff997` by `cfb7a916`; skipped `f26fe0dc`, `0392b7b6`, `11311bee`, `564fbc84`.
- Re-triaged corridor from `564fbc84` to `af6ec6c9`: already covered `aee682f6` by `d225e59f`; skipped `a4d671a6`, `c1e11faa`, `af6ec6c9`.
- Reviewed corridor from `af6ec6c9` to `a385371c`: skipped `4b7bb4e5` (comment-only audio log clarification), `8346bc2d` (macOS/Nix build fix), `085cd530` (release bump), `a385371c` (Nix packaging refactor).
- Reviewed corridor from `a385371c` to `10a4c31b`: took `10a4c31b`; skipped `1d042f3e` (upstream agent docs), `e3206aa5` (Nix-only refactor), `933a5250` (Linux-only README workaround).
- Reviewed corridor from `10a4c31b` to `bc6a41e4`: took `dd6cc676`, `cfab1dda`, `bc6a41e4`; skipped `7901ef71` (Intel Mac build docs, missing fork `BUILD.md`).
- Reviewed corridor from `bc6a41e4` to `9b0d8a11`: took `c8eb33bc`; manually adapted `31d8fc24`, `bff4db7e`, `dc01346d`, `9b0d8a11`; already covered `a92a4d5e` by fork recording-overlay cache; skipped `e526733f` (debug log viewer feature), `8f722668` (upstream branding docs).
- Reviewed corridor from `9b0d8a11` to `dad37baa`: manually adapted `dad37baa` (GigaAM v3 catalog description).
- Reviewed corridor from `38825767` to `ea10f74`: took `c912c6b` (`transcribe-cpp` 0.1.3 discrete-GPU priority and Windows build-path hardening); skipped `ea10f74` (release bump).
- Reviewed corridor from `68af495` to `8a362e9`: manually adapted `e8c73ba` (catalog and generator) and `8a362e9` (restore the user's prior system mute state); already covered `e1152d8` by the fork's native mixed-DPI overlay placement and `3ed2b21` by the fork's all-format clipboard restoration; skipped `17d6c76` (release bump), `cdf5028` (upstream sidebar refactor), `b462aa3` (optional tray-click behavior), and `f4e3587` (optional translation).

Rules:
- Keep newest entries first.
- Keep only last 10 entries.
- On new entry #11, remove the oldest row.
- Keep issue notes very short.

| Merge Date | Upstream Date | Upstream SHA | Upstream Message | Main Message | Issues |
| --- | --- | --- | --- | --- | --- |
| 2026-10-27 | 2026-10-25 | `73c09585` | feat: transcribe files into history (#2315) | feat(files): save completed transcripts to history | fork file/batch workflow; explicit History copy; untested this session |
| 2026-10-27 | 2026-10-25 | `0e5e9ca9` | new onboarding (#2303) | feat(onboarding): add optional dictation practice | multiple fork adaptations; newest checks deferred |
| 2026-10-23 | 2026-10-21 | `5a9451e7` | fix: stop blocking the main thread during paste (#2302) | App windows no longer freeze while a paste runs; all output keeps one order | one ordered output worker; follow-up `dcc2f197`; macOS/Linux unverified |
| 2026-10-21 | 2026-10-20 | `93c9ee05` | catalog from @handy-computer/models package (#2299) | Use the shared model catalog; find, list and fully delete cached models | 5 commits; unshared blobs freed; legacy cache read-only |
| 2026-10-16 | 2026-10-12 | `7b2a28a3` | fix: don't re-emit hangover frames in VAD pre-roll | Stop repeating a moment of audio when speech resumes right after a pause | emitted flag only; regression test |
| 2026-10-16 | 2026-10-12 | `1b011a19` | transcribe 0.4.0 (#2265) | Update the local speech engine to transcribe-cpp 0.4.0 | exact pins; fallible capabilities; lock regenerated |
| 2026-10-09 | 2026-10-07 | `417dc6ac` | fix: show model loading in the Live preview when the load is slow | feat(transcription): isolate native engine and adapt upstream updates | captured session/model; elapsed-time retry and preview hydration |
| 2026-10-09 | 2026-10-07 | `20a6685e` | fix: show that the model is loading instead of a stuck "Transcribing..." (#2227) | feat(transcription): isolate native engine and adapt upstream updates | combined final behavior; 14 translated labels |
| 2026-10-09 | 2026-10-07 | `c8262ab3` | isolate transcribe.cpp backend in own worker (#2208) | feat(transcription): isolate native engine and adapt upstream updates | fork facade, CPU recovery, generation-safe cancellation/unload |
| 2026-10-09 | 2026-10-05 | `a94b403e` | fix(portable): retain access to legacy model cache (#2116) | feat(transcription): isolate native engine and adapt upstream updates | active cache priority; legacy reads only |
| 2026-10-09 | 2026-10-03 | `ffbc9504` | transcribe 0.3.0 (#2203) | feat(transcription): isolate native engine and adapt upstream updates | exact final 0.3.1/serde; local lock; targeted tests passed |
| 2026-10-09 | 2026-10-03 | `345caa8f` | fix: refresh custom sounds when opening sound selector (#1941) | feat(transcription): isolate native engine and adapt upstream updates | existing dropdown refresh API retained |
| 2026-10-09 | 2026-10-03 | `0bb0428e` | add chinese script selector + simplify internals (#2186) | feat(transcription): isolate native engine and adapt upstream updates | profile/snapshot migration; conversion before custom words |
| 2026-10-01 | 2026-09-28 | `29bd2c0d` | fix: list compute devices off the startup path (#2160) | fix: adapt upstream text, recording, and startup fixes | Local background reporting; cached init and remote deferral retained |
| 2026-10-01 | 2026-09-27 | `eea1f5f4` | fix: don't start recording when no model can transcribe it (#2161) | fix: adapt upstream text, recording, and startup fixes | rejects empty/unknown/missing custom selections; catalog download-on-use retained |
| 2026-10-01 | 2026-09-27 | `eb49dc02` | fix: keep the sentence capital after removing a leading filler (#2157) | fix: adapt upstream text, recording, and startup fixes | language-safe/custom filler adaptation with text regressions |
| 2026-10-01 | 2026-09-28 | `2d526b15` | bump to transcribe-cpp-0.2.4 (#2147) | fix: adapt upstream text, recording, and startup fixes | exact pins; lock regenerated locally; native build/runtime unverified |
| 2026-10-01 | 2026-09-27 | `8ef8dd43` | fix: stop removing "Ha" as an English filler word (#2156) | fix: adapt upstream text, recording, and startup fixes | removed built-in ha only; custom overrides retained |
| 2026-09-25 | 2026-09-19 | `dc5bdc9d` | fix: unload model after recordings with no audio (#2106) | fix: adapt upstream recording, shortcut, and history fixes | local-only operation guard; immediate setting only; no wait for in-flight model loads |
| 2026-09-25 | 2026-09-19 | `a6eed754` | fix(shortcut): reject unknown reset binding IDs (#2033) | fix: adapt upstream recording, shortcut, and history fixes | preserved fork binding mutation flow; unknown ID now returns an error |
| 2026-09-25 | 2026-09-19 | `496a80cc` | fix(history): show copy success only after clipboard write (#2011) | fix: adapt upstream recording, shortcut, and history fixes | awaited clipboard result; translated error across fork locales |
| 2026-09-25 | 2026-09-19 | `141f981d` | fix: emit parseable names for compound shortcut keys (#1862) | fix: adapt upstream recording, shortcut, and history fixes | retained fork multi-engine routing and friendly display labels |
| 2026-09-06 | 2026-09-05 | `bc7facea` | 5000ms paste delay | feat(settings): allow longer paste delays | adapted to fork Paste Method control; backend already accepts and budgets the longer delay |
| 2026-09-01 | 2026-08-30 | `c62a5fcd` | auto push to talk mode (#1971) | feat(shortcuts): add per-profile automatic tap or hold | manual fixed-300ms adaptation; hidden and off by default; external invocation unchanged |
| 2026-08-31 | 2026-08-30 | `6fa85061` | fix 'no' not showing up + add ci so shouldnt happen again (#2001) | fix(language): preserve intent across model code aliases | manual runtime/UI adaptation; fork-aware catalog coverage guard added |
| 2026-08-27 | 2026-08-25 | `df216832` | stop losing tail audio when a recording ends (#1958) | feat(audio): add Earshot and preserve recording output | manual boundary/resampler adaptation; bounded drain and fork framing retained |
| 2026-08-27 | 2026-08-25 | `20ada47` | experimental earshot vad implementation (#1967) | feat(audio): add Earshot and preserve recording output | manual selectable backend; separate 256-sample VAD stage and transactional runtime swap |

Entry template:

`| YYYY-MM-DD | YYYY-MM-DD | 'upstream_sha' | upstream message | main commit message | short issue note |`


## Requested external-script stdout mode

The existing External Script paste method now has an opt-in, globally shared
`external_script_capture_stdout` setting, default off. Input remains argv[1].
When enabled, the app captures UTF-8 stdout and inserts it via direct typing;
the script must not insert text itself. One trailing shell-print newline is
removed. Empty success inserts nothing and skips auto-submit. Nonzero exit,
invalid UTF-8, output over 8 MiB and the shared 30-second deadline return errors
through the existing output error path. Cancellation kills the Unix process
group and prevents insertion. Capture drains stdout concurrently and applies
the deadline even when a descendant inherits stdout after its parent exits.
The old noncapturing script path is unchanged. The existing Linux-only UI
availability is retained. This adapts the requested useful part of upstream
033c627c — Add transcription hook (#930); it does not add the upstream implicit
hooks/transcription path or stdin protocol. No History or file-conversion
content is rewritten.

Five Unix process tests were added but not run. No build, typecheck, formatter,
app startup or push was performed. The source was committed locally. Generated
bindings are untouched;
the frontend uses the existing direct-invoke/settings-extension pattern until
the user's next debug app run regenerates bindings.

## 2026-11-03 consolidation commit map

- `f8f33d16` — docs(linux): document Ubuntu input permissions and CLI shortcuts
- `553ac4cb` — perf(llm): reuse HTTP connections across provider requests
- `4f162e75` — fix(input): preserve IME confirmation and Escape focus
- `f56f10d6` — fix(a11y): label playback and reset controls
- `3a2cb337` — fix(shortcuts): report Handy Keys startup failures on Windows
- `a74fc8c0` — fix(linux): select overlay renderer by WebKitGTK version
- `a2afd43c` — feat(output): insert captured stdout from external paste scripts
- `4dc8b223` — feat(notices): retain active failures in the footer and tray

The blank post-processing answer safeguard is included with the notice lifecycle
commit. Builds and tests remain user-driven and were not run.
