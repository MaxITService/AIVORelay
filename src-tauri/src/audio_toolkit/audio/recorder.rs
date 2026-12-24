use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{Error, ErrorKind},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, Sample, SizedSample,
};
use rtrb::{Consumer, Producer, RingBuffer};

use super::dpdfnet4::DpdfNet4;
use crate::audio_toolkit::{
    audio::{AudioVisualiser, FrameResampler, NoiseSuppressor},
    constants,
    vad::{self, VadFrame},
    VoiceActivityDetector,
};
use crate::managers::stt_audio::{LiveClip, LiveEncoder};
use crate::settings::MicrophoneNoiseCancellationMethod;

mod preroll;

const CONTROL_REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const AUDIO_RING_SECONDS: usize = 2;
const CONSUMER_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_DRAIN_CHUNK: Duration = Duration::from_millis(50);
const PAUSE_ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// Bluetooth devices can take several seconds to start a stream.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// An open stream that has never delivered a callback is treated as dead.
const NO_AUDIO_TIMEOUT: Duration = Duration::from_secs(10);
/// A stream whose callbacks stop for this long is treated as stalled.
const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// System sleep at least this long invalidates the capture stream.
const SLEEP_DETECT_MIN: Duration = Duration::from_secs(1);

enum Cmd {
    ArmPreRoll { id: u64, fresh_stream: bool },
    DiscardPreRoll(u64),
    /// Begin capturing and acknowledge only after the first real audio chunk
    /// has passed through the active capture pipeline.
    Start(Instant, mpsc::Sender<()>, Option<u64>, Option<LiveEncoder>),
    Flush {
        keep_samples: usize,
        min_samples: usize,
        reply_tx: mpsc::Sender<Vec<f32>>,
    },
    Stop(mpsc::Sender<CaptureReport>),
    Shutdown,
}

/// Atomics shared by the callback and consumer; audio samples travel through a
/// wait-free single-producer/single-consumer ring.
#[derive(Default)]
struct CaptureTransportState {
    failed: tokio_util::sync::CancellationToken,
    pause_requested: AtomicBool,
    pause_acknowledged: AtomicBool,
    overrun_samples: AtomicU64,
    /// Device callbacks seen so far, for the consumer's stall watchdog.
    callbacks: AtomicU64,
    /// The first error cpal reported for this stream, for the consumer to log.
    stream_error_detail: Mutex<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioCaptureSource {
    Microphone,
    SystemOutputLoopback,
}

pub struct CaptureReport {
    pub samples: Vec<f32>,
    pub input_silent: bool,
    /// Why the stream stopped delivering audio, when it did. The samples keep
    /// whatever was captured before that.
    pub interruption: Option<CaptureInterruption>,
    /// `samples` compressed during the recording, when that was requested.
    pub(crate) live_clip: Option<LiveClip>,
}

/// A capture stream failure that the next recording recovers from by reopening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureInterruption {
    /// The stream opened but never delivered audio.
    NoAudio,
    /// The stream delivered audio and then stopped.
    Stalled,
    /// The system went to sleep while the stream was open.
    Suspended,
    /// The audio backend reported an error.
    StreamError,
}

pub type StreamFrameCallback = Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>;

/// Publish the effective method as a single update to the capture worker.
#[derive(Clone, Default)]
struct NoiseCancellationControl {
    active_method: Arc<AtomicU8>,
    dpdfnet4_model_path: Option<PathBuf>,
}

impl NoiseCancellationControl {
    fn set(&self, enabled: bool, method: MicrophoneNoiseCancellationMethod) {
        let value = match (enabled, method) {
            (false, _) => 0,
            (true, MicrophoneNoiseCancellationMethod::Rnnoise) => 1,
            (true, MicrophoneNoiseCancellationMethod::DpdfNet4) => 2,
        };
        self.active_method.store(value, Ordering::Relaxed);
    }

    fn active_method(&self) -> Option<MicrophoneNoiseCancellationMethod> {
        match self.active_method.load(Ordering::Relaxed) {
            1 => Some(MicrophoneNoiseCancellationMethod::Rnnoise),
            2 => Some(MicrophoneNoiseCancellationMethod::DpdfNet4),
            _ => None,
        }
    }
}

pub struct AudioRecorder {
    stream_ended: tokio_util::sync::CancellationToken,
    device: Option<Device>,
    cmd_tx: Option<mpsc::Sender<Cmd>>,
    worker_handle: Option<std::thread::JoinHandle<()>>,
    vad: Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
    stream_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    microphone_input_gain: Arc<Mutex<f32>>,
    noise_cancellation: NoiseCancellationControl,
    /// Which microphone input channel to use. None averages all channels.
    selected_channel: Option<usize>,
    #[cfg(target_os = "macos")]
    airpods_mode: Arc<AtomicBool>,
    config_cache: Arc<Mutex<Option<(AudioCaptureSource, String, cpal::SupportedStreamConfig)>>>,
    /// Set by cpal's asynchronous stream error callback when capture must be rebuilt.
    stream_error: Arc<AtomicBool>,
}

