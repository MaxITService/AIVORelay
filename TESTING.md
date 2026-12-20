# Testing

Windows backend tests in this fork must be runnable through the checked-in harness before new tests are kept in the tree.

## Requirements

- Minimum free disk space for tests: `50 GB`.
- No other build may use the same Cargo target directory. Unrelated processes and a dev build in a different target directory can keep running.
- Visual Studio 2022 C++ build tools, LLVM/clang, and Rust must be installed.

## Primary Commands

- Run all backend tests:
  `pwsh -NoProfile -File .\test-local.ps1`
- Run library unit tests only:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly`
- List available library test names:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -List`
- Run one exact unit test:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'plus_overlay_state::tests::test_categorize_auth' -Exact`
- Run a module-focused subset:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'language_resolver::tests::'`

## Package Scripts

- Run all backend tests:
  `bun run test:backend`
- Run library unit tests:
  `bun run test:backend:lib`
- List library unit tests:
  `bun run test:backend:list`

## Harness Notes

- `-LibOnly` can run while AivoRelay is open. Non-ignored library tests use injected state/transports, unique temporary files, and ephemeral loopback ports; they must not use microphone capture, the real clipboard, global shortcuts, or the user's settings, history, credentials, or model cache. Real hardware/model/service smoke tests remain explicitly ignored and require separate resource checks.
- `-List` and `-NoRun` also work while AivoRelay is open. Unrestricted runs retain the app-process guard. Keep build-process checks enabled; `-SkipChecks` is not needed for isolated unit tests.
- `test-local.ps1` imports the same MSVC environment setup used for local builds.
- The harness configures `BINDGEN_EXTRA_CLANG_ARGS_x86_64_pc_windows_msvc` and `LIBCLANG_PATH` for native Cargo dependencies under `cargo test`.
- The harness uses a short `CARGO_TARGET_DIR` to reduce Windows path-length pain.
- By policy, every new test batch must be documented in this file immediately after it is added.

## ElevenLabs Scribe

The isolated library tests in `managers::elevenlabs_realtime::tests` exercise
canonical HTTPS/WSS endpoints, secret redaction, framing, ordered manual commits
for more than 90 seconds of synthetic PCM, preservation of repeated phrases,
stop during an in-flight commit, delayed diarization, cancellation, queue overflow,
empty recordings, and bounded missing-acknowledgement/provider-error handling.
The transport-replacement tests also cover Clear invalidating queued callbacks under
the same recording ID, refusing restart after Stop or successor preparation, and
rejecting stale preview/speaker events. A blocked output-worker test lets chunk
callers time out before releasing the queue: both chunks must precede the final
safety-buffer flush, while cancellation preserves the next Decapitalize trigger.
Normal finish keeps the transport lease valid for committed final words.
No test opens a real WebSocket, reads credentials, uses audio hardware, or pastes text.

`elevenlabs_language::tests`, the Scribe cases in `managers::remote_stt::tests`,
`actions::transcription_post_process_tests`, and the Live Monitor/History tests
cover language aliases, prerecorded subtitle mapping, provider/profile routing,
speaker merges, and replay accounting. Frontend coverage runs with
`bun run test:frontend`; it includes frontend/backend language-catalog parity,
model capabilities, profile selection, prompts and output-route behavior.

Live API smoke checks are separate: verify a short utterance, a recording longer
than 90 seconds, stopping mid-phrase, cancellation, and Live Monitor diarization
using an ElevenLabs STT key. Unit tests do not establish server behavior for very
short or silent manual commits, billing, or loopback-source idle disconnects.

### Local preview flush and capture stop

