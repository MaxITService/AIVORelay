<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.61/00_AivoRelay_1.0.61_x64_en-US.msi)

### What's new

- **GPT Astra speech recognition:** use it with your ChatGPT sign-in through the Codex app, an OpenAI key or OpenRouter. Choose its prompt per transcription profile and turn on **Fast mode** for quicker results.
- **Named API keys:** keys can be named and are tied to the server they belong to; the app asks before reusing a key on another server. Keys saved by 1.0.60 are moved over automatically.
- **Long Whisper recordings:** set the shortest and longest piece (up to 40 seconds) in the Whisper model card. Silent pieces are skipped, and file transcription uses the same settings.
- **LLM post-processing** uses the lowest reasoning level each model allows, remembers models that refuse to turn reasoning off, and shows when a model always reasons. An optional connection warm-up is also available.
- **Fixes:** transcription stops with a clear message when a profile points to a model that is no longer available, a retention value of 0 is accepted again, and Deepgram, Soniox, text-to-speech and LLM requests no longer follow redirects to other servers.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.61_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.61_x64_en-US.msi`, `aivorelay-store_1.0.61_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
