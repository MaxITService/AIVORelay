[Settings guide](README.md) · [Feature guides](../features/README.md) · [AivoRelay](../../README.md)

# Transcribe File

![Transcribe File settings in AivoRelay](images/transcribe-file.png)

Drop an audio file or an MP4, MKV, MOV or M4V video into **File**. AivoRelay transcribes the audio track.

Choose a provider and model. Select **Text** for reading, **SRT** for numbered subtitle cues or **VTT** for web captions. Subtitle output needs timestamps. Reson8 supports text only.

For interviews, enable speaker labels with a compatible provider such as Deepgram. Choose where to save the result before starting. If the file cannot be saved, the finished text stays in the app so you can copy it.

[Command-line file conversion](../../CLI-SPEECH-TO-TEXT.md)

## Rename speakers

With speaker labels enabled, edit **Speaker Names** and choose **Re-apply**. This rebuilds the transcript from the temporary recognition session. Save manual edits first. For live audio, [rename speakers in Live Monitor](live-monitor.md#speaker-names-and-summaries).

**Related** · [Models](models.md) · [History](history.md)