`audio_toolkit::audio::recorder::tests::dropped_flush_reply_restores_samples_before_overlap_and_new_audio`,
`audio_toolkit::audio::recorder::preroll::tests::cold_press_stays_private_until_start_then_reaches_live_and_local_once`,
`audio_toolkit::audio::recorder::preroll::tests::warm_press_excludes_backlog_and_transfers_once_across_wrap`,
`audio_toolkit::audio::recorder::preroll::tests::tap_cancel_and_competing_starts_discard_only_their_own_audio`,
`actions::local_preview_text_tests::local_flush_recovery_audio_arriving_after_stop_is_not_lost`,
`actions::local_preview_text_tests::failed_local_flush_audio_is_retained_once_for_its_recording`,
`actions::local_preview_text_tests::recovered_flush_audio_precedes_the_unflushed_stop_tail`,
`actions::local_preview_text_tests::shared_key_preroll_failed_in_flight_flush_is_recovered_once_and_next_capture_is_clean`,
`actions::local_preview_text_tests::local_preview_stop_capture_failure_is_propagated`, and
`managers::audio::mic_retention_tests::stop_capture_failure_stays_distinct_from_an_empty_capture`
cover failed/timed-out local flush recovery, including recovery audio retained after
capture stops but before an in-flight flush replies, operation ownership, sample order,
and explicit stop errors versus a successful empty capture. The shared-key test drives
the real consumer with complete 30 ms frames and waits for both pre-roll frames to reach
the stream callback before flushing. These tests use in-memory state and do not open
audio hardware or access user History.

### Speech MP3 replay and decapitalization

The `text_replacement_decapitalize::tests::shared_live_chunk_pipeline_`
tests exercise the shared Gemini/ElevenLabs output processor: empty and non-letter
chunks, repeated interim previews, one-shot Cyrillic decapitalization, rearming
across several Latin/Cyrillic chunks in one recording, and a safety-buffered tail
flushed exactly once. Repeated edit-key presses refresh one trigger; they do not
queue changes for several future chunks. Pure state tests cover exact expiry
boundaries. These tests use no service or desktop resources.

`managers::stt_paid_tests::stt_paid_mp3_live_chunks` is a separate, ignored paid
test. Decode an explicitly chosen 30–90 second speech MP3 into a local 16 kHz
mono PCM16 WAV. Set `AIVORELAY_STT_REPLAY_WAV` to its absolute path and
`AIVORELAY_STT_REPLAY_EXPECTED` to an independent UTF-8 transcript of the speech
(at least 20 words). Run only that test with
`-LibOnly -Exact -Filter @('managers::stt_paid_tests::stt_paid_mp3_live_chunks', '--ignored', '--nocapture')`.

The test reads saved provider STT keys without changing settings.
`AIVORELAY_STT_REPLAY_PROVIDERS` accepts comma-separated `elevenlabs`, `vercel`,
and `google` routes; the default is `elevenlabs,vercel`. Audio is paced in real time; the default frame duration is
30 ms, optionally overridden by `AIVORELAY_STT_REPLAY_FRAME_MS` (10–200 ms).
`AIVORELAY_STT_REPLAY_MODE` selects `smart` or `verbatim` for Gemini without
changing the saved mode. `AIVORELAY_STT_REPLAY_LANGUAGE` optionally supplies an
exact Gemini locale such as `en-US` for live replay; otherwise automatic language
detection is used. Optional `AIVORELAY_STT_REPLAY_TRACE=1` prints selected
transcript fields, raw Google speech-boundary events and the successfully sent
PCM byte/sample totals in test builds only.

For a separate prerecorded control, run only the ignored
`managers::stt_paid_tests::stt_paid_mp3_gemini_file` test with the same WAV and
reference variables. It makes one Vercel Gemini file-transcription request and
checks the same ordered speech coverage; it does not run live streaming or
keyboard checks. Use this to distinguish poor recognition of the source audio
from loss specific to a live transport.

The test records actual chunk arrival times, requires incremental output,
compares concatenated chunks with final text, and requires at least 85% ordered
word recall against the independent reference. Repeated words count separately;
chunk/final agreement alone cannot conceal missing speech. It also checks
multiple independently rearmed decapitalization triggers during one real stream. This is an audio transport
replay, not a physical microphone or end-to-end keyboard test: it does not
capture microphone audio, write History, paste text, or register shortcuts.
Source speech, references, and logs belong under `.AGENTS/.untracked/`; never
commit credentials or private recordings.

## Streamed LLM Output

The `actions::transcription_post_process_tests::streamed_history_` tests cover
reusing streamed LLM replacements for History and final output, a rule spanning
already inserted text, and an answer removed entirely by a replacement. Together
with `llm_live_output::tests::`, they exercise the output pipeline without network
requests or clipboard access. Run both filters in one harness invocation:

