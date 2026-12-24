//! Pure-Rust multi-track media container demuxing and streaming audio decoding.
//!
//! Extracts and decodes the first supported audio track from video/media
//! containers (`mp4`, `mkv`, `mov`, `m4v`, `webm`) using Symphonia for
//! demuxing/decoding and the vendored Xiph libopus for Opus tracks. Video and
//! subtitle packets are skipped immediately so large video files are never
//! buffered into RAM.

use std::fs::File;
use std::path::Path;

use symphonia::core::{
    audio::SampleBuffer,
    codecs::{CodecType, Decoder, DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_OPUS},
    errors::Error,
    formats::{FormatOptions, FormatReader, Track},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};

use super::media_guard::{check_media_file, Depth};
use super::opus::{self, OpusInput};

/// Video container extensions supported for pure-Rust audio track extraction.
pub(crate) const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "m4v"];

/// Multi-track container extensions routed through explicit audio-track
/// selection (includes WebM alongside video containers so video tracks are
/// always skipped cleanly).
pub(crate) const CONTAINER_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "m4v", "webm"];

pub(crate) fn is_video_extension(extension: &str) -> bool {
    VIDEO_EXTENSIONS.contains(&extension)
}

pub(crate) fn is_container_extension(extension: &str) -> bool {
    CONTAINER_EXTENSIONS.contains(&extension)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectedAudioTrack {
    Opus { track_id: u32 },
    Symphonia { track_id: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackSelectionError {
    NoAudioTrack,
    UnsupportedAudioCodec,
}

impl TrackSelectionError {
    pub(crate) fn into_message(self, is_video: bool) -> String {
        match (self, is_video) {
            (Self::NoAudioTrack, true) => {
                "This video file has no supported audio track. Supported audio codecs: AAC, Opus, MP3, FLAC, Vorbis, PCM."
                    .to_string()
            }
            (Self::NoAudioTrack, false) => {
                "This media file has no supported audio track. Supported audio codecs: AAC, Opus, MP3, FLAC, Vorbis, PCM."
                    .to_string()
            }
            (Self::UnsupportedAudioCodec, true) => {
                "Unsupported audio codec in video container. Supported audio codecs: AAC, Opus, MP3, FLAC, Vorbis, PCM."
                    .to_string()
            }
            (Self::UnsupportedAudioCodec, false) => {
                "Unsupported audio codec in media container. Supported audio codecs: AAC, Opus, MP3, FLAC, Vorbis, PCM."
                    .to_string()
            }
        }
    }
}

/// Selects the first supported audio track in container order, skipping video
/// and subtitle tracks.
pub(crate) fn select_audio_track(
    tracks: &[Track],
    supports_codec: impl Fn(CodecType) -> bool,
) -> Result<SelectedAudioTrack, TrackSelectionError> {
    let mut saw_unsupported_audio_track = false;

    for track in tracks {
        let params = &track.codec_params;
        // Symphonia sets sample_rate for audio tracks and leaves non-audio
        // (video/subtitle) tracks with CODEC_TYPE_NULL and no sample_rate.
        let is_audio_candidate =
            params.sample_rate.is_some() || params.codec != CODEC_TYPE_NULL;
        if !is_audio_candidate {
            continue;
        }

        if params.codec == CODEC_TYPE_OPUS {
            return Ok(SelectedAudioTrack::Opus { track_id: track.id });
        }
        if params.codec != CODEC_TYPE_NULL && supports_codec(params.codec) {
            return Ok(SelectedAudioTrack::Symphonia { track_id: track.id });
        }

        saw_unsupported_audio_track = true;
    }

    if saw_unsupported_audio_track {
        Err(TrackSelectionError::UnsupportedAudioCodec)
    } else {
        Err(TrackSelectionError::NoAudioTrack)
    }
}

pub(crate) fn has_non_audio_tracks(tracks: &[Track]) -> bool {
    tracks.iter().any(|track| {
        track.codec_params.sample_rate.is_none() && track.codec_params.codec == CODEC_TYPE_NULL
    })
}

pub(crate) struct ProbedContainerAudio {
    pub(crate) sample_rate: Option<u32>,
    pub(crate) duration: Option<f64>,
    pub(crate) has_non_audio_tracks: bool,
}

pub(crate) fn probe_container_audio(path: &Path) -> Result<ProbedContainerAudio, String> {
    let (format, extension) = probe_container_format(path, Depth::Headers)?;
    let is_video = is_video_extension(&extension);
    let tracks = format.tracks();
    let selected = select_audio_track(tracks, |codec| {
        symphonia::default::get_codecs().get_codec(codec).is_some()
    })
    .map_err(|error| error.into_message(is_video))?;

    let track_id = match selected {
        SelectedAudioTrack::Opus { track_id } | SelectedAudioTrack::Symphonia { track_id } => {
            track_id
        }
    };
    let track = tracks
        .iter()
        .find(|track| track.id == track_id)
        .ok_or_else(|| "Selected audio track is missing".to_string())?;
    let duration = track_duration_seconds(track);
    let sample_rate = match selected {
        SelectedAudioTrack::Opus { .. } => Some(opus::SAMPLE_RATE),
        SelectedAudioTrack::Symphonia { .. } => track.codec_params.sample_rate,
    };

    Ok(ProbedContainerAudio {
        sample_rate,
        duration,
        has_non_audio_tracks: has_non_audio_tracks(tracks),
    })
}

pub(crate) enum ContainerAudioInput {
    Opus(OpusInput),
    Symphonia(SymphoniaAudioInput),
}

impl ContainerAudioInput {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let (format, extension) = probe_container_format(path, Depth::Blocks)?;
        let is_video = is_video_extension(&extension);
        let selected = select_audio_track(format.tracks(), |codec| {
            symphonia::default::get_codecs().get_codec(codec).is_some()
        })
        .map_err(|error| error.into_message(is_video))?;

        match selected {
            SelectedAudioTrack::Opus { track_id } => {
                OpusInput::from_format(format, track_id).map(Self::Opus)
            }
            SelectedAudioTrack::Symphonia { track_id } => {
                SymphoniaAudioInput::from_format(format, track_id).map(Self::Symphonia)
            }
        }
    }

    pub(crate) fn sample_rate(&self) -> u32 {
        match self {
            Self::Opus(_) => opus::SAMPLE_RATE,
            Self::Symphonia(input) => input.sample_rate,
        }
    }

    pub(crate) fn channels(&self) -> usize {
        match self {
            Self::Opus(input) => input.channels,
            Self::Symphonia(input) => input.channels,
        }
    }

    #[cfg(test)]
    pub(crate) fn duration(&self) -> Option<f64> {
        match self {
            Self::Opus(input) => input.duration,
            Self::Symphonia(input) => input.duration,
        }
    }
}

impl Iterator for ContainerAudioInput {
    type Item = Result<f32, String>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Opus(input) => input.next(),
            Self::Symphonia(input) => input.next(),
        }
    }
}

