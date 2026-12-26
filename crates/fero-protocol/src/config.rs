//! Workspace / project metadata and LLM provider configuration.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::interaction::InteractionConfig;
use crate::permission::PermissionProfile;
use crate::voice::VoiceConfig;

/// Atomic daemon discovery file written under `<project>/.fero/state/daemon.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStateFile {
    pub pid: u32,
    pub version: String,
    pub workspace_root: String,
    pub ws_url: String,
    pub ipc_endpoint: String,
    pub started_at: DateTime<Utc>,
}

/// Project identity resolved by the zero-config root detector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMetadata {
    /// Human-friendly project name (directory name, or `pyproject.toml`/`package.json` name when detected).
    pub name: String,
    /// Absolute path to the detected project root.
    pub root: String,
    /// Marker files/directories that anchored the root (e.g. `[".git", "Cargo.toml"]`).
    pub markers: Vec<String>,
    /// `<root>/.fero`
    pub fero_dir: String,
    /// `<root>/.agent`
    pub agent_dir: String,
    /// `<root>/.fero/state`
    pub state_dir: String,
    /// `<root>/.fero/state/fero.db`
    pub db_path: String,
    /// `<root>/.fero/state/daemon.json`
    pub daemon_file: String,
    /// `<root>/.fero/AGENT.md`
    pub agent_md_path: String,
}

/// Reasoning / thinking effort level for models that support extended thinking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkLevel {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl ThinkLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" | "false" => Some(Self::Off),
            "low" | "1" => Some(Self::Low),
            "medium" | "med" | "2" => Some(Self::Medium),
            "high" | "max" | "3" => Some(Self::High),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Low,
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Off,
        }
    }
}

impl std::fmt::Display for ThinkLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Supported LLM provider wire dialects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Deterministic offline provider for CI, tests and `fero up` without API keys.
    #[default]
    Mock,
    /// Any OpenAI-compatible `/chat/completions` endpoint (OpenAI, OpenRouter, DeepSeek, Groq, xAI, Mistral, Ollama, LM Studio, llama-server, vLLM, NIM, Custom).
    OpenAiCompat,
    /// Native Anthropic Messages API (`/v1/messages`).
    Anthropic,
    /// Native Google Gemini API (`streamGenerateContent?alt=sse`).
    Gemini,
}

impl ProviderKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mock" => Some(Self::Mock),
            "openai_compat" | "openai-compat" | "openai" | "openrouter" | "deepseek" | "groq"
            | "together" | "fireworks" | "xai" | "mistral" | "nvidia" | "nim" | "ollama"
            | "lmstudio" | "lm_studio" | "llamacpp" | "llama_cpp" | "llama-cpp" | "vllm"
            | "custom" => Some(Self::OpenAiCompat),
            "anthropic" | "claude" => Some(Self::Anthropic),
            "gemini" | "google" | "google_gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mock => "mock",
            Self::OpenAiCompat => "openai_compat",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }
}

/// Configuration for one model entry inside a provider's multi-model list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModelEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_think_levels: Vec<ThinkLevel>,
}

/// Configuration for one LLM provider endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    #[serde(default)]
    pub kind: ProviderKind,
    /// Base URL including `/v1`, e.g. `http://127.0.0.1:18080/v1`.
    #[serde(default)]
    pub base_url: Option<String>,
    pub model: String,
    /// Multiple models configured/enabled for this provider (OpenCode-style).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelEntry>,
    /// Name of the environment variable holding the API key (never the key itself).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Optional fallback provider ID to try when retries are exhausted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// Optional preset identifier (e.g. `openai`, `anthropic`, `gemini`, `openrouter`, `ollama`, `llamacpp`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Context window size in tokens when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Whether this provider/model supports native tool calling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    /// Whether this provider/model supports explicit thinking/reasoning controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_thinking: Option<bool>,
    /// Additional HTTP headers sent with requests (e.g. OpenRouter `HTTP-Referer`/`X-Title`).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub extra_headers: HashMap<String, String>,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
}

