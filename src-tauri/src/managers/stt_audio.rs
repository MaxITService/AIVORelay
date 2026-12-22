//! The recording as it is uploaded to the audio LLMs (Astra, Gemini Neon/Helium,
//! Gemini 3.5 Transcribe): Ogg Opus at the user's level, or the original WAV.

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use std::sync::OnceLock;

use super::ogg_opus::{encode_ogg_opus, OggOpusSpec};
use crate::audio_toolkit::encode_wav_bytes;
use crate::settings::LlmAudioCompression;

const SAMPLE_RATE: u32 = 16_000;
/// Encodes several times faster than the libopus default of 9 at the same bitrate.
const COMPLEXITY: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Wav,
    OggOpus,
}

/// One encoded recording.
#[derive(Clone)]
pub(crate) struct AudioClip {
    bytes: Vec<u8>,
    format: Format,
}

impl AudioClip {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn base64(&self) -> String {
        BASE64_STANDARD.encode(&self.bytes)
    }

    pub(crate) fn mime(&self) -> &'static str {
        match self.format {
            Format::Wav => "audio/wav",
            Format::OggOpus => "audio/ogg",
        }
    }

    /// `format` value of Chat Completions `input_audio`; also the file extension.
    pub(crate) fn format(&self) -> &'static str {
        match self.format {
            Format::Wav => "wav",
            Format::OggOpus => "ogg",
        }
    }

    pub(crate) fn file_name(&self) -> String {
        format!("audio.{}", self.format())
    }

    /// Format and size for the debug log.
    pub(crate) fn summary(&self) -> String {
        format!("{} {} KB", self.format(), self.bytes.len().div_ceil(1_000))
    }

    #[cfg(test)]
    pub(crate) fn wav_for_test(bytes: &[u8]) -> Self {
        Self { bytes: bytes.to_vec(), format: Format::Wav }
    }

    #[cfg(test)]
    pub(crate) fn ogg_for_test(bytes: &[u8]) -> Self {
        Self { bytes: bytes.to_vec(), format: Format::OggOpus }
    }
}

/// A recording on its way through a route chain. Each format is encoded once,
/// when the first route needs it.
pub(crate) struct RequestAudio<'a> {
    samples: &'a [f32],
    compression: LlmAudioCompression,
    wav: OnceLock<AudioClip>,
    compressed: OnceLock<Option<AudioClip>>,
}

impl<'a> RequestAudio<'a> {
    pub(crate) fn new(samples: &'a [f32], compression: LlmAudioCompression) -> Self {
        Self {
            samples,
            compression,
            wav: OnceLock::new(),
            compressed: OnceLock::new(),
        }
    }

    /// The clip at the user's level, for routes that accept Ogg Opus.
    pub(crate) fn best(&self) -> Result<&AudioClip> {
        let compressed = self.compressed.get_or_init(|| {
            let bitrate_kbps = self.compression.bitrate_kbps()?;
            run_blocking(|| encode_opus(self.samples, bitrate_kbps))
                .inspect_err(|error| log::warn!("Recording is sent as WAV: {error}"))
                .ok()
        });
        match compressed {
            Some(clip) => Ok(clip),
            None => self.wav(),
        }
    }

    /// The uncompressed clip, for routes without confirmed Ogg Opus support.
    pub(crate) fn wav(&self) -> Result<&AudioClip> {
        if let Some(clip) = self.wav.get() {
            return Ok(clip);
        }
        let bytes = encode_wav_bytes(self.samples)
            .map_err(|error| anyhow!("Failed to encode the recording: {error}"))?;
        Ok(self.wav.get_or_init(|| AudioClip { bytes, format: Format::Wav }))
    }

    /// The WAV to resend once when a provider refused the compressed clip.
    pub(crate) fn wav_after_rejection(
        &self,
        sent: &AudioClip,
        status: reqwest::StatusCode,
    ) -> Option<&AudioClip> {
        if sent.format == Format::Wav || !matches!(status.as_u16(), 400 | 415 | 422) {
            return None;
        }
        log::warn!("Provider refused the compressed recording ({status}); resending it as WAV.");
        self.wav().ok()
    }
}

/// Encoding an hour of audio takes seconds; the other tasks of an async worker thread move on meanwhile.
fn run_blocking<T>(work: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work)
        }
        _ => work(),
    }
}