```powershell
.\test-local.ps1 -LibOnly -Filter @(
    'actions::transcription_post_process_tests::'
    'llm_live_output::tests::'
)
```

## Windows TTS Focused Tests

The `managers::windows_tts::tests` library subset covers installed-voice
catalog normalization and stable-ID selection, permanent/transient error
classification, WinRT cancellation signaling, strict WAV validation,
mono/stereo downmixing, normalized-duration bounds, common/coprime sample-rate
conversion at exact ratio-chunk boundaries, bounded resampler draining, and
pre-decode cancellation. A Windows-only regression test also queries the
installed-voice catalog twice on one reused thread so WinRT apartment teardown
cannot invalidate the second `SpeechSynthesizer::DefaultVoice()` call.

Run it with:

`pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'managers::windows_tts::tests'`

## Playwright + Tauri

- Working Playwright/Tauri instructions live in [[PLAYWRIGHT_TAURI_CONNECTION]].
- Checked-in launcher for agents or no-profile shells:
  `pwsh -NoProfile -File .\scripts\start-playwright-tauri-dev.ps1`
- After launch, verify CDP with:
  `Invoke-WebRequest -UseBasicParsing http://127.0.0.1:9333/json/version | Select-Object -ExpandProperty Content`
- Verify the main Tauri window through Playwright with `Test-AivoRelayPlaywright`
  from a second profile-enabled shell, or with
  `python .\scripts\check-playwright-tauri.py` from any shell.
- Exercise both TTS voice-gallery pages with `Test-AivoRelayTtsGallery`, or with
  `python .\scripts\check-playwright-tts-gallery.py` from any shell. The E2E
  scenario restores the original TTS settings after testing Apply.

## Documented Backend Test Areas

Update this section every time new tests are added.

### STT Benchmark section and History import (2026-11-23)

- `commands::benchmark::tests` covers audio preprocessing, settings snapshots without secrets, clip storage and History imports, ordered batch progress and results, and cancellation between steps. A shared provider cancellation records a step error instead of stopping the batch.
- `src/stores/benchmarkStore.test.ts` covers clip state and History imports, streamed and delayed results, navigation during a sweep, choosing the next target, restoring an active batch after a reload, and waiting for cancellation before allowing another run.
- `src/components/settings/benchmark/transcriptComparison.test.ts` covers reference alignment, including unrelated and empty transcripts and the limit on alignment work.
- `managers::history_replay::tests` verifies real-time audio pacing for live providers and cancellation during finalization. `generated_typescript_tests` checks that generated IPC channel types resolve to the Tauri import.
- `src/components/settings/history/historyExport.test.ts` covers the History JSON export (final text only, failed entries skipped, cursor pagination across all pages).
- Run in PowerShell with `.\test-local.ps1 -LibOnly -Filter 'commands::benchmark::tests','managers::history_replay::tests','generated_typescript_tests'`, `bun test ./src/stores/benchmarkStore.test.ts ./src/components/settings/benchmark/ ./src/components/settings/history/`, and `bun run typecheck`.

### Optional elevated-window clipboard fallback (2026-11-14)

- `clipboard::tests::elevated_fallback_` uses injected window detection and clipboard writes. It checks the disabled path never queries the foreground window or overwrites saved formats, ordinary/non-clipboard output stays unchanged, complete-text copying follows the history policy for every restore mode, and failed copies never claim success.
- `settings::tests::elevated_clipboard_fallback_is_independent_per_profile_and_captured` checks the opt-in default, independent profiles, and recording/serialization snapshots.
- Run with `.\test-local.ps1 -LibOnly -Filter 'elevated_fallback_','elevated_clipboard_fallback_'`. These tests never access the real clipboard or an administrator window.

### Reson8 Rumble-2 language adaptation (2026-11-14)

