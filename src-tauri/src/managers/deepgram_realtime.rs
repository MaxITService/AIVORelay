use crate::file_transcription_diarization::RawSpeakerBlock;
use anyhow::{anyhow, Result};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use log::{debug, info, warn};
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;
use tokio::time::{timeout, MissedTickBehavior};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{connect_async, tungstenite::Message};

const DEEPGRAM_WS_BASE_URL: &str = "wss://api.deepgram.com/v1/listen";
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
const AUDIO_QUEUE_CAPACITY: usize = 256;
const DEFAULT_KEEPALIVE_INTERVAL_SECONDS: u32 = 5;
const MIN_KEEPALIVE_INTERVAL_SECONDS: u32 = 3;
const MAX_KEEPALIVE_INTERVAL_SECONDS: u32 = 5;
const DEFAULT_ENDPOINTING_MS: u32 = 400;
const MIN_ENDPOINTING_MS: u32 = 10;
const MAX_ENDPOINTING_MS: u32 = 5000;

pub type FinalChunkCallback = Arc<dyn Fn(String) + Send + Sync + 'static>;

#[derive(Clone, Debug)]
pub struct DeepgramRealtimeOptions {
    pub language: Option<String>,
    pub smart_format: bool,
    pub interim_results: bool,
    pub diarize: bool,
    pub endpointing_enabled: bool,
    pub endpointing_ms: u32,
    pub keepalive_interval_seconds: u32,
}

impl Default for DeepgramRealtimeOptions {
    fn default() -> Self {
        Self {
            language: Some("en".to_string()),
            smart_format: true,
            interim_results: true,
            diarize: false,
            endpointing_enabled: true,
            endpointing_ms: DEFAULT_ENDPOINTING_MS,
            keepalive_interval_seconds: DEFAULT_KEEPALIVE_INTERVAL_SECONDS,
        }
    }
}

fn parse_deepgram_speaker_value(speaker: &Value) -> Option<u32> {
    if let Some(v) = speaker.as_str() {
        return v.trim().parse::<u32>().ok();
    }
    if let Some(v) = speaker.as_u64() {
        return (v <= u32::MAX as u64).then_some(v as u32);
    }
    if let Some(v) = speaker.as_i64() {
        return (v >= 0 && (v as u64) <= u32::MAX as u64).then_some(v as u32);
    }
    if let Some(v) = speaker.as_f64() {
        if v.is_finite() && v >= 0.0 && v <= u32::MAX as f64 {
            return Some(v as u32);
        }
    }
    None
}

fn extract_deepgram_token_text(value: &Value) -> Option<String> {
    value
        .get("punctuated_word")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("word").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn build_deepgram_raw_speaker_blocks(alternative: Option<&Value>) -> Vec<RawSpeakerBlock> {
    let Some(words) = alternative
        .and_then(|value| value.get("words"))
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };

    let mut blocks: Vec<RawSpeakerBlock> = Vec::new();
    for word in words {
        let Some(speaker) = word.get("speaker").and_then(parse_deepgram_speaker_value) else {
            continue;
        };
        let Some(token) = extract_deepgram_token_text(word) else {
            continue;
        };

        if let Some(last_block) = blocks.last_mut() {
            let speaker_key = speaker.to_string();
            if last_block.speaker_key == speaker_key {
                if !last_block.text.is_empty() {
                    last_block.text.push(' ');
                }
                last_block.text.push_str(&token);
                continue;
            }
        }

        blocks.push(RawSpeakerBlock {
            speaker_key: speaker.to_string(),
            default_name: Some(format!("Speaker {}", speaker)),
            text: token,
        });
    }

    blocks
}

#[derive(Debug)]
enum ControlMessage {
    Finalize,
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
    model: String,
    options: DeepgramRealtimeOptions,
    on_final_chunk: Option<FinalChunkCallback>,
}

pub struct DeepgramRealtimeManager {
    app_handle: AppHandle,
    active_session: Mutex<super::realtime_audio::RealtimeAudio<ActiveSession>>,
    session_params: Mutex<Option<SessionParams>>,
}

