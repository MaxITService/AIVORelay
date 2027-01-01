use crate::managers::provider_error::parse_provider_error_value;
use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use log::{debug, info, warn};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio::time::{interval, timeout, MissedTickBehavior};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// OpenAI rejects a commit of less than 100 ms of audio (24 kHz, 16-bit, mono).
const MIN_COMMIT_AUDIO_BYTES: usize = 4_800;
pub const OPENAI_REALTIME_WHISPER_MODEL: &str = "gpt-realtime-whisper";
pub const OPENAI_LIVE_TRANSCRIBE_MODEL: &str = "gpt-live-transcribe";
pub const OPENAI_TRANSCRIBE_MODEL: &str = "gpt-transcribe";

// Server-side transcription WebSocket sessions are opened through the GA
// Realtime endpoint with transcription intent. The similarly named
// /realtime/transcription_sessions REST endpoint creates ephemeral tokens and
// rejects direct WebSocket upgrades with 403.
const OPENAI_REALTIME_TRANSCRIPTION_WS_URL: &str =
    "wss://api.openai.com/v1/realtime?intent=transcription";
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
const DEFAULT_FLATTENED_READ_TIMEOUT_SECS: u64 = 60;
const OPENAI_REALTIME_WHISPER_AUDIO_CHUNK_BYTES: usize = 48_000;
const AUDIO_QUEUE_CAPACITY: usize = 256;

pub type FinalChunkCallback = Arc<dyn Fn(String) + Send + Sync + 'static>;

#[derive(Clone, Debug)]
pub struct OpenAiRealtimeWhisperOptions {
    pub model: String,
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub keywords: Option<Vec<String>>,
    pub delay: crate::settings::OpenAiRealtimeWhisperDelay,
}

impl Default for OpenAiRealtimeWhisperOptions {
    fn default() -> Self {
        Self {
            model: OPENAI_REALTIME_WHISPER_MODEL.to_string(),
            language: None,
            prompt: None,
            keywords: None,
            delay: crate::settings::OpenAiRealtimeWhisperDelay::Low,
        }
    }
}

#[derive(Debug)]
enum ControlMessage {
    Finish,
    Cancel,
}

struct ActiveSession {
    binding_id: String,
    audio_tx: mpsc::Sender<Vec<u8>>,
    control_tx: mpsc::UnboundedSender<ControlMessage>,
    final_text: Arc<Mutex<String>>,
    join_handle: JoinHandle<Result<()>>,
}

#[derive(Clone)]
struct SessionParams {
    binding_id: String,
    api_key: String,
    options: OpenAiRealtimeWhisperOptions,
    on_final_chunk: Option<FinalChunkCallback>,
}

pub struct OpenAiRealtimeWhisperManager {
    app_handle: AppHandle,
    active_session: Mutex<super::realtime_audio::RealtimeAudio<ActiveSession>>,
    session_params: Mutex<Option<SessionParams>>,
}

impl OpenAiRealtimeWhisperManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        Ok(Self {
            app_handle: app_handle.clone(),
            active_session: Mutex::new(super::realtime_audio::RealtimeAudio::new()),
            session_params: Mutex::new(None),
        })
    }

    pub fn is_realtime_model(model: &str) -> bool {
        let model = model.trim();
        model.eq_ignore_ascii_case(OPENAI_REALTIME_WHISPER_MODEL)
            || model.eq_ignore_ascii_case(OPENAI_LIVE_TRANSCRIBE_MODEL)
    }

    pub fn restart_session(&self) -> Result<()> {
        if !self.has_active_session() {
            return Ok(());
        }

        let params = self.session_params.lock().clone();

        if let Some(p) = params {
            self.cancel();
            self.start_session(&p.binding_id, &p.api_key, p.options, p.on_final_chunk)?;
        }
        Ok(())
    }

    pub(crate) async fn transcribe_history_replay(
        &self,
        samples: &[f32],
        api_key: &str,
        options: OpenAiRealtimeWhisperOptions,
        replay: &Arc<super::history_replay::HistoryReplay>,
    ) -> Result<String> {
        if api_key.trim().is_empty() {
            return Err(anyhow!("OpenAI API key is missing"));
        }
        if !Self::is_realtime_model(&options.model) {
            return Err(anyhow!("This model is not supported by the OpenAI live-transcription adapter"));
        }
        let mut request = Self::build_realtime_ws_url()
            .into_client_request()
            .map_err(|e| anyhow!("Failed to create OpenAI Realtime Whisper request: {}", e))?;
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", api_key.trim())
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI auth header: {}", e))?,
        );
        request.headers_mut().insert(
            "OpenAI-Safety-Identifier",
            "aivorelay-remote-stt"
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI safety identifier header: {}", e))?,
        );

        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(request),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to OpenAI Realtime Whisper"))?
        .map_err(|e| anyhow!("Failed to connect to OpenAI Realtime Whisper: {}", e))?;
        let (write, mut read) = stream.split();
        let mut write = super::history_replay::ReplaySink::new(write, replay, 24_000);

        write
            .send(Message::Text(
                Self::build_session_update_payload(&options)
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to send OpenAI transcription session update: {}", e))?;

        let (audio_tx, audio_rx) = mpsc::channel(1);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let final_text = Arc::new(Mutex::new(String::new()));
        let drive = Self::run_session_loop(
            &mut write, &mut read, audio_rx, control_rx, Arc::clone(&final_text),
            self.app_handle.clone(), super::history_replay::HISTORY_REPLAY_BINDING.to_string(),
            None, Self::live_commit_interval_ms_for_delay(options.delay), Some(Arc::new(|_| {})), None, api_key,
        );
        replay.run_audio(
            samples, audio_tx, resample_16khz_f32_to_24khz_pcm16,
            || control_tx.send(ControlMessage::Finish).map_err(|_| anyhow!("OpenAI Live session closed")),
            drive, final_text, crate::actions::OPENAI_REALTIME_WHISPER_LIVE_FINALIZE_TIMEOUT_MS,
        ).await
    }

    pub fn start_session(
        &self,
        binding_id: &str,
        api_key: &str,
        options: OpenAiRealtimeWhisperOptions,
        on_final_chunk: Option<FinalChunkCallback>,
    ) -> Result<()> {
        if api_key.trim().is_empty() {
            return Err(anyhow!("OpenAI API key is missing"));
        }
        if !Self::is_realtime_model(&options.model) {
            return Err(anyhow!(
                "{} is not supported by the OpenAI live-transcription adapter",
                options.model
            ));
        }

        let mut active_session_guard = self.active_session.lock();
        if active_session_guard.active.is_some() {
            return Err(anyhow!(
                "OpenAI Realtime Whisper session is already active for this profile"
            ));
        }

        {
            let mut params_guard = self.session_params.lock();
            *params_guard = Some(SessionParams {
                binding_id: binding_id.to_string(),
                api_key: api_key.to_string(),
                options: options.clone(),
                on_final_chunk: on_final_chunk.clone(),
            });
        }

        let (audio_tx, audio_rx) = mpsc::channel::<Vec<u8>>(AUDIO_QUEUE_CAPACITY);
        let (control_tx, control_rx) = mpsc::unbounded_channel::<ControlMessage>();
        let final_text = Arc::new(Mutex::new(String::new()));
        let final_text_for_task = Arc::clone(&final_text);
        let app_handle_for_task = self.app_handle.clone();
        let binding_id_for_task = binding_id.to_string();
        let live_sound_session_id = (binding_id
            == crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
            .then(crate::managers::live_sound_transcription::current_session_id);
        let end_word = crate::spoken_end_word::observer(Some(binding_id)).map(|observer| {
            observer.with_commit_interval(Duration::from_millis(
                Self::live_commit_interval_ms_for_delay(options.delay),
            ))
        });
        let api_key_for_task = api_key.trim().to_string();
        let session_audio_tx = audio_tx.clone();

        let join_handle = tauri::async_runtime::spawn(async move {
            let session_result: Result<()> = async {
                let mut request = Self::build_realtime_ws_url()
                    .into_client_request()
                    .map_err(|e| {
                        anyhow!("Failed to create OpenAI Realtime Whisper request: {}", e)
                    })?;
                request.headers_mut().insert(
                    "Authorization",
                    format!("Bearer {}", api_key_for_task)
                        .parse()
                        .map_err(|e| anyhow!("Invalid OpenAI auth header: {}", e))?,
                );
                request.headers_mut().insert(
                    "OpenAI-Safety-Identifier",
                    "aivorelay-remote-stt"
                        .parse()
                        .map_err(|e| anyhow!("Invalid OpenAI safety identifier header: {}", e))?,
                );

                let (stream, _) = timeout(
                    Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
                    connect_async(request),
                )
                .await
                .map_err(|_| anyhow!("Timed out while connecting to OpenAI Realtime Whisper"))?
                .map_err(|e| anyhow!("Failed to connect to OpenAI Realtime Whisper: {}", e))?;

                let (mut write, mut read) = stream.split();
                write
                    .send(Message::Text(
                        Self::build_session_update_payload(&options)
                            .to_string()
                            .into(),
                    ))
                    .await
                    .map_err(|e| {
                        anyhow!("Failed to send OpenAI transcription session update: {}", e)
                    })?;

                Self::run_session_loop(
                    &mut write,
                    &mut read,
                    audio_rx,
                    control_rx,
                    final_text_for_task,
                    app_handle_for_task.clone(),
                    binding_id_for_task.clone(),
                    live_sound_session_id,
                    Self::live_commit_interval_ms_for_delay(options.delay),
                    on_final_chunk,
                    end_word,
                    &api_key_for_task,
                )
                .await
            }
            .await;

            if let Err(err) = &session_result {
                let err_str = err.to_string();
                warn!(
                    "OpenAI Realtime Whisper session runtime error (binding='{}'): {}",
                    binding_id_for_task, err_str
                );
                let callback_is_current = live_sound_session_id
                    .map(crate::managers::live_sound_transcription::is_session_current)
                    .unwrap_or(true);
                if callback_is_current {
                    let _ = app_handle_for_task.emit("remote-stt-error", err_str.clone());
                    if live_sound_session_id.is_none() {
                        crate::plus_overlay_state::handle_transcription_error(
                            &app_handle_for_task,
                            &err_str,
                        );
                    }
                }

                if crate::managers::preview_output_mode::is_active_for_binding(&binding_id_for_task)
                {
                    crate::managers::preview_output_mode::set_error(
                        &app_handle_for_task,
                        Some(err_str.clone()),
                    );
                }
                if let Some(session_id) = live_sound_session_id {
                    if crate::managers::live_sound_transcription::is_session_current(session_id) {
                        crate::managers::live_sound_transcription::set_recording_if_session_matches(
                            &app_handle_for_task,
                            session_id,
                            false,
                        );
                        crate::managers::live_sound_transcription::set_error_if_session_matches(
                            &app_handle_for_task,
                            session_id,
                            Some(err_str.clone()),
                        );
                        crate::managers::live_sound_audio::stop(&app_handle_for_task);
                    }
                }
            }

            session_result
        });

        let active = ActiveSession {
            binding_id: binding_id.to_string(),
            audio_tx,
            control_tx,
            final_text,
            join_handle,
        };
        active_session_guard.publish(active, &session_audio_tx);
        drop(active_session_guard);

        if binding_id != crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            let preserve_existing_preview =
                crate::managers::preview_output_mode::is_active_for_binding(binding_id);
            crate::overlay::begin_soniox_live_preview_session();
            if !preserve_existing_preview {
                crate::overlay::reset_soniox_live_preview(&self.app_handle);
            }
            crate::overlay::show_soniox_live_preview_window(&self.app_handle);
        }

        info!(
            "Started OpenAI Realtime Whisper session for binding '{}'",
            binding_id
        );
        Ok(())
    }

    pub fn session_text(&self) -> Option<String> {
        self.active_session.lock().active.as_ref().map(|session| session.final_text.lock().clone())
    }

    pub fn has_active_session(&self) -> bool {
        self.active_session.lock().active.is_some()
    }

    pub async fn transcribe_flattened(
        &self,
        audio_samples: &[f32],
        api_key: &str,
        options: OpenAiRealtimeWhisperOptions,
    ) -> Result<String> {
        if api_key.trim().is_empty() {
            return Err(anyhow!("OpenAI API key is missing"));
        }
        if !Self::is_realtime_model(&options.model) {
            return Err(anyhow!(
                "{} is not supported by the OpenAI live-transcription adapter",
                options.model
            ));
        }

        let pcm_bytes = resample_16khz_f32_to_24khz_pcm16(audio_samples);
        let mut request = Self::build_realtime_ws_url()
            .into_client_request()
            .map_err(|e| anyhow!("Failed to create OpenAI Realtime Whisper request: {}", e))?;
        request.headers_mut().insert(
            "Authorization",
            format!("Bearer {}", api_key.trim())
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI auth header: {}", e))?,
        );
        request.headers_mut().insert(
            "OpenAI-Safety-Identifier",
            "aivorelay-remote-stt"
                .parse()
                .map_err(|e| anyhow!("Invalid OpenAI safety identifier header: {}", e))?,
        );

        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            connect_async(request),
        )
        .await
        .map_err(|_| anyhow!("Timed out while connecting to OpenAI Realtime Whisper"))?
        .map_err(|e| anyhow!("Failed to connect to OpenAI Realtime Whisper: {}", e))?;
        let (mut write, mut read) = stream.split();

        write
            .send(Message::Text(
                Self::build_session_update_payload(&options)
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to send OpenAI transcription session update: {}", e))?;

        for chunk in pcm_bytes.chunks(OPENAI_REALTIME_WHISPER_AUDIO_CHUNK_BYTES) {
            let append = json!({
                "type": "input_audio_buffer.append",
                "audio": BASE64_STANDARD.encode(chunk),
            });
            write
                .send(Message::Text(append.to_string().into()))
                .await
                .map_err(|e| {
                    anyhow!("Failed to send OpenAI Realtime Whisper audio chunk: {}", e)
                })?;
        }

        write
            .send(Message::Text(
                json!({ "type": "input_audio_buffer.commit" })
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to commit OpenAI transcription audio buffer: {}", e))?;
        write
            .flush()
            .await
            .map_err(|e| anyhow!("Failed to flush OpenAI transcription stream: {}", e))?;

        let text = Self::read_flattened(&mut read, api_key).await?;
        let _ = write.close().await;
        Ok(text)
    }

    async fn read_flattened<R>(read: &mut R, api_key: &str) -> Result<String>
    where
        R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        let mut deltas = String::new();

        loop {
            let frame = timeout(
                Duration::from_secs(DEFAULT_FLATTENED_READ_TIMEOUT_SECS),
                read.next(),
            )
            .await
            .map_err(|_| anyhow!("OpenAI Realtime Whisper WebSocket read timed out"))?;
            let frame = match frame {
                None | Some(Ok(Message::Close(_))) => {
                    return Err(anyhow!("OpenAI Realtime Whisper WebSocket closed before transcription completed"));
                }
                Some(frame) => frame.map_err(|e| anyhow!("OpenAI Realtime Whisper WebSocket read failed: {}", e))?,
            };
            let Message::Text(text) = frame else {
                continue;
            };
            let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                let preview: String = text.chars().take(200).collect();
                anyhow!(
                    "Invalid OpenAI Realtime Whisper payload: {} (body: {})",
                    e,
                    preview
                )
            })?;
            let msg_type = payload
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            if matches!(msg_type, "error" | "conversation.item.input_audio_transcription.failed") {
                let message = parse_provider_error_value(
                    &payload,
                    "OpenAI Realtime Whisper returned an error",
                    Some(api_key),
                );
                return Err(anyhow!(message));
            }

            match msg_type {
                "conversation.item.input_audio_transcription.delta" => {
                    if let Some(delta) = payload.get("delta").and_then(|v| v.as_str()) {
                        deltas.push_str(delta);
                    }
                }
                "conversation.item.input_audio_transcription.completed" => {
                    // This request sends one commit. Only its completion confirms the deltas.
                    let transcript = payload
                        .get("transcript")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| deltas.trim());
                    return Ok(transcript.to_string());
                }
                _ => {}
            }
        }
    }

    fn build_session_update_payload(options: &OpenAiRealtimeWhisperOptions) -> Value {
        let model = options.model.trim();
        let mut transcription = json!({ "model": model });

        // OpenAI documents `delay` only for gpt-realtime-whisper. The local
        // commit interval still uses this setting for gpt-live-transcribe,
        // but that model must not receive the unsupported session field.
        if model.eq_ignore_ascii_case(OPENAI_REALTIME_WHISPER_MODEL) {
            transcription["delay"] = json!(options.delay.as_str());
        }

        if let Some(language) = Self::normalize_language(options.language.clone()) {
            if model.eq_ignore_ascii_case(OPENAI_LIVE_TRANSCRIBE_MODEL) {
                transcription["languages"] = json!([language]);
            } else {
                transcription["language"] = json!(language);
            }
        }

        if model.eq_ignore_ascii_case(OPENAI_LIVE_TRANSCRIBE_MODEL) {
            if let Some(prompt) = options.prompt.as_deref().map(str::trim) {
                if !prompt.is_empty() {
                    transcription["prompt"] = json!(prompt);
                }
            }
            if let Some(keywords) = options.keywords.as_ref().filter(|items| !items.is_empty()) {
                transcription["keywords"] = json!(keywords);
            }
        }

        json!({
            "type": "session.update",
            "session": {
                "type": "transcription",
                "audio": {
                    "input": {
                        "format": {
                            "type": "audio/pcm",
                            "rate": 24000
                        },
                        "transcription": transcription,
                        "turn_detection": Value::Null
                    }
                }
            }
        })
    }

    fn build_realtime_ws_url() -> String {
        OPENAI_REALTIME_TRANSCRIPTION_WS_URL.to_string()
    }

    fn live_commit_interval_ms_for_delay(
        delay: crate::settings::OpenAiRealtimeWhisperDelay,
    ) -> u64 {
        match delay {
            crate::settings::OpenAiRealtimeWhisperDelay::Minimal => 1_500,
            crate::settings::OpenAiRealtimeWhisperDelay::Low => 3_000,
            crate::settings::OpenAiRealtimeWhisperDelay::Medium => 5_000,
            crate::settings::OpenAiRealtimeWhisperDelay::High => 7_000,
            crate::settings::OpenAiRealtimeWhisperDelay::XHigh => 10_000,
        }
    }

    async fn commit_input_audio_buffer<S>(write: &mut S) -> Result<()>
    where
        S: Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    {
        write
            .send(Message::Text(
                json!({ "type": "input_audio_buffer.commit" })
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| anyhow!("Failed to commit OpenAI transcription audio buffer: {}", e))?;
        write
            .flush()
            .await
            .map_err(|e| anyhow!("Failed to flush OpenAI transcription stream: {}", e))?;
        Ok(())
    }

    fn normalize_language(language: Option<String>) -> Option<String> {
        let mut lang = language.unwrap_or_default().trim().to_string();
        if lang.is_empty() || lang.eq_ignore_ascii_case("auto") {
            return None;
        }

        if lang.eq_ignore_ascii_case("os_input") {
            lang = crate::input_source::get_language_from_input_source()?;
        }

        if lang == "zh-Hans" || lang == "zh-Hant" {
            return Some("zh".to_string());
        }

        Some(lang)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_session_loop<S, R>(
        write: &mut S,
        read: &mut R,
        mut audio_rx: mpsc::Receiver<Vec<u8>>,
        mut control_rx: mpsc::UnboundedReceiver<ControlMessage>,
        final_text: Arc<Mutex<String>>,
        app_handle: AppHandle,
        binding_id: String,
        live_sound_session_id: Option<u64>,
        live_commit_interval_ms: u64,
        on_final_chunk: Option<FinalChunkCallback>,
        end_word: Option<crate::spoken_end_word::Observer>,
        api_key: &str,
    ) -> Result<()>
    where
        S: Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
        R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        let mut finish_requested = false;
        let mut audio_input_closed = false;
        let mut uncommitted_audio_bytes = 0usize;
        let mut pending_commits = 0usize;
        let mut completed_item_ids: HashSet<String> = HashSet::new();
        let mut interim_text = String::new();
        let mut live_commit_tick = interval(Duration::from_millis(live_commit_interval_ms));
        live_commit_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            if finish_requested && audio_input_closed {
                if uncommitted_audio_bytes > 0 {
                    if uncommitted_audio_bytes < MIN_COMMIT_AUDIO_BYTES {
                        // Silence brings the last words up to the accepted length.
                        let silence = vec![0u8; MIN_COMMIT_AUDIO_BYTES - uncommitted_audio_bytes];
                        let append = json!({
                            "type": "input_audio_buffer.append",
                            "audio": BASE64_STANDARD.encode(silence),
                        });
                        write.send(Message::Text(append.to_string().into())).await
                            .map_err(|e| anyhow!("Failed to send audio chunk to OpenAI Realtime Whisper: {}", e))?;
                    }
                    Self::commit_input_audio_buffer(write).await?;
                    uncommitted_audio_bytes = 0;
                    pending_commits += 1;
                } else if pending_commits == 0 {
                    break;
                }
            }

            tokio::select! {
                Some(control) = control_rx.recv() => {
                    match control {
                        ControlMessage::Finish => {
                            finish_requested = true;
                        }
                        ControlMessage::Cancel => {
                            let _ = write.close().await;
                            return Ok(());
                        }
                    }
                }
                audio_chunk = audio_rx.recv(), if !audio_input_closed => {
                    let Some(audio_chunk) = audio_chunk else {
                        audio_input_closed = true;
                        continue;
                    };
                    if !audio_chunk.is_empty() {
                        let audio_chunk_len = audio_chunk.len();
                        let append = json!({
                            "type": "input_audio_buffer.append",
                            "audio": BASE64_STANDARD.encode(audio_chunk),
                        });
                        write.send(Message::Text(append.to_string().into())).await
                            .map_err(|e| anyhow!("Failed to send audio chunk to OpenAI Realtime Whisper: {}", e))?;
                        uncommitted_audio_bytes = uncommitted_audio_bytes.saturating_add(audio_chunk_len);
                    }
                }
                _ = live_commit_tick.tick(), if !finish_requested => {
                    if uncommitted_audio_bytes >= MIN_COMMIT_AUDIO_BYTES {
                        Self::commit_input_audio_buffer(write).await?;
                        uncommitted_audio_bytes = 0;
                        pending_commits += 1;
                    }
                }
                frame = read.next() => {
                    // Normal completion exits the loop once every commit has a result.
                    // Earlier completed items say nothing about the remaining audio.
                    let frame = match frame {
                        None | Some(Ok(Message::Close(_))) => {
                            return Err(anyhow!("OpenAI Realtime Whisper WebSocket closed before transcription completed"));
                        }
                        Some(frame) => frame.map_err(|e| anyhow!("OpenAI Realtime Whisper WebSocket read failed: {}", e))?,
                    };

                    let Message::Text(text) = frame else {
                        continue;
                    };
                    let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                        let preview: String = text.chars().take(200).collect();
                        anyhow!(
                            "Invalid OpenAI Realtime Whisper payload: {} (body: {})",
                            e,
                            preview
                        )
                    })?;
                    let msg_type = payload
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();

                    if msg_type == "error" {
                        let message = parse_provider_error_value(
                            &payload,
                            "OpenAI Realtime Whisper returned an error",
                            Some(api_key),
                        );
                        return Err(anyhow!(message));
                    }

                    match msg_type {
                        "session.updated" => {}
                        "input_audio_buffer.committed" => {}
                        "conversation.item.input_audio_transcription.delta" => {
                            let delta = payload
                                .get("delta")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();
                            if delta.is_empty() {
                                continue;
                            }

                            interim_text.push_str(delta);
                            if let Some(end_word) = &end_word {
                                end_word.observe("", &interim_text);
                            }
                            let mut preview_interim = interim_text.clone();
                            if on_final_chunk.is_none() {
                                preview_interim = crate::text_replacement_decapitalize::preview_decapitalize_next_chunk_realtime(&preview_interim);
                            }

                            if let Some(session_id) = live_sound_session_id {
                                crate::managers::live_sound_transcription::set_interim_result_if_session_matches(
                                    &app_handle,
                                    session_id,
                                    preview_interim,
                                    Vec::new(),
                                );
                            } else if binding_id != super::history_replay::HISTORY_REPLAY_BINDING {
                                let preview_final_text = crate::overlay::get_soniox_live_preview_state().final_text;
                                crate::overlay::emit_soniox_live_preview_update(
                                    &app_handle,
                                    &preview_final_text,
                                    &preview_interim,
                                );
                            }
                        }
                        "conversation.item.input_audio_transcription.completed" => {
                            let item_id = payload
                                .get("item_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            if !item_id.is_empty() && !completed_item_ids.insert(item_id) {
                                continue;
                            }
                            pending_commits = pending_commits.saturating_sub(1);

                            let mut transcript = payload
                                .get("transcript")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .trim()
                                .to_string();
                            interim_text.clear();
                            if let Some(end_word) = &end_word {
                                end_word.observe(&format!("{} ", transcript), "");
                            }
                            if transcript.is_empty() {
                                if finish_requested && audio_input_closed && pending_commits == 0 && uncommitted_audio_bytes == 0 {
                                    break;
                                }
                                continue;
                            }
                            if on_final_chunk.is_none() {
                                transcript = crate::text_replacement_decapitalize::maybe_decapitalize_next_chunk_realtime(&transcript);
                            }

                            {
                                let mut guard = final_text.lock();
                                if !guard.is_empty() {
                                    guard.push(' ');
                                }
                                guard.push_str(&transcript);
                            }

                            if let Some(cb) = &on_final_chunk {
                                cb(format!("{} ", transcript));
                            }

                            if let Some(session_id) = live_sound_session_id {
                                crate::managers::live_sound_transcription::append_final_result_if_session_matches(
                                    &app_handle,
                                    session_id,
                                    &transcript,
                                    Vec::new(),
                                    true,
                                );
                                crate::managers::live_sound_transcription::set_interim_result_if_session_matches(
                                    &app_handle,
                                    session_id,
                                    String::new(),
                                    Vec::new(),
                                );
                            } else if binding_id != super::history_replay::HISTORY_REPLAY_BINDING {
                                let preview_final_text = crate::overlay::get_soniox_live_preview_state().final_text;
                                let next_preview_final = if preview_final_text.trim().is_empty() {
                                    transcript.clone()
                                } else {
                                    format!("{} {}", preview_final_text.trim_end(), transcript)
                                };
                                crate::overlay::emit_soniox_live_preview_update(
                                    &app_handle,
                                    &next_preview_final,
                                    "",
                                );
                            }

                            if finish_requested && audio_input_closed && pending_commits == 0 && uncommitted_audio_bytes == 0 {
                                break;
                            }
                        }
                        "conversation.item.input_audio_transcription.failed" => {
                            pending_commits = pending_commits.saturating_sub(1);
                            let message = parse_provider_error_value(
                                &payload,
                                "OpenAI Realtime Whisper transcription failed",
                                Some(api_key),
                            );
                            if binding_id != super::history_replay::HISTORY_REPLAY_BINDING
                                && finish_requested && audio_input_closed && pending_commits == 0
                            {
                                let partial = final_text.lock().trim().to_string();
                                if !partial.is_empty() {
                                    warn!(
                                        "OpenAI Realtime Whisper transcription item failed after partial output (binding='{}'): {}",
                                        binding_id, message
                                    );
                                    break;
                                }
                            }
                            return Err(anyhow!(message));
                        }
                        _ => {
                            debug!("Ignoring OpenAI Realtime Whisper event '{}'", msg_type);
                        }
                    }
                }
            }
        }

        let _ = write.close().await;
        Ok(())
    }

    pub fn push_audio_frame(&self, frame_16khz_mono: Vec<f32>) {
        let bytes = resample_16khz_f32_to_24khz_pcm16(&frame_16khz_mono);
        if let Err(e) = self.active_session.lock().push(bytes, AUDIO_QUEUE_CAPACITY, |session| &session.audio_tx) {
            match e {
                mpsc::error::TrySendError::Full(_) => {
                    debug!("OpenAI Realtime Whisper audio queue is full; dropping one audio chunk");
                }
                mpsc::error::TrySendError::Closed(_) => {}
            }
        }
    }

    pub async fn finish_session(&self, timeout_ms: u32) -> Result<String> {
        let hide_preview = |binding_id: Option<&str>| {
            if binding_id == Some(crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID) {
                return;
            }
            if crate::managers::preview_output_mode::is_active() {
                return;
            }
            crate::overlay::end_soniox_live_preview_session();
            crate::overlay::hide_soniox_live_preview_window(&self.app_handle);
        };

        let session = self
            .active_session
            .lock()
            .take_to_finish(|session| session.join_handle.inner().abort_handle());

        let Some((session, finish_id)) = session else {
            hide_preview(None);
            return Ok(String::new());
        };
        let ActiveSession {
            binding_id,
            audio_tx,
            control_tx,
            final_text,
            mut join_handle,
            ..
        } = session;
        let read_final_text = || -> String { final_text.lock().trim().to_string() };

        let _ = control_tx.send(ControlMessage::Finish);
        drop(audio_tx);

        let wait_ms = timeout_ms.clamp(100, 20000) as u64;
        let join_result = timeout(Duration::from_millis(wait_ms), &mut join_handle).await;

        if !self.active_session.lock().end_finish(finish_id) {
            // Cancelled while finishing. The preview may already belong to a new recording.
            return Ok(read_final_text());
        }

        match join_result {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(e))) => {
                let partial = read_final_text();
                if !partial.is_empty() {
                    warn!(
                        "OpenAI Realtime Whisper session ended with error after partial output (binding='{}'): {}",
                        binding_id, e
                    );
                    hide_preview(Some(&binding_id));
                    return Ok(partial);
                }
                hide_preview(Some(&binding_id));
                return Err(e);
            }
            Ok(Err(e)) => {
                let partial = read_final_text();
                if !partial.is_empty() {
                    warn!(
                        "OpenAI Realtime Whisper session join failed after partial output (binding='{}'): {}",
                        binding_id, e
                    );
                    hide_preview(Some(&binding_id));
                    return Ok(partial);
                }
                hide_preview(Some(&binding_id));
                return Err(anyhow!(
                    "OpenAI Realtime Whisper session join failed: {}",
                    e
                ));
            }
            Err(_) => {
                join_handle.abort();
                let partial = read_final_text();
                if !partial.is_empty() {
                    warn!(
                        "OpenAI Realtime Whisper session timed out after partial output (binding='{}', wait={}ms)",
                        binding_id, wait_ms
                    );
                    hide_preview(Some(&binding_id));
                    return Ok(partial);
                }
                hide_preview(Some(&binding_id));
                return Err(anyhow!(
                    "Timed out while waiting for OpenAI Realtime Whisper completion"
                ));
            }
        }

        let text = read_final_text();
        info!(
            "Completed OpenAI Realtime Whisper session for binding '{}', output_len={}",
            binding_id,
            text.len()
        );
        hide_preview(Some(&binding_id));
        Ok(text)
    }

    pub fn cancel(&self) {
        let hide_preview_if_needed = |binding_id: Option<&str>| {
            if binding_id == Some(crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID) {
                return;
            }
            if !crate::managers::preview_output_mode::is_active() {
                crate::overlay::end_soniox_live_preview_session();
                crate::overlay::hide_soniox_live_preview_window(&self.app_handle);
            }
        };

        let active = {
            let mut audio = self.active_session.lock();
            audio.cancel_finishing();
            audio.take()
        };

        let cancelled_binding_id = active.as_ref().map(|session| session.binding_id.clone());

        if let Some(session) = active {
            let _ = session.control_tx.send(ControlMessage::Cancel);
            session.join_handle.abort();
            warn!(
                "Cancelled active OpenAI Realtime Whisper session for binding '{}'",
                session.binding_id
            );
        }
        hide_preview_if_needed(cancelled_binding_id.as_deref());
    }
}

