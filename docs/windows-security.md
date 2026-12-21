# Installing AivoRelay on Windows

When you open the `.msi` installer downloaded from [AivoRelay’s GitHub releases](https://github.com/MaxITService/AIVORelay/releases), you may see **“Windows protected your PC.”**

Click **More info** to see the file name and publisher.

![Windows protected your PC warning with the More info link](../screenshots/windows-smartscreen-more-info.png)

Check that the file name matches the installer you downloaded. If you got it from the official GitHub release and trust the download, click **Run anyway** to start the installation.

![SmartScreen showing Unknown publisher and an arrow pointing to Run anyway](../screenshots/windows-smartscreen-run-anyway.png)

## Prefer to skip this warning?

Click **Don’t run** and [install AivoRelay directly from the Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l). Microsoft signs the Store version, so you won’t see this SmartScreen warning.

## Why does Windows show this warning?

Signing the GitHub installer with a certificate that Windows trusts by default would cost me **at least €120 a year**. That’s why I use [AivoRelay’s own certificate](WINDOWS-CERTIFICATE-INSTALLATION.md) to sign GitHub builds. Unless your PC trusts that certificate, Windows may show **Unknown publisher**.

[Microsoft Defender SmartScreen](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation) also checks the download history of each installer. A new version may trigger this warning even if you’ve installed AivoRelay before.

## Smart App Control blocks AivoRelay after installation

**Run anyway** lets the MSI installer run. When you open `AivoRelay.exe`, **Smart App Control** on Windows 11 may still block it. This window has **no Run anyway button** because Smart App Control doesn’t allow exceptions for individual apps.

I recommend [installing AivoRelay from the Microsoft Store](https://apps.microsoft.com/detail/9ppfkfh2zn1l). Microsoft signs that version, so you can keep Smart App Control on.

### How to turn off Smart App Control

> [!WARNING]
> **Only do this if you understand the risk.** Turning off Smart App Control makes your PC less secure. You lose this protection for **all apps**. Some developers work with it off, but **I don’t recommend this for beginners**.

1. Press **Win + S**, type `Smart App Control`, and open **Smart App Control settings**.
2. Select **Off**, confirm your choice, then start AivoRelay.

[Learn how Smart App Control protects your PC](https://support.microsoft.com/en-us/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions).