impl AudioRecorder {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(AudioRecorder {
            device: None,
            cmd_tx: None,
            stream_ended: Default::default(),
            worker_handle: None,
            vad: None,
            level_cb: None,
            stream_frame_cb: Arc::new(Mutex::new(None)),
            monitor_frame_cb: Arc::new(Mutex::new(None)),
            microphone_input_gain: Arc::new(Mutex::new(1.0)),
            noise_cancellation: NoiseCancellationControl::default(),
            selected_channel: None,
            #[cfg(target_os = "macos")]
            airpods_mode: Arc::new(AtomicBool::new(false)),
            config_cache: Arc::new(Mutex::new(None)),
            stream_error: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn with_vad(mut self, vad: Box<dyn VoiceActivityDetector>) -> Self {
        self.vad = Some(Arc::new(Mutex::new(vad)));
        self
    }

    pub fn with_level_callback<F>(mut self, cb: F) -> Self
    where
        F: Fn(Vec<f32>) + Send + Sync + 'static,
    {
        self.level_cb = Some(Arc::new(cb));
        self
    }

    pub fn with_microphone_input_boost_db(self, db: f32) -> Self {
        self.set_microphone_input_boost_db(db);
        self
    }

    pub fn with_microphone_noise_cancellation_enabled(self, enabled: bool) -> Self {
        self.with_microphone_noise_cancellation(enabled, MicrophoneNoiseCancellationMethod::Rnnoise)
    }

    pub fn with_microphone_noise_cancellation(
        self,
        enabled: bool,
        method: MicrophoneNoiseCancellationMethod,
    ) -> Self {
        self.set_microphone_noise_cancellation(enabled, method);
        self
    }

    pub fn with_dpdfnet4_model_path(mut self, path: PathBuf) -> Self {
        self.noise_cancellation.dpdfnet4_model_path = Some(path);
        self
    }

    pub fn with_selected_channel(mut self, channel: Option<u16>) -> Self {
        self.set_selected_channel(channel);
        self
    }

    #[cfg(target_os = "macos")]
    pub fn set_airpods_mode(&self, enabled: bool) {
        self.airpods_mode.store(enabled, Ordering::Relaxed);
    }

    pub fn set_selected_channel(&mut self, channel: Option<u16>) {
        self.selected_channel = channel.map(usize::from);
    }

    pub fn set_stream_frame_callback(&self, callback: Option<StreamFrameCallback>) {
        if let Ok(mut guard) = self.stream_frame_cb.lock() {
            *guard = callback;
        }
    }

    pub fn set_monitor_frame_callback(&self, callback: Option<StreamFrameCallback>) {
        if let Ok(mut guard) = self.monitor_frame_cb.lock() {
            *guard = callback;
        }
    }

    pub fn open(&mut self, device: Option<Device>) -> Result<(), Box<dyn std::error::Error>> {
        self.open_with_source(device, AudioCaptureSource::Microphone)
    }

    pub fn open_with_source(
        &mut self,
        device: Option<Device>,
        source: AudioCaptureSource,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.open_with_preroll(device, source, None)
    }

    pub(crate) fn open_with_preroll(
        &mut self,
        device: Option<Device>,
        source: AudioCaptureSource,
        preroll: Option<u64>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if self.worker_handle.is_some() {
            if !self.needs_reopen() {
                return Ok(()); // already open
            }
            log::warn!("Capture stream failed; rebuilding audio stream");
            self.close()?;
        }

        self.stream_error.store(false, Ordering::Relaxed);

        let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
        if let Some(id) = preroll {
            cmd_tx.send(Cmd::ArmPreRoll { id, fresh_stream: true })?;
        }
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();

        let host = crate::audio_toolkit::get_cpal_host();
        let device = match device {
            Some(dev) => dev,
            None => match source {
                AudioCaptureSource::Microphone => host.default_input_device().ok_or_else(|| {
                    Error::new(std::io::ErrorKind::NotFound, "No input device found")
                })?,
                AudioCaptureSource::SystemOutputLoopback => {
                    host.default_output_device().ok_or_else(|| {
                        Error::new(std::io::ErrorKind::NotFound, "No output device found")
                    })?
                }
            },
        };

        let thread_device = device.clone();
        let vad = self.vad.clone();
        let level_cb = self.level_cb.clone();
        let stream_frame_cb = Arc::clone(&self.stream_frame_cb);
        let monitor_frame_cb = Arc::clone(&self.monitor_frame_cb);
        let microphone_input_gain = Arc::clone(&self.microphone_input_gain);
        let noise_cancellation = self.noise_cancellation.clone();
        #[cfg(target_os = "macos")]
        let airpods_mode = Arc::clone(&self.airpods_mode);
        let selected_channel = if source == AudioCaptureSource::Microphone {
            self.selected_channel
        } else {
            None
        };
        let config_cache = Arc::clone(&self.config_cache);
        let stream_error = Arc::clone(&self.stream_error);

        self.stream_ended = Default::default();
        let failed = self.stream_ended.clone();
        let worker = std::thread::spawn(move || {
            let _ended = failed.clone().drop_guard();
            let transport = Arc::new(CaptureTransportState { failed, ..Default::default() });

            let init_result = (|| -> Result<(cpal::Stream, u32, Consumer<f32>), String> {
                let config_started = Instant::now();
                let device_name = thread_device.name().unwrap_or_default();
                let cached_config = config_cache
                    .lock()
                    .unwrap()
                    .as_ref()
                    .filter(|(cached_source, cached_name, _)| {
                        *cached_source == source
                            && !device_name.is_empty()
                            && *cached_name == device_name
                    })
                    .map(|(_, _, config)| config.clone());
                let config_was_cached = cached_config.is_some();
                let config = match cached_config {
                    Some(config) => config,
                    None => AudioRecorder::get_preferred_config(&thread_device, source)
                        .map_err(|e| format!("Failed to get audio config: {}", e))?,
                };
                let config_elapsed = config_started.elapsed();

                let sample_rate = config.sample_rate().0;
                let channels = config.channels() as usize;

                log::info!(
                    "Using audio capture device: {:?}\nSource: {:?}\nSample rate: {}\nChannels: {}\nFormat: {:?}",
                    thread_device.name(),
                    source,
                    sample_rate,
                    channels,
                    config.sample_format()
                );

                let build_started = Instant::now();
                if !matches!(
                    config.sample_format(),
                    cpal::SampleFormat::U8
                        | cpal::SampleFormat::I8
                        | cpal::SampleFormat::I16
                        | cpal::SampleFormat::I32
                        | cpal::SampleFormat::F32
                ) {
                    return Err(format!("Unsupported sample format: {:?}", config.sample_format()));
                }
                let build = |buffer_size: cpal::BufferSize| match config.sample_format() {
                    cpal::SampleFormat::U8 => AudioRecorder::build_stream::<u8>(
                        &thread_device,
                        &config,
                        channels,
                        selected_channel,
                        Arc::clone(&transport),
                        Arc::clone(&stream_error),
                        buffer_size,
                    ),
                    cpal::SampleFormat::I8 => AudioRecorder::build_stream::<i8>(
                        &thread_device,
                        &config,
                        channels,
                        selected_channel,
                        Arc::clone(&transport),
                        Arc::clone(&stream_error),
                        buffer_size,
                    ),
                    cpal::SampleFormat::I16 => AudioRecorder::build_stream::<i16>(
                        &thread_device,
                        &config,
                        channels,
                        selected_channel,
                        Arc::clone(&transport),
                        Arc::clone(&stream_error),
                        buffer_size,
                    ),
                    cpal::SampleFormat::I32 => AudioRecorder::build_stream::<i32>(
                        &thread_device,
                        &config,
                        channels,
                        selected_channel,
                        Arc::clone(&transport),
                        Arc::clone(&stream_error),
                        buffer_size,
                    ),
                    cpal::SampleFormat::F32 => AudioRecorder::build_stream::<f32>(
                        &thread_device,
                        &config,
                        channels,
                        selected_channel,
                        Arc::clone(&transport),
                        Arc::clone(&stream_error),
                        buffer_size,
                    ),
                    _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
                };
                let built = if source == AudioCaptureSource::Microphone {
                    build_with_rdp_headroom(sample_rate, build)
                } else {
                    build(cpal::BufferSize::Default)
                };
                let (stream, sample_consumer) =
                    built.map_err(|e| format!("Failed to build audio stream: {}", e))?;
                let build_elapsed = build_started.elapsed();

                let play_started = Instant::now();
                stream
                    .play()
                    .map_err(|e| format!("Failed to start audio stream: {}", e))?;
                log::debug!(
                    "audio worker init ({:?}): fetch_config={:?} (cached={}) build_stream={:?} play={:?}",
                    source,
                    config_elapsed,
                    config_was_cached,
                    build_elapsed,
                    play_started.elapsed()
                );

                if !config_was_cached && !device_name.is_empty() {
                    *config_cache.lock().unwrap() = Some((source, device_name, config));
                }

                Ok((stream, sample_rate, sample_consumer))
            })();

            match init_result {
                Ok((stream, sample_rate, sample_consumer)) => {
                    let _ = init_tx.send(Ok(()));
                    #[cfg(target_os = "macos")]
                    let mut headset_stream = None;
                    run_consumer(
                        sample_rate,
                        vad,
                        sample_consumer,
                        cmd_rx,
                        level_cb,
                        stream_frame_cb,
                        monitor_frame_cb,
                        source,
                        microphone_input_gain,
                        noise_cancellation,
                        transport,
                        Arc::clone(&stream_error),
                        |_active| {
                            #[cfg(target_os = "macos")]
                            {
                                // The stream stays on this worker: CPAL streams are not Send
                                // on macOS. Warm microphone capture must not hold the headset.
                                if !_active {
                                    headset_stream = None;
                                } else if source == AudioCaptureSource::Microphone
                                    && airpods_mode.load(Ordering::Relaxed)
                                    && headset_stream.is_none()
                                {
                                    headset_stream = super::headset_macos::take_headset(&thread_device);
                                }
                            }
                        },
                    );
                    drop(stream);
                }
                Err(error_message) => {
                    *config_cache.lock().unwrap() = None;
                    let normalized_error = normalize_capture_open_error(source, error_message);
                    log::error!("{}", normalized_error);
                    let _ = init_tx.send(Err(normalized_error));
                }
            }
        });

        match init_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => {
                self.device = Some(device);
                self.cmd_tx = Some(cmd_tx);
                self.worker_handle = Some(worker);
                Ok(())
            }
            Ok(Err(error_message)) => {
                let _ = worker.join();
                let kind = if source == AudioCaptureSource::Microphone
                    && is_microphone_access_denied(&error_message)
                {
                    ErrorKind::PermissionDenied
                } else {
                    ErrorKind::Other
                };
                Err(Box::new(Error::new(kind, error_message)))
            }
            Err(_) => Err(Box::new(Error::new(
                ErrorKind::TimedOut,
                "Timeout waiting for audio device initialization",
            ))),
        }
    }

    pub fn start(&self) -> Result<mpsc::Receiver<()>, Box<dyn std::error::Error>> {
        self.start_with_preroll(None, None)
    }

    pub(crate) fn arm_preroll(&self, id: u64) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::ArmPreRoll { id, fresh_stream: false });
        }
    }

    pub(crate) fn discard_preroll(&self, id: u64) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(Cmd::DiscardPreRoll(id));
        }
    }

    pub(crate) fn start_with_preroll(
        &self,
        preroll: Option<u64>,
        live_encoder: Option<LiveEncoder>,
    ) -> Result<mpsc::Receiver<()>, Box<dyn std::error::Error>> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| Error::other("Recorder is not open"))?;
        let (ready_tx, ready_rx) = mpsc::channel();
        tx.send(Cmd::Start(Instant::now(), ready_tx, preroll, live_encoder))?;
        Ok(ready_rx)
    }

    pub fn stop(&self) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
        Ok(self.stop_with_report()?.samples)
    }

    pub fn stop_with_report(&self) -> Result<CaptureReport, Box<dyn std::error::Error>> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| Error::other("Recorder is not open"))?;
        let (resp_tx, resp_rx) = mpsc::channel();
        tx.send(Cmd::Stop(resp_tx))?;
        self.receive_audio_reply(resp_rx, "stop")
    }

    pub fn flush(
        &self,
        keep_samples: usize,
        min_samples: usize,
    ) -> Result<Vec<f32>, Box<dyn std::error::Error>> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| Error::other("Recorder is not open"))?;
        let (resp_tx, resp_rx) = mpsc::channel();
        tx.send(Cmd::Flush {
            keep_samples,
            min_samples,
            reply_tx: resp_tx,
        })?;
        self.receive_audio_reply(resp_rx, "flush")
    }

    fn receive_audio_reply<T>(
        &self,
        receiver: mpsc::Receiver<T>,
        operation: &str,
    ) -> Result<T, Box<dyn std::error::Error>> {
        receiver.recv_timeout(CONTROL_REPLY_TIMEOUT).map_err(|error| {
            self.stream_error.store(true, Ordering::Relaxed);
            let message = format!("Audio recorder {} did not complete: {}", operation, error);
            log::error!("{}", message);
            let kind = match error {
                mpsc::RecvTimeoutError::Timeout => ErrorKind::TimedOut,
                mpsc::RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
            };
            Box::new(Error::new(kind, message)) as Box<dyn std::error::Error>
        })
    }

    /// Each successful open has a separate failure/exit signal.
    pub(crate) fn stream_ended(&self) -> tokio_util::sync::CancellationToken {
        self.stream_ended.clone()
    }

    /// True when the active capture stream must be rebuilt.
    ///
    /// Some backends report a device disconnect through the error callback
    /// without closing the callback channel, so also honor its explicit flag.
    pub fn needs_reopen(&self) -> bool {
        self.stream_error.load(Ordering::Relaxed)
            || self
                .worker_handle
                .as_ref()
                .is_some_and(|handle| handle.is_finished())
    }

    pub fn is_using_device(&self, device: &Device) -> bool {
        let Some(active_device) = self.device.as_ref() else {
            return false;
        };

        #[cfg(target_os = "windows")]
        {
            // WASAPI equality compares endpoint IDs, so identical display
            // names cannot hide a change of the system default microphone.
            match (active_device.as_inner(), device.as_inner()) {
                (
                    cpal::platform::DeviceInner::Wasapi(active),
                    cpal::platform::DeviceInner::Wasapi(current),
                ) => active == current,
                // Other hosts are only present when their CPAL feature is enabled.
                #[allow(unreachable_patterns)]
                _ => false,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            active_device
                .name()
                .ok()
                .zip(device.name().ok())
                .is_some_and(|(active, current)| active == current)
        }
    }

    pub fn invalidate_device_config_cache(&self) {
        *self.config_cache.lock().unwrap() = None;
    }

    pub fn close(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(Cmd::Shutdown);
        }
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while self
            .worker_handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            if Instant::now() >= deadline {
                self.stream_error.store(true, Ordering::Relaxed);
                log::error!("Audio worker did not shut down within {:?}", SHUTDOWN_TIMEOUT);
                // Keep ownership of this worker. Reopening must not create a
                // second device worker while the previous one is still alive.
                return Err(Box::new(Error::new(
                    ErrorKind::TimedOut,
                    "Audio worker is still shutting down",
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(h) = self.worker_handle.take() {
            let _ = h.join();
        }
        self.device = None;
        Ok(())
    }

    pub fn set_vad_threshold(&self, threshold: f32) {
        if let Some(vad) = &self.vad {
            vad.lock().unwrap().set_threshold(threshold);
        }
    }

    pub fn set_microphone_input_boost_db(&self, db: f32) {
        if let Ok(mut gain) = self.microphone_input_gain.lock() {
            *gain = microphone_input_gain_from_db(db);
        }
    }

    pub fn set_microphone_noise_cancellation(
        &self,
        enabled: bool,
        method: MicrophoneNoiseCancellationMethod,
    ) {
        self.noise_cancellation.set(enabled, method);
    }

    fn build_stream<T>(
        device: &cpal::Device,
        config: &cpal::SupportedStreamConfig,
        channels: usize,
        selected_channel: Option<usize>,
        transport: Arc<CaptureTransportState>,
        stream_error: Arc<AtomicBool>,
        buffer_size: cpal::BufferSize,
    ) -> Result<(cpal::Stream, Consumer<f32>), cpal::BuildStreamError>
    where
        T: Sample + SizedSample + Copy + Send + 'static,
        f32: cpal::FromSample<T>,
    {
        let ring_capacity = config.sample_rate().0 as usize * AUDIO_RING_SECONDS;
        let (mut sample_producer, mut sample_consumer) = RingBuffer::new(ring_capacity);

        // Fault in rtrb's backing pages before the device starts calling us.
        // This is outside the real-time callback and does not pin memory.
        {
            let chunk = sample_producer
                .write_chunk(ring_capacity)
                .expect("new audio ring has its full capacity available");
            chunk.commit_all();
        }
        {
            let chunk = sample_consumer
                .read_chunk(ring_capacity)
                .expect("pre-filled audio ring is readable");
            chunk.commit_all();
        }

        let use_channel = selected_channel.filter(|channel| *channel < channels);
        let callback_transport = Arc::clone(&transport);
        let error_transport = Arc::clone(&transport);

        let stream_cb = move |data: &[T], _: &cpal::InputCallbackInfo| {
            AudioRecorder::write_input_to_ring(
                data,
                channels,
                use_channel,
                &mut sample_producer,
                &callback_transport,
            );
        };

        let mut stream_config: cpal::StreamConfig = config.clone().into();
        stream_config.buffer_size = buffer_size;
        let stream = device.build_input_stream(
            &stream_config,
            stream_cb,
            move |err| {
                // Some backends invoke this on their audio thread. Defer
                // logging and recovery to the consumer/manager path; only the
                // first error is formatted, and never while the slot is busy.
                if let Ok(mut detail) = error_transport.stream_error_detail.try_lock() {
                    if detail.is_none() {
                        *detail = Some(err.to_string());
                    }
                }
                stream_error.store(true, Ordering::Release);
            },
            None,
        )?;
        Ok((stream, sample_consumer))
    }

    /// Real-time callback body: no allocation, locks, logging, clocks, or
    /// blocking operations. The first block that observes a pause is retained
    /// as boundary audio; subsequent callbacks stay silent until resumed.
    fn write_input_to_ring<T>(
        data: &[T],
        channels: usize,
        use_channel: Option<usize>,
        producer: &mut Producer<f32>,
        transport: &CaptureTransportState,
    ) where
        T: Sample + SizedSample + Copy,
        f32: cpal::FromSample<T>,
    {
        transport.callbacks.fetch_add(1, Ordering::Relaxed);
        if channels == 0 {
            return;
        }

        if transport.pause_requested.load(Ordering::Acquire)
            && transport.pause_acknowledged.load(Ordering::Acquire)
        {
            return;
        }

        let frame_count = data.len() / channels;
        let writable_frames = producer.slots().min(frame_count);
        let written = if writable_frames == 0 {
            0
        } else {
            let chunk = producer
                .write_chunk_uninit(writable_frames)
                .expect("the producer just reported this many writable slots");
            if channels == 1 {
                chunk.fill_from_iter(
                    data.iter()
                        .take(writable_frames)
                        .map(|&sample| sample.to_sample::<f32>()),
                )
            } else if let Some(channel) = use_channel {
                chunk.fill_from_iter(
                    data.chunks_exact(channels)
                        .take(writable_frames)
                        .map(|frame| frame[channel].to_sample::<f32>()),
                )
            } else {
                chunk.fill_from_iter(data.chunks_exact(channels).take(writable_frames).map(
                    |frame| {
                        frame
                            .iter()
                            .map(|&sample| sample.to_sample::<f32>())
                            .sum::<f32>()
                            / channels as f32
                    },
                ))
            }
        };
        debug_assert_eq!(written, writable_frames);

        let dropped = frame_count - written;
        if dropped > 0 {
            transport
                .overrun_samples
                .fetch_add(dropped as u64, Ordering::Relaxed);
        }

        if transport.pause_requested.load(Ordering::Acquire) {
            transport.pause_acknowledged.store(true, Ordering::Release);
        }
    }

    pub fn preferred_input_channel_count(
        device: &cpal::Device,
    ) -> Result<u16, Box<dyn std::error::Error>> {
        Ok(Self::get_preferred_config(device, AudioCaptureSource::Microphone)?.channels())
    }

    fn get_preferred_config(
        device: &cpal::Device,
        source: AudioCaptureSource,
    ) -> Result<cpal::SupportedStreamConfig, Box<dyn std::error::Error>> {
        let supported_configs: Vec<cpal::SupportedStreamConfigRange> = match source {
            AudioCaptureSource::Microphone => {
                let default_config = device.default_input_config()?;
                let target_rate = default_config.sample_rate();

                let supported_configs: Vec<cpal::SupportedStreamConfigRange> = match device
                    .supported_input_configs()
                {
                    Ok(configs) => configs.collect(),
                    Err(e) => {
                        log::warn!(
                                "Could not enumerate microphone input configs ({e}), using device default"
                            );
                        return Ok(default_config);
                    }
                };

                let mut best_config: Option<cpal::SupportedStreamConfigRange> = None;

                for config_range in supported_configs {
                    if config_range.min_sample_rate() <= target_rate
                        && config_range.max_sample_rate() >= target_rate
                    {
                        match best_config {
                            None => best_config = Some(config_range),
                            Some(ref current) => {
                                let score = |fmt: cpal::SampleFormat| match fmt {
                                    cpal::SampleFormat::F32 => 4,
                                    cpal::SampleFormat::I16 => 3,
                                    cpal::SampleFormat::I32 => 2,
                                    _ => 1,
                                };

                                if score(config_range.sample_format())
                                    > score(current.sample_format())
                                {
                                    best_config = Some(config_range);
                                }
                            }
                        }
                    }
                }

                if let Some(config) = best_config {
                    return Ok(config.with_sample_rate(target_rate));
                }

                log::warn!(
                    "No microphone config matched device default rate {:?}, using default config",
                    target_rate
                );
                return Ok(default_config);
            }
            AudioCaptureSource::SystemOutputLoopback => {
                device.supported_output_configs()?.collect()
            }
        };
        let mut best_config: Option<cpal::SupportedStreamConfigRange> = None;

        for config_range in supported_configs {
            if config_range.min_sample_rate().0 <= constants::WHISPER_SAMPLE_RATE
                && config_range.max_sample_rate().0 >= constants::WHISPER_SAMPLE_RATE
            {
                match best_config {
                    None => best_config = Some(config_range),
                    Some(ref current) => {
                        let score = |fmt: cpal::SampleFormat| match fmt {
                            cpal::SampleFormat::F32 => 4,
                            cpal::SampleFormat::I16 => 3,
                            cpal::SampleFormat::I32 => 2,
                            _ => 1,
                        };

                        if score(config_range.sample_format()) > score(current.sample_format()) {
                            best_config = Some(config_range);
                        }
                    }
                }
            }
        }

        if let Some(config) = best_config {
            return Ok(config.with_sample_rate(cpal::SampleRate(constants::WHISPER_SAMPLE_RATE)));
        }

        Ok(match source {
            AudioCaptureSource::Microphone => device.default_input_config()?,
            AudioCaptureSource::SystemOutputLoopback => device.default_output_config()?,
        })
    }
}

/// Builds a microphone stream with a 500 ms WASAPI capture buffer, which keeps
/// bursty Remote Desktop audio from overrunning, and falls back to the default
/// buffer when the device rejects it (some fail `Initialize` with E_INVALIDARG).
/// Callbacks still arrive at the device period. Do not clamp to the reported
/// buffer range: Remote Audio reports only the device period.
#[cfg(target_os = "windows")]
fn build_with_rdp_headroom<S>(
    sample_rate: u32,
    build: impl Fn(cpal::BufferSize) -> Result<S, cpal::BuildStreamError>,
) -> Result<S, cpal::BuildStreamError> {
    match build(cpal::BufferSize::Fixed(sample_rate / 2)) {
        Ok(stream) => Ok(stream),
        Err(error) => {
            log::warn!("Could not open the microphone with a 500 ms buffer ({error}); retrying with the default buffer");
            build(cpal::BufferSize::Default)
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn build_with_rdp_headroom<S>(
    _sample_rate: u32,
    build: impl Fn(cpal::BufferSize) -> Result<S, cpal::BuildStreamError>,
) -> Result<S, cpal::BuildStreamError> {
    build(cpal::BufferSize::Default)
}

fn stream_error_detail(transport: &CaptureTransportState) -> String {
    transport
        .stream_error_detail
        .lock()
        .ok()
        .and_then(|detail| detail.as_deref().map(describe_audio_error))
        .unwrap_or_else(|| "no details".to_string())
}

pub fn is_microphone_access_denied(error_message: &str) -> bool {
    let normalized = error_message.to_lowercase();
    normalized.contains("access is denied")
        || normalized.contains("permission denied")
        // The normalized open error from normalize_capture_open_error.
        || normalized.contains("denied by windows")
        || normalized.contains("0x80070005")
}

pub fn is_no_input_device_error(error_message: &str) -> bool {
    let normalized = error_message.to_lowercase();
    normalized.contains("no input device found")
        || (normalized.contains("failed to fetch preferred config")
            && normalized.contains("coreaudio"))
}

fn normalize_capture_open_error(source: AudioCaptureSource, error_message: String) -> String {
    if source == AudioCaptureSource::Microphone && is_microphone_access_denied(&error_message) {
        return "Microphone access was denied by Windows. Enable Settings > Privacy & security > Microphone, make sure desktop app access is allowed, then restart the app.".to_string();
    }
    if source == AudioCaptureSource::Microphone && is_device_in_use_error(&error_message) {
        return "Another application has exclusive control of the microphone. Close it, or turn off \"Allow applications to take exclusive control of this device\" in the microphone's Windows Sound properties, then try again.".to_string();
    }

    describe_audio_error(&error_message)
}

/// WASAPI codes whose system text is missing or localized: (HRESULT, name, meaning).
const WASAPI_ERRORS: &[(u32, &str, &str)] = &[
    (0x8889_0004, "AUDCLNT_E_DEVICE_INVALIDATED", "the device was removed or disabled"),
    (0x8889_000A, "AUDCLNT_E_DEVICE_IN_USE", "another application has exclusive use of the device"),
    (0x8889_0010, "AUDCLNT_E_SERVICE_NOT_RUNNING", "the Windows Audio service is not running"),
    (0x8889_0026, "AUDCLNT_E_RESOURCES_INVALIDATED", "the stream's resources were invalidated"),
    (0x8007_0490, "ERROR_NOT_FOUND", "the audio endpoint is gone (the Windows Audio service restarted?)"),
    (0x8007_0057, "E_INVALIDARG", "the device rejected the stream parameters"),
];

/// Finds a known WASAPI HRESULT, written as hex or as cpal's decimal "os error".
fn wasapi_error(message: &str) -> Option<(u32, &'static str, &'static str)> {
    let normalized = message.to_lowercase();
    WASAPI_ERRORS.iter().copied().find(|(code, _, _)| {
        normalized.contains(&format!("0x{code:08x}"))
            || normalized.contains(&format!("os error {}", *code as i32))
    })
}

fn is_device_in_use_error(message: &str) -> bool {
    wasapi_error(message).is_some_and(|(code, _, _)| code == 0x8889_000A)
}

/// Names a known WASAPI code in an audio error so logs explain it in English.
fn describe_audio_error(message: &str) -> String {
    match wasapi_error(message) {
        Some((_, name, meaning)) if !message.contains(name) => {
            format!("{message}: {meaning} ({name})")
        }
        _ => message.to_string(),
    }
}

fn visualizer_window_size(sample_rate: u32) -> usize {
    let target_window = (f64::from(sample_rate) / 30.0).round() as usize;
    [256usize, 512, 1024, 2048]
        .into_iter()
        .min_by_key(|window| window.abs_diff(target_window))
        .unwrap_or(512)
}

#[cfg(test)]
mod tests {
    use super::{
        drain_available_samples, is_microphone_access_denied, is_no_input_device_error,
        run_consumer, AudioCaptureSource, AudioRecorder, CaptureInterruption,
        CaptureTransportState, CaptureWatchdog, Cmd, describe_audio_error,
        is_device_in_use_error, normalize_capture_open_error,
    };
    use crate::audio_toolkit::constants;
    use rtrb::RingBuffer;
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc, Mutex,
        },
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn callback_writes_mono_samples() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(8);
        let transport = CaptureTransportState::default();

        AudioRecorder::write_input_to_ring(
            &[0.25f32, -0.5, 1.0],
            1,
            None,
            &mut producer,
            &transport,
        );

        let mut output = [0.0; 3];
        consumer.pop_entire_slice(&mut output).expect("samples");
        assert_eq!(output, [0.25, -0.5, 1.0]);
    }

    #[test]
    fn silence_report_requires_input_and_tracks_raw_samples_across_flushes() {
        let mut pipeline = super::CapturePipeline::new(
            16_000, None, None, Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)),
            AudioCaptureSource::Microphone, Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        assert!(!pipeline.input_silent());
        pipeline.process_raw_chunk(&[0.0; 480], super::ChunkDisposition::Capture);
        assert!(pipeline.input_silent());
        let _ = pipeline.flush(0, 0);
        assert!(pipeline.input_silent());
        pipeline.process_raw_chunk(&[0.0, 0.001], super::ChunkDisposition::Capture);
        assert!(!pipeline.input_silent());
        let (ready_tx, _ready_rx) = mpsc::channel();
        pipeline.begin_recording(std::time::Instant::now(), ready_tx);
        assert!(!pipeline.input_silent());
    }

    #[test]
    fn the_live_clip_holds_the_whole_recording_and_ends_with_a_flush() {
        let mut pipeline = super::CapturePipeline::new(
            16_000, None, None, Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)),
            AudioCaptureSource::Microphone, Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        pipeline.live_encoder = super::LiveEncoder::start(64, None);
        for block in [100, 480, 1_000] {
            pipeline.process_raw_chunk(&vec![0.25; block], super::ChunkDisposition::Capture);
        }
        let samples = pipeline.finish_recording();
        let clip = pipeline.live_encoder.take().unwrap().finish();
        assert!(samples.len() >= 1_580 && clip.into_clip(&samples).is_some());

        pipeline.live_encoder = super::LiveEncoder::start(64, None);
        pipeline.process_raw_chunk(&[0.25; 960], super::ChunkDisposition::Capture);
        let _ = pipeline.flush(0, 0);
        assert!(pipeline.live_encoder.is_none());
    }

    #[test]
    fn dropped_flush_reply_restores_samples_before_overlap_and_new_audio() {
        let mut pipeline = super::CapturePipeline::new(
            16_000, None, None, Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)),
            AudioCaptureSource::Microphone, Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        pipeline.processed_samples.extend([1.0, 2.0, 3.0]);
        let flushed = pipeline.flush(1, 1);
        assert_eq!(flushed, [1.0, 2.0]);
        pipeline.processed_samples.extend([4.0, 5.0]);

        pipeline.restore_flush(flushed);

        assert_eq!(pipeline.processed_samples, [1.0, 2.0, 3.0, 4.0, 5.0]);
    }

    #[test]
    fn dpdfnet4_failure_releases_only_audio_not_already_delivered() {
        let mut enhancer = super::MicrophoneEnhancer::default();
        enhancer.dpdfnet4_pending.extend([0.1, 0.2, 0.3, 0.4]);
        assert_eq!(
            enhancer.resolve_dpdfnet4_output(Ok(vec![0.05, 0.1]), false),
            [0.05, 0.1],
        );

        enhancer.dpdfnet4_pending.extend([0.5, 0.6]);
        assert_eq!(
            enhancer.resolve_dpdfnet4_output(Err("inference failed".into()), false),
            [0.3, 0.4, 0.5, 0.6],
        );
        assert!(enhancer.dpdfnet4_pending.is_empty());
        assert!(enhancer.dpdfnet4_unavailable);
        enhancer.reset();
        assert!(!enhancer.dpdfnet4_unavailable);
    }

    #[test]
    fn enhanced_audio_reaches_live_capture_and_vad_once_in_order() {
        struct SpeechVad;

        impl super::VoiceActivityDetector for SpeechVad {
            fn push_frame<'a>(&'a mut self, frame: &'a [f32]) -> anyhow::Result<super::VadFrame<'a>> {
                assert_eq!(frame.len(), self.frame_samples());
                Ok(super::VadFrame::Speech(frame))
            }

            fn frame_samples(&self) -> usize {
                160
            }
        }

        let vad: Box<dyn super::VoiceActivityDetector> = Box::new(SpeechVad);
        let live_samples = Arc::new(Mutex::new(Vec::new()));
        let callback: super::StreamFrameCallback = Arc::new({
            let live_samples = Arc::clone(&live_samples);
            move |samples| live_samples.lock().unwrap().extend(samples)
        });
        let mut pipeline = super::CapturePipeline::new(
            16_000,
            Some(Arc::new(Mutex::new(vad))),
            None,
            Arc::new(Mutex::new(Some(callback))),
            Arc::new(Mutex::new(None)),
            AudioCaptureSource::Microphone,
            Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        let input = vec![0.25; 500];
        pipeline.process_raw_chunk(&input, super::ChunkDisposition::Capture);
        let mut expected = input;
        expected.resize(960, 0.0);
        assert_eq!(pipeline.finish_recording(), expected);
        assert_eq!(*live_samples.lock().unwrap(), expected);
    }

    #[test]
    fn monitor_callback_receives_continuous_audio_without_altering_stt_output() {
        struct NoiseOnlyVad;

        impl super::VoiceActivityDetector for NoiseOnlyVad {
            fn push_frame<'a>(&'a mut self, _frame: &'a [f32]) -> anyhow::Result<super::VadFrame<'a>> {
                Ok(super::VadFrame::Noise)
            }

            fn frame_samples(&self) -> usize {
                160
            }
        }

        // Case 1: filter_silence off (vad = None) — continuous audio goes to
        // both processed_samples and monitor_frame_cb untouched.
        let monitored_no_vad = Arc::new(Mutex::new(Vec::new()));
        let monitor_cb: super::StreamFrameCallback = Arc::new({
            let monitored = Arc::clone(&monitored_no_vad);
            move |samples| monitored.lock().unwrap().extend(samples)
        });
        let mut pipeline = super::CapturePipeline::new(
            16_000,
            None,
            None,
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(Some(monitor_cb))),
            AudioCaptureSource::Microphone,
            Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        let input = vec![0.25; 480];
        pipeline.process_raw_chunk(&input, super::ChunkDisposition::Capture);
        let output = pipeline.finish_recording();
        assert_eq!(output, input);
        assert_eq!(*monitored_no_vad.lock().unwrap(), input);

        // Case 2: filter_silence on (vad drops noise) — monitor_frame_cb still
        // observes the full enhanced stream while processed_samples keeps VAD behavior.
        let monitored_with_vad = Arc::new(Mutex::new(Vec::new()));
        let monitor_cb: super::StreamFrameCallback = Arc::new({
            let monitored = Arc::clone(&monitored_with_vad);
            move |samples| monitored.lock().unwrap().extend(samples)
        });
        let vad: Box<dyn super::VoiceActivityDetector> = Box::new(NoiseOnlyVad);
        let mut pipeline = super::CapturePipeline::new(
            16_000,
            Some(Arc::new(Mutex::new(vad))),
            None,
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(Some(monitor_cb))),
            AudioCaptureSource::Microphone,
            Arc::new(Mutex::new(1.0)),
            super::NoiseCancellationControl::default(),
        );
        pipeline.process_raw_chunk(&input, super::ChunkDisposition::Capture);
        let output = pipeline.finish_recording();
        assert!(output.is_empty());
        assert_eq!(*monitored_with_vad.lock().unwrap(), input);
    }

    #[test]
    fn callback_downmixes_or_selects_multichannel_input() {
        let transport = CaptureTransportState::default();
        let (mut average_tx, mut average_rx) = RingBuffer::<f32>::new(4);
        AudioRecorder::write_input_to_ring(
            &[1.0f32, 3.0, -1.0, 1.0],
            2,
            None,
            &mut average_tx,
            &transport,
        );
        let mut averaged = [0.0; 2];
        average_rx
            .pop_entire_slice(&mut averaged)
            .expect("averaged samples");
        assert_eq!(averaged, [2.0, 0.0]);

        let (mut selected_tx, mut selected_rx) = RingBuffer::<f32>::new(4);
        AudioRecorder::write_input_to_ring(
            &[1.0f32, 3.0, -1.0, 1.0],
            2,
            Some(1),
            &mut selected_tx,
            &transport,
        );
        let mut selected = [0.0; 2];
        selected_rx
            .pop_entire_slice(&mut selected)
            .expect("selected samples");
        assert_eq!(selected, [3.0, 1.0]);
    }

    #[test]
    fn callback_forwards_boundary_block_then_stays_silent_until_resumed() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(8);
        let transport = CaptureTransportState::default();

        transport.pause_requested.store(true, Ordering::Release);
        AudioRecorder::write_input_to_ring(&[1.0f32, 2.0], 1, None, &mut producer, &transport);
        assert!(transport.pause_acknowledged.load(Ordering::Acquire));
        assert_eq!(consumer.slots(), 2);

        AudioRecorder::write_input_to_ring(&[3.0f32], 1, None, &mut producer, &transport);
        assert_eq!(consumer.slots(), 2);
        assert_eq!(transport.overrun_samples.load(Ordering::Relaxed), 0);

        transport.pause_acknowledged.store(false, Ordering::Relaxed);
        transport.pause_requested.store(false, Ordering::Release);
        AudioRecorder::write_input_to_ring(&[4.0f32], 1, None, &mut producer, &transport);
        let mut output = [0.0; 3];
        consumer.pop_entire_slice(&mut output).expect("samples");
        assert_eq!(output, [1.0, 2.0, 4.0]);
    }

    #[test]
    fn callback_partially_fills_ring_and_counts_dropped_audio() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(2);
        let transport = CaptureTransportState::default();

        AudioRecorder::write_input_to_ring(&[1.0f32, 2.0, 3.0], 1, None, &mut producer, &transport);

        let mut captured = [0.0; 2];
        consumer
            .pop_entire_slice(&mut captured)
            .expect("partial callback audio");
        assert_eq!(captured, [1.0, 2.0]);
        assert_eq!(transport.overrun_samples.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn bounded_drain_leaves_remaining_samples_for_next_command_cycle() {
        let (mut producer, mut consumer) = RingBuffer::<f32>::new(8);
        producer
            .push_entire_slice(&[1.0, 2.0, 3.0, 4.0, 5.0])
            .expect("samples");
        let mut drained = Vec::new();

        let count =
            drain_available_samples(&mut consumer, 3, |part| drained.extend_from_slice(part));

        assert_eq!(count, 3);
        assert_eq!(drained, [1.0, 2.0, 3.0]);
        assert_eq!(consumer.slots(), 2);
    }

    #[test]
    fn shutdown_is_processed_without_audio_samples() {
        let (_producer, consumer) = RingBuffer::<f32>::new(48_000);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            run_consumer(
                48_000,
                None,
                consumer,
                cmd_rx,
                None,
                Arc::new(Mutex::new(None)),
                Arc::new(Mutex::new(None)),
                AudioCaptureSource::Microphone,
                Arc::new(Mutex::new(1.0)),
                super::NoiseCancellationControl::default(),
                Arc::new(CaptureTransportState::default()),
                Arc::new(AtomicBool::new(false)),
                |_| {},
            );
            let _ = done_tx.send(());
        });

        cmd_tx.send(Cmd::Shutdown).expect("send shutdown");
        done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("consumer shutdown");
        worker.join().expect("consumer worker");
    }

    #[test]
    fn unopened_recorder_does_not_need_reopen() {
        // No worker has been spawned yet, so there is nothing to reap. Guards
        // against inverting the "no worker" case, which would make every first
        // open() take the rebuild path.
        let recorder = AudioRecorder::new().expect("recorder");
        assert!(!recorder.needs_reopen());
    }

    #[test]
    fn watchdog_reports_a_stream_that_never_delivers_audio() {
        let opened = Instant::now();
        let mut watchdog = CaptureWatchdog::new(opened, true);
        assert_eq!(watchdog.tick(opened + Duration::from_secs(9), 0, Duration::ZERO), None);
        assert_eq!(
            watchdog.tick(opened + Duration::from_secs(10), 0, Duration::ZERO),
            Some(CaptureInterruption::NoAudio)
        );
        assert_eq!(watchdog.tick(opened + Duration::from_secs(20), 0, Duration::ZERO), None);
    }

    #[test]
    fn watchdog_reports_callbacks_that_stop() {
        let opened = Instant::now();
        let mut watchdog = CaptureWatchdog::new(opened, true);
        assert_eq!(watchdog.tick(opened + Duration::from_secs(1), 50, Duration::ZERO), None);
        assert_eq!(watchdog.tick(opened + Duration::from_secs(5), 50, Duration::ZERO), None);
        assert_eq!(
            watchdog.tick(opened + Duration::from_secs(6), 50, Duration::ZERO),
            Some(CaptureInterruption::Stalled)
        );
    }

    #[test]
    fn watchdog_ignores_a_slow_consumer_while_callbacks_continue() {
        let opened = Instant::now();
        let mut watchdog = CaptureWatchdog::new(opened, true);
        assert_eq!(watchdog.tick(opened + Duration::from_secs(30), 3_000, Duration::ZERO), None);
        assert_eq!(watchdog.tick(opened + Duration::from_secs(34), 3_001, Duration::ZERO), None);
    }

    #[test]
    fn watchdog_reports_system_sleep() {
        let opened = Instant::now();
        let mut watchdog = CaptureWatchdog::new(opened, true);
        assert_eq!(
            watchdog.tick(opened, 0, Duration::from_millis(100)),
            None,
            "clock jitter is not sleep"
        );
        assert_eq!(
            watchdog.tick(opened, 10, Duration::from_secs(60)),
            Some(CaptureInterruption::Suspended)
        );
    }

    #[test]
    fn stream_error_requires_reopen() {
        let recorder = AudioRecorder::new().expect("recorder");
        recorder.stream_error.store(true, Ordering::Relaxed);
        assert!(recorder.needs_reopen());
    }

    #[test]
    fn detects_access_is_denied() {
        assert!(is_microphone_access_denied("Access is denied"));
    }

    #[test]
    fn detects_permission_denied() {
        assert!(is_microphone_access_denied("permission denied"));
    }

    #[test]
    fn detects_windows_error_code() {
        assert!(is_microphone_access_denied("WASAPI error: 0x80070005"));
    }

    #[test]
    fn does_not_match_unrelated_errors() {
        assert!(!is_microphone_access_denied("device not found"));
    }

    #[test]
    fn names_wasapi_codes_in_hex_or_decimal() {
        assert_eq!(
            describe_audio_error("Failed to build audio stream: 0x8889000A"),
            "Failed to build audio stream: 0x8889000A: another application has exclusive use of the device (AUDCLNT_E_DEVICE_IN_USE)"
        );
        assert!(describe_audio_error("stream failed (os error -2147023728)").ends_with("(ERROR_NOT_FOUND)"));
        assert_eq!(describe_audio_error("Device not available"), "Device not available");
    }

    #[test]
    fn device_in_use_opens_with_an_actionable_message() {
        let message = normalize_capture_open_error(
            AudioCaptureSource::Microphone,
            "Failed to build audio stream: Device in use. (0x8889000A)".to_string(),
        );
        assert!(message.starts_with("Another application has exclusive control"));
        assert!(!is_device_in_use_error("Failed to build audio stream: 0x88890004"));
    }

    #[test]
    fn detects_no_input_device() {
        assert!(is_no_input_device_error("No input device found"));
    }

    #[test]
    fn detects_coreaudio_config_error() {
        assert!(is_no_input_device_error(
            "Failed to fetch preferred config: A backend-specific error has occurred: An unknown error unknown to the coreaudio-rs API occurred"
        ));
    }

    #[test]
    fn does_not_match_other_errors_for_no_device() {
        assert!(!is_no_input_device_error("permission denied"));
        assert!(!is_no_input_device_error("device not found"));
    }

    #[test]
    fn microphone_input_boost_defaults_to_no_gain() {
        assert_eq!(super::microphone_input_gain_from_db(0.0), 1.0);
        assert_eq!(super::microphone_input_gain_from_db(-5.0), 1.0);
    }

    #[test]
    fn microphone_input_boost_clamps_to_supported_range() {
        let gain = super::microphone_input_gain_from_db(60.0);
        let expected = 10f32.powf(constants::MAX_MICROPHONE_INPUT_BOOST_DB / 20.0);
        assert!((gain - expected).abs() < 0.0001);
    }

    #[test]
    fn visualizer_window_scales_to_sample_rate() {
        assert_eq!(super::visualizer_window_size(8_000), 256);
        assert_eq!(super::visualizer_window_size(16_000), 512);
        assert_eq!(super::visualizer_window_size(48_000), 2048);
    }

    #[test]
    fn vad_framer_reframes_enhanced_480_sample_chunks_for_earshot() {
        let mut framer = super::FrameResampler::new(
            constants::WHISPER_SAMPLE_RATE as usize,
            constants::WHISPER_SAMPLE_RATE as usize,
            std::time::Duration::from_millis(16),
        );
        let mut frames = Vec::new();
        framer.push(&[0.25; 480], |frame| frames.push(frame.to_vec()));
        framer.push(&[0.5; 480], |frame| frames.push(frame.to_vec()));
        framer.finish(|frame| frames.push(frame.to_vec()));

        assert_eq!(frames.len(), 4);
        assert!(frames[..3].iter().all(|frame| frame.len() == 256));
        assert_eq!(frames[0], vec![0.25; 256]);
        assert!(frames[1][..224].iter().all(|sample| *sample == 0.25));
        assert!(frames[1][224..].iter().all(|sample| *sample == 0.5));
        assert!(frames[3][..192].iter().all(|sample| *sample == 0.5));
        assert!(frames[3][192..].iter().all(|sample| *sample == 0.0));
    }
}

