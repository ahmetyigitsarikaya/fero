//! Opt-in Modular Voice Chat Engine (`VoiceManager`).
//!
//! When voice is disabled or both providers are `None`, zero background tasks
//! are spawned and `start_speech_session` returns `None` immediately.

pub mod chunker;
pub mod providers;
pub mod traits;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use fero_protocol::voice::{SttProviderKind, TtsProviderKind, VoiceConfig, VoiceStatusSnapshot};
use fero_protocol::DaemonEvent;
use tokio::sync::{mpsc, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bus::EventBus;
use crate::error::{CoreError, Result};
use crate::llm::catalog::lookup_env_key;
use crate::telemetry::redact_secrets;

pub use chunker::{sanitize_for_speech, SentenceSpeechChunker, SpeechTextSanitizer};
pub use providers::{BrowserNativeMarker, EdgeTts, OpenAiCompatStt, OpenAiCompatTts};
pub use traits::{
    AudioPayload, RealtimeVoiceEvent, RealtimeVoiceProvider, SttOptions, SttProvider,
    SynthesizedAudio, Transcript, TtsOptions, TtsProvider,
};

struct VoiceManagerInner {
    config: RwLock<VoiceConfig>,
    bus: EventBus,
    active_cancel: StdMutex<Option<CancellationToken>>,
    generation: AtomicU64,
}

/// Thread-safe coordinator for opt-in STT, TTS, streaming speech synthesis, and barge-in.
#[derive(Clone)]
pub struct VoiceManager {
    inner: Arc<VoiceManagerInner>,
}

/// Handle returned by [`VoiceManager::start_speech_session`] for streaming LLM deltas.
pub struct VoiceSpeechHandle {
    tx: mpsc::Sender<String>,
}

impl VoiceSpeechHandle {
    /// Forward an incremental LLM text delta to the background speech worker.
    pub async fn push_delta(&self, delta: &str) {
        if !delta.is_empty() {
            let _ = self.tx.send(delta.to_string()).await;
        }
    }

    /// Close the delta stream so any buffered final sentence is flushed and spoken.
    pub async fn finish(self) {
        drop(self.tx);
    }
}

impl VoiceManager {
    pub fn new(config: VoiceConfig, bus: EventBus) -> Self {
        Self {
            inner: Arc::new(VoiceManagerInner {
                config: RwLock::new(config.sanitized()),
                bus,
                active_cancel: StdMutex::new(None),
                generation: AtomicU64::new(0),
            }),
        }
    }

    /// Return a snapshot of the current sanitized [`VoiceConfig`].
    pub async fn config(&self) -> VoiceConfig {
        self.inner.config.read().await.clone()
    }

    /// Update configuration, cancel active playback if TTS is disabled, and emit `VoiceConfigChanged`.
    pub async fn update_config(&self, cfg: VoiceConfig) {
        let sanitized = cfg.sanitized();
        let tts_active = sanitized.is_tts_active();
        {
            let mut guard = self.inner.config.write().await;
            *guard = sanitized.clone();
        }
        if !tts_active {
            self.cancel_playback(None, "tts_disabled").await;
        }
        let _ = self
            .inner
            .bus
            .emit(None, DaemonEvent::VoiceConfigChanged { config: sanitized })
            .await;
    }

    /// Return sanitized runtime voice status without exposing API key values.
    pub async fn status(&self) -> VoiceStatusSnapshot {
        let cfg = self.config().await;
        let stt_has_key = resolve_env_key_present(&cfg.stt.api_key_env);
        let tts_has_key = resolve_env_key_present(&cfg.tts.api_key_env);
        VoiceStatusSnapshot {
            active: cfg.is_active(),
            stt_active: cfg.is_stt_active(),
            tts_active: cfg.is_tts_active(),
            stt_has_key,
            tts_has_key,
            config: cfg,
        }
    }

    /// Build the configured STT provider adapter (mix-and-match).
    pub fn build_stt_provider(cfg: &VoiceConfig) -> Option<Arc<dyn SttProvider>> {
        if !cfg.is_stt_active() {
            return None;
        }
        match cfg.stt.provider {
            SttProviderKind::None => None,
            SttProviderKind::Browser => Some(Arc::new(BrowserNativeMarker)),
            SttProviderKind::OpenaiCompat => {
                let api_key = resolve_optional_env_key(&cfg.stt.api_key_env);
                OpenAiCompatStt::new(&cfg.stt.base_url, api_key)
                    .ok()
                    .map(|p| Arc::new(p) as Arc<dyn SttProvider>)
            }
        }
    }

    /// Build the configured TTS provider adapter (mix-and-match).
    pub fn build_tts_provider(cfg: &VoiceConfig) -> Option<Arc<dyn TtsProvider>> {
        if !cfg.is_tts_active() {
            return None;
        }
        match cfg.tts.provider {
            TtsProviderKind::None => None,
            TtsProviderKind::Browser => Some(Arc::new(BrowserNativeMarker)),
            TtsProviderKind::EdgeTts => Some(Arc::new(EdgeTts::new())),
            TtsProviderKind::OpenaiCompat => {
                let api_key = resolve_optional_env_key(&cfg.tts.api_key_env);
                OpenAiCompatTts::new(&cfg.tts.base_url, api_key)
                    .ok()
                    .map(|p| Arc::new(p) as Arc<dyn TtsProvider>)
            }
        }
    }

    /// Transcribe an audio clip using the configured backend STT provider.
    pub async fn transcribe(&self, audio: AudioPayload) -> Result<Transcript> {
        self.transcribe_with_context(audio, None, None).await
    }

    /// Transcribe an audio clip with Whisper prompt biasing and hallucination filtering.
    pub async fn transcribe_with_context(
        &self,
        audio: AudioPayload,
        session_id: Option<Uuid>,
        context_hint: Option<&str>,
    ) -> Result<Transcript> {
        let cfg = self.config().await;
        if !cfg.is_stt_active() {
            return Err(CoreError::Config("Voice STT is not enabled".into()));
        }
        if cfg.stt.provider == SttProviderKind::Browser {
            return Err(CoreError::InvalidParams(
                "STT is set to browser native; transcribe on client".into(),
            ));
        }
        let provider = Self::build_stt_provider(&cfg)
            .ok_or_else(|| CoreError::Config("STT provider could not be initialized".into()))?;
        let prompt = build_stt_prompt(&cfg.stt.domain_vocabulary, context_hint);
        let opts = SttOptions {
            language: cfg.language.clone(),
            model: cfg.stt.model.clone(),
            prompt: (!prompt.is_empty()).then_some(prompt),
        };
        let transcript = provider.transcribe(audio, &opts).await?;
        if cfg.stt.filter_hallucinations && is_whisper_hallucination(&transcript.text) {
            let reason = "hallucination_or_noise".to_string();
            let _ = self
                .inner
                .bus
                .emit(
                    session_id,
                    DaemonEvent::VoiceTranscriptIgnored {
                        session_id,
                        reason: reason.clone(),
                    },
                )
                .await;
            return Ok(Transcript {
                text: String::new(),
                language: transcript.language,
                duration_ms: transcript.duration_ms,
                ignored: true,
                ignore_reason: Some(reason),
            });
        }
        Ok(transcript)
    }

    /// Interrupt active TTS playback for a session and emit `VoiceInterrupted`.
    pub async fn interrupt(&self, session_id: Uuid, reason: &str, stop_only: bool) {
        self.cancel_playback(Some(session_id), reason).await;
        let _ = self
            .inner
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::VoiceInterrupted {
                    session_id,
                    reason: reason.to_string(),
                    stop_only,
                },
            )
            .await;
    }

    /// Immediately cancel any active TTS playback/synthesis (barge-in) and emit `VoicePlaybackStopped`.
    pub async fn cancel_playback(&self, session_id: Option<Uuid>, reason: &str) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        let token_to_cancel = {
            let mut guard = self
                .inner
                .active_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(token) = token_to_cancel {
            token.cancel();
        }
        let _ = self
            .inner
            .bus
            .emit(
                session_id,
                DaemonEvent::VoicePlaybackStopped {
                    session_id: session_id.unwrap_or_else(Uuid::nil),
                    reason: reason.to_string(),
                },
            )
            .await;
    }

    /// Synthesize and emit a complete response text sequentially, respecting barge-in cancellation.
    pub async fn speak_text_once(
        &self,
        session_id: Uuid,
        turn_id: &str,
        text: &str,
    ) -> Result<usize> {
        let cfg = self.config().await;
        if !cfg.is_tts_active() || cfg.tts.provider == TtsProviderKind::Browser {
            return Ok(0);
        }
        let Some(provider) = Self::build_tts_provider(&cfg) else {
            return Ok(0);
        };

        let (gen, cancel) = self.begin_playback_generation();
        let opts = tts_options_from_config(&cfg);
        let mut chunker = SentenceSpeechChunker::new();
        let mut sentences = chunker.push_delta(text, cfg.read_code_blocks);
        if let Some(tail) = chunker.flush(cfg.read_code_blocks) {
            sentences.push(tail);
        }

        if sentences.is_empty() {
            return Ok(0);
        }

        let _ = self
            .inner
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::VoiceSpeechStarted {
                    session_id,
                    turn_id: turn_id.to_string(),
                },
            )
            .await;

        let mut spoken_count = 0usize;
        for (idx, sentence) in sentences.into_iter().enumerate() {
            if cancel.is_cancelled() || self.inner.generation.load(Ordering::SeqCst) != gen {
                break;
            }
            match provider.synthesize(&sentence, &opts, cancel.clone()).await {
                Ok(audio) => {
                    if cancel.is_cancelled() || self.inner.generation.load(Ordering::SeqCst) != gen
                    {
                        break;
                    }
                    let _ = self
                        .inner
                        .bus
                        .emit(
                            Some(session_id),
                            DaemonEvent::VoiceAudioChunk {
                                session_id,
                                turn_id: turn_id.to_string(),
                                sentence_index: idx,
                                text: sentence,
                                mime_type: audio.mime_type,
                                audio_base64: encode_base64(&audio.bytes),
                            },
                        )
                        .await;
                    spoken_count += 1;
                }
                Err(err) => {
                    if !cancel.is_cancelled() {
                        let _ = self
                            .inner
                            .bus
                            .emit(
                                Some(session_id),
                                DaemonEvent::VoiceError {
                                    session_id: Some(session_id),
                                    stage: "tts".to_string(),
                                    message: redact_secrets(&err.to_string()),
                                },
                            )
                            .await;
                    }
                    break;
                }
            }
        }

        let _ = self
            .inner
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::VoiceSpeechEnded {
                    session_id,
                    turn_id: turn_id.to_string(),
                    sentence_count: spoken_count,
                },
            )
            .await;

        Ok(spoken_count)
    }

    /// Start a streaming speech synthesis session for an assistant turn.
    ///
    /// **STRICT OPT-IN**: Returns `None` immediately when TTS is disabled or set to `Browser`,
    /// spawning zero background tasks.
    pub async fn start_speech_session(
        &self,
        session_id: Uuid,
        turn_id: String,
    ) -> Option<VoiceSpeechHandle> {
        let cfg = self.config().await;
        if !cfg.is_tts_active() || cfg.tts.provider == TtsProviderKind::Browser {
            return None;
        }
        let provider = Self::build_tts_provider(&cfg)?;
        let (gen, cancel) = self.begin_playback_generation();
        let opts = tts_options_from_config(&cfg);
        let read_code_blocks = cfg.read_code_blocks;
        let inner = self.inner.clone();

        let (tx, mut rx) = mpsc::channel::<String>(128);

        tokio::spawn(async move {
            let mut chunker = SentenceSpeechChunker::new();
            let mut started = false;
            let mut sentence_index = 0usize;

            while let Some(delta) = tokio::select! {
                _ = cancel.cancelled() => None,
                msg = rx.recv() => msg,
            } {
                if cancel.is_cancelled() || inner.generation.load(Ordering::SeqCst) != gen {
                    break;
                }
                let completed = chunker.push_delta(&delta, read_code_blocks);
                for sentence in completed {
                    if !synthesize_and_emit_sentence(
                        &inner,
                        &provider,
                        &opts,
                        &cancel,
                        gen,
                        session_id,
                        &turn_id,
                        &mut started,
                        &mut sentence_index,
                        sentence,
                    )
                    .await
                    {
                        break;
                    }
                }
            }

            if !cancel.is_cancelled() && inner.generation.load(Ordering::SeqCst) == gen {
                if let Some(tail) = chunker.flush(read_code_blocks) {
                    let _ = synthesize_and_emit_sentence(
                        &inner,
                        &provider,
                        &opts,
                        &cancel,
                        gen,
                        session_id,
                        &turn_id,
                        &mut started,
                        &mut sentence_index,
                        tail,
                    )
                    .await;
                }
            }

            if started {
                let _ = inner
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::VoiceSpeechEnded {
                            session_id,
                            turn_id,
                            sentence_count: sentence_index,
                        },
                    )
                    .await;
            }
        });

        Some(VoiceSpeechHandle { tx })
    }

    /// Synthesize a short sample phrase to verify TTS configuration.
    pub async fn test_tts(&self, sample_text: Option<&str>) -> Result<serde_json::Value> {
        let cfg = self.config().await;
        if !cfg.enabled || cfg.tts.provider == TtsProviderKind::None {
            return Err(CoreError::Config("TTS provider is not configured".into()));
        }
        if cfg.tts.provider == TtsProviderKind::Browser {
            return Ok(serde_json::json!({
                "ok": true,
                "mode": "browser_native",
                "provider": "browser",
            }));
        }

        let provider = Self::build_tts_provider(&cfg)
            .ok_or_else(|| CoreError::Config("TTS provider could not be initialized".into()))?;
        let text = sample_text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Merhaba, ses sistemi hazır.");
        let opts = tts_options_from_config(&cfg);
        let audio = provider
            .synthesize(text, &opts, CancellationToken::new())
            .await?;

        Ok(serde_json::json!({
            "ok": true,
            "provider": provider.id(),
            "voice": opts.voice,
            "bytes": audio.bytes.len(),
            "mime_type": audio.mime_type,
            "audio_base64": encode_base64(&audio.bytes),
        }))
    }

    /// Verify STT configuration, env key presence, and endpoint reachability without leaking secrets.
    pub async fn test_stt(&self) -> Result<serde_json::Value> {
        let cfg = self.config().await;
        if !cfg.enabled || cfg.stt.provider == SttProviderKind::None {
            return Err(CoreError::Config("STT provider is not configured".into()));
        }
        if cfg.stt.provider == SttProviderKind::Browser {
            return Ok(serde_json::json!({
                "ok": true,
                "mode": "browser_native",
                "provider": "browser",
            }));
        }

        let has_key = resolve_env_key_present(&cfg.stt.api_key_env);
        let provider = Self::build_stt_provider(&cfg)
            .ok_or_else(|| CoreError::Config("STT provider could not be initialized".into()))?;
        let detail = provider.health_check().await?;

        Ok(serde_json::json!({
            "ok": true,
            "provider": provider.id(),
            "has_key": has_key,
            "detail": redact_secrets(&detail),
        }))
    }

    fn begin_playback_generation(&self) -> (u64, CancellationToken) {
        let gen = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let new_token = CancellationToken::new();
        let prev = {
            let mut guard = self
                .inner
                .active_cancel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.replace(new_token.clone())
        };
        if let Some(old) = prev {
            old.cancel();
        }
        (gen, new_token)
    }
}

