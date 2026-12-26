//! Opt-in FeroInteraction configuration, state, annotation, and emergency takeover types.

use serde::{Deserialize, Serialize};

/// Isolated session scope allowing Companion / Integration apps to share the core
/// daemon without mixing conversation history with the main coding workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum SessionKind {
    #[default]
    MainWorkspace,
    InteractionApp,
    CustomIntegration(String),
}

impl SessionKind {
    pub fn scope_key(&self) -> String {
        match self {
            Self::MainWorkspace => "main_workspace".to_string(),
            Self::InteractionApp => "interaction_app".to_string(),
            Self::CustomIntegration(name) => format!("custom:{}", name.trim()),
        }
    }

    pub fn from_scope_key(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("interaction_app") {
            Self::InteractionApp
        } else if let Some(rest) = trimmed.strip_prefix("custom:") {
            let name = rest.trim();
            if name.is_empty() {
                Self::MainWorkspace
            } else {
                Self::CustomIntegration(name.to_string())
            }
        } else {
            Self::MainWorkspace
        }
    }
}

/// Visual & roster identity assigned to an active FeroInteraction agent or sub-agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdentity {
    pub agent_id: String,
    pub display_name: String,
    pub color_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_role: Option<String>,
    pub state: InteractionState,
    #[serde(default)]
    pub queued: bool,
}

/// Operating mode for FeroInteraction desktop control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    Off,
    #[default]
    Guide,
    Autopilot,
}

/// Live lifecycle state of FeroInteraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InteractionState {
    #[default]
    Idle,
    Listening,
    Inspecting,
    Guiding,
    Acting,
    AwaitingConfirm,
    PausedByUser,
}

/// Overlay annotation primitive rendered in the transparent desktop overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationKind {
    Highlight,
    Circle,
    Arrow,
    Callout,
}

/// Screen-space rectangle in logical/physical desktop coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InteractionRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Reason an emergency takeover was triggered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmergencyTakeoverReason {
    UserMouseMove,
    UserKeyPress,
    DoubleEsc,
    HudStop,
    VoiceInterrupt,
}

/// Opt-in `[interaction]` section in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InteractionConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_interaction_mode")]
    pub default_mode: InteractionMode,
    #[serde(default = "default_cursor_speed")]
    pub cursor_speed: f32,
    #[serde(default = "default_true")]
    pub prefer_uia_over_vision: bool,
    #[serde(default = "default_rolling_vision_max_frames")]
    pub rolling_vision_max_frames: usize,
    #[serde(default = "default_vision_max_width")]
    pub vision_max_width: u32,
    #[serde(default = "default_vision_jpeg_quality")]
    pub vision_jpeg_quality: u8,
    #[serde(default = "default_confirm_destructive_secs")]
    pub confirm_destructive_secs: u64,
    #[serde(default = "default_max_concurrent_overlay_agents")]
    pub max_concurrent_overlay_agents: usize,
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_mode: default_interaction_mode(),
            cursor_speed: default_cursor_speed(),
            prefer_uia_over_vision: true,
            rolling_vision_max_frames: default_rolling_vision_max_frames(),
            vision_max_width: default_vision_max_width(),
            vision_jpeg_quality: default_vision_jpeg_quality(),
            confirm_destructive_secs: default_confirm_destructive_secs(),
            max_concurrent_overlay_agents: default_max_concurrent_overlay_agents(),
        }
    }
}

impl InteractionConfig {
    pub fn is_active(&self) -> bool {
        self.enabled && self.default_mode != InteractionMode::Off
    }

    pub fn sanitized(mut self) -> Self {
        self.cursor_speed = self.cursor_speed.clamp(0.5, 2.0);
        self.rolling_vision_max_frames = self.rolling_vision_max_frames.clamp(1, 5);
        self.vision_max_width = self.vision_max_width.clamp(640, 2560);
        self.vision_jpeg_quality = self.vision_jpeg_quality.clamp(35, 95);
        self.confirm_destructive_secs = self.confirm_destructive_secs.clamp(0, 15);
        self.max_concurrent_overlay_agents = self.max_concurrent_overlay_agents.clamp(1, 8);
        self
    }
}

fn default_true() -> bool {
    true
}
fn default_interaction_mode() -> InteractionMode {
    InteractionMode::Guide
}
fn default_cursor_speed() -> f32 {
    1.0
}
fn default_rolling_vision_max_frames() -> usize {
    1
}
fn default_vision_max_width() -> u32 {
    1280
}
fn default_vision_jpeg_quality() -> u8 {
    72
}
fn default_confirm_destructive_secs() -> u64 {
    3
}
fn default_max_concurrent_overlay_agents() -> usize {
    4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_interaction_config_is_opt_in_and_safe() {
        let cfg = InteractionConfig::default();
        assert!(!cfg.enabled);
        assert!(!cfg.is_active());
        assert_eq!(cfg.default_mode, InteractionMode::Guide);
        assert_eq!(cfg.rolling_vision_max_frames, 1);
    }

    #[test]
    fn sanitized_clamps_bounds() {
        let cfg = InteractionConfig {
            enabled: true,
            cursor_speed: 9.0,
            rolling_vision_max_frames: 0,
            vision_max_width: 100,
            vision_jpeg_quality: 10,
            max_concurrent_overlay_agents: 99,
            ..InteractionConfig::default()
        }
        .sanitized();
        assert_eq!(cfg.cursor_speed, 2.0);
        assert_eq!(cfg.rolling_vision_max_frames, 1);
        assert_eq!(cfg.vision_max_width, 640);
        assert_eq!(cfg.vision_jpeg_quality, 35);
        assert_eq!(cfg.max_concurrent_overlay_agents, 8);
    }
}
