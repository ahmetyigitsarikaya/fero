//! Opt-in modular Voice Chat configuration and capability types.
//!
//! When `[voice]` is omitted or `enabled = false` (or both `stt.provider` and `tts.provider`
//! are `"none"`), Fero's voice subsystem remains completely passive with zero background resources.

use serde::{Deserialize, Serialize};

/// Operating mode for the opt-in voice chat pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceMode {
    Off,
    DictationOnly,
    #[default]
    PushToTalk,
    HandsFree,
}

/// Origin modality of a user turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InputModality {
    #[default]
    Text,
    Voice,
}

/// Supported Speech-to-Text provider adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SttProviderKind {
    #[default]
    None,
    Browser,
    OpenaiCompat,
}

/// Supported Text-to-Speech provider adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TtsProviderKind {
    #[default]
    None,
    Browser,
    EdgeTts,
    OpenaiCompat,
}

/// Speech-to-Text provider configuration (`[voice.stt]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SttProviderConfig {
    #[serde(default)]
    pub provider: SttProviderKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_domain_vocabulary")]
    pub domain_vocabulary: Vec<String>,
    #[serde(default = "default_true")]
    pub filter_hallucinations: bool,
    #[serde(default = "default_pre_roll_ms")]
    pub pre_roll_ms: u32,
}

impl Default for SttProviderConfig {
    fn default() -> Self {
        Self {
            provider: SttProviderKind::None,
            base_url: String::new(),
            api_key_env: String::new(),
            model: String::new(),
            domain_vocabulary: default_domain_vocabulary(),
            filter_hallucinations: true,
            pre_roll_ms: default_pre_roll_ms(),
        }
    }
}

/// Text-to-Speech provider configuration (`[voice.tts]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TtsProviderConfig {
    #[serde(default)]
    pub provider: TtsProviderKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_tts_voice")]
    pub voice: String,
    #[serde(default = "default_tts_speed")]
    pub speed: f32,
    #[serde(default = "default_tts_format")]
    pub format: String,
}

impl Default for TtsProviderConfig {
    fn default() -> Self {
        Self {
            provider: TtsProviderKind::None,
            base_url: String::new(),
            api_key_env: String::new(),
            model: String::new(),
            voice: default_tts_voice(),
            speed: default_tts_speed(),
            format: default_tts_format(),
        }
    }
}

/// Complete opt-in voice chat configuration (`[voice]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_voice_mode")]
    pub mode: VoiceMode,
    #[serde(default = "default_voice_language")]
    pub language: String,
    #[serde(default = "default_true")]
    pub auto_send: bool,
    #[serde(default = "default_true")]
    pub speak_responses: bool,
    #[serde(default = "default_true")]
    pub barge_in: bool,
    #[serde(default = "default_vad_silence_ms")]
    pub vad_silence_ms: u64,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    #[serde(default)]
    pub read_code_blocks: bool,
    #[serde(default = "default_barge_in_min_speech_ms")]
    pub barge_in_min_speech_ms: u32,
    #[serde(default = "default_barge_in_stop_words")]
    pub barge_in_stop_words: Vec<String>,
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default)]
    pub stt: SttProviderConfig,
    #[serde(default)]
    pub tts: TtsProviderConfig,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: default_voice_mode(),
            language: default_voice_language(),
            auto_send: true,
            speak_responses: true,
            barge_in: true,
            vad_silence_ms: default_vad_silence_ms(),
            vad_threshold: default_vad_threshold(),
            read_code_blocks: false,
            barge_in_min_speech_ms: default_barge_in_min_speech_ms(),
            barge_in_stop_words: default_barge_in_stop_words(),
            input_device_id: None,
            stt: SttProviderConfig::default(),
            tts: TtsProviderConfig::default(),
        }
    }
}

impl VoiceConfig {
    /// Returns `true` only when the user explicitly enabled voice AND configured
    /// at least one active STT or TTS provider.
    pub fn is_active(&self) -> bool {
        self.enabled
            && self.mode != VoiceMode::Off
            && (self.stt.provider != SttProviderKind::None
                || self.tts.provider != TtsProviderKind::None)
    }

    /// Returns `true` when STT is active.
    pub fn is_stt_active(&self) -> bool {
        self.enabled && self.mode != VoiceMode::Off && self.stt.provider != SttProviderKind::None
    }