fn resample_16khz_f32_to_24khz_pcm16(samples: &[f32]) -> Vec<u8> {
    if samples.is_empty() {
        return Vec::new();
    }

    let output_len = ((samples.len() as f64) * 24_000.0 / 16_000.0).round() as usize;
    let mut out = Vec::with_capacity(output_len * 2);

    for i in 0..output_len {
        let src_pos = (i as f64) * 16_000.0 / 24_000.0;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = samples.get(idx).copied().unwrap_or(0.0);
        let s1 = samples.get(idx + 1).copied().unwrap_or(s0);
        let sample = s0 + (s1 - s0) * frac;
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_update_uses_transcription_contract() {
        let payload = OpenAiRealtimeWhisperManager::build_session_update_payload(
            &OpenAiRealtimeWhisperOptions {
                model: OPENAI_REALTIME_WHISPER_MODEL.to_string(),
                language: Some("en".to_string()),
                prompt: Some("Ignored for the legacy model.".to_string()),
                keywords: Some(vec!["Ignored".to_string()]),
                delay: crate::settings::OpenAiRealtimeWhisperDelay::Medium,
            },
        );

        assert_eq!(payload["type"], "session.update");
        assert_eq!(payload["session"]["type"], "transcription");
        assert_eq!(
            payload["session"]["audio"]["input"]["format"]["type"],
            "audio/pcm"
        );
        assert_eq!(
            payload["session"]["audio"]["input"]["format"]["rate"],
            24000
        );
        assert_eq!(
            payload["session"]["audio"]["input"]["transcription"]["model"],
            OPENAI_REALTIME_WHISPER_MODEL
        );
        assert_eq!(
            payload["session"]["audio"]["input"]["transcription"]["delay"],
            "medium"
        );
        assert_eq!(
            payload["session"]["audio"]["input"]["transcription"]["language"],
            "en"
        );
        assert!(payload["session"]["audio"]["input"]["transcription"]
            .get("languages")
            .is_none());
        assert!(payload["session"]["audio"]["input"]["transcription"]
            .get("prompt")
            .is_none());
        assert!(payload["session"]["audio"]["input"]["turn_detection"].is_null());
        assert!(payload.get("response").is_none());
    }

    #[test]
    fn live_transcribe_session_uses_plural_languages_and_prompt() {
        let payload = OpenAiRealtimeWhisperManager::build_session_update_payload(
            &OpenAiRealtimeWhisperOptions {
                model: OPENAI_LIVE_TRANSCRIBE_MODEL.to_string(),
                language: Some("fr".to_string()),
                prompt: Some("A bilingual customer-support call.".to_string()),
                keywords: Some(vec!["AC-42".to_string(), "premium plan".to_string()]),
                delay: crate::settings::OpenAiRealtimeWhisperDelay::Low,
            },
        );
        let transcription = &payload["session"]["audio"]["input"]["transcription"];

        assert_eq!(transcription["model"], OPENAI_LIVE_TRANSCRIBE_MODEL);
        assert_eq!(transcription["languages"], json!(["fr"]));
        assert_eq!(
            transcription["prompt"],
            "A bilingual customer-support call."
        );
        assert_eq!(transcription["keywords"], json!(["AC-42", "premium plan"]));
        assert!(transcription.get("language").is_none());
        assert!(transcription.get("delay").is_none());
    }

    #[test]
    fn websocket_url_uses_transcription_intent_not_model_query() {
        let url = OpenAiRealtimeWhisperManager::build_realtime_ws_url();

        assert!(url.contains("/v1/realtime"));
        assert!(url.contains("intent=transcription"));
        assert!(!url.contains("/v1/realtime/transcription_sessions"));
        assert!(!url.contains("model="));
        assert!(!url.contains("model=gpt-realtime-2"));
    }

    #[test]
    fn live_commit_interval_tracks_delay_setting() {
        assert_eq!(
            OpenAiRealtimeWhisperManager::live_commit_interval_ms_for_delay(
                crate::settings::OpenAiRealtimeWhisperDelay::Minimal
            ),
            1_500
        );
        assert_eq!(
            OpenAiRealtimeWhisperManager::live_commit_interval_ms_for_delay(
                crate::settings::OpenAiRealtimeWhisperDelay::Low
            ),
            3_000
        );
        assert_eq!(
            OpenAiRealtimeWhisperManager::live_commit_interval_ms_for_delay(
                crate::settings::OpenAiRealtimeWhisperDelay::XHigh
            ),
            10_000
        );
    }

    #[test]
    fn model_match_is_exact() {
        assert!(OpenAiRealtimeWhisperManager::is_realtime_model(
            "gpt-realtime-whisper"
        ));
        assert!(!OpenAiRealtimeWhisperManager::is_realtime_model(
            "gpt-realtime-2"
        ));
    }

    #[tokio::test]
    async fn flattened_transcription_requires_a_successful_completion() {
        let delta = json!({
            "type": "conversation.item.input_audio_transcription.delta", "delta": "partial",
        });
        let failed = json!({
            "type": "conversation.item.input_audio_transcription.failed",
            "error": { "message": "invalid audio" },
        });
        let completed = json!({
            "type": "conversation.item.input_audio_transcription.completed", "transcript": "final",
        });
        let read = |events: Vec<Value>| futures::stream::iter(events.into_iter()
            .map(|event| Ok(Message::Text(event.to_string().into()))));
        let error = OpenAiRealtimeWhisperManager::read_flattened(&mut read(vec![delta.clone(), failed]), "")
            .await.unwrap_err();
        assert!(error.to_string().contains("invalid audio"));
        assert!(OpenAiRealtimeWhisperManager::read_flattened(&mut read(vec![delta.clone()]), "").await.is_err());
        assert_eq!(OpenAiRealtimeWhisperManager::read_flattened(&mut read(vec![delta, completed]), "").await.unwrap(), "final");
    }

    async fn interrupted_replay(last_event: Option<Message>) {
        use tokio_tungstenite::tungstenite::Error;
        let (sent_tx, mut sent) = futures::channel::mpsc::unbounded::<Message>();
        let mut write = Box::pin(sent_tx.sink_map_err(|_| Error::ConnectionClosed));
        let (events, mut read) = futures::channel::mpsc::unbounded::<Result<Message, Error>>();
        let (audio_tx, audio_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let text = Arc::new(Mutex::new(String::new()));
        let session = OpenAiRealtimeWhisperManager::run_session_loop(
            &mut write, &mut read, audio_rx, control_rx, Arc::clone(&text),
            crate::test_app_handle().clone(),
            crate::managers::history_replay::HISTORY_REPLAY_BINDING.to_string(),
            None, 10, Some(Arc::new(|_| {})), None, "",
        );
        let peer = async move {
            let mut commits = sent.by_ref().filter(|message| futures::future::ready(
                matches!(message, Message::Text(s) if s.contains("input_audio_buffer.commit"))
            ));
            audio_tx.send(vec![1; MIN_COMMIT_AUDIO_BYTES]).await.unwrap();
            commits.next().await.unwrap();
            audio_tx.send(vec![1; MIN_COMMIT_AUDIO_BYTES]).await.unwrap();
            control_tx.send(ControlMessage::Finish).unwrap();
            drop(audio_tx);
            commits.next().await.unwrap();
            let completed = json!({
                "type": "conversation.item.input_audio_transcription.completed",
                "item_id": "first", "transcript": "first words",
            });
            events.unbounded_send(Ok(Message::Text(completed.to_string().into()))).unwrap();
            if let Some(event) = last_event {
                events.unbounded_send(Ok(event)).unwrap();
            }
            drop(events);
        };
        let result = timeout(Duration::from_secs(5), async { tokio::join!(session, peer).0 }).await.unwrap();
        assert_eq!(&*text.lock(), "first words");
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn a_completed_item_does_not_make_an_interrupted_replay_complete() {
        interrupted_replay(None).await;
        interrupted_replay(Some(Message::Close(None))).await;
        let failed = json!({
            "type": "conversation.item.input_audio_transcription.failed",
            "item_id": "last", "error": { "message": "failed" },
        });
        interrupted_replay(Some(Message::Text(failed.to_string().into()))).await;
    }

    #[tokio::test]
    async fn audio_shorter_than_the_server_minimum_is_not_committed_alone() {
        use tokio_tungstenite::tungstenite::Error;
        let (sent_tx, mut sent) = futures::channel::mpsc::unbounded::<Message>();
        let mut write = Box::pin(sent_tx.sink_map_err(|_| Error::ConnectionClosed));
        let (events, mut read) = futures::channel::mpsc::unbounded::<Result<Message, Error>>();
        let (audio_tx, audio_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let session = OpenAiRealtimeWhisperManager::run_session_loop(
            &mut write, &mut read, audio_rx, control_rx, Arc::new(Mutex::new(String::new())),
            crate::test_app_handle().clone(),
            crate::managers::history_replay::HISTORY_REPLAY_BINDING.to_string(),
            None, 10, Some(Arc::new(|_| {})), None, "",
        );
        let client = async move {
            audio_tx.send(vec![1; 100]).await.unwrap();
            // Several commit ticks pass while only about 2 ms of audio is buffered.
            tokio::time::sleep(Duration::from_millis(100)).await;
            control_tx.send(ControlMessage::Finish).unwrap();
            drop(audio_tx);
            let mut commits = Vec::new();
            let mut buffered = 0;
            while commits.is_empty() {
                let Some(Message::Text(text)) = sent.next().await else { continue };
                let payload: Value = serde_json::from_str(&text).unwrap();
                if payload["type"] == "input_audio_buffer.commit" {
                    commits.push(buffered);
                } else {
                    buffered += BASE64_STANDARD.decode(payload["audio"].as_str().unwrap()).unwrap().len();
                }
            }
            let completed = json!({
                "type": "conversation.item.input_audio_transcription.completed",
                "item_id": "item", "transcript": "",
            });
            events.unbounded_send(Ok(Message::Text(completed.to_string().into()))).unwrap();
            // Keep the socket open until the loop has read the event.
            tokio::time::sleep(Duration::from_millis(50)).await;
            commits
        };
        let (result, commits) = tokio::join!(session, client);
        result.unwrap();
        // 100 ms of 24 kHz 16-bit mono audio.
        assert_eq!(commits, [MIN_COMMIT_AUDIO_BYTES]);
    }
}
