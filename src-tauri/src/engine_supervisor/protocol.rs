//! Wire protocol between Handy and its transcribe.cpp worker process.
//!
//! Strict request/response: every [`Request`] gets exactly one [`Response`].
//! Each message is one frame: `[u32 json_len][json][u32 pcm_len][pcm bytes]`
//! (lengths little-endian, PCM as little-endian f32). JSON (not bincode) is
//! deliberate: transcribe-cpp's serde impls round-trip NaN confidences through
//! `null`, which only works with a self-describing format.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use transcribe_cpp::{
    Backend, Capabilities, DeviceType, RunOptions, StreamOptions, StreamText, StreamUpdate,
    Transcript,
};

/// Refuse frames larger than this: a garbage length must not turn into a
/// multi-gigabyte allocation. One hour of 16 kHz f32 PCM is ~230 MB.
const MAX_SECTION_BYTES: usize = 1 << 30;
const PCM_BYTES_PER_MINUTE: usize = 16_000 * 4 * 60;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    /// First request to every worker; answered once backend init is done
    /// (with an error if it registered no compute device). With
    /// `list_devices`, the worker also enumerates its compute devices.
    /// CPU-only workers that hold a model don't list: they would only see
    /// the CPU.
    Hello {
        list_devices: bool,
    },
    Load {
        path: PathBuf,
        backend: Backend,
        device: DeviceSelector,
    },
    /// Followed by the PCM to transcribe.
    Run {
        options: RunOptions,
    },
    StreamBegin {
        run: RunOptions,
        stream: StreamOptions,
    },
    /// Followed by the PCM frame to feed.
    Feed,
    /// `want_language`: also report the model's detected language (costs a
    /// transcript snapshot, so only asked for when it can change the outcome).
    Finalize {
        want_language: bool,
    },
    StreamReset,
}

/// How the worker should pick the device for a [`Request::Load`]. Device
/// handles are process-local, so the parent names devices by stable key or by
/// registry index and the worker resolves them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceSelector {
    Auto,
    /// Persisted identity from [`device_key`]. Falls back to automatic
    /// selection when the device is no longer present.
    Key(String),
    /// Registry index from `--list-devices`. Fails if not a usable device.
    Index(usize),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    /// `devices` is present only when the hello asked for them.
    Hello {
        devices: Option<Vec<DeviceInfo>>,
    },
    Loaded(LoadedInfo),
    Transcript(Transcript),
    Fed {
        update: StreamUpdate,
        /// Present only when the committed or tentative text changed.
        text: Option<StreamText>,
    },
    Finalized {
        update: StreamUpdate,
        text: StreamText,
        language: Option<String>,
    },
    Ok,
    Error(String),
    /// A run, feed or finalize failed in the compute backend (e.g. a lost
    /// GPU device). The worker answered, but its backend may be unusable.
    BackendError(String),
}

/// Serializable mirror of `transcribe_cpp::Device` (which holds a
/// process-local handle and so has no serde impl).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub description: String,
    pub kind: String,
    pub device_type: DeviceType,
    pub device_id: Option<String>,
    pub device_uuid: Option<String>,
    pub memory_total: u64,
    pub index: Option<usize>,
    /// Stable identity for persisting a device choice; see [`device_key`].
    pub key: String,
}

impl DeviceInfo {
    pub fn from_device(device: &transcribe_cpp::Device) -> Self {
        Self {
            name: device.name.clone(),
            description: device.description.clone(),
            kind: device.kind.clone(),
            device_type: device.device_type,
            device_id: device.device_id.clone(),
            device_uuid: device.device_uuid.clone(),
            memory_total: device.memory_total,
            index: device.index,
            key: device_key(
                &device.kind,
                device.device_id.as_deref(),
                device.device_uuid.as_deref(),
                &device.name,
            ),
        }
    }

