[Feature guides](README.md) · [Speech / Mic](../settings/speech.md#profiles) · [AivoRelay](../../README.md)

# Different dictation profiles for different apps

Use the same shortcut to dictate English code comments in VS Code and Finnish messages in Slack. Everywhere else, keep your manually selected profile.

## Set it up on Windows

1. Open **Speech / Mic** and create two profiles, **Code** and **Chat**. Set their languages to English and Finnish respectively.
2. Below the profile list, expand **I want to have a different profile for different applications** and turn on **Different applications to use different profiles**.
3. Open **Code**. Under **Automatically use this profile in applications**, enter `exe:Code.exe`. Open **Chat** and enter `exe:slack.exe`.
4. Focus VS Code and press **Transcribe with Active Profile**. Repeat in Slack with the same shortcut.

AivoRelay checks the foreground window when recording starts. The match applies to that recording only. Switching windows mid-recording leaves the profile unchanged.

## Match a window or folder

Enter one rule per line. Any matching line can select the profile.

| Rule | Matches |
| --- | --- |
| `exe:chrome.exe` | All Chrome windows |
| `title:*Google Docs*` | Windows whose title contains “Google Docs” |
| `path:*\Microsoft Office\*` | Programs installed under a Microsoft Office folder |

Matching ignores case. `*` matches any number of characters and `?` matches one. For different websites in the same browser, use title rules and avoid a competing browser-wide executable rule.

## If the wrong profile starts

Turn on **Show active application in recording overlay** to check which app AivoRelay detected. If several rules match, the highest-scoring rule wins. Ties go to the first profile in the list.

Only **Transcribe with Active Profile** follows app rules. A direct profile shortcut always uses its assigned profile. The floating Voice Activation Button uses the manually selected profile.

**Related** · [Choose a model per profile](../settings/models.md) · [Edit text with a profile prompt](../settings/post-processing.md)