pub(crate) struct SymphoniaAudioInput {
    format: Box<dyn FormatReader>,
    track_id: u32,
    decoder: Box<dyn Decoder>,
    sample_rate: u32,
    channels: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    duration: Option<f64>,
    sample_buf: SampleBuffer<f32>,
    offset: usize,
    finished: bool,
}

impl SymphoniaAudioInput {
    fn from_format(mut format: Box<dyn FormatReader>, track_id: u32) -> Result<Self, String> {
        let track = format
            .tracks()
            .iter()
            .find(|track| track.id == track_id)
            .ok_or_else(|| "Selected audio track is missing".to_string())?;
        let duration = track_duration_seconds(track);
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|error| format!("Unsupported audio codec in media container: {error}"))?;

        let (sample_rate, channels, sample_buf) = loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Err("Audio track contains no decodable audio data.".to_string());
                }
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(error) => return Err(format!("Failed to read media packet: {error}")),
            };
            if packet.track_id() != track_id {
                continue;
            }
            match decoder.decode(&packet) {
                Ok(decoded) => {
                    if decoded.frames() == 0 {
                        continue;
                    }
                    let spec = *decoded.spec();
                    let channels = spec.channels.count();
                    if channels == 0 {
                        return Err("Audio track has no channels.".to_string());
                    }
                    let mut sample_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(decoded);
                    break (spec.rate, channels, sample_buf);
                }
                Err(Error::DecodeError(message)) => {
                    log::debug!(
                        "Skipping undecodable initial audio packet on track {track_id}: {message}"
                    );
                    continue;
                }
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Err("Audio track contains no decodable audio data.".to_string());
                }
                Err(error) => return Err(format!("Failed to decode audio packet: {error}")),
            }
        };

        Ok(Self {
            format,
            track_id,
            decoder,
            sample_rate,
            channels,
            duration,
            sample_buf,
            offset: 0,
            finished: false,
        })
    }

    fn read_next_packet(&mut self) -> Result<bool, String> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(error) => return Err(format!("Failed to read media packet: {error}")),
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    if decoded.frames() == 0 {
                        continue;
                    }
                    let spec = *decoded.spec();
                    if spec.rate != self.sample_rate || spec.channels.count() != self.channels {
                        return Err(format!(
                            "Audio track format changed mid-stream ({} Hz/{} ch -> {} Hz/{} ch)",
                            self.sample_rate,
                            self.channels,
                            spec.rate,
                            spec.channels.count()
                        ));
                    }
                    let needed_samples = decoded.frames() * self.channels;
                    if self.sample_buf.capacity() < needed_samples {
                        self.sample_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    }
                    self.sample_buf.copy_interleaved_ref(decoded);
                    self.offset = 0;
                    return Ok(true);
                }
                Err(Error::DecodeError(message)) => {
                    log::debug!(
                        "Skipping corrupt audio packet on track {}: {message}",
                        self.track_id
                    );
                    continue;
                }
                Err(Error::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(Error::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(error) => return Err(format!("Failed to decode audio packet: {error}")),
            }
        }
    }
}