- `reson8_language::tests` covers the authoritative 56-code Rumble-2 catalog, frontend/backend catalog parity, provider-code aliases (`no` → `nb`, `tl` → `fil`, `jw` → `jv`), case/region and Chinese script normalization, unsupported-language omission, duplicate hints, and comma-list joining.
- `managers::remote_stt::tests::reson8_prerecorded_request_` verifies the prerecorded request wrapper applies those rules (including unsupported Hebrew) and never sends `auto`.
- Frontend `src/lib/constants/reson8Languages.test.ts` and `src/lib/sttLanguageOptions.test.ts` cover catalog identity matching and provider/model-scoped profile choices, including unrelated presets retaining their normal list.
- Run the backend batch while AivoRelay is open with `.\test-local.ps1 -LibOnly -Filter 'reson8_language::tests','managers::remote_stt::tests::reson8_prerecorded_request_','tray_language::tests::provider_scope_matches_rumble_2_and_keeps_soniox_behavior'`.
- Run the frontend checks with `bun test ./src/lib/constants/reson8Languages.test.ts ./src/lib/sttLanguageOptions.test.ts`.

### Reson8 finalized-chunk transport (2026-11-14)

- `managers::reson8_realtime::tests` exercises request construction, finalized-only parsing, chunk boundaries, audio drain/flush confirmation, early peer closure, overflow abort, and credential redaction using in-memory transports.
- The overflow test keeps the peer connected and bounds completion with a timeout, so an unrelated EOF cannot race the expected error. It also checks socket closure and that no audio was sent after abort.
- The flush-handshake test releases the mock confirmation only after the client sends its request, avoiding impossible early acknowledgements and scheduler-dependent failures. A timeout catches stalled finalization.
- Run while AivoRelay is open with `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'managers::reson8_realtime::tests'`.

### Profile output window guard and insertion feedback (2026-10-11)

- `clipboard::tests::output_target_guard_` uses injected window handles to cover unchanged, changed, missing, and disabled window checks, including interruption during the paste delay. These tests do not use the real clipboard or move desktop focus.
- `clipboard::tests::delivered_paste_keeps_success_when_clipboard_cleanup_fails` and related cleanup tests use injected delivery and cleanup results to cover successful insertion with failed clipboard restoration or final history write, original insertion failures, partial streaming output, and cancellation. They do not use the real clipboard.
- `actions::dictation_paste_feedback_tests::` covers one failure notification for an unsuccessful final insertion or streaming failure, silent user cancellation and empty output, and successful delivery even if cancellation happens afterward.
- `settings::tests::active_window_check_` covers the enabled legacy default, per-profile inheritance and explicit overrides, serialization, and the recording's captured setting.
- Run the focused batch through the existing harness:

```powershell
.\test-local.ps1 -LibOnly -Filter @(
    'clipboard::tests::output_target_guard_'
    'clipboard::tests::delivered_paste_keeps_success_when_clipboard_cleanup_fails'
    'clipboard::tests::failed_paste_keeps_its_delivery_error_when_clipboard_cleanup_fails'
    'clipboard::tests::cancelled_paste_stays_cancelled_when_clipboard_cleanup_fails'
    'clipboard::tests::failed_or_partial_streaming_delivery_stays_failed_after_cleanup_error'
    'clipboard::tests::completed_streaming_delivery_stays_successful_after_cleanup_error'
    'actions::dictation_paste_feedback_tests::'
    'settings::tests::active_window_check_'
)
```

### Recording overlay presets (2026-10-01)

- `shortcut::recording_overlay_user_preset_tests` covers saving a complete
  appearance snapshot under a trimmed name, updating a same-name preset in
  place, unique ids within one millisecond, rejecting empty, long, or multi-line
  names and a full list, and the settings JSON round trip. Presets saved before
  the status icon frame setting existed load with the Auto frame, and presets
  saved before the invisible cancel button existed keep the button visible.
- `src/overlay/recordingOverlayStyleConfig.test.ts` also covers built-in
  presets: every preset value survives normalization, unset fields return to
  defaults, the user's width, cancel button, icon colors, and decapitalize
  indicator are kept, and preset ids are unique. It checks that version 4 style
  codes round-trip, version 2 codes without the icon frame import with Auto,
  version 3 codes without the invisible cancel flag keep the button visible, and
  Auto picks the capsule, the bare icon, or a 3D frame (orb on Clay, tile on
  Keycap) by material.

Run with:

