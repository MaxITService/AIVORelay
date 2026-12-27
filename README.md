# AivoRelay
[![Hits](https://hits.sh/github.com/MaxITService/AIVORelay.svg?style=flat)](https://hits.sh/github.com/MaxITService/AIVORelay/)

![large_logo](Promo/large_logo.jpg)
AI Voice Relay

![AivoRelay Main Window](Promo/Main_window.png)

> 🎙️ AI-powered voice-to-text with smart integrations for Windows  
> A fork of [cjpais/Handy](https://github.com/cjpais/Handy) with additional features

> ## 📥 **[Download AivoRelay](https://github.com/MaxITService/AIVORelay/releases/latest)** — Get the latest release!

> 🛒 **[Microsoft Store Version](https://apps.microsoft.com/detail/9ppfkfh2zn1l)** — This is the official Microsoft Store listing. Store releases may be published less frequently than the desktop application available here on GitHub, but they do not require administrator rights to install, are signed by Microsoft, and are verified by Microsoft before release.

## ✨ Key Features

[Settings guide with screenshots](docs/settings/README.md)

### Place cursor anywhere, press hotkey, speak, and watch your text appear in place!

Of course, basic speech-to-text, all that upstream can do. Lots of models: cloud, local, languages auto pick up, etc.
If you use local speech-to-text models, then app is local and free. No data goes outside. If you use any cloud models, data goes outside.
Then after speech-to-text model produced text, it can be processed by LLM model (this is handled via API to the server of your choice).
And also there are some other processings that can be made, like replacing any text by regular expression or some minor form of post processing.
Then there are some additional features that you might want to use or not: like relaying your text to the ChatGPT, running commands, making text out of audio files, recording computer audio as text and so on. The app is complex but capable and you can make it simpler by not using some features.

[Detailed guide](docs/settings/speech.md#first-dictation)

### 🎙️ GPT-6.3 Astra Speech-to-Text

Dictate with OpenAI's GPT-6.3 Astra, which takes audio natively: it catches even the slightest whisper and handles accents well. Use it with your ChatGPT sign-in through the Codex app, an OpenAI key or OpenRouter; optional Fast mode and per-profile prompts (with `${language}`, `${custom_words}` and `${current_app}` variables). Gemini 4 Neon and Gemini Helium are audio models too, sharing that system prompt: use your Antigravity sign-in through the `agy` CLI (no API key; optional fallback to your Google, Vertex AI, Vercel AI Gateway and OpenRouter keys), or one of those keys directly (Vertex AI is untested; Vercel needs purchased credits), for finished recordings and files up to 7 minutes (no live text, translation, timestamps or speaker labels).

**Setup:** Models

[Detailed guide](docs/settings/models.md#gpt-63-astra)

### 🎚️ Transcription Profiles

Quick-switch between language, prompt, and LLM post-processing presets with dedicated shortcuts: switch the currently active profile or assign each profile its own hotkey!

#### What Are Profiles?

Profiles let you create different transcription configurations and switch between them instantly. Perfect for:

- **Multilingual users** — Switch between English, Russian, Finnish, etc.
- **Different use cases** — One profile for dictation, another for code comments
- **Application-aware workflows** — Automatically use a profile when the main Transcribe shortcut is pressed in a matching executable, window title, or install path
- **Translation workflows** — Speak in one language, output in another + auto switch language with Windows language!
- **Everything you can imagine!** — Seriously, you can invent so many uses!

#### Profile Settings

![Profile Settings](Promo/profiles.png)

Enable **Different applications to use different profiles** under your profiles list
to attach automatic application rules (such as `code.exe`, `title:Microsoft Teams`,
or `path:*\Microsoft Office\*`) to each custom profile. When disabled, this feature
runs with zero background overhead (lazy loading). When enabled, you can also display
a sleek chip with the detected application directly in the recording overlay. Rules
are evaluated only when the main Transcribe shortcut starts; an explicit per-profile
shortcut always keeps its assigned profile, and an unmatched application keeps your
manually active profile.

#### LLM Post-Processing Override

Each profile can override the global LLM post-processing settings:

- **Enable/Disable** — Turn LLM processing on/off per profile
- **Custom Prompt** — Use a different prompt than the global one
- **Custom Model** — Use a different LLM model per profile

**Example:** Create a "Finnish Translation" profile that takes any language input and outputs Finnish text via LLM.
#### The `${output}` Variable

When writing LLM prompts, use `${output}` as a placeholder for the transcribed text:

```
Translate this to Finnish: ${output}
```

**How it works:**

1. You speak → "Hello, how are you?"
2. STT transcribes → "Hello, how are you?"
3. `${output}` is replaced → "Translate this to Finnish: Hello, how are you?"
4. LLM processes → "Hei, mitä kuuluu?"

#### Shortcuts

Assign key combinations to the following actions:

| Shortcut                        | Action                                           |
| ------------------------------- | ------------------------------------------------ |
| **Main Transcribe**   | Use an automatic application match, or fall back to the active profile |
| **Cycle Profile**               | Switch to the next active profile in cycle              |
| **Per-Profile Shortcuts**       | Each profile can have its own dedicated shortcut if you don't want to cycle profiles but use all at once |


#### Default Profile

The "Default Profile" uses your global settings (Speech / Mic). It cannot be deleted but can be customized or set as active.

**Setup:** Transcription Profiles

[Detailed guide](docs/settings/speech.md#profiles)

[Set up a profile for each app](docs/features/app-profiles.md)

### 🔊 Text to Speech (App can also do that!)

**Read text aloud or turn complete documents into narrated MP3, Opus, or WAV files.** AivoRelay can speak clipboard or selected text in most Windows applications and convert `.txt` and `.md` documents to audio with cloud, Windows, or optional local voices. Cloud services receive the supplied text and set their own pricing; Windows voices and local models keep synthesis on the device.

You do not need to understand every setting to begin. AivoRelay includes ready-made presets for every TTS provider and automatically opens the recommended preset the first time you select a provider on each TTS page.

The collapsed voice gallery on both TTS pages includes locally playable Opus samples with their provider, model, voice, and synthesis settings. Applying a card restores those exact voice settings without changing the selected output format or spending API credits on the preview.

#### Speak selected text

1. Open **Speak selected text** in the sidebar.
2. Choose a provider. Its recommended preset is loaded automatically the first time; you can select a different preset later.
3. Add an API key if the selected cloud provider requires one. Windows voices and the unofficial Microsoft Read Aloud integration do not require a key; local models keep synthesis on the device after installation.
4. Assign a keyboard shortcut under **Actions**. Other settings can stay at their defaults.
5. Select text in a supported application and press the shortcut to hear it.

#### Text file to MP3, Opus, or WAV

Open **Text file to mp3** in the sidebar to convert one or more `.txt` or `.md` documents, scan folders with optional subfolders, or automate a watched folder. Long documents are split at natural boundaries, and interrupted jobs can resume from saved progress. Optional AI cleanup may send text to the configured LLM and incur provider costs. Existing outputs are never overwritten.

Available choices include Soniox, Deepgram, OpenAI, OpenAI-compatible custom servers, Murf AI (Falcon 2.1 and Gen2), ElevenLabs (Eleven v3 and Multilingual v2), Cartesia Sonic 3.6, Windows installed voices, the unofficial Microsoft Read Aloud integration, and optional local Qwen or Kokoro models. File conversion and interactive speech keep separate active settings while sharing saved presets.

[Detailed guide](docs/settings/speak.md)

### 📺 Live Preview (only if you want it)

See your transcription in real-time in a separate, customizable, always-on-top window.

- **Real-time stream** — View final and interim results as you speak.
- **Customizable** — Adjust opacity, colors, theme, and positioning.
- **Smart Positioning** — Can follow your mouse cursor or stay in a fixed corner.
- **Hotkey Controls** — Assign shortcuts to toggle visibility or trigger actions.

**Setup:** User Interface → Live Preview
![Live Preview](Promo/preview_window.png)

[Detailed guide](docs/settings/interface.md#live-preview)

### 🔴 Soniox Live Transcription

Real-time speech-to-text streaming — see your words appear as you speak!

![Soniox Live Transcription](Promo/soniox-api.gif)

- **Live streaming** — Words appear instantly during speech
- **Language hints** — Guide recognition with expected languages  

**Setup:** Models

[Detailed guide](docs/settings/models.md#soniox)

### 🌐 Deepgram Support for live transcription

Use Deepgram for fast cloud transcription, including live speech-to-text.

- **Regular or live use** — Works for standard recording and live transcription
- **Flexible tuning** — Adjust settings for speed and accuracy
- **Speaker diarization** — Can label different speakers in audio file transcription

**Setup:** Models

[Detailed guide](docs/settings/models.md#deepgram)

### 🎧 ElevenLabs Scribe v3 Live (speech-to-text)

Use ElevenLabs for realtime dictation and Live Monitor.

- **Live streaming** — Interim and finalized speech over WebSocket (`scribe_v3_live`)
- **Live Monitor speaker diarization** — Separates speakers in real time
- **Files and recordings** — Completed recordings and file transcription use `scribe_v3` with word-level timestamps for Text, SRT, and VTT
- **Custom Words** — Sent as keyterms for live use, recordings, and files (up to 100 terms); also applied locally after recording or file transcription
- **Transcript options** — Optional toggles for removing filler words, writing numbers as digits, tagging sounds like (laughter), and asking ElevenLabs not to keep your data (zero retention, Enterprise plans only)
- **One saved key** — The same ElevenLabs key works for speech-to-text and text-to-speech, or choose a different one for each

**Setup:** Models

[Detailed guide](docs/settings/models.md#elevenlabs)

### 🤖 AI Replace Selection

Voice-controlled text editing — select text, speak instruction, get AI-transformed result.

- Select code → say "add error handling" → improved code replaces selection
- Select paragraph → say "make it shorter" → condensed version
- Empty field + "no selection" mode → say "write a greeting email" → generated text
- Works in any Windows application

![AI Replace](Promo/ai-replace.gif)

In the demonstration above, first I ask to solve the mathematical task, and then to translate text to Finnish.

**Setup:** AI Replace

[Detailed guide](docs/settings/ai-replace.md)

### 🎙️ Automatic Preferred Microphone Selection

If you frequently connect different headsets, USB microphones, or docking stations, you can give one preferred microphone priority whenever it is available. This is also useful with Windows Remote Desktop, where your redirected microphone may appear under a different name—often **Remote Audio**—instead of the microphone you normally use.

AivoRelay checks the available input devices before every recording, automatically switches to the matching preferred microphone while it is present, and falls back to your last manually selected microphone when it disappears.

Set a case-insensitive microphone name mask such as `Remote Audio` (wildcards `*` and `?` are also supported). The check runs only when recording starts, with no background device polling.

![Automatic Microphone Selection](Promo/aivorelay_AutoMicSelection.png)

**Setup:** Speech / Mic → Automatic Microphone Selection

[Detailed guide](docs/settings/speech.md#automatic-microphone-selection)

### 📤 Send to ChatGPT / Claude (Browser Connector)

Voice-to-AI bridge via the [AivoRelay Connector](https://github.com/MaxITService/AivoRelay-relay) browser extension — post your voice transcriptions, selected text, and screenshots directly into web AI chats (ChatGPT, Claude, Perplexity, Gemini, Grok, etc.) without manual copy-pasting.

- **Easy app-driven setup** — AivoRelay can unpack/export the extension right from the app.
- **Generated password** — The app creates and manages the connector password for you automatically.
- **CORS-ready local bridge** — Built-in local web server connects securely on `http://127.0.0.1:38243` (configurable port).
- **Built-in screenshots** — Native screen region capture overlay (no external tools required) or optional tools like ShareX.

![How it works](Promo/How_it_works.png)

| Mode                   | Input                  | What AI chat receives     |
| ---------------------- | ---------------------- | ------------------------- |
| **Voice only**         | Speak your question    | Your transcribed question |
| **Voice + Selection**  | Speak + selected text  | Question with context     |
| **Voice + Screenshot** | Speak + screen capture | Question with image       |

**Examples:**

- Say "what is recursion" → AI chat gets your question
- Select error log, say "why is this failing" → AI chat gets question + the log
- Capture chart, say "explain this" → AI chat gets question + screenshot

#### Extension Setup

1. Open **Browser Connector** in settings — enable the connector and export the bundled extension (a secure password is generated automatically).
2. Install / load the [AivoRelay Connector](https://github.com/MaxITService/AivoRelay-relay) extension in Chrome, Edge, Brave, or other Chromium browsers (via `chrome://extensions` → *Developer mode* → *Load unpacked*).
3. Open ChatGPT, Claude, Perplexity, or another supported AI chat in a browser tab.
4. Click the extension icon in your browser toolbar → **"Bind to this tab"** (connects to `http://127.0.0.1:38243`).
5. Configure your desired shortcut keys under **Actions** to send voice, selections, or screenshots directly into the active tab!

**Setup:** Browser Connector

[Detailed guide](docs/settings/connector.md)

### 📺 Live Monitor

Capture live audio from your computer speakers (loopback), microphone, or both to stream a real-time transcript right inside AivoRelay without typing into other apps. Supports speaker diarization with compatible cloud providers (Gemini Live, Soniox, Deepgram, ElevenLabs Scribe v3 Live).

![Live Monitor](Promo/live-sound-transcription.png)

**Setup:** Live Monitor

[Detailed guide](docs/settings/live-monitor.md)

### 📁 Transcribe Audio Files (with diarization for supporting API providers)

Drag and drop audio files to get a transcript.

- Supports WAV, MP3, OGG, M4A, FLAC, WebM, and MP4, MKV, MOV, M4V video (audio track only)
- Outputs Text, SRT (Subtitles), or VTT (Reson8 supports Text only)
- Uses your local or cloud models (including Gemini, Soniox, Deepgram, ElevenLabs, Reson8)
- Deepgram can label different speakers in multi-speaker recordings

**Setup:** Transcribe File

[Detailed guide](docs/settings/transcribe-file.md)

### ✏️ Text Replacement

Automatically fix transcription errors and apply formatting rules.

| Feature                 | Description                                                          |
| ----------------------- | -------------------------------------------------------------------- |
| **Find & Replace**      | Simple text substitution with special character support (`\n`, `\t`) |
| **Case Insensitive**    | Toggle to match "Hello" and "hello" as the same                      |
| **Regular Expressions** | Advanced pattern matching with capture group support (`$1`, `$2`)    |

**Examples:**

- Fix typos: `teh` → `the`
- Remove repeated words: `\b(\w+)\s+\1\b` → `$1` (regex)
- Add paragraph breaks: `.\n` → `.\n\n`

Applied after LLM post-processing, so you get the final word on the output!

**Setup:** Text Processing

[Detailed guide](docs/settings/text-processing.md#text-replacement)

### 🔠 Custom Words (Fuzzy Matching)

Automatically recombine and fix complex terms split by speech-to-text (e.g., "Chat G P T" → "ChatGPT") using fuzzy n-gram matching.

**Setup:** Text Processing → Custom Words

[Detailed guide](docs/settings/text-processing.md#custom-words)

### 🧹 Audio Clean-Up & Smart Prompts

Automatically filter out filler words and stutters from transcriptions. Enhance LLM templates with dynamic context variables like `${current_app}` and `${time_local}`!

[Detailed guide](docs/settings/text-processing.md#audio-clean-up)

### 🔠 Smart Decapitalize After Edit

Avoid unwanted capitalization when continuing a sentence after a manual correction.

![Smart Decapitalize](Promo/Backspace-handling.png)

AivoRelay passively monitors your "edit" key (default: **Backspace**). If you press it to correct a transcription and then resume speaking, the next inserted text chunk will automatically start with a **lowercase** letter. This prevents the system from starting a new "sentence" with a capital letter when you are actually in the middle of a sentence.

- **Non-Blocking** — Uses a passive listener, so your edit keys work exactly as usual.
- **One-Shot Trigger** — The logic fires only once after a correction and then resets.
- **Configurable Timeout** — Set how long the "resume" window remains active after your edit.
- **Real-time Support** — Works seamlessly with Soniox Live transcription and standard modes.

**Setup:** Text Processing → Decapitalize After Manual Edit

[Detailed guide](docs/settings/text-processing.md#decapitalize-after-manual-edit)

### ☁️ Cloud STT Option

Use GPT-6.3 Astra, Gemini 4 Neon, Gemini Helium, Gemini 3.5 Transcribe, Gemini Live (via Google Direct or Vercel), Soniox, Deepgram, ElevenLabs Scribe v3 Live, Reson8 (Rumble-2), Groq, or other OpenAI-compatible APIs — or keep using local Whisper. Your choice!

- Fast cloud streaming with Gemini Live, Soniox, Deepgram, ElevenLabs, and Reson8
- No GPU? Use fast cloud APIs
- Have a powerful GPU? Run locally for privacy
- Switch between providers anytime

**Setup:** Models

[Detailed guide](docs/settings/models.md#local-or-cloud)

---
### 🗣️ Voice Command Center (Dangerous! Do not use)

Execute PowerShell scripts with your voice. Pre-write scripts... or make LLM write them on the fly (confirmation dialog window appears, you can cancel)

- Say "lock computer" → Locks Windows
- Say "open notepad" → Opens Notepad
- **Somewhat safe:** Always shows confirmation before running
- **Smart:** If no command matches, use AI to generate a script on the fly (e.g., "open Chrome and go to YouTube")

**Setup:** Voice Commands

[Detailed guide](docs/settings/voice-commands.md)

## 🚀 Quick Start

1. Download from [Releases](https://github.com/MaxITService/AIVORelay/releases)
2. Install and run AivoRelay
3. Press `Ctrl+F8` — hold to record, release to transcribe!

---

## 📋 Platform Notes

For Linux input and shortcut troubleshooting, see the [Ubuntu GNOME Wayland guide](docs/troubleshooting/ubuntu-26-04-gnome-wayland/README.md). The guide describes input permissions, ydotool, and the fork's shortcut settings.

To opt into native Wayland with the AppImage, launch it with
`AIVORELAY_GDK_BACKEND=wayland ./AivoRelay.AppImage` (replace the filename with
your downloaded AppImage). Its launcher forces X11 by default, so setting
`GDK_BACKEND` alone does not override it.

## This extension has only been built and tested for Windows. If you need other platforms, Handy can do it but without additional features.

## 🔧 Original Features of upstream app "Handy"

All original Handy features remain available:

- Local Whisper transcription with multiple model sizes
- Voice Activity Detection (VAD)
- Global keyboard shortcuts (two engines: Tauri for performance, rdev for CapsLock/NumLock support — see Debug settings)
- Push-to-talk mode
- LLM post-processing
- Transcription history

---

## 📄 License

MIT License — NO WARRANTIES.

Bundled and optional runtime components are listed in
[Third-Party Licenses](THIRD_PARTY_LICENSES.md).

---

## 🎙️ Recording Control CLI

With AivoRelay already running, invoke the same executable to control dictation
without opening or focusing its settings window:

```powershell
AivoRelay.exe recording start
AivoRelay.exe recording start --post-process
AivoRelay.exe recording stop
AivoRelay.exe recording toggle
AivoRelay.exe recording toggle --post-process
AivoRelay.exe recording cancel
AivoRelay.exe transcript clipboard
AivoRelay.exe transcript paste
AivoRelay.exe transcript paste --method ctrl_shift_v
```

Repeated `start` and `stop` are safe: starting while recording and stopping while
idle do nothing. Start uses the manually selected transcription profile; stop
preserves the active recording's profile, settings, and output mode, including
recordings started by a profile shortcut. Start/stop/toggle do nothing while
microphone startup/cleanup is in progress, or while processing unless the Advanced
setting Queue Next Recording is on: then start queues the next recording, stop
withdraws it, and toggle flips it. Cancel uses the app's existing cancellation.

Transcript commands use the latest completed dictation retained in History,
prefer its post-processed text, and skip empty results. Paste uses the saved
clipboard and auto-submit settings. `--method` overrides only that invocation;
supported methods are `ctrl_v`, `ctrl_shift_v`, `shift_insert`, `direct`, and
`none` (hyphenated spellings are also accepted).

The existing `--toggle-transcription`, `--toggle-post-process`, and `--cancel`
flags remain available. When AivoRelay is running, commands are forwarded to it
and the caller exits after delivery without an execution acknowledgement.
`recording start`, `recording toggle`, and the legacy toggle flags also start
recording after launching AivoRelay. Other commands only launch the app if no
instance is running. Structured recording and transcript commands do not support
`--json`.

## ⌨️ File Conversion CLI

AivoRelay exposes the same two app-managed file workflows in the current
terminal:

- [Audio file → text or Markdown](CLI-SPEECH-TO-TEXT.md)
- [Text or Markdown → MP3, Opus, or WAV (TTS file-conversion CLI)](CLI-TEXT-TO-SPEECH.md)

Provider credentials and detailed conversion behavior remain configured in
the matching app settings pages.

---

## [Additional Features](docs/features/README.md)

- [Different dictation profiles for different apps](docs/features/app-profiles.md)
- [Bluetooth headset and media shortcuts](docs/features/headset.md)
- [Auto-stop on silence](docs/features/silence.md)
- [Spoken stop phrases](docs/features/stop-phrase.md)
- [Draw on Screen while Talking](docs/features/draw.md)
- [Smart Spacing & Capitalization](docs/features/spacing.md)
- [Recover cancelled recordings](docs/features/cancelled.md)
- [Reduce memory use in the tray](docs/features/memory.md)
- [Standard, lightweight and tray-only indicators](docs/features/overlay.md)
- [Dictation without WebView](docs/features/dictation-only.md)
- [Send Astra audio while recording](docs/features/astra-upload.md)
- [When Codex stays running](docs/features/codex.md)
- [Custom prompt variables](docs/features/variables.md)
- [Skip AI editing for short dictations](docs/features/short-dictations.md)
- [Test an LLM connection](docs/features/connection.md)

---

## Other languages

- [简体中文 (Simplified Chinese)](docs/zh-CN/README.md)

---

## My projects

- [OneClickPrompts](https://github.com/MaxITService/OneClickPrompts) — reusable prompt buttons for AI chats.
- [Mouse & Key Studio](https://github.com/MaxITService/MouseKeyStudio) — Logitech device settings, button remapping and macros for Windows.
- [Console2Ai](https://github.com/MaxITService/Console2Ai) — send a PowerShell buffer to AI.
- [AI for Complete Beginners](https://medium.com/@maxim.fomins/ai-for-complete-beginners-guide-llms-f19c4b8a8a79) — an introductory guide to LLMs.
- [Ping-Plotter](https://github.com/MaxITService/Ping-Plotter-PS51) — a PowerShell ping plotting script.
- [Maxidian](https://github.com/MaxITService/Maxidian) — a single-file offline Obsidian-compatible Markdown editor for the browser (coming soon).
