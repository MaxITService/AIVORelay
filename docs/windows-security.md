# Windows security prompts

**UAC** asks permission before an installer makes system changes. “Program location: Install” means Windows Installer is installing an MSI. Check its name, publisher, and path before choosing **Yes**.

**SmartScreen** checks download reputation. A warning for a new file does not prove malware. Get AivoRelay only from an [official project release](https://github.com/MaxITService/AIVORelay/releases) or the [Microsoft Store listing](https://apps.microsoft.com/detail/9ppfkfh2zn1l). A GitHub MSI is not the Store app.

**Smart App Control (SAC)** is separate Windows 11 protection. It may block installed apps with uncertain reputation and no trusted signature. AivoRelay’s public executable lacks a publicly trusted signature; signing costs vary. A block does not prove malware. Verify the source.

Find SAC: open **Start**, search **Smart App Control**, select **Smart App Control settings**. Turning it off lowers protection for all apps; there are no per-app exceptions. Recent updates allow re-enabling, depending on the PC. SAC may block AivoRelay again when restored.
