//! Shared types for the 7-layer hybrid context optimization engine,
//! per-agent `ThinkingConfig`, `ContextBudget` profiles, `TokenTelemetry`,
//! and clean sub-agent `HandoffPacket` / `SubAgentReport` contracts.

use serde::{Deserialize, Serialize};

use crate::config::ThinkLevel;

/// Per-agent reasoning / thinking depth mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingMode {
    #[default]
    Inherit,
    Off,
    Low,
    Medium,
    High,
    Max,
}

impl ThinkingMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "inherit" | "auto" => Some(Self::Inherit),
            "off" | "none" | "0" | "false" => Some(Self::Off),
            "low" | "1" => Some(Self::Low),
            "medium" | "med" | "2" => Some(Self::Medium),
            "high" | "3" => Some(Self::High),
            "max" | "4" => Some(Self::Max),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Max => "max",
        }
    }

    pub fn from_think_level(level: ThinkLevel) -> Self {
        match level {
            ThinkLevel::Off => Self::Off,
            ThinkLevel::Low => Self::Low,
            ThinkLevel::Medium => Self::Medium,
            ThinkLevel::High => Self::High,
        }
    }

    /// Resolve `ThinkingMode` to the wire `ThinkLevel` using `fallback` when `Inherit`.
    pub fn resolve_to_think_level(self, fallback: ThinkLevel) -> ThinkLevel {
        match self {
            Self::Inherit => fallback,
            Self::Off => ThinkLevel::Off,
            Self::Low => ThinkLevel::Low,
            Self::Medium => ThinkLevel::Medium,
            Self::High | Self::Max => ThinkLevel::High,
        }
    }
}

/// Per-agent thinking configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThinkingConfig {
    #[serde(default)]
    pub mode: ThinkingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_thinking_tokens: Option<u32>,
    #[serde(default = "default_true")]
    pub strip_historical_thinking: bool,
    #[serde(default = "default_true")]
    pub suppress_thinking_on_recovery: bool,
}

impl Default for ThinkingConfig {
    fn default() -> Self {
        Self {
            mode: ThinkingMode::Medium,
            max_thinking_tokens: None,
            strip_historical_thinking: true,
            suppress_thinking_on_recovery: true,
        }
    }
}

impl ThinkingConfig {
    pub fn off() -> Self {
        Self {
            mode: ThinkingMode::Off,
            max_thinking_tokens: Some(0),
            ..Self::default()
        }
    }

    pub fn low() -> Self {
        Self {
            mode: ThinkingMode::Low,
            max_thinking_tokens: Some(1024),
            ..Self::default()
        }
    }

    pub fn medium() -> Self {
        Self {
            mode: ThinkingMode::Medium,
            max_thinking_tokens: Some(4096),
            ..Self::default()
        }
    }

    pub fn high() -> Self {
        Self {
            mode: ThinkingMode::High,
            max_thinking_tokens: Some(10_240),
            ..Self::default()
        }
    }

    pub fn max() -> Self {
        Self {
            mode: ThinkingMode::Max,
            max_thinking_tokens: Some(24_576),
            ..Self::default()
        }
    }

    /// Resolve effective thinking token budget for `self.mode` (given `fallback`).
    pub fn effective_max_thinking_tokens(&self, fallback: ThinkLevel) -> u32 {
        if let Some(explicit) = self.max_thinking_tokens {
            return explicit;
        }
        match self.mode {
            ThinkingMode::Inherit => match fallback {
                ThinkLevel::Off => 0,
                ThinkLevel::Low => 1024,
                ThinkLevel::Medium => 4096,
                ThinkLevel::High => 10_240,
            },
            ThinkingMode::Off => 0,
            ThinkingMode::Low => 1024,
            ThinkingMode::Medium => 4096,
            ThinkingMode::High => 10_240,
            ThinkingMode::Max => 24_576,
        }
    }
}

/// Named context optimization profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextProfile {
    LocalTight,
    #[default]
    Balanced,
    Extended,
    MaxRecall,
    Custom,
}

impl ContextProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "local_tight" | "local" | "tight" => Some(Self::LocalTight),
            "balanced" | "default" => Some(Self::Balanced),
            "extended" | "long" => Some(Self::Extended),
            "max_recall" | "max" => Some(Self::MaxRecall),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalTight => "local_tight",
            Self::Balanced => "balanced",
            Self::Extended => "extended",
            Self::MaxRecall => "max_recall",
            Self::Custom => "custom",
        }
    }
}