impl DeepgramRealtimeManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        Ok(Self {
            app_handle: app_handle.clone(),
            active_session: Mutex::new(super::realtime_audio::RealtimeAudio::new()),
            session_params: Mutex::new(None),
        })
    }

    pub fn restart_session(&self) -> Result<()> {
        if !self.has_active_session() {
            return Ok(());
        }

        let params = self.session_params.lock().clone();

        if let Some(p) = params {
            self.cancel();
            self.start_session(
                &p.binding_id,
                &p.api_key,
                &p.model,
                p.options,
                p.on_final_chunk,
            )?;
        }
        Ok(())
    }

    pub fn is_realtime_model(model: &str) -> bool {
        let trimmed = model.trim();
        !trimmed.is_empty()
    }

    fn normalize_model(model: &str) -> String {
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return "nova-3".to_string();
        }
        trimmed.to_string()
    }

    fn default_language_for_model(_model: &str) -> &'static str {
        "multi"
    }

    fn normalize_language(language: Option<String>, model: &str) -> Option<String> {
        let mut lang = language.unwrap_or_default().trim().to_string();
        if lang.is_empty() || lang.eq_ignore_ascii_case("auto") {
            return Some(Self::default_language_for_model(model).to_string());
        }

        if lang.eq_ignore_ascii_case("os_input") {
            if let Some(resolved) = crate::input_source::get_language_from_input_source() {
                lang = resolved;
            } else {
                return Some(Self::default_language_for_model(model).to_string());
            }
        }

        if lang == "zh-Hans" {
            return Some("zh".to_string());
        }

        Some(lang)
    }

    fn format_ws_error(payload: &Value, api_key: Option<&str>) -> String {
        let code = payload
            .get("err_code")
            .or_else(|| payload.get("code"))
            .and_then(|v| match v {
                Value::String(s) => {
                    let trimmed = s.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                }
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });

        let mut details: Vec<&str> = Vec::new();
        for key in ["err_msg", "message", "description"] {
            if let Some(text) = payload
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                if !details
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(text))
                {
                    details.push(text);
                }
            }
        }

        let raw_message = match (code, details.is_empty()) {
            (Some(code), false) => {
                format!("Deepgram WebSocket error ({}): {}", code, details.join(": "))
            }
            (Some(code), true) => format!("Deepgram WebSocket error ({})", code),
            (None, false) => format!("Deepgram WebSocket error: {}", details.join(": ")),
            (None, true) => "Deepgram WebSocket returned an error".to_string(),
        };

        crate::managers::provider_error::safe_text(
            &crate::managers::provider_error::redact_secrets(&raw_message, api_key),
        )
    }

    fn check_ws_error_payload(payload: &Value, api_key: Option<&str>) -> Result<()> {
        let msg_type = payload
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if msg_type.eq_ignore_ascii_case("error") {
            return Err(anyhow!("{}", Self::format_ws_error(payload, api_key)));
        }
        Ok(())
    }

    fn build_ws_url(model: &str, options: &DeepgramRealtimeOptions) -> Result<String> {
        let mut url = reqwest::Url::parse(DEEPGRAM_WS_BASE_URL)
            .map_err(|e| anyhow!("Invalid Deepgram WebSocket URL: {}", e))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("model", model);
            qp.append_pair("encoding", "linear16");
            qp.append_pair("sample_rate", "16000");
            qp.append_pair("channels", "1");
            qp.append_pair(
                "smart_format",
                if options.smart_format {
                    "true"
                } else {
                    "false"
                },
            );
            qp.append_pair(
                "interim_results",
                if options.interim_results {
                    "true"
                } else {
                    "false"
                },
            );
            qp.append_pair("diarize", if options.diarize { "true" } else { "false" });

            if options.endpointing_enabled {
                qp.append_pair(
                    "endpointing",
                    &options
                        .endpointing_ms
                        .clamp(MIN_ENDPOINTING_MS, MAX_ENDPOINTING_MS)
                        .to_string(),
                );
            } else {
                qp.append_pair("endpointing", "false");
            }

            if let Some(language) = Self::normalize_language(options.language.clone(), model) {
                qp.append_pair("language", &language);
            }
        }
        Ok(url.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn transcribe_history_replay(
        &self,
        samples: &[f32],
        api_key: &str,
        model: &str,
        options: DeepgramRealtimeOptions,
        replay: &Arc<super::history_replay::HistoryReplay>,
        timeout_ms: u32,
    ) -> Result<String> {
        if api_key.trim().is_empty() {
            return Err(anyhow!("Deepgram API key is missing"));
        }
        let model = Self::normalize_model(model);
        let mut request = Self::build_ws_url(&model, &options)?.into_client_request()
            .map_err(|error| anyhow!("Failed to create Deepgram request: {}", error))?;
        request.headers_mut().insert(
            "Authorization", format!("Token {}", api_key.trim()).parse()
                .map_err(|error| anyhow!("Invalid Deepgram auth header: {}", error))?,
        );
        let (stream, _) = timeout(
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS), connect_async(request),
        ).await
            .map_err(|_| anyhow!("Timed out while connecting to Deepgram WebSocket"))?
            .map_err(|error| anyhow!("Failed to connect to Deepgram WebSocket: {}", error))?;
        let (write, mut read) = stream.split();
        let mut write = super::history_replay::ReplaySink::new(write, replay, 16_000);
        let (audio_tx, audio_rx) = mpsc::channel(1);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let final_text = Arc::new(Mutex::new(String::new()));
        let drive = Self::run_session_loop(
            &mut write, &mut read, audio_rx, control_rx, Arc::clone(&final_text),
            options.keepalive_interval_seconds.clamp(MIN_KEEPALIVE_INTERVAL_SECONDS, MAX_KEEPALIVE_INTERVAL_SECONDS),
            self.app_handle.clone(), super::history_replay::HISTORY_REPLAY_BINDING.to_string(),
            None, options.diarize, api_key, Some(Arc::new(|_| {})), None,
        );
        replay.run_audio(
            samples, audio_tx, frame_16khz_mono_to_pcm_s16le_bytes,
            || control_tx.send(ControlMessage::Finish).map_err(|_| anyhow!("Deepgram Live session closed")),
            drive, final_text, timeout_ms,
        ).await
    }

    pub fn start_session(
        &self,
        binding_id: &str,
        api_key: &str,
        model: &str,
        options: DeepgramRealtimeOptions,
        on_final_chunk: Option<FinalChunkCallback>,
    ) -> Result<()> {
        if api_key.trim().is_empty() {
            return Err(anyhow!("Deepgram API key is missing"));
        }

        let model = Self::normalize_model(model);
        if !Self::is_realtime_model(&model) {
            return Err(anyhow!("Deepgram live mode requires a model"));
        }

        let mut active_session_guard = self.active_session.lock();
        if active_session_guard.active.is_some() {
            return Err(anyhow!(
                "Deepgram live session is already active for this profile"
            ));
        }

        {
            let mut params_guard = self.session_params.lock();
            *params_guard = Some(SessionParams {
                binding_id: binding_id.to_string(),
                api_key: api_key.to_string(),
                model: model.to_string(),
                options: options.clone(),
                on_final_chunk: on_final_chunk.clone(),
            });
        }

        let keepalive_interval_seconds = options.keepalive_interval_seconds.clamp(
            MIN_KEEPALIVE_INTERVAL_SECONDS,
            MAX_KEEPALIVE_INTERVAL_SECONDS,
        );
        let ws_url = Self::build_ws_url(&model, &options)?;
        let (audio_tx, audio_rx) = mpsc::channel::<Vec<u8>>(AUDIO_QUEUE_CAPACITY);
        let (control_tx, control_rx) = mpsc::unbounded_channel::<ControlMessage>();
        let final_text = Arc::new(Mutex::new(String::new()));
        let final_text_for_task = Arc::clone(&final_text);
        let app_handle_for_task = self.app_handle.clone();
        let binding_id_for_task = binding_id.to_string();
        let live_sound_session_id = (binding_id
            == crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID)
            .then(crate::managers::live_sound_transcription::current_session_id);
        let end_word = crate::spoken_end_word::observer(Some(binding_id));
        let api_key_for_task = api_key.trim().to_string();
        let session_audio_tx = audio_tx.clone();

        let join_handle = tauri::async_runtime::spawn(async move {
            let session_result: Result<()> = async {
                let mut request = ws_url
                    .into_client_request()
                    .map_err(|e| anyhow!("Failed to create Deepgram request: {}", e))?;
                request.headers_mut().insert(
                    "Authorization",
                    format!("Token {}", api_key_for_task)
                        .parse()
                        .map_err(|e| anyhow!("Invalid Deepgram auth header: {}", e))?,
                );

                let (stream, _) = timeout(
                    Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
                    connect_async(request),
                )
                .await
                .map_err(|_| anyhow!("Timed out while connecting to Deepgram WebSocket"))?
                .map_err(|e| anyhow!("Failed to connect to Deepgram WebSocket: {}", e))?;

                let (mut write, mut read) = stream.split();
                Self::run_session_loop(
                    &mut write,
                    &mut read,
                    audio_rx,
                    control_rx,
                    final_text_for_task,
                    keepalive_interval_seconds,
                    app_handle_for_task.clone(),
                    binding_id_for_task.clone(),
                    live_sound_session_id,
                    options.diarize,
                    &api_key_for_task,
                    on_final_chunk,
                    end_word,
                )
                .await
            }
            .await;

            if let Err(err) = &session_result {
                let err_str = err.to_string();
                warn!(
                    "Deepgram live session runtime error (binding='{}'): {}",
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

        // Live Sound has its own UI — skip shared overlay preview state entirely
        // to avoid interfering with regular transcription's preview.
        if binding_id != crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID {
            let preserve_existing_preview =
                crate::managers::preview_output_mode::is_active_for_binding(binding_id);
            crate::overlay::begin_soniox_live_preview_session();
            if !preserve_existing_preview {
                crate::overlay::reset_soniox_live_preview(&self.app_handle);
            }
            crate::overlay::show_soniox_live_preview_window(&self.app_handle);
        }

        info!("Started Deepgram live session for binding '{}'", binding_id);
        Ok(())
    }

    pub fn session_text(&self) -> Option<String> {
        self.active_session.lock().active.as_ref().map(|session| session.final_text.lock().clone())
    }

    pub fn has_active_session(&self) -> bool {
        self.active_session.lock().active.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_session_loop<S, R>(
        write: &mut S,
        read: &mut R,
        mut audio_rx: mpsc::Receiver<Vec<u8>>,
        mut control_rx: mpsc::UnboundedReceiver<ControlMessage>,
        final_text: Arc<Mutex<String>>,
        keepalive_interval_seconds: u32,
        app_handle: AppHandle,
        binding_id: String,
        live_sound_session_id: Option<u64>,
        diarize: bool,
        api_key: &str,
        on_final_chunk: Option<FinalChunkCallback>,
        end_word: Option<crate::spoken_end_word::Observer>,
    ) -> Result<()>
    where
        S: Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
        R: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        let keepalive_payload = Message::Text(r#"{"type":"KeepAlive"}"#.to_string().into());
        let finalize_payload = Message::Text(r#"{"type":"Finalize"}"#.to_string().into());
        let close_stream_payload = Message::Text(r#"{"type":"CloseStream"}"#.to_string().into());
        let mut last_audio_or_control = Instant::now();
        let mut keepalive_tick =
            tokio::time::interval(Duration::from_secs(keepalive_interval_seconds as u64));
        keepalive_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

        let mut finalize_requested = false;
        let mut finish_requested = false;
        let mut finalize_sent = false;
        let mut close_stream_sent = false;
        let mut audio_input_closed = false;

        loop {
            if audio_input_closed && !close_stream_sent {
                if finalize_requested && !finalize_sent {
                    write.send(finalize_payload.clone()).await.map_err(|e| {
                        anyhow!("Failed to send Deepgram finalize control message: {}", e)
                    })?;
                    finalize_sent = true;
                    last_audio_or_control = Instant::now();
                }

                if finish_requested {
                    write
                        .send(close_stream_payload.clone())
                        .await
                        .map_err(|e| {
                            anyhow!("Failed to send Deepgram close stream message: {}", e)
                        })?;
                    write
                        .flush()
                        .await
                        .map_err(|e| anyhow!("Failed to flush Deepgram WebSocket stream: {}", e))?;
                    close_stream_sent = true;
                    last_audio_or_control = Instant::now();
                }
            }

            tokio::select! {
                Some(control) = control_rx.recv() => {
                    match control {
                        ControlMessage::Finalize => {
                            finalize_requested = true;
                            last_audio_or_control = Instant::now();
                        }
                        ControlMessage::Finish => {
                            finish_requested = true;
                            last_audio_or_control = Instant::now();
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
                        write.send(Message::Binary(audio_chunk.into())).await
                            .map_err(|e| anyhow!("Failed to send audio chunk to Deepgram: {}", e))?;
                        last_audio_or_control = Instant::now();
                    }
                }
                frame = read.next() => {
                    let frame = match frame {
                        Some(frame) => frame.map_err(|e| anyhow!("Deepgram WebSocket read failed: {}", e))?,
                        None => return Err(anyhow!("Deepgram WebSocket closed before completion")),
                    };

                    match frame {
                        Message::Text(text) => {
                            let payload: Value = serde_json::from_str(text.as_ref()).map_err(|e| {
                                let preview: String = text.chars().take(200).collect();
                                anyhow!("Invalid Deepgram WebSocket payload: {} (body: {})", e, preview)
                            })?;

                            let msg_type = payload
                                .get("type")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();

                            if msg_type == "Metadata" {
                                if close_stream_sent {
                                    break;
                                }
                                continue;
                            }

                            Self::check_ws_error_payload(&payload, Some(api_key))?;

                            if msg_type != "Results" {
                                continue;
                            }

                            let alternative = payload
                                .get("channel")
                                .and_then(|ch| ch.get("alternatives"))
                                .and_then(|alts| alts.as_array())
                                .and_then(|alts| alts.first());
                            let transcript = alternative
                                .and_then(|alt| alt.get("transcript"))
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            let is_final = payload
                                .get("is_final")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            // Deepgram utterance-boundary hint.
                            // We parse/accept it now, but current live behavior intentionally
                            // remains driven by is_final chunks; future updates may use this
                            // flag to trigger phrase-end actions.
                            let _speech_final = payload
                                .get("speech_final")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let from_finalize = payload
                                .get("from_finalize")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);

                            let mut chunk_text = String::new();
                            if is_final {
                                let trimmed = transcript.trim();
                                if !trimmed.is_empty() {
                                    chunk_text = trimmed.to_string();
                                }
                            }

                            if !chunk_text.is_empty() && on_final_chunk.is_none() {
                                chunk_text = crate::text_replacement_decapitalize::maybe_decapitalize_next_chunk_realtime(&chunk_text);
                            }

                            if !chunk_text.is_empty() {
                                {
                                    let mut guard = final_text.lock();
                                    if !guard.is_empty() {
                                        guard.push(' ');
                                    }
                                    guard.push_str(&chunk_text);
                                }
                                if let Some(cb) = &on_final_chunk {
                                    cb(format!("{} ", chunk_text));
                                }
                            }

                            let mut interim_text = if is_final { String::new() } else { transcript };
                            if let Some(end_word) = &end_word {
                                if chunk_text.is_empty() {
                                    end_word.observe("", &interim_text);
                                } else {
                                    end_word.observe(&format!("{} ", chunk_text), &interim_text);
                                }
                            }
                            if !interim_text.is_empty() && on_final_chunk.is_none() {
                                interim_text = crate::text_replacement_decapitalize::preview_decapitalize_next_chunk_realtime(&interim_text);
                            }
                            if !chunk_text.is_empty() || !interim_text.is_empty() || from_finalize {
                                if let Some(session_id) = live_sound_session_id {
                                    let final_blocks = if diarize && is_final {
                                        build_deepgram_raw_speaker_blocks(alternative)
                                    } else {
                                        Vec::new()
                                    };
                                    let interim_blocks = if diarize && !interim_text.is_empty() {
                                        build_deepgram_raw_speaker_blocks(alternative)
                                    } else {
                                        Vec::new()
                                    };

                                    if !chunk_text.is_empty() {
                                        crate::managers::live_sound_transcription::append_final_result_if_session_matches(
                                            &app_handle,
                                            session_id,
                                            &chunk_text,
                                            final_blocks,
                                            true,
                                        );
                                    }
                                    crate::managers::live_sound_transcription::set_interim_result_if_session_matches(
                                        &app_handle,
                                        session_id,
                                        interim_text.clone(),
                                        interim_blocks,
                                    );
                                }

                                if binding_id != crate::actions::LIVE_SOUND_TRANSCRIPTION_BINDING_ID
                                    && binding_id != super::history_replay::HISTORY_REPLAY_BINDING
                                {
                                    let mut preview_final_text = crate::overlay::get_soniox_live_preview_state().final_text;
                                    if !chunk_text.is_empty() {
                                        if !preview_final_text.is_empty() {
                                            preview_final_text.push(' ');
                                        }
                                        preview_final_text.push_str(&chunk_text);
                                    }
                                    debug!(
                                        "Deepgram live preview update: final_chars={}, interim_chars={}, from_finalize={}",
                                        chunk_text.len(),
                                        interim_text.len(),
                                        from_finalize
                                    );
                                    crate::overlay::emit_soniox_live_preview_update(
                                        &app_handle,
                                        &preview_final_text,
                                        &interim_text,
                                    );
                                }
                            }
                        }
                        Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
                        Message::Close(frame) if close_stream_sent => {
                            // Deepgram sends Metadata before it closes, so this text may be cut off.
                            // Without any text, callers already report an empty transcription.
                            if final_text.lock().is_empty() {
                                break;
                            }
                            let details = frame
                                .map(|frame| format!(" (code: {})", frame.code))
                                .unwrap_or_default();
                            return Err(anyhow!(
                                "Deepgram WebSocket closed before completion; the end of the text may be missing{}",
                                details
                            ));
                        }
                        Message::Close(_) => {
                            return Err(anyhow!("Deepgram WebSocket closed before the recording ended"));
                        }
                        _ => {}
                    }
                }
                _ = keepalive_tick.tick() => {
                    if close_stream_sent {
                        continue;
                    }
                    if Instant::now().duration_since(last_audio_or_control)
                        >= Duration::from_secs(keepalive_interval_seconds as u64)
                    {
                        write.send(keepalive_payload.clone()).await
                            .map_err(|e| anyhow!("Failed to send Deepgram keepalive control message: {}", e))?;
                        last_audio_or_control = Instant::now();
                    }
                }
            }
        }

        Ok(())
    }

    pub fn push_audio_frame(&self, frame_16khz_mono: Vec<f32>) {
        let bytes = frame_16khz_mono_to_pcm_s16le_bytes(&frame_16khz_mono);
        if let Err(e) = self.active_session.lock().push(bytes, AUDIO_QUEUE_CAPACITY, |session| &session.audio_tx) {
            match e {
                mpsc::error::TrySendError::Full(_) => {
                    debug!("Deepgram live audio queue is full; dropping one audio chunk");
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

        let _ = control_tx.send(ControlMessage::Finalize);
        let _ = control_tx.send(ControlMessage::Finish);
        // Drop the session sender first so the receiver loop can observe channel closure
        // and proceed with Finalize/CloseStream dispatch.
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
                        "Deepgram live session ended with error after partial output (binding='{}'): {}",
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
                        "Deepgram live session join failed after partial output (binding='{}'): {}",
                        binding_id, e
                    );
                    hide_preview(Some(&binding_id));
                    return Ok(partial);
                }
                hide_preview(Some(&binding_id));
                return Err(anyhow!("Deepgram live session join failed: {}", e));
            }
            Err(_) => {
                join_handle.abort();
                let partial = read_final_text();
                if !partial.is_empty() {
                    warn!(
                        "Deepgram live session timed out after partial output (binding='{}', wait={}ms)",
                        binding_id, wait_ms
                    );
                    hide_preview(Some(&binding_id));
                    return Ok(partial);
                }
                hide_preview(Some(&binding_id));
                return Err(anyhow!(
                    "Timed out while waiting for Deepgram live session completion"
                ));
            }
        }

        let text = read_final_text();
        info!(
            "Completed Deepgram live session for binding '{}', output_len={}",
            binding_id,
            text.len()
        );
        hide_preview(Some(&binding_id));
        Ok(text)
    }

    pub fn cancel(&self) {
        self.cancel_and_take_text();
    }

    /// Instant stop: drops the unfinalized tail and returns the text finalized so far.
    /// Whether the active session already holds finalized text.
    pub fn has_final_text(&self) -> bool {
        self.active_session.lock().active.as_ref().is_some_and(|session| !session.final_text.lock().trim().is_empty())
    }

    pub fn cancel_and_take_text(&self) -> String {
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
        let text = active.as_ref().map(|session| session.final_text.lock().trim().to_string()).unwrap_or_default();

        if let Some(session) = active {
            let _ = session.control_tx.send(ControlMessage::Cancel);
            session.join_handle.abort();
            warn!(
                "Cancelled active Deepgram live session for binding '{}'",
                session.binding_id
            );
        }
        hide_preview_if_needed(cancelled_binding_id.as_deref());
        text
    }
}

fn frame_16khz_mono_to_pcm_s16le_bytes(frame: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.len() * 2);
    for sample in frame {
        let clamped = sample.clamp(-1.0, 1.0);
        let value = (clamped * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nova_3_medical_auto_language_maps_to_multi() {
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("auto".to_string()), "nova-3-medical")
                .as_deref(),
            Some("multi")
        );
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(None, "nova-3-medical").as_deref(),
            Some("multi")
        );
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("".to_string()), "nova-3-medical")
                .as_deref(),
            Some("multi")
        );

        let options = DeepgramRealtimeOptions {
            language: Some("auto".to_string()),
            ..DeepgramRealtimeOptions::default()
        };
        let ws_url =
            DeepgramRealtimeManager::build_ws_url("nova-3-medical", &options).expect("valid ws url");
        assert!(ws_url.contains("language=multi"));
    }

    #[test]
    fn traditional_chinese_languages_are_preserved() {
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("zh-Hant".to_string()), "nova-3")
                .as_deref(),
            Some("zh-Hant")
        );
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("zh-TW".to_string()), "nova-3")
                .as_deref(),
            Some("zh-TW")
        );
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("zh-HK".to_string()), "nova-3")
                .as_deref(),
            Some("zh-HK")
        );
        assert_eq!(
            DeepgramRealtimeManager::normalize_language(Some("zh-Hans".to_string()), "nova-3")
                .as_deref(),
            Some("zh")
        );
    }

    #[test]
    fn ws_error_frame_returns_clear_redacted_error() {
        let key = "dg-live-secret-54321";
        let payload = serde_json::json!({
            "type": "Error",
            "err_code": "INVALID_AUTH",
            "err_msg": format!("Unauthorized token {}", key),
            "description": "Invalid credentials"
        });
        let err = DeepgramRealtimeManager::check_ws_error_payload(&payload, Some(key))
            .expect_err("Error frame should fail");
        let msg = err.to_string();
        assert!(msg.contains("INVALID_AUTH"));
        assert!(msg.contains("Invalid credentials"));
        assert!(!msg.contains(key));
        assert!(msg.contains("[redacted key, SHA-256:"));

        let desc_only = serde_json::json!({
            "type": "Error",
            "message": "Bad Request",
            "description": "Invalid model"
        });
        let err = DeepgramRealtimeManager::check_ws_error_payload(&desc_only, None)
            .expect_err("Error frame with description should fail");
        assert_eq!(
            err.to_string(),
            "Deepgram WebSocket error: Bad Request: Invalid model"
        );

        let results = serde_json::json!({ "type": "Results" });
        assert!(DeepgramRealtimeManager::check_ws_error_payload(&results, Some(key)).is_ok());
    }

    /// Runs a session whose server closes the connection, before or after the
    /// app has asked for the end of the stream, after sending `payloads`.
    async fn session_closed_by_server(after_finish: bool, payloads: &[&str]) -> Result<()> {
        use tokio_tungstenite::tungstenite::Error;
        let (sent_tx, mut sent) = futures::channel::mpsc::unbounded::<Message>();
        let mut write = Box::pin(sent_tx.sink_map_err(|_| Error::ConnectionClosed));
        let (events, mut read) = futures::channel::mpsc::unbounded::<Result<Message, Error>>();
        let (audio_tx, audio_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let session = DeepgramRealtimeManager::run_session_loop(
            &mut write, &mut read, audio_rx, control_rx, Arc::new(Mutex::new(String::new())), 5,
            crate::test_app_handle().clone(),
            crate::managers::history_replay::HISTORY_REPLAY_BINDING.to_string(),
            None, false, "", Some(Arc::new(|_| {})), None,
        );
        let server = async move {
            let mut audio_tx = Some(audio_tx);
            if after_finish {
                control_tx.send(ControlMessage::Finish).unwrap();
                audio_tx.take();
                while let Some(message) = sent.next().await {
                    if matches!(&message, Message::Text(text) if text.contains("CloseStream")) { break; }
                }
            }
            for payload in payloads {
                events.unbounded_send(Ok(Message::Text(payload.to_string().into()))).unwrap();
            }
            events.unbounded_send(Ok(Message::Close(None))).unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop((audio_tx, control_tx));
        };
        timeout(Duration::from_secs(5), async { tokio::join!(session, server).0 }).await.unwrap()
    }

    #[tokio::test]
    async fn a_server_close_during_dictation_is_an_error() {
        assert!(session_closed_by_server(false, &[]).await.is_err());
        session_closed_by_server(true, &[]).await.unwrap();
    }

    #[tokio::test]
    async fn a_close_without_metadata_after_text_is_an_error() {
        let results = r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"hello"}]}}"#;
        assert!(session_closed_by_server(true, &[results]).await.is_err());
        session_closed_by_server(true, &[results, r#"{"type":"Metadata"}"#]).await.unwrap();
    }
}
