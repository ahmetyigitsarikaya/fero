//! Swarm v2 — Fault-Tolerant Multi-Agent Mesh, Opt-In Multi-Provider Routing, DAG Scheduler,
//! Two-Tier Circuit-Breaker Failover, RAII Disjoint File Leases, Peer Mailbox & Persistent Memory.

pub mod config;
pub mod dag;
pub mod file_lease;
pub mod guard;
pub mod mailbox;
pub mod model_pool;
pub mod plan_bridge;
pub mod profiles;
pub mod runner;
mod scheduler;
mod task_exec;

pub mod shell_resilience;
#[cfg(test)]
mod tests;
pub mod timer;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock as StdRwLock};

use fero_protocol::{DaemonEvent, SwarmConfig, WorkspaceConfig};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::ast::AstIndexer;
use crate::bus::{Blackboard, EventBus};
use crate::error::{CoreError, Result};
use crate::hooks::HookRegistry;
use crate::input::PendingInputRegistry;
use crate::llm::ProviderRouter;
use crate::mcp::McpManager;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::{SqliteStore, SubagentRunRow};
use crate::swarm::config::SwarmConfigStore;
use crate::swarm::file_lease::FileLeaseManager;
use crate::swarm::mailbox::MailboxMessage;
use crate::swarm::model_pool::{ModelPool, ModelPoolEntry};
use crate::swarm::profiles::{
    delete_profile_file, load_all_profiles, upsert_profile_file, AgentProfile, IsolationMode,
};
use crate::swarm::runner::{FailoverEvent, SteerQueue};
use crate::worktree::{MergeOutcome, MergeStrategy, WorktreeManager};