fn handle_frame(
    samples: &[f32],
    recording: bool,
    vad: &Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    out_buf: &mut Vec<f32>,
) {
    if !recording {
        return;
    }

    if let Some(vad_arc) = vad {
        let mut det = vad_arc.lock().unwrap();
        match det.push_frame(samples).unwrap_or(VadFrame::Speech(samples)) {
            VadFrame::Speech(buf) => out_buf.extend_from_slice(buf),
            VadFrame::Noise => {}
        }
    } else {
        out_buf.extend_from_slice(samples);
    }
}

/// Send enhanced audio to live consumers and read-only monitors, then apply
/// recording-side VAD once.
fn deliver_enhanced_audio(
    samples: &[f32],
    vad: &Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    vad_frame_resampler: &mut Option<FrameResampler>,
    stream_frame_cb: &Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_cb: &Arc<Mutex<Option<StreamFrameCallback>>>,
    out_buf: &mut Vec<f32>,
) {
    if samples.is_empty() {
        return;
    }
    let callback = stream_frame_cb.lock().ok().and_then(|guard| guard.clone());
    if let Some(callback) = callback {
        callback(samples.to_vec());
    }
    let monitor_callback = monitor_frame_cb.lock().ok().and_then(|guard| guard.clone());
    if let Some(callback) = monitor_callback {
        callback(samples.to_vec());
    }
    if let Some(resampler) = vad_frame_resampler.as_mut() {
        resampler.push(samples, |frame: &[f32]| {
            handle_frame(frame, true, vad, out_buf)
        });
    } else {
        out_buf.extend_from_slice(samples);
    }
}

