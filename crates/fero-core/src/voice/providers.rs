//! Mix-and-match STT and TTS provider adapters.
//!
//! Supported adapters:
//! - [`OpenAiCompatStt`]: OpenAI / Groq / local `whisper.cpp` / `faster-whisper` / `Speaches`
//! - [`OpenAiCompatTts`]: OpenAI / local `Kokoro-FastAPI` / `Piper HTTP` / `OpenedAI Speech`
//! - [`EdgeTts`]: Zero-API-key Microsoft Edge Read-Aloud WebSocket TTS
//! - [`BrowserNativeMarker`]: Marker for client-side Web Speech API in `fero-gui`

use async_trait::async_trait;
use fero_protocol::voice::VoiceCapabilities;
use futures_util::{SinkExt, StreamExt};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::llm::catalog::build_http_client;
use crate::telemetry::redact_secrets;
use crate::voice::traits::{
    AudioPayload, SttOptions, SttProvider, SynthesizedAudio, Transcript, TtsOptions, TtsProvider,
};

const EDGE_TTS_WS_URL: &str = "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken=6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const DEFAULT_EDGE_VOICE: &str = "tr-TR-AhmetNeural";

/// OpenAI-compatible Speech-to-Text adapter (`POST {base_url}/audio/transcriptions`).
#[derive(Debug, Clone)]
pub struct OpenAiCompatStt {
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl OpenAiCompatStt {
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> Result<Self> {
        let client = build_http_client(60)?;
        let cleaned_key = api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: cleaned_key,
            client,
        })
    }

    fn transcriptions_url(&self) -> String {
        format!("{}/audio/transcriptions", self.base_url)
    }

    fn models_url(&self) -> String {
        format!("{}/models", self.base_url)
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiSttResponse {
    text: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    duration_ms: Option<u64>,
}

#[async_trait]
impl SttProvider for OpenAiCompatStt {
    fn id(&self) -> &'static str {
        "openai_compat_stt"
    }

    fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            supports_stt: true,
            supports_tts: false,
            supports_streaming_tts: false,
            supports_realtime_duplex: false,
            requires_api_key: self.api_key.is_some(),
        }
    }

    async fn transcribe(&self, audio: AudioPayload, opts: &SttOptions) -> Result<Transcript> {
        if self.base_url.is_empty() {
            return Err(CoreError::Config("STT base_url is empty".into()));
        }

        let filename = if audio.filename.trim().is_empty() {
            "audio.webm".to_string()
        } else {
            audio.filename
        };
        let mime = if audio.mime_type.trim().is_empty() {
            "audio/webm".to_string()
        } else {
            audio.mime_type
        };

        let part = Part::bytes(audio.bytes)
            .file_name(filename)
            .mime_str(&mime)
            .map_err(|e| CoreError::InvalidParams(format!("invalid audio mime type: {e}")))?;

        let model = if opts.model.trim().is_empty() {
            "whisper-1".to_string()
        } else {
            opts.model.trim().to_string()
        };

        let mut form = Form::new()
            .part("file", part)
            .text("model", model)
            .text("response_format", "json")
            .text("temperature", "0");

        let lang = opts.language.trim();
        if !lang.is_empty() && !lang.eq_ignore_ascii_case("auto") {
            form = form.text("language", lang.to_string());
        }

        if let Some(prompt) = opts
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            form = form.text("prompt", prompt.to_string());
        }

        let mut req = self.client.post(self.transcriptions_url()).multipart(form);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await.map_err(|e| {
            CoreError::Transport(redact_secrets(&format!("STT request error: {e}")))
        })?;

        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format_http_error("STT", status, &body));
        }

        let parsed: OpenAiSttResponse = serde_json::from_str(&body)
            .map_err(|e| CoreError::Transport(format!("invalid STT JSON response: {e}")))?;

        let duration_ms = parsed
            .duration_ms
            .or_else(|| parsed.duration.map(|secs| (secs * 1000.0).round() as u64));

        Ok(Transcript {
            text: parsed.text.trim().to_string(),
            language: parsed.language,
            duration_ms,
            ignored: false,
            ignore_reason: None,
        })
    }

    async fn health_check(&self) -> Result<String> {
        if self.base_url.is_empty() {
            return Err(CoreError::Config("STT base_url is empty".into()));
        }
        let mut req = self.client.get(self.models_url());
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|e| {
            CoreError::Transport(redact_secrets(&format!("STT health check failed: {e}")))
        })?;

        let status = resp.status();
        if status.is_success() {
            Ok(format!("STT endpoint reachable ({status})"))
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(format_http_error("STT health check", status, &body))
        }
    }
}

