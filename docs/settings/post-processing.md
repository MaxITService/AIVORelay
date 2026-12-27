[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# LLM Post Processing

![LLM Post Processing settings in AivoRelay](images/post-processing.png)

Choose a provider and model, then [test the connection](../features/connection.md). Enable editing for the active profile and select a prompt.

Try `Correct punctuation. Keep all names and numbers. Return only the corrected text. Input: ${output}`. The placeholder supplies the transcript. The reply becomes the inserted text.

Add `${current_app}` for application context or `${time_local}` for local time. [Custom variables](../features/variables.md) keep shared instructions in one place.

[Skip short dictations](../features/short-dictations.md) to avoid editing brief replies. AI Replace can still use the configured model when automatic editing is off.

**Related** · [AI Replace](ai-replace.md) · [Text Processing](text-processing.md)