fn encode_opus(samples: &[f32], bitrate_kbps: u16) -> Result<AudioClip> {
    let spec = OggOpusSpec {
        sample_rate: SAMPLE_RATE,
        bitrate_kbps,
        complexity: Some(COMPLEXITY),
        total_samples: samples.len(),
    };
    let mut bytes = Vec::new();
    let mut source = samples.iter();
    encode_ogg_opus(&spec, &mut bytes, |block| {
        for (target, sample) in block.iter_mut().zip(source.by_ref()) {
            *target = (sample * i16::MAX as f32) as i16;
        }
        Ok(())
    })?;
    Ok(AudioClip { bytes, format: Format::OggOpus })
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;

    fn tone(seconds: usize) -> Vec<f32> {
        (0..seconds * SAMPLE_RATE as usize)
            .map(|index| (index as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin() * 0.5)
            .collect()
    }

    /// Decodes the clip to 48 kHz mono without the encoder delay.
    fn decode(clip: &AudioClip) -> Vec<f32> {
        let mut packets = ogg::PacketReader::new(std::io::Cursor::new(clip.bytes()));
        let head = packets.read_packet().unwrap().unwrap();
        assert_eq!(&head.data[..8], b"OpusHead");
        let pre_skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize;
        assert_eq!(&packets.read_packet().unwrap().unwrap().data[..8], b"OpusTags");
        let mut decoder = crate::managers::xiph_opus::Decoder::new(1).unwrap();
        let mut frame = vec![0.0; 5_760];
        let (mut pcm, mut end) = (Vec::new(), 0);
        while let Some(packet) = packets.read_packet().unwrap() {
            let frames = decoder.decode(&packet.data, &mut frame).unwrap();
            pcm.extend_from_slice(&frame[..frames]);
            end = packet.absgp_page() as usize;
        }
        pcm[pre_skip..end].to_vec()
    }

    #[test]
    fn every_level_keeps_the_whole_recording_and_shrinks_it() {
        let samples = tone(2);
        let mut last_size = RequestAudio::new(&samples, LlmAudioCompression::Original)
            .best()
            .unwrap()
            .bytes()
            .len();
        assert_eq!(last_size, 44 + samples.len() * 2);
        for level in [
            LlmAudioCompression::High,
            LlmAudioCompression::Balanced,
            LlmAudioCompression::Compact,
            LlmAudioCompression::Smallest,
        ] {
            let audio = RequestAudio::new(&samples, level);
            let clip = audio.best().unwrap();
            assert_eq!((clip.mime(), clip.format()), ("audio/ogg", "ogg"));
            assert_eq!(clip.file_name(), "audio.ogg");
            assert!(clip.bytes().len() < last_size, "{level:?}");
            last_size = clip.bytes().len();

            let decoded = decode(clip);
            assert_eq!(decoded.len(), samples.len() * 3);
            let rms = (decoded.iter().map(|value| value * value).sum::<f32>()
                / decoded.len() as f32)
                .sqrt();
            assert!((rms - 0.5 / 2_f32.sqrt()).abs() < 0.03, "{level:?}: {rms}");
        }
    }

    #[test]
    fn original_level_sends_the_wav() {
        let samples = tone(1);
        let audio = RequestAudio::new(&samples, LlmAudioCompression::Original);
        let clip = audio.best().unwrap();
        assert_eq!((clip.mime(), clip.format()), ("audio/wav", "wav"));
        assert_eq!(clip.bytes(), encode_wav_bytes(&samples).unwrap());
        assert!(audio.wav_after_rejection(clip, StatusCode::BAD_REQUEST).is_none());
    }

    #[test]
    fn a_refused_compressed_clip_is_resent_as_wav_only_for_format_errors() {
        let samples = tone(1);
        let audio = RequestAudio::new(&samples, LlmAudioCompression::Balanced);
        let clip = audio.best().unwrap();
        for status in [400, 415, 422] {
            let status = StatusCode::from_u16(status).unwrap();
            let wav = audio.wav_after_rejection(clip, status).unwrap();
            assert_eq!(wav.format(), "wav");
            assert!(audio.wav_after_rejection(wav, status).is_none());
        }
        for status in [200, 401, 402, 429, 500, 503] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(audio.wav_after_rejection(clip, status).is_none());
        }
    }
}