fn default_max_retries() -> u32 {
    3
}
fn default_temperature() -> f32 {
    0.2
}
fn default_max_tokens() -> u32 {
    2048
}

impl ProviderConfig {
    /// Built-in offline provider used when no provider is configured.
    pub fn mock() -> Self {
        Self {
            id: "mock".into(),
            kind: ProviderKind::Mock,
            base_url: None,
            model: "mock-echo-1".into(),
            models: Vec::new(),
            api_key_env: None,
            fallback: None,
            preset: Some("mock".into()),
            context_window: Some(32768),
            supports_tools: Some(true),
            supports_thinking: Some(false),
            extra_headers: HashMap::new(),
            max_retries: 0,
            temperature: 0.0,
            max_tokens: 1024,
        }
    }

    /// Local `llama-server` preset (OpenAI-compatible).
    pub fn local_llama() -> Self {
        Self {
            id: "local-llama".into(),
            kind: ProviderKind::OpenAiCompat,
            base_url: Some("http://127.0.0.1:18080/v1".into()),
            model: "local-model".into(),
            models: Vec::new(),
            api_key_env: None,
            fallback: None,
            preset: Some("llamacpp".into()),
            context_window: Some(32768),
            supports_tools: Some(true),
            supports_thinking: Some(true),
            extra_headers: HashMap::new(),
            max_retries: 2,
            temperature: 0.2,
            max_tokens: 2048,
        }
    }
}

/// Default global English continuation prompt instructing the agent how to resume
/// seamlessly with `append_file` if a `write_file` call is truncated by output token limits.
pub const DEFAULT_CONTINUATION_PROMPT: &str = "If a `write_file` or `append_file` call is truncated due to output token limits, Fero automatically saves the streamed partial content to disk (with a rollback snapshot) and returns `partial_saved: true` with `tail_preview` (the final characters already saved). When that occurs, DO NOT rewrite the file from scratch and DO NOT apologize: immediately call `append_file` on the same path continuing verbatim from the exact character after `tail_preview` until the file is complete. For large files, prefer writing modular chunks using `write_file` followed by `append_file`.";

/// Cost tier classification for opt-in multi-provider routing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CostTier {
    Free,
    Low,
    Mid,
    #[default]
    High,
}

impl CostTier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "free" | "local" | "0" => Some(Self::Free),
            "low" | "cheap" | "1" => Some(Self::Low),
            "mid" | "medium" | "2" => Some(Self::Mid),
            "high" | "max" | "3" => Some(Self::High),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Low => "low",
            Self::Mid => "mid",
            Self::High => "high",
        }
    }
}

/// Fault-tolerant Swarm v2 configuration persisted under `[swarm]` in config.toml.
/// `multi_provider_routing` is STRICTLY OPT-IN (`false` by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// STRICTLY OPT-IN (default: false). When false, all subagents run ONLY on the active session model.
    #[serde(default)]
    pub multi_provider_routing: bool,
    /// Empty = all configured healthy providers when `multi_provider_routing` is true.
    #[serde(default)]
    pub allowed_providers: Vec<String>,
    #[serde(default)]
    pub max_cost_tier: CostTier,
    #[serde(default = "default_true")]
    pub auto_failover: bool,
    #[serde(default = "default_max_parallel_agents")]
    pub max_parallel_agents: u32,
    #[serde(default = "default_swarm_max_depth")]
    pub max_depth: u32,
    #[serde(default = "default_max_swarm_tokens")]
    pub max_swarm_tokens: u64,
    #[serde(default = "default_subagent_max_turns")]
    pub default_subagent_max_turns: u32,
    #[serde(default = "default_subagent_max_tokens")]
    pub default_subagent_max_tokens: u64,
    #[serde(default = "default_subagent_turn_timeout_sec")]
    pub subagent_turn_timeout_sec: u64,
    #[serde(default = "default_subagent_total_timeout_sec")]
    pub subagent_total_timeout_sec: u64,
    #[serde(default)]
    pub auto_merge_verified: bool,
    #[serde(default = "default_max_tool_loop_repeats")]
    pub max_tool_loop_repeats: u32,
    #[serde(default = "default_true")]
    pub auto_activate_on_plan: bool,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub role_models: HashMap<String, RoleModelRoute>,
    #[serde(default)]
    pub defaults: crate::context::SwarmDefaultsConfig,
}