impl Iterator for SymphoniaAudioInput {
    type Item = Result<f32, String>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if self.offset >= self.sample_buf.len() {
            match self.read_next_packet() {
                Ok(true) => {}
                Ok(false) => {
                    self.finished = true;
                    return None;
                }
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
            }
        }
        let sample = self.sample_buf.samples()[self.offset];
        self.offset += 1;
        Some(Ok(sample))
    }
}

fn probe_container_format(
    path: &Path,
    depth: Depth,
) -> Result<(Box<dyn FormatReader>, String), String> {
    check_media_file(path, depth)?;
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_lowercase();
    let file = File::open(path).map_err(|error| format!("Failed to open media file: {error}"))?;
    let mut hint = Hint::new();
    if !extension.is_empty() {
        hint.with_extension(&extension);
    }
    if let Some(mime_type) = container_mime_type(&extension) {
        hint.mime_type(mime_type);
    }
    let options = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            MediaSourceStream::new(Box::new(file), Default::default()),
            &options,
            &MetadataOptions::default(),
        )
        .map_err(|error| format!("Failed to inspect media container: {error}"))?;
    Ok((probed.format, extension))
}

fn container_mime_type(extension: &str) -> Option<&'static str> {
    match extension {
        "mp4" | "m4v" => Some("video/mp4"),
        "mkv" => Some("video/x-matroska"),
        "webm" => Some("video/webm"),
        _ => None,
    }
}

fn track_duration_seconds(track: &Track) -> Option<f64> {
    track
        .codec_params
        .time_base
        .zip(track.codec_params.n_frames)
        .map(|(base, frames)| {
            let time = base.calc_time(frames);
            time.seconds as f64 + time.frac
        })
        .filter(|duration| duration.is_finite() && *duration > 0.0)
}

