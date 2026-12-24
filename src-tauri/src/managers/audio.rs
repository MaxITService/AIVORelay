use crate::audio_toolkit::{
    list_input_devices, list_output_devices,
    vad::{
        frames_for_duration_ms, EarshotVad, SmoothedVad, VAD_OFFLINE_HANGOVER_MS, VAD_ONSET_MS,
        VAD_PREFILL_MS,
    },
    AudioCaptureSource, AudioRecorder, CaptureInterruption, SileroVad, StreamFrameCallback, VoiceActivityDetector,
};
use crate::background_activity::{publish, Activity, ActivityState};
use crate::managers::subscription_cli::pool::Trigger;
use crate::helpers::clamshell;
use crate::settings::{
    get_settings, resolve_live_sound_provider, write_settings, AppSettings, LiveSoundCaptureSource,
    TranscriptionProvider, VadBackend,
};
use crate::utils;
use cpal::traits::HostTrait;
use log::{debug, error, info, trace, warn};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

mod preroll;
pub(crate) use preroll::PreRoll;

const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

fn stop_capture_result<T>(
    result: Result<T, Box<dyn std::error::Error>>,
) -> Result<T, String> {
    result.map_err(|error| format!("Audio capture failed while stopping: {error}"))
}

fn set_mute(mute: bool) {
    // Expected behavior:
    // - Windows: works on most systems using standard audio drivers.
    // - Linux: works on many systems (PipeWire, PulseAudio, ALSA),
    //   but some distros may lack the tools used.
    // - macOS: works on most standard setups via AppleScript.
    // If unsupported, fails silently.

    #[cfg(target_os = "windows")]
    {
        unsafe {
            use windows::Win32::{
                Media::Audio::{
                    eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
                    MMDeviceEnumerator,
                },
                System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
            };

            macro_rules! unwrap_or_return {
                ($expr:expr) => {
                    match $expr {
                        Ok(val) => val,
                        Err(_) => return,
                    }
                };
            }

            // Initialize the COM library for this thread.
            // If already initialized (e.g., by another library like Tauri), this does nothing.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

            let all_devices: IMMDeviceEnumerator =
                unwrap_or_return!(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL));
            let default_device =
                unwrap_or_return!(all_devices.GetDefaultAudioEndpoint(eRender, eMultimedia));
            let volume_interface = unwrap_or_return!(
                default_device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            );

            let _ = volume_interface.SetMute(mute, std::ptr::null());
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::process::Command;

        let mute_val = if mute { "1" } else { "0" };
        let amixer_state = if mute { "mute" } else { "unmute" };

        // Try multiple backends to increase compatibility
        // 1. PipeWire (wpctl)
        if Command::new("wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SINK@", mute_val])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return;
        }

        // 2. PulseAudio (pactl)
        if Command::new("pactl")
            .args(["set-sink-mute", "@DEFAULT_SINK@", mute_val])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return;
        }

        // 3. ALSA (amixer)
        let _ = Command::new("amixer")
            .args(["set", "Master", amixer_state])
            .output();
    }

    #[cfg(target_os = "macos")]
    {
        if !macos_output_mute::set(mute) {
            use std::process::Command;
            debug!("Output device has no mute switch CoreAudio can set; using osascript");
            let script = format!(
                "set volume output muted {}",
                if mute { "true" } else { "false" }
            );
            let _ = Command::new("osascript").args(["-e", &script]).output();
        }
    }
}

/// The default output device's mute switch, through CoreAudio. It is the same
/// switch AppleScript's `output muted` uses, but takes well under a
/// millisecond instead of about 140 ms per osascript run.
#[cfg(target_os = "macos")]
mod macos_output_mute {
    use std::ffi::c_void;

    #[repr(C)]
    struct PropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    const fn fourcc(code: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*code)
    }

    const SYSTEM_OBJECT: u32 = 1;
    const DEFAULT_OUTPUT_DEVICE: PropertyAddress = PropertyAddress {
        selector: fourcc(b"dOut"),
        scope: fourcc(b"glob"),
        element: 0,
    };
    const OUTPUT_MUTE: PropertyAddress = PropertyAddress {
        selector: fourcc(b"mute"),
        scope: fourcc(b"outp"),
        element: 0,
    };

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            data_size: *mut u32,
            data: *mut c_void,
        ) -> i32;
        fn AudioObjectSetPropertyData(
            object: u32,
            address: *const PropertyAddress,
            qualifier_size: u32,
            qualifier: *const c_void,
            data_size: u32,
            data: *const c_void,
        ) -> i32;
    }

    fn read_u32(object: u32, address: &PropertyAddress) -> Option<u32> {
        let mut value = 0_u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: value is a u32 and size says so. CoreAudio writes at most size bytes.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                address,
                0,
                std::ptr::null(),
                &mut size,
                (&mut value as *mut u32).cast(),
            )
        };
        (status == 0).then_some(value)
    }

    fn default_output_device() -> Option<u32> {
        read_u32(SYSTEM_OBJECT, &DEFAULT_OUTPUT_DEVICE).filter(|&id| id != 0)
    }

    pub fn get() -> Option<bool> {
        read_u32(default_output_device()?, &OUTPUT_MUTE).map(|v| v != 0)
    }

    /// Returns false when the device has no mute switch CoreAudio can set.
    pub fn set(mute: bool) -> bool {
        let Some(device) = default_output_device() else {
            return false;
        };
        let value = u32::from(mute);
        // SAFETY: value is a u32 and the size passed says so.
        let status = unsafe {
            AudioObjectSetPropertyData(
                device,
                &OUTPUT_MUTE,
                0,
                std::ptr::null(),
                std::mem::size_of::<u32>() as u32,
                (&value as *const u32).cast(),
            )
        };
        status == 0
    }
}

/// Reads the current system output mute state using the same platform backend
/// as `set_mute`. `None` means the state could not be determined.
#[cfg(target_os = "windows")]
fn get_mute() -> Option<bool> {
    unsafe {
        use windows::Win32::{
            Media::Audio::{
                eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator,
                MMDeviceEnumerator,
            },
            System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
        };

        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all_devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let default_device = all_devices
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?;
        let volume_interface = default_device
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .ok()?;

        Some(volume_interface.GetMute().ok()?.as_bool())
    }
}

#[cfg(target_os = "linux")]
fn get_mute() -> Option<bool> {
    use std::process::Command;

    if let Ok(output) = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
    {
        if output.status.success() {
            return Some(String::from_utf8_lossy(&output.stdout).contains("[MUTED]"));
        }
    }

    if let Ok(output) = Command::new("pactl")
        .env("LC_ALL", "C")
        .args(["get-sink-mute", "@DEFAULT_SINK@"])
        .output()
    {
        if output.status.success() {
            let state = String::from_utf8_lossy(&output.stdout).to_lowercase();
            if state.contains("yes") {
                return Some(true);
            }
            if state.contains("no") {
                return Some(false);
            }
        }
    }

    if let Ok(output) = Command::new("amixer")
        .env("LC_ALL", "C")
        .args(["get", "Master"])
        .output()
    {
        if output.status.success() {
            let state = String::from_utf8_lossy(&output.stdout);
            if state.contains("[off]") {
                return Some(true);
            }
            if state.contains("[on]") {
                return Some(false);
            }
        }
    }

    None
}

#[cfg(target_os = "macos")]
fn get_mute() -> Option<bool> {
    use std::process::Command;

    if let Some(muted) = macos_output_mute::get() {
        return Some(muted);
    }
    let output = Command::new("osascript")
        .args(["-e", "output muted of (get volume settings)"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    match String::from_utf8_lossy(&output.stdout).trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn get_mute() -> Option<bool> {
    None
}

fn restore_mute(previously_muted: Option<bool>) {
    // Preserve an intentional pre-existing mute. For an unknown state, retain
    // the old fail-safe behavior and unmute so AIVO cannot strand system audio.
    if previously_muted != Some(true) {
        set_mute(false);
    }
}

#[cfg(target_os = "windows")]
fn pause_media_playback() -> Vec<String> {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };

    let mut paused_sessions = Vec::new();

    let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|operation| operation.get())
    {
        Ok(manager) => manager,
        Err(err) => {
            debug!("Media pause unavailable: {}", err);
            return paused_sessions;
        }
    };

    let sessions = match manager.GetSessions() {
        Ok(sessions) => sessions,
        Err(err) => {
            debug!("Media pause failed to enumerate sessions: {}", err);
            return paused_sessions;
        }
    };

    let session_count = sessions.Size().unwrap_or(0);
    for index in 0..session_count {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };

        let is_playing = session
            .GetPlaybackInfo()
            .and_then(|info| info.PlaybackStatus())
            .map(|status| {
                status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
            })
            .unwrap_or(false);

        if !is_playing {
            continue;
        }

        let source_id = session
            .SourceAppUserModelId()
            .map(|id| id.to_string_lossy())
            .unwrap_or_default();

        match session
            .TryPauseAsync()
            .and_then(|operation| operation.get())
        {
            Ok(true) => {
                if !source_id.is_empty() {
                    paused_sessions.push(source_id);
                }
            }
            Ok(false) => debug!("Media pause declined by session"),
            Err(err) => debug!("Media pause failed: {}", err),
        }
    }

    paused_sessions
}