#[derive(Debug, Clone, Deserialize, Default)]
pub struct SwarmTaskSpec {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub isolate_worktree: bool,
    #[serde(default)]
    pub skill: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub isolation: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub think_level: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub share_worktree_of: Option<String>,
    #[serde(default)]
    pub blackboard_keys: Vec<String>,
    #[serde(default)]
    pub preload_skills: Vec<String>,
    #[serde(default)]
    pub owned_paths: Vec<String>,
    #[serde(default)]
    pub wave_index: u32,
    #[serde(default)]
    pub extra_capabilities: Vec<fero_protocol::CapabilityTag>,
    #[serde(default)]
    pub wall_timeout_secs: u64,
    #[serde(default)]
    pub require_finish_subtask: bool,
    #[serde(default)]
    pub thinking_mode: Option<fero_protocol::ThinkingMode>,
    #[serde(default)]
    pub context_profile: Option<fero_protocol::ContextProfile>,
    #[serde(default)]
    pub context_limit_tokens: Option<u32>,
    #[serde(default)]
    pub max_steps: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwarmTaskResult {
    pub task_id: String,
    pub name: String,
    pub agent_id: String,
    pub role: String,
    pub status: String,
    pub provider: String,
    pub model: String,
    pub ok: bool,
    pub summary: String,
    pub tokens_used: u64,
    pub duration_ms: u64,
    pub changed_files: Vec<String>,
    pub effective_isolation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation_fallback_reason: Option<String>,
    pub worktree_branch: Option<String>,
    pub merge_outcome: Option<MergeOutcome>,
    pub failover_history: Vec<FailoverEvent>,
    pub failure_kind: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwarmStatusEntry {
    pub task_id: String,
    pub name: String,
    pub agent_id: String,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub state: String,
    pub isolate_worktree: bool,
    pub tokens_used: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubagentInspectResult {
    pub run: SubagentRunRow,
    pub mailbox: Vec<MailboxMessage>,
    pub worktree_diff: Option<String>,
}

#[derive(Clone)]
pub(super) struct ActiveHandle {
    pub(super) cancel: CancellationToken,
    pub(super) steer: SteerQueue,
}

#[derive(Clone)]
pub struct SwarmCoordinator {
    pub(super) config: WorkspaceConfig,
    swarm_config: SwarmConfigStore,
    pub(super) storage: Arc<SqliteStore>,
    pub(super) bus: EventBus,
    #[allow(dead_code)]
    hooks: HookRegistry,
    pub(super) permission_gate: PermissionGate,
    pub(super) secret_vault: SecretVault,
    pub(super) sandbox: UvToolRunner,
    pub(super) llm_router: ProviderRouter,
    pub(super) registry: CapabilityRegistry,
    pub(super) blackboard: Blackboard,
    pub(super) worktree_manager: WorktreeManager,
    pub(super) ast_indexer: Option<AstIndexer>,
    pub(super) mcp_manager: Option<McpManager>,
    pub(super) browser_manager: Option<crate::browser::BrowserManager>,
    pub(super) interaction_manager: Option<crate::interaction::InteractionManager>,
    pub(super) pending_inputs: Option<PendingInputRegistry>,
    pub(super) model_pool: ModelPool,
    pub(super) file_leases: FileLeaseManager,
    pub(super) active_tasks: Arc<StdRwLock<HashMap<String, SwarmStatusEntry>>>,
    pub(super) active_handles: Arc<StdRwLock<HashMap<String, ActiveHandle>>>,
}

impl SwarmCoordinator {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: WorkspaceConfig,
        storage: Arc<SqliteStore>,
        bus: EventBus,
        hooks: HookRegistry,
        permission_gate: PermissionGate,
        secret_vault: SecretVault,
        sandbox: UvToolRunner,
        llm_router: ProviderRouter,
        registry: CapabilityRegistry,
        blackboard: Blackboard,
        worktree_manager: WorktreeManager,
    ) -> Self {
        let swarm_config = SwarmConfigStore::new(config.swarm.clone());
        Self {
            config,
            swarm_config,
            storage,
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
            worktree_manager,
            ast_indexer: None,
            mcp_manager: None,
            browser_manager: None,
            interaction_manager: None,
            pending_inputs: None,
            model_pool: ModelPool::new(),
            file_leases: FileLeaseManager::new(),
            active_tasks: Arc::new(StdRwLock::new(HashMap::new())),
            active_handles: Arc::new(StdRwLock::new(HashMap::new())),
        }
    }

    pub fn with_ast_indexer(mut self, ast: AstIndexer) -> Self {
        self.ast_indexer = Some(ast);
        self
    }

    pub fn with_mcp_manager(mut self, mcp: McpManager) -> Self {
        self.mcp_manager = Some(mcp);
        self
    }

    pub fn with_browser_manager(mut self, bm: crate::browser::BrowserManager) -> Self {
        self.browser_manager = Some(bm);
        self
    }

    pub fn with_interaction_manager(mut self, im: crate::interaction::InteractionManager) -> Self {
        self.interaction_manager = Some(im);
        self
    }

    pub fn with_pending_inputs(mut self, pending: PendingInputRegistry) -> Self {
        self.pending_inputs = Some(pending);
        self
    }

    pub fn config(&self) -> SwarmConfig {
        self.swarm_config.get()
    }

    pub fn model_pool(&self) -> &ModelPool {
        &self.model_pool
    }

    pub fn file_leases(&self) -> &FileLeaseManager {
        &self.file_leases
    }

    /// Update live SwarmConfig in memory only (no global `~/.fero/config.toml` write).
    pub fn set_config_in_memory(&self, next: SwarmConfig) -> SwarmConfig {
        self.swarm_config.update_in_memory(next)
    }

    pub async fn set_config(&self, next: SwarmConfig) -> Result<SwarmConfig> {
        let updated = self.swarm_config.update_and_persist(next)?;
        let _ = self
            .bus
            .emit(
                None,
                DaemonEvent::SwarmConfigChanged {
                    config: updated.clone(),
                },
            )
            .await;
        Ok(updated)
    }

    pub async fn model_pool_snapshot(&self) -> Vec<ModelPoolEntry> {
        let opts = self.llm_router.list_enabled_model_entries().await;
        self.model_pool.snapshot(&opts)
    }

    /// Manually reset circuit-breaker state for a provider (and optional model) back to Healthy.
    pub fn reset_breaker(&self, provider: &str, model: Option<&str>) -> usize {
        self.model_pool.reset_breaker(provider, model)
    }

    pub fn list_profiles(&self) -> Vec<AgentProfile> {
        load_all_profiles(Path::new(&self.config.project.root))
    }

    pub fn upsert_profile(&self, profile: &AgentProfile) -> Result<Vec<AgentProfile>> {
        upsert_profile_file(Path::new(&self.config.project.root), profile)?;
        Ok(self.list_profiles())
    }

    pub fn delete_profile(&self, name: &str) -> Result<bool> {
        delete_profile_file(Path::new(&self.config.project.root), name)
    }

    /// Boot-time crash recovery: mark stale running/waiting runs as `interrupted`
    /// and prune only unreferenced orphan worktree directories.
    pub async fn reconcile_on_startup(&self) -> Result<(usize, usize)> {
        let (interrupted, preserved) = self.storage.reconcile_interrupted_subagents().await?;
        let pruned = self
            .worktree_manager
            .prune_orphans_except(&preserved)
            .await
            .unwrap_or(0);
        if interrupted > 0 || pruned > 0 {
            tracing::info!(
                interrupted,
                pruned,
                preserved = preserved.len(),
                "Swarm v2 startup crash reconciliation completed"
            );
        }
        Ok((interrupted, pruned))
    }

    pub async fn status(&self) -> Vec<SwarmStatusEntry> {
        let mut entries: Vec<_> = self
            .active_tasks
            .read()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default();
        entries.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        entries
    }

    pub async fn list_runs(&self, limit: usize) -> Result<Vec<SubagentRunRow>> {
        self.storage.list_subagent_runs(limit).await
    }

    pub async fn inspect_run(&self, agent_id: &str) -> Result<Option<SubagentInspectResult>> {
        let Some(run) = self.storage.get_subagent_run(agent_id).await? else {
            return Ok(None);
        };
        let mailbox = self
            .storage
            .list_subagent_mailbox(&run.run_id, 128)
            .await
            .unwrap_or_default();
        let worktree_diff = if let Some(ref wt_id) = run.worktree_id {
            self.worktree_manager
                .diff_summary(wt_id)
                .await
                .ok()
                .map(|d| d.diff)
        } else {
            None
        };
        Ok(Some(SubagentInspectResult {
            run,
            mailbox,
            worktree_diff,
        }))
    }

    pub fn steer_subagent(&self, agent_id: &str, message: String) -> Result<bool> {
        let handle = self
            .active_handles
            .read()
            .ok()
            .and_then(|g| g.get(agent_id).cloned());
        if let Some(h) = handle {
            h.steer.push(message);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn cancel_subagent(&self, agent_id: &str) -> bool {
        let handle = self
            .active_handles
            .read()
            .ok()
            .and_then(|g| g.get(agent_id).cloned());
        if let Some(h) = handle {
            h.cancel.cancel();
            true
        } else {
            false
        }
    }

    pub async fn merge_subagent(
        &self,
        agent_id: &str,
        strategy: MergeStrategy,
    ) -> Result<MergeOutcome> {
        let row = self
            .storage
            .get_subagent_run(agent_id)
            .await?
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("subagent '{agent_id}'")))?;
        let wt_id = row
            .worktree_id
            .ok_or_else(|| CoreError::Config(format!("subagent '{agent_id}' has no worktree")))?;
        let outcome = self.worktree_manager.merge_back(&wt_id, strategy).await?;
        if outcome.merged {
            let _ = self.worktree_manager.cleanup(&wt_id).await;
        }
        Ok(outcome)
    }
}