/// Per-agent active context & step budget (subject to 80% model window safety clamp).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    #[serde(default)]
    pub profile: ContextProfile,
    #[serde(default = "default_context_window")]
    pub context_window: u32,
    #[serde(default = "default_balanced_target")]
    pub target_active_tokens: u32,
    #[serde(default = "default_balanced_hard_reset")]
    pub hard_reset_threshold_tokens: u32,
    #[serde(default = "default_balanced_mask_turns")]
    pub mask_observations_after_turns: u32,
    #[serde(default = "default_balanced_max_steps")]
    pub max_steps: u32,
    #[serde(default = "default_wall_timeout")]
    pub wall_timeout_secs: u64,
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self::balanced()
    }
}

impl ContextBudget {
    pub fn local_tight() -> Self {
        Self {
            profile: ContextProfile::LocalTight,
            context_window: 32_768,
            target_active_tokens: 8_000,
            hard_reset_threshold_tokens: 13_000,
            mask_observations_after_turns: 2,
            max_steps: 25,
            wall_timeout_secs: 180,
        }
    }

    pub fn balanced() -> Self {
        Self {
            profile: ContextProfile::Balanced,
            context_window: 65_536,
            target_active_tokens: 16_000,
            hard_reset_threshold_tokens: 28_000,
            mask_observations_after_turns: 3,
            max_steps: 40,
            wall_timeout_secs: 240,
        }
    }

    pub fn extended(custom_target_tokens: Option<u32>) -> Self {
        let target = custom_target_tokens.unwrap_or(40_000).max(16_000);
        let hard_reset = ((target as f64) * 1.45).round() as u32;
        Self {
            profile: ContextProfile::Extended,
            context_window: 131_072,
            target_active_tokens: target,
            hard_reset_threshold_tokens: hard_reset.max(68_000),
            mask_observations_after_turns: 5,
            max_steps: 60,
            wall_timeout_secs: 360,
        }
    }

    pub fn max_recall() -> Self {
        Self {
            profile: ContextProfile::MaxRecall,
            context_window: 200_000,
            target_active_tokens: 64_000,
            hard_reset_threshold_tokens: 96_000,
            mask_observations_after_turns: 5,
            max_steps: 80,
            wall_timeout_secs: 480,
        }
    }

    pub fn from_profile(profile: ContextProfile, custom_limit: Option<u32>) -> Self {
        let mut budget = match profile {
            ContextProfile::LocalTight => Self::local_tight(),
            ContextProfile::Balanced => Self::balanced(),
            ContextProfile::Extended => Self::extended(custom_limit),
            ContextProfile::MaxRecall => Self::max_recall(),
            ContextProfile::Custom => Self::balanced(),
        };
        if let Some(limit) = custom_limit {
            if limit > 0 {
                budget.hard_reset_threshold_tokens = limit;
                budget.target_active_tokens = ((limit as f64) * 0.65).round().max(2048.0) as u32;
            }
        }
        budget
    }

    /// Enforce the 80% model context-window safety ceiling so an agent can never
    /// overflow a smaller model's real `context_window` with an HTTP 400 error.
    pub fn clamp_to_model_window(&self, model_context_window: u32) -> (Self, bool) {
        let mut out = self.clone();
        if model_context_window == 0 {
            return (out, false);
        }
        out.context_window = model_context_window;
        let safe_ceiling = ((model_context_window as f64) * 0.80).floor().max(1024.0) as u32;
        let mut clamped = false;
        if out.hard_reset_threshold_tokens > safe_ceiling {
            out.hard_reset_threshold_tokens = safe_ceiling;
            clamped = true;
        }
        let target_ceiling = ((safe_ceiling as f64) * 0.72).floor().max(768.0) as u32;
        if out.target_active_tokens > target_ceiling {
            out.target_active_tokens = target_ceiling;
            clamped = true;
        }
        (out, clamped)
    }
}

/// Global `[context]` section in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextConfig {
    #[serde(default)]
    pub profile: ContextProfile,
    #[serde(default = "default_balanced_target")]
    pub target_active_tokens: u32,
    #[serde(default = "default_balanced_hard_reset")]
    pub hard_reset_threshold_tokens: u32,
    #[serde(default = "default_balanced_mask_turns")]
    pub mask_observations_after_turns: u32,
    #[serde(default = "default_true")]
    pub strip_historical_thinking: bool,
    #[serde(default = "default_true")]
    pub enable_schema_compaction: bool,
    #[serde(default = "default_true")]
    pub enable_deferred_tool_groups: bool,
    #[serde(default = "default_true")]
    pub enable_disk_spill: bool,
    #[serde(default = "default_one")]
    pub rolling_vision_max_frames: u32,
    #[serde(default = "default_max_tool_output_bytes")]
    pub max_tool_output_bytes: usize,
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self {
            profile: ContextProfile::Balanced,
            target_active_tokens: 16_000,
            hard_reset_threshold_tokens: 28_000,
            mask_observations_after_turns: 3,
            strip_historical_thinking: true,
            enable_schema_compaction: true,
            enable_deferred_tool_groups: true,
            enable_disk_spill: true,
            rolling_vision_max_frames: 1,
            max_tool_output_bytes: 8192,
        }
    }
}