#[cfg(target_os = "windows")]
fn resume_media_playback(paused_sessions: &[String]) {
    use std::collections::HashSet;
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;

    if paused_sessions.is_empty() {
        return;
    }

    let paused_ids: HashSet<&str> = paused_sessions.iter().map(String::as_str).collect();
    let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|operation| operation.get())
    {
        Ok(manager) => manager,
        Err(err) => {
            debug!("Media resume unavailable: {}", err);
            return;
        }
    };

    let sessions = match manager.GetSessions() {
        Ok(sessions) => sessions,
        Err(err) => {
            debug!("Media resume failed to enumerate sessions: {}", err);
            return;
        }
    };

    let session_count = sessions.Size().unwrap_or(0);
    for index in 0..session_count {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };
        let source_id = session
            .SourceAppUserModelId()
            .map(|id| id.to_string_lossy())
            .unwrap_or_default();

        if !paused_ids.contains(source_id.as_str()) {
            continue;
        }

        if let Err(err) = session.TryPlayAsync().and_then(|operation| operation.get()) {
            debug!("Media resume failed: {}", err);
        }
    }
}

#[cfg(target_os = "linux")]
fn pause_media_playback() -> Vec<String> {
    use std::process::Command;

    let mut paused_players = Vec::new();
    let output = match Command::new("playerctl").arg("-l").output() {
        Ok(output) if output.status.success() => output,
        Ok(_) | Err(_) => return paused_players,
    };

    let players = String::from_utf8_lossy(&output.stdout);
    for player in players.lines().map(str::trim).filter(|p| !p.is_empty()) {
        let status = Command::new("playerctl")
            .args(["-p", player, "status"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());

        if status.as_deref() != Some("Playing") {
            continue;
        }

        if Command::new("playerctl")
            .args(["-p", player, "pause"])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
        {
            paused_players.push(player.to_string());
        }
    }

    paused_players
}

#[cfg(target_os = "linux")]
fn resume_media_playback(paused_players: &[String]) {
    use std::process::Command;

    for player in paused_players {
        let _ = Command::new("playerctl")
            .args(["-p", player, "play"])
            .output();
    }
}

#[cfg(target_os = "macos")]
fn run_osascript(script: &str) -> Option<String> {
    use std::process::Command;

    let output = Command::new("osascript")
        .args(["-e", script])
        .output()
        .ok()?;

    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn macos_process_is_running(process_name: &str) -> bool {
    let escaped_name = process_name.replace('"', "\\\"");
    let script = format!(
        "tell application \"System Events\" to (name of processes) contains \"{}\"",
        escaped_name
    );
    run_osascript(&script).as_deref() == Some("true")
}

#[cfg(target_os = "macos")]
fn pause_media_playback() -> Vec<String> {
    let mut paused_apps = Vec::new();
    for app_name in ["Music", "Spotify", "QuickTime Player"] {
        if !macos_process_is_running(app_name) {
            continue;
        }

        let escaped_name = app_name.replace('"', "\\\"");
        let state_script = format!(
            "tell application \"{}\" to player state as string",
            escaped_name
        );
        if run_osascript(&state_script).as_deref() != Some("playing") {
            continue;
        }

        let pause_script = format!("tell application \"{}\" to pause", escaped_name);
        if run_osascript(&pause_script).is_some() {
            paused_apps.push(app_name.to_string());
        }
    }
    paused_apps
}

#[cfg(target_os = "macos")]
fn resume_media_playback(paused_apps: &[String]) {
    for app_name in paused_apps {
        if !macos_process_is_running(app_name) {
            continue;
        }

        let escaped_name = app_name.replace('"', "\\\"");
        let play_script = format!("tell application \"{}\" to play", escaped_name);
        let _ = run_osascript(&play_script);
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn pause_media_playback() -> Vec<String> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn resume_media_playback(_paused_sessions: &[String]) {}

const WHISPER_SAMPLE_RATE: usize = 16000;
/// Minimum audio duration (250 ms at 16 kHz) required before saving a cancelled
/// recording to History, avoiding empty or accidental instant-tap entries.
const MIN_CANCELLED_RECORDING_SAMPLES: usize = WHISPER_SAMPLE_RATE / 4;

/// Returns true when `samples` contains at least 250 ms of non-silent audio
/// (above 16-bit PCM silence floor).
pub(crate) fn has_meaningful_cancelled_audio(samples: &[f32]) -> bool {
    samples.len() >= MIN_CANCELLED_RECORDING_SAMPLES && samples.iter().any(|&s| s.abs() > 1e-6)
}

/// Prepare captured samples from a cancelled recording for History storage.
/// Returns `None` if the clip is too short or pure digital silence.
/// Clips between 250 ms and 1 s are zero-padded to 1.25 s so History's audio
/// player and re-transcription pipeline accept them cleanly.
pub(crate) fn prepare_cancelled_recording_samples(samples: Vec<f32>) -> Option<Vec<f32>> {
    if !has_meaningful_cancelled_audio(&samples) {
        return None;
    }
    if samples.len() < WHISPER_SAMPLE_RATE {
        let mut padded = samples;
        padded.resize(WHISPER_SAMPLE_RATE * 5 / 4, 0.0);
        Some(padded)
    } else {
        Some(samples)
    }
}

/* ──────────────────────────────────────────────────────────────── */

#[derive(Clone, Debug)]
pub enum RecordingState {
    Idle,
    Recording {
        binding_id: String,
        operation_id: u64,
    },
    Stopping,
}

#[derive(Clone, Debug)]
pub enum MicrophoneMode {
    AlwaysOn,
    OnDemand,
}

#[derive(Clone, Copy, Debug, Default)]
struct MuteState {
    did_mute: bool,
    previously_muted: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveRecorderSelection {
    source: AudioCaptureSource,
    device_name: Option<String>,
    clear_selected_microphone_on_fallback: bool,
}

struct CaptureDeviceResolution {
    device: Option<cpal::Device>,
    unavailable_selected_microphone: Option<String>,
}

#[derive(Clone, Debug)]
pub enum StartRecordingError {
    Cancelled,
    AlreadyRecording,
    StreamOpenFailed {
        source: AudioCaptureSource,
        message: String,
    },
    RecorderStartFailed {
        source: AudioCaptureSource,
        message: String,
    },
    RecorderUnavailable {
        source: AudioCaptureSource,
    },
}

impl StartRecordingError {
    pub fn source(&self) -> Option<AudioCaptureSource> {
        match self {
            StartRecordingError::Cancelled | StartRecordingError::AlreadyRecording => None,
            StartRecordingError::StreamOpenFailed { source, .. }
            | StartRecordingError::RecorderStartFailed { source, .. }
            | StartRecordingError::RecorderUnavailable { source } => Some(*source),
        }
    }

    pub fn is_microphone_related(&self) -> bool {
        matches!(self.source(), Some(AudioCaptureSource::Microphone))
    }
}

impl fmt::Display for StartRecordingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartRecordingError::Cancelled => write!(f, "Recording cancelled."),
            StartRecordingError::AlreadyRecording => {
                write!(f, "Recording is already in progress.")
            }
            StartRecordingError::StreamOpenFailed { message, .. }
            | StartRecordingError::RecorderStartFailed { message, .. } => write!(f, "{}", message),
            StartRecordingError::RecorderUnavailable { source } => match source {
                AudioCaptureSource::Microphone => {
                    write!(f, "Microphone recorder is not available.")
                }
                AudioCaptureSource::SystemOutputLoopback => {
                    write!(f, "System output recorder is not available.")
                }
            },
        }
    }
}

/* ──────────────────────────────────────────────────────────────── */

pub(crate) fn create_raw_vad_detector(
    app_handle: &tauri::AppHandle,
    threshold: f32,
    backend: VadBackend,
) -> Result<Box<dyn VoiceActivityDetector>, anyhow::Error> {
    let detector: Box<dyn VoiceActivityDetector> = match backend {
        VadBackend::Silero => {
            let vad_path = app_handle
                .path()
                .resolve(
                    "resources/models/silero_vad_v4.onnx",
                    tauri::path::BaseDirectory::Resource,
                )
                .map_err(|e| anyhow::anyhow!("Failed to resolve VAD path: {e}"))?;
            Box::new(
                SileroVad::new(vad_path, threshold)
                    .map_err(|e| anyhow::anyhow!("Failed to create SileroVad: {e}"))?,
            )
        }
        VadBackend::Earshot => Box::new(
            EarshotVad::new(threshold)
                .map_err(|e| anyhow::anyhow!("Failed to create EarshotVad: {e}"))?,
        ),
    };

    Ok(detector)
}

pub(crate) fn create_smoothed_detector(
    app_handle: &tauri::AppHandle,
    settings: &AppSettings,
    backend: VadBackend,
) -> Result<SmoothedVad, anyhow::Error> {
    let detector = create_raw_vad_detector(app_handle, settings.vad_threshold, backend)?;

    let frame_samples = detector.frame_samples();
    let prefill_frames = frames_for_duration_ms(VAD_PREFILL_MS, frame_samples);
    let hangover_frames = frames_for_duration_ms(VAD_OFFLINE_HANGOVER_MS, frame_samples);
    let onset_frames = frames_for_duration_ms(VAD_ONSET_MS, frame_samples);
    let smoothed_vad =
        SmoothedVad::new(detector, prefill_frames, hangover_frames, onset_frames);

    Ok(smoothed_vad)
}

fn create_audio_recorder(
    app_handle: &tauri::AppHandle,
    settings: &AppSettings,
    backend: VadBackend,
) -> Result<AudioRecorder, anyhow::Error> {
    let mut recorder = AudioRecorder::new()
        .map_err(|e| anyhow::anyhow!("Failed to create AudioRecorder: {}", e))?;

    // Attach VAD when silence filtering is enabled.
    if settings.filter_silence {
        recorder = recorder.with_vad(Box::new(create_smoothed_detector(app_handle, settings, backend)?));
    }

    recorder = recorder
        .with_selected_channel(settings.selected_channel)
        .with_dpdfnet4_model_path(crate::audio_toolkit::audio::dpdfnet4::model_path(app_handle));
    #[cfg(target_os = "macos")]
    recorder.set_airpods_mode(settings.airpods_mode);

    recorder = recorder.with_level_callback({
        let app_handle = app_handle.clone();
        move |levels| {
            utils::emit_levels(&app_handle, &levels);
        }
    });

    Ok(recorder)
}

fn should_apply_extra_recording_buffer(settings: &AppSettings, binding_id: &str) -> bool {
    if settings.extra_recording_buffer_ms == 0 {
        return false;
    }

    let effective_provider = if binding_id == crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
        resolve_live_sound_provider(settings)
    } else {
        settings.transcription_provider
    };

    effective_provider == TranscriptionProvider::Local
}

/* ──────────────────────────────────────────────────────────────── */

/// One recording session's first-sample notification. Callers wait on a
/// dedicated worker so shortcut handling never blocks on slow audio hardware.
pub struct RecordingReadiness {
    receiver: mpsc::Receiver<()>,
    generation: u64,
    source: AudioCaptureSource,
}

impl RecordingReadiness {
    pub fn wait(self) -> bool {
        self.receiver.recv().is_ok()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_microphone(&self) -> bool {
        self.source == AudioCaptureSource::Microphone
    }
}

type LiveHistoryAudio = Arc<Mutex<Vec<f32>>>;

#[derive(Clone)]
pub struct AudioRecordingManager {
    /// Never assign through this directly — route every write through
    /// `set_state()`, which keeps `recording_active` in sync.
    state: Arc<Mutex<RecordingState>>,
    mode: Arc<Mutex<MicrophoneMode>>,
    mic: Arc<Mutex<MicRetention>>,
    app_handle: tauri::AppHandle,

    recorder: Arc<Mutex<Option<AudioRecorder>>>,
    is_open: Arc<Mutex<bool>>,
    is_recording: Arc<Mutex<bool>>,
    mute_state: Arc<Mutex<MuteState>>,
    paused_media_sessions: Arc<Mutex<Vec<String>>>,
    close_generation: Arc<AtomicU64>,
    preroll_owner: Arc<AtomicU64>,
    cancel_generation: Arc<AtomicU64>,
    active_selection: Arc<Mutex<Option<ActiveRecorderSelection>>>,
    stream_frame_callback: Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_callback: Arc<Mutex<Option<StreamFrameCallback>>>,
    // Keep the exact enhanced live stream, including pauses removed by VAD.
    live_history_audio: Arc<Mutex<Option<LiveHistoryAudio>>>,
    /// Lock-free mirror of "is the state in {Recording, Stopping}",
    /// maintained by `set_state()`. The hot-path `is_recording()` reads THIS
    /// instead of the std `state` mutex, so a UI poll can no longer deadlock
    /// the main/webview thread when a worker holds `state` across a slow
    /// CoreAudio open/close.
    recording_active: Arc<AtomicBool>,
    /// Invalidates delayed first-sample UI/chime work after stop or cancel.
    capture_generation: Arc<AtomicU64>,
    cached_device: Arc<Mutex<Option<(ActiveRecorderSelection, cpal::Device)>>>,
}

#[derive(Default)]
struct MicRetention {
    generation: u64,
    paused: bool,
    close_after_capture: bool,
    stream: Option<Activity>,
}

impl MicRetention {
    fn stop(&mut self, generation: u64, busy: bool) -> bool {
        if self.generation != generation || self.stream.is_none() || self.paused {
            return false;
        }
        self.paused = true;
        self.close_after_capture = busy;
        true
    }

    fn allow_open(&mut self, source: AudioCaptureSource, trigger: Trigger) -> bool {
        if source != AudioCaptureSource::Microphone { return true; }
        if trigger == Trigger::Dictation { self.paused = false; }
        !self.paused
    }

    fn publish(&self, always: bool, busy: bool) {
        let row = self.stream.clone().filter(|_| always).map(|mut row| {
            row.state = if self.paused { ActivityState::Stopping }
                else if busy { ActivityState::Busy } else { ActivityState::Ready };
            row
        });
        publish(None, row.into_iter().collect());
    }

    fn closed(&mut self, generation: u64) {
        if self.generation == generation {
            self.stream = None;
            publish(None, vec![]);
        }
    }
}

impl AudioRecordingManager {
    fn publish_mic(&self) {
        let always = matches!(*self.mode.lock().unwrap(), MicrophoneMode::AlwaysOn);
        self.mic.lock().unwrap().publish(always, self.is_recording());
    }

    fn forget_mic(&self) {
        let mut mic = self.mic.lock().unwrap();
        let generation = mic.generation;
        mic.closed(generation);
    }

    pub(crate) fn stop_always_on_temporarily(&self, generation: u64) -> bool {
        let state = self.state.lock().unwrap();
        let busy = !matches!(*state, RecordingState::Idle);
        if !matches!(*self.mode.lock().unwrap(), MicrophoneMode::AlwaysOn)
            || !self.mic.lock().unwrap().stop(generation, busy) {
            return false;
        }
        self.publish_mic();
        if !busy { self.stop_microphone_stream(); }
        true
    }

    /* ---------- construction ------------------------------------------------ */

    pub fn new(app: &tauri::AppHandle) -> Result<Self, anyhow::Error> {
        let settings = get_settings(app);
        let mode = if settings.always_on_microphone {
            MicrophoneMode::AlwaysOn
        } else {
            MicrophoneMode::OnDemand
        };

        let manager = Self {
            state: Arc::new(Mutex::new(RecordingState::Idle)),
            mode: Arc::new(Mutex::new(mode.clone())),
            mic: Default::default(),
            app_handle: app.clone(),

            recorder: Arc::new(Mutex::new(None)),
            is_open: Arc::new(Mutex::new(false)),
            is_recording: Arc::new(Mutex::new(false)),
            mute_state: Arc::new(Mutex::new(MuteState::default())),
            paused_media_sessions: Arc::new(Mutex::new(Vec::new())),
            close_generation: Arc::new(AtomicU64::new(0)),
            preroll_owner: Arc::new(AtomicU64::new(0)),
            cancel_generation: Arc::new(AtomicU64::new(0)),
            active_selection: Arc::new(Mutex::new(None)),
            stream_frame_callback: Arc::new(Mutex::new(None)),
            monitor_frame_callback: Arc::new(Mutex::new(None)),
            live_history_audio: Arc::new(Mutex::new(None)),
            recording_active: Arc::new(AtomicBool::new(false)),
            capture_generation: Arc::new(AtomicU64::new(0)),
            cached_device: Arc::new(Mutex::new(None)),
        };

        // Always-on? Open immediately, but keep startup usable if capture is
        // unavailable. Recording start retries and surfaces its own errors.
        if matches!(mode, MicrophoneMode::AlwaysOn) {
            if let Err(e) = manager.open_startup_microphone() {
                warn!(
                    "Failed to open always-on microphone stream at startup ({e}); will retry on the next recording start"
                );
            }
        }

        Ok(manager)
    }

    /* ---------- helper methods --------------------------------------------- */

    fn get_effective_microphone_selection(
        &self,
        settings: &AppSettings,
    ) -> (Option<String>, bool) {
        if settings.clamshell_microphone.is_some() {
            let clamshell_started = Instant::now();
            let is_clamshell = clamshell::is_clamshell().unwrap_or(false);
            debug!(
                "device resolve: clamshell_check={:?} (clamshell={})",
                clamshell_started.elapsed(),
                is_clamshell
            );
            if is_clamshell {
                return (settings.clamshell_microphone.clone(), false);
            }
        }

        (
            settings.selected_microphone.clone(),
            settings.selected_microphone.is_some(),
        )
    }

    pub fn invalidate_device_cache(&self) {
        *self.cached_device.lock().unwrap() = None;
    }

    fn resolve_selection_for_binding(
        &self,
        settings: &AppSettings,
        binding_id: Option<&str>,
    ) -> ActiveRecorderSelection {
        let use_live_sound_output = binding_id
            == Some(crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
            && settings.live_sound_capture_source == LiveSoundCaptureSource::SystemOutput;

        if use_live_sound_output {
            ActiveRecorderSelection {
                source: AudioCaptureSource::SystemOutputLoopback,
                device_name: settings.selected_output_device.clone(),
                clear_selected_microphone_on_fallback: false,
            }
        } else {
            let (device_name, clear_selected_microphone_on_fallback) =
                self.get_effective_microphone_selection(settings);
            ActiveRecorderSelection {
                source: AudioCaptureSource::Microphone,
                device_name,
                clear_selected_microphone_on_fallback,
            }
        }
    }

    fn resolve_device_for_selection(
        &self,
        selection: &ActiveRecorderSelection,
    ) -> CaptureDeviceResolution {
        let Some(device_name) = selection.device_name.as_ref() else {
            return CaptureDeviceResolution {
                device: None,
                unavailable_selected_microphone: None,
            };
        };

        if let Some((cached_selection, device)) = self.cached_device.lock().unwrap().as_ref() {
            if cached_selection == selection {
                debug!("device resolve: cache hit for '{}'", device_name);
                return CaptureDeviceResolution {
                    device: Some(device.clone()),
                    unavailable_selected_microphone: None,
                };
            }
        }

        let enumerate_started = Instant::now();
        let listed_devices = match selection.source {
            AudioCaptureSource::Microphone => list_input_devices(),
            AudioCaptureSource::SystemOutputLoopback => list_output_devices(),
        };

        let (device, enumeration_succeeded) = match listed_devices {
            Ok(devices) => (
                devices
                    .into_iter()
                    .find(|d| d.name == *device_name)
                    .map(|d| d.device),
                true,
            ),
            Err(e) => {
                debug!("Failed to list devices, using default: {}", e);
                (None, false)
            }
        };
        debug!(
            "device resolve: enumerate={:?} (found={})",
            enumerate_started.elapsed(),
            device.is_some()
        );
        if let Some(device) = &device {
            *self.cached_device.lock().unwrap() = Some((selection.clone(), device.clone()));
        }
        let unavailable_selected_microphone = if enumeration_succeeded
            && device.is_none()
            && selection.clear_selected_microphone_on_fallback
        {
            Some(device_name.clone())
        } else {
            None
        };

        CaptureDeviceResolution {
            device,
            unavailable_selected_microphone,
        }
    }

    /// Keep persisted settings and the UI aligned after the system-default
    /// microphone successfully replaces a selected device that disappeared.
    fn persist_default_microphone_after_fallback(&self, unavailable_name: &str) {
        let mut settings = get_settings(&self.app_handle);
        if settings.selected_microphone.as_deref() != Some(unavailable_name) {
            return;
        }

        settings.selected_microphone = None;
        write_settings(&self.app_handle, settings);
        crate::managers::microphone_auto_switch::emit_audio_input_state_changed(&self.app_handle);
    }

    fn should_use_lazy_stream_close(&self) -> bool {
        if !get_settings(&self.app_handle).lazy_stream_close {
            return false;
        }

        self.active_selection
            .lock()
            .unwrap()
            .as_ref()
            .map(|selection| selection.source == AudioCaptureSource::Microphone)
            .unwrap_or(false)
    }

    fn schedule_lazy_close(&self) {
        let generation = self.close_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let app_handle = self.app_handle.clone();

        std::thread::spawn(move || {
            std::thread::sleep(STREAM_IDLE_TIMEOUT);
            let manager = app_handle.state::<Arc<AudioRecordingManager>>();
            let state = manager.state.lock().unwrap();

            if manager.close_generation.load(Ordering::SeqCst) == generation
                && matches!(*state, RecordingState::Idle)
            {
                info!(
                    "Closing idle microphone stream after {:?}",
                    STREAM_IDLE_TIMEOUT
                );
                manager.stop_microphone_stream();
            }
        });
    }

    /* ---------- microphone life-cycle -------------------------------------- */

    /// Applies mute if mute_while_recording is enabled and stream is open.
    /// The user's previous mute state is captured once per recording.
    pub fn apply_mute(&self) {
        let settings = get_settings(&self.app_handle);
        if !settings.mute_while_recording {
            return;
        }

        let is_open = self.is_open.lock().unwrap();
        if !*is_open {
            return;
        }

        // Before muting, ensure we didn't cancel/stop recording while waiting
        if !self.is_recording() {
            return;
        }

        let mut mute_state = self.mute_state.lock().unwrap();
        if mute_state.did_mute {
            return;
        }

        mute_state.previously_muted = get_mute();
        set_mute(true);
        mute_state.did_mute = true;
        debug!(
            "Mute applied (previously_muted={:?})",
            mute_state.previously_muted
        );
    }

    /// Keep a delayed/startup mute attached to the recording that requested it.
    /// Holding state prevents stop or another start from racing the mute write.
    pub fn apply_mute_for_generation(&self, generation: u64) {
        let state = self.state.lock().unwrap();
        if matches!(*state, RecordingState::Recording { .. })
            && self.is_recording_readiness_current(generation)
        {
            self.apply_mute();
        }
    }

    /// Pauses active media if pause_media_while_recording is enabled.
    pub fn apply_media_pause(&self) {
        let settings = get_settings(&self.app_handle);
        if !settings.pause_media_while_recording {
            return;
        }

        // Before pausing, ensure we didn't cancel/stop recording while waiting.
        if !self.is_recording() {
            return;
        }

        let mut paused_guard = self.paused_media_sessions.lock().unwrap();
        if !paused_guard.is_empty() {
            return;
        }

        let paused_sessions = pause_media_playback();
        if !paused_sessions.is_empty() {
            debug!(
                "Paused {} media session(s) while recording",
                paused_sessions.len()
            );
        }
        *paused_guard = paused_sessions;
    }

    /// Removes AIVO's mute while preserving an intentional pre-existing mute.
    pub fn remove_mute(&self) {
        let mut mute_state = self.mute_state.lock().unwrap();
        if mute_state.did_mute {
            restore_mute(mute_state.previously_muted);
            mute_state.did_mute = false;
            debug!(
                "Mute removed (restored previously_muted={:?})",
                mute_state.previously_muted
            );
        }
    }

    /// Resumes media sessions that this recording paused.
    pub fn resume_media_if_paused(&self) {
        let mut paused_guard = self.paused_media_sessions.lock().unwrap();
        if paused_guard.is_empty() {
            return;
        }

        resume_media_playback(&paused_guard);
        debug!(
            "Requested resume for {} media session(s)",
            paused_guard.len()
        );
        paused_guard.clear();
    }

    fn open_startup_microphone(&self) -> Result<(), anyhow::Error> {
        let state = self.state.lock().unwrap();
        if !matches!(*state, RecordingState::Idle) {
            return Ok(());
        }
        let settings = get_settings(&self.app_handle);
        let selection = self.resolve_selection_for_binding(&settings, None);
        self.open_selection(selection, &settings, Trigger::AppStart)
    }

    /// UI device refresh may reconcile a warm default microphone, but must
    /// preserve an active session, loopback, and any explicit device choice.
    pub fn refresh_default_microphone_stream(&self) -> Result<(), anyhow::Error> {
        let state = self.state.lock().unwrap();
        if !matches!(*state, RecordingState::Idle) || !*self.is_open.lock().unwrap() {
            return Ok(());
        }
        let settings = get_settings(&self.app_handle);
        let selection = self.resolve_selection_for_binding(&settings, None);
        if selection.source != AudioCaptureSource::Microphone || selection.device_name.is_some() {
            return Ok(());
        }
        if self.active_selection.lock().unwrap().as_ref() != Some(&selection) {
            return Ok(());
        }
        let reopened = self.ensure_stream_for_selection(selection, &settings, Trigger::SettingsChange, None)?;
        if reopened && matches!(*self.mode.lock().unwrap(), MicrophoneMode::OnDemand) {
            if self.should_use_lazy_stream_close() {
                self.schedule_lazy_close();
            } else {
                self.stop_microphone_stream();
            }
        }
        Ok(())
    }

    pub fn preload_audio_recorder(&self) -> Result<(), anyhow::Error> {
        // Serialize the detached preload with Filter Silence/backend changes.
        // Read settings only after taking the state lock so a stale snapshot
        // cannot install an obsolete recorder after invalidation completes.
        let state_guard = self.state.lock().unwrap();
        if !matches!(*state_guard, RecordingState::Idle) {
            return Ok(());
        }
        let settings = get_settings(&self.app_handle);
        self.ensure_recorder(&settings)
    }

    fn ensure_recorder(&self, settings: &AppSettings) -> Result<(), anyhow::Error> {
        if self.recorder.lock().unwrap().is_none() {
            // Build outside the recorder mutex: Silero model initialization can
            // be comparatively slow, and a candidate must be fully valid before
            // it becomes visible to the rest of the manager.
            let recorder = create_audio_recorder(&self.app_handle, settings, settings.vad_backend)?;
            let mut recorder_guard = self.recorder.lock().unwrap();
            if recorder_guard.is_none() {
                let callback = self
                    .stream_frame_callback
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                recorder.set_stream_frame_callback(callback);
                let monitor_callback = self
                    .monitor_frame_callback
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                recorder.set_monitor_frame_callback(monitor_callback);
                *recorder_guard = Some(recorder);
            }
        }

        Ok(())
    }

    /// Replace the recording-side VAD while idle. A candidate is constructed
    /// before the current recorder is discarded; a warm stream is reopened on
    /// the same source/device and rolled back on failure.
    pub fn update_vad_backend(&self, backend: VadBackend) -> Result<(), anyhow::Error> {
        let state_guard = self.state.lock().unwrap();
        if !matches!(*state_guard, RecordingState::Idle) {
            return Err(anyhow::anyhow!(
                "Cannot change the VAD backend while recording"
            ));
        }

        let settings = get_settings(&self.app_handle);
        if !settings.filter_silence {
            return Ok(());
        }

        // Build and validate the new detector before touching the active one.
        let replacement = create_audio_recorder(&self.app_handle, &settings, backend)?;

        let was_open = *self.is_open.lock().unwrap();
        let restart_selection = self.active_selection.lock().unwrap().clone();
        if was_open {
            self.stop_microphone_stream();
        }

        let previous_recorder = {
            let mut recorder_guard = self.recorder.lock().unwrap();
            let callback = self
                .stream_frame_callback
                .lock()
                .ok()
                .and_then(|guard| guard.clone());
            replacement.set_stream_frame_callback(callback);
            let monitor_callback = self
                .monitor_frame_callback
                .lock()
                .ok()
                .and_then(|guard| guard.clone());
            replacement.set_monitor_frame_callback(monitor_callback);
            recorder_guard.replace(replacement)
        };
        if !was_open {
            info!(
                "Prepared {:?} VAD backend while capture was closed",
                backend
            );
            return Ok(());
        }

        let reopen_selection = restart_selection
            .clone()
            .unwrap_or_else(|| self.resolve_selection_for_binding(&settings, None));
        if let Err(change_error) = self.start_stream_for_selection(reopen_selection, &settings) {
            // Close the partial candidate before restoring the known-good
            // recorder. Do not hold the recorder mutex while opening again.
            let candidate = self.recorder.lock().unwrap().take();
            if let Some(mut recorder) = candidate {
                let _ = recorder.close();
            }
            *self.recorder.lock().unwrap() = previous_recorder;

            let rollback_selection = restart_selection
                .unwrap_or_else(|| self.resolve_selection_for_binding(&settings, None));
            if let Err(rollback_error) =
                self.start_stream_for_selection(rollback_selection, &settings)
            {
                error!(
                    "Failed to restore audio capture after VAD backend change failed: {rollback_error}"
                );
            }
            return Err(anyhow::anyhow!(
                "Failed to reopen audio capture with {:?} VAD: {change_error}",
                backend
            ));
        }

        info!("VAD backend changed to {:?}", backend);
        Ok(())
    }

    fn start_stream_for_selection(
        &self,
        selection: ActiveRecorderSelection,
        settings: &AppSettings,
    ) -> Result<(), anyhow::Error> {
        self.open_selection(selection, settings, Trigger::SettingsChange)
    }

    fn open_selection(&self, selection: ActiveRecorderSelection, settings: &AppSettings, trigger: Trigger) -> Result<(), anyhow::Error> {
        self.close_generation.fetch_add(1, Ordering::SeqCst);
        self.ensure_stream_for_selection(selection, settings, trigger, None).map(|_| ())
    }

    /// Returns whether a stream was opened, preserving idle-close ownership
    /// when an existing stream is already healthy and uses the right device.
    fn ensure_stream_for_selection(
        &self,
        mut selection: ActiveRecorderSelection,
        settings: &AppSettings,
        trigger: Trigger,
        preroll: Option<u64>,
    ) -> Result<bool, anyhow::Error> {
        if !self.mic.lock().unwrap().allow_open(selection.source, trigger) { return Ok(false); }
        let is_open = *self.is_open.lock().unwrap();
        let active_selection = self.active_selection.lock().unwrap().clone();
        if is_open && active_selection.as_ref() == Some(&selection) {
            // `is_open` only records that we opened a stream at some point, not
            // that one is still healthy. If cpal has reported a stream error or
            // the capture worker exited, rebuild before the next recording.
            let needs_reopen = self
                .recorder
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|rec| rec.needs_reopen());
            let default_device_changed = !needs_reopen
                && selection.source == AudioCaptureSource::Microphone
                && selection.device_name.is_none()
                && crate::audio_toolkit::get_cpal_host()
                    .default_input_device()
                    .is_some_and(|device| {
                        self.recorder
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|rec| !rec.is_using_device(&device))
                    });

            if !needs_reopen && !default_device_changed {
                trace!(
                    "Audio capture stream already active for {:?}",
                    selection.source
                );
                return Ok(false);
            }

            if default_device_changed {
                info!("System default microphone changed; reopening capture before recording");
            } else {
                warn!(
                    "Audio capture stream for {:?} is no longer running; reopening",
                    selection.source
                );
            }
            if let Some(rec) = self.recorder.lock().unwrap().as_mut() {
                if default_device_changed {
                    rec.invalidate_device_config_cache();
                }
                let _ = rec.close();
            }
            *self.is_recording.lock().unwrap() = false;
            *self.is_open.lock().unwrap() = false;
            *self.active_selection.lock().unwrap() = None;
            self.resume_media_if_paused();
            self.invalidate_device_cache();
            self.forget_mic();
            // Fall through and open a fresh stream.
        } else if is_open {
            self.stop_microphone_stream();
        }

        self.close_generation.fetch_add(1, Ordering::SeqCst);
        let start_time = Instant::now();

        // Don't mute immediately - caller will handle muting after audio feedback.
        // Restore a stale forced mute instead of merely forgetting about it.
        {
            let mut mute_state = self.mute_state.lock().unwrap();
            if mute_state.did_mute {
                restore_mute(mute_state.previously_muted);
                mute_state.did_mute = false;
            }
        }
        self.paused_media_sessions.lock().unwrap().clear();

        self.ensure_recorder(settings)?;

        let resolve_started = Instant::now();
        let mut resolution = self.resolve_device_for_selection(&selection);
        // Defer fallback, settings writes and retries to an admitted start.
        if preroll.is_some() && selection.device_name.is_some() && resolution.device.is_none() {
            return Err(anyhow::anyhow!("Selected microphone unavailable"));
        }
        let resolve_elapsed = resolve_started.elapsed();

        let open_started = Instant::now();
        let mut recorder_opt = self.recorder.lock().unwrap();
        if let Some(rec) = recorder_opt.as_mut() {
            let boost_device_name = if resolution.unavailable_selected_microphone.is_some() {
                None
            } else {
                selection.device_name.as_deref()
            };
            rec.set_microphone_input_boost_db(
                settings.microphone_input_boost_db_for_device(boost_device_name),
            );
            rec.set_microphone_noise_cancellation(
                selection.source == AudioCaptureSource::Microphone
                    && settings.microphone_noise_cancellation_enabled,
                settings.microphone_noise_cancellation_method,
            );
            if let Err(first_err) =
                rec.open_with_preroll(resolution.device.clone(), selection.source, preroll)
            {
                if preroll.is_some() { return Err(anyhow::anyhow!("{first_err}")); }
                warn!("Recorder open failed ({first_err}); re-resolving device and retrying once");
                self.invalidate_device_cache();
                resolution = self.resolve_device_for_selection(&selection);
                let boost_device_name = if resolution.unavailable_selected_microphone.is_some() {
                    None
                } else {
                    selection.device_name.as_deref()
                };
                rec.set_microphone_input_boost_db(
                    settings.microphone_input_boost_db_for_device(boost_device_name),
                );
                rec.open_with_source(resolution.device.clone(), selection.source)
                    .map_err(|e| anyhow::anyhow!("Failed to open recorder: {}", e))?;
            }
        }
        if selection.source == AudioCaptureSource::Microphone {
            if let Some(rec) = recorder_opt.as_ref().filter(|rec| !rec.needs_reopen()) {
                let ended = rec.stream_ended();
                let mut mic = self.mic.lock().unwrap();
                mic.generation += 1;
                let generation = mic.generation;
                if !ended.is_cancelled() {
                    mic.stream = Some(Activity {
                        id: format!("mic:{generation}"), state: ActivityState::Ready, kind: None,
                        started_ms: chrono::Utc::now().timestamp_millis(), trigger,
                        started_by: None, active_owner: None, profile: None, policies: vec![],
                        pid: None, ram_bytes: None,
                    });
                    let retention = self.mic.clone();
                    tauri::async_runtime::spawn(async move {
                        ended.cancelled().await;
                        retention.lock().unwrap().closed(generation);
                    });
                }
            }
        }
        drop(recorder_opt);
        self.publish_mic();

        if resolution.unavailable_selected_microphone.is_some() {
            selection.device_name = None;
            selection.clear_selected_microphone_on_fallback = false;
        }

        *self.is_open.lock().unwrap() = true;
        *self.active_selection.lock().unwrap() = Some(selection.clone());

        if let Some(unavailable_name) = resolution.unavailable_selected_microphone {
            self.persist_default_microphone_after_fallback(&unavailable_name);
        }

        info!(
            "Audio capture stream initialized for {:?} in {:?}",
            selection.source,
            start_time.elapsed()
        );
        debug!(
            "audio stream breakdown: device_resolve={:?} open={:?}",
            resolve_elapsed,
            open_started.elapsed()
        );
        Ok(true)
    }

    pub fn stop_microphone_stream(&self) {
        self.close_generation.fetch_add(1, Ordering::SeqCst);
        let mut open_flag = self.is_open.lock().unwrap();
        if !*open_flag {
            return;
        }

        {
            let mut mute_state = self.mute_state.lock().unwrap();
            if mute_state.did_mute {
                restore_mute(mute_state.previously_muted);
            }
            *mute_state = MuteState::default();
        }
        self.resume_media_if_paused();

        if let Some(rec) = self.recorder.lock().unwrap().as_mut() {
            // If still recording, stop first.
            if *self.is_recording.lock().unwrap() {
                let _ = rec.stop();
                *self.is_recording.lock().unwrap() = false;
            }
            let _ = rec.close();
        }

        self.forget_mic();
        *open_flag = false;
        *self.active_selection.lock().unwrap() = None;
        debug!("Audio capture stream stopped");
    }

    /* ---------- mode switching --------------------------------------------- */

    pub fn update_mode(&self, new_mode: MicrophoneMode) -> Result<(), anyhow::Error> {
        // Keep mode-driven stream changes atomic with recording start and VAD
        // backend replacement.
        let state = self.state.lock().unwrap();
        let cur_mode = self.mode.lock().unwrap().clone();

        match (cur_mode, &new_mode) {
            (MicrophoneMode::AlwaysOn, MicrophoneMode::OnDemand) => {
                if matches!(*state, RecordingState::Idle) {
                    self.stop_microphone_stream();
                }
            }
            (MicrophoneMode::OnDemand, MicrophoneMode::AlwaysOn) => {
                let mut mic = self.mic.lock().unwrap();
                mic.paused = false;
                mic.close_after_capture = false;
                drop(mic);
                // Keep the current capture (including loopback) intact. The
                // next idle/start transition can apply a pending device change.
                if matches!(*state, RecordingState::Idle) {
                    let settings = get_settings(&self.app_handle);
                    let selection = self.resolve_selection_for_binding(&settings, None);
                    self.start_stream_for_selection(selection, &settings)?;
                }
            }
            _ => {}
        }

        *self.mode.lock().unwrap() = new_mode;
        self.publish_mic();
        Ok(())
    }

    /* ---------- recording --------------------------------------------------- */

    /// The one place `state` is written. Derives `recording_active` (the
    /// lock-free mirror read by `is_recording()`) from the new value itself.
    fn set_state(&self, guard: &mut RecordingState, new_state: RecordingState) {
        *guard = new_state;
        self.recording_active.store(
            matches!(
                *guard,
                RecordingState::Recording { .. } | RecordingState::Stopping
            ),
            Ordering::SeqCst,
        );
        self.publish_mic();
    }

    pub(crate) fn try_start_recording_detailed(
        &self,
        binding_id: &str,
        operation_id: u64,
        stream_callback: Option<StreamFrameCallback>,
        shared: Option<&crate::platform_shortcuts::SharedPress>,
        live_bitrate_kbps: Option<u16>,
        live_upload: Option<super::stt_audio::LiveAudioSink>,
    ) -> Result<RecordingReadiness, StartRecordingError> {
        let settings = get_settings(&self.app_handle);
        let selection = self.resolve_selection_for_binding(&settings, Some(binding_id));
        if selection.source == AudioCaptureSource::Microphone {
            if let Err(err) =
                crate::managers::microphone_auto_switch::reconcile_selected_microphone_before_recording(
                    &self.app_handle,
                )
            {
                warn!(
                    "Failed to reconcile selected microphone before recording starts: {}",
                    err
                );
            }
        }

        // Automatic selection may have changed the microphone and reopened
        // capture. Start with that fresh selection, not the pre-reconcile one.
        let settings = get_settings(&self.app_handle);
        let selection = self.resolve_selection_for_binding(&settings, Some(binding_id));
        let mut state = self.state.lock().unwrap();

        if let RecordingState::Idle = *state {
            let cancelled = || shared.is_some_and(|press| press.capture_cancelled(self));
            if cancelled() {
                self.discard_idle_preroll();
                return Err(StartRecordingError::Cancelled);
            }
            if let Some(callback) = stream_callback {
                self.set_stream_frame_callback(callback);
            }
            // Ensure the correct capture source is open for this binding.
            if let Err(e) = self.open_selection(selection.clone(), &settings, Trigger::Dictation) {
                let message = e.to_string();
                error!("Failed to open audio capture stream: {}", message);
                return Err(StartRecordingError::StreamOpenFailed {
                    source: selection.source,
                    message,
                });
            }

            let recorder = self.recorder.lock().unwrap();
            if let Some(rec) = recorder.as_ref() {
                let capture_settings = get_settings(&self.app_handle);
                rec.set_microphone_noise_cancellation(
                    capture_settings.microphone_noise_cancellation_enabled,
                    capture_settings.microphone_noise_cancellation_method,
                );
                #[cfg(target_os = "macos")]
                rec.set_airpods_mode(capture_settings.airpods_mode);
                if cancelled() {
                    drop(recorder);
                    self.discard_idle_preroll();
                    return Err(StartRecordingError::Cancelled);
                }
                let owner = shared.and_then(|press| press.owner(operation_id, binding_id, &capture_settings));
                super::stt_audio::keep_live_clip(None);
                let live_encoder = live_bitrate_kbps
                    .and_then(|bitrate| super::stt_audio::LiveEncoder::start(bitrate, live_upload));
                let receiver = rec.start_with_preroll(owner, live_encoder).map_err(|err| {
                    drop(recorder);
                    if shared.is_some() { self.discard_idle_preroll(); }
                    let message = err.to_string();
                    error!(
                        "Failed to start recorder for binding {binding_id}: {}",
                        message
                    );
                    StartRecordingError::RecorderStartFailed {
                        source: selection.source,
                        message,
                    }
                })?;
                self.preroll_owner.store(0, Ordering::Release);
                let generation = self.capture_generation.fetch_add(1, Ordering::AcqRel) + 1;

                *self.is_recording.lock().unwrap() = true;
                self.set_state(
                    &mut state,
                    RecordingState::Recording {
                        binding_id: binding_id.to_string(),
                        operation_id,
                    },
                );
                debug!("Recording requested for binding {binding_id}");
                return Ok(RecordingReadiness {
                    receiver,
                    generation,
                    source: selection.source,
                });
            }
            error!("Recorder not available");
            Err(StartRecordingError::RecorderUnavailable {
                source: selection.source,
            })
        } else {
            Err(StartRecordingError::AlreadyRecording)
        }
    }

    pub fn update_selected_device(&self) -> Result<(), anyhow::Error> {
        // A persisted device change may arrive during recording. Defer the
        // physical reopen instead of interrupting capture, and serialize idle
        // reopens with VAD/backend replacement.
        let state = self.state.lock().unwrap();
        self.invalidate_device_cache();
        if !matches!(*state, RecordingState::Idle) {
            debug!("Deferring audio device reopen until the active recording finishes");
            return Ok(());
        }
        let current_selection = self.active_selection.lock().unwrap().clone();
        if *self.is_open.lock().unwrap()
            && current_selection
                .as_ref()
                .map(|selection| selection.source == AudioCaptureSource::Microphone)
                .unwrap_or(false)
        {
            let settings = get_settings(&self.app_handle);
            self.stop_microphone_stream();
            let selection = self.resolve_selection_for_binding(&settings, None);
            self.start_stream_for_selection(selection, &settings)?;
        }
        Ok(())
    }

    /// Apply and persist the opt-in workaround while capture is idle. The shared
    /// flag also updates a warm recorder without reopening its microphone stream.
    #[cfg(target_os = "macos")]
    pub fn update_airpods_mode(&self, enabled: bool) -> Result<(), String> {
        let _settings_guard = crate::settings::lock_settings_mutation("changing AirPods mode")?;
        let state = self.state.lock().unwrap();
        if !matches!(*state, RecordingState::Idle) {
            return Err("Cannot change AirPods mode while recording".to_string());
        }
        let mut settings = get_settings(&self.app_handle);
        let previous = settings.airpods_mode;
        settings.airpods_mode = enabled;
        let recorder = self.recorder.lock().unwrap();
        if let Some(recorder) = recorder.as_ref() {
            recorder.set_airpods_mode(enabled);
        }
        if let Err(error) = crate::settings::write_settings_checked(&self.app_handle, settings) {
            if let Some(recorder) = recorder.as_ref() {
                recorder.set_airpods_mode(previous);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn update_selected_channel(
        &self,
        selected_channel: Option<u16>,
    ) -> Result<(), anyhow::Error> {
        // Restarting capture would discard an active recording, so serialize
        // the change against recording start/stop.
        let state = self.state.lock().unwrap();
        if !matches!(*state, RecordingState::Idle) {
            return Err(anyhow::anyhow!(
                "Cannot change the input channel while recording"
            ));
        }

        let previous_channel = get_settings(&self.app_handle).selected_channel;
        let restart_selection = self.active_selection.lock().unwrap().clone();
        let restart_microphone = *self.is_open.lock().unwrap()
            && restart_selection
                .as_ref()
                .is_some_and(|selection| selection.source == AudioCaptureSource::Microphone);

        if restart_microphone {
            self.stop_microphone_stream();
        }
        if let Some(recorder) = self.recorder.lock().unwrap().as_mut() {
            recorder.set_selected_channel(selected_channel);
        }

        if restart_microphone {
            let settings = get_settings(&self.app_handle);
            let selection = restart_selection
                .unwrap_or_else(|| self.resolve_selection_for_binding(&settings, None));
            if let Err(error) = self.start_stream_for_selection(selection, &settings) {
                if let Some(recorder) = self.recorder.lock().unwrap().as_mut() {
                    recorder.set_selected_channel(previous_channel);
                }
                return Err(error);
            }
        }

        drop(state);
        Ok(())
    }

    /// Recreate the recorder from current settings (for VAD/silence toggle changes).
    /// Restarts the stream if it was already open.
    /// Returns an error if capture is active or the stream cannot be reopened.
    pub fn invalidate_recorder(&self) -> Result<(), String> {
        // Keep state locked for the full operation so a new recording cannot begin
        // between our safety check and stream restart.
        let state_guard = self.state.lock().unwrap();
        if !matches!(*state_guard, RecordingState::Idle) {
            warn!("Refusing to invalidate recorder while recording is active");
            return Err("Cannot change Filter Silence while recording is active".to_string());
        }

        let was_open = *self.is_open.lock().unwrap();
        let restart_selection = self.active_selection.lock().unwrap().clone();
        if was_open {
            self.stop_microphone_stream();
        }

        *self.recorder.lock().unwrap() = None;
        debug!("Recorder invalidated (will be re-created on next use)");

        if was_open {
            let settings = get_settings(&self.app_handle);
            let selection = restart_selection
                .unwrap_or_else(|| self.resolve_selection_for_binding(&settings, None));
            if let Err(e) = self.start_stream_for_selection(selection, &settings) {
                error!("Failed to restart audio capture stream after recorder invalidation: {e}");
                // The caller will roll settings back. Do not keep a recorder
                // configured with the rejected settings for the next start.
                *self.recorder.lock().unwrap() = None;
                return Err(format!("Failed to restart audio capture stream: {e}"));
            }
        }

        Ok(())
    }

    pub fn cancel_generation(&self) -> u64 {
        self.cancel_generation.load(Ordering::Acquire)
    }

    pub fn was_cancelled_since(&self, generation: u64) -> bool {
        self.cancel_generation.load(Ordering::Acquire) != generation
    }

    /// Prevent a slow audio device from producing a ready event or start chime
    /// after the active recording has already stopped or been cancelled.
    pub fn invalidate_recording_readiness(&self) {
        self.capture_generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn is_recording_readiness_current(&self, generation: u64) -> bool {
        self.capture_generation.load(Ordering::Acquire) == generation
    }

    /// Claim only this operation's capture. The Stopping state prevents reuse
    /// until its worker and callback cleanup complete, without a session/UI lock.
    pub fn stop_recording_if_matches(
        &self,
        binding_id: &str,
        operation_id: u64,
    ) -> Result<Option<Vec<f32>>, String> {
        let cancel_generation = self.cancel_generation();
        let mut state = self.state.lock().unwrap();

        match *state {
            RecordingState::Recording {
                binding_id: ref active,
                operation_id: active_operation_id,
            } if active == binding_id && active_operation_id == operation_id =>
            {
                self.invalidate_recording_readiness();
                self.set_state(&mut state, RecordingState::Stopping);
                drop(state);

                let settings = get_settings(&self.app_handle);
                if should_apply_extra_recording_buffer(&settings, binding_id) {
                    debug!(
                        "Extra local recording buffer: sleeping {}ms before stopping",
                        settings.extra_recording_buffer_ms
                    );
                    let buffer = Duration::from_millis(settings.extra_recording_buffer_ms);
                    let started = Instant::now();
                    while started.elapsed() < buffer {
                        if self.was_cancelled_since(cancel_generation) {
                            debug!("Recording stop cancelled during extra buffer");
                            break;
                        }
                        let remaining = buffer.saturating_sub(started.elapsed());
                        std::thread::sleep(remaining.min(Duration::from_millis(25)));
                    }
                }

                let is_microphone = self.active_selection.lock().unwrap().as_ref()
                    .is_some_and(|selection| selection.source == AudioCaptureSource::Microphone);
                let mut input_silent = false;
                let mut interruption = None;
                let mut capture_error = None;
                let mut live_clip = None;
                let samples = if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
                    match stop_capture_result(rec.stop_with_report()) {
                        Ok(report) => {
                            input_silent = report.input_silent;
                            interruption = report.interruption;
                            live_clip = report.live_clip;
                            report.samples
                        },
                        Err(message) => {
                            capture_error = Some(message.clone());
                            error!("{}", message);
                            Vec::new()
                        }
                    }
                } else {
                    capture_error = Some("Audio recorder is not available during stop.".to_string());
                    error!("Audio recorder is not available");
                    Vec::new()
                };

                let live_audio = self.live_history_audio.lock().unwrap().take();
                let samples = if let Some(audio) = &live_audio {
                    std::mem::take(&mut *audio.lock().unwrap())
                } else {
                    samples
                };
                self.finish_capture_stop();

                if self.was_cancelled_since(cancel_generation) {
                    debug!("Recording stop cancelled; discarding captured samples");
                    if crate::actions::saves_cancelled_recording(binding_id)
                        && get_settings(&self.app_handle).save_cancelled_recordings_in_history
                    {
                        crate::utils::spawn_save_cancelled_recording(&self.app_handle, samples);
                    }
                    return Ok(None);
                }
                if let Some(message) = capture_error {
                    return Err(message);
                }
                super::stt_audio::keep_live_clip(live_clip);

                if let Some(interruption) = interruption.filter(|_| is_microphone) {
                    let body = match interruption {
                        CaptureInterruption::Suspended if !samples.is_empty() => "The computer went to sleep during this recording. The audio captured before that was kept, and the microphone will be reopened for the next recording.",
                        CaptureInterruption::Suspended => "The computer went to sleep during this recording. The microphone will be reopened for the next recording.",
                        CaptureInterruption::Stalled | CaptureInterruption::StreamError if !samples.is_empty() => "The microphone stopped sending audio during this recording. The audio captured before that was kept, and the microphone will be reopened for the next recording. If this keeps happening, select another microphone in Settings.",
                        _ => "The microphone did not send any audio during this recording. It will be reopened for the next recording. If this keeps happening, select another microphone in Settings.",
                    };
                    crate::notices::raise(&self.app_handle, "dictation", Some(active_operation_id), "warning",
                        "Microphone stopped sending audio", Some("errors.microphoneStoppedTitle"),
                        Some(body.to_string()), Some("general"));
                }
                if is_microphone && input_silent {
                    if interruption.is_none() {
                    crate::notices::raise(&self.app_handle, "dictation", Some(active_operation_id), "warning",
                        "Microphone is silent", Some("errors.microphoneSilentTitle"),
                        Some("The microphone sent only digital silence. Check that it is not muted, or select another microphone in Settings.".to_string()),
                        Some("general"));
                    }
                    let timestamp_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default().as_millis() as u64;
                    let _ = self.app_handle.emit("microphone-digital-silence", serde_json::json!({
                        "operationId": active_operation_id,
                        "timestampMs": timestamp_ms,
                    }));
                }

                // Pad if very short
                let s_len = samples.len();
                // debug!("Got {} samples", s_len);
                if live_audio.is_none() && s_len < WHISPER_SAMPLE_RATE && s_len > 0 {
                    let mut padded = samples;
                    padded.resize(WHISPER_SAMPLE_RATE * 5 / 4, 0.0);
                    Ok(Some(padded))
                } else {
                    Ok(Some(samples))
                }
            }
            _ => Ok(None),
        }
    }

    pub fn flush_recording(
        &self,
        binding_id: &str,
        operation_id: u64,
        keep_samples: usize,
        min_samples: usize,
    ) -> Result<Option<Vec<f32>>, String> {
        let state = self.state.lock().unwrap();
        if !matches!(
            &*state,
            RecordingState::Recording { binding_id: active, operation_id: owner }
                if active == binding_id && *owner == operation_id
        ) {
            return Ok(None);
        }

        // Pin this recorder before Stop/Cancel can release it for another operation.
        let recorder = self.recorder.lock().unwrap();
        drop(state);
        let samples = if let Some(rec) = recorder.as_ref() {
            rec.flush(keep_samples, min_samples)
                .map_err(|error| format!("Audio flush failed: {error}"))?
        } else {
            return Err("Audio recorder is not available during flush.".to_string());
        };

        Ok(Some(samples))
    }

    pub fn is_recording(&self) -> bool {
        // Lock-free: mirrors the `state` {Recording, Stopping} membership via
        // an atomic maintained by `set_state()`. Polled from the webview/main
        // thread, so it MUST NOT take the `state` mutex (a worker can hold it
        // across a slow CoreAudio open/close → main-thread deadlock / UI
        // freeze).
        self.recording_active.load(Ordering::SeqCst)
    }

    /// Cancel any ongoing recording without returning audio samples
    pub fn cancel_recording(&self) {
        let _ = self.cancel_recording_and_collect(false);
    }

    /// Cancel any ongoing recording, optionally returning the stopped audio samples
    /// (preferring the enhanced live stream buffer when present).
    pub fn cancel_recording_and_collect(&self, collect_samples: bool) -> Option<Vec<f32>> {
        self.invalidate_recording_readiness();
        self.cancel_generation.fetch_add(1, Ordering::AcqRel);
        let mut state = self.state.lock().unwrap();

        match *state {
            RecordingState::Recording { .. } => {
                self.set_state(&mut state, RecordingState::Stopping);
                drop(state);

                let stopped_samples = if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
                    match rec.stop() {
                        Ok(samples) if collect_samples => Some(samples),
                        _ => None,
                    }
                } else {
                    None
                };

                let collected = if collect_samples {
                    let live_samples = self
                        .live_history_audio
                        .lock()
                        .unwrap()
                        .take()
                        .map(|audio| std::mem::take(&mut *audio.lock().unwrap()))
                        .filter(|samples| !samples.is_empty());
                    let samples = live_samples.or(stopped_samples).unwrap_or_default();
                    (!samples.is_empty()).then_some(samples)
                } else {
                    None
                };

                self.finish_capture_stop();
                collected
            }
            RecordingState::Stopping => {
                debug!("Cancellation requested while recording is stopping");
                None
            }
            RecordingState::Idle => None,
        }
    }

    fn finish_capture_stop(&self) {
        // Still Stopping: a new capture cannot install its callback or be
        // closed by this operation's cleanup.
        // Serialize the mode decision with update_mode through the Idle
        // transition, so a concurrent toggle cannot miss stream cleanup.
        let mut state = self.state.lock().unwrap();
        self.clear_stream_frame_callback();
        self.clear_monitor_frame_callback();
        *self.is_recording.lock().unwrap() = false;
        let on_demand = matches!(*self.mode.lock().unwrap(), MicrophoneMode::OnDemand);
        let deferred = std::mem::take(&mut self.mic.lock().unwrap().close_after_capture);
        if deferred {
            self.stop_microphone_stream();
        } else if on_demand {
            if self.should_use_lazy_stream_close() {
                self.schedule_lazy_close();
            } else {
                self.stop_microphone_stream();
            }
        }
        self.set_state(&mut state, RecordingState::Idle);
    }
    pub fn update_vad_threshold(&self, threshold: f32) {
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            rec.set_vad_threshold(threshold);
        }
    }

    pub fn refresh_microphone_input_boost_from_settings(&self) {
        let selection = self.active_selection.lock().unwrap().clone();
        let settings = get_settings(&self.app_handle);

        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            let boost_db = selection
                .as_ref()
                .filter(|selection| selection.source == AudioCaptureSource::Microphone)
                .map(|selection| {
                    settings.microphone_input_boost_db_for_device(selection.device_name.as_deref())
                })
                .unwrap_or(0.0);
            rec.set_microphone_input_boost_db(boost_db);
        }
    }

    pub fn refresh_microphone_noise_cancellation_from_settings(&self) {
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            let settings = get_settings(&self.app_handle);
            rec.set_microphone_noise_cancellation(
                settings.microphone_noise_cancellation_enabled,
                settings.microphone_noise_cancellation_method,
            );
        }
    }

    pub fn set_stream_frame_callback(&self, callback: StreamFrameCallback) {
        if let Ok(mut guard) = self.stream_frame_callback.lock() {
            *guard = Some(callback.clone());
        }
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            rec.set_stream_frame_callback(Some(callback));
        }
    }

    pub fn capture_stream_audio_for_history(&self, callback: StreamFrameCallback) -> StreamFrameCallback {
        let audio = Arc::new(Mutex::new(Vec::new()));
        *self.live_history_audio.lock().unwrap() = Some(Arc::clone(&audio));
        Arc::new(move |frame| {
            audio.lock().unwrap().extend_from_slice(&frame);
            callback(frame);
        })
    }

    pub fn set_history_stream_frame_callback(&self, callback: StreamFrameCallback) {
        self.set_stream_frame_callback(self.capture_stream_audio_for_history(callback));
    }

    pub fn clear_stream_frame_callback(&self) {
        self.live_history_audio.lock().unwrap().take();
        if let Ok(mut guard) = self.stream_frame_callback.lock() {
            *guard = None;
        }
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            rec.set_stream_frame_callback(None);
        }
    }

    pub fn set_monitor_frame_callback(&self, callback: StreamFrameCallback) {
        if let Ok(mut guard) = self.monitor_frame_callback.lock() {
            *guard = Some(callback.clone());
        }
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            rec.set_monitor_frame_callback(Some(callback));
        }
    }

    pub fn clear_monitor_frame_callback(&self) {
        if let Ok(mut guard) = self.monitor_frame_callback.lock() {
            *guard = None;
        }
        if let Some(rec) = self.recorder.lock().unwrap().as_ref() {
            rec.set_monitor_frame_callback(None);
        }
    }
}

