[All guides](README.md) · [AivoRelay](../../README.md)

# When Codex stays running

Dictation and LLM Post Processing can share one Codex process. Each has its own **Keep Codex running** preference.

A greyed-out control means that feature is not using Codex. Switching back restores its saved preference.

During an Astra usage-limit cooldown, dictation releases Codex. After the cooldown, the next Codex request starts it again if needed. Post-processing can still keep it running.

## Related guides

- [Send Astra audio while recording](astra-upload.md)
- [Reduce memory use in the tray](memory.md)
- [Test an LLM connection](connection.md)