/// OpenAI-compatible Text-to-Speech adapter (`POST {base_url}/audio/speech`).
#[derive(Debug, Clone)]
pub struct OpenAiCompatTts {
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl OpenAiCompatTts {
    pub fn new(base_url: impl Into<String>, api_key: Option<String>) -> Result<Self> {
        let client = build_http_client(60)?;
        let cleaned_key = api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: cleaned_key,
            client,
        })
    }

    fn speech_url(&self) -> String {
        format!("{}/audio/speech", self.base_url)
    }
}

#[async_trait]
impl TtsProvider for OpenAiCompatTts {
    fn id(&self) -> &'static str {
        "openai_compat_tts"
    }

    fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            supports_stt: false,
            supports_tts: true,
            supports_streaming_tts: true,
            supports_realtime_duplex: false,
            requires_api_key: self.api_key.is_some(),
        }
    }

    async fn synthesize(
        &self,
        text: &str,
        opts: &TtsOptions,
        cancel: CancellationToken,
    ) -> Result<SynthesizedAudio> {
        if self.base_url.is_empty() {
            return Err(CoreError::Config("TTS base_url is empty".into()));
        }
        if cancel.is_cancelled() {
            return Err(CoreError::Transport("TTS synthesis cancelled".into()));
        }

        let format = if opts.format.trim().is_empty() {
            "mp3"
        } else {
            opts.format.trim()
        };
        let model = if opts.model.trim().is_empty() {
            "tts-1"
        } else {
            opts.model.trim()
        };
        let voice = if opts.voice.trim().is_empty() {
            "alloy"
        } else {
            opts.voice.trim()
        };

        let payload = serde_json::json!({
            "model": model,
            "input": text,
            "voice": voice,
            "response_format": format,
            "speed": opts.speed.clamp(0.5, 2.0),
        });

        let mut req = self.client.post(self.speech_url()).json(&payload);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(CoreError::Transport("TTS synthesis cancelled".into()));
            }
            res = req.send() => {
                res.map_err(|e| CoreError::Transport(redact_secrets(&format!("TTS request error: {e}"))))?
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(format_http_error("TTS", status, &body));
        }

        let bytes = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(CoreError::Transport("TTS synthesis cancelled".into()));
            }
            res = resp.bytes() => {
                res.map_err(|e| CoreError::Transport(redact_secrets(&format!("TTS body read error: {e}"))))?
            }
        };

        Ok(SynthesizedAudio {
            bytes: bytes.to_vec(),
            mime_type: mime_for_audio_format(format).to_string(),
        })
    }
}

/// Zero-API-key Microsoft Edge Read-Aloud WebSocket TTS adapter.
#[derive(Debug, Clone)]
pub struct EdgeTts {
    endpoint_url: String,
}

impl Default for EdgeTts {
    fn default() -> Self {
        Self::new()
    }
}

impl EdgeTts {
    pub fn new() -> Self {
        Self {
            endpoint_url: EDGE_TTS_WS_URL.to_string(),
        }
    }

    pub fn with_endpoint(endpoint_url: impl Into<String>) -> Self {
        Self {
            endpoint_url: endpoint_url.into(),
        }
    }

    /// Strict XML escaping for Edge SSML payloads.
    pub fn escape_xml(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                _ => out.push(ch),
            }
        }
        out
    }

    /// Build an Edge TTS SSML payload with escaped voice/text and bounded rate.
    pub fn build_ssml(text: &str, voice: &str, speed: f32) -> String {
        let selected_voice = if voice.trim().is_empty() {
            DEFAULT_EDGE_VOICE
        } else {
            voice.trim()
        };
        let clamped_speed = speed.clamp(0.5, 2.0);
        let pct = ((clamped_speed - 1.0) * 100.0).round() as i32;
        let rate = if pct >= 0 {
            format!("+{pct}%")
        } else {
            format!("{pct}%")
        };
        let escaped_voice = Self::escape_xml(selected_voice);
        let escaped_text = Self::escape_xml(text);

        format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'>\
             <voice name='{escaped_voice}'>\
             <prosody pitch='+0Hz' rate='{rate}'>{escaped_text}</prosody>\
             </voice></speak>"
        )
    }
}