/// Optional per-role model routing configuration (`primary` + `fallback_chain` in `provider/model` form).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleModelRoute {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_chain: Vec<String>,
}

fn default_true() -> bool {
    true
}
fn default_swarm_max_depth() -> u32 {
    2
}
fn default_max_swarm_tokens() -> u64 {
    500_000
}
fn default_subagent_max_turns() -> u32 {
    24
}
fn default_subagent_max_tokens() -> u64 {
    25_000
}
fn default_subagent_turn_timeout_sec() -> u64 {
    180
}
fn default_subagent_total_timeout_sec() -> u64 {
    900
}
fn default_max_tool_loop_repeats() -> u32 {
    3
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            multi_provider_routing: false,
            allowed_providers: Vec::new(),
            max_cost_tier: CostTier::High,
            auto_failover: true,
            max_parallel_agents: default_max_parallel_agents(),
            max_depth: default_swarm_max_depth(),
            max_swarm_tokens: default_max_swarm_tokens(),
            default_subagent_max_turns: default_subagent_max_turns(),
            default_subagent_max_tokens: default_subagent_max_tokens(),
            subagent_turn_timeout_sec: default_subagent_turn_timeout_sec(),
            subagent_total_timeout_sec: default_subagent_total_timeout_sec(),
            auto_merge_verified: false,
            max_tool_loop_repeats: default_max_tool_loop_repeats(),
            auto_activate_on_plan: true,
            role_models: HashMap::new(),
            defaults: crate::context::SwarmDefaultsConfig::default(),
        }
    }
}

impl SwarmConfig {
    /// Clamp numeric knobs into safe operational bounds.
    pub fn sanitized(mut self) -> Self {
        self.max_parallel_agents = self.max_parallel_agents.clamp(1, 16);
        self.max_depth = self.max_depth.clamp(1, 4);
        self.max_swarm_tokens = self.max_swarm_tokens.max(4_000);
        self.default_subagent_max_turns = self.default_subagent_max_turns.clamp(1, 100);
        self.default_subagent_max_tokens = self.default_subagent_max_tokens.max(2_000);
        self.subagent_turn_timeout_sec = self.subagent_turn_timeout_sec.clamp(5, 600);
        self.subagent_total_timeout_sec = self.subagent_total_timeout_sec.clamp(15, 3600);
        self.max_tool_loop_repeats = self.max_tool_loop_repeats.clamp(2, 10);
        self
    }
}

