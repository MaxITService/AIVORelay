[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Advanced

![Advanced settings in AivoRelay](images/advanced.png)

Set startup behavior, playback muting and recording limits here. **Recording Auto-Stop Safety** caps the total recording time. Choose whether reaching that limit processes or cancels the recording.

For hands-free dictation, [stop after silence](../features/silence.md) or [say a stop phrase](../features/stop-phrase.md). To keep audio after cancelling, [enable recovery first](../features/cancelled.md).

On Windows, [unload the window](../features/memory.md) to save memory between sessions or [use dictation only](../features/dictation-only.md) to avoid loading WebView. [Draw on Screen while Talking](../features/draw.md) has its own shortcut.

## Back-to-back dictation

Enable **Queue Next Recording** to request another recording while the previous one is processing. It starts when processing finishes. If processing fails or Preview stays open, the request is skipped.

## Media playback

**Pause Media While Recording** pauses active playback and resumes only what AivoRelay paused. Choose **Mute computer sound while I dictate** if playback should continue silently.

## Portable data storage

In the portable Windows edition, choose **Beside the app (Data folder)** or **Desktop app data folder**, then restart. Switching folders leaves files in place. If the chosen folder is empty, the app opens with defaults. Switch back to recover the previous setup.

This feature is experimental. Back up the Data folder and keys first. If you enable plain-file API key storage, anyone with access to that file can read the keys.

**Related** · [User Interface](interface.md) · [History](history.md)
