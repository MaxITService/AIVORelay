[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# LLM Post Processing

![LLM Post Processing settings in AivoRelay](images/post-processing.png)

Choose a provider and model, then [test the connection](../features/connection.md). Enable editing for the active profile and select a prompt.

Try `Correct punctuation. Keep all names and numbers. Return only the corrected text. Input: ${output}`. The placeholder supplies the transcript. The reply becomes the inserted text.

Add `${current_app}` for application context or `${time_local}` for local time. [Custom variables](../features/variables.md) keep shared instructions in one place.

[Skip short dictations](../features/short-dictations.md) to avoid editing brief replies. AI Replace can still use the configured model when automatic editing is off.

## LLM Benchmark

Enter a non-sensitive sample or open **LLM Benchmark** from [History](history.md#compare-results). Run the same text through two prompts and compare the saved replies and response times. Each run sends text to the selected provider and may incur charges.

## Streaming and response time

Enable **Insert the answer as it streams** to start typing before the reply finishes. If replacements miss phrases that span several updates, [run them before AI editing](text-processing.md#replacement-order).

On supported models, **Reasoning Budget** limits how many tokens the model can spend reasoning. A larger budget can increase cost and delay.

**Warm up the post-processing connection** sends an extra request when recording starts. It contains no audio or transcript but may use credits. Project measurements found no speed gain.

**Related** · [AI Replace](ai-replace.md) · [Text Processing](text-processing.md)
