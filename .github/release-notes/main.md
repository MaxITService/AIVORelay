<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.60/00_AivoRelay_1.0.60_x64_en-US.msi)

### What's new

- **Stronger noise cancellation:** choose **DPDFNet-4** under Noise Cancellation to remove more background noise from your microphone. The model downloads once and then works offline.
- **More reliable microphone:** dictation recovers by itself when the microphone suddenly stops sending sound, slow microphones get more time to start, Remote Desktop microphones no longer drop out, and microphone errors are explained more clearly.
- **Split long dictation** (new option for local Whisper models): long recordings are split at pauses and transcribed after you stop.
- **Portable version (experimental):** API keys can optionally be kept in a file with the app data, so they travel with the portable folder.
- **Benchmark** fixes: History clips are no longer processed twice, a running recording survives a window reload, and post-processing warnings no longer mix with dictation warnings.
- **Fixes:** Soniox stops retrying uploads that can never succeed, the text-to-speech overlay shows the voice OpenAI tts-1 really uses, ElevenLabs connection errors show the zero-retention hint again, and file transcription waits until the Gemini custom vocabulary is valid.
- Included the latest upstream Handy improvements and fixes.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.60_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.60_x64_en-US.msi`, `aivorelay-store_1.0.60_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