fn process_enhanced_capture_frame(
    frame: &[f32],
    vad: &Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    vad_frame_resampler: &mut Option<FrameResampler>,
    stream_frame_cb: &Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_cb: &Arc<Mutex<Option<StreamFrameCallback>>>,
    source: AudioCaptureSource,
    microphone_input_gain: &Arc<Mutex<f32>>,
    noise_cancellation: &NoiseCancellationControl,
    enhancer: &mut MicrophoneEnhancer,
    processed_samples: &mut Vec<f32>,
) {
    let adjusted = apply_input_gain_if_needed(frame, source, microphone_input_gain);
    let enhanced = enhancer.process(adjusted, source, noise_cancellation);
    deliver_enhanced_audio(
        enhanced.as_ref(),
        vad,
        vad_frame_resampler,
        stream_frame_cb,
        monitor_frame_cb,
        processed_samples,
    );
}

fn microphone_input_gain_from_db(db: f32) -> f32 {
    let sanitized = if db.is_finite() {
        db.clamp(0.0, constants::MAX_MICROPHONE_INPUT_BOOST_DB)
    } else {
        0.0
    };
    if sanitized <= 0.0 {
        1.0
    } else {
        10f32.powf(sanitized / 20.0)
    }
}

fn apply_input_gain_if_needed<'a>(
    samples: &'a [f32],
    source: AudioCaptureSource,
    microphone_input_gain: &Arc<Mutex<f32>>,
) -> Cow<'a, [f32]> {
    if source != AudioCaptureSource::Microphone {
        return Cow::Borrowed(samples);
    }

    let gain = microphone_input_gain
        .lock()
        .map(|guard| *guard)
        .unwrap_or(1.0);
    if (gain - 1.0).abs() <= f32::EPSILON {
        return Cow::Borrowed(samples);
    }

    Cow::Owned(
        samples
            .iter()
            .map(|sample| (*sample * gain).clamp(-1.0, 1.0))
            .collect(),
    )
}

