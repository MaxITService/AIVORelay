[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# History

![History settings in AivoRelay](images/history.png)

Search for a phrase to find a transcript. Play its recording or click **Re-transcribe** to recognize it again with the active profile.

**Recording Retention** controls when unsaved entries are deleted, text and audio together. **History Limit** sets how many of them to keep when retention follows the limit. Saved entries always stay. AivoRelay asks before a change to either setting deletes entries. [Cancelled recordings](../features/cancelled.md) need a separate opt-in.

**Repaste Last** inserts the latest saved result without the profile’s extra key presses. If a failed remote recording awaits retry, the shortcut retries that recording instead.

## Compare results

- **Speech Recognition Benchmark** uses the saved recording to [compare recognition models](benchmark.md).
- **LLM Benchmark** loads the original transcript into [LLM Post Processing](post-processing.md#llm-benchmark). It replaces the benchmark input and waits for you to start the run.

## Statistics and export

Enable **Track Dictation Stats** to count words and characters. **Copy as JSON** and **Export to file** include the final text of the entire history. Check for private entries before sharing an export.

**Related** · [Transcribe File](transcribe-file.md) · [Benchmark](benchmark.md)
