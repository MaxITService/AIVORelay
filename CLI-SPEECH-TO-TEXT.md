# CLI Speech-to-Text File Conversion

Use AivoRelay's saved **Transcribe File** configuration to create a
plain-text or Markdown transcript from an audio file.

## Basic commands

```powershell
AivoRelay.exe --convert-file .\meeting.mp3 --output .\meeting.md
AivoRelay.exe --convert-file .\interview.wav --output .\interview.txt
```

Supported input formats are WAV, MP3, M4A, OGG, OGA, Opus, FLAC, WebM, MP4, MKV, MOV, and M4V (only the audio track of a video is used). The
output extension must be `.md` or `.txt`. When `--output` is omitted, AivoRelay
writes Markdown beside the input file.

The command uses the provider, credentials, model, language, diarization,
chunking (not for GPT-6.3 Astra, Gemini 4 Neon, or Gemini Helium, which reject files over 19.5 minutes for Astra and 7 for Gemini, including the key-less Antigravity sign-in route), and other
file-transcription options saved in the app. Configure file-specific behavior
under **Transcribe File** in the sidebar.

### Gemini 3.5 Transcribe

The CLI uses the active profile's Gemini language and Custom Vocabulary from
**Manage Profiles**, plus the saved file mode and diarization settings. CLI
output remains plain `.txt` or `.md`, so word timestamps are not requested.
The limit is 60 minutes normally or 30 minutes with Google Direct diarization;
Gemini diarization is unavailable through Vercel AI Gateway.

## Progress and automation

Human-readable progress is written to the current terminal. The completed
path and a short transcript preview are printed when conversion succeeds.

For scripts, add `--json`. Status text is suppressed and stdout contains one
final JSON object:

```powershell
AivoRelay.exe --convert-file .\meeting.mp3 --output .\meeting.md --json
```

Existing output files are never overwritten. The transcript is written to a
partial file and published atomically only after transcription succeeds.

## Dictation and transcript remote controls

You can also control dictation or reuse the latest completed transcript in an
already-running AivoRelay instance:

```powershell
AivoRelay.exe recording start
AivoRelay.exe recording start --post-process
AivoRelay.exe recording stop
AivoRelay.exe recording toggle
AivoRelay.exe recording toggle --post-process
AivoRelay.exe recording cancel
AivoRelay.exe transcript clipboard
AivoRelay.exe transcript paste
AivoRelay.exe transcript paste --method ctrl_v
```

`--method` accepts `ctrl_v` (`ctrl-v`), `ctrl_shift_v` (`ctrl-shift-v`),
`shift_insert` (`shift-insert`), `direct`, or `none`.

Legacy flags remain supported: `--toggle-transcription`,
`--toggle-post-process`, `--cancel`, and `--debug` (launches with verbose
logging). Remote controls cannot be combined with one another or with headless
conversion/benchmark flags, and structured `recording` / `transcript` controls
do not accept `--json`.

## Legacy benchmark command

`-f` / `--transcribe-file` remains the separate headless local-model benchmark
command for 16 kHz mono PCM WAV input. Use `--convert-file` for the app-managed,
multi-format file-transcription workflow described above.

```powershell
AivoRelay.exe --list-devices
AivoRelay.exe --transcribe-file .\sample.wav --model small --device-index 0 --repeat 3 --json
```

| Option | Behavior |
| --- | --- |
| `-f`, `--transcribe-file <WAV>` | Transcribe a 16 kHz mono PCM WAV file headlessly and exit |
| `--model <ID>` | Local model ID to load (default: currently selected app model) |
| `--list-devices` | List selectable whisper compute devices with their indices and exit |
| `--device-index <N>` | Hard-select the exact compute-device registry index printed by `--list-devices` (runtime ordering is not fixed) |
| `--repeat <N>` | Repeat transcription `N` times (`best_ms` reports the fastest run) |
| `--json` | Emit benchmark results as JSON |

See also [[CLI-TEXT-TO-SPEECH|CLI Text-to-Speech File Conversion]].