/// Per-recording microphone enhancement state (RNNoise or DPDFNet-4).
///
/// RNNoise keeps its fixed-frame, same-length behavior. DPDFNet-4 is a
/// streaming model: it may return fewer or more samples than it was given while
/// it accumulates input, and its delayed tail must be flushed (`finish`) into
/// the same stream/VAD path when the recording ends or the method changes.
#[derive(Default)]
struct MicrophoneEnhancer {
    rnnoise: Option<NoiseSuppressor>,
    dpdfnet4: Option<DpdfNet4>,
    /// Loaded model kept between recordings; reset before reuse.
    dpdfnet4_idle: Option<DpdfNet4>,
    // Keep only the input whose enhanced output has yet to reach consumers.
    dpdfnet4_pending: VecDeque<f32>,
    /// Latched for the rest of the recording after a load or runtime failure so
    /// the failure is logged once and audio passes through unchanged.
    dpdfnet4_unavailable: bool,
}

impl MicrophoneEnhancer {
    /// Drop all processing state so independent recordings never share it.
    fn reset(&mut self) {
        let idle = self.dpdfnet4.take().or_else(|| self.dpdfnet4_idle.take());
        *self = Self::default();
        self.dpdfnet4_idle = idle;
    }

    /// Load DPDFNet-4 at recording start (not on the first frame) when needed.
    fn prepare(&mut self, source: AudioCaptureSource, control: &NoiseCancellationControl) {
        if source == AudioCaptureSource::Microphone
            && control.active_method() == Some(MicrophoneNoiseCancellationMethod::DpdfNet4)
        {
            self.ensure_dpdfnet4(control);
        } else {
            self.dpdfnet4_idle = None;
        }
    }