```powershell
.\test-local.ps1 -LibOnly -Filter @('shortcut::recording_overlay_user_preset_tests')
bun test ./src/overlay/recordingOverlayStyleConfig.test.ts
```

### Frontend audio loading and capture-region recovery (2026-09-30)

- `src/lib/utils/ttsPlaybackEffects.test.ts` covers HTTP errors, rejected
  network requests, oversized audio rejected before body loading/decoding,
  and cancellation while decoding is pending. Requests are mocked and
  cancellation uses controlled promises rather than timing delays.
- `src/region-capture/geometry.test.ts` also covers keeping a saved selection
  inside a smaller display without modifying the saved input object.

Run with:

`bun test ./src/lib/utils/ttsPlaybackEffects.test.ts ./src/region-capture/geometry.test.ts`

### Gemini Live mocked transport, insertion, and cutoff (2026-09-30)

- `managers::gemini_realtime::network_tests` drives the production Google and
  Vercel connection/setup helpers and WebSocket loop with in-memory transports
  and Tokio's paused clock. It covers handshake construction, connection and
  setup failures, audio framing, setup acknowledgement, provider/read/write
  errors, malformed frames, cancellation, normal finalization, revised final
  text, repeated completion markers, session time limits, and final-transcript
  grace periods.
- The same subset exercises the production stream processor, output deadline,
  and operation-delivery guard with a simulated insertion sink. Early-finish
  tests cover configured insertion timing, abort-and-join cleanup, partial-text
  preservation, errors without output, and overlapping detached/new sessions.
  Matching-session tests verify that an old finish cannot detach a newer
  recording or clear its buffered audio. Event-wrapper and restart tests cover
  obsolete preview/stop/completion callbacks and preservation of newer pending
  audio. Same-recording Clear/restart tests invalidate the old transport's queued
  delivery, bind replacement callbacks to the new deadline window, and keep normal
  Finish detached sessions open for final words. A rejected old chunk must leave the successor's decapitalize trigger
  armed; these tests share the global trigger's test mutex. A blocked output-worker
  test verifies that normal Stop flushes buffered final words after a timed-out
  chunk still queued for insertion, and that Cancel preserves a newly armed
  trigger. Runtime-feedback
  tests cover notification-before-stop ordering, stale callback rejection,
  sticky feedback scoped to recording/Live Monitor IDs, prompt early errors,
  and a completed provider error surviving the insertion cutoff.
- `text_replacement_decapitalize::tests` also covers repeated rearming through
  the optional three-word correction buffer and final flush. Concurrent chunk
  callers must atomically claim a single trigger exactly once; punctuation and
  lowercase chunks leave it armed, and preview never consumes it.
- `plus_overlay_state::tests::stale_processing_transition_` uses a local atomic
  generation to verify that a delayed processing transition cannot reserve a
  generation already advanced by an error or invalidate that error's timer.
- `managers::gemini_output_window::tests` covers exact deadline boundaries,
  queued delivery checks, Unicode separators, and per-recording isolation.
- `stream_chunk_processor::tests::gemini_cutoff_` covers buffered tail flushing,
  optional final spaces, existing whitespace, empty output, and punctuation.
- `actions::stt_workflow_tests::gemini_hotkey_cutoff_` covers eligibility and
  configured-delay bounds. The adjacent detached-delivery test covers the
  background-finalization exemption from foreground ownership checks while
  preserving cancellation. Adjacent tests cover preserving each recording
  action's registered handler and the rule that returning to Idle after a
  successor finishes does not authorize old final output. Session-manager tests
  cover that monotonic generation, deferred completion while a Stop controller
  holds admission, ordinary completion, and Cancel taking priority before a
  deferred finish revalidates its owner. Live Monitor tests cover rejecting an
  old session's stop request.
- `output_dispatch::tests` distinguishes an actual wait timeout (work remains
  queued) from a task panic (the result channel closed), and checks that the
  worker still accepts later tasks after the panic.
- These tests do not instantiate desktop windows or exercise native hotkey,
  clipboard, or UI-thread lock interleavings. Those remain runtime checks.
- Tests use fake credentials and no external network, microphone, real
  clipboard, or desktop windows.

Run the focused batch through the checked-in harness:

