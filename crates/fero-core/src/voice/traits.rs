//! Pure-Rust voice provider traits and data contracts.
//!
//! Includes `SttProvider`, `TtsProvider`, and a future-proof `RealtimeVoiceProvider`
//! slot for full-duplex streaming engines (OpenAI Realtime, Gemini Live, NVIDIA Riva).

use async_trait::async_trait;
use fero_protocol::voice::VoiceCapabilities;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::error::Result;

/// Raw audio input payload submitted for Speech-to-Text transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPayload {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub filename: String,
}

/// Runtime options passed to an [`SttProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SttOptions {
    pub language: String,
    pub model: String,
    #[serde(default)]
    pub prompt: Option<String>,
}

/// Transcribed text returned by an [`SttProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_reason: Option<String>,
}

/// Runtime options passed to a [`TtsProvider`].
#[derive(Debug, Clone, PartialEq)]
pub struct TtsOptions {
    pub voice: String,
    pub model: String,
    pub speed: f32,
    pub format: String,
}

/// Synthesized audio buffer returned by a [`TtsProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SynthesizedAudio {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// Events produced by a full-duplex [`RealtimeVoiceProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeVoiceEvent {
    TranscriptDelta(String),
    AudioDelta(Vec<u8>),
    TurnDone,
    Error(String),
}

/// Speech-to-Text provider abstraction.
#[async_trait]
pub trait SttProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> VoiceCapabilities;
    async fn transcribe(&self, audio: AudioPayload, opts: &SttOptions) -> Result<Transcript>;
    async fn health_check(&self) -> Result<String>;
}

/// Text-to-Speech provider abstraction.
#[async_trait]
pub trait TtsProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> VoiceCapabilities;
    async fn synthesize(
        &self,
        text: &str,
        opts: &TtsOptions,
        cancel: CancellationToken,
    ) -> Result<SynthesizedAudio>;
}

/// Future-proof full-duplex voice provider abstraction
/// (OpenAI Realtime, Gemini Live, NVIDIA Riva).
#[async_trait]
pub trait RealtimeVoiceProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> VoiceCapabilities;
    async fn connect(&self) -> Result<()>;
    async fn send_audio(&self, pcm_bytes: &[u8]) -> Result<()>;
    async fn recv_event(&self) -> Result<Option<RealtimeVoiceEvent>>;
    async fn interrupt(&self) -> Result<()>;
}
