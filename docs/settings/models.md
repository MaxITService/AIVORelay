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

## API keys and fallback routes

Open **API keys → Add key**. Give each key a recognizable name, such as “Work” or “Personal”. Check which key each feature uses before deleting or replacing a shared key.

For Astra through Codex, open **What to try, and in what order, if Codex fails**. Add backup routes, arrange them in priority order and enable fallback. For example, try a second Codex profile before a paid API key.

A failed request can send the same recording to the next provider. A paused route becomes eligible again when its cooldown ends. A provider’s reported reset time takes precedence. Set the pause to **0** to retry that route on every recording.

[When Codex stays running](../features/codex.md) · [Send Astra audio while recording](../features/astra-upload.md)

## Long Whisper recordings

Enable **Split long dictation into chunks** for local Whisper models, including Breeze ASR. After you stop, AivoRelay splits recordings longer than the maximum chunk length at pauses or quiet points. Adjust the minimum and maximum lengths to control chunk size.

**Related** · [Speech / Mic](speech.md) · [Benchmark](benchmark.md)
