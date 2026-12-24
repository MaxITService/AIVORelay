// Re-export all audio components
pub(crate) mod container;
pub(crate) mod media_guard;
mod device;
pub(crate) mod dpdfnet4;
#[cfg(target_os = "macos")]
mod headset_macos;
mod noise_suppression;
pub(crate) mod opus;
mod recorder;
#[cfg(test)]
pub(crate) use recorder::test_capture_shared_key_sequence;
mod resampler;
mod utils;
mod visualizer;

pub use device::{list_input_devices, list_output_devices, CpalDeviceInfo};
pub use noise_suppression::NoiseSuppressor;
pub use recorder::{
    is_microphone_access_denied, is_no_input_device_error, AudioCaptureSource, AudioRecorder,
    CaptureInterruption, StreamFrameCallback,
};
pub use resampler::FrameResampler;
pub use utils::{encode_wav_bytes, read_wav_samples, save_wav_file, verify_wav_file};
pub use visualizer::AudioVisualiser;