```powershell
.\test-local.ps1 -LibOnly -Filter @(
    'managers::gemini_realtime::'
    'managers::gemini_output_window::'
    'stream_chunk_processor::tests::gemini_cutoff_'
    'actions::stt_workflow_tests::gemini_hotkey_cutoff_'
    'actions::stt_workflow_tests::detached_gemini_delivery_'
    'actions::stt_workflow_tests::recording_action_resolution_'
    'actions::stt_workflow_tests::detached_finalization_'
    'session_manager::tests::returning_to_idle_'
    'session_manager::tests::fast_processing_completion_'
    'session_manager::tests::cancellation_keeps_admission_'
    'session_manager::tests::ordinary_processing_completion_'
    'managers::live_sound_audio::tests::a_late_stop_'
)
```

### Text replacement JSON transfer and escape handling (2026-08-21)

- `src/components/settings/text-replacement/textReplacementRuleTransfer.test.ts`
  covers deterministic v1 envelope/bare-array import, BOM, strict
  validation/defaults, replace and merge strategies, exact duplicate and
  conflict handling, ID remapping, ordering/non-mutation, and exact
  Unicode/control/backslash/regex replacement-string round trips. Run it with:
  `bun src/components/settings/text-replacement/textReplacementRuleTransfer.test.ts`
- The manual UI flow should cover importing with no existing rules (direct
  replace), importing with existing rules (merge dialog default, conflict
  overwrite OFF and ON, and replace mode), cancel/Escape/backdrop dismissal,
  and preserving persisted rule order during export.
