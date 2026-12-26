//! `fero-protocol` — the single shared contract for every Fero component.
//!
//! This crate is intentionally pure: only `serde`, `serde_json`, `uuid`, `chrono`
//! and `thiserror`. No Tokio runtime, no filesystem, no transport code lives here.
//! `fero-core`, `fero-tui`, `fero-gui` and the future `fero-voice` client all speak
//! these exact types over JSON-RPC 2.0.

pub mod capability;
pub mod config;
pub mod context;
pub mod events;
pub mod interaction;
pub mod permission;
pub mod plan;
pub mod rpc;
pub mod state;
pub mod voice;

pub use capability::{CapabilityCounts, CapabilityDescriptor, CapabilityKind, CapabilitySource};
pub use config::{
    CostTier, DaemonStateFile, ProjectMetadata, ProjectRecord, ProviderConfig, ProviderKind,
    ProviderModelEntry, RoleModelRoute, RuntimeConfig, RuntimeProviderConfig, SwarmConfig,
    ThinkLevel, WorkspaceConfig, DEFAULT_CONTINUATION_PROMPT,
};
pub use context::{
    ContextBudget, ContextConfig, ContextProfile, HandoffPacket, SubAgentReport,
    SwarmDefaultsConfig, ThinkingConfig, ThinkingMode, TokenBreakdown, TokenTelemetry,
};
pub use events::{
    BrainMemoryStatus, DaemonEvent, EventEnvelope, LoopExitReason, TaskChecklistItem,
    TerminalTaskInfo, TerminalTaskStatus,
};
pub use interaction::{
    AgentIdentity, AnnotationKind, EmergencyTakeoverReason, InteractionConfig, InteractionMode,
    InteractionRect, InteractionState, SessionKind,
};
pub use permission::{ActionKind, PermissionDecision, PermissionProfile};
pub use plan::{
    CapabilityTag, ContractSpec, PlanDocument, PlanTaskSpec, ShellRetryTelemetry, SubAgentPhase,
    SubtaskReport, VerificationCheckItem, VerificationGateResult, WaveState,
};
pub use rpc::{error_codes, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, RpcError, RpcId};
pub use state::{AgentState, InputDecision, InputKind, InputRequest, InputResponse};
pub use voice::{
    InputModality, SttProviderConfig, SttProviderKind, TtsProviderConfig, TtsProviderKind,
    VoiceCapabilities, VoiceConfig, VoiceMode, VoiceStatusSnapshot,
};

/// Semantic version of the Fero protocol contract.
pub const PROTOCOL_VERSION: &str = "0.1.0";

/// JSON-RPC version string sent on every frame.
pub const JSONRPC_VERSION: &str = "2.0";

/// Default localhost WebSocket port for `fero-core` (ephemeral ports are written to disk).
pub const DEFAULT_WS_PORT: u16 = 47831;

/// Loopback address the daemon binds by default. Fero never listens on public interfaces.
pub const DEFAULT_WS_HOST: &str = "127.0.0.1";

