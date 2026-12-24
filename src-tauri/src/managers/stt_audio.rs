//! The recording as it is uploaded to the audio LLMs (Astra, Gemini Neon/Helium,
//! Gemini 3.5 Transcribe): Ogg Opus at the user's level, or the original WAV.

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use super::ogg_opus::{encode_ogg_opus, OggOpusEncoder, OggOpusSpec};
use crate::audio_toolkit::encode_wav_bytes;
use crate::settings::{AppSettings, LlmAudioCompression, TranscriptionProvider};
use crate::url_security::{
    REMOTE_STT_GOOGLE_DEFAULT_MODEL, REMOTE_STT_PRESET_ANTIGRAVITY, REMOTE_STT_PRESET_GOOGLE,
    REMOTE_STT_PRESET_VERCEL, REMOTE_STT_VERCEL_DEFAULT_MODEL,
};

const SAMPLE_RATE: u32 = 16_000;
/// Encodes several times faster than the libopus default of 9 at the same bitrate.
const COMPLEXITY: u8 = 5;
/// The encoder is normally done within a millisecond of the end of the recording.
const LIVE_FINISH_TIMEOUT: Duration = Duration::from_secs(2);
/// Opus frames per Ogg page (100 ms) of a clip that is uploaded while it is made.
const LIVE_UPLOAD_PAGE_FRAMES: usize = 5;

/// Receives a clip's bytes while the recording is made; closed when it ends.
pub(crate) type LiveAudioSink = tokio::sync::mpsc::UnboundedSender<Vec<u8>>;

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
    pub(crate) const OGG_MIME: &'static str = "audio/ogg";

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn base64(&self) -> String {
        BASE64_STANDARD.encode(&self.bytes)
    }

    pub(crate) fn mime(&self) -> &'static str {
        match self.format {
            Format::Wav => "audio/wav",
            Format::OggOpus => Self::OGG_MIME,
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

    pub(crate) fn seconds(&self) -> u64 {
        self.samples.len() as u64 / u64::from(SAMPLE_RATE)
    }

    /// The clip at the user's level, for routes that accept Ogg Opus.
    pub(crate) fn best(&self) -> Result<&AudioClip> {
        let compressed = self.compressed.get_or_init(|| {
            let bitrate_kbps = self.compression.bitrate_kbps()?;
            run_blocking(|| match take_live_clip(self.samples, bitrate_kbps) {
                Some(clip) => Ok(clip),
                None => encode_opus(self.samples, bitrate_kbps),
            })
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
            *target = pcm16(*sample);
        }
        Ok(())
    })?;
    Ok(AudioClip { bytes, format: Format::OggOpus })
}

/// The same conversion as in `encode_wav_bytes`.
fn pcm16(sample: f32) -> i16 {
    (sample * i16::MAX as f32) as i16
}

/// The bitrate for compressing a recording while it is made; `None` when these
/// settings do not upload it to an audio LLM as Ogg Opus.
pub(crate) fn live_bitrate_kbps(settings: &AppSettings) -> Option<u16> {
    let remote = &settings.remote_stt;
    let model = remote.model_id.trim();
    let compresses = match remote.provider_preset.as_str() {
        // Antigravity takes only WAV.
        REMOTE_STT_PRESET_ANTIGRAVITY => false,
        REMOTE_STT_PRESET_GOOGLE if model == REMOTE_STT_GOOGLE_DEFAULT_MODEL => true,
        REMOTE_STT_PRESET_VERCEL if model == REMOTE_STT_VERCEL_DEFAULT_MODEL => true,
        _ => crate::settings::uses_llm_stt(settings),
    };
    (compresses && settings.transcription_provider == TranscriptionProvider::RemoteOpenAiCompatible)
        .then(|| settings.llm_stt_audio_compression.bitrate_kbps())
        .flatten()
}

/// Identifies a recording's samples: any single changed sample changes the value.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Fingerprint(u64);

impl Fingerprint {
    /// FNV-1a over whole samples.
    const EMPTY: Self = Self(0xcbf2_9ce4_8422_2325);