#[cfg(test)]
mod mic_retention_tests {
    use super::*;

    #[test]
    fn stop_capture_failure_stays_distinct_from_an_empty_capture() {
        let empty_capture: Result<Vec<f32>, Box<dyn std::error::Error>> = Ok(Vec::new());
        assert!(stop_capture_result(empty_capture).unwrap().is_empty());

        let failed_capture: Result<Vec<f32>, Box<dyn std::error::Error>> = Err(Box::new(
            std::io::Error::new(std::io::ErrorKind::Other, "stop reply timed out"),
        ));
        assert!(stop_capture_result(failed_capture)
            .unwrap_err()
            .contains("Audio capture failed while stopping"));
    }

    #[test]
    fn deferred_close_survives_device_changes_and_loopback_until_next_press() {
        let mut mic = MicRetention {
            generation: 2,
            stream: Some(Activity {
                id: "mic:2".into(), kind: None, state: ActivityState::Busy,
                started_ms: 0, trigger: Trigger::AppStart, started_by: None, active_owner: None,
                profile: None, policies: vec![], pid: None, ram_bytes: None,
            }),
            ..Default::default()
        };
        mic.closed(1);
        assert!(!mic.stop(1, true));
        assert!(mic.stop(2, true));
        assert!(mic.close_after_capture && mic.stream.is_some());
        mic.closed(2);
        assert!(mic.stream.is_none());
        assert!(!mic.allow_open(AudioCaptureSource::Microphone, Trigger::SettingsChange));
        assert!(mic.allow_open(AudioCaptureSource::SystemOutputLoopback, Trigger::Dictation));
        assert!(mic.paused);
        assert!(mic.allow_open(AudioCaptureSource::Microphone, Trigger::Dictation));
        assert!(!mic.paused);
    }

    #[test]
    fn cancelled_recording_samples_filter_silence_and_pad_short_clips() {
        assert!(prepare_cancelled_recording_samples(Vec::new()).is_none());
        assert!(prepare_cancelled_recording_samples(vec![0.1; MIN_CANCELLED_RECORDING_SAMPLES - 1]).is_none());
        assert!(prepare_cancelled_recording_samples(vec![0.0; WHISPER_SAMPLE_RATE * 2]).is_none());

        let short_speech = vec![0.05; WHISPER_SAMPLE_RATE / 2];
        let padded = prepare_cancelled_recording_samples(short_speech)
            .expect("short non-silent speech should be kept");
        assert_eq!(padded.len(), WHISPER_SAMPLE_RATE * 5 / 4);
        assert_eq!(padded[0], 0.05);
        assert_eq!(padded[padded.len() - 1], 0.0);

        let long_speech = vec![0.05; WHISPER_SAMPLE_RATE * 2];
        let kept = prepare_cancelled_recording_samples(long_speech)
            .expect("longer speech should be kept unchanged");
        assert_eq!(kept.len(), WHISPER_SAMPLE_RATE * 2);
    }
}