    fn ensure_dpdfnet4(&mut self, control: &NoiseCancellationControl) -> bool {
        if self.dpdfnet4.is_some() {
            return true;
        }
        if self.dpdfnet4_unavailable {
            return false;
        }
        if let Some(mut model) = self.dpdfnet4_idle.take() {
            match model.reset() {
                Ok(()) => {
                    self.dpdfnet4 = Some(model);
                    return true;
                }
                Err(err) => log::warn!("Failed to reset DPDFNet-4; reloading it: {err}"),
            }
        }
        let loaded = control
            .dpdfnet4_model_path
            .as_deref()
            .ok_or_else(|| "DPDFNet-4 model path is not configured".to_string())
            .and_then(DpdfNet4::load);
        match loaded {
            Ok(model) => {
                self.dpdfnet4 = Some(model);
                true
            }
            Err(err) => {
                log::warn!(
                    "Failed to load DPDFNet-4 noise cancellation; passing microphone audio through unchanged for this recording: {err}"
                );
                self.dpdfnet4_unavailable = true;
                false
            }
        }
    }

    fn process<'a>(
        &mut self,
        samples: Cow<'a, [f32]>,
        source: AudioCaptureSource,
        control: &NoiseCancellationControl,
    ) -> Cow<'a, [f32]> {
        let desired = if source == AudioCaptureSource::Microphone {
            control.active_method()
        } else {
            None
        };

        // Leaving DPDFNet-4 (disabled or switched away): deliver its delayed
        // audio first so no valid samples are lost at the transition.
        let tail = if desired != Some(MicrophoneNoiseCancellationMethod::DpdfNet4) {
            self.finish_dpdfnet4()
        } else {
            Vec::new()
        };

        let body = match desired {
            None => samples,
            Some(MicrophoneNoiseCancellationMethod::Rnnoise) => self.process_rnnoise(samples),
            Some(MicrophoneNoiseCancellationMethod::DpdfNet4) => {
                self.process_dpdfnet4(samples, control)
            }
        };

        if tail.is_empty() {
            body
        } else {
            let mut combined = tail;
            combined.extend_from_slice(&body);
            Cow::Owned(combined)
        }
    }

    fn process_rnnoise<'a>(&mut self, samples: Cow<'a, [f32]>) -> Cow<'a, [f32]> {
        if self.rnnoise.is_none() {
            match NoiseSuppressor::new_16khz() {
                Ok(suppressor) => self.rnnoise = Some(suppressor),
                Err(err) => {
                    log::warn!("Failed to initialize RNNoise noise cancellation: {err}");
                    return samples;
                }
            }
        }

        match self.rnnoise.as_mut() {
            Some(suppressor) => Cow::Owned(suppressor.process_16khz_frame(samples.as_ref())),
            None => samples,
        }
    }

    fn process_dpdfnet4<'a>(
        &mut self,
        samples: Cow<'a, [f32]>,
        control: &NoiseCancellationControl,
    ) -> Cow<'a, [f32]> {
        if !self.ensure_dpdfnet4(control) {
            return samples;
        }
        let Some(model) = self.dpdfnet4.as_mut() else {
            return samples;
        };
        self.dpdfnet4_pending.extend(samples.iter().copied());
        let output = model.process(samples.as_ref());
        Cow::Owned(self.resolve_dpdfnet4_output(output, false))
    }

    /// Flush and drop the DPDFNet-4 state, returning its remaining delayed audio.
    fn finish_dpdfnet4(&mut self) -> Vec<f32> {
        let Some(mut model) = self.dpdfnet4.take() else {
            return Vec::new();
        };
        let output = model.finish();
        let tail = self.resolve_dpdfnet4_output(output, true);
        // A session that failed to flush is not reused for the next recording.
        if !self.dpdfnet4_unavailable {
            self.dpdfnet4_idle = Some(model);
        }
        tail
    }

    fn resolve_dpdfnet4_output(
        &mut self,
        output: Result<Vec<f32>, String>,
        finishing: bool,
    ) -> Vec<f32> {
        let pending = self.dpdfnet4_pending.len();
        let output = output.and_then(|samples| {
            if samples.len() > pending || (finishing && samples.len() != pending) {
                return Err(format!(
                    "expected {}{pending} samples, got {}",
                    if finishing { "" } else { "at most " },
                    samples.len()
                ));
            }
            if samples.iter().any(|sample| !sample.is_finite()) {
                return Err("received non-finite audio samples".into());
            }
            Ok(samples)
        });
        match output {
            Ok(samples) => {
                drop(self.dpdfnet4_pending.drain(..samples.len()));
                samples
            }
            Err(err) => {
                log::warn!(
                    "DPDFNet-4 noise cancellation failed; using original audio for pending and subsequent DPDFNet-4 frames in this recording: {err}"
                );
                self.dpdfnet4 = None;
                self.dpdfnet4_unavailable = true;
                self.dpdfnet4_pending.drain(..).collect()
            }
        }
    }
}