#[async_trait]
impl TtsProvider for EdgeTts {
    fn id(&self) -> &'static str {
        "edge_tts"
    }

    fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            supports_stt: false,
            supports_tts: true,
            supports_streaming_tts: true,
            supports_realtime_duplex: false,
            requires_api_key: false,
        }
    }

    async fn synthesize(
        &self,
        text: &str,
        opts: &TtsOptions,
        cancel: CancellationToken,
    ) -> Result<SynthesizedAudio> {
        if cancel.is_cancelled() {
            return Err(CoreError::Transport("Edge TTS synthesis cancelled".into()));
        }

        let (mut ws, _) = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(CoreError::Transport("Edge TTS synthesis cancelled".into()));
            }
            res = connect_async(&self.endpoint_url) => {
                res.map_err(|e| CoreError::Transport(format!(
                    "Edge TTS WebSocket connection failed: {e}. Check network/TLS or switch TTS provider."
                )))?
            }
        };

        let timestamp = chrono::Utc::now()
            .format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)")
            .to_string();
        let config_msg = format!(
            "X-Timestamp:{timestamp}\r\n\
             Content-Type:application/json; charset=utf-8\r\n\
             Path:speech.config\r\n\r\n\
             {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}"
        );
        ws.send(Message::Text(config_msg.into()))
            .await
            .map_err(|e| CoreError::Transport(format!("Edge TTS config send failed: {e}")))?;

        let request_id = Uuid::new_v4().simple().to_string();
        let ssml = Self::build_ssml(text, &opts.voice, opts.speed);
        let ssml_msg = format!(
            "X-RequestId:{request_id}\r\n\
             Content-Type:application/ssml+xml\r\n\
             X-Timestamp:{timestamp}Z\r\n\
             Path:ssml\r\n\r\n\
             {ssml}"
        );
        ws.send(Message::Text(ssml_msg.into()))
            .await
            .map_err(|e| CoreError::Transport(format!("Edge TTS SSML send failed: {e}")))?;

        let mut audio_buf = Vec::new();
        loop {
            let next_msg = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = ws.close(None).await;
                    return Err(CoreError::Transport("Edge TTS synthesis cancelled".into()));
                }
                msg = ws.next() => msg,
            };

            let Some(msg_res) = next_msg else {
                break;
            };
            let msg = msg_res
                .map_err(|e| CoreError::Transport(format!("Edge TTS receive error: {e}")))?;

            match msg {
                Message::Binary(data) => {
                    if data.len() >= 2 {
                        let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                        if data.len() >= 2 + header_len {
                            let header = String::from_utf8_lossy(&data[2..2 + header_len]);
                            if header.contains("Path:audio") {
                                audio_buf.extend_from_slice(&data[2 + header_len..]);
                            }
                        }
                    }
                }
                Message::Text(txt) => {
                    if txt.contains("Path:turn.end") {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }

        if audio_buf.is_empty() {
            return Err(CoreError::Transport(
                "Edge TTS returned no audio frames".into(),
            ));
        }

        Ok(SynthesizedAudio {
            bytes: audio_buf,
            mime_type: "audio/mpeg".to_string(),
        })
    }
}

/// Marker/stub for `Browser` provider kind (Web Speech API runs client-side in `fero-gui`).
#[derive(Debug, Default, Clone, Copy)]
pub struct BrowserNativeMarker;

#[async_trait]
impl SttProvider for BrowserNativeMarker {
    fn id(&self) -> &'static str {
        "browser"
    }

    fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            supports_stt: true,
            supports_tts: false,
            supports_streaming_tts: false,
            supports_realtime_duplex: false,
            requires_api_key: false,
        }
    }

    async fn transcribe(&self, _audio: AudioPayload, _opts: &SttOptions) -> Result<Transcript> {
        Err(CoreError::InvalidParams(
            "Browser STT runs client-side via Web Speech API in fero-gui".into(),
        ))
    }

    async fn health_check(&self) -> Result<String> {
        Ok("Browser native Web Speech API (client-side)".into())
    }
}

