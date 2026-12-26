# AivoRelay Help Section Notes

This document is the plain-language source for the Help page. It explains what
each settings page does and records the console commands that are already
documented for that task. It does not add or change commands.

## Short summary

AivoRelay turns speech into text when you press a shortcut. It can clean up
that text, replace selected text, read text aloud, transcribe files, monitor
computer audio, send text to a web chat through a Chrome extension, keep
history, and control how the app behaves.

Transcription is the name for turning speech into text. A local model works on
this computer. A cloud provider processes the recording online.

To find a setting, use the search above the sidebar and click a result.

## Smart Help

Smart Help gives beginners five direct starting points:

- **I want to set up my microphone and shortcut** — start the basic dictation setup.
- **I want to use a local model that turns voice into text** — keep processing on this computer.
- **I want to use an online provider that turns voice into text** — use a provider account and API key, with possible usage costs.
- **I want to read text aloud** — choose a voice and shortcut for selected text.
- **Something is not working** — open tests, logs, and diagnostic tools.

Each card explains what is needed and jumps to the matching Help section (which
includes a button for the related settings page).

## Contents

1. [[#1. Press a key. Speak. Text appears.|Press a key. Speak. Text appears.]]
   1. [[#Choose a local model or cloud provider.|Choose a local model or cloud provider.]]
   2. [[#Filter silence and tune voice detection.|Filter silence and tune voice detection.]]
   3. [[#Control advanced application behaviour.|Control advanced application behaviour.]]
2. [[#2. Speak naturally. AI cleans up the result.|Speak naturally. AI cleans up the result.]]
3. [[#3. Select text. Say what to change. It is replaced.|Select text. Say what to change. It is replaced.]]
4. [[#4. Select text. Save it or run a command.|Select text. Save it or run a command.]]
5. [[#5. Choose an audio or video file. Get text.|Choose an audio or video file. Get text.]]
6. [[#6. Play computer audio. See the words live.|Play computer audio. See the words live.]]
7. [[#7. Select text. Press a key. Hear it spoken.|Select text. Press a key. Hear it spoken.]]
8. [[#8. Choose text files. Get MP3, Opus, or WAV audio.|Choose text files. Get MP3, Opus, or WAV audio.]]
9. [[#9. Speak a command. AivoRelay performs it.|Speak a command. AivoRelay performs it.]]
10. [[#10. Dictate into a scratchpad and save notes.|Dictate into a scratchpad and save notes.]]
11. [[#11. Connect to an LLM chat open in Chrome via the separate extension.|Connect to an LLM chat open in Chrome via the separate extension.]]
12. [[#12. Add corrections once. Apply them automatically.|Add corrections once. Apply them automatically.]]
13. [[#13. Find your previous transcriptions.|Find your previous transcriptions.]]
14. [[#14. Compare models and audio settings side by side.|Compare models and audio settings side by side.]]
15. [[#15. Choose how results appear.|Choose how results appear.]]
16. [[#16. Test features and diagnose problems.|Test features and diagnose problems.]]

## 1. Press a key. Speak. Text appears.

In **Speech / Mic**, choose your microphone, then open **Default (Global)** to
set a model and shortcut. Press the shortcut and speak. For another setup, click
**Create New Profile**. In a profile, open **More → Key presses before and after
insertion**. Set **Press this key after recording ends, before insertion** to
open chat and **Press this key after insertion** to send text.

Console commands (controlling a running instance):

```powershell
AivoRelay.exe recording start
AivoRelay.exe recording stop
AivoRelay.exe recording toggle
AivoRelay.exe recording cancel
AivoRelay.exe transcript clipboard
AivoRelay.exe transcript paste --method ctrl_v
```

Legacy single-flag equivalents are also supported: `--toggle-transcription`,
`--toggle-post-process`, and `--cancel`. Structured remote controls cannot be
combined with `--json` or headless conversion commands.

### Choose a local model or cloud provider.

**Models** chooses where speech becomes text.

Local models run on your computer. They usually do not need an online account or
usage payments, but they need enough disk space, memory, and processing power.

Cloud/API providers run online. You usually need to sign in to the provider's
website or console, enable the service, create an API key, and usually add a
payment method or credits. Cloud providers may charge for each request. They can
have free plans with limits.

AivoRelay does not control provider prices. Check the provider's pricing and
usage limits before using it.

⚠️ **Warning:** Never share your API key. It is a secret code that can let
someone use your provider account and spend your money on API requests. If the
key is exposed, revoke it in the provider's console and create a new one.
Software or network problems can also cause API credits to be used unexpectedly.
Avoid adding large amounts of money to an API account, and set spending limits
or usage caps wherever the provider allows them.

Console commands: no direct command is documented for changing this setting.

### Filter silence and tune voice detection.

In **Speech Processing**, turn on **Remove silence**, choose the **Silence
removal engine**, and tune **Voice Detection Sensitivity** to trim silence
or reduce background noise and stuttering artifacts. Microphone input boost and
noise cancellation live in **Speech / Mic**.

Console commands: no direct command is documented for these settings.

### Control advanced application behaviour.

**Advanced** contains less common controls: startup, recording limits, muting, model
acceleration, hands-free stopping, drawing on screen while talking, and low-memory modes.

Console commands: no direct command is documented for these settings.

## 2. Speak naturally. AI cleans up the result.

An LLM is an AI text editor. **LLM Post Processing** can fix wording after
speech becomes text, skip short dictations, and reuse your own prompt variables.

Console commands (triggering dictation with post-processing):

```powershell
AivoRelay.exe recording start --post-process
AivoRelay.exe recording toggle --post-process
AivoRelay.exe --toggle-post-process
```

No direct command is documented for changing LLM post-processing settings.

## 3. Select text. Say what to change. It is replaced.

Select text, then say what you want changed. **AI Replace** returns replacement
text for the selection.

Console commands: this page has no direct console command in the current CLI
documentation.

## 4. Select text. Save it or run a command.

On Windows, **Send Selected Text** captures selected text with a shortcut, saves
it to Markdown or JSON (creating, appending, or overwriting files), and can
optionally run a custom command or script on the saved file.

Console commands: this page has no direct console command in the current CLI
documentation.

## 5. Choose an audio or video file. Get text.

Choose a supported audio or video file (WAV, MP3, M4A, OGG/OGA, Opus, FLAC, WebM, MP4, MKV, MOV, or M4V).
**Transcribe File** creates a text transcript you can save as Markdown or plain
text (or SRT/VTT subtitles in the app where supported).

Console commands:

```powershell
AivoRelay.exe --convert-file .\meeting.mp3 --output .\meeting.md
AivoRelay.exe --convert-file .\interview.wav --output .\interview.txt
AivoRelay.exe --convert-file .\meeting.mp3 --output .\meeting.md --json
```

See [[CLI-SPEECH-TO-TEXT|CLI Speech-to-Text File Conversion]] for input types,
progress, and output rules.

## 6. Play computer audio. See the words live.

Play audio from your computer. **Live Monitor** writes the words while the audio
plays.

Console commands: no direct command is documented for the live monitor page.

## 7. Select text. Press a key. Hear it spoken.

Open **Speak selected text** and choose a cloud provider, an installed Windows
voice, or an optional local model. Start with the recommended preset, then
assign a keyboard shortcut under **Actions**. Select text in any application and
press the shortcut to hear it aloud; optional settings control the voice, speed,
playback, and History. You can read existing clipboard text, copy the selection
temporarily and then read it, or read a selection directly on supported Windows
apps.

Cloud providers send text online. Windows voices and local TTS models keep speech
generation on this computer, but optional LLM cleanup can still send text online.

Console commands: selected-text reading has no direct console command in the
current CLI documentation.

## 8. Choose text files. Get MP3, Opus, or WAV audio.

Open **Text file to mp3** and choose a cloud provider, an installed Windows
voice, or an optional local model. Select a text or Markdown file, inspect its
characters and planned chunks, choose MP3, Opus, or WAV and an output path, then start
the conversion. The page also supports multiple files, folders, resumable
conversions, folder automation, and File History. File Operations has its own
settings; saved synthesis presets can also be shared with **Speak selected text**.

Cloud providers send file text online. Windows voices and local TTS models keep
speech generation on this computer, but optional LLM cleanup can still send text
online.

Console commands:

```powershell
AivoRelay.exe --convert-file .\chapter.md --output .\chapter.mp3
AivoRelay.exe --convert-file .\notes.txt --output .\notes.wav
AivoRelay.exe --convert-file .\chapter.md --output .\windows.wav --tts-provider windows
AivoRelay.exe --convert-file .\ch1.md .\ch2.md --output .\audio-out --tts-format mp3
```

See [[CLI-TEXT-TO-SPEECH|CLI Text-to-Speech File Conversion]] for batch mode,
provider overrides, safe output handling, and local voice engines.

## 9. Speak a command. AivoRelay performs it.

**Voice Commands** is a Windows-only experimental feature. The Help entry stays
visible while the feature is off so you can find these instructions.

To turn it on:

1. Open **Settings → Debug**.
2. Open **Experimental Features → Voice Commands**.
3. Read the warning and accept the risk confirmation.
4. Open **Voice Commands** from the sidebar and turn on **Enable Voice Commands**.

⚠️ **Warning:** Voice Commands can execute arbitrary PowerShell scripts or
commands from voice input. A wrong or malicious trigger could change or delete
data, damage the system, or create a security problem. Enable it only if you
understand PowerShell and review every command.

Console commands: no direct command is documented for configuring voice
commands.

## 10. Dictate into a scratchpad and save notes.

**Notes** is an experimental scratchpad (available in builds that include Notes)
where you can dictate or type drafts and save copies to your chosen folder as
text or Markdown. To turn it on, open **Debug → Experimental Features → Notes
(experimental)** and accept the confirmation.

Console commands: no direct command is documented for Notes.

## 11. Connect to an LLM chat open in Chrome via the separate extension.

The **Connector** sends text from AivoRelay to a web chat, such as ChatGPT or
Claude, open in Chrome through a separate extension. Open Connector to set up
that connection.

Console commands: no direct command is documented for the connector page.

## 12. Add corrections once. Apply them automatically.

Add a replacement such as a common spelling fix. **Text Processing** applies it to
matching text. On Windows, **Smart Spacing & Capitalization** fits dictation to nearby text.

Console commands: no general text-processing command is documented for this
page.

## 13. Find your previous transcriptions.

In **History**, type in **Search transcriptions** to find saved text; matches are
highlighted. To recognize a saved recording again with your active profile, click
its circular-arrow button (**Re-transcribe**). Cancelled recordings can be kept here too.

Console commands: no direct command is documented for transcription History.

## 14. Compare models and audio settings side by side.

In **Benchmark**, record or import sample clips, run them across different
transcription models, boost, noise cancellation, or VAD settings, and compare
transcripts and timing against a reference text.

Console commands (headless local-model WAV benchmark):

```powershell
AivoRelay.exe --list-devices
AivoRelay.exe --transcribe-file .\sample.wav --model small --device-index 0 --repeat 3 --json
```

See [[CLI-SPEECH-TO-TEXT|CLI Speech-to-Text File Conversion]] for benchmark flag
details.

## 15. Choose how results appear.

Open **User Interface → Recording Overlay → Preset Packs** and click a preset to
change the recording indicator. You can also save, export, or import your own style;
Windows adds 20 lightweight overlays. To change how the app window looks, choose an **Interface Theme** on
the same page; **Workspace** adds zoom and light and dark modes.

Console commands: no direct command is documented for this page.

## 16. Test features and diagnose problems.

**Debug** contains tests, logs, and diagnostic tools. Open it when a feature does
not behave as expected.

Console commands:

```powershell
AivoRelay.exe --help
AivoRelay.exe --version
AivoRelay.exe --debug
```

`--help` and `--version` show the available CLI help and installed version
without changing settings. `--debug` launches with verbose logging enabled.
