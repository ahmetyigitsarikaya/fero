//! Data structures, launch parameters, and loop state for Swarm v2 subagents.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use fero_protocol::{SwarmConfig, ThinkLevel, WorkspaceConfig};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::ast::AstIndexer;
use crate::bus::{Blackboard, EventBus};
use crate::input::PendingInputRegistry;
use crate::llm::{LlmMessage, LlmTool, ProviderRouter};
use crate::mcp::McpManager;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use crate::swarm::file_lease::{AgentLeaseScope, FileLeaseManager};
use crate::swarm::guard::{SwarmTokenBudget, ToolLoopDetector};
use crate::swarm::mailbox::SwarmMailbox;
use crate::swarm::model_pool::ModelPool;
use crate::swarm::profiles::{AgentProfile, IsolationMode};

use super::cache::WorkerExplorationCache;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailoverEvent {
    pub timestamp: String,
    pub from_provider: String,
    pub from_model: String,
    pub to_provider: String,
    pub to_model: String,
    pub reason: String,
    pub tier: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthyAlternative {
    pub provider: String,
    pub model: String,
    pub tags: Vec<String>,
    pub cost_tier: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentExecutionReport {
    pub run_id: String,
    pub agent_id: String,
    pub task_name: String,
    pub role: String,
    pub status: String,
    pub provider: String,
    pub model: String,
    pub isolation: String,
    pub summary: String,
    pub tokens_used: u64,
    pub duration_ms: u64,
    pub changed_files: Vec<String>,
    pub worktree_id: Option<String>,
    pub worktree_path: Option<String>,
    pub failover_history: Vec<FailoverEvent>,
    pub failure_kind: Option<String>,
    pub error: Option<String>,
    pub healthy_alternatives: Vec<HealthyAlternative>,
}

/// Live steering queue per active subagent.
#[derive(Clone, Default)]
pub struct SteerQueue {
    inner: Arc<RwLock<Vec<String>>>,
}

impl SteerQueue {
    pub fn push(&self, msg: String) {
        if let Ok(mut g) = self.inner.write() {
            g.push(msg);
        }
    }

    pub fn drain(&self) -> Vec<String> {
        self.inner
            .write()
            .map(|mut g| g.drain(..).collect())
            .unwrap_or_default()
    }
}

/// Shared execution context passed to `run_subagent_loop`.
pub struct SubagentRunContext {
    pub config: WorkspaceConfig,
    pub swarm_cfg: SwarmConfig,
    pub storage: Arc<SqliteStore>,
    pub bus: EventBus,
    pub permission_gate: PermissionGate,
    pub secret_vault: SecretVault,
    pub sandbox: UvToolRunner,
    pub llm_router: ProviderRouter,
    pub registry: CapabilityRegistry,
    pub blackboard: Blackboard,
    pub ast_indexer: Option<AstIndexer>,
    pub mcp_manager: Option<McpManager>,
    pub browser_manager: Option<crate::browser::BrowserManager>,
    pub interaction_manager: Option<crate::interaction::InteractionManager>,
    pub pending_inputs: Option<PendingInputRegistry>,
    pub model_pool: ModelPool,
    pub file_leases: FileLeaseManager,
    pub mailbox: SwarmMailbox,
    pub swarm_budget: SwarmTokenBudget,
    pub steer_queue: SteerQueue,
    pub cancel_token: CancellationToken,
}

pub struct SubagentLaunchParams {
    pub run_id: String,
    pub session_id: Uuid,
    pub agent_id: String,
    pub task_name: String,
    pub prompt: String,
    pub profile: AgentProfile,
    pub provider: String,
    pub model: String,
    pub think_level: ThinkLevel,
    pub isolation: IsolationMode,
    pub workspace_dir: PathBuf,
    pub worktree_id: Option<String>,
    pub depth: u32,
    pub blackboard_keys: Vec<String>,
    pub extra_skills: Vec<String>,
    pub owned_paths: Vec<String>,
    pub initial_messages: Option<Vec<LlmMessage>>,
    pub prior_failovers: Vec<FailoverEvent>,
    pub wave_index: u32,
    pub extra_capabilities: Vec<fero_protocol::CapabilityTag>,
    pub wall_timeout_secs: u64,
    pub handoff_context: Option<String>,
    pub require_finish_subtask: bool,
    pub thinking_mode: Option<fero_protocol::ThinkingMode>,
    pub context_profile: Option<fero_protocol::ContextProfile>,
    pub context_limit_tokens: Option<u32>,
    pub max_steps: Option<u32>,
    pub inherit_full_capabilities: bool,
}

pub(in crate::swarm::runner) struct WorkerLoopState {
    pub cur_provider: String,
    pub cur_model: String,
    pub cur_think: fero_protocol::ThinkLevel,
    pub tokens_used: u64,
    pub max_active_tokens: u64,
    pub turns_executed: usize,
    pub messages: Vec<LlmMessage>,
    pub all_tools: Vec<LlmTool>,
    pub failover_history: Vec<FailoverEvent>,
    pub changed_files: HashSet<String>,
    pub in_flight_tool_calls: HashMap<String, String>,
    pub consecutive_tool_errors: HashMap<String, u32>,
    pub loop_detector: ToolLoopDetector,
    pub exploration_cache: WorkerExplorationCache,
    pub shell_recovery: crate::swarm::shell_resilience::ShellRecoveryState,
    pub finish_subtask_report: Option<fero_protocol::SubtaskReport>,
    pub final_status: String,
    pub final_summary: String,
    pub final_failure_kind: Option<String>,
    pub final_error: Option<String>,
    pub context_engine: crate::context::ContextEngine,
    pub worker_timer: crate::swarm::timer::WorkerTimer,
    pub lease_scope: AgentLeaseScope,
}

pub(in crate::swarm::runner) enum WorkerLlmStep {
    ContinueTurn,
    BreakLoop,
    Proceed {
        text_buf: String,
        tool_calls: Vec<crate::llm::types::LlmToolCall>,
        est_active_tokens: u64,
    },
}
