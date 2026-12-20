# Windows security prompts

**Try [AivoRelay in Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l) first.**

**UAC** asks permission for system changes. “Program location: Install” means an MSI is installing. Check publisher and path.

**SmartScreen** checks download reputation. Get AivoRelay from an [official release](https://github.com/MaxITService/AIVORelay/releases). Disable checks via **Start → Windows Security → App & browser control → Reputation-based protection settings → Check apps and files**; this weakens protection.

**Smart App Control (SAC)** is separate Windows 11 protection. It may block apps with uncertain reputation and no trusted signature. AivoRelay’s executable uses its own certificate, which Windows may not trust publicly. Optionally [install AivoRelay’s root certificate](WINDOWS-CERTIFICATE-INSTALLATION.md); this does not guarantee SAC will allow it. A block does not prove malware. Verify the source.

Find SAC: open **Start**, search **Smart App Control**, select **Smart App Control settings**. Turning it off lowers protection for all apps; no per-app exceptions exist. Recent updates allow re-enabling, depending on the PC. SAC may block AivoRelay again.