- The Rust focused tests
  `settings::tests::text_replacement_escape_helper_handles_valid_sequences`,
  `settings::tests::text_replacement_malformed_unicode_escapes_remain_literal`,
  `settings::tests::text_replacement_literal_mode_handles_escapes_and_order`,
  and `settings::tests::text_replacement_regex_mode_preserves_patterns_and_expands_captures`
  cover shared full-text/stream escape processing, valid controls/Unicode,
  malformed Unicode preservation, literal replacement semantics/order, and
  Rust-regex captures/literal dollars. Run them with:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'settings::tests::text_replacement_'`
- These tests have been added but have not yet been run pending the required
  user authorization. They are local deterministic tests with no credentials,
  paid APIs, or external network.

### Groq Qwen reasoning request mock (2026-08-21)

- Provider behavior follows the official [Groq reasoning guide](https://console.groq.com/docs/reasoning),
  [Chat Completions API reference](https://console.groq.com/docs/api-reference),
  and [Qwen 3.6 27B model guide](https://console.groq.com/docs/model/qwen/qwen3.6-27b):
  Qwen supports `none`/`default`, while GPT-OSS supports only
  `low`/`medium`/`high`.
- `llm_client::tests::groq_qwen_off_request_reaches_mock_api_without_reasoning`
  sends the production Groq/Qwen request shape to a local `127.0.0.1` mock,
  verifies the `/chat/completions` path and top-level
  `reasoning_effort: "none"`, checks that incompatible reasoning fields are
  omitted, and parses the mock completion response.
- The adjacent `llm_client::tests::groq_*` serialization tests cover Qwen
  reasoning ON/OFF, GPT-OSS reasoning ON, and unsupported Groq model
  omission. They use no credentials and make no external or paid API calls.
- The focused `llm_client::tests::` harness batch passed 12/12 tests. The mock
  round trip bound only to `127.0.0.1` and used a deliberately fake API key.
- Run the focused batch with:
  `pwsh -NoProfile -File .\test-local.ps1 -LibOnly -Filter 'llm_client::tests::'`
- Follow-up code routes every user-facing reasoning toggle through the same
  provider-disable policy. A new local mock case verifies that a Groq/Qwen OFF
  request receiving HTTP 400 is not retried without `reasoning_effort: "none"`.
  This follow-up test has not yet been run pending the required user authorization.

### transcribe.cpp 0.2 Windows packaging (2026-08-21)

- Windows x64 builds stage the transcribe.cpp core DLL and every loadable ggml
  backend module from `DEP_TRANSCRIBE_CPP_RUNTIME_DIR` and
  `DEP_TRANSCRIBE_CPP_MODULE_DIR`. Portable and MSI packaging checks require
  those DLLs plus `msvcp140.dll`, `vcruntime140.dll`, and `vcomp140.dll`.
- Native Windows ARM64 links transcribe.cpp statically with CPU-only settings;
  its package must expose `kind=cpu` and no GPU compute device.
- CI administratively extracts the finished MSI, verifies every staged DLL is
  present beside the packaged app, and runs `AivoRelay.exe --list-devices`.
- Manual follow-up should verify exact `--device-index 0` selection, stale saved
  GPU identity fallback, numeric legacy-setting migration, mirror fallback, and
  SHA-256 mismatch cleanup. These packaged/runtime scenarios have not yet been
  run locally pending the required user authorization.

### Soniox async failure details (2026-08-03)

- `managers::soniox_stt::tests::async_failure_preserves_provider_error_details`
  covers the documented Soniox `error` status payload and verifies that both
  `error_type` and `error_message` remain available in the user-facing error.
- The focused harness filter passed 5/5 tests. The unit tests do not make
  network requests.
- A CLI smoke converted a short existing WAV with the saved Soniox credential
  in 4.38 seconds; it produced 12 words and 76 characters. The CLI correctly
  selected `stt-async-v5` for file transcription when the saved live model was
  `stt-rt-v5`.

### OpenAI realtime transcription payloads (2026-08-03)

- `managers::openai_realtime_whisper::tests::live_transcribe_session_uses_plural_languages_and_prompt`
  also verifies the documented model split: `delay` is emitted for
  `gpt-realtime-whisper` but omitted for `gpt-live-transcribe`, which does not
  support that field.
- The focused harness filter passed 5/5 tests and only inspects generated JSON;
  it does not contact OpenAI.

The existing provider filters were rerun in the same pass:
`managers::remote_stt::tests` (13) and `managers::deepgram_stt::tests` (1),
for 24/24 focused STT tests passing in total.

### TTS settings transparency pass (2026-07-31)

- The active `bun tauri dev` watcher rebuilt and relaunched the debug app after
  the local-install consent command and status-schema changes.
- `bun x tsc --noEmit`, a scoped ESLint run over the changed TTS/settings
  frontend, and `bun src/lib/tts/ttsProviderMetadata.test.ts` passed.
- The metadata test proves every supported provider has complete HTTPS
  human-facing documentation links (never `llms.txt`), a non-empty model
  default, an in-range speed default, unique provider/language values, and
  source/license/size metadata for both downloadable local engines.
- A real debug-CLI status smoke passed for Qwen and Kokoro without synthesis or
  network requests. It exposed the exact managed paths and conservative current
  disk-use estimates: Qwen reported 9,056,372,390 bytes in 7.4 seconds for an
  older installation needing notice repair; Kokoro reported 398,674,114 bytes
  in 2.7 seconds and was ready with its original local `model/LICENSE` present.
  The estimator deduplicates hard-linked files of at least 1 MiB by Windows file
  identity and logically counts smaller files, so it cannot understate use due
  to an unverified small hard link. The older tree's 12,062,403,280-byte logical
  total raised Qwen's conservative install and disk-preflight allowance from
  8 GiB to 16 GiB.
- A live UI smoke confirmed the grouped searchable provider picker, collapsible
  provider help with human documentation links, exact Qwen source/revision/path,
  pre-install size/license disclosure, two separate unchecked consent boxes,
  and a disabled install button. No model download or paid provider request was
  started, and the original Soniox selection was restored.
- The documented Rust build environment passed `cargo check`. The focused `tts`
  filter passed 114 tests and the `local_kokoro` filter passed 8 tests, for
  122/122 passing checks. Coverage includes documented provider defaults, both
  consent flags, source/license/path metadata, settings migration, recursive
  footprint counting, and large-hard-link deduplication.
- The debug binding exporter now removes generator-produced trailing spaces
  while preserving LF/CRLF endings. Its regression test passed, the real hidden
  debug app regenerated `src/bindings.ts`, `bun x tsc --noEmit` passed against
  that output, and the full `git diff --check` passed.

The TTS entries below document source-level unit coverage that was added on
2026-07-31. On the same date, the following focused library subsets passed:
`managers::tts::tests` (26), `managers::local_tts::tests` (7),
`managers::local_kokoro::tests` (6), `managers::tts_llm::tests` (5),
`commands::tts::tests` (11), and `cli_file_conversion::tests` (14), for 69
passing tests in total. `cargo fmt --manifest-path src-tauri/Cargo.toml --all
-- --check`, `bun x tsc --noEmit`, and the documented wrapped `cargo check`
also passed. This is not evidence that mocked HTTP, real watcher events,
cancellation publication, or end-to-end CLI/GUI workflows have passed.

- `src-tauri/src/language_resolver.rs`
  Soniox language code normalization, support checks, hint-list cleanup, and requested-language resolution.
- `src-tauri/src/shortcut_handy_keys.rs`
  HandyKeys modifier-string and alias normalization helpers.
- `src-tauri/src/plus_overlay_state.rs`
  Error categorization, status extraction, display code generation, and envelope defaults.
- `src-tauri/src/clipboard.rs`
  Auto-submit gating and clipboard text normalization helpers.
- `src-tauri/src/cli.rs` and `src-tauri/src/cli_file_conversion.rs`
  First-class TTS file-conversion parsing, comprehensive temporary overrides,
  provider/argument compatibility errors, strict scalar ranges, one-off
  replacement-rule files, Windows default-voice selection, and proof that the
  saved settings snapshot is not mutated. Black-box coverage also verifies that
  `--tts-history true` bypasses only the saved passive-capture toggle.
- `src-tauri/src/managers/history.rs`
  Latest-entry selection rules for mixed transcribe and AI Replace history rows.
- `src-tauri/src/managers/model.rs`
  SHA256 computation and download-verification cleanup/error behavior.
- `src-tauri/src/managers/tts.rs`
  Unit seams for shared cloud PCM response decoding, provider dispatch labels,
  local/system instruction inactivity, operation-ID cancellation/busy-lock
  primitives, Unicode-safe/lossless semantic chunking, in-memory watcher-path
  deduplication, filesystem containment, and disk-capacity thresholds, plus the
  regression that a leading paragraph newline cannot become a whitespace-only
  provider request.
- `src-tauri/src/managers/local_tts.rs` and
  `src-tauri/src/managers/local_kokoro.rs`
  Unit seams for pinned install-manifest validation, disk-reserve preflight
  arithmetic, shared worker WAV validation, local-runtime retry
  classification, and Kokoro voice/language and archive-safety checks. These
  tests do not install models or launch inference workers.
- `src-tauri/src/managers/provider_error.rs`
  Bounded provider error extraction and secret-safe message shaping.
- `src-tauri/src/managers/tts_llm.rs`
  TTS AI-cleanup chunk ordering, retry classification/backoff bounds, and
  resolved-key redaction for provider errors.
- `src-tauri/src/cli_file_conversion.rs`
  Unit-level UTF-8/Cyrillic inline-instruction preservation, BOM-aware large
  instruction-file loading, and proof that the file contents are not copied
  into the parsed CLI argument object. This is not a spawned-process command
  line or full CLI conversion test.
- `src-tauri/src/tray.rs`
  Tray helper selection parsing, icon-path mapping, tooltip labeling, and transcript text fallback rules.
- `src-tauri/src/subtitle.rs`
  Subtitle timestamp formatting, whitespace trimming, and file-extension mapping helpers.
- `src-tauri/src/url_security.rs`
  Remote STT preset inference, URL validation, insecure-HTTP guardrails, and canonical LLM base-URL resolution helpers.
- `src-tauri/src/managers/remote_stt_keys.rs`
  `wizard_save_` uses an in-memory key store to verify restoration after a keychain write that mutates then errors, explicit reporting when the keychain also refuses rollback, restoration of the prior key and labels after a settings write error, and rejection of a Custom endpoint changed after key entry. Run with `.\test-local.ps1 -LibOnly -Filter 'managers::remote_stt_keys::tests::wizard_save_'`.
- `src-tauri/src/text_replacement_decapitalize.rs`
  Decapitalize trigger state-machine behavior, monitor windows, indicator state, and chunk-transformation helpers.