#[allow(clippy::too_many_arguments)]
async fn synthesize_and_emit_sentence(
    inner: &Arc<VoiceManagerInner>,
    provider: &Arc<dyn TtsProvider>,
    opts: &TtsOptions,
    cancel: &CancellationToken,
    gen: u64,
    session_id: Uuid,
    turn_id: &str,
    started: &mut bool,
    sentence_index: &mut usize,
    sentence: String,
) -> bool {
    if cancel.is_cancelled() || inner.generation.load(Ordering::SeqCst) != gen {
        return false;
    }
    match provider.synthesize(&sentence, opts, cancel.clone()).await {
        Ok(audio) => {
            if cancel.is_cancelled() || inner.generation.load(Ordering::SeqCst) != gen {
                return false;
            }
            if !*started {
                *started = true;
                let _ = inner
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::VoiceSpeechStarted {
                            session_id,
                            turn_id: turn_id.to_string(),
                        },
                    )
                    .await;
            }
            let _ = inner
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::VoiceAudioChunk {
                        session_id,
                        turn_id: turn_id.to_string(),
                        sentence_index: *sentence_index,
                        text: sentence,
                        mime_type: audio.mime_type,
                        audio_base64: encode_base64(&audio.bytes),
                    },
                )
                .await;
            *sentence_index += 1;
            true
        }
        Err(err) => {
            if !cancel.is_cancelled() {
                let _ = inner
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::VoiceError {
                            session_id: Some(session_id),
                            stage: "tts".to_string(),
                            message: redact_secrets(&err.to_string()),
                        },
                    )
                    .await;
            }
            false
        }
    }
}

