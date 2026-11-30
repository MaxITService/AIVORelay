<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.58/00_AivoRelay_1.0.58_x64_en-US.msi)

### What's new

- **Faster stop for cloud live dictation that inserts text only after you stop.** Soniox and Deepgram now stop instantly and Gemini returns its text by a short deadline, instead of waiting for the full provider finish. This also works when you use a key to start recording or a key action after insertion.
- **Cloud speech recognition** is more reliable: ElevenLabs and Gemini keep text they already recognized when finishing fails or runs out of time, Soniox follows strict language settings in every mode and no longer retries requests that cannot succeed, ElevenLabs file transcription honors the Custom Words override, and Reson8 and ElevenLabs error messages stay visible after you stop.
- **AI post-processing** with a model running on your own computer now works even when Windows or your network uses a proxy.
- **Benchmark** runs stay independent, extra Stop clicks are ignored, and speech recognition errors there no longer pop up the dictation overlay.
- **Handy improvements** include the local post-processing proxy fix and an updated local speech recognition engine.

Thanks to CJ Pais for the upstream Handy fixes.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.58_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md).
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.58_x64_en-US.msi`, `aivorelay-store_1.0.58_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
