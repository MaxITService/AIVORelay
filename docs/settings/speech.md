[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Speech / Mic

![Speech / Mic settings in AivoRelay](images/speech.png)

## First dictation

Choose a microphone and open **Default (Global)**. Assign **Transcribe with Active Profile**, click in a text field and hold the shortcut while speaking. Release to insert the result. In Toggle mode, press once to start and again to finish.

## Profiles

Duplicate a profile to reuse its settings. Give the copy a language, a model and an optional direct shortcut. The active-profile shortcut follows your current choice. A direct shortcut always calls its assigned profile.

For a translation profile, enable [LLM Post Processing](post-processing.md) and use `Translate into Finnish: ${output}`. Keep your everyday profile unchanged.

## Automatic microphone selection

Enter a name pattern such as `Yeti*` or `Remote Audio`. Matching ignores case. Use `*` for any number of characters and `?` for one.

AivoRelay checks when recording starts. Disconnect the preferred device and the next recording uses your last manual choice.

[Use a headset button](../features/headset.md)

**Related** · [Models](models.md) · [Speech Processing](speech-processing.md)
