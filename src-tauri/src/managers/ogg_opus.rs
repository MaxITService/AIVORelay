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
/// `total_samples` samples. A 20 ms frame keeps normal Opus speech/audio mode
/// selection available, while VBR avoids spending the target bitrate on silence.
pub(crate) fn encode_ogg_opus(
    spec: &OggOpusSpec,
    output: &mut impl Write,
    mut read_samples: impl FnMut(&mut [i16]) -> Result<()>,
) -> Result<()> {
    let OggOpusSpec { sample_rate: input_sample_rate, bitrate_kbps, complexity, total_samples } = *spec;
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
    let frame_count = (total_samples + lookahead_samples).div_ceil(frame_samples);
    let final_granule =
        u64::from(pre_skip) + (total_samples.saturating_mul(granule_ticks_per_sample)) as u64;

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
    let mut block = vec![0_i16; frame_samples];
    let mut packet = vec![0_u8; MAX_PACKET_BYTES];
    let mut source_samples_read = 0_usize;

    for frame_index in 0..frame_count {
        let real_samples = total_samples
            .saturating_sub(source_samples_read)
            .min(frame_samples);
        if real_samples > 0 {
            read_samples(&mut block[..real_samples])?;
            source_samples_read += real_samples;
        }
        block[real_samples..].fill(0);

        let encoded_len = encoder
            .encode_s16(&block, frame_samples, &mut packet)
            .map_err(|error| anyhow!("Opus encoding failed: {error}"))?;
        let is_final = frame_index + 1 == frame_count;
        let granule = if is_final {
            final_granule
        } else {
            ((frame_index + 1) * frame_samples * granule_ticks_per_sample) as u64
        };
        writer
            .write_packet(
                packet[..encoded_len].to_vec(),
                OGG_STREAM_SERIAL,
                if is_final {
                    PacketWriteEndInfo::EndStream
                } else {
                    PacketWriteEndInfo::NormalPacket
                },
                granule,
            )
            .map_err(|error| anyhow!("Failed to write Ogg Opus packet: {error}"))?;
    }
    writer
        .inner_mut()
        .flush()
        .map_err(|error| anyhow!("Failed to flush Ogg Opus stream: {error}"))?;
    Ok(())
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