fn tts_options_from_config(cfg: &VoiceConfig) -> TtsOptions {
    TtsOptions {
        voice: cfg.tts.voice.clone(),
        model: cfg.tts.model.clone(),
        speed: cfg.tts.speed,
        format: cfg.tts.format.clone(),
    }
}

fn resolve_optional_env_key(env_name: &str) -> Option<String> {
    let trimmed = env_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    lookup_env_key(trimmed)
}

fn resolve_env_key_present(env_name: &str) -> bool {
    resolve_optional_env_key(env_name).is_some()
}

const MAX_STT_PROMPT_CHARS: usize = 500;
const MAX_CONTEXT_HINT_CHARS: usize = 180;

/// Build a concise Whisper biasing prompt from domain vocabulary and an optional context hint.
pub fn build_stt_prompt(domain_vocab: &[String], context_hint: Option<&str>) -> String {
    let hint = context_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed
                .chars()
                .take(MAX_CONTEXT_HINT_CHARS)
                .collect::<String>()
        });

    let vocab_budget = match &hint {
        Some(h) => MAX_STT_PROMPT_CHARS.saturating_sub(h.chars().count() + 2),
        None => MAX_STT_PROMPT_CHARS,
    };

    let mut vocab = String::new();
    for raw in domain_vocab {
        let term = raw.trim();
        if term.is_empty() {
            continue;
        }
        let sep_len = if vocab.is_empty() { 0 } else { 2 };
        let next_len = vocab.chars().count() + sep_len + term.chars().count();
        if next_len > vocab_budget {
            break;
        }
        if !vocab.is_empty() {
            vocab.push_str(", ");
        }
        vocab.push_str(term);
    }

    let combined = match (vocab.is_empty(), hint) {
        (true, None) => String::new(),
        (true, Some(h)) => h,
        (false, None) => vocab,
        (false, Some(h)) => format!("{vocab}. {h}"),
    };

    combined
        .chars()
        .take(MAX_STT_PROMPT_CHARS)
        .collect::<String>()
}