#[async_trait]
impl TtsProvider for BrowserNativeMarker {
    fn id(&self) -> &'static str {
        "browser"
    }

    fn capabilities(&self) -> VoiceCapabilities {
        VoiceCapabilities {
            supports_stt: false,
            supports_tts: true,
            supports_streaming_tts: true,
            supports_realtime_duplex: false,
            requires_api_key: false,
        }
    }

    async fn synthesize(
        &self,
        _text: &str,
        _opts: &TtsOptions,
        _cancel: CancellationToken,
    ) -> Result<SynthesizedAudio> {
        Err(CoreError::InvalidParams(
            "Browser TTS runs client-side via Web Speech API in fero-gui".into(),
        ))
    }
}

fn mime_for_audio_format(format: &str) -> &'static str {
    match format.trim().to_ascii_lowercase().as_str() {
        "wav" => "audio/wav",
        "opus" => "audio/opus",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "pcm" => "audio/pcm",
        _ => "audio/mpeg",
    }
}

fn format_http_error(stage: &str, status: reqwest::StatusCode, body: &str) -> CoreError {
    let redacted = redact_secrets(body);
    let snippet: String = redacted.chars().take(240).collect();
    let hint = match status.as_u16() {
        401 | 403 => "authentication failed (check API key env var)",
        404 => "endpoint not found (check base_url)",
        429 => "rate limited",
        500..=599 => "upstream server error",
        _ => "request rejected",
    };
    CoreError::Transport(format!("{stage} HTTP {status} ({hint}): {snippet}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::State,
        http::{HeaderMap, StatusCode},
        routing::post,
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockState {
        last_auth: Arc<Mutex<Option<String>>>,
        last_multipart_body: Arc<Mutex<Option<String>>>,
        force_status: Option<StatusCode>,
        delay_ms: u64,
    }

    async fn spawn_mock_server(state: MockState) -> String {
        let app =
            Router::new()
                .route(
                    "/audio/transcriptions",
                    post(
                        |State(st): State<MockState>,
                         headers: HeaderMap,
                         body: axum::body::Bytes| async move {
                            let auth = headers
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .map(|s| s.to_string());
                            *st.last_auth.lock().unwrap() = auth;
                            *st.last_multipart_body.lock().unwrap() =
                                Some(String::from_utf8_lossy(&body).into_owned());
                            if let Some(code) = st.force_status {
                                return (code, Json(serde_json::json!({"error": "forced"})));
                            }
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "text": "merhaba dünya",
                                    "language": "tr",
                                    "duration": 1.25
                                })),
                            )
                        },
                    ),
                )
                .route(
                    "/audio/speech",
                    post(
                        |State(st): State<MockState>,
                         headers: HeaderMap,
                         Json(body): Json<serde_json::Value>| async move {
                            let auth = headers
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .map(|s| s.to_string());
                            *st.last_auth.lock().unwrap() = auth;
                            if st.delay_ms > 0 {
                                tokio::time::sleep(std::time::Duration::from_millis(st.delay_ms))
                                    .await;
                            }
                            if let Some(code) = st.force_status {
                                return (code, Vec::<u8>::new());
                            }
                            assert!(body.get("input").is_some());
                            (StatusCode::OK, b"FAKE_MP3_BYTES".to_vec())
                        },
                    ),
                )
                .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn stt_omits_auth_when_key_empty_and_sends_when_present() {
        let state = MockState::default();
        let base_url = spawn_mock_server(state.clone()).await;

        let local_stt = OpenAiCompatStt::new(&base_url, Some("   ".into())).unwrap();
        let payload = AudioPayload {
            bytes: vec![1, 2, 3, 4],
            mime_type: "audio/webm".into(),
            filename: "clip.webm".into(),
        };
        let opts = SttOptions {
            language: "tr".into(),
            model: "whisper-1".into(),
            prompt: None,
        };
        let res = local_stt.transcribe(payload.clone(), &opts).await.unwrap();
        assert_eq!(res.text, "merhaba dünya");
        assert_eq!(res.duration_ms, Some(1250));
        assert!(state.last_auth.lock().unwrap().is_none());

        let cloud_stt = OpenAiCompatStt::new(&base_url, Some("sk-test-secret".into())).unwrap();
        let _ = cloud_stt.transcribe(payload, &opts).await.unwrap();
        assert_eq!(
            state.last_auth.lock().unwrap().as_deref(),
            Some("Bearer sk-test-secret")
        );
    }

    #[tokio::test]
    async fn stt_returns_clear_error_on_401() {
        let state = MockState {
            force_status: Some(StatusCode::UNAUTHORIZED),
            ..Default::default()
        };
        let base_url = spawn_mock_server(state).await;
        let stt = OpenAiCompatStt::new(&base_url, Some("bad-key".into())).unwrap();
        let err = stt
            .transcribe(
                AudioPayload {
                    bytes: vec![1, 2],
                    mime_type: "audio/wav".into(),
                    filename: "a.wav".into(),
                },
                &SttOptions {
                    language: "auto".into(),
                    model: "whisper-1".into(),
                    prompt: None,
                },
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("401"));
        assert!(err.to_string().contains("authentication failed"));
    }

    #[tokio::test]
    async fn tts_synthesizes_cancels_and_handles_500() {
        let state = MockState::default();
        let base_url = spawn_mock_server(state).await;
        let tts = OpenAiCompatTts::new(&base_url, None).unwrap();
        let opts = TtsOptions {
            voice: "alloy".into(),
            model: "tts-1".into(),
            speed: 1.0,
            format: "mp3".into(),
        };

        let audio = tts
            .synthesize("Merhaba!", &opts, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(audio.bytes, b"FAKE_MP3_BYTES");
        assert_eq!(audio.mime_type, "audio/mpeg");

        // Cancellation test
        let slow_state = MockState {
            delay_ms: 500,
            ..Default::default()
        };
        let slow_url = spawn_mock_server(slow_state).await;
        let slow_tts = OpenAiCompatTts::new(&slow_url, None).unwrap();
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            cancel_clone.cancel();
        });
        let err = slow_tts
            .synthesize("Yavaş", &opts, cancel)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cancelled"));

        // 500 error test
        let err_state = MockState {
            force_status: Some(StatusCode::INTERNAL_SERVER_ERROR),
            ..Default::default()
        };
        let err_url = spawn_mock_server(err_state).await;
        let err_tts = OpenAiCompatTts::new(&err_url, None).unwrap();
        let err = err_tts
            .synthesize("Hata", &opts, CancellationToken::new())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("500"));
    }

    #[test]
    fn edge_tts_escapes_xml_in_ssml() {
        let ssml = EdgeTts::build_ssml("a < b & c > d \"e\" 'f'", "tr-TR-AhmetNeural", 1.25);
        assert!(ssml.contains("a &lt; b &amp; c &gt; d &quot;e&quot; &apos;f&apos;"));
        assert!(ssml.contains("rate='+25%'"));
        assert!(ssml.contains("name='tr-TR-AhmetNeural'"));
    }

    #[tokio::test]
    async fn stt_sends_temperature_zero_and_prompt_in_multipart() {
        let state = MockState::default();
        let base_url = spawn_mock_server(state.clone()).await;

        let stt = OpenAiCompatStt::new(&base_url, None).unwrap();
        let payload = AudioPayload {
            bytes: vec![1, 2, 3, 4],
            mime_type: "audio/webm".into(),
            filename: "clip.webm".into(),
        };
        let opts = SttOptions {
            language: "tr".into(),
            model: "whisper-1".into(),
            prompt: Some("  Fero, Rust, SQLite, endpoint  ".into()),
        };

        let res = stt.transcribe(payload.clone(), &opts).await.unwrap();
        assert!(!res.ignored);
        assert_eq!(res.ignore_reason, None);

        let body = state
            .last_multipart_body
            .lock()
            .unwrap()
            .clone()
            .expect("multipart body captured");
        assert!(
            body.contains("name=\"temperature\"\r\n\r\n0\r\n"),
            "expected temperature=0 in multipart body: {body}"
        );
        assert!(
            body.contains("name=\"prompt\"\r\n\r\nFero, Rust, SQLite, endpoint\r\n"),
            "expected trimmed prompt in multipart body: {body}"
        );

        // Blank prompt should not emit a prompt part, but still emits temperature=0.
        let opts_blank = SttOptions {
            language: "tr".into(),
            model: "whisper-1".into(),
            prompt: Some("   ".into()),
        };
        let _ = stt.transcribe(payload, &opts_blank).await.unwrap();
        let body_blank = state
            .last_multipart_body
            .lock()
            .unwrap()
            .clone()
            .expect("multipart body captured");
        assert!(body_blank.contains("name=\"temperature\"\r\n\r\n0\r\n"));
        assert!(!body_blank.contains("name=\"prompt\""));
    }
}
