//! Sends a dictation to OpenAI while it is being recorded (Debug option).
//!
//! One chunked request stays open during the recording and carries the audio as
//! it is compressed. Its end is held back until the transcription confirms it
//! with the finished clip, so a cancelled or changed recording never becomes a
//! complete request. Whatever goes wrong here, the ordinary upload still runs.

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use futures_util::stream;
use serde_json::Value;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::{mpsc, oneshot};

use super::{
    openai_body, read_bounded, request_timeout, resolve_route, validate_effort, Route,
    MAX_AUDIO_SECS, MAX_RESPONSE_BYTES, SAMPLE_RATE,
};
use crate::managers::remote_stt_keys::get_remote_stt_api_key_for_request;
use crate::managers::stt_audio::{AudioClip, LiveAudioSink};
use crate::settings::{AppSettings, TranscriptionProvider};
use crate::url_security::REMOTE_STT_OPENAI_BASE_URL;

/// How long a finished or abandoned recording may wait for its transcription.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);

/// The request of one recording. Dropping it closes the connection.
pub(super) struct LiveUpload {
    recording_id: u64,
    confirm: oneshot::Sender<Confirmed>,
    reply: AbortOnDrop,
}

struct AbortOnDrop(tauri::async_runtime::JoinHandle<Result<Vec<u8>>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the ordinary request would send.
struct Confirmed {
    api_key: String,
    frame: Frame,
    clip: Vec<u8>,
}

static UPLOAD: Mutex<Option<LiveUpload>> = Mutex::new(None);

fn upload() -> std::sync::MutexGuard<'static, Option<LiveUpload>> {
    UPLOAD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Opens the request of a starting recording. `None` when the option is off or
/// these settings do not send compressed audio straight to OpenAI.
pub(crate) fn begin(
    app: &AppHandle,
    recording_id: u64,
    settings: &AppSettings,
    prompt: Option<String>,
) -> Option<LiveAudioSink> {
    *upload() = None;
    if !settings.llm_stt_stream_upload
        || settings.transcription_provider != TranscriptionProvider::RemoteOpenAiCompatible
        || crate::managers::stt_audio::live_bitrate_kbps(settings).is_none()
        || !matches!(resolve_route(&settings.remote_stt), Ok(Route::OpenAi))
    {
        return None;
    }
    let effort = validate_effort(&settings.astra_reasoning_effort).ok()?;
    let frame = Frame::new(effort, settings.astra_fast_mode, &prompt?)?;
    let client = app
        .try_state::<Arc<crate::managers::remote_stt::RemoteSttManager>>()?
        .http_client();
    let remote = settings.remote_stt.clone();
    let key = async move {
        tokio::task::spawn_blocking(move || get_remote_stt_api_key_for_request(&remote))
            .await?
            .map(|key| key.value)
    };
    let url = format!("{REMOTE_STT_OPENAI_BASE_URL}/responses");
    let (sink, started) = start(recording_id, client, url, key, frame);
    *upload() = Some(started);
    Some(sink)
}

fn start(
    recording_id: u64,
    client: reqwest::Client,
    url: String,
    key: impl Future<Output = Result<String>> + Send + 'static,
    frame: Frame,
) -> (LiveAudioSink, LiveUpload) {
    let (sink, audio) = mpsc::unbounded_channel();
    let (confirm, confirmed) = oneshot::channel();
    let reply = tauri::async_runtime::spawn(async move {
        let api_key = key.await?;
        let body = Body {
            opening: Some(frame.head.clone()),
            audio,
            confirmed: Some(confirmed),
            sent: Vec::new(),
            encoded: 0,
            api_key: api_key.clone(),
            frame,
        };
        let response = client
            .post(url)
            .bearer_auth(api_key)
            // The client's own limit would also count the recording.
            .timeout(Duration::from_secs(MAX_AUDIO_SECS as u64) + request_timeout(MAX_AUDIO_SECS * SAMPLE_RATE))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(reqwest::Body::wrap_stream(stream::try_unfold(body, Body::next)))
            .send()
            .await?;
        if !response.status().is_success() {
            bail!("the provider answered {}", response.status());
        }
        read_bounded(response, MAX_RESPONSE_BYTES, "Astra").await
    });
    (sink, LiveUpload { recording_id, confirm, reply: AbortOnDrop(reply) })
}

/// The upload made during `recording_id`; the caller now owns its connection.
pub(super) fn take(recording_id: u64) -> Option<LiveUpload> {
    upload().take_if(|upload| upload.recording_id == recording_id)
}

/// Closes the upload of a recording that ended without a transcription.
pub(crate) fn release(recording_id: u64) {
    drop(take(recording_id));
}

pub(crate) fn cancel() {
    *upload() = None;
}

impl LiveUpload {
    /// Completes the request with the rest of `clip` and returns the answer's
    /// body. An error means that the recording has to be sent the ordinary way.
    pub(super) async fn finish(
        self,
        clip: &AudioClip,
        api_key: &str,
        effort: &str,
        fast: bool,
        prompt: &str,
    ) -> Result<Vec<u8>> {
        if clip.mime() != AudioClip::OGG_MIME {
            bail!("the recording is not compressed");
        }
        let confirmed = Confirmed {
            api_key: api_key.to_owned(),
            frame: Frame::new(effort, fast, prompt)
                .ok_or_else(|| anyhow!("the request could not be built"))?,
            clip: clip.bytes().to_vec(),
        };
        // A request that already failed no longer listens; its reply says why.
        let _ = self.confirm.send(confirmed);
        let mut reply = self.reply;
        (&mut reply.0).await?
    }
}

/// The answer of the live upload, or of the ordinary request when the live one
/// fails or stays silent longer than `patience`. Then both run and the first
/// usable answer wins; if the ordinary request fails, the live one gets
/// `patience` once more.
pub(super) async fn first_answer<T>(
    live: impl Future<Output = Result<T>>,
    patience: Duration,
    ordinary: impl Future<Output = Result<T>>,
    report: impl Fn(String),
) -> Result<T> {
    tokio::pin!(live, ordinary);
    match tokio::time::timeout(patience, &mut live).await {
        Ok(Ok(answer)) => return Ok(answer),
        Ok(Err(error)) => {
            report(format!("could not be used: {error:#}"));
            return ordinary.await;
        }
        Err(_) => report(format!("has no answer after {} s", patience.as_secs())),
    }
    tokio::select! {
        answer = &mut live => match answer {
            Ok(answer) => Ok(answer),
            Err(_) => ordinary.await,
        },
        answer = &mut ordinary => match answer {
            Ok(answer) => Ok(answer),
            Err(error) => match tokio::time::timeout(patience, &mut live).await {
                Ok(Ok(answer)) => Ok(answer),
                _ => Err(error),
            },
        },
    }
}

/// The JSON around the base64 audio.
#[derive(Clone, PartialEq, Eq)]
struct Frame {
    head: String,
    tail: String,
}

impl Frame {
    /// The ordinary request body with `input` moved to its end, cut where the audio goes.
    fn new(effort: &str, fast: bool, prompt: &str) -> Option<Self> {
        let audio_url = format!("data:{};base64,", AudioClip::OGG_MIME);
        let mut body = openai_body(audio_url.clone(), effort, fast, prompt);
        let input = body.as_object_mut()?.remove("input")?.to_string();
        // Quotes inside JSON strings are escaped, so only the real field matches.
        let field = format!("\"audio_url\":{}", Value::String(audio_url));
        let cut = input.find(&field)? + field.len() - 1;
        let rest = body.to_string();
        Some(Self {
            head: format!("{},\"input\":{}", rest.strip_suffix('}')?, &input[..cut]),
            tail: format!("{}}}", &input[cut..]),
        })
    }
}

/// Produces the chunks of the request body.
struct Body {
    opening: Option<String>,
    /// Ends when the recording does.
    audio: mpsc::UnboundedReceiver<Vec<u8>>,
    /// `None` after the last chunk.
    confirmed: Option<oneshot::Receiver<Confirmed>>,
    /// Compressed audio received so far.
    sent: Vec<u8>,
    /// Bytes of `sent` already written as base64, a multiple of 3.
    encoded: usize,
    api_key: String,
    frame: Frame,
}

impl Body {
    async fn next(mut self) -> Result<Option<(String, Self)>> {
        if let Some(opening) = self.opening.take() {
            return Ok(Some((opening, self)));
        }
        if self.confirmed.is_none() {
            return Ok(None);
        }
        while let Some(bytes) = self.audio.recv().await {
            self.sent.extend_from_slice(&bytes);
            let end = self.sent.len() / 3 * 3;
            if end > self.encoded {
                let chunk = BASE64.encode(&self.sent[self.encoded..end]);
                self.encoded = end;
                return Ok(Some((chunk, self)));
            }
        }
        let Some(confirmed) = self.confirmed.take() else {
            return Ok(None);
        };
        let Confirmed { api_key, frame, clip } =
            tokio::time::timeout(CONFIRM_TIMEOUT, confirmed).await??;
        if api_key != self.api_key || frame != self.frame || !clip.starts_with(&self.sent) {
            bail!("the recording or its settings changed");
        }
        let chunk = BASE64.encode(&clip[self.encoded..]) + &frame.tail;
        Ok(Some((chunk, self)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const PROMPT: &str = "Say \"audio_url\":\"data:audio/ogg;base64,\" }]}\nТекст";

    /// Accepts one request and returns its unchunked body, or `None` if the
    /// client closed the connection before the end.
    async fn serve(listener: TcpListener, status: &'static str) -> Option<Vec<u8>> {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        while !raw.ends_with(b"\r\n0\r\n\r\n") {
            match socket.read_buf(&mut raw).await {
                Ok(count) if count > 0 => {}
                _ => return None,
            }
        }
        socket
            .write_all(format!("HTTP/1.1 {status}\r\ncontent-length: 4\r\n\r\ndone").as_bytes())
            .await
            .unwrap();
        let start = raw.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap() + 4;
        let (mut rest, mut body) = (&raw[start..], Vec::new());
        loop {
            let line = rest.windows(2).position(|bytes| bytes == b"\r\n").unwrap();
            let size = usize::from_str_radix(std::str::from_utf8(&rest[..line]).unwrap(), 16).unwrap();
            if size == 0 {
                return Some(body);
            }
            body.extend_from_slice(&rest[line + 2..line + 2 + size]);
            rest = &rest[line + 2 + size + 2..];
        }
    }

    async fn open(
        status: &'static str,
    ) -> (LiveAudioSink, LiveUpload, tokio::task::JoinHandle<Option<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        let server = tokio::spawn(serve(listener, status));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let frame = Frame::new("low", true, PROMPT).unwrap();
        let (sink, upload) = start(1, client, url, async { Ok("key".to_string()) }, frame);
        (sink, upload, server)
    }

    #[tokio::test]
    async fn the_streamed_request_equals_the_ordinary_one() {
        for extra in 0..4 {
            let clip = AudioClip::ogg_for_test(&(0..=200 + extra).collect::<Vec<u8>>());
            let (sink, upload, server) = open("200 OK").await;
            for part in clip.bytes()[..150].chunks(7) {
                sink.send(part.to_vec()).unwrap();
                tokio::task::yield_now().await;
            }
            drop(sink);
            let answer = upload.finish(&clip, "key", "low", true, PROMPT).await.unwrap();
            assert_eq!(answer, b"done");
            let body: Value = serde_json::from_slice(&server.await.unwrap().unwrap()).unwrap();
            assert_eq!(body, super::super::openai_payload(&clip, "low", true, PROMPT));
        }
    }

    #[tokio::test]
    async fn a_dropped_upload_never_becomes_a_complete_request() {
        let (sink, upload, server) = open("200 OK").await;
        sink.send(vec![1; 300]).unwrap();
        drop(sink);
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(upload);
        assert!(server.await.unwrap().is_none());
    }

    #[tokio::test]
    async fn changed_audio_or_settings_are_refused() {
        let clip = AudioClip::ogg_for_test(&[1; 300]);
        let other = AudioClip::ogg_for_test(&[2; 300]);
        for (clip, key, effort, prompt) in [
            (&other, "key", "low", PROMPT),
            (&clip, "other", "low", PROMPT),
            (&clip, "key", "high", PROMPT),
            (&clip, "key", "low", "Other"),
        ] {
            let (sink, upload, server) = open("200 OK").await;
            sink.send(vec![1; 200]).unwrap();
            drop(sink);
            assert!(upload.finish(clip, key, effort, true, prompt).await.is_err());
            assert!(server.await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn a_refused_upload_is_an_error() {
        let clip = AudioClip::ogg_for_test(&[1; 300]);
        let (sink, upload, _server) = open("429 Too Many Requests").await;
        drop(sink);
        let error = upload.finish(&clip, "key", "low", true, PROMPT).await.unwrap_err();
        assert!(error.to_string().contains("429"), "{error}");
    }

    #[tokio::test(start_paused = true)]
    async fn the_ordinary_request_covers_a_failed_or_silent_upload() {
        let after = |seconds: u64, answer: Result<&'static str>| async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            answer
        };
        let failed = || Err(anyhow!("failed"));
        let patience = Duration::from_secs(5);
        let answer = first_answer(after(4, Ok("live")), patience, after(0, Ok("ordinary")), |_| {}).await;
        assert_eq!(answer.unwrap(), "live");
        for (live, ordinary, expected) in [
            (after(1, failed()), after(1, Ok("ordinary")), "ordinary"),
            (after(6, Ok("live")), after(3, Ok("ordinary")), "live"),
            (after(9, Ok("live")), after(3, Ok("ordinary")), "ordinary"),
            (after(6, failed()), after(3, Ok("ordinary")), "ordinary"),
            (after(9, Ok("live")), after(1, failed()), "live"),
        ] {
            let answer = first_answer(live, patience, ordinary, |_| {}).await;
            assert_eq!(answer.unwrap(), expected);
        }
        for live in [after(6, failed()), after(9, failed()), after(60, Ok("live"))] {
            let ordinary = after(1, Err(anyhow!("ordinary failed")));
            let error = first_answer(live, patience, ordinary, |_| {}).await.unwrap_err();
            assert_eq!(error.to_string(), "ordinary failed");
        }
    }
}
