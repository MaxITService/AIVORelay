# Fork Code Notes
Branch tags: #branch/main #branch/release-microsoft-store #branch/integration-cuda #branch/integration-combined

Files that differentiate this fork from the original [cjpais/Handy](https://github.com/cjpais/Handy).

## Fork-Added Files

Files that are added by this fork rather than upstream files that were modified.

### Backend (Rust)

| File | Purpose |
| --- | --- |
| `src-tauri/src/distribution.rs` | Shared edition and installation policy. `src-tauri/app-edition` embeds `standard` or `store` at compile time; Store MSI/ZIP and Windows-packaged builds disable self-update and adjacent portable storage. Package-query failures are restricted. `build.rs` validates the marker and Store updater packaging; frontend updater controls and crash recovery use the same backend lock. |
| `src-tauri/src/managers/connector.rs` | Main connector HTTP server. |
| `src-tauri/src/commands/connector.rs` | Commands: status, queue, cancel, bundled extension export. |
| `src-tauri/src/commands/asset_preview.rs` | Stages file-transcription previews using a hard link or copy. GUI startup removes abandoned regular files from `transcribe-file-preview` only when their filename timestamp predates this run; source mtimes are not used because hard links share them. |
| `src-tauri/src/managers/remote_stt.rs` | Remote STT manager (OpenAI/Soniox). |
| `src-tauri/src/managers/astra_stt/fallback.rs` | Astra route fingerprints and persisted per-route cooldowns; a step may name an additional provider key (`remote_stt_api_key_<preset>#<slot>`), and every key is its own route; saved failure metadata contains timestamps and safe error categories, never profile paths, audio, transcript text, or API keys. |
| `src-tauri/src/managers/reson8_realtime.rs` | Reson8 Rumble-2 WebSocket transport with `include_interim=true` for Live Preview / Output to Preview / Live Monitor, finalized-chunk insertion, live preview window lifecycle, bounded audio queue, invalidatable session lease across Clear/Cancel, operation-scoped cancellation, and flush-confirmed finalization. Unit tests use in-memory peers. |
| `src-tauri/src/managers/gemini_realtime.rs` | Google/Vercel live transport with bounded audio queues that fail explicitly on overflow, raw-boundary-aware finalized chunks, operation-scoped callbacks and restart parameters. Each transport has an invalidatable delivery window, and restart binds its callbacks to the replacement window before accepting chunks. Recording state is locked before transport state during restart/publication; desktop window operations run after those locks are released. In-memory transport tests share the decapitalize trigger's test mutex. |
| `src-tauri/src/managers/elevenlabs_realtime.rs` | ElevenLabs Scribe v3 Live PCM/WebSocket transport. Manual commits are serialized, triggered by turn probability after 2.2 seconds or a 22-second audio cap; queued audio resumes after acknowledgement. Stop waits for committed text and matching diarization under a finite deadline. Each transport owns an invalidatable callback lease, including across same-recording Clear. Restart parameters belong to the active transport; restart/publication validate the recording owner under recording-state-before-coordinator lock order. Dictation chunks and their final processor flush run on the output worker after ownership/cancellation checks. Cancellation, endpoint isolation and protocol tests use in-memory peers. |
| `src-tauri/src/elevenlabs_language.rs` | ElevenLabs language allowlist and UI/OS/ISO-code normalization, mirrored by `src/lib/constants/elevenlabsLanguages.ts`. Unsupported hints are omitted for auto-detection. |
| `src-tauri/src/managers/provider_error.rs` | Shared bounded provider-error parser for concise TTS/STT UI and CLI messages while retaining technical response details in diagnostic logs. |
| `src-tauri/src/commands/remote_stt.rs` | Commands for remote STT & keys. |
| `src-tauri/src/commands/post_processing.rs` | Post-processing connection test: one tiny bounded completion for HTTP providers (`llm_client::test_chat_completion`), readiness check only for CLI ones; a saved Custom key is never sent to an unsaved origin. |
| `src-tauri/src/managers/deepgram_stt.rs` | Deepgram non-live/live-finalize transcription manager. |
| `src-tauri/src/secure_keys.rs` | API key storage: Credential Manager on Windows; on Linux/macOS a `provider_api_keys` entry in the owner-only settings store file (`save_store_privately`). |
| `src-tauri/src/managers/remote_stt_keys/shared.rs`, `commands/api_keys.rs` | One key list per provider for all kinds of work: a view over the per-use slots plus extra keys, not a separate store. Custom-server keys stay out: a key never goes to a host it was not saved for. |
| `src-tauri/src/autostart.rs` | Launch at login: `SMAppService` login item on macOS 13+, `tauri-plugin-autostart` elsewhere. |
| `src-tauri/src/plus_overlay_state.rs` | Extended overlay states. Delayed Gemini sending/finalizing transitions reserve their generation atomically, so a newer provider error keeps its presentation and auto-hide timer. |
| `src-tauri/src/native_overlay/` | Windows dictation-only overlay and settings demos. The UI thread presents the painter's premultiplied pixels in a click-through layered window, sleeps when settled and releases the window on hide. Repaste Last can retry a remote failure while its error is visible. |
| `src-tauri/src/region_capture.rs` | Native region capture overlay. |
| `src-tauri/src/webview_recovery.rs` | WebView2 `ProcessFailed` watcher for every webview window: logs the failure kind/reason/exit code plus the faulting module from WebView2's latest Crashpad record, reloads a window whose page process died, and after a browser-process death destroys every webview and rebuilds the main window, recording overlay and voice button on a later event-loop turn (never inside the WebView2 callback); the rebuilt main window comes back hidden, minimized or visible exactly as it was and is never activated unless the user asked for it. Automatic repairs are capped at 3 per 10 minutes; after that the dead windows are closed and the next tray "show" rebuilds on request. `lib.rs` prevents the all-windows-closed exit while a rebuild is in flight. |
| `src-tauri/src/webview_on_demand.rs` | Windows opt-in mode (`unload_webview_on_close`, read once at startup): closing the main window destroys its webview after the page reports idle (`src/lib/webviewRelease.ts`), and opening it builds a new one; idle helper windows are destroyed too, and recording always uses the native overlay. Anything that asks the main page to act must go through `request_ui` + `listenUiRequest`, because the page may not exist when the event is sent; plain `emit` is lost. |
| `src-tauri/src/webview_runtime.rs` | Shared Windows WebView2 environment configuration. Every WebView window must use it so one app instance keeps a single browser-process group; CDP mode must apply the same debugging arguments and data directory to every window. |
| `src-tauri/src/commands/region_capture.rs` | Commands for region capture. |
| `src-tauri/src/commands/voice_command.rs` | Voice Command Center. |
| `src-tauri/src/commands/live_sound_transcription.rs` | Live Sound Transcription page command surface. |
| `src-tauri/src/managers/moonshine_streaming_shim.rs` | Moonshine streaming commit-policy shim for replaceable preview versus irreversible append-only output. |
| `src-tauri/src/managers/native_streaming_latency.rs` | Safe per-model native-streaming latency presets for supported Parakeet Unified and Nemotron families. |
| `src-tauri/src/file_transcription_diarization.rs` | Shared diarized file-transcription temp session + speaker re-apply helpers. |
| `src-tauri/src/subtitle.rs` | Subtitle formatting (SRT/VTT). |
| `src-tauri/src/audio_toolkit/text.rs` | Text Post-Processing (stutter/filler removal). |
| `src-tauri/src/input_source.rs` | OS Language Detection. |
| `src-tauri/src/active_app.rs` | Active App Context plus case-insensitive executable/title/path matching for automatic transcription profiles. |
| `src-tauri/src/smart_spacing/` | Opt-in Windows-only spacing/case fitting for normal dictation (adapted from SpeakoFlow, MIT notice in `mod.rs`): UI Automation reads on a dedicated thread; pure rules in `rules.rs`. Never log text read from other apps. |
| `src-tauri/src/transcript_context.rs` | Prompt Context Cache. |
| `src-tauri/src/url_security.rs` | Canonical provider URLs and HTTPS/HTTP override validation for Remote STT and LLM endpoints. |
| `src-tauri/src/managers/key_listener.rs` | rdev Key Listener (Windows). |
| `src-tauri/src/media_key_shortcuts.rs` | Transport media-key normalization, pulse/latch/repeat-guard state machine, and lazy Windows `WH_KEYBOARD_LL` media-key interceptor so down-only Bluetooth headset buttons (e.g. `VK_MEDIA_PLAY_PAUSE`) toggle reliably without latching or leaking to media players. |
| `src-tauri/src/hotkey_guide.rs` | Native tray adapter for the shared hotkey-guide manifest and synthetic Decapitalize monitor entries. |
| `src-tauri/src/commands/key_listener.rs` | Commands for key listener. |
| `src-tauri/src/shortcut_handy_keys.rs` | Ported upstream HandyKeys shortcut backend and backend-side shortcut recording. |
| `src-tauri/src/language_resolver.rs` | Soniox language resolver. |
| `src-tauri/src/reson8_language.rs` | Reson8 Rumble-2 supported-language catalog and request normalization: maps UI/OS identities (`no`, `tl`, `jw`, Chinese script variants) to provider codes (`nb`, `fil`, `jv`, `zh`), deduplicates comma lists, and omits unsupported or auto values so the API auto-detects. |
| `src-tauri/src/primary_selection.rs` | Linux Shift+Insert PRIMARY selection transport and injected transaction helpers. Wayland uses bounded wl-clipboard helpers; X11 retains an arboard owner. Unknown backup/write state blocks the paste, and restoration only replaces unchanged transcription-owned text. Other paste methods never touch PRIMARY. |
| `src-tauri/src/language_detection/` | CPU-only VoxLingua language selection for local completed-audio transcription, with preferred-language policy, bounded speech extraction, native-stream fallback and an empty-preferences compatibility default. The separate model is downloaded with SHA-256 verification through `ModelManager`. |
| `src-tauri/src/text_replacement_decapitalize.rs` | Shared decapitalize trigger. Accepted uppercase chunks atomically recheck and consume one trigger; concurrent outputs cannot both claim it. Preview is non-consuming. |
| `src-tauri/src/llm_live_output.rs` | Live insertion of a streamed LLM post-processing answer (per profile, Default = `post_process_live_stream_insert`): replacements, decapitalize and held whitespace via the shared stream-chunk engine; `actions.rs` `LlmLiveInsert` pastes through `live_output_buffer` with the live-STT window/clipboard/cancel path. An error before the first text falls back to the plain transcription. |
| `src-tauri/src/early_open.rs` | Per-recording state for "press the opening key as soon as recording starts" (default off): waits for hotkey modifiers to be released, gates live text on key plus delay, presses the optional cancel key after a cancelled or empty recording; shared by every clone of the recording's `ResolvedOutputSettings`. With the option on, `buffers_external_output()` is false and live text uses `live_output_buffer`. |
| `src-tauri/src/managers/tts.rs` | Provider-independent Soniox/Deepgram/OpenAI/Murf/ElevenLabs/Cartesia/experimental-Edge/local-Qwen/local-Kokoro/Windows TTS, bounded live cloud voice catalogs, semantic chunking, retry, Markdown rendering, resumable PCM-backed WAV/MP3/Ogg Opus assembly, disk protection, cache, and lazy recursive/non-recursive folder watching. Interactive Listen Later workers wait cancellably for the shared foreground synthesis lane and claim their manager operation before its first event; successful watcher conversions are copied into opt-in TTS History without invalidating the external result when History capture fails. |
| `src-tauri/src/managers/xiph_opus.rs` | Minimal safe FFI wrapper for the verified, vendored official Xiph libopus release used by Ogg Opus export and mono/stereo Opus input. The in-memory codec test checks both channels through encode/decode; `build.rs` disables libopus intrinsics only for Windows ARM64 targets to avoid opus 1.5.2/clang-cl ARM detection failures. Other targets retain their existing optimizations. |
| `src-tauri/src/managers/stt_audio.rs` | Recording as uploaded to Astra, Gemini Neon/Helium and Gemini 3.5 Transcribe: Ogg Opus at the global `llm_stt_audio_compression` level (default 64 kbps) or WAV, encoded once per route chain, normally while recording (`LiveEncoder` in `CapturePipeline`; the finished clip is used only when its samples match the upload). With the Debug option `llm_stt_stream_upload` (default off), `astra_stt/live_upload.rs` sends that clip to the OpenAI Astra route during the recording and confirms it at the end; any mismatch, failure or late answer uses the ordinary request. API routes resend a clip refused with 400/415/422 as WAV; Antigravity ACP always gets WAV. Codex picks the format by the file extension (`.ogg`). |
| `src-tauri/src/managers/ogg_opus.rs` | Ogg Opus writer shared by TTS export and `stt_audio.rs`. |
| `src-tauri/src/audio_toolkit/audio/opus.rs` | Incremental Opus input from Ogg/Opus/WebM containers, using Symphonia demuxing and the existing vendored libopus. Both file conversion and History import downmix/resample this stream without retaining the full high-rate input. |
| `src-tauri/src/audio_toolkit/audio/container.rs` | MP4/MKV/MOV/M4V/WebM audio: picks the first audio track and decodes it incrementally. Cloud providers must never receive raw video bytes. |
| `src-tauri/src/managers/edge_tts.rs` | Experimental no-key native Rust client for Microsoft Edge Read Aloud via the MIT-licensed `kothok-edge-tts` protocol crate, with bounded voice/media handling, timeout/cancellation-safe WebSocket teardown, UTF-8/SSML-aware request splitting, MP3 decoding, and 24 kHz mono PCM normalization. |
| `src-tauri/src/managers/local_tts.rs` | Explicit app-managed Qwen3-TTS model/runtime lifecycle, pinned resumable downloads, conservative complete-install preflight, isolated uv/Python/PyTorch installation, preserved upstream license declaration, measured managed footprint, persistent offline worker supervision, and validated 24 kHz mono PCM handoff. |
| `src-tauri/src/managers/local_kokoro.rs` | Pinned app-managed Kokoro int8 archive and sherpa-onnx runtime, safe extraction, retained original model `LICENSE`, measured managed footprint, hidden persistent CPU worker, and validated 24 kHz mono PCM handoff. |
| `src-tauri/src/managers/windows_tts.rs` | Windows WinRT installed-voice discovery and synthesis with stable per-operation voice resolution, worker-lifetime WinRT apartments for reused blocking threads, bounded WAVE validation, downmixing, and 24 kHz mono PCM normalization. |
| `src-tauri/src/managers/tts_history.rs` | Separate opt-in Interactive and File TTS History scopes in one dedicated database/managed-audio store, with independently configured rolling retention, comparison groups, secret-free provider-control snapshots, and safe export/delete. |
| `src-tauri/src/managers/tts_resume.rs` | Cross-process TTS file-conversion leases and ownership-marked alternating atomic checkpoints with provider-control-aware synthesis fingerprints, per-segment PCM hashes, safe tail truncation, watcher recovery discovery, managed History regeneration namespaces, and saved AI-cleaned text for conversions without a UI job. |
| `src-tauri/src/commands/tts.rs` | TTS settings/key/file-conversion commands, independently enforced source-trust and risk confirmations for local model installation, the playback-overlay event bridge, the generation-scoped in-memory Interactive Listen Later scheduler with compact immutable execution snapshots, cancellation-aware foreground waiting, playback-aware predecessor handoff, and queue mutations, no-synthesis replay of the newest Interactive History result, and cold/warm shortcut-to-first-playback latency measurements. |
| `src-tauri/src/cli_local_tts.rs` | Headless Qwen/Kokoro lifecycle and smoke CLI; status and pre-install confirmation expose source, revision, destination, measured/expected size, and license paths. |
| `src-tauri/src/cli_file_conversion.rs` | Headless app-managed audio-to-text/Markdown and text/Markdown-to-audio conversion with terminal/JSON progress and opt-in TTS History capture. |
| `src-tauri/src/spoken_end_word.rs` | Spoken end-word for Toggle-mode live dictation: trailing phrase matcher, live-insertion holdback `Gate`, and the settle-timed stop. `arm` runs on every recording start; STT readers report text through an `Observer` captured at stream start, so late chunks cannot stop a newer recording. Key-held recordings are exempt. |
| `src-tauri/src/cli_tts_history.rs` | Headless TTS History list/show/export/regenerate/delete operations; regeneration may produce an external file or only a new managed comparison result. |

### Frontend (React/TypeScript)

| File | Purpose |
| --- | --- |
| `src/lib/batchQueueUtils.ts` | Shared input-path deduplication, collision-safe output names, cancellation detection, and queue IDs for file-conversion queues. `FILE_TRANSCRIPTION_BUSY_MESSAGE` must exactly match the busy rejection in `commands/file_transcription.rs`: matching pauses/retries the queued file instead of failing it. |
| `src/lib/safeStorage.ts` | Non-throwing localStorage adapter for both file queues. Storage failures warn in the console and preserve in-memory operation; failed writes do not survive an app restart. |
| `src/stores/ttsBatchQueueStore.ts` | Frontend-driven TTS file queue: accepts files during conversion (one scan root per backend batch; files already converted by the queue are not re-added), persists unfinished files incrementally, pauses across app restarts, and follows a surviving backend batch after a webview reload. |
| `src/stores/transcribeBatchStore.ts` | Sequential file-transcription queue with add-time request options, Documents output, recording/single-file admission checks, cancellation-safe pause/resume, retry, and persistence that restores processing items as paused queued work. |
| `src/components/settings/transcribe-file/TranscribeFileBatchQueue.tsx` | Multi-file picker and queue controls, per-file progress/errors, saved transcript paths, retry, and removal. |
| `src/components/settings/text-to-speech/TtsBatchConversion.tsx` | TTS batch scan/preview and live queue view, including add-files/add-folder during conversion and persisted waiting-file resume/clear controls. |
| `src/components/settings/RecordingSpokenEndWord.tsx` | Spoken end-word settings (Advanced): enable, phrase chips, strip toggle. |
| `src/components/settings/AccelerationSelector.tsx` | Whisper/ORT accelerator selector UI for local model backends. |
| `src/lib/displayNameSorting.ts` | Shared synchronous Off/ascending/descending display-order contract, direction type, and numeric, case-insensitive, accent-insensitive `Intl.Collator` comparator for names and Text Replacement rules on all platforms; equal comparisons preserve original positions. Also owns the pinned-first, caller-ordered-group ordering used by `useSortedDisplayNames`; covered by `displayNameSorting.test.ts`. |
| `src/hooks/useSortedDisplayNames.ts` | Memoizes indices by names, pinning, groups, and direction, and memoizes the displayed array by current objects and indices; preserves pinned service items, caller-ordered groups, stored arrays, and IDs. |
| `src/hooks/useListSortPreference.ts` | Persists independent frontend sort preferences by stable list key in local storage, including name directions and Text Replacement column order; validates stored choices before restoring them. |
| `src/components/ui/SortControl.tsx` | Shared Off/A-to-Z/Z-to-A control with caller-supplied translations, a compact muted variant, and Shift-click reset. |
| `src/components/ui/NameSortControl.tsx` | Localized compact name-sort selector shared by list headers and dropdown adapters; optional visible caption for controls placed away from the list they sort. |
| `src/components/ui/NameSortedSelect.tsx` | Name-sorted adapter for searchable and creatable selects; preserves existing group order, pinned defaults, option values, and create/select handlers. |
| `src/components/ui/NameSortedDropdown.tsx` | Name-sorted dropdown adapter with a persistent list key, optional pinned service values, and optional undecorated sort labels so STT readiness warnings do not affect order; used for prompts, providers, models, devices, languages, and saved speaker-name profiles. |
| `src/hooks/useWindowsMicrophonePermission.ts` | Shared Windows microphone privacy status: registry-backed check, focus/recording-error re-checks, polling after opening `ms-settings:privacy-microphone`. |
| `src/components/settings/MicrophoneAccessNotice.tsx` | Speech / Microphone banner shown only while Windows blocks microphone access; the wizard permission step is skippable and no longer gates the app. |
| `src/components/settings/SonioxContextEditor.tsx` | Soniox context editor. |
| `src/components/settings/ai-replace/AiReplaceSelectionSettings.tsx` | AI Replace config UI. |
| `src/components/settings/post-processing/SkipShortDictationsSetting.tsx` | Opt-in toggle and minimum word-count threshold (`post_process_skip_short_enabled`, `post_process_skip_short_min_words`) for skipping automatic dictation LLM post-processing on short dictations. |
| `src/lib/promptVariables.ts` | Shared validation, reserved built-in variable list, placeholder formatting, and anchor navigation helper for user-defined custom prompt variables. |
| `src/components/settings/post-processing/CustomPromptVariablesSettings.tsx` | Custom Prompt Variables management card in LLM Post-Processing settings (add/edit/toggle/delete, live `${name}` copy chip, validation). |
| `src/components/settings/post-processing/PromptVariableChips.tsx` | Reusable custom prompt variable chips bar with click-to-copy and cross-section navigation link surfaced across prompt editors. |
| `src/components/settings/advanced/AiReplaceSettings.tsx` | Legacy AI Replace UI. |
| `src/components/settings/browser-connector/ConnectorStatus.tsx` | Extension status UI. |
| `src/components/icons/SendingIcon.tsx` | Upload arrow icon. |
| `src/components/icons/SpeechProcessingIcon.tsx` | Sidebar Speech Processing icon: Lucide-style mic in front of a CPU chip (same chip size as Lucide `Cpu`); part classes drive its hover motion in `SidebarIconMotion.css`. |
| `src/overlay/plus_overlay_states.ts` | Types for extended overlay states. |
| `src/overlay/recordingOverlayStyleConfig.ts` | Recording overlay appearance model: shareable v4 style codes (older complete codes still import; fields added later take their defaults, see `STYLE_FIELD_ADDED_IN_VERSION`), the built-in preset packs (Cinematic, Modern, Depth, Original), and preset resolution that keeps the user's width, cancel button visibility, icon colors, and decapitalize indicator. Saved user presets store the full appearance in settings (`recording_overlay_user_presets`) through the `save_`/`delete_recording_overlay_user_preset` commands. |
| `src/region-capture/RegionCaptureOverlay.tsx` | Native region selection React comp. |
| `src/region-capture/AnnotateOverlay.tsx`, `annotation.ts` | Draw-on-screen mode of the same overlay (`annotate_screenshot` flow in `actions.rs`). |
| `src/region-capture/RegionCaptureOverlay.css` | Styles for RegionCapture. |
| `src/command-confirm/CommandConfirmOverlay.tsx` | Voice Command confirmation popup. |
| `src/command-confirm/CommandConfirmOverlay.css` | Styles for command popup. |
| `src/soniox-live-preview/SonioxLivePreview.tsx` | Live preview window UI, drag grip, edge resize handles, persisted geometry, preview delete actions. |
| `src/lib/utils/previewHotkeys.ts` | Preview hotkeys logic. |
| `src/components/ui/HotkeyCapture.tsx` | Reusable hotkey field backed by the same browser keyboard-capture hook as Tauri/rdev global shortcuts. |
| `src/lib/bindingSuspension.ts` | Ref-counted, serialized `suspend_all_bindings`/`resume_all_bindings` while `HotkeyCapture` records, so captured keys do not also fire app shortcuts. |
| `src/components/ui/Collapse.tsx` | Shared animated height disclosure for expandable sections; clips only while animating so popups inside open sections are not cut off. |
| `src/hooks/usePresence.ts` | Keeps floating menus mounted while their `.app-popover` exit animation plays. |
| `src/hooks/useTooltipOpen.ts` | Hover-intent open state shared by `Tooltip` and `InfoTooltip`: first tooltip waits `TOOLTIP_OPEN_DELAY_MS`, a neighbour hovered within `TOOLTIP_SKIP_DELAY_MS` of the last one hiding opens at once; `components/ui/Tooltip.css` grows the box from its arrow tip and fades it out. |
| `src/hooks/useDragReorder.ts` | Pointer drag-to-reorder for the sidebar: the lifted item follows the pointer, neighbours slide apart to open the drop gap (transform-only preview, DOM order unchanged until drop), edge auto-scroll, Escape cancels, FLIP settle on release. Marks the scroll container `data-reorder-drag` and the item `data-drag-state`; `components/SidebarDrag.css` styles both and hides the sliding active indicator while items move. |
| `src/components/SidebarIconMotion.css` | Per-icon sidebar hover motions keyed by Lucide icon class; `Sidebar.tsx` sets `data-motion="play"` on pointer enter and clears it when the animations finish, so each plays once and never restarts mid-flight. `--sim-time-scale` scales every duration and delay. |
| `src/hooks/useCardSpotlight.ts` | Settings-card border glow: one shared document listener lights every card border within reach of the cursor (also while approaching from outside or scrolling) and trails it with inertia; writes `--card-spotlight-x/y` and `data-active` to the `.settings-card__spotlight` layer without re-rendering. |
| `src/components/stage/sectionFamily.ts` | Maps every sidebar section to a colour family (voice, mind, text, file, system) and a Chladni figure. `App.tsx` writes the family to `<html data-family>`; `src/theme/multicolor.css` turns it into the `--accent*`, `--on-fill`, `--slab*` and `--sand` tokens. New sections need an entry here. |
| `src/lib/uiTheme.ts` | Interface theme (`<html data-theme>`, kept in local storage): `classic` is the default, `multicolor` adds the section colours, `SectionStage` and `Keycaps`; `workspace` (`src/theme/workspace.css`, `src/components/workspace/`) adds light/dark (`<html data-appearance>`), window zoom and the profile dashboard. Tokens are undefined in `classic`, so always give the classic colour as fallback: `text-(--ink-3,#a0a0a0)`. Use the `multi:` variant for other class differences and `useIsMulticolor()` for markup. |
| `src/components/stage/SectionStage.tsx` | Section header slab with title, description and Learn more link. `ChladniPlate.tsx` draws the sand and stops its animation loop once settled; `chladni.ts` is the simulation. `StageTitleContext.ts` lets `SettingsGroup` drop a title that repeats the header. |
| `src/components/ui/Keycaps.tsx` | Renders shortcuts as keycaps in the shortcut fields and the hotkey guide. |
| `src/lib/motion.ts` | Disclosure/popover/tooltip timings mirrored by the `--motion-*` tokens in `App.css`; native `<details>` use the same tokens via `::details-content`. |
| `src/components/settings/transcribe-file/FileDropZone.tsx` | Transcribe File drop zone: SVG outline whose dash count is refit on resize so the marching dashes have no seam, drag-over inhale/hop, a "receiving" hold while the file is prepared, then a swallow that springs the file card out of the zone center; clearing the file plays the card exit from cached children, then unfolds the zone. The slot height glides between both views. `SWALLOW_DURATION_MS`, `RELEASE_DURATION_MS` and `ZONE_ENTRANCE_DURATION_MS` must match their keyframes in `FileDropZone.css`. |
| `src/hooks/useKeyboardCapture.ts` | Shared DOM keyboard-event collection and normalization for browser-captured shortcut and feature-local hotkey fields. |
| `src/components/hotkey-sidebar/HotkeySidebar.tsx` | Keyboard-accessible right-side assigned-hotkey guide, including enabled Decapitalize monitor keys. |
| `src/lib/hotkeyGuide.ts` | Frontend adapter for the shared hotkey-guide manifest, including feature-local synthetic guide entries. |
| `src/soniox-live-preview/SonioxLivePreview.css` | Styles for live preview, drag grip, edge resize handles. |
| `src/components/settings/voice-commands/VoiceCommandSettings.tsx` | Voice Command Center. |
| `src/components/settings/live-sound-transcription/LiveSoundTranscriptionSettings.tsx` | Live Sound Transcription page with in-page diarized transcript and source/device controls. |
| `src/components/settings/text-replacement/TextReplacementSettings.tsx` | Text Replacement rules UI. |
| `src/components/settings/audio-processing/AudioProcessingSettings.tsx` | Audio processing UI. |
| `src/components/settings/debug/RecordingBuffer.tsx` | Local-only extra recording buffer UI for trailing speech capture after hotkey release. |
| `src/components/settings/GlobalShortcutInput.tsx` | Browser-side shortcut capture for Tauri/rdev engines. |
| `src/components/settings/HandyKeysShortcutInput.tsx` | Backend-side shortcut capture UI for HandyKeys engine. |
| `src/lib/transcriptionProfileNavigation.ts` | Cross-section navigation to the active transcription profile card with anchor focus and highlight. |
| `src/components/model-selector/nativeStreamingModel.ts` | Shared frontend detection for Moonshine streaming models whose external output is final-only. |
| `src/components/settings/debug/ShortcutEngineSelector.tsx` | Shortcut engine toggle UI. |
| `src/lib/constants/sonioxLanguages.ts` | Soniox languages mapping. |
| `src/lib/constants/reson8Languages.ts` | Reson8 Rumble-2 supported-language catalog plus recognition-identity normalization for provider-code matching. |
| `src/lib/sttLanguageOptions.ts` | Provider/model-scoped language choices shared by profile settings and regression tests. |
| `src/lib/remoteSttProfileContext.ts` | Effective profile/global Remote STT context and mutation plans. Profile model edits create overrides; OpenAI-compatible key writes/tests are guarded when their preset differs from the global credential command scope. |
| `src/lib/remoteApiModels.ts` | Cloud model cards and profile/global selection plans. Profile Custom selection requires an already configured shared Custom endpoint and model; it never changes global provider settings. |
| `src/lib/constants/remoteSttProviders.ts` | Remote STT preset metadata for Groq, OpenAI, Google, Vertex AI, Vercel, Reson8 and custom URLs. |
| `src/components/settings/PortableStorageSettings.tsx` | Portable storage choice, active/next-launch paths, explicit status-load retry and EN/RU help. Switching requires restart and does not migrate files; Windows credentials and external caches/paths have separate portability limits. Settings Search enables this entry only after portable mode is confirmed. |
| `src/components/settings/text-to-speech/TextToSpeechSettings.tsx` | Interactive TTS providers, secure key source, a bundled playable voice gallery that can apply exact sample settings, searchable/grouped/creatable provider values, live voice refresh where provider APIs permit it, grouped help with human documentation links, two-step local download consent and source/path/size/license disclosure, voice prompt presets, preprocessing, chunk/retry controls, non-destructive playback pitch/effects, overlay keys, opt-in in-memory Listen Later queue, opt-in Interactive History replay fallback, and Interactive History. |
| `src/components/settings/text-to-speech/TtsVoiceGallery.tsx` | Collapsed-by-default, provider-grouped gallery of bundled Ogg Opus voice samples shared by Interactive and File TTS; cards disclose and apply the exact sample synthesis settings. |
| `src/components/settings/text-to-speech/TtsHelpDisclosure.tsx` | Accessible native progressive disclosure shared by logical TTS settings groups for concise parameter guidance and human-facing documentation links. |
| `src/lib/tts/ttsProviderMetadata.ts` | Shared TTS provider defaults, documented speed bounds, human-facing documentation URLs, searchable model/language values, and local download source/license/size metadata. |
| `src/components/settings/text-to-speech/TtsFileOperationsSettings.tsx` | Separate TTS File Operations page for manual conversion, folder automation, file chunking, and independently retained File History. |
| `src/components/settings/text-to-speech/TtsFolderAutomation.tsx` | Opt-in recursive/non-recursive `.txt`/`.md` folder conversion controls, disk-reserve warning, and OS-event reliability notice. |
| `src/components/settings/text-to-speech/TtsHistory.tsx` | Reusable Interactive/File TTS History controls with scope-specific opt-in and retention, grouped comparison variants, playback, export, regeneration, and deletion. |
| `src/tts-overlay/TtsOverlay.tsx` | Lazy focused playback overlay with incremental chunks, seeking, playback-rate control, optional non-destructive pitch/effect rendering, local Play/Pause/Stop keys, transient nonfatal read-request notices, and an expandable drag-and-drop Listen Later queue with keyboard-accessible reorder controls; it also accepts Play/Pause from the opt-in global History fallback. |
| `src/lib/utils/ttsPlaybackEffects.ts` | Abort-aware Web Audio rendering for optional pitch, radio, and retro effects without modifying generated or retained audio files. |
| `src/tts-overlay/TtsOverlay.css` | TTS playback overlay styling. |

### Development & Build Tools

| File | Purpose |
| --- | --- |
| `build-local.ps1` | Local rebuild script (Windows). |
| `test-local.ps1` | Local backend test harness with MSVC/bindgen setup and subset filtering. |
| `build-unsigned.js` | Unsigned build Node.js script. |
| `src-tauri/vendor/xiph/opus-1.5.2.tar.gz` | Unmodified official Xiph libopus release archive; `build.rs` verifies its pinned SHA-256 before static compilation. |
| `src-tauri/vendor/transcribe-cpp-sys/` | Official crates.io archive plus faster GigaAM sources in `gigaam/`, used through `[patch.crates-io]`. On a transcribe-cpp bump: replace the archive, its SHA-256, `src/` and version, re-diff `build.rs` and `gigaam/` against upstream, then run `scripts/gigaam/check.py`. |
| `benchmark-linkers.ps1` | Benchmarks unsigned Windows builds across supported linker variants using isolated target dirs. |
| `scripts/setup-rust-build-env.ps1` | Shared Windows Rust build/test environment bootstrap for bindgen and short target dirs. |
| `.github/workflows/code-quality.yml` | Combined PR lint/format workflow with path filters and cancellation of stale runs. |
| `.github/release-notes/*.md` | Checked-in branch-specific GitHub release body Markdown picked up by release workflows. |
| `.AGENTS/rebuild-browser-connector-bundle.ps1` | Rebuilds the tracked bundled browser-extension zip from the sibling `AIVORelay-relay` repo. |

## Fork-Differing Existing Files

### Backend Core Logic

| File | Current State |
| --- | --- |
| `src-tauri/src/actions.rs` | Shortcut actions, variable resolution, preview delete actions, and global clipboard/selection TTS actions. Main Transcribe hotkeys lazily capture one immutable foreground-application context on initial key-down and reuse it for profile matching, `${current_app}`, the overlay chip, and Output to Preview restarts, falling back to the manually active profile without mutating disk settings. AivoRelay-hosted Voice Activation Button presses and second-instance CLI toggles explicitly capture the manually active profile because neither owns a reliable target foreground window. Internal Output to Preview recording restarts retain the profile selected by the workflow's initial hotkey. Recording startup shows an arming overlay immediately, but waits for first-sample readiness before the start cue and recording mute. Soniox live-finalization timeouts get one automatic full-recording replay only when output is still reversible (preview workflow or no stable chunk was inserted); never replay over already-inserted live text. |
| `src-tauri/src/overlay.rs` | Overlay states, lazy TTS/preview window helpers, live preview geometry constraints, preview action appearance payload, and an active app indicator that consumes the recording's captured foreground snapshot for the styled overlay chip. |
| `src-tauri/src/settings.rs` | Fork-specific settings & features, including ordered Astra fallback routes and cooldowns, master application-aware profile toggles (`automatic_app_profiles_enabled`, `recording_overlay_show_app`), autostart with administrator privileges (`autostart_as_admin_enabled`), tray icon blinking controls (`tray_icon_blinking_enabled`, `tray_icon_blink_on_recording`, `tray_icon_blink_on_processing`, `tray_icon_blink_frequency_hz`), validated per-profile automatic application rules, isolated TTS configuration/prompt presets, watcher recursion, TTS History retention, live preview actions, preview bindings, local-only recording tail buffer controls, and saved recording overlay user presets. |
| `src-tauri/src/managers/astra_stt.rs` | Astra's ordered Codex-profile and explicitly selected API fallback chain, availability checks, cooldown routing, and actual route trace; independent of LLM post-processing. |
| `src-tauri/src/managers/gemini_llm_stt.rs` | Gemini 4 Neon/Helium audio-LLM STT via Antigravity (`agy` ACP, no key), Google or Vertex AI (untested) `generateContent`, Vercel AI Gateway or OpenRouter chat (API routes: `gemini_llm_stt/route.rs`): completed audio only (7 min), shares the Astra prompt, no live, translation, timestamps or diarization. Antigravity is the primary of an opt-in API fallback chain (`gemini_llm_stt/fallback.rs`) that shares Astra's cooldown storage. LLM STT prompt variables: `settings::render_llm_stt_prompt`; a recording renders once at start (`AppSettings::recording_llm_stt_prompt`) so warm sessions match. |
| `src-tauri/src/managers/subscription_cli/codex.rs` | Request-local Codex profile sessions that bypass the shared process pool, plus extraction of a reliable exhausted Codex rate-limit reset when app-server data provides one. |
| `src-tauri/src/lib.rs` | Registers managers, commands, tray, and headless file conversion. `create_main_window` is shared by startup and WebView2 recovery. File logs rotate at 500 KB with `KeepSome(3)` so a failure flood cannot erase the startup lines that explain it. Remote transcription providers defer the local transcribe.cpp/Vulkan stack; Local keeps eager startup pre-warm. Debug binding export removes generator-produced trailing spaces without changing line endings. |
| `src-tauri/src/cli.rs` | CLI flags for legacy transcription benchmarking, symmetric app-managed file conversion with comprehensive one-off TTS settings overrides and provider-aware validation, TTS History operations, and local TTS lifecycle management. |
| `src-tauri/src/shortcut.rs` | Multi-engine shortcut bindings (Tauri/rdev/HandyKeys); Astra fallback chain, cooldown, profile-choice and status commands; transcribe keys, CLI and remote control go through the upstream coordinator in `platform_shortcuts` on every platform (busy input rejected unless `queue_recording_during_processing`; a queued start is dropped on a recent tray error or open Preview), lazy foreground-app profile resolution for main-Transcribe push/toggle semantics when enabled, Task Scheduler autostart with administrator privileges command, tray icon blinking configuration commands, live preview geometry persistence commands, preview action settings commands, preview delete-last-word global hotkey sync. |
| `src-tauri/src/clipboard.rs` | Clipboard behavior. Streaming clipboard sessions are operation-scoped and serialized through the actual restore. `paste_stream_chunk_for_recording(text, app, operation_id)` resolves the recording's own captured output settings; missing settings return `Err` once another operation owns the session, while the still-current operation retains its uncaptured fallback. Clipboard-backed paste keeps each transcription value available for a 200 ms post-shortcut consumer grace before another chunk or the user's original multi-format clipboard may replace it. Selection-copy capture reuses the same Windows multi-format backup/restore with text fallback. Live-stream trailing whitespace policy: non-Preserve modes hold each chunk's trailing whitespace in the operation session (before the protected-window redirect), prepend it to the next chunk and resolve it once in `complete_dictation_output`; never send Backspace. |
| `src-tauri/src/input.rs` | Selection capture utilities. |
| `src-tauri/src/tray.rs` | Custom tray menu and tray icon blinking animation (0.5–10 Hz) alternating between Idle and Recording states during processing and recording with queue-overload protection. Errors routed through `show_error_overlay_internal` set a last-error flag: the idle icon becomes `tray_error.png` and the tooltip gets the short category text for 8 s or until the next recording starts. The "Cancel" item also shows while a finished live-dictation remainder waits for its window (`live_output_buffer::has_waiting_remainder`). |

### Backend Support

Windows elevated-window clipboard fallback is controlled per profile by
`ProfileOutputSettings.copy_on_elevated_window`, default off. When enabled,
completed clipboard-backed output copies the full transcript for manual Ctrl+V
instead of restoring the previous clipboard. The captured history policy still
applies; manual copying reports undelivered text and never sends auto-submit.
Streaming cleanup records successful clipboard writes even when the subsequent
keystroke fails, so disabled fallback still restores the saved clipboard formats.
Manual copying respects the opening-key gate and the protected live target before
discarding a stream buffer. Delivery errors retain their first chunk failure
reason; frontend feedback localizes the administrator-window/manual Ctrl+V notice
without exposing raw errors. Repaste and CLI paste use the same notice classifier.
Gemini and Reson8 chunk insertion failures stay on the output session's final
delivery path instead of raising remote-transcription overlays while recording.

Linux Shift+Insert writes both CLIPBOARD and PRIMARY. PRIMARY is backed up lazily
for streaming, and restored even when KeepTranscription retains CLIPBOARD or its
restoration fails. Restoration skips changed, cleared or unreadable selections;
failed PRIMARY preparation prevents the shortcut from pasting stale user text.
Existing clipboard delays, consumer grace, defaults and other platforms remain
unchanged. Native Wayland support is required on Wayland; X11 is not a fallback.

| File | Current State |
| --- | --- |
| `src-tauri/src/commands/mod.rs` | Exports custom commands. |
| `src-tauri/src/managers/mod.rs` | Exports custom managers, including live sound transcript state. |
| `src-tauri/src/managers/live_sound_transcription.rs` | Live Sound page runtime state, transcript events, and speaker-segment payloads. |
| `src-tauri/src/audio_toolkit/mod.rs` | Includes `encode_wav_bytes()`. |
| `src-tauri/src/audio_toolkit/audio/utils.rs` | WAV encoding utils. |
| `src-tauri/src/audio_toolkit/audio/recorder.rs` | Audio capture stream logic, including Windows output loopback support, optional single-channel microphone capture for multi-input interfaces, and a one-shot readiness acknowledgement after the first real audio chunk enters the active pipeline. |
| `src-tauri/src/managers/audio.rs` | Routes recordings between mic capture and Windows output loopback for live sound, applies microphone channel changes only while idle, includes local-only release-tail buffering, and generation-guards asynchronous first-sample readiness against late Stop/Cancel work. |
| `src-tauri/src/managers/transcription.rs` | Local STT runtime, including thread-safe on-demand transcribe.cpp initialization, batch/native streaming and per-model latency presets, transcribe-rs backend updates, Canary support, Whisper/ORT accelerator selection wiring, x64-on-Windows-ARM CPU fallback for GGML backends, and GigaAM v3 on the non-legacy API. The first transcribe.cpp model load must pass the same cached initialization guard used by startup pre-warm. |
| `src-tauri/src/audio_feedback.rs` | Recording feedback plus the independent result-ready cue played only after successful normal-dictation delivery. A single worker owns and reuses the output stream; keep CPAL stream creation, playback, and destruction on that worker for macOS/Linux `!Send` compatibility. |
| `src-tauri/src/commands/file_transcription.rs` | Soniox async integration overrides and diarized speaker-session handling. |
| `src-tauri/src/settings.rs` | Also stores saved diarization speaker-name set profiles for file transcription. |
| `src-tauri/src/shortcut.rs` | Includes persisted setting update commands for diarization speaker-name sets. |
| `src-tauri/src/managers/soniox_stt.rs` | Soniox language handling. |
| `src-tauri/src/managers/soniox_realtime.rs` | Soniox live language/previews plus speaker-aware live page updates. |
| `src-tauri/src/managers/deepgram_realtime.rs` | Deepgram live preview/finalize flow plus speaker-aware live page updates. |
| `src-tauri/src/utils.rs` | Central cancellation path. |
| `src-tauri/Cargo.toml` | Extra crates (`keyring`, `reqwest`, `axum`, etc). |
| `src-tauri/build.rs` | Also verifies, extracts, and statically compiles the vendored official Xiph libopus release without build-time network access. |
| `src-tauri/resources/default_settings.json` | Default settings for fork. |

### Frontend Settings UI

| File | Current State |
| --- | --- |
| `src/components/icons/index.ts` | Exports icons. |
| `src/components/settings/advanced/AdvancedSettings.tsx` | Extra startup/paste toggles and local accelerator settings entry point. |
| `src/components/settings/browser-connector/BrowserConnectorSettings.tsx` | Extension/screenshot UI. |
| `src/components/settings/general/GeneralSettings.tsx` | Fork settings layout. |
| `src/components/settings/AudioFeedback.tsx` | Separate controls and user guidance for recording start/stop sounds and the result-ready cue. |
| `src/components/update-checker/UpdateChecker.tsx` | Installed builds use the Tauri updater; portable builds are detected by the backend and receive a direct link to AivoRelay's signed x64 MSI asset. Keep `portableInstaller.ts` aligned with release asset naming. |
| `src/components/settings/user-interface/UserInterfaceSettings.tsx` | Soniox live preview UI. |
| `src/components/Sidebar.tsx` | Navigation for fork settings. |
| `src/hooks/useSettings.ts` | Fork settings hooks. |
| `src/components/settings/remote-stt/RemoteSttSettings.tsx` | Profile-aware cloud STT settings, provider-scoped key status, guarded credential editing and shared provider tuning. Context changes clear typed keys and reject stale key-status responses. Astra's collapsed fallback rules editor displays route readiness and remaining cooldown, and preserves the legacy API selection until the chain is edited. |
| `src/components/settings/TranscriptionProfiles.tsx` | Provider-aware languages, a standalone application-aware settings disclosure that starts collapsed while disabled, stays expanded while enabled unless manually closed, and exposes a collapsed enabled-status indicator; a lazy-loading master toggle; per-profile automatic executable/title/path rules; consistent Default/custom profile LLM post-processing controls; and route-aware availability guidance. Custom profile cards use shared name sorting, with Default pinned first and the saved profile order preserved. |
| `src/components/settings/transcribe-file/TranscribeFileSettings.tsx` | File transcription UI, including diarization speaker-name set profiles, multi-file drops into the persistent batch queue, and shared add-time request snapshots. |
| `src/components/settings/TranscriptionSystemPrompt.tsx` | Prompt limits handling. |
| `src/components/settings/TranslateToEnglish.tsx` | Soniox/Deepgram-aware UI state. |
| `src/components/settings/models/ModelMetadataPanel.tsx` | Downloaded-model metadata plus native live-output and per-model streaming-latency controls. |
| `src/components/settings/history/HistorySettings.tsx` | History list with grouped audio playback so only one recording can play at a time; Astra history shows actual route attempts and fallback transitions. |
| `src/components/ui/AudioPlayer.tsx` | Reusable audio player with optional group-level exclusive playback coordination. |
| `src/lib/constants/languages.ts` | Custom profile languages. |
| `src/stores/settingsStore.ts` | Store for fork settings, including invoke-based handlers for fork-only settings before bindings regeneration. |
| `src/stores/transcribeFileStore.ts` | Holds editable diarization speaker cards and bulk profile-apply helpers. |
| `src/i18n/locales/en/translation.json` | EN strings. |
| `src/i18n/locales/ru/translation.json` | RU strings. |
| `src/i18n/locales/zh/translation.json` | ZH strings, including Astra fallback rules and history route labels. |
| `src/bindings.ts` | Generated Tauri bindings, including live preview geometry helpers. Never edit manually; the debug export hook normalizes trailing whitespace. |

### Other Fork-Differing Files

| File | Current State |
| --- | --- |
| `src/App.tsx` | Fork specific event listeners. |
| `src/components/model-selector/ModelSelector.tsx` | Soniox/Deepgram behavior support. |
| `src/components/onboarding/Onboarding.tsx` | Remote STT wizards; the skip-wizard button sits in a non-scrolling header on every step (`RemoteSttWizard` repeats it inside the modal). |
| `src/overlay/RecordingOverlay.tsx` | Extended error/sending states plus a first-sample-aware arming state that keeps reactive visuals dormant until capture is actually flowing. |
| `src/overlay/RecordingOverlay.css` | Styles for error state and the theme-compatible, reduced-motion-safe capture-arming pulse. |
| `src/overlay/RecordingOverlayStatusIcon.tsx` | Custom-overlay status icon frames (capsule, bare, ring, tile, live dot, glass orb, flipping coin), shared by the overlay and the settings preview. `resolveRecordingOverlayStatusIconStyle` maps Auto to a frame by material. |
| `src/overlay/RecordingOverlayDepthLayers.css` | Pseudo-3D overlay layers (horizon grid, warp stars, tunnel rings, spiral galaxy, dot swell, gyroscope, holo globe, ringed planet, plasma orb) and the CSS of the carousel and twisted-ribbon bars: perspective-shaped CSS animations of transform and opacity only, with resting poses for reduced motion. The ringed planet draws its ring twice, clipped to the far and near halves around the planet, instead of depth sorting. The 3D bar styles live in `RecordingOverlayBars.tsx` (pillars, marbles, carousel, and ribbon animate transforms; cubes project and light SVG faces per frame; the ridgeline builds each sampled ridge once and only transitions its group transform). Pillar, marble, and cube lane widths must match `recording_overlay_default_width` in `overlay.rs`; ridgeline, carousel, and ribbon use the plain bar track width. |
| `src/overlay/RecordingOverlayCinematicLayers.tsx` | Cinematic backgrounds (aurora curtain, neon rain, kintsugi) and centerpieces (black hole, jellyfish), with their CSS next to it. The five SVG bars (lightning, neon tube, ink brush, flame, VU meter) live in `RecordingOverlayCinematicBars.tsx` and use the plain bar track width; `visualizerMotion.ts` holds the level smoothing they share with `RecordingOverlayBars.tsx`. |
| `vite.config.ts` | Multi-entry target for live preview and the lazy TTS playback overlay. |

## Linux and macOS

See [[.AGENTS/non-windows-platforms|non-windows-platforms.md]].

## Other Context Files

| File | Purpose |
| --- | --- |
| `TESTING.md` | Windows backend testing commands, harness notes, and documented test areas. |
| `src-tauri/src/llm_client.rs` | LLM API client; SSE streaming with first-token time and a non-streaming retry when a provider or model rejects `stream`; Extended Thinking off walks the reasoning levels per model (`llm_reasoning.rs`: OpenRouter metadata, learned modes in settings). |
| `src-tauri/src/managers/model.rs` | Local model definitions (`EngineType`), including transcribe.cpp catalog/capability metadata, latency-tuning family classification, custom GGUF discovery, Canary metadata, and GigaAM v3 directory-format migration. |
| `src-tauri/src/managers/gguf_meta.rs` | GGUF metadata parser used to infer local transcribe.cpp model compatibility and capabilities. |
| `src-tauri/src/managers/model_capabilities.rs` | Capability probe layer for catalog/custom transcribe.cpp models. |
| `src-tauri/src/commands/models.rs` | Model command surface, including available models, downloads, local model rescan, and `get_active_gpu_vram_status`. |
| `src/components/footer/VramMeter.tsx` | Frontend VRAM meter UI. |
| `src/components/footer/Footer.tsx` | Footer integration for VRAM meter. |
| `src/components/RenderCrashBoundary.tsx`, `SilentCrashBoundary.tsx`, `src/lib/frontendErrorLog.ts` | Every window logs render crashes, uncaught errors, and unhandled rejections to `aivorelay.log` (`log:allow-log`). The main window shows a crash card per settings section or for the whole window (with the updater); other windows render nothing, and command confirm / region capture close themselves. CI uploads hidden frontend sourcemaps as the `<prefix>-<target>-sourcemaps` artifact (90 days); `AIVORELAY_SOURCEMAPS=1 bun run build` regenerates them from a tag into `dist-sourcemaps/`. |
| `src-tauri/resources/models/gigaam_vocab.txt` | Bundled GigaAM vocab resource for migrating old single-file installs to the transcribe-rs 0.3.x directory layout. |

## Browser Connector Bundle

- The desktop app now ships a tracked browser-extension archive at `src-tauri/resources/browser-connector/aivorelay-extension.zip`.
- This zip is a normal bundled resource so GitHub Actions can include it without needing the sibling `AIVORelay-relay` repo at build time.
- The connector has no shared default password. On startup, the desktop app replaces missing or legacy shared credentials with a unique random secret before the server can accept connections.
- The connector settings page exports this zip into an unpacked folder for `chrome://extensions -> Load unpacked`, then patches that exported copy with a per-export `manifest.key`, derived Chrome extension ID, exact `chrome-extension://<id>` connector origin, and a new generated connector password. An unprovisioned Relay source checkout cannot connect until the user enters the app's password.
- Connector password transitions accept both the current and pending password until the extension sends `password_ack`. A pending password never expires; it is kept until acknowledged or replaced by another change.
- To refresh the bundled zip after changing the extension repo, run `.AGENTS/rebuild-browser-connector-bundle.ps1` locally.
- The script copies only the runtime extension files from the sibling `AIVORelay-relay` repo and excludes `.git`, docs, demos, and other non-runtime files.
