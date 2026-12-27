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

## Replacement order

With AI editing enabled, use **Apply Before LLM Post-Processing** when the AI needs the corrected term to understand the sentence. Leave it off for formatting that should apply to the AI’s reply. Use **Try your rules** on a sample containing both a desired match and a similar word that should stay unchanged.

## Soniox live corrections

Enable fuzzy correction for live chunks to apply **Custom Words** while speaking. Use multi-word matching for names split into several words. Raise the similarity threshold if unrelated words change.

**Keep Safety Buffer for Cross-chunk Matching** holds back about three words so a phrase can match across two updates. Turn it off for faster insertion.

**Related** · [Speech / Mic](speech.md) · [LLM Post Processing](post-processing.md)
