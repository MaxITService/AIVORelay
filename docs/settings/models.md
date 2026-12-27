[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Models

![Models settings in AivoRelay](images/models.png)

## Local or cloud

Check **Model for profile** before switching. Download a local model for offline recognition, or add a provider key and select a cloud model. Cloud transcription sends audio to that provider. A profile with its own model keeps that choice when the default changes.

## GPT-6.3 Astra

Choose Codex for your ChatGPT sign-in, OpenAI for direct API usage, or OpenRouter. Check the selected provider before dictating. A running Codex process alone does not tell you which route the profile uses.

Use `${language}` and `${custom_words}` in the transcription prompt to supply language and spelling hints. [Sending audio early](../features/astra-upload.md) requires an OpenAI key.

## Soniox

Choose live transcription for words as you speak. Add language hints for multilingual recordings. Use [Live Preview](interface.md#live-preview) to see interim words before they settle.

## Deepgram

Choose live mode for ongoing dictation or standard recognition for a completed recording. For an interview, open [Transcribe File](transcribe-file.md) and enable speaker labels on a compatible model.

## ElevenLabs

Scribe v3 Live streams dictation and can separate speakers in [Live Monitor](live-monitor.md). Completed recordings and files use Scribe v3. Add up to 100 custom terms as recognition hints. For subtitles, choose SRT or VTT when transcribing a file.

**Related** · [Speech / Mic](speech.md) · [Benchmark](benchmark.md)