fn normalize_for_voice_match(text: &str) -> String {
    let replaced = text.replace('İ', "i");
    replaced
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Return `true` when `text` is empty, punctuation-only, a known Whisper noise hallucination,
/// or 4+ consecutive identical words.
pub fn is_whisper_hallucination(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }

    let normalized = normalize_for_voice_match(trimmed);
    const HALLUCINATIONS: &[&str] = &[
        "altyazı",
        "altyazı m.k.",
        "m.k.",
        "abone ol",
        "izlediğiniz için teşekkür",
        "thanks for watching",
        "subtitles by",
    ];
    if HALLUCINATIONS
        .iter()
        .any(|pattern| normalized.contains(pattern))
    {
        return true;
    }

    let words: Vec<String> = normalized
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty())
        .collect();

    if words.is_empty() {
        return true;
    }

    let mut run = 0usize;
    let mut prev: Option<&str> = None;
    for w in &words {
        if prev == Some(w.as_str()) {
            run += 1;
            if run >= 4 {
                return true;
            }
        } else {
            prev = Some(w.as_str());
            run = 1;
        }
    }

    false
}

fn normalize_command_text(text: &str) -> String {
    let replaced = text.replace('İ', "i");
    let lower = replaced.to_lowercase();
    let stripped: String = lower
        .chars()
        .map(|c| match c {
            '.' | ',' | '!' | '?' | '…' => ' ',
            _ => c,
        })
        .collect();
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Return `true` only when the entire normalized utterance matches one of `stop_words`.
pub fn is_stop_only_command(text: &str, stop_words: &[String]) -> bool {
    let normalized = normalize_command_text(text);
    if normalized.is_empty() {
        return false;
    }
    stop_words
        .iter()
        .map(|w| normalize_command_text(w))
        .any(|w| !w.is_empty() && w == normalized)
}

/// Minimal stdlib-only RFC 4648 base64 encoder.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if input.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Minimal stdlib-only RFC 4648 base64 decoder.
pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut cleaned = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            cleaned.push(b);
        }
    }
    if cleaned.len() % 4 != 0 {
        return Err(crate::error::CoreError::InvalidParams(
            "invalid base64 length".into(),
        ));
    }
    let mut out = Vec::with_capacity(cleaned.len() / 4 * 3);
    for pair in cleaned.chunks_exact(4) {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (idx, &ch) in pair.iter().enumerate() {
            if ch == b'=' {
                if idx < 2 {
                    return Err(crate::error::CoreError::InvalidParams(
                        "invalid base64 padding".into(),
                    ));
                }
                pad += 1;
                vals[idx] = 0;
            } else if pad > 0 {
                return Err(crate::error::CoreError::InvalidParams(
                    "invalid base64 padding order".into(),
                ));
            } else {
                vals[idx] = match ch {
                    b'A'..=b'Z' => ch - b'A',
                    b'a'..=b'z' => ch - b'a' + 26,
                    b'0'..=b'9' => ch - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => {
                        return Err(crate::error::CoreError::InvalidParams(
                            "invalid base64 character".into(),
                        ))
                    }
                };
            }
        }
        let triple = ((vals[0] as u32) << 18)
            | ((vals[1] as u32) << 12)
            | ((vals[2] as u32) << 6)
            | (vals[3] as u32);
        out.push(((triple >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if pad == 0 {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn opt_in_isolation_returns_none_when_disabled_or_none() {
        let bus = EventBus::memory_only();
        let mgr = VoiceManager::new(VoiceConfig::default(), bus.clone());
        assert!(mgr
            .start_speech_session(Uuid::new_v4(), "turn-1".into())
            .await
            .is_none());

        let mut cfg = VoiceConfig {
            enabled: true,
            ..VoiceConfig::default()
        };
        cfg.tts.provider = TtsProviderKind::None;
        mgr.update_config(cfg).await;
        assert!(mgr
            .start_speech_session(Uuid::new_v4(), "turn-2".into())
            .await
            .is_none());
    }

    #[test]
    fn mix_and_match_provider_creation() {
        let mut cfg = VoiceConfig {
            enabled: true,
            ..VoiceConfig::default()
        };
        cfg.stt.provider = SttProviderKind::OpenaiCompat;
        cfg.stt.base_url = "http://127.0.0.1:8080/v1".into();
        cfg.tts.provider = TtsProviderKind::EdgeTts;

        let stt = VoiceManager::build_stt_provider(&cfg).unwrap();
        let tts = VoiceManager::build_tts_provider(&cfg).unwrap();
        assert_eq!(stt.id(), "openai_compat_stt");
        assert_eq!(tts.id(), "edge_tts");
    }

    #[tokio::test]
    async fn barge_in_cancels_active_token_immediately() {
        let bus = EventBus::memory_only();
        let mgr = VoiceManager::new(VoiceConfig::default(), bus);
        let (_gen, token) = mgr.begin_playback_generation();
        assert!(!token.is_cancelled());

        let sid = Uuid::new_v4();
        mgr.cancel_playback(Some(sid), "user_barge_in").await;
        assert!(token.is_cancelled());
    }

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn whisper_hallucination_rejects_noise_and_accepts_commands() {
        assert!(is_whisper_hallucination("Altyazı M.K."));
        assert!(is_whisper_hallucination("İzlediğiniz için teşekkürler"));
        assert!(is_whisper_hallucination("..."));
        assert!(is_whisper_hallucination("   "));
        assert!(is_whisper_hallucination("evet evet evet evet"));
        assert!(is_whisper_hallucination("Thanks for watching!"));
        assert!(is_whisper_hallucination("Subtitles by someone"));

        assert!(!is_whisper_hallucination("dur"));
        assert!(!is_whisper_hallucination("bekle"));
        assert!(!is_whisper_hallucination("testi çalıştır"));
        assert!(!is_whisper_hallucination("tamam"));
        assert!(!is_whisper_hallucination("stop"));
    }

    #[test]
    fn stop_only_command_distinguishes_pure_stop_from_continuation() {
        let stop_words: Vec<String> = [
            "dur",
            "dur bi",
            "sus",
            "kes",
            "tamam dur",
            "bekle",
            "iptal",
            "stop",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        assert!(is_stop_only_command("Dur.", &stop_words));
        assert!(is_stop_only_command("  Tamam dur! ", &stop_words));
        assert!(is_stop_only_command("bekle…", &stop_words));

        assert!(!is_stop_only_command("dur bunu şöyle yap", &stop_words));
        assert!(!is_stop_only_command("bekle sql ile değiştir", &stop_words));
        assert!(!is_stop_only_command("...", &stop_words));
    }

    #[test]
    fn build_stt_prompt_includes_vocab_and_context_within_bounds() {
        let vocab = vec![
            "Fero".to_string(),
            "Rust".to_string(),
            "SQLite".to_string(),
            "   ".to_string(),
        ];
        let long_hint = "a".repeat(250);
        let prompt = build_stt_prompt(&vocab, Some(&long_hint));
        assert!(prompt.contains("Fero, Rust, SQLite"));
        assert!(prompt.chars().count() <= MAX_STT_PROMPT_CHARS);
        let expected_hint = "a".repeat(MAX_CONTEXT_HINT_CHARS);
        assert!(prompt.ends_with(&expected_hint));

        let huge_vocab: Vec<String> = (0..100).map(|i| format!("term_{i}")).collect();
        let capped = build_stt_prompt(&huge_vocab, Some("aktif oturum"));
        assert!(capped.chars().count() <= MAX_STT_PROMPT_CHARS);
        assert!(capped.contains("term_0"));
        assert!(capped.contains("aktif oturum"));
    }

    #[tokio::test]
    async fn interrupt_cancels_active_token_and_emits_voice_interrupted() {
        let tmp = tempfile::TempDir::new().unwrap();
        let storage = Arc::new(
            crate::storage::SqliteStore::open(tmp.path().join("voice_interrupt.db"))
                .await
                .unwrap(),
        );
        let bus = EventBus::new(storage);
        let mut rx = bus.subscribe();
        let mgr = VoiceManager::new(VoiceConfig::default(), bus);
        let (_gen, token) = mgr.begin_playback_generation();
        assert!(!token.is_cancelled());

        let sid = Uuid::new_v4();
        mgr.interrupt(sid, "user_barge_in", true).await;
        assert!(token.is_cancelled());

        let mut saw_playback_stopped = false;
        let mut saw_interrupted = false;
        while let Ok(env) = rx.try_recv() {
            match env.event {
                DaemonEvent::VoicePlaybackStopped { session_id, reason } => {
                    assert_eq!(session_id, sid);
                    assert_eq!(reason, "user_barge_in");
                    saw_playback_stopped = true;
                }
                DaemonEvent::VoiceInterrupted {
                    session_id,
                    reason,
                    stop_only,
                } => {
                    assert_eq!(session_id, sid);
                    assert_eq!(reason, "user_barge_in");
                    assert!(stop_only);
                    saw_interrupted = true;
                }
                _ => {}
            }
        }
        assert!(saw_playback_stopped);
        assert!(saw_interrupted);
    }
}