fn drain_available_samples(
    consumer: &mut Consumer<f32>,
    max_samples: usize,
    mut process: impl FnMut(&[f32]),
) -> usize {
    let available = consumer.slots().min(max_samples);
    if available == 0 {
        return 0;
    }

    let chunk = consumer
        .read_chunk(available)
        .expect("reported audio ring slots must be readable");
    let (first, second) = chunk.as_slices();
    if !first.is_empty() {
        process(first);
    }
    if !second.is_empty() {
        process(second);
    }
    chunk.commit_all();
    available
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChunkDisposition {
    Capture,
    Discard,
}

struct CapturePipeline {
    vad: Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
    stream_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    source: AudioCaptureSource,
    microphone_input_gain: Arc<Mutex<f32>>,
    noise_cancellation: NoiseCancellationControl,
    enhancer: MicrophoneEnhancer,
    visualizer: AudioVisualiser,
    frame_resampler: FrameResampler,
    vad_frame_resampler: Option<FrameResampler>,
    processed_samples: Vec<f32>,
    /// Compresses `processed_samples` as they grow.
    live_encoder: Option<LiveEncoder>,
    capture_ready_tx: Option<mpsc::Sender<()>>,
    max_drain_samples: usize,
    total_dropped_samples: u64,
    overrun_warning_logged: bool,
    captured_input_samples: u64,
    captured_input_has_nonzero: bool,
}

impl CapturePipeline {
    fn new(
        in_sample_rate: u32,
        vad: Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
        level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
        stream_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
        monitor_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
        source: AudioCaptureSource,
        microphone_input_gain: Arc<Mutex<f32>>,
        noise_cancellation: NoiseCancellationControl,
    ) -> Self {
        let frame_resampler = FrameResampler::new(
            in_sample_rate as usize,
            constants::WHISPER_SAMPLE_RATE as usize,
            Duration::from_millis(30),
        );
        let vad_frame_resampler = vad.as_ref().map(|detector| {
            let frame_samples = detector.lock().unwrap().frame_samples();
            FrameResampler::new(
                constants::WHISPER_SAMPLE_RATE as usize,
                constants::WHISPER_SAMPLE_RATE as usize,
                Duration::from_secs_f64(
                    frame_samples as f64 / constants::WHISPER_SAMPLE_RATE as f64,
                ),
            )
        });
        const BUCKETS: usize = 16;
        let window_size = visualizer_window_size(in_sample_rate);
        let visualizer = AudioVisualiser::new(in_sample_rate, window_size, BUCKETS, 400.0, 4000.0);
        let max_drain_samples =
            ((in_sample_rate as u128 * MAX_DRAIN_CHUNK.as_millis()) / 1_000).max(1) as usize;

        Self {
            vad,
            level_cb,
            stream_frame_cb,
            monitor_frame_cb,
            source,
            microphone_input_gain,
            noise_cancellation,
            enhancer: MicrophoneEnhancer::default(),
            visualizer,
            frame_resampler,
            vad_frame_resampler,
            processed_samples: Vec::new(),
            live_encoder: None,
            capture_ready_tx: None,
            max_drain_samples,
            total_dropped_samples: 0,
            overrun_warning_logged: false,
            captured_input_samples: 0,
            captured_input_has_nonzero: false,
        }
    }

    fn begin_recording(&mut self, sent_at: Instant, ready_tx: mpsc::Sender<()>) {
        log::debug!(
            "Cmd::Start processed {:?} after send; capture begins with the next available samples",
            sent_at.elapsed()
        );
        self.processed_samples.clear();
        self.live_encoder = None;
        self.enhancer.reset();
        self.capture_ready_tx = Some(ready_tx);
        self.total_dropped_samples = 0;
        self.overrun_warning_logged = false;
        self.captured_input_samples = 0;
        self.captured_input_has_nonzero = false;
        self.visualizer.reset();
        self.frame_resampler.reset();
        if let Some(resampler) = self.vad_frame_resampler.as_mut() {
            resampler.reset();
        }
        if let Some(detector) = &self.vad {
            detector.lock().unwrap().reset();
        }
        // Initialize the selected model before processing the first capture frame.
        self.enhancer.prepare(self.source, &self.noise_cancellation);
    }

    fn cancel_ready_signal(&mut self) {
        self.capture_ready_tx = None;
    }

    fn drain(&mut self, consumer: &mut Consumer<f32>, disposition: ChunkDisposition) -> usize {
        let max_samples = self.max_drain_samples;
        drain_available_samples(consumer, max_samples, |raw| {
            self.process_raw_chunk(raw, disposition)
        })
    }

    fn process_raw_chunk(&mut self, raw: &[f32], disposition: ChunkDisposition) {
        if disposition == ChunkDisposition::Discard {
            return;
        }

        // Observe actual input before gain, noise cancellation, resampling,
        // or VAD can alter it. Retain this evidence across streaming flushes.
        self.captured_input_samples = self.captured_input_samples.saturating_add(raw.len() as u64);
        if !self.captured_input_has_nonzero {
            self.captured_input_has_nonzero = raw.iter().any(|sample| *sample != 0.0);
        }

        if let Some(buckets) = self.visualizer.feed(raw) {
            if let Some(callback) = &self.level_cb {
                callback(buckets);
            }
        }

        self.frame_resampler.push(raw, &mut |frame: &[f32]| {
            process_enhanced_capture_frame(
                frame,
                &self.vad,
                &mut self.vad_frame_resampler,
                &self.stream_frame_cb,
                &self.monitor_frame_cb,
                self.source,
                &self.microphone_input_gain,
                &self.noise_cancellation,
                &mut self.enhancer,
                &mut self.processed_samples,
            );
        });

        self.feed_live_encoder();

        if let Some(ready_tx) = self.capture_ready_tx.take() {
            // Silence still counts as ready: the host is delivering samples.
            let _ = ready_tx.send(());
        }
    }

    fn feed_live_encoder(&mut self) {
        if let Some(encoder) = &mut self.live_encoder {
            encoder.follow(&self.processed_samples);
        }
    }

    fn flush(&mut self, keep_samples: usize, min_samples: usize) -> Vec<f32> {
        let flushable_len = self.processed_samples.len().saturating_sub(keep_samples);
        if flushable_len < min_samples {
            return Vec::new();
        }
        // The recording no longer starts where the clip does.
        self.live_encoder = None;
        self.processed_samples.drain(..flushable_len).collect()
    }

    fn restore_flush(&mut self, samples: Vec<f32>) {
        if samples.is_empty() {
            return;
        }
        let mut restored = samples;
        restored.append(&mut self.processed_samples);
        self.processed_samples = restored;
    }

    fn observe_overrun(&mut self, samples: u64) {
        if samples == 0 {
            return;
        }
        self.total_dropped_samples = self.total_dropped_samples.saturating_add(samples);
        if !self.overrun_warning_logged {
            self.overrun_warning_logged = true;
            log::warn!(
                "Audio capture ring dropped {samples} samples; continuing the active recording"
            );
        }
    }

    fn finish_recording(&mut self) -> Vec<f32> {
        if self.captured_input_samples > 0 && !self.captured_input_has_nonzero {
            log::warn!(
                "Captured {:?} audio is digital silence: all {} captured input samples are zero before gain, noise cancellation, resampling, and VAD; check source routing, mute, and channel selection",
                self.source,
                self.captured_input_samples
            );
        }
        self.frame_resampler.finish(&mut |frame: &[f32]| {
            process_enhanced_capture_frame(
                frame,
                &self.vad,
                &mut self.vad_frame_resampler,
                &self.stream_frame_cb,
                &self.monitor_frame_cb,
                self.source,
                &self.microphone_input_gain,
                &self.noise_cancellation,
                &mut self.enhancer,
                &mut self.processed_samples,
            );
        });
        // Flush DPDFNet-4's delayed tail through the same stream and VAD path
        // before the VAD framer itself is finished.
        let enhancer_tail = self.enhancer.finish_dpdfnet4();
        deliver_enhanced_audio(
            &enhancer_tail,
            &self.vad,
            &mut self.vad_frame_resampler,
            &self.stream_frame_cb,
            &self.monitor_frame_cb,
            &mut self.processed_samples,
        );
        if let Some(resampler) = self.vad_frame_resampler.as_mut() {
            resampler.finish(|frame: &[f32]| {
                handle_frame(frame, true, &self.vad, &mut self.processed_samples)
            });
        }
        if self.total_dropped_samples > 0 {
            log::warn!(
                "Active recording completed after dropping {} audio samples",
                self.total_dropped_samples
            );
        }
        self.enhancer.reset();
        self.feed_live_encoder();
        std::mem::take(&mut self.processed_samples)
    }

    fn input_silent(&self) -> bool {
        self.captured_input_samples > 0 && !self.captured_input_has_nonzero
    }
}

/// Detects a capture stream that stopped calling back without reporting an
/// error. It counts device callbacks rather than timing the consumer loop,
/// which can itself block for seconds (for example while loading a model).
struct CaptureWatchdog {
    /// WASAPI loopback sends no callbacks while nothing plays, so only
    /// microphones are checked for missing callbacks.
    watch_callbacks: bool,
    opened_at: Instant,
    last_callbacks: u64,
    last_progress: Instant,
    tripped: bool,
}

impl CaptureWatchdog {
    fn new(now: Instant, watch_callbacks: bool) -> Self {
        Self {
            watch_callbacks,
            opened_at: now,
            last_callbacks: 0,
            last_progress: now,
            tripped: false,
        }
    }

    /// Returns the first failure observed; later ticks return nothing.
    fn tick(
        &mut self,
        now: Instant,
        callbacks: u64,
        slept: Duration,
    ) -> Option<CaptureInterruption> {
        if self.tripped {
            return None;
        }
        let verdict = if slept >= SLEEP_DETECT_MIN {
            Some(CaptureInterruption::Suspended)
        } else if callbacks != self.last_callbacks {
            self.last_callbacks = callbacks;
            self.last_progress = now;
            None
        } else if !self.watch_callbacks {
            None
        } else if callbacks == 0 {
            (now.duration_since(self.opened_at) >= NO_AUDIO_TIMEOUT)
                .then_some(CaptureInterruption::NoAudio)
        } else {
            (now.duration_since(self.last_progress) >= STALL_TIMEOUT)
                .then_some(CaptureInterruption::Stalled)
        };
        self.tripped = verdict.is_some();
        verdict
    }
}

/// Reports how long the system slept between calls, from OS clocks that do
/// and do not advance during sleep.
#[derive(Default)]
struct SleepClock {
    last_total: Option<Duration>,
}

impl SleepClock {
    fn slept_since_last_call(&mut self) -> Duration {
        let Some(total) = system_sleep_total() else {
            return Duration::ZERO;
        };
        // Keep the high-water mark: a preempted read between the two clocks
        // can dip, and the rebound must not look like sleep.
        let last = self.last_total.unwrap_or(total);
        self.last_total = Some(last.max(total));
        total.saturating_sub(last)
    }
}

/// Total time the system has spent asleep since boot, up to clock resolution.
#[cfg(target_os = "windows")]
fn system_sleep_total() -> Option<Duration> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount64() -> u64;
        fn QueryUnbiasedInterruptTime(unbiased_time: *mut u64) -> i32;
    }
    let mut unbiased_100ns = 0u64;
    // SAFETY: both functions only read system clocks; the pointer is valid.
    let (ticks_ms, ok) = unsafe {
        (
            GetTickCount64(),
            QueryUnbiasedInterruptTime(&mut unbiased_100ns),
        )
    };
    if ok == 0 {
        return None;
    }
    let total_100ns = ticks_ms.saturating_mul(10_000);
    Some(Duration::from_nanos(
        total_100ns.saturating_sub(unbiased_100ns).saturating_mul(100),
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn system_sleep_total() -> Option<Duration> {
    #[cfg(target_os = "linux")]
    let (with_sleep, without_sleep) = (libc::CLOCK_BOOTTIME, libc::CLOCK_MONOTONIC);
    #[cfg(target_os = "macos")]
    let (with_sleep, without_sleep) = (libc::CLOCK_MONOTONIC_RAW, libc::CLOCK_UPTIME_RAW);

    fn read(clock: libc::clockid_t) -> Option<Duration> {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes only into the provided timespec.
        if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
            return None;
        }
        Some(Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
    }
    Some(read(with_sleep)?.saturating_sub(read(without_sleep)?))
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn system_sleep_total() -> Option<Duration> {
    None
}

fn run_consumer(
    in_sample_rate: u32,
    vad: Option<Arc<Mutex<Box<dyn vad::VoiceActivityDetector>>>>,
    mut sample_consumer: Consumer<f32>,
    cmd_rx: mpsc::Receiver<Cmd>,
    level_cb: Option<Arc<dyn Fn(Vec<f32>) + Send + Sync + 'static>>,
    stream_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    monitor_frame_cb: Arc<Mutex<Option<StreamFrameCallback>>>,
    source: AudioCaptureSource,
    microphone_input_gain: Arc<Mutex<f32>>,
    noise_cancellation: NoiseCancellationControl,
    transport: Arc<CaptureTransportState>,
    stream_error: Arc<AtomicBool>,
    mut hold_headset: impl FnMut(bool),
) {
    let mut pipeline = CapturePipeline::new(
        in_sample_rate,
        vad,
        level_cb,
        stream_frame_cb,
        monitor_frame_cb,
        source,
        microphone_input_gain,
        noise_cancellation,
    );
    let mut recording = false;
    let mut preroll = preroll::PreRoll::default();
    let mut stream_error_logged = false;
    let mut watchdog =
        CaptureWatchdog::new(Instant::now(), source == AudioCaptureSource::Microphone);
    let mut sleep_clock = SleepClock::default();
    // One consumer serves one stream, and a failed stream is never reused, so
    // its first failure applies to every recording that ends after it.
    let mut failure: Option<CaptureInterruption> = None;

    loop {
        // Commands are checked before every bounded drain so Stop cannot wait
        // behind a multi-second ring backlog.
        let mut command = if !preroll.pending() && sample_consumer.slots() > 0 {
            match cmd_rx.try_recv() {
                Ok(command) => Some(command),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        } else {
            match cmd_rx.recv_timeout(CONSUMER_POLL_INTERVAL) {
                Ok(command) => Some(command),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        };

        loop {
            if let Some(cmd) = command.take() {
                match cmd {
                    Cmd::ArmPreRoll { id, fresh_stream } => {
                        if !recording && source == AudioCaptureSource::Microphone {
                            preroll.arm(id, fresh_stream, &mut sample_consumer);
                            if !fresh_stream {
                                transport.overrun_samples.store(0, Ordering::Release);
                            }
                        }
                    }
                    Cmd::DiscardPreRoll(id) => preroll.cancel(id, &mut sample_consumer),
                    Cmd::Start(sent_at, ready_tx, owner, live_encoder) => {
                        hold_headset(true);
                        if !preroll.start(owner, &mut sample_consumer) {
                            transport.overrun_samples.store(0, Ordering::Release);
                        }
                        pipeline.begin_recording(sent_at, ready_tx);
                        pipeline.live_encoder = live_encoder;
                        recording = true;
                    }
                    Cmd::Flush {
                        keep_samples,
                        min_samples,
                        reply_tx,
                    } => {
                        let samples = if recording {
                            pipeline.flush(keep_samples, min_samples)
                        } else {
                            Vec::new()
                        };
                        if let Err(error) = reply_tx.send(samples) {
                            // A timed-out caller no longer owns the samples. Put
                            // them back before the retained overlap and any newer
                            // capture so Stop can still return the full recording.
                            pipeline.restore_flush(error.0);
                        }
                    }
                    Cmd::Stop(reply_tx) => {
                        pipeline
                            .observe_overrun(transport.overrun_samples.swap(0, Ordering::AcqRel));
                        recording = false;
                        pipeline.cancel_ready_signal();

                        // Retain one callback block at the recording boundary,
                        // then drain everything committed before its acknowledgement.
                        transport.pause_acknowledged.store(false, Ordering::Relaxed);
                        transport.pause_requested.store(true, Ordering::Release);
                        let pause_started = Instant::now();
                        // A stream already known to be broken cannot acknowledge.
                        let already_failed = stream_error.load(Ordering::Acquire);
                        while !already_failed
                            && !transport.pause_acknowledged.load(Ordering::Acquire)
                            && pause_started.elapsed() < PAUSE_ACK_TIMEOUT
                        {
                            if pipeline.drain(&mut sample_consumer, ChunkDisposition::Capture) == 0
                            {
                                std::thread::sleep(Duration::from_millis(1));
                            }
                        }

                        let pause_timed_out = !transport.pause_acknowledged.load(Ordering::Acquire);
                        if pause_timed_out {
                            failure.get_or_insert(if already_failed {
                                CaptureInterruption::StreamError
                            } else if transport.callbacks.load(Ordering::Relaxed) == 0 {
                                CaptureInterruption::NoAudio
                            } else {
                                CaptureInterruption::Stalled
                            });
                            if already_failed && !stream_error_logged {
                                log::error!(
                                    "Audio backend reported a stream error; it will be rebuilt: {}",
                                    stream_error_detail(&transport)
                                );
                            } else {
                                log::warn!(
                                    "Audio callback did not pause ({:?}); the stream will be rebuilt",
                                    failure
                                );
                            }
                            stream_error.store(true, Ordering::Release);
                        }

                        while pipeline.drain(&mut sample_consumer, ChunkDisposition::Capture) > 0 {}
                        pipeline
                            .observe_overrun(transport.overrun_samples.swap(0, Ordering::AcqRel));
                        let samples = pipeline.finish_recording();
                        let report = CaptureReport {
                            samples,
                            input_silent: pipeline.input_silent(),
                            interruption: failure,
                            live_clip: pipeline.live_encoder.take().map(LiveEncoder::finish),
                        };
                        hold_headset(false);

                        if !pause_timed_out {
                            // Resume before stop() returns so an immediate new
                            // recording cannot lose its first callback.
                            transport.pause_acknowledged.store(false, Ordering::Relaxed);
                            transport.pause_requested.store(false, Ordering::Release);
                        }
                        let _ = reply_tx.send(report);
                        if pause_timed_out {
                            return;
                        }
                    }
                    Cmd::Shutdown => {
                        pipeline.cancel_ready_signal();
                        transport.pause_requested.store(true, Ordering::Release);
                        return;
                    }
                }
            }

            command = match cmd_rx.try_recv() {
                Ok(command) => Some(command),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
        }

        let disposition = if recording {
            ChunkDisposition::Capture
        } else {
            ChunkDisposition::Discard
        };
        if !preroll.pending() {
            pipeline.drain(&mut sample_consumer, disposition);
            let overrun_samples = transport.overrun_samples.swap(0, Ordering::AcqRel);
            if recording {
                pipeline.observe_overrun(overrun_samples);
            }
        }

        if stream_error.load(Ordering::Acquire) {
            if !stream_error_logged {
                log::error!(
                    "Audio backend reported a stream error; it will be rebuilt: {}",
                    stream_error_detail(&transport)
                );
                stream_error_logged = true;
                failure.get_or_insert(CaptureInterruption::StreamError);
            }
        } else if let Some(interruption) = watchdog.tick(
            Instant::now(),
            transport.callbacks.load(Ordering::Relaxed),
            sleep_clock.slept_since_last_call(),
        ) {
            let reason = match interruption {
                CaptureInterruption::NoAudio => "the device has not delivered audio since it opened",
                CaptureInterruption::Stalled => "the device stopped delivering audio",
                CaptureInterruption::Suspended => "the system was asleep",
                CaptureInterruption::StreamError => "the backend reported an error",
            };
            log::warn!(
                "{:?} capture stream will be rebuilt ({}recording): {reason}",
                source,
                if recording { "" } else { "not " }
            );
            stream_error.store(true, Ordering::Release);
            stream_error_logged = true;
            failure.get_or_insert(interruption);
        }
        // CPAL only sets the atomic. Wake observers from the consumer.
        if stream_error_logged && !transport.failed.is_cancelled() {
            transport.failed.cancel();
        }
    }
}

/// Drives the real capture consumer with deterministic samples for the
/// cross-module actions test. Kept out of non-test builds.
#[cfg(test)]
pub(crate) fn test_capture_shared_key_sequence() -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    const FRAME_SAMPLES: usize = 480;
    let (mut producer, consumer) = RingBuffer::<f32>::new(1024);
    let transport = Arc::new(CaptureTransportState::default());
    let stream_error = Arc::new(AtomicBool::new(false));
    let (commands_tx, commands_rx) = mpsc::channel();
    let (pause_done_tx, pause_done_rx) = mpsc::channel();
    let (processed_tx, processed_rx) = mpsc::channel();
    let stream_frame_cb: StreamFrameCallback = Arc::new(move |samples| {
        processed_tx.send(samples.len()).unwrap();
    });
    let worker_transport = Arc::clone(&transport);
    let worker_error = Arc::clone(&stream_error);
    let worker = std::thread::spawn(move || {
        run_consumer(
            16_000, None, consumer, commands_rx, None,
            Arc::new(Mutex::new(Some(stream_frame_cb))),
            Arc::new(Mutex::new(None)),
            AudioCaptureSource::Microphone, Arc::new(Mutex::new(1.0)),
            NoiseCancellationControl::default(), worker_transport, worker_error, |_| {},
        );
    });
    let pause_transport = Arc::clone(&transport);
    let pause_worker = std::thread::spawn(move || {
        while pause_done_rx.try_recv().is_err() {
            if pause_transport.pause_requested.load(Ordering::Acquire) {
                pause_transport.pause_acknowledged.store(true, Ordering::Release);
            }
            std::thread::yield_now();
        }
    });
    let flush = |commands: &mpsc::Sender<Cmd>| {
        let (reply_tx, reply_rx) = mpsc::channel();
        commands.send(Cmd::Flush { keep_samples: 0, min_samples: 0, reply_tx }).unwrap();
        reply_rx.recv_timeout(Duration::from_secs(2)).unwrap()
    };
    let stop = |commands: &mpsc::Sender<Cmd>| {
        let (reply_tx, reply_rx) = mpsc::channel();
        commands.send(Cmd::Stop(reply_tx)).unwrap();
        reply_rx.recv_timeout(Duration::from_secs(2)).unwrap().samples
    };
    let push_frame = |producer: &mut rtrb::Producer<f32>, sample| {
        for _ in 0..FRAME_SAMPLES {
            producer.push(sample).unwrap();
        }
    };

    commands_tx.send(Cmd::ArmPreRoll { id: 1, fresh_stream: true }).unwrap();
    push_frame(&mut producer, 1.0);
    push_frame(&mut producer, 2.0);
    let (ready_tx, ready_rx) = mpsc::channel();
    commands_tx.send(Cmd::Start(Instant::now(), ready_tx, Some(1), None)).unwrap();
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut processed_samples = 0;
    while processed_samples < FRAME_SAMPLES * 2 {
        processed_samples += processed_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }
    let flushed = flush(&commands_tx);
    push_frame(&mut producer, 3.0);
    push_frame(&mut producer, 4.0);
    let stopped = stop(&commands_tx);

    // Warm-arm the next press so its backlog snapshot cannot include its samples.
    producer.push(9.0).unwrap();
    commands_tx.send(Cmd::ArmPreRoll { id: 2, fresh_stream: false }).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    commands_tx.send(Cmd::Start(Instant::now(), ready_tx, Some(2), None)).unwrap();
    assert!(flush(&commands_tx).is_empty());
    push_frame(&mut producer, 5.0);
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let next = stop(&commands_tx);

    commands_tx.send(Cmd::Shutdown).unwrap();
    worker.join().unwrap();
    pause_done_tx.send(()).unwrap();
    pause_worker.join().unwrap();
    (flushed, stopped, next)
}
