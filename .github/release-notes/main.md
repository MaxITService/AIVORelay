<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.65/00_AivoRelay_1.0.65_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.65

- **Choose how the app looks.** User Interface has a new Interface Theme setting. Classic stays the default, and Multicolor gives each group of sections its own color.
- **Workspace theme with light and dark modes.** It can follow your system's light or dark setting. It also adds zoom (Ctrl and + or -), back and forward buttons, and a dashboard with your active profile and its shortcuts. Thanks to @code-by-fh for contributing the design and code in #26!
- **Ten cinematic recording overlays.** Try Northern Lights, Neon Rain, Event Horizon and more in Preset Packs. You can also mix their new bars, backgrounds and materials into your own style.
- **Better search.** Settings search and Help find the new themes, zoom and text size. Searching Help for "models" now shows the Models section first.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.65_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.65_x64_en-US.msi`, `aivorelay-store_1.0.65_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
