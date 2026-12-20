<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.64/00_AivoRelay_1.0.64_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.64

- **One shortcut, two profiles.** Tap to start or stop dictation with one profile. Hold to speak with another. In Debug, turn on sharing, adjust the hold time and optionally show the chosen profile while recording.
- **Easier shortcut setup.** See conflicts before saving a profile. Clear a shortcut or restore its default separately. Windows now responds faster when you release a key.
- **More control over GPT Astra.** Choose backup Codex profiles, set the order and time limit, and see which routes were tried in History. API backups require explicit setup and may incur charges.
- **German interface.** Switch languages in About without restarting. Thanks to @code-by-fh for the German translation.
- **More reliable recording.** Improved recovery when live preview fails, clearer microphone permission guidance and direct links from usage-limit warnings to settings.
- **Local models.** Included upstream Handy model updates and improved GPU selection on systems with multiple graphics cards.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.64_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.64_x64_en-US.msi`, `aivorelay-store_1.0.64_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
