[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Debug

![Debug settings in AivoRelay](images/debug.png)

Check **Session Toast History** for recent errors before restarting. Restarting clears this list.

Use **Log Directory** to locate diagnostic files. Keep secret redaction enabled and transcription logging off. Review logs for personal text and paths before sharing them.

## Two profiles on one shortcut

1. Stop recording and enable **Allow different profiles for tap and hold**.
2. In [Speech / Mic](speech.md#profiles), turn off **Auto** for both profiles. Enable **Push to Talk** on just one; once they share a shortcut, changing it on one offers to switch both.
3. Assign the exact same direct shortcut to both. Tap to toggle recording on the profile with Push to Talk off. Hold past **Hold threshold** to use the other profile.

Enable **Show the profile on the recording overlay** to check which gesture AivoRelay detected. These shortcuts bypass [application rules](../features/app-profiles.md). Reassign one shortcut before disabling sharing.

## Microphone timing

- **Keep Mic Open Between Transcriptions** keeps the stream open for 30 seconds after each recording. This can affect Bluetooth playback quality.
- **Always-On Microphone** keeps the stream open even when idle. You still start each dictation yourself.
- **Extra Local Recording Buffer** captures a little longer after key release. Increase it if a local model loses word endings.

Choose a separate microphone for a closed laptop lid if the built-in mic becomes muffled.

**Related** · [About](about.md) · [Help](help.md)