/// JSON-RPC method names supported by `fero-core` (shared so clients cannot drift).
pub mod methods {
    pub const DAEMON_HEALTH: &str = "daemon.health";
    pub const DAEMON_DOCTOR: &str = "daemon.doctor";
    pub const DAEMON_SHUTDOWN: &str = "daemon.shutdown";
    pub const CONFIG_GET: &str = "config.get";
    pub const CONFIG_UPDATE: &str = "config.update";
    pub const PERMISSIONS_RULES_LIST: &str = "permissions.rules.list";
    pub const PERMISSIONS_RULES_ADD: &str = "permissions.rules.add";
    pub const PERMISSIONS_RULES_DELETE: &str = "permissions.rules.delete";
    pub const SWARM_POOL_RESET_BREAKER: &str = "swarm.pool.reset_breaker";
    pub const TERMINAL_LIST: &str = "terminal.list";
    pub const TERMINAL_OUTPUT: &str = "terminal.output";
    pub const TERMINAL_STOP: &str = "terminal.stop";
    pub const PROVIDER_LIST: &str = "provider.list";
    pub const PROVIDER_UPSERT: &str = "provider.upsert";
    pub const PROVIDER_DELETE: &str = "provider.delete";
    pub const PROVIDER_TEST: &str = "provider.test";
    pub const PROVIDER_MODELS: &str = "provider.models";
    pub const PROVIDER_MODELS_TOGGLE: &str = "provider.models.toggle";
    pub const MODEL_LIST: &str = "model.list";
    pub const MODEL_SET: &str = "model.set";
    pub const MODEL_SELECT: &str = "model.select";
    pub const THINKING_SET: &str = "thinking.set";
    pub const LOGS_TAIL: &str = "logs.tail";
    pub const LOGS_EXPORT: &str = "logs.export";
    pub const REGISTRY_REINDEX: &str = "registry.reindex";
    pub const REGISTRY_LIST: &str = "registry.list";
    pub const REGISTRY_SEARCH: &str = "registry.search";
    pub const REGISTRY_LOAD_SKILL: &str = "registry.load_skill";
    pub const SESSION_CREATE: &str = "session.create";
    pub const SESSION_LIST: &str = "session.list";
    pub const SESSION_HISTORY: &str = "session.history";
    pub const SESSION_SNAPSHOTS: &str = "session.snapshots";
    pub const SESSION_SNAPSHOT: &str = "session.snapshot";
    pub const SESSION_SNAPSHOT_DIFF: &str = "session.snapshot_diff";
    pub const SESSION_ROLLBACK: &str = "session.rollback";
    pub const SESSION_COMPACT: &str = "session.compact";
    pub const PROFILE_GET: &str = "profile.get";
    pub const PROFILE_SET: &str = "profile.set";
    pub const AGENT_PROMPT: &str = "agent.prompt";
    pub const AGENT_CANCEL: &str = "agent.cancel";
    pub const INPUT_LIST_PENDING: &str = "input.list_pending";
    pub const INPUT_RESPOND: &str = "input.respond";
    pub const TOOL_INVOKE: &str = "tool.invoke";
    pub const TOOL_INVOKE_BUILTIN: &str = "tool.invoke_builtin";
    pub const AST_MAP: &str = "ast.map";
    pub const AST_SYMBOL: &str = "ast.symbol";
    pub const MCP_STATUS: &str = "mcp.status";
    pub const MCP_REFRESH: &str = "mcp.refresh";
    pub const MCP_CALL: &str = "mcp.call";
    pub const PROJECT_REGISTER: &str = "project.register";
    pub const PROJECT_LIST: &str = "project.list";
    pub const PROJECT_REMOVE: &str = "project.remove";
    pub const PROJECT_CURRENT: &str = "project.current";
    pub const PROJECT_OPEN: &str = "project.open";
    pub const SWARM_SPAWN: &str = "swarm.spawn";
    pub const SWARM_STATUS: &str = "swarm.status";
    pub const SWARM_CONFIG_GET: &str = "swarm.config.get";
    pub const SWARM_CONFIG_SET: &str = "swarm.config.set";
    pub const SWARM_MODEL_POOL: &str = "swarm.model_pool";
    pub const SWARM_AGENTS_LIST: &str = "swarm.agents.list";
    pub const SWARM_AGENTS_UPSERT: &str = "swarm.agents.upsert";
    pub const SWARM_AGENTS_DELETE: &str = "swarm.agents.delete";
    pub const SWARM_RUNS_LIST: &str = "swarm.runs.list";
    pub const SWARM_RUNS_INSPECT: &str = "swarm.runs.inspect";
    pub const SWARM_RUNS_STEER: &str = "swarm.runs.steer";
    pub const SWARM_RUNS_REASSIGN: &str = "swarm.runs.reassign";
    pub const SWARM_RUNS_RESUME: &str = "swarm.runs.resume";
    pub const SWARM_RUNS_CANCEL: &str = "swarm.runs.cancel";
    pub const SWARM_RUNS_MERGE: &str = "swarm.runs.merge";
    pub const WORKTREE_LIST: &str = "worktree.list";
    pub const WORKTREE_DIFF: &str = "worktree.diff";
    pub const WORKTREE_MERGE: &str = "worktree.merge";
    pub const WORKTREE_CLEANUP: &str = "worktree.cleanup";
    pub const AUTOMATION_LIST: &str = "automation.list";
    pub const AUTOMATION_ENABLE: &str = "automation.enable";
    pub const AUTOMATION_DISABLE: &str = "automation.disable";
    pub const AUTOMATION_TRIGGER: &str = "automation.trigger";
    pub const VOICE_STATUS: &str = "voice.status";
    pub const VOICE_TRANSCRIBE: &str = "voice.transcribe";
    pub const VOICE_SPEAK: &str = "voice.speak";
    pub const VOICE_CANCEL: &str = "voice.cancel";
    pub const VOICE_INTERRUPT: &str = "voice.interrupt";
    pub const VOICE_TEST: &str = "voice.test";
    pub const VOICE_SET_MIC_OWNER: &str = "voice.set_mic_owner";
    pub const INTERACTION_STATUS: &str = "interaction.status";
    pub const INTERACTION_SET_MODE: &str = "interaction.set_mode";
    pub const INTERACTION_STOP: &str = "interaction.stop";
    pub const INTERACTION_RESUME: &str = "interaction.resume";
    pub const INTERACTION_CONFIRM: &str = "interaction.confirm";
    pub const INTERACTION_CLEAR_ANNOTATIONS: &str = "interaction.clear_annotations";
    pub const INTERACTION_RELEASE_AGENT: &str = "interaction.release_agent";
    pub const CONTEXT_STATUS: &str = "context.status";
    pub const CONTEXT_RESET: &str = "context.reset";
    pub const EVENTS_SUBSCRIBE: &str = "events.subscribe";
}
