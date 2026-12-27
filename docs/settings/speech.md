[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Speech / Mic

![Speech / Mic settings in AivoRelay](images/speech.png)

## First dictation

Choose a microphone and open **Default (Global)**. Assign **Transcribe with Active Profile**, click in a text field and hold the shortcut while speaking. Release to insert the result. In Toggle mode, press once to start and again to finish.

## Profiles

Duplicate a profile to reuse its settings. Give the copy a language, a model and an optional direct shortcut. **Transcribe with Active Profile** uses the profile assigned to the foreground app for that recording, or your manually selected profile if no rule matches. A direct shortcut always uses its assigned profile.

[Set up different profiles for different apps](../features/app-profiles.md) to switch languages, models or prompts without changing shortcuts.

For a translation profile, enable [LLM Post Processing](post-processing.md) and use `Translate into Finnish: ${output}`. Keep your everyday profile unchanged.

## Automatic microphone selection

Enter a name pattern such as `Yeti*` or `Remote Audio`. Matching ignores case. Use `*` for any number of characters and `?` for one.

AivoRelay checks when recording starts. Disconnect the preferred device and the next recording uses your last manual choice.

[Use a headset button](../features/headset.md)

## Tap or hold

For one profile, **Automatic tap / hold** lets you tap once to start and again to stop, or hold the shortcut and release to finish. To select a different profile for each gesture, [enable shortcut sharing](debug.md#two-profiles-on-one-shortcut).

## Microphone input

Select the device before adjusting **Microphone Input Boost**. Each microphone remembers its own gain. Reduce boost if loud words distort or keyboard noise gets louder. Compare [noise cancellation on the same clip](benchmark.md) before changing gain again.

For a closed laptop, slow microphone startup or clipped endings, see [microphone timing](debug.md#microphone-timing).

## Keys before and after dictation

Open a profile’s **More → Key presses before and after insertion**. For a game where **T** opens chat and **Enter** sends a message, try this sequence.

1. Set the key before insertion to **T**. Add a short delay if chat opens slowly.
2. Dictate a message. Check that the entire text lands in chat before assigning **Enter** after insertion.
3. If you open chat at recording start instead, set the cancel or empty-recording key to **Esc** so an abandoned message closes the chat.

A key before insertion holds live text until you stop. To see words appear in chat as you speak, open chat at recording start and leave the before-insertion key unset.

## Switching windows during dictation

In **More → Text insertion and clipboard**, enable **Protect the target window** to protect the original destination. With live typing, switching away pauses insertion. Return and position the cursor before the resume delay expires.

If you finish elsewhere, choose what happens to the remaining text. Open it in [Preview](interface.md#live-preview), wait for the original window or recover the full dictation from [History](history.md). Repasting the full entry can duplicate words already inserted.

## Insert live text only after stopping

For a cloud live model, disable Preview and enable **Insert live text only after stopping, but process it right away**. Audio streams during recording. You can switch apps without typing into them. Focus the destination before stopping to insert the complete result there.

## Clipboard and paste

In **More → Text insertion and clipboard**, choose a paste method. If the previous clipboard text appears, increase the delay before pasting.

- **Keep transcription** leaves the result ready to paste again.
- **Restore previous clipboard content** restores plain text or, on Windows, attempts to restore images, files and formatting too.
- **Allow Transcription in Clipboard History (Win+V)** keeps one complete transcript after restoration. Leave it off for sensitive dictation.

If Windows blocks insertion into an administrator window, enable **Copy transcript when an administrator window blocks insertion**. Press **Ctrl+V** there yourself. This leaves the transcript on the clipboard instead of restoring the previous item.

**Related** · [Models](models.md) · [Speech Processing](speech-processing.md)