#[cfg(test)]
pub(crate) mod test_helpers {
    fn atom(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let size = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(size as usize);
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn full_atom(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.extend_from_slice(&0_u32.to_be_bytes());
        body.extend_from_slice(payload);
        atom(fourcc, &body)
    }

    /// Builds a minimal valid ISO BMFF (.mp4) container with a dummy video track
    /// and an optional 16 kHz mono signed 16-bit PCM (`sowt`) audio track.
    pub(crate) fn build_synthetic_mp4(pcm_samples: Option<&[i16]>) -> Vec<u8> {
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(b"isom");
        ftyp_payload.extend_from_slice(&0_u32.to_be_bytes());
        ftyp_payload.extend_from_slice(b"isom");
        let ftyp = atom(b"ftyp", &ftyp_payload);

        let fake_video_frame = b"FAKE_H264_VIDEO_FRAME_PAYLOAD";
        let mut mdat_payload = Vec::new();
        mdat_payload.extend_from_slice(fake_video_frame);
        let video_offset = (ftyp.len() + 8) as u32;
        let audio_offset = video_offset + fake_video_frame.len() as u32;

        if let Some(samples) = pcm_samples {
            for sample in samples {
                mdat_payload.extend_from_slice(&sample.to_le_bytes());
            }
        }
        let mdat = atom(b"mdat", &mdat_payload);

        let sample_count = pcm_samples.map_or(0, <[i16]>::len) as u32;
        let movie_duration = sample_count.max(1_000);

        let mut mvhd_body = Vec::new();
        mvhd_body.extend_from_slice(&0_u32.to_be_bytes()); // ctime
        mvhd_body.extend_from_slice(&0_u32.to_be_bytes()); // mtime
        mvhd_body.extend_from_slice(&16_000_u32.to_be_bytes()); // timescale
        mvhd_body.extend_from_slice(&movie_duration.to_be_bytes()); // duration
        mvhd_body.extend_from_slice(&0x0001_0000_u32.to_be_bytes()); // rate
        mvhd_body.extend_from_slice(&0x0100_u16.to_be_bytes()); // volume
        let mvhd = full_atom(b"mvhd", &mvhd_body);

        let video_trak = build_video_trak(1, fake_video_frame.len() as u32, video_offset);

        let mut moov_payload = Vec::new();
        moov_payload.extend_from_slice(&mvhd);
        moov_payload.extend_from_slice(&video_trak);
        if sample_count > 0 {
            let audio_trak = build_pcm_audio_trak(2, 16_000, sample_count, audio_offset);
            moov_payload.extend_from_slice(&audio_trak);
        }
        let moov = atom(b"moov", &moov_payload);

        let mut file = Vec::with_capacity(ftyp.len() + mdat.len() + moov.len());
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&mdat);
        file.extend_from_slice(&moov);
        file
    }

