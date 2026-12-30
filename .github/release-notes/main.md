<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.69/00_AivoRelay_1.0.69_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.69

- **GigaAM is several times faster** on Windows computers with modern (AVX2) processors, with the same text.
- **Safer AI Replace.** If you switch windows or change the selection while the AI is answering, the result does not overwrite the wrong text. Previews and automatic submit are more careful too.
- **Voice Commands need more of the phrase.** Saying only a fragment no longer runs a command, and you can adjust how much must be spoken (Windows).
- **History warns before deleting text** when a new limit or retention period would remove entries.
- **Transcribe File keeps the finished text** if its file cannot be saved.
- **Profiles that share a shortcut** can be switched to or from Push to Talk together.
- **Browser connector passwords** are stored more securely.
- **More reliable dictation:** a dropped Deepgram connection no longer inserts cut-off text, and a blank AI answer no longer replaces your words.
- **Clearer errors** when settings, API keys or models cannot be saved.
- Many fixes in Preview, Notes, Text to Speech, Benchmark, model downloads and translations.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.69_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.69_x64_en-US.msi`, `aivorelay-store_1.0.69_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
