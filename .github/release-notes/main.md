<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.66/00_AivoRelay_1.0.66_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.66

- **Two new cloud speech models: Gemini 4 Neon and Gemini Helium.** Neon is the more accurate choice and copes well with heavy noise. Helium is faster and cheaper. Both work with finished recordings and files up to 7 minutes long.
- **Several ways to connect them.** Use your Antigravity sign-in without an API key, or a key from Google Gemini, OpenRouter, Vercel AI Gateway (needs purchased credits) or Vertex AI (not tested with a real key yet).
- **Backup routes for Antigravity.** If Antigravity fails or reaches its limit, AivoRelay can send the same recording through your saved API keys. This works the same way as the GPT-6.3 Astra backup.
- **One list of API keys for the whole app.** Save an OpenRouter, OpenAI or other key once and use it for speech-to-text, post-processing, AI Replace, voice commands and text-to-speech. You can keep several keys per provider, name them, and choose which one each feature uses. When you delete a key, its features can switch to another saved one or stay without a key. Keys you already saved stay in place and are named after what they were saved for, for example “OpenRouter · Post-processing”.
- **Smaller uploads.** Recordings for Astra, Neon, Helium and Gemini 3.5 Transcribe are now compressed while you speak, so there is less to upload when you stop. Choose the level under Audio compression, or keep the original quality. The Antigravity sign-in always gets uncompressed audio.
- **Better built-in instructions for speech models.** They ignore background voices better in noisy recordings, and can use your language, Custom Words and the current app. Astra, Neon and Helium each have their own prompt. If you edited yours, it stays unchanged and you can choose to update.
- **Clearer settings.** Many settings now say in plain words what they do. Search still finds them by their old names.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.66_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.66_x64_en-US.msi`, `aivorelay-store_1.0.66_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
