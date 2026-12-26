[All guides](README.md) · [AivoRelay](../../README.md)

# Custom prompt variables

Open **Custom Prompt Variables** and click **Add Variable**. Name it `style_rules` and enter `Use British spelling. Keep product names unchanged.`

Add `${style_rules}` to any post-processing or LLM transcription prompt that needs those rules. Edit the variable once to update every prompt that uses it.

Disabled variables expand to empty text. Built-in names take precedence.

## Related guides

- [Skip AI editing for short dictations](short-dictations.md)
- [Test an LLM connection](connection.md)
