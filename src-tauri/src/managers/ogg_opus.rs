//! Mono PCM16 to Ogg Opus, shared by saved TTS files and STT uploads.
//!
//! The official Xiph libopus release is statically linked, while the small
//! RustAudio `ogg` crate supplies only the container framing, so nothing here
//! depends on FFmpeg, a system codec, or a runtime DLL.

use anyhow::{anyhow, Result};
use ogg::{PacketWriteEndInfo, PacketWriter};
use std::io::Write;

use super::xiph_opus::{self, Encoder, MAX_PACKET_BYTES};

const OGG_STREAM_SERIAL: u32 = 0x4156_4f52;

pub(crate) struct OggOpusSpec {
    pub(crate) sample_rate: u32,
    pub(crate) bitrate_kbps: u16,
    /// Encoder effort 0-10; `None` keeps the libopus default.
    pub(crate) complexity: Option<u8>,
    pub(crate) total_samples: usize,
}

/// `read_samples` must fill every slice it is given; it is asked for exactly
/// `total_samples` samples.
pub(crate) fn encode_ogg_opus(
    spec: &OggOpusSpec,
    output: &mut impl Write,
    mut read_samples: impl FnMut(&mut [i16]) -> Result<()>,
) -> Result<()> {
    let mut encoder =
        OggOpusEncoder::new(spec.sample_rate, spec.bitrate_kbps, spec.complexity, output)?;
    let mut block = vec![0_i16; encoder.frame_samples];
    let mut samples_left = spec.total_samples;
    while samples_left > 0 {
        let count = samples_left.min(block.len());
        read_samples(&mut block[..count])?;
        encoder.push(&block[..count])?;
        samples_left -= count;
    }
    encoder.finish()?;
    Ok(())
}

/// Encodes a recording while it still grows. The result depends only on the
/// samples, not on how they were split between `push` calls.
///
/// A 20 ms frame keeps normal Opus speech/audio mode selection available, while
/// VBR avoids spending the target bitrate on silence.
pub(crate) struct OggOpusEncoder<W: Write> {
    encoder: Encoder,
    writer: PacketWriter<'static, W>,
    frame_samples: usize,
    granule_ticks_per_sample: usize,
    lookahead_samples: usize,
    pre_skip: u16,
    /// Samples of the frame that is not full yet.
    pending: Vec<i16>,
    packet: Vec<u8>,
    encoded_frames: usize,
    /// Close an Ogg page after this many frames; otherwise when it is full (about 5 s).
    page_frames: Option<usize>,
}