/// Effective configuration for one workspace/daemon instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    pub project: ProjectMetadata,
    #[serde(default)]
    pub default_profile: PermissionProfile,
    #[serde(default = "default_providers")]
    pub providers: Vec<ProviderConfig>,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub think_level: ThinkLevel,
    #[serde(default = "default_max_agent_turns")]
    pub max_agent_turns: u32,
    #[serde(default = "default_max_auto_continues")]
    pub max_auto_continues: u32,
    #[serde(default = "default_max_nudges")]
    pub max_nudges: u32,
    #[serde(default = "default_max_reasoning_tokens")]
    pub max_reasoning_tokens: u32,
    #[serde(default = "default_true_flag")]
    pub suppress_thinking_on_recovery: bool,
    #[serde(
        default = "default_stream_stall_timeout_sec",
        alias = "stream_stall_timeout_secs"
    )]
    pub stream_stall_timeout_sec: u64,
    #[serde(default = "default_tool_call_stall_timeout_secs")]
    pub tool_call_stall_timeout_secs: u64,
    #[serde(default = "default_terminal_idle_timeout_sec")]
    pub terminal_idle_timeout_sec: u64,
    #[serde(default = "default_worker_wall_timeout_secs")]
    pub worker_wall_timeout_secs: u64,
    #[serde(default = "default_tool_default_timeout_secs")]
    pub tool_default_timeout_secs: u64,
    #[serde(default)]
    pub task_wall_timeout_secs: Option<u64>,
    #[serde(default)]
    pub http_probe_allow_external: bool,
    #[serde(default = "default_max_context_tokens")]
    pub max_context_tokens: u32,
    #[serde(default = "default_compaction_ratio")]
    pub compaction_threshold_ratio: f32,
    #[serde(default = "default_compaction_token_ceiling")]
    pub compaction_token_ceiling: u32,
    #[serde(default = "default_max_parallel_agents")]
    pub max_parallel_agents: u32,
    #[serde(default = "default_tool_timeout_secs")]
    pub tool_timeout_secs: u64,
    #[serde(default = "default_hook_timeout_ms")]
    pub hook_timeout_ms: u64,
    #[serde(default = "default_true_flag")]
    pub auto_seed_skills_on_project_add: bool,
    #[serde(default = "default_true_flag")]
    pub stream_enabled: bool,
    #[serde(default = "default_request_timeout_sec")]
    pub request_timeout_sec: u64,
    #[serde(default = "default_shell_default_timeout_ms")]
    pub shell_default_timeout_ms: u64,
    #[serde(default = "default_shell_max_timeout_ms")]
    pub shell_max_timeout_ms: u64,
    #[serde(default = "default_true_flag")]
    pub automations_enabled: bool,
    #[serde(default = "default_cooldown_sec")]
    pub default_cooldown_sec: u64,
    #[serde(default = "default_daily_token_budget")]
    pub default_daily_token_budget: u64,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_max_log_file_mb")]
    pub max_log_file_mb: u32,
    #[serde(default = "default_retain_days")]
    pub retain_days: u32,
    #[serde(default)]
    pub continuation_prompt: Option<String>,
    #[serde(default)]
    pub swarm: SwarmConfig,
    #[serde(default)]
    pub voice: VoiceConfig,
    #[serde(default)]
    pub interaction: InteractionConfig,
    #[serde(default)]
    pub context: crate::context::ContextConfig,
    #[serde(default)]
    pub thinking: crate::context::ThinkingConfig,
}

fn default_providers() -> Vec<ProviderConfig> {
    vec![ProviderConfig::mock()]
}
fn default_max_parallel_agents() -> u32 {
    4
}
fn default_tool_timeout_secs() -> u64 {
    30
}
fn default_hook_timeout_ms() -> u64 {
    5_000
}
fn default_true_flag() -> bool {
    true
}
fn default_request_timeout_sec() -> u64 {
    120
}
fn default_shell_default_timeout_ms() -> u64 {
    30_000
}
fn default_shell_max_timeout_ms() -> u64 {
    180_000
}
fn default_cooldown_sec() -> u64 {
    30
}
fn default_daily_token_budget() -> u64 {
    100_000
}
fn default_log_level() -> String {
    "info".into()
}
fn default_max_log_file_mb() -> u32 {
    20
}
fn default_retain_days() -> u32 {
    14
}