    fn build_tkhd(track_id: u32, duration: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0_u32.to_be_bytes()); // ctime
        body.extend_from_slice(&0_u32.to_be_bytes()); // mtime
        body.extend_from_slice(&track_id.to_be_bytes());
        body.extend_from_slice(&0_u32.to_be_bytes()); // reserved
        body.extend_from_slice(&duration.to_be_bytes());
        body.extend_from_slice(&0_u64.to_be_bytes()); // reserved
        body.extend_from_slice(&0_u16.to_be_bytes()); // layer
        body.extend_from_slice(&0_u16.to_be_bytes()); // alternate_group
        body.extend_from_slice(&0x0100_u16.to_be_bytes()); // volume
        full_atom(b"tkhd", &body)
    }

    fn build_mdhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0_u32.to_be_bytes()); // ctime
        body.extend_from_slice(&0_u32.to_be_bytes()); // mtime
        body.extend_from_slice(&timescale.to_be_bytes());
        body.extend_from_slice(&duration.to_be_bytes());
        body.extend_from_slice(&0_u16.to_be_bytes()); // language
        body.extend_from_slice(&0_u16.to_be_bytes()); // quality
        full_atom(b"mdhd", &body)
    }

    fn build_hdlr(handler_type: &[u8; 4]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0_u32.to_be_bytes());
        body.extend_from_slice(handler_type);
        body.extend_from_slice(&[0_u8; 12]);
        full_atom(b"hdlr", &body)
    }

    fn build_video_trak(track_id: u32, frame_bytes: u32, chunk_offset: u32) -> Vec<u8> {
        let avc1 = atom(b"avc1", &[0_u8; 8]);
        let mut stsd_body = Vec::new();
        stsd_body.extend_from_slice(&1_u32.to_be_bytes());
        stsd_body.extend_from_slice(&avc1);
        let stsd = full_atom(b"stsd", &stsd_body);

        let mut stts_body = Vec::new();
        stts_body.extend_from_slice(&1_u32.to_be_bytes());
        stts_body.extend_from_slice(&1_u32.to_be_bytes());
        stts_body.extend_from_slice(&1_000_u32.to_be_bytes());
        let stts = full_atom(b"stts", &stts_body);

        let mut stsc_body = Vec::new();
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        let stsc = full_atom(b"stsc", &stsc_body);

        let mut stsz_body = Vec::new();
        stsz_body.extend_from_slice(&frame_bytes.to_be_bytes());
        stsz_body.extend_from_slice(&1_u32.to_be_bytes());
        let stsz = full_atom(b"stsz", &stsz_body);

        let mut stco_body = Vec::new();
        stco_body.extend_from_slice(&1_u32.to_be_bytes());
        stco_body.extend_from_slice(&chunk_offset.to_be_bytes());
        let stco = full_atom(b"stco", &stco_body);

        let stbl = atom(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());
        let minf = atom(b"minf", &stbl);
        let mdia = atom(
            b"mdia",
            &[build_mdhd(1_000, 1_000), build_hdlr(b"vide"), minf].concat(),
        );
        atom(b"trak", &[build_tkhd(track_id, 1_000), mdia].concat())
    }

    fn build_pcm_audio_trak(
        track_id: u32,
        sample_rate: u32,
        sample_count: u32,
        chunk_offset: u32,
    ) -> Vec<u8> {
        let mut sowt_body = Vec::new();
        sowt_body.extend_from_slice(&[0_u8; 6]); // reserved
        sowt_body.extend_from_slice(&1_u16.to_be_bytes()); // data_reference_index
        sowt_body.extend_from_slice(&0_u16.to_be_bytes()); // version 0
        sowt_body.extend_from_slice(&[0_u8; 6]); // revision & vendor
        sowt_body.extend_from_slice(&1_u16.to_be_bytes()); // channels (mono)
        sowt_body.extend_from_slice(&16_u16.to_be_bytes()); // sample_size (16-bit)
        sowt_body.extend_from_slice(&[0_u8; 4]); // compression_id & packet_size
        sowt_body.extend_from_slice(&(sample_rate << 16).to_be_bytes()); // 16.16 fixed sample rate
        let sowt = atom(b"sowt", &sowt_body);

        let mut stsd_body = Vec::new();
        stsd_body.extend_from_slice(&1_u32.to_be_bytes());
        stsd_body.extend_from_slice(&sowt);
        let stsd = full_atom(b"stsd", &stsd_body);

        let mut stts_body = Vec::new();
        stts_body.extend_from_slice(&1_u32.to_be_bytes());
        stts_body.extend_from_slice(&sample_count.to_be_bytes());
        stts_body.extend_from_slice(&1_u32.to_be_bytes());
        let stts = full_atom(b"stts", &stts_body);

        let mut stsc_body = Vec::new();
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        stsc_body.extend_from_slice(&sample_count.to_be_bytes());
        stsc_body.extend_from_slice(&1_u32.to_be_bytes());
        let stsc = full_atom(b"stsc", &stsc_body);

        let mut stsz_body = Vec::new();
        stsz_body.extend_from_slice(&2_u32.to_be_bytes()); // 2 bytes per S16LE mono sample
        stsz_body.extend_from_slice(&sample_count.to_be_bytes());
        let stsz = full_atom(b"stsz", &stsz_body);

        let mut stco_body = Vec::new();
        stco_body.extend_from_slice(&1_u32.to_be_bytes());
        stco_body.extend_from_slice(&chunk_offset.to_be_bytes());
        let stco = full_atom(b"stco", &stco_body);

        let stbl = atom(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());
        let minf = atom(b"minf", &stbl);
        let mdia = atom(
            b"mdia",
            &[build_mdhd(sample_rate, sample_count), build_hdlr(b"soun"), minf].concat(),
        );
        atom(b"trak", &[build_tkhd(track_id, sample_count), mdia].concat())
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::build_synthetic_mp4;
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};
    use symphonia::core::codecs::{CodecParameters, CODEC_TYPE_AAC, CODEC_TYPE_ALAC};

    fn make_track(id: u32, codec: CodecType, sample_rate: Option<u32>) -> Track {
        let mut params = CodecParameters::new();
        params.for_codec(codec);
        if let Some(rate) = sample_rate {
            params.with_sample_rate(rate);
        }
        Track::new(id, params)
    }

    fn temp_media_path(extension: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "aivorelay-container-test-{}-{unique}.{extension}",
            std::process::id()
        ))
    }

    #[test]
    fn select_audio_track_skips_video_and_subtitle_tracks() {
        let tracks = vec![
            make_track(0, CODEC_TYPE_NULL, None), // video
            make_track(1, CODEC_TYPE_NULL, None), // subtitle
            make_track(2, CODEC_TYPE_AAC, Some(48_000)),
        ];
        assert!(has_non_audio_tracks(&tracks));
        assert_eq!(
            select_audio_track(&tracks, |codec| codec == CODEC_TYPE_AAC),
            Ok(SelectedAudioTrack::Symphonia { track_id: 2 })
        );
    }

    #[test]
    fn select_audio_track_routes_opus_and_skips_unsupported_audio_to_supported() {
        let opus_tracks = vec![
            make_track(0, CODEC_TYPE_NULL, None),
            make_track(1, CODEC_TYPE_OPUS, Some(48_000)),
        ];
        assert_eq!(
            select_audio_track(&opus_tracks, |_| false),
            Ok(SelectedAudioTrack::Opus { track_id: 1 })
        );

        let fallback_tracks = vec![
            make_track(0, CODEC_TYPE_NULL, None),       // video
            make_track(1, CODEC_TYPE_NULL, Some(48_000)), // e.g. MKV AC-3
            make_track(2, CODEC_TYPE_ALAC, Some(44_100)), // unsupported codec
            make_track(3, CODEC_TYPE_AAC, Some(48_000)),  // supported fallback
        ];
        assert_eq!(
            select_audio_track(&fallback_tracks, |codec| codec == CODEC_TYPE_AAC),
            Ok(SelectedAudioTrack::Symphonia { track_id: 3 })
        );
    }

    #[test]
    fn select_audio_track_reports_missing_and_unsupported_audio_tracks() {
        let video_only = vec![make_track(0, CODEC_TYPE_NULL, None)];
        assert_eq!(
            select_audio_track(&video_only, |_| true),
            Err(TrackSelectionError::NoAudioTrack)
        );
        assert!(TrackSelectionError::NoAudioTrack
            .into_message(true)
            .contains("no supported audio track"));

        let unsupported_only = vec![
            make_track(0, CODEC_TYPE_NULL, None),
            make_track(1, CODEC_TYPE_NULL, Some(48_000)),
        ];
        assert_eq!(
            select_audio_track(&unsupported_only, |_| true),
            Err(TrackSelectionError::UnsupportedAudioCodec)
        );
        assert!(TrackSelectionError::UnsupportedAudioCodec
            .into_message(true)
            .contains("Unsupported audio codec"));
    }

    #[test]
    fn decodes_audio_track_from_synthetic_mp4_with_video_track() {
        let pcm_in: Vec<i16> = (0..1_600)
            .map(|index| {
                let phase = index as f32 * 440.0 * std::f32::consts::TAU / 16_000.0;
                (phase.sin() * 16_000.0) as i16
            })
            .collect();
        let mp4_bytes = build_synthetic_mp4(Some(&pcm_in));
        let path = temp_media_path("mp4");
        fs::write(&path, mp4_bytes).unwrap();

        let probed = probe_container_audio(&path).unwrap();
        assert_eq!(probed.sample_rate, Some(16_000));
        assert!(probed.has_non_audio_tracks);
        assert!(probed.duration.is_some_and(|d| (0.09..=0.11).contains(&d)));

        let input = ContainerAudioInput::open(&path).unwrap();
        assert_eq!(input.sample_rate(), 16_000);
        assert_eq!(input.channels(), 1);
        assert!(input.duration().is_some_and(|d| (0.09..=0.11).contains(&d)));
        let decoded = input.collect::<Result<Vec<_>, _>>().unwrap();
        let _ = fs::remove_file(&path);

        assert_eq!(decoded.len(), pcm_in.len());
        let peak = decoded.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
        assert!(peak > 0.45 && peak < 0.55, "unexpected peak: {peak}");
    }

    #[test]
    fn rejects_video_only_mp4_with_clear_error() {
        let mp4_bytes = build_synthetic_mp4(None);
        let path = temp_media_path("mp4");
        fs::write(&path, mp4_bytes).unwrap();

        let error = ContainerAudioInput::open(&path)
            .err()
            .expect("video-only MP4 must fail cleanly");
        let _ = fs::remove_file(&path);
        assert!(
            error.contains("no supported audio track"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn decodes_existing_webm_opus_fixture_via_container_input() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tone_440hz_stereo_120ms.webm");
        let input = ContainerAudioInput::open(&path).unwrap();
        assert_eq!(input.sample_rate(), opus::SAMPLE_RATE);
        assert_eq!(input.channels(), 2);
        let samples = input.collect::<Result<Vec<_>, _>>().unwrap();
        assert!(!samples.is_empty());
    }
}