    /// Match both current stable identities and keys stored before Vulkan
    /// UUIDs were used. This keeps existing name-based settings valid without
    /// rewriting them.
    pub fn matches_persisted_key(&self, key: &str) -> bool {
        self.key == key || self.legacy_key().as_deref() == Some(key)
    }

    /// Alternate key accepted by the worker, only when it differs from the current key.
    pub fn legacy_key(&self) -> Option<String> {
        let legacy = legacy_device_key(&self.kind, self.device_id.as_deref(), &self.name);
        (legacy != self.key).then_some(legacy)
    }

    pub fn label(&self) -> &str {
        if self.description.is_empty() {
            &self.name
        } else {
            &self.description
        }
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self.device_type, DeviceType::Gpu | DeviceType::Igpu)
    }
}

/// Persistent device identity. Keep PCI IDs byte-identical to keys stored by
/// older versions. Vulkan UUIDs provide the next stable identity when PCI is
/// unavailable; names remain the fallback for other devices or missing UUIDs.
pub fn device_key(
    kind: &str,
    device_id: Option<&str>,
    device_uuid: Option<&str>,
    name: &str,
) -> String {
    let (identity_kind, identity) = if let Some(device_id) = device_id {
        ("id", device_id)
    } else if kind == "vulkan" {
        device_uuid
            .filter(|uuid| !uuid.is_empty())
            .map(|uuid| ("uuid", uuid))
            .unwrap_or(("name", name))
    } else {
        ("name", name)
    };
    serde_json::to_string(&(kind, identity_kind, identity))
        .expect("transcribe device identity is always JSON serializable")
}

/// The previous key format, retained only for matching settings that already
/// contain a name-based identity.
fn legacy_device_key(kind: &str, device_id: Option<&str>, name: &str) -> String {
    let (identity_kind, identity) = match device_id {
        Some(device_id) => ("id", device_id),
        None => ("name", name),
    };
    serde_json::to_string(&(kind, identity_kind, identity))
        .expect("transcribe device identity is always JSON serializable")
}

/// What the parent needs to know about a loaded model, read once at load.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedInfo {
    pub arch: String,
    pub variant: String,
    pub backend: String,
    /// Label of the device the model actually bound to.
    pub device: String,
    /// Physical device UUID reported by the backend, when available.
    pub device_uuid: Option<String>,
    /// Whether that device is a GPU (a crash there may be the GPU's fault).
    pub on_gpu: bool,
    pub capabilities: Capabilities,
    pub supports_initial_prompt: bool,
    pub accepted_stream_extensions: Vec<u32>,
}

/// Encode one frame. Refuses a section the reader would refuse, so an
/// oversized request fails cleanly here instead of killing the worker (which
/// would read as a crash and be blamed on the GPU).
pub fn encode_message<T: Serialize>(message: &T, pcm: Option<&[f32]>) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(message).map_err(io::Error::other)?;
    check_section_len(json.len())?;
    let pcm = pcm.unwrap_or(&[]);
    if check_section_len(pcm.len() * 4).is_err() {
        return Err(io::Error::other(format!(
            "audio too long for one transcription: {} minutes (limit {} minutes)",
            pcm.len() * 4 / PCM_BYTES_PER_MINUTE,
            MAX_SECTION_BYTES / PCM_BYTES_PER_MINUTE,
        )));
    }
    let mut frame = Vec::with_capacity(8 + json.len() + pcm.len() * 4);
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(&json);
    frame.extend_from_slice(&((pcm.len() * 4) as u32).to_le_bytes());
    for sample in pcm {
        frame.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(frame)
}

pub fn write_message<T: Serialize>(
    w: &mut impl Write,
    message: &T,
    pcm: Option<&[f32]>,
) -> io::Result<()> {
    w.write_all(&encode_message(message, pcm)?)?;
    w.flush()
}