impl ContextConfig {
    pub fn to_budget(&self, model_context_window: u32) -> (ContextBudget, bool) {
        let mut budget = ContextBudget::from_profile(self.profile, None);
        if self.target_active_tokens > 0 {
            budget.target_active_tokens = self.target_active_tokens;
        }
        if self.hard_reset_threshold_tokens > 0 {
            budget.hard_reset_threshold_tokens = self.hard_reset_threshold_tokens;
        }
        if self.mask_observations_after_turns > 0 {
            budget.mask_observations_after_turns = self.mask_observations_after_turns;
        }
        budget.clamp_to_model_window(model_context_window)
    }
}

/// `[swarm.defaults]` section in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmDefaultsConfig {
    #[serde(default = "default_true")]
    pub inherit_full_capabilities: bool,
    #[serde(default)]
    pub default_thinking_mode: ThinkingMode,
    #[serde(default)]
    pub default_context_profile: ContextProfile,
    #[serde(default = "default_one")]
    pub max_spawn_depth: u32,
}

impl Default for SwarmDefaultsConfig {
    fn default() -> Self {
        Self {
            inherit_full_capabilities: true,
            default_thinking_mode: ThinkingMode::Inherit,
            default_context_profile: ContextProfile::Balanced,
            max_spawn_depth: 1,
        }
    }
}

/// Per-section breakdown of the active prompt window sent in the latest LLM request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBreakdown {
    pub system: u64,
    pub tools: u64,
    pub history: u64,
    pub tool_outputs: u64,
    pub vision: u64,
}

/// Strict separation between active context occupancy and cumulative session spend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenTelemetry {
    pub active_context_tokens: u64,
    pub active_breakdown: TokenBreakdown,
    pub cached_prefix_tokens: u64,
    pub saved_by_optimization_tokens: u64,
    pub cumulative_session_tokens: u64,
    pub context_window: u32,
    pub profile: ContextProfile,
    pub thinking_mode: ThinkingMode,
}

/// Bounded structured handoff packet passed when spawning a sub-agent (no raw history copy).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPacket {
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_summary: Option<String>,
    #[serde(default)]
    pub relevant_files: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub thinking_mode: ThinkingMode,
    #[serde(default)]
    pub context_profile: ContextProfile,
    #[serde(default)]
    pub spill_refs: Vec<String>,
}

/// Bounded structured report returned by a sub-agent to the parent orchestrator.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubAgentReport {
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub verification_status: String,
    #[serde(default)]
    pub open_issues: Vec<String>,
    #[serde(default)]
    pub spill_refs: Vec<String>,
    #[serde(default)]
    pub active_context_tokens: u64,
    #[serde(default)]
    pub cumulative_tokens: u64,
    #[serde(default)]
    pub thinking_mode: ThinkingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_reason: Option<String>,
}

fn default_true() -> bool {
    true
}
fn default_one() -> u32 {
    1
}
fn default_context_window() -> u32 {
    65_536
}
fn default_balanced_target() -> u32 {
    16_000
}
fn default_balanced_hard_reset() -> u32 {
    28_000
}
fn default_balanced_mask_turns() -> u32 {
    3
}
fn default_balanced_max_steps() -> u32 {
    40
}
fn default_wall_timeout() -> u64 {
    240
}
fn default_max_tool_output_bytes() -> usize {
    8192
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_budget_clamps_to_eighty_percent_of_model_window() {
        let extended = ContextBudget::extended(Some(48_000));
        let (clamped, was_clamped) = extended.clamp_to_model_window(32_768);
        assert!(was_clamped);
        assert!(clamped.hard_reset_threshold_tokens <= (32_768f64 * 0.80) as u32);
        assert!(clamped.target_active_tokens < clamped.hard_reset_threshold_tokens);
    }

    #[test]
    fn thinking_mode_resolves_max_and_off() {
        assert_eq!(
            ThinkingMode::Off.resolve_to_think_level(ThinkLevel::High),
            ThinkLevel::Off
        );
        assert_eq!(
            ThinkingMode::Max.resolve_to_think_level(ThinkLevel::Low),
            ThinkLevel::High
        );
        assert_eq!(
            ThinkingConfig::max().effective_max_thinking_tokens(ThinkLevel::Off),
            24_576
        );
    }
}