impl WorkspaceConfig {
    /// Zero-config default: detected project + mock provider + safe profile.
    pub fn zero_config(project: ProjectMetadata) -> Self {
        Self {
            project,
            default_profile: PermissionProfile::Safe,
            providers: default_providers(),
            active_provider: None,
            think_level: ThinkLevel::Off,
            max_agent_turns: default_max_agent_turns(),
            max_auto_continues: default_max_auto_continues(),
            max_nudges: default_max_nudges(),
            max_reasoning_tokens: default_max_reasoning_tokens(),
            suppress_thinking_on_recovery: true,
            stream_stall_timeout_sec: default_stream_stall_timeout_sec(),
            tool_call_stall_timeout_secs: default_tool_call_stall_timeout_secs(),
            terminal_idle_timeout_sec: default_terminal_idle_timeout_sec(),
            worker_wall_timeout_secs: default_worker_wall_timeout_secs(),
            tool_default_timeout_secs: default_tool_default_timeout_secs(),
            task_wall_timeout_secs: None,
            http_probe_allow_external: false,
            max_context_tokens: default_max_context_tokens(),
            compaction_threshold_ratio: default_compaction_ratio(),
            compaction_token_ceiling: default_compaction_token_ceiling(),
            max_parallel_agents: default_max_parallel_agents(),
            tool_timeout_secs: default_tool_timeout_secs(),
            hook_timeout_ms: default_hook_timeout_ms(),
            auto_seed_skills_on_project_add: true,
            stream_enabled: true,
            request_timeout_sec: default_request_timeout_sec(),
            shell_default_timeout_ms: default_shell_default_timeout_ms(),
            shell_max_timeout_ms: default_shell_max_timeout_ms(),
            automations_enabled: true,
            default_cooldown_sec: default_cooldown_sec(),
            default_daily_token_budget: default_daily_token_budget(),
            log_level: default_log_level(),
            max_log_file_mb: default_max_log_file_mb(),
            retain_days: default_retain_days(),
            continuation_prompt: None,
            swarm: SwarmConfig::default(),
            voice: VoiceConfig::default(),
            interaction: InteractionConfig::default(),
            context: crate::context::ContextConfig::default(),
            thinking: crate::context::ThinkingConfig::default(),
        }
    }
}

/// Persistent entry in the global `~/.fero/projects.json` registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub default_profile: PermissionProfile,
    #[serde(default)]
    pub last_session_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_opened_at: DateTime<Utc>,
}

/// Named provider entry loaded from `.fero/config.toml` or global config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeProviderConfig {
    pub kind: String,
    pub base_url: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ProviderModelEntry>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub extra_headers: HashMap<String, String>,
}

/// Runtime configuration for the Phase 2 agent loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeConfig {
    #[serde(default = "default_runtime_profile")]
    pub default_profile: String,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub think_level: ThinkLevel,
    #[serde(default = "default_max_agent_turns")]
    pub max_agent_turns: u32,
    #[serde(default = "default_max_auto_continues")]
    pub max_auto_continues: u32,
    #[serde(default = "default_max_nudges")]
    pub max_nudges: u32,
    #[serde(default = "default_max_reasoning_tokens")]
    pub max_reasoning_tokens: u32,
    #[serde(default = "default_true_flag")]
    pub suppress_thinking_on_recovery: bool,
    #[serde(
        default = "default_stream_stall_timeout_sec",
        alias = "stream_stall_timeout_secs"
    )]
    pub stream_stall_timeout_sec: u64,
    #[serde(default = "default_tool_call_stall_timeout_secs")]
    pub tool_call_stall_timeout_secs: u64,
    #[serde(default = "default_terminal_idle_timeout_sec")]
    pub terminal_idle_timeout_sec: u64,
    #[serde(default = "default_worker_wall_timeout_secs")]
    pub worker_wall_timeout_secs: u64,
    #[serde(default = "default_tool_default_timeout_secs")]
    pub tool_default_timeout_secs: u64,
    #[serde(default)]
    pub task_wall_timeout_secs: Option<u64>,
    #[serde(default)]
    pub http_probe_allow_external: bool,
    #[serde(default = "default_max_context_tokens")]
    pub max_context_tokens: u32,
    #[serde(default = "default_compaction_ratio")]
    pub compaction_threshold_ratio: f32,
    #[serde(default = "default_compaction_token_ceiling")]
    pub compaction_token_ceiling: u32,
    #[serde(default = "default_max_parallel_agents")]
    pub max_parallel_agents: u32,
    #[serde(default = "default_true_flag")]
    pub auto_seed_skills_on_project_add: bool,
    #[serde(default = "default_true_flag")]
    pub stream_enabled: bool,
    #[serde(default = "default_request_timeout_sec")]
    pub request_timeout_sec: u64,
    #[serde(default = "default_shell_default_timeout_ms")]
    pub shell_default_timeout_ms: u64,
    #[serde(default = "default_shell_max_timeout_ms")]
    pub shell_max_timeout_ms: u64,
    #[serde(default = "default_true_flag")]
    pub automations_enabled: bool,
    #[serde(default = "default_cooldown_sec")]
    pub default_cooldown_sec: u64,
    #[serde(default = "default_daily_token_budget")]
    pub default_daily_token_budget: u64,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_max_log_file_mb")]
    pub max_log_file_mb: u32,
    #[serde(default = "default_retain_days")]
    pub retain_days: u32,
    #[serde(default)]
    pub continuation_prompt: Option<String>,
    #[serde(default)]
    pub swarm: SwarmConfig,
    #[serde(default)]
    pub voice: VoiceConfig,
    #[serde(default)]
    pub interaction: InteractionConfig,
    #[serde(default)]
    pub context: crate::context::ContextConfig,
    #[serde(default)]
    pub thinking: crate::context::ThinkingConfig,
    #[serde(default)]
    pub providers: HashMap<String, RuntimeProviderConfig>,
}

