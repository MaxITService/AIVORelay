[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Speak selected text

![Speak selected text settings in AivoRelay](images/speak.png)

Choose a voice provider and open its recommended preset. Play a local gallery sample to hear the voice before applying it. Cloud synthesis sends the text to the provider.

Under **Actions**, assign **Copy selected text, then read**. Select a passage and press the shortcut. Use **Read clipboard** when the text is already copied.

Enable **Listen Later** to queue another passage during playback. To create an audio file instead, use [Text file to mp3](audio-files.md).

## Pronunciation rules

Use **TTS text replacement rules** to expand abbreviations before synthesis. A literal rule can change “Dr.” to “Doctor”. Use a regular expression for variable patterns. Replacements run locally before the text is split into chunks.

## Playback overlay and history

Set playback shortcuts under **TTS overlay**. They normally work while the overlay is visible. Enable **Use Play / Pause when the overlay is closed** to replay the newest saved Interactive History audio globally. Replay uses no synthesis credits.

For a different voice, open **Interactive TTS History** and choose **Generate again**. A new variant keeps the earlier audio available for comparison. Cloud generation may cost money.

**Related** · [Text file to mp3](audio-files.md) · [Models](models.md)
