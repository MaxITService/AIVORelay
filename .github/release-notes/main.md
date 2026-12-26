<!--
Update this file before publishing when you want branch-specific lead-in notes.
GitHub Actions prepends this Markdown above GitHub-generated release notes.
-->

[Download for Windows](https://github.com/MaxITService/AIVORelay/releases/download/v1.0.68/00_AivoRelay_1.0.68_x64_en-US.msi)

For Windows security and Smart App Control information, see [Windows security](https://github.com/MaxITService/AIVORelay/blob/main/docs/windows-security.md).

### What's new in 1.0.68

- **Uses less memory in the tray.** The app can unload its interface when you close the window, with every feature still available (Windows).
- **Choose your recording indicator on Windows.** Use the standard overlay, preview and recolor 20 lightweight designs, or keep just the tray icon.
- **Codex uses less memory when idle.** AivoRelay closes it when neither dictation nor post-processing needs it, including while Astra waits for usage limits to reset.
- **Hands-free stopping.** Recording can end after a pause in speech, and live dictation can end when you say a stop phrase.
- **Draw on Screen while Talking.** Mark up a frozen screen while you speak, then paste the screenshot with your text (Windows).
- **Smart Spacing & Capitalization** fits dictated text to what is already around the cursor (Windows).
- **Transcribe File accepts video:** MP4, MKV, MOV and M4V.
- **Bluetooth headset and media keys** work as dictation shortcuts (Windows).
- **LLM Post Processing:** custom prompt variables, skipping short dictations, and a Test connection button.
- **Cancelled recordings** can be kept in History.
- **Full Russian and Chinese interface**, and better search in Settings and Help.
- **More reliable:** recovers from graphics card hangs, keeps the recording when live dictation fails, restores settings after an interrupted save, and no longer freezes when a recording cannot start.
- Many fixes in Text to Speech, Preview, Notes, clipboard handling and the browser connector.

**Edge TTS is temporarily unavailable.** Choose another voice provider in Text to Speech until support returns.

---

**Notice:**
**Linux and macOS builds are experimental and untested. Use them at your own risk: system-wide failures are possible.** Linux needs glibc 2.39 or newer (Ubuntu 24.04 or later). The macOS build runs on Apple Silicon only and is not notarized, so macOS may ask you to grant Accessibility and microphone access again after an update.

**Which Windows version to choose:**
- **This GitHub release** (`00_AivoRelay_1.0.68_x64_en-US.msi`) gets new versions first and updates itself. It is signed with our own certificate, so Windows may show SmartScreen or publisher warnings; to avoid them, you can install the optional [root certificate](https://github.com/MaxITService/AIVORelay/blob/main/docs/WINDOWS-CERTIFICATE-INSTALLATION.md). If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**.
- **[Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l)**: no SmartScreen warning, and the Store updates it, but new versions arrive less often.
- **Store Edition files in this release** (`aivorelay-store_1.0.68_x64_en-US.msi`, `aivorelay-store_1.0.68_x64_portable.zip`): the Store build for installing without the Store. It does not update itself. Its data stays in this computer's standard per-user folders, including when launched from the ZIP.
