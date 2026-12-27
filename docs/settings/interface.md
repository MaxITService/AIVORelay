[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# User Interface

![User Interface settings in AivoRelay](images/interface.png)

Choose the application language and theme. Drag sidebar entries to reorder them. Enable **Show Tray Icon** and **Blink Tray Icon** for recording feedback in the taskbar.

## Recording overlay

Choose a preset and position. Reset appearance and position separately if you only need to undo one change. [Compare standard, lightweight and tray-only indicators](../features/overlay.md).

## Live Preview

Open **Live Preview** and enable it for live dictation. Pick a fixed corner for a predictable location or follow the pointer to keep text near your work. Adjust opacity and assign a visibility shortcut.

Interim words can change as recognition continues. To capture a meeting without inserting text into another app, use [Live Monitor](live-monitor.md).

## Preview editing and shortcuts

Edit the transcript while dictation continues. Assign shortcuts to the actions you use most.

- **Flush** inserts the current text and keeps Preview running.
- **Clear all** discards the current text and keeps Preview running.
- **Delete to . / ,** removes the last clause up to a comma or sentence boundary.
- **Close (X)** cancels the session and discards uninserted text.

Legacy local auto-flush processes audio in repeated chunks. Shorter update intervals refresh the draft sooner. More overlap can recover words at boundaries but may repeat them. Prefer native streaming when available.

## Sliding LM

After a local auto-flush update, **Sliding LM Window** sends recent preview text to the [post-processing provider](post-processing.md) for cleanup. **Sliding LM Editable Tail** limits how many recent words it can change. Older words provide context. Green highlights show edits.

## Floating recording button

Open **Voice Activation Button → Spawn button** to record without a keyboard. Use the always-on-top control to keep it visible above other apps. The button uses the manually selected profile even when [app rules](../features/app-profiles.md) are enabled.

## Design and share an overlay

Choose a starting point in **Recording Overlay → Preset Packs**. Adjust the visualizer, colors, opacity and entrance or exit animations. Use **Share Style** to copy the style code. On another computer, paste it into **Import Style Code** and select **Apply Imported Style**.

**Related** · [Advanced](advanced.md) · [Speech / Mic](speech.md)