fn default_runtime_profile() -> String {
    "dev".into()
}
fn default_max_agent_turns() -> u32 {
    50
}
fn default_max_auto_continues() -> u32 {
    6
}
fn default_max_nudges() -> u32 {
    10
}
fn default_max_reasoning_tokens() -> u32 {
    3000
}
fn default_stream_stall_timeout_sec() -> u64 {
    90
}
fn default_tool_call_stall_timeout_secs() -> u64 {
    120
}
fn default_terminal_idle_timeout_sec() -> u64 {
    15
}
fn default_worker_wall_timeout_secs() -> u64 {
    180
}
fn default_tool_default_timeout_secs() -> u64 {
    60
}
fn default_max_context_tokens() -> u32 {
    32768
}
fn default_compaction_ratio() -> f32 {
    0.55
}
fn default_compaction_token_ceiling() -> u32 {
    60_000
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            default_profile: default_runtime_profile(),
            active_provider: Some("mock".into()),
            think_level: ThinkLevel::Off,
            max_agent_turns: default_max_agent_turns(),
            max_auto_continues: default_max_auto_continues(),
            max_nudges: default_max_nudges(),
            max_reasoning_tokens: default_max_reasoning_tokens(),
            suppress_thinking_on_recovery: true,
            stream_stall_timeout_sec: default_stream_stall_timeout_sec(),
            tool_call_stall_timeout_secs: default_tool_call_stall_timeout_secs(),
            terminal_idle_timeout_sec: default_terminal_idle_timeout_sec(),
            worker_wall_timeout_secs: default_worker_wall_timeout_secs(),
            tool_default_timeout_secs: default_tool_default_timeout_secs(),
            task_wall_timeout_secs: None,
            http_probe_allow_external: false,
            max_context_tokens: default_max_context_tokens(),
            compaction_threshold_ratio: default_compaction_ratio(),
            compaction_token_ceiling: default_compaction_token_ceiling(),
            max_parallel_agents: default_max_parallel_agents(),
            auto_seed_skills_on_project_add: true,
            stream_enabled: true,
            request_timeout_sec: default_request_timeout_sec(),
            shell_default_timeout_ms: default_shell_default_timeout_ms(),
            shell_max_timeout_ms: default_shell_max_timeout_ms(),
            automations_enabled: true,
            default_cooldown_sec: default_cooldown_sec(),
            default_daily_token_budget: default_daily_token_budget(),
            log_level: default_log_level(),
            max_log_file_mb: default_max_log_file_mb(),
            retain_days: default_retain_days(),
            continuation_prompt: None,
            swarm: SwarmConfig::default(),
            voice: VoiceConfig::default(),
            interaction: InteractionConfig::default(),
            context: crate::context::ContextConfig::default(),
            thinking: crate::context::ThinkingConfig::default(),
            providers: HashMap::new(),
        }
    }
}

impl WorkspaceConfig {
    /// Resolve active provider in workspace/provider order.
    pub fn active_provider_config(&self) -> Option<&ProviderConfig> {
        if let Some(active) = &self.active_provider {
            if let Some(found) = self.providers.iter().find(|p| &p.id == active) {
                return Some(found);
            }
        }
        self.providers.first()
    }
}
