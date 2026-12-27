[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Text Processing

![Text Processing settings in AivoRelay](images/text-processing.png)

## Text replacement

Enable **Text Replacement**. Enter `teh` in **Find** and `the` in **Replace with**, then click **+**. Use case-insensitive matching for spelling variants. For patterns, enable regular expressions and reference captured groups with `$1`.

## Custom words

Enter the spelling you want, such as `AivoRelay`. Fuzzy matching can join split terms and correct close pronunciations. If an ordinary word keeps changing, remove the competing term or make matching stricter.

## Audio clean-up

Use filler removal for hesitation words and stutter removal for accidental repetitions. Check a short recording with intentional repetition before using these options for verbatim work. For rewriting, use a [prompt](post-processing.md).

## Decapitalize after manual edit

Choose the edit key, usually Backspace, and a timeout. After correcting a word, resume dictation within that interval. The next matching chunk starts in lowercase, then the trigger resets.

For spacing and punctuation based on surrounding text, see [Smart Spacing](../features/spacing.md).

**Related** · [Speech / Mic](speech.md) · [LLM Post Processing](post-processing.md)
