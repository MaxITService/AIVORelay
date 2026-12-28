[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# AI Replace

![AI Replace settings in AivoRelay](images/ai-replace.png)

Choose a model in **LLM Post Processing**, then assign **AI Replace Selection** here.

Select a paragraph in an editor, hold the shortcut, say “Shorten this to two sentences” and release. In Toggle mode, press again to finish. A cloud model receives the material you ask it to edit.

## Where the result goes

On Windows, **Protect the original window and selection** is on by default. AI Replace leaves the original text in place while the model works. It replaces the selection only if the original window is active and the selected text still matches. Identical text selected elsewhere in the same window also counts as a match.

If the window or selection check fails when the answer arrives, the result opens in Preview. With protection on, **External Script** also sends the result to Preview for manual review. If Preview is busy or unavailable, check [[history|History]] for the answer.

Enable **Allow Without Selection** to generate text using the separate no-selection prompt. With protection on, the result opens in Preview because AI Replace cannot verify the original cursor position. To insert directly at the current cursor, turn off **Protect the original window and selection**. If you switch windows while the model works, the answer can then go to the newly active window.

With **Paste Method** set to **None**, AI Replace keeps the original text and copies the answer to the clipboard. Press **Ctrl+V** where you want to paste it.

## Quick Tap Mode

Enable **Allow Quick Tap** and set a short instruction such as “Fix grammar without changing the meaning.” Select a sentence and tap the shortcut without speaking. Adjust **Quick Tap Threshold** if a brief press starts a regular recording instead.

**Related** · [LLM Post Processing](post-processing.md) · [Send Selected Text](send-selected-text.md)