impl<W: Write> OggOpusEncoder<W> {
    pub(crate) fn new(
        input_sample_rate: u32,
        bitrate_kbps: u16,
        complexity: Option<u8>,
        output: W,
    ) -> Result<Self> {
        if ![8_000, 12_000, 16_000, 24_000, 48_000].contains(&input_sample_rate) {
            return Err(anyhow!(
                "Unsupported Opus input sample rate: {input_sample_rate} Hz"
            ));
        }

        let sample_rate = input_sample_rate as usize;
        let frame_samples = sample_rate / 50;
        let mut encoder = Encoder::new(input_sample_rate, 1)
            .map_err(|error| anyhow!("Failed to create Opus encoder: {error}"))?;
        encoder
            .set_bitrate(i32::from(bitrate_kbps) * 1_000)
            .map_err(|error| anyhow!("Failed to set Opus bitrate: {error}"))?;
        encoder
            .set_vbr(true)
            .map_err(|error| anyhow!("Failed to enable Opus VBR: {error}"))?;
        encoder
            .set_lsb_depth(16)
            .map_err(|error| anyhow!("Failed to set Opus input depth: {error}"))?;
        if let Some(complexity) = complexity {
            encoder
                .set_complexity(i32::from(complexity))
                .map_err(|error| anyhow!("Failed to set Opus complexity: {error}"))?;
        }

        let granule_ticks_per_sample = 48_000 / sample_rate;
        let lookahead_samples = encoder
            .lookahead()
            .map_err(|error| anyhow!("Failed to read Opus lookahead: {error}"))?
            as usize;
        let pre_skip = lookahead_samples
            .checked_mul(granule_ticks_per_sample)
            .and_then(|samples| u16::try_from(samples).ok())
            .ok_or_else(|| anyhow!("Opus pre-skip does not fit the Ogg Opus header"))?;

        let mut writer = PacketWriter::new(output);
        writer
            .write_packet(
                opus_identification_header(1, pre_skip, input_sample_rate),
                OGG_STREAM_SERIAL,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .map_err(|error| anyhow!("Failed to write Ogg Opus identification header: {error}"))?;
        writer
            .write_packet(
                opus_comment_header(&format!("AivoRelay / {}", xiph_opus::version())),
                OGG_STREAM_SERIAL,
                PacketWriteEndInfo::EndPage,
                0,
            )
            .map_err(|error| anyhow!("Failed to write Ogg Opus comment header: {error}"))?;
        Ok(Self {
            encoder,
            writer,
            frame_samples,
            granule_ticks_per_sample,
            lookahead_samples,
            pre_skip,
            pending: Vec::with_capacity(frame_samples),
            packet: vec![0_u8; MAX_PACKET_BYTES],
            encoded_frames: 0,
            page_frames: None,
        })
    }

    /// Short pages leave the encoder soon, for a clip that is sent while it is made.
    pub(crate) fn with_page_frames(mut self, frames: usize) -> Self {
        self.page_frames = Some(frames);
        self
    }

    pub(crate) fn output(&self) -> &W {
        self.writer.inner()
    }

    pub(crate) fn push(&mut self, mut samples: &[i16]) -> Result<()> {
        while !samples.is_empty() {
            let count = samples.len().min(self.frame_samples - self.pending.len());
            self.pending.extend_from_slice(&samples[..count]);
            samples = &samples[count..];
            if self.pending.len() == self.frame_samples {
                self.encode_pending(None)?;
            }
        }
        Ok(())
    }

    /// Pads the end with silence until the encoder has released every real
    /// sample; the final granule position tells the player to drop the padding.
    pub(crate) fn finish(mut self) -> Result<W> {
        let total_samples = self.encoded_frames * self.frame_samples + self.pending.len();
        // `push` leaves the last frame to this loop, because the lookahead is never zero.
        let frame_count = (total_samples + self.lookahead_samples)
            .div_ceil(self.frame_samples)
            .max(self.encoded_frames + 1);
        let final_granule = u64::from(self.pre_skip)
            + (total_samples.saturating_mul(self.granule_ticks_per_sample)) as u64;
        while self.encoded_frames < frame_count {
            self.pending.resize(self.frame_samples, 0);
            let is_final = self.encoded_frames + 1 == frame_count;
            self.encode_pending(is_final.then_some(final_granule))?;
        }
        self.writer
            .inner_mut()
            .flush()
            .map_err(|error| anyhow!("Failed to flush Ogg Opus stream: {error}"))?;
        Ok(self.writer.into_inner())
    }

    /// Writes the full pending frame; `final_granule` ends the stream.
    fn encode_pending(&mut self, final_granule: Option<u64>) -> Result<()> {
        let encoded_len = self
            .encoder
            .encode_s16(&self.pending, self.frame_samples, &mut self.packet)
            .map_err(|error| anyhow!("Opus encoding failed: {error}"))?;
        self.pending.clear();
        self.encoded_frames += 1;
        let (end, granule) = match final_granule {
            Some(granule) => (PacketWriteEndInfo::EndStream, granule),
            None => (
                match self.page_frames {
                    Some(frames) if self.encoded_frames % frames == 0 => PacketWriteEndInfo::EndPage,
                    _ => PacketWriteEndInfo::NormalPacket,
                },
                (self.encoded_frames * self.frame_samples * self.granule_ticks_per_sample) as u64,
            ),
        };
        self.writer
            .write_packet(self.packet[..encoded_len].to_vec(), OGG_STREAM_SERIAL, end, granule)
            .map_err(|error| anyhow!("Failed to write Ogg Opus packet: {error}"))
    }
}

fn opus_identification_header(channels: u8, pre_skip: u16, input_sample_rate: u32) -> Vec<u8> {
    let mut header = Vec::with_capacity(19);
    header.extend_from_slice(b"OpusHead");
    header.push(1);
    header.push(channels);
    header.extend_from_slice(&pre_skip.to_le_bytes());
    header.extend_from_slice(&input_sample_rate.to_le_bytes());
    header.extend_from_slice(&0_i16.to_le_bytes());
    header.push(0);
    header
}

fn opus_comment_header(vendor: &str) -> Vec<u8> {
    let vendor = vendor.as_bytes();
    let mut header = Vec::with_capacity(16 + vendor.len());
    header.extend_from_slice(b"OpusTags");
    header.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    header.extend_from_slice(vendor);
    header.extend_from_slice(&0_u32.to_le_bytes());
    header
}
