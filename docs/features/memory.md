[All guides](README.md) · [AivoRelay](../../README.md)

# Reduce memory use in the tray

On Windows, enable **Advanced → Memory usage → Free memory when closing the main window** and restart AivoRelay.

Closing to the tray unloads the main window after pending work finishes. All features stay available. Reopening takes a little longer.

**Still seeing WebView in Task Manager?** Close Live Preview too. Either window can close first. Hidden, inactive previews unload after about 30–40 seconds. Other open windows can still need WebView.

## Related guides

- [Standard, lightweight and tray-only indicators](overlay.md)
- [Dictation without WebView](dictation-only.md)
- [When Codex stays running](codex.md)