    fn add(&mut self, sample: i16) {
        self.0 = (self.0 ^ u64::from(sample as u16)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

type LiveResult = Result<(AudioClip, Fingerprint)>;

/// Compresses a recording on its own thread while it is made. Dropping it ends
/// the thread and discards the result.
pub(crate) struct LiveEncoder {
    blocks: mpsc::Sender<Vec<i16>>,
    result: mpsc::Receiver<LiveResult>,
    bitrate_kbps: u16,
    samples: usize,
}

/// The compressed recording, or its last milliseconds still being encoded.
pub(crate) struct LiveClip {
    result: mpsc::Receiver<LiveResult>,
    bitrate_kbps: u16,
    samples: usize,
}

/// The last finished recording, until its upload takes it.
static LIVE_CLIP: Mutex<Option<LiveClip>> = Mutex::new(None);

impl LiveEncoder {
    /// `None` when no thread can be started; the upload then encodes as usual.
    pub(crate) fn start(bitrate_kbps: u16, upload: Option<LiveAudioSink>) -> Option<Self> {
        let (blocks, input) = mpsc::channel::<Vec<i16>>();
        let (output, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("stt-live-opus".into())
            .spawn(move || {
                let _ = output.send(encode_live(&input, bitrate_kbps, upload));
            })
            .inspect_err(|error| log::warn!("Live audio compression did not start: {error}"))
            .ok()?;
        Some(Self { blocks, result, bitrate_kbps, samples: 0 })
    }

    /// Adds what `recording` gained since the last call. Never waits for the encoder.
    pub(crate) fn follow(&mut self, recording: &[f32]) {
        let Some(new) = recording.get(self.samples..).filter(|new| !new.is_empty()) else {
            return;
        };
        self.samples = recording.len();
        let _ = self.blocks.send(new.iter().copied().map(pcm16).collect());
    }

    pub(crate) fn finish(self) -> LiveClip {
        // Dropping `blocks` tells the thread that the recording is complete.
        LiveClip {
            result: self.result,
            bitrate_kbps: self.bitrate_kbps,
            samples: self.samples,
        }
    }
}

fn encode_live(
    input: &mpsc::Receiver<Vec<i16>>,
    bitrate_kbps: u16,
    upload: Option<LiveAudioSink>,
) -> LiveResult {
    let mut encoder = OggOpusEncoder::new(SAMPLE_RATE, bitrate_kbps, Some(COMPLEXITY), Vec::new())?;
    if upload.is_some() {
        encoder = encoder.with_page_frames(LIVE_UPLOAD_PAGE_FRAMES);
    }
    let mut uploaded = 0;
    let mut fingerprint = Fingerprint::EMPTY;
    while let Ok(block) = input.recv() {
        block.iter().for_each(|sample| fingerprint.add(*sample));
        encoder.push(&block)?;
        if let Some(upload) = &upload {
            let new = &encoder.output()[uploaded..];
            if !new.is_empty() {
                uploaded += new.len();
                let _ = upload.send(new.to_vec());
            }
        }
    }
    let bytes = encoder.finish()?;
    Ok((AudioClip { bytes, format: Format::OggOpus }, fingerprint))
}

/// Offers a finished recording to its upload, replacing the previous one.
pub(crate) fn keep_live_clip(clip: Option<LiveClip>) {
    *lock_live_clip() = clip;
}

fn lock_live_clip() -> std::sync::MutexGuard<'static, Option<LiveClip>> {
    LIVE_CLIP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The clip made during the recording, if it holds exactly `samples`.
fn take_live_clip(samples: &[f32], bitrate_kbps: u16) -> Option<AudioClip> {
    let live = lock_live_clip()
        .take_if(|live| live.samples == samples.len() && live.bitrate_kbps == bitrate_kbps)?;
    live.into_clip(samples)
}

impl LiveClip {
    pub(crate) fn into_clip(self, samples: &[f32]) -> Option<AudioClip> {
        let (clip, fingerprint) = match self.result.recv_timeout(LIVE_FINISH_TIMEOUT) {
            Ok(Ok(encoded)) => encoded,
            Ok(Err(error)) => {
                log::warn!("Live audio compression failed: {error}");
                return None;
            }
            Err(error) => {
                log::warn!("Live audio compression did not finish: {error}");
                return None;
            }
        };
        let mut expected = Fingerprint::EMPTY;
        samples.iter().for_each(|sample| expected.add(pcm16(*sample)));
        (fingerprint == expected).then_some(clip)
    }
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

    /// A recording that grows by uneven blocks, as the capture pipeline delivers it.
    fn record(samples: &[f32], bitrate_kbps: u16) -> LiveClip {
        record_and_upload(samples, bitrate_kbps, None)
    }

    fn record_and_upload(samples: &[f32], bitrate_kbps: u16, upload: Option<LiveAudioSink>) -> LiveClip {
        let mut live = LiveEncoder::start(bitrate_kbps, upload).unwrap();
        let mut end = 0;
        for step in [0, 1, 159, 480, 481, 7_000].into_iter().cycle() {
            end = (end + step).min(samples.len());
            live.follow(&samples[..end]);
            if end == samples.len() {
                return live.finish();
            }
        }
        unreachable!()
    }

    #[test]
    fn a_clip_made_during_the_recording_equals_one_made_after_it() {
        // Around the 20 ms frame (320 samples) and the encoder lookahead.
        for length in [0, 1, 215, 216, 319, 320, 321, 424, 640, 16_000, 33_333] {
            let samples = &tone(3)[..length];
            for bitrate_kbps in [96, 64, 32, 16] {
                let live = record(samples, bitrate_kbps).into_clip(samples).unwrap();
                let after = encode_opus(samples, bitrate_kbps).unwrap();
                assert!(live.bytes() == after.bytes(), "{length} samples, {bitrate_kbps} kbps");
                if length > 0 {
                    assert_eq!(decode(&live).len(), length * 3);
                }
            }
        }
    }

    #[test]
    fn an_uploaded_clip_leaves_in_short_pages_and_keeps_the_same_audio() {
        let samples = tone(3);
        let (upload, mut uploaded) = tokio::sync::mpsc::unbounded_channel();
        let clip = record_and_upload(&samples, 64, Some(upload)).into_clip(&samples).unwrap();
        let mut bytes = Vec::new();
        while let Some(part) = uploaded.blocking_recv() {
            bytes.extend(part);
        }
        assert!(clip.bytes().starts_with(&bytes));
        // Only the last pages, 200 ms at most, are left for the end.
        assert!(bytes.len() * 15 > clip.bytes().len() * 14, "{}", bytes.len());
        assert!(decode(&clip) == decode(&encode_opus(&samples, 64).unwrap()));
    }

    #[test]
    fn a_clip_of_other_audio_is_not_used() {
        let samples = tone(1);
        let mut changed = samples.clone();
        changed[12_345] += 0.01;
        assert!(record(&samples, 64).into_clip(&changed).is_none());
    }

    #[test]
    fn only_the_upload_of_the_same_recording_takes_the_live_clip() {
        let samples = tone(1);
        keep_live_clip(Some(record(&samples, 64)));
        assert!(take_live_clip(&samples[1..], 64).is_none());
        assert!(take_live_clip(&samples, 32).is_none());
        assert!(take_live_clip(&samples, 64).is_some());
        assert!(take_live_clip(&samples, 64).is_none());
        keep_live_clip(Some(record(&samples, 64)));
        keep_live_clip(None);
        assert!(take_live_clip(&samples, 64).is_none());
    }

    #[test]
    fn only_audio_llm_routes_compress_during_the_recording() {
        let mut settings = crate::settings::get_default_settings();
        settings.transcription_provider = TranscriptionProvider::RemoteOpenAiCompatible;
        let mut bitrate = |preset: &str, model: &str| {
            settings.remote_stt.provider_preset = preset.into();
            settings.remote_stt.model_id = model.into();
            live_bitrate_kbps(&settings)
        };
        assert_eq!(bitrate("codex", crate::url_security::ASTRA_MODEL), Some(64));
        assert_eq!(bitrate("google", crate::url_security::GEMINI_NEON_MODEL), Some(64));
        assert_eq!(bitrate("google", REMOTE_STT_GOOGLE_DEFAULT_MODEL), Some(64));
        assert_eq!(bitrate("vercel", REMOTE_STT_VERCEL_DEFAULT_MODEL), Some(64));
        assert_eq!(bitrate("antigravity", crate::url_security::GEMINI_NEON_MODEL), None);
        assert_eq!(bitrate("groq", "whisper-large-v3"), None);

        settings.remote_stt.provider_preset = "codex".into();
        settings.llm_stt_audio_compression = LlmAudioCompression::Original;
        assert_eq!(live_bitrate_kbps(&settings), None);
        settings.llm_stt_audio_compression = LlmAudioCompression::High;
        assert_eq!(live_bitrate_kbps(&settings), Some(96));
        settings.transcription_provider = TranscriptionProvider::Local;
        assert_eq!(live_bitrate_kbps(&settings), None);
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
