<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.70/00_AivoRelay_1.0.70_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.70

- **Clearer errors.** Messages for speech, AI and Text to Speech services now show the error code, and API keys are hidden if a service repeats them. Clicking an error in the main window opens the session history with the details.
- **Safer Live Preview.** A late AI answer no longer lands in the preview of another dictation.
- **Deepgram warns you** when the end of a live dictation may be missing.
- **Transcribe File** no longer transcribes the previous file while a new one is still loading.
- **Settings tell you when they are not saved.** This covers post-processing keys, models and providers, and a new prompt stays open so its text is not lost.
- **Smart Spacing** checks again that no Ctrl, Alt or Shift key is held before it removes a character (Windows).
- **History** shows the chosen recording retention period again and updates the language when you transcribe an entry again.
- **Models:** saved API keys are collapsed by default, "Follow OS" input language is kept when you switch Whisper models, and a finished download no longer replaces a newer choice made in the tray.
- **Text Replacement:** pressing Enter to confirm a Chinese, Japanese or other composed word no longer saves the rule too early.
- **Linux and macOS:** cancelling a live dictation before its first paste no longer loses what you had copied.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.70_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.70_x64_en-US.msi`, `aivorelay-store_1.0.70_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