/// Read one frame. `Ok(None)` only on a clean EOF before the first byte of a
/// frame; a frame cut off part-way is an error.
pub fn read_message<T: for<'de> Deserialize<'de>>(
    r: &mut impl Read,
) -> io::Result<Option<(T, Vec<f32>)>> {
    let mut len = [0u8; 4];
    let mut filled = 0;
    while filled < len.len() {
        match r.read(&mut len[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let json = read_section_body(r, len)?;
    let message = serde_json::from_slice(&json).map_err(io::Error::other)?;
    let pcm_bytes = read_section(r)?;
    if pcm_bytes.len() % 4 != 0 {
        return Err(io::Error::other(
            "PCM section is not a whole number of f32s",
        ));
    }
    let pcm = pcm_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    Ok(Some((message, pcm)))
}

fn read_section(r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    read_section_body(r, len)
}

fn read_section_body(r: &mut impl Read, len: [u8; 4]) -> io::Result<Vec<u8>> {
    let len = u32::from_le_bytes(len) as usize;
    check_section_len(len)?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Also keeps every section length within the frame's `u32` length prefix.
fn check_section_len(len: usize) -> io::Result<()> {
    if len > MAX_SECTION_BYTES {
        return Err(io::Error::other(format!("frame section too large: {len}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_message_with_pcm() {
        let mut buf = Vec::new();
        let pcm = [0.0f32, -1.0, 0.5, f32::MIN_POSITIVE];
        write_message(
            &mut buf,
            &Request::Run {
                options: RunOptions::default(),
            },
            Some(&pcm),
        )
        .unwrap();
        let (req, got): (Request, Vec<f32>) = read_message(&mut buf.as_slice()).unwrap().unwrap();
        assert!(matches!(req, Request::Run { .. }));
        assert_eq!(got, pcm);
    }

    #[test]
    fn clean_eof_is_none() {
        let empty: &[u8] = &[];
        assert!(read_message::<Request>(&mut &*empty).unwrap().is_none());
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let mut buf = Vec::new();
        write_message(
            &mut buf,
            &Request::Run {
                options: RunOptions::default(),
            },
            Some(&[0.5f32; 8]),
        )
        .unwrap();
        // Cut inside the length prefix, the JSON, the PCM length and the PCM.
        for cut in [1, 3, 6, buf.len() - 34, buf.len() - 1] {
            let partial = &buf[..cut];
            let err = read_message::<Request>(&mut &*partial).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "cut at {cut}");
        }
    }

    #[test]
    fn section_limit_is_inclusive_and_fits_the_length_prefix() {
        assert!(check_section_len(MAX_SECTION_BYTES).is_ok());
        assert!(check_section_len(MAX_SECTION_BYTES + 1).is_err());
        assert!(MAX_SECTION_BYTES <= u32::MAX as usize);
    }

    #[test]
    fn device_key_matches_legacy_format() {
        assert_eq!(
            device_key("metal", None, None, "Metal"),
            r#"["metal","name","Metal"]"#
        );
        assert_eq!(
            device_key("vulkan", Some("0000:01:00.0"), Some("abc"), "Vulkan0"),
            r#"["vulkan","id","0000:01:00.0"]"#
        );
    }

    fn vulkan_device(
        name: &str,
        device_id: Option<&str>,
        uuid: Option<&str>,
        index: usize,
    ) -> DeviceInfo {
        DeviceInfo {
            name: name.to_string(),
            description: name.to_string(),
            kind: "vulkan".to_string(),
            device_type: DeviceType::Gpu,
            device_id: device_id.map(str::to_string),
            device_uuid: uuid.map(str::to_string),
            memory_total: 0,
            index: Some(index),
            key: device_key("vulkan", device_id, uuid, name),
        }
    }

    #[test]
    fn vulkan_uuid_key_survives_device_registry_reordering() {
        let selected = "11111111-2222-3333-4444-555555555555";
        let other = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let first = vulkan_device("Vulkan0", None, Some(selected), 0);
        let second = vulkan_device("Vulkan1", None, Some(other), 1);
        let persisted_key = first.key.clone();

        let reordered = [
            vulkan_device("Vulkan0", None, Some(other), 0),
            vulkan_device("Vulkan1", None, Some(selected), 1),
        ];
        let resolved = reordered
            .iter()
            .find(|device| device.matches_persisted_key(&persisted_key))
            .unwrap();

        assert_eq!(resolved.device_uuid.as_deref(), Some(selected));
        assert_ne!(resolved.index, first.index);
        assert_ne!(second.device_uuid, resolved.device_uuid);
    }

    #[test]
    fn vulkan_without_uuid_keeps_name_key_and_matches_old_selection() {
        let device = vulkan_device("Vulkan0", None, None, 0);
        assert_eq!(device.key, r#"["vulkan","name","Vulkan0"]"#);
        assert!(device.matches_persisted_key(r#"["vulkan","name","Vulkan0"]"#));
    }

    #[test]
    fn vulkan_uuid_key_still_matches_existing_name_setting() {
        let device = vulkan_device(
            "Vulkan0",
            None,
            Some("11111111-2222-3333-4444-555555555555"),
            3,
        );
        assert!(device.matches_persisted_key(r#"["vulkan","name","Vulkan0"]"#));
        assert_eq!(
            device.key,
            r#"["vulkan","uuid","11111111-2222-3333-4444-555555555555"]"#
        );
    }

    #[test]
    fn malformed_pcm_and_oversized_frames_are_rejected() {
        let mut malformed = encode_message(&Request::Feed, None).unwrap();
        malformed.truncate(malformed.len() - 4);
        malformed.extend_from_slice(&3u32.to_le_bytes());
        malformed.extend_from_slice(&[0, 0, 0]);
        let err = read_message::<Request>(&mut malformed.as_slice()).unwrap_err();
        assert!(err.to_string().contains("whole number of f32s"));

        // No body is supplied: oversized lengths must fail before allocating
        // or trying to read that body, for both frame sections.
        let oversized = ((MAX_SECTION_BYTES + 1) as u32).to_le_bytes();
        let err = read_message::<Request>(&mut oversized.as_slice()).unwrap_err();
        assert!(err.to_string().contains("frame section too large"));
        let mut oversized_pcm = encode_message(&Request::Feed, None).unwrap();
        oversized_pcm.truncate(oversized_pcm.len() - 4);
        oversized_pcm.extend_from_slice(&oversized);
        let err = read_message::<Request>(&mut oversized_pcm.as_slice()).unwrap_err();
        assert!(err.to_string().contains("frame section too large"));
    }

    #[test]
    fn loaded_metadata_round_trips_prompt_and_stream_capabilities() {
        let info = LoadedInfo {
            arch: "whisper".to_string(),
            variant: "small".to_string(),
            backend: "vulkan".to_string(),
            device: "GPU \u{00e9}".to_string(),
            device_uuid: Some("GPU-12345678-1234-1234-1234-123456789abc".to_string()),
            on_gpu: true,
            capabilities: Capabilities {
                native_sample_rate: 16_000,
                languages: vec!["en".to_string(), "zh".to_string()],
                translate_target_languages: vec!["en".to_string()],
                max_timestamp_kind: transcribe_cpp::TimestampKind::Word,
                supports_language_detect: true,
                supports_translate: true,
                supports_streaming: true,
                supports_spec_decode: false,
                max_audio_ms: 30_000,
            },
            supports_initial_prompt: true,
            accepted_stream_extensions: vec![1, 17],
        };
        let expected = serde_json::to_value(&info).unwrap();
        let frame = encode_message(&Response::Loaded(info), None).unwrap();
        let (response, pcm) = read_message::<Response>(&mut frame.as_slice()).unwrap().unwrap();
        let Response::Loaded(decoded) = response else {
            panic!("expected loaded metadata");
        };
        assert!(pcm.is_empty());
        assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
    }
}