    /// Returns `true` when TTS is active and response speech is enabled.
    pub fn is_tts_active(&self) -> bool {
        self.enabled
            && self.mode != VoiceMode::Off
            && self.mode != VoiceMode::DictationOnly
            && self.speak_responses
            && self.tts.provider != TtsProviderKind::None
    }

    /// Clamp numeric thresholds into safe operational bounds.
    pub fn sanitized(mut self) -> Self {
        self.vad_silence_ms = self.vad_silence_ms.clamp(300, 5_000);
        self.vad_threshold = self.vad_threshold.clamp(0.002, 0.25);
        self.tts.speed = self.tts.speed.clamp(0.5, 2.0);
        self.stt.pre_roll_ms = self.stt.pre_roll_ms.clamp(100, 1_500);
        self.barge_in_min_speech_ms = self.barge_in_min_speech_ms.clamp(100, 1_000);
        if self.language.trim().is_empty() {
            self.language = default_voice_language();
        }
        if self.tts.voice.trim().is_empty() {
            self.tts.voice = default_tts_voice();
        }
        if self.tts.format.trim().is_empty() {
            self.tts.format = default_tts_format();
        }
        self
    }
}

/// Capability metadata for STT / TTS / future RealtimeVoice providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct VoiceCapabilities {
    pub supports_stt: bool,
    pub supports_tts: bool,
    pub supports_streaming_tts: bool,
    pub supports_realtime_duplex: bool,
    pub requires_api_key: bool,
}

/// Sanitized runtime status returned by `voice.status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceStatusSnapshot {
    pub active: bool,
    pub stt_active: bool,
    pub tts_active: bool,
    pub config: VoiceConfig,
    pub stt_has_key: bool,
    pub tts_has_key: bool,
}

fn default_true() -> bool {
    true
}
fn default_voice_mode() -> VoiceMode {
    VoiceMode::PushToTalk
}
fn default_voice_language() -> String {
    "tr".to_string()
}
fn default_vad_silence_ms() -> u64 {
    1100
}
fn default_vad_threshold() -> f32 {
    0.018
}
fn default_tts_voice() -> String {
    "tr-TR-AhmetNeural".to_string()
}
fn default_tts_speed() -> f32 {
    1.0
}
fn default_tts_format() -> String {
    "mp3".to_string()
}
fn default_pre_roll_ms() -> u32 {
    450
}
fn default_barge_in_min_speech_ms() -> u32 {
    260
}
fn default_domain_vocabulary() -> Vec<String> {
    [
        "Fero",
        "Rust",
        "Node.js",
        "TypeScript",
        "React",
        "SQLite",
        "Docker",
        "API",
        "endpoint",
        "backend",
        "frontend",
        "prompt",
        "MCP",
        "sub-agent",
        "swarm",
        "git",
        "commit",
        "deploy",
        "terminal",
        "browser",
        "Chatterbox",
        "Whisper",
        "config.toml",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}
fn default_barge_in_stop_words() -> Vec<String> {
    [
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
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_voice_config_is_strictly_passive() {
        let cfg = VoiceConfig::default();
        assert!(!cfg.enabled);
        assert!(!cfg.is_active());
        assert!(!cfg.is_stt_active());
        assert!(!cfg.is_tts_active());
    }

    #[test]
    fn mix_and_match_activation_rules() {
        let mut cfg = VoiceConfig {
            enabled: true,
            ..VoiceConfig::default()
        };
        // enabled=true but both providers are none -> still inactive
        assert!(!cfg.is_active());

        // Dictation-only: STT browser, TTS none
        cfg.stt.provider = SttProviderKind::Browser;
        assert!(cfg.is_active());
        assert!(cfg.is_stt_active());
        assert!(!cfg.is_tts_active());

        // Full duplex mix-and-match: STT Groq + TTS Edge
        cfg.tts.provider = TtsProviderKind::EdgeTts;
        assert!(cfg.is_tts_active());

        // DictationOnly mode disables TTS even if configured
        cfg.mode = VoiceMode::DictationOnly;
        assert!(cfg.is_stt_active());
        assert!(!cfg.is_tts_active());
    }
}
