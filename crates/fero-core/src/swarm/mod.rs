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
pub mod shell_resilience;
pub mod timer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock as StdRwLock};

use chrono::Utc;
use fero_protocol::{
    ActionKind, DaemonEvent, PermissionDecision, PlanDocument, SwarmConfig, ThinkLevel,
    WorkspaceConfig,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::ast::AstIndexer;
use crate::bus::{Blackboard, EventBus};
use crate::error::{CoreError, Result};
use crate::hooks::HookRegistry;
use crate::input::PendingInputRegistry;
use crate::llm::{LlmMessage, ProviderRouter};
use crate::mcp::McpManager;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::{SqliteStore, SubagentRunRow};
use crate::swarm::config::SwarmConfigStore;
use crate::swarm::dag::{collect_transitive_dependents, validate_dag, DagNodeSpec};
use crate::swarm::file_lease::FileLeaseManager;
use crate::swarm::guard::SwarmTokenBudget;
use crate::swarm::mailbox::{MailboxMessage, SwarmMailbox};
use crate::swarm::model_pool::{ModelPool, ModelPoolEntry};
use crate::swarm::profiles::{
    delete_profile_file, load_all_profiles, resolve_profile, upsert_profile_file, AgentProfile,
    IsolationMode,
};
use crate::swarm::runner::{
    run_subagent_loop, FailoverEvent, SteerQueue, SubagentExecutionReport, SubagentLaunchParams,
    SubagentRunContext,
};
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
struct ActiveHandle {
    cancel: CancellationToken,
    steer: SteerQueue,
}

#[derive(Clone)]
pub struct SwarmCoordinator {
    config: WorkspaceConfig,
    swarm_config: SwarmConfigStore,
    storage: Arc<SqliteStore>,
    bus: EventBus,
    #[allow(dead_code)]
    hooks: HookRegistry,
    permission_gate: PermissionGate,
    secret_vault: SecretVault,
    sandbox: UvToolRunner,
    llm_router: ProviderRouter,
    registry: CapabilityRegistry,
    blackboard: Blackboard,
    worktree_manager: WorktreeManager,
    ast_indexer: Option<AstIndexer>,
    mcp_manager: Option<McpManager>,
    browser_manager: Option<crate::browser::BrowserManager>,
    interaction_manager: Option<crate::interaction::InteractionManager>,
    pending_inputs: Option<PendingInputRegistry>,
    model_pool: ModelPool,
    file_leases: FileLeaseManager,
    active_tasks: Arc<StdRwLock<HashMap<String, SwarmStatusEntry>>>,
    active_handles: Arc<StdRwLock<HashMap<String, ActiveHandle>>>,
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

    /// Validate a structured `PlanDocument`, extract the current ready wave of pending tasks,
    /// inject the shared interface contract + `owned_paths`, and execute them via `spawn_batch`.
    pub async fn spawn_plan_wave(
        &self,
        parent_session_id: Uuid,
        plan: &PlanDocument,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> Result<Vec<SwarmTaskResult>> {
        crate::swarm::plan_bridge::validate_plan_document(plan)?;
        let ready = crate::swarm::plan_bridge::ready_wave_tasks(plan);
        if ready.is_empty() {
            return Ok(Vec::new());
        }
        let tasks: Vec<SwarmTaskSpec> = ready
            .into_iter()
            .map(|task| SwarmTaskSpec {
                name: task.id.clone(),
                agent_id: None,
                prompt: crate::swarm::plan_bridge::build_worker_contract_prompt(plan, task),
                isolate_worktree: false,
                skill: None,
                role: Some(task.role.clone()),
                isolation: None,
                provider: None,
                model: None,
                think_level: None,
                depends_on: Vec::new(),
                share_worktree_of: None,
                blackboard_keys: Vec::new(),
                preload_skills: Vec::new(),
                owned_paths: task.owned_paths.clone(),
                wave_index: task.wave,
                extra_capabilities: Vec::new(),
                wall_timeout_secs: 0,
                require_finish_subtask: true,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
            })
            .collect();
        self.spawn_batch(parent_session_id, tasks, auto_merge, cancel_token)
            .await
    }

    /// Execute a structured `PlanDocument` across gated waves (Wave 1 -> Handoff -> Wave 2 -> Wave 3),
    /// enforcing role dependencies (`backend`/`frontend` Wave 1, `tester` Wave 2, `verify` Wave 3)
    /// and injecting the previous wave's Handoff Packet into downstream waves.
    pub async fn spawn_plan_waves_gated(
        &self,
        parent_session_id: Uuid,
        plan: &mut PlanDocument,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> Result<Vec<SwarmTaskResult>> {
        let waves = crate::swarm::plan_bridge::enforce_wave_dependencies(plan)?;
        let run_id = format!(
            "waves-{}",
            Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect::<String>()
        );
        let mut all_results: Vec<SwarmTaskResult> = Vec::new();
        let mut handoff_packet = String::new();
        let mut upstream_failed = false;

        for (idx, wave_ids) in waves.into_iter().enumerate() {
            let wave_index = (idx + 1) as u32;
            let wave_started_ms = crate::swarm::timer::now_epoch_ms();
            let wave_instant = std::time::Instant::now();

            if upstream_failed || cancel_token.is_cancelled() {
                let _ = self
                    .bus
                    .emit(
                        Some(parent_session_id),
                        DaemonEvent::WaveStateChanged {
                            session_id: parent_session_id,
                            run_id: run_id.clone(),
                            wave: fero_protocol::WaveState {
                                wave_index,
                                status: "skipped".into(),
                                task_ids: wave_ids.clone(),
                                started_at_ms: wave_started_ms,
                                ended_at_ms: Some(crate::swarm::timer::now_epoch_ms()),
                                duration_ms: Some(0),
                                handoff_summary: Some(
                                    "Skipped because an upstream wave failed or was cancelled."
                                        .into(),
                                ),
                            },
                        },
                    )
                    .await;
                continue;
            }

            let _ = self
                .bus
                .emit(
                    Some(parent_session_id),
                    DaemonEvent::WaveStateChanged {
                        session_id: parent_session_id,
                        run_id: run_id.clone(),
                        wave: fero_protocol::WaveState {
                            wave_index,
                            status: "running".into(),
                            task_ids: wave_ids.clone(),
                            started_at_ms: wave_started_ms,
                            ended_at_ms: None,
                            duration_ms: None,
                            handoff_summary: None,
                        },
                    },
                )
                .await;

            let wave_specs: Vec<SwarmTaskSpec> = plan
                .tasks
                .iter()
                .filter(|t| wave_ids.contains(&t.id))
                .map(|task| {
                    let mut prompt =
                        crate::swarm::plan_bridge::build_worker_contract_prompt(plan, task);
                    if !handoff_packet.is_empty() {
                        prompt.push_str("\n\n");
                        prompt.push_str(&handoff_packet);
                    }
                    SwarmTaskSpec {
                        name: task.id.clone(),
                        agent_id: None,
                        prompt,
                        isolate_worktree: false,
                        skill: None,
                        role: Some(task.role.clone()),
                        isolation: None,
                        provider: None,
                        model: None,
                        think_level: None,
                        depends_on: Vec::new(),
                        share_worktree_of: None,
                        blackboard_keys: Vec::new(),
                        preload_skills: Vec::new(),
                        owned_paths: task.owned_paths.clone(),
                        wave_index,
                        extra_capabilities: Vec::new(),
                        wall_timeout_secs: 0,
                        require_finish_subtask: true,
                        thinking_mode: None,
                        context_profile: None,
                        context_limit_tokens: None,
                        max_steps: None,
                    }
                })
                .collect();

            let wave_results = self
                .spawn_batch(
                    parent_session_id,
                    wave_specs,
                    auto_merge,
                    cancel_token.clone(),
                )
                .await?;
            let wave_ok = wave_results.iter().all(|r| r.ok);
            if !wave_ok {
                upstream_failed = true;
            }
            handoff_packet = crate::swarm::plan_bridge::build_wave_handoff_packet(
                Path::new(&self.config.project.root),
                plan,
                &wave_results,
            );
            let wave_ended_ms = crate::swarm::timer::now_epoch_ms();
            let wave_dur_ms = wave_instant.elapsed().as_millis() as u64;
            let _ = self
                .bus
                .emit(
                    Some(parent_session_id),
                    DaemonEvent::WaveStateChanged {
                        session_id: parent_session_id,
                        run_id: run_id.clone(),
                        wave: fero_protocol::WaveState {
                            wave_index,
                            status: if wave_ok { "completed" } else { "failed" }.into(),
                            task_ids: wave_ids,
                            started_at_ms: wave_started_ms,
                            ended_at_ms: Some(wave_ended_ms),
                            duration_ms: Some(wave_dur_ms),
                            handoff_summary: Some(
                                handoff_packet.chars().take(500).collect::<String>(),
                            ),
                        },
                    },
                )
                .await;

            all_results.extend(wave_results);
        }

        Ok(all_results)
    }

    /// Spawn a single on-demand sub-agent (`spawn_subagent` tool) and return its structured report.
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_single_on_demand(
        &self,
        parent_session_id: Uuid,
        role: String,
        task: String,
        owned_paths: Vec<String>,
        extra_capabilities: Vec<fero_protocol::CapabilityTag>,
        timeout_secs: Option<u64>,
        cancel_token: CancellationToken,
    ) -> Result<SwarmTaskResult> {
        self.spawn_single_on_demand_with_options(
            parent_session_id,
            role,
            task,
            owned_paths,
            extra_capabilities,
            timeout_secs,
            None,
            None,
            None,
            None,
            cancel_token,
        )
        .await
    }

    /// Spawn a single on-demand sub-agent with explicit `ThinkingMode` and `ContextProfile` overrides.
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_single_on_demand_with_options(
        &self,
        parent_session_id: Uuid,
        role: String,
        task: String,
        owned_paths: Vec<String>,
        extra_capabilities: Vec<fero_protocol::CapabilityTag>,
        timeout_secs: Option<u64>,
        thinking_mode: Option<fero_protocol::ThinkingMode>,
        context_profile: Option<fero_protocol::ContextProfile>,
        context_limit_tokens: Option<u32>,
        max_steps: Option<u32>,
        cancel_token: CancellationToken,
    ) -> Result<SwarmTaskResult> {
        let spec = SwarmTaskSpec {
            name: format!(
                "{}-{}",
                role,
                Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(6)
                    .collect::<String>()
            ),
            agent_id: None,
            prompt: task,
            isolate_worktree: false,
            skill: None,
            role: Some(role),
            isolation: None,
            provider: None,
            model: None,
            think_level: None,
            depends_on: Vec::new(),
            share_worktree_of: None,
            blackboard_keys: Vec::new(),
            preload_skills: Vec::new(),
            owned_paths,
            wave_index: 1,
            extra_capabilities,
            wall_timeout_secs: timeout_secs.unwrap_or(0),
            require_finish_subtask: true,
            thinking_mode,
            context_profile,
            context_limit_tokens,
            max_steps,
        };
        let mut res = self
            .spawn_batch(
                parent_session_id,
                vec![spec],
                self.swarm_config.get().auto_merge_verified,
                cancel_token,
            )
            .await?;
        res.pop()
            .ok_or_else(|| CoreError::Config("on-demand subagent produced no result".into()))
    }

    /// Spawn a DAG batch of subagents with strict validation, opt-in routing,
    /// shared worktree serialization, and instant transitive failure cascade.
    pub fn spawn_batch(
        &self,
        parent_session_id: Uuid,
        tasks: Vec<SwarmTaskSpec>,
        auto_merge: bool,
        cancel_token: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<SwarmTaskResult>>> + Send + '_>,
    > {
        self.spawn_batch_at_depth(parent_session_id, tasks, auto_merge, 1, cancel_token)
    }

    pub fn spawn_batch_at_depth(
        &self,
        parent_session_id: Uuid,
        mut tasks: Vec<SwarmTaskSpec>,
        auto_merge: bool,
        depth: u32,
        cancel_token: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<SwarmTaskResult>>> + Send + '_>,
    > {
        Box::pin(async move {
            if tasks.is_empty() {
                return Ok(Vec::new());
            }

            let is_interaction_app = self
                .storage
                .get_session_kind(parent_session_id)
                .await
                .unwrap_or_default()
                == fero_protocol::SessionKind::InteractionApp;
            if is_interaction_app {
                if let Some(ref im) = self.interaction_manager {
                    im.set_enabled(true).await;
                    if im.config().default_mode == fero_protocol::InteractionMode::Off {
                        im.set_mode(fero_protocol::InteractionMode::Guide).await;
                    }
                }
                for task in &mut tasks {
                    if !task
                        .extra_capabilities
                        .contains(&fero_protocol::CapabilityTag::DesktopInteraction)
                    {
                        task.extra_capabilities
                            .push(fero_protocol::CapabilityTag::DesktopInteraction);
                    }
                }
            }

            let swarm_cfg = self.swarm_config.get();
            if !swarm_cfg.enabled {
                return Err(CoreError::Config("swarm execution is disabled".into()));
            }
            if depth > swarm_cfg.max_depth {
                return Err(CoreError::InvalidParams(format!(
                    "swarm max_depth ({}) exceeded at depth {depth}",
                    swarm_cfg.max_depth
                )));
            }

            // 0. Normalize optional `name` and `agent_id` so LLMs can omit either cleanly.
            let mut tasks = tasks;
            let mut used_names = std::collections::HashSet::new();
            for (idx, t) in tasks.iter_mut().enumerate() {
                if t.name.trim().is_empty() {
                    let base = t
                        .agent_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| t.role.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                        .unwrap_or("worker");
                    let mut candidate = base.to_string();
                    if !used_names.insert(candidate.clone()) {
                        candidate = format!("{base}-{}", idx + 1);
                        used_names.insert(candidate.clone());
                    }
                    t.name = candidate;
                } else {
                    used_names.insert(t.name.clone());
                }
            }

            // 1. Validate DAG structure before creating any worktree or spending tokens
            let dag_nodes: Vec<DagNodeSpec> = tasks
                .iter()
                .map(|t| DagNodeSpec {
                    id: t.name.clone(),
                    depends_on: t.depends_on.clone(),
                    share_worktree_of: t.share_worktree_of.clone(),
                })
                .collect();
            let validated = validate_dag(&dag_nodes)?;

            let run_id = format!(
                "run-{}",
                Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(8)
                    .collect::<String>()
            );
            let max_parallel = swarm_cfg.max_parallel_agents.max(1) as usize;
            let semaphore = Arc::new(Semaphore::new(max_parallel));
            let swarm_budget = SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens);
            let mailbox = SwarmMailbox::new();

            // Shared DAG completion state & per-worktree write semaphores
            let task_outcomes: Arc<StdRwLock<HashMap<String, String>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let worktree_paths: Arc<StdRwLock<HashMap<String, (String, PathBuf)>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let worktree_locks: Arc<StdRwLock<HashMap<String, Arc<Semaphore>>>> =
                Arc::new(StdRwLock::new(HashMap::new()));
            let notify = Arc::new(Notify::new());

            let specs_by_name: HashMap<String, SwarmTaskSpec> =
                tasks.into_iter().map(|t| (t.name.clone(), t)).collect();

            let mut join_set = JoinSet::new();
            for (idx, task_name) in validated.order.iter().enumerate() {
                let Some(spec) = specs_by_name.get(task_name).cloned() else {
                    continue;
                };
                let short_id: String = Uuid::new_v4()
                    .simple()
                    .to_string()
                    .chars()
                    .take(8)
                    .collect();
                let task_id = format!("t{idx}-{short_id}");
                let agent_id = format!("subagent-{short_id}");
                let deps = validated
                    .effective_deps
                    .get(task_name)
                    .cloned()
                    .unwrap_or_default();
                let validated_clone = validated.clone();

                let coord = self.clone();
                let sem = semaphore.clone();
                let budget = swarm_budget.clone();
                let mb = mailbox.clone();
                let outcomes = task_outcomes.clone();
                let wt_map = worktree_paths.clone();
                let wt_locks = worktree_locks.clone();
                let notif = notify.clone();
                let parent_cancel = cancel_token.clone();
                let run_id_cl = run_id.clone();
                let cfg_snapshot = swarm_cfg.clone();

                join_set.spawn(async move {
                    // Wait for upstream DAG dependencies or immediate failure cascade
                    loop {
                        if parent_cancel.is_cancelled() {
                            if let Ok(mut g) = outcomes.write() {
                                g.insert(spec.name.clone(), "cancelled".into());
                            }
                            notif.notify_waiters();
                            return coord
                                .emit_skipped_or_cancelled(
                                    parent_session_id,
                                    &run_id_cl,
                                    task_id,
                                    agent_id,
                                    &spec,
                                    "cancelled",
                                    "cancelled before start",
                                )
                                .await;
                        }

                        let mut failed_upstream: Option<(String, String)> = None;
                        let mut all_ready = true;
                        if let Ok(g) = outcomes.read() {
                            for dep in &deps {
                                match g.get(dep) {
                                    Some(st) if st == "completed" => {}
                                    Some(st) => {
                                        failed_upstream = Some((dep.clone(), st.clone()));
                                        break;
                                    }
                                    None => {
                                        all_ready = false;
                                    }
                                }
                            }
                        }

                        if let Some((dep, dep_st)) = failed_upstream {
                            let reason =
                                format!("Upstream task '{dep}' did not complete (status={dep_st})");
                            if let Ok(mut g) = outcomes.write() {
                                g.insert(spec.name.clone(), "skipped".into());
                                for down in
                                    collect_transitive_dependents(&validated_clone, &spec.name)
                                {
                                    g.entry(down).or_insert_with(|| "skipped".into());
                                }
                            }
                            notif.notify_waiters();
                            return coord
                                .emit_skipped_or_cancelled(
                                    parent_session_id,
                                    &run_id_cl,
                                    task_id,
                                    agent_id,
                                    &spec,
                                    "skipped",
                                    &reason,
                                )
                                .await;
                        }

                        if all_ready {
                            break;
                        }
                        tokio::select! {
                            _ = parent_cancel.cancelled() => continue,
                            _ = notif.notified() => {}
                        }
                    }

                    // If sharing a worktree, serialize write access via per-worktree semaphore
                    let shared_wt_permit = if let Some(ref owner_name) = spec.share_worktree_of {
                        let wt_sem = wt_locks.write().ok().map(|mut g| {
                            g.entry(owner_name.clone())
                                .or_insert_with(|| Arc::new(Semaphore::new(1)))
                                .clone()
                        });
                        match wt_sem {
                            Some(s) => s.acquire_owned().await.ok(),
                            None => None,
                        }
                    } else {
                        None
                    };

                    let _global_permit = sem.acquire_owned().await.ok();
                    let shared_target = spec
                        .share_worktree_of
                        .as_ref()
                        .and_then(|owner| wt_map.read().ok().and_then(|g| g.get(owner).cloned()));

                    let res = coord
                        .execute_one_task(
                            parent_session_id,
                            run_id_cl,
                            task_id,
                            agent_id,
                            spec.clone(),
                            cfg_snapshot,
                            depth,
                            auto_merge,
                            budget,
                            mb,
                            shared_target,
                            &wt_map,
                            parent_cancel,
                        )
                        .await;

                    if let Ok(mut g) = outcomes.write() {
                        g.insert(spec.name.clone(), res.status.clone());
                    }
                    drop(shared_wt_permit);
                    notif.notify_waiters();
                    res
                });
            }

            let mut results = Vec::new();
            while let Some(joined) = join_set.join_next().await {
                if let Ok(res) = joined {
                    results.push(res);
                }
            }
            Ok(results)
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn emit_skipped_or_cancelled(
        &self,
        session_id: Uuid,
        run_id: &str,
        task_id: String,
        agent_id: String,
        spec: &SwarmTaskSpec,
        status: &str,
        reason: &str,
    ) -> SwarmTaskResult {
        let role = spec.role.clone().unwrap_or_else(|| "coder".into());
        let primary_p = self.llm_router.active_provider_name().await;
        let primary_m = self.llm_router.active_model_name().await;
        let _ = self
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::SubagentCompleted {
                    run_id: run_id.to_string(),
                    agent_id: agent_id.clone(),
                    role: role.clone(),
                    status: status.to_string(),
                    summary: reason.to_string(),
                    tokens_used: 0,
                    duration_ms: 0,
                    changed_files: vec![],
                    worktree_id: None,
                    error: Some(reason.to_string()),
                },
            )
            .await;
        SwarmTaskResult {
            task_id,
            name: spec.name.clone(),
            agent_id,
            role,
            status: status.to_string(),
            provider: primary_p,
            model: primary_m,
            ok: false,
            summary: reason.to_string(),
            tokens_used: 0,
            duration_ms: 0,
            changed_files: vec![],
            effective_isolation: "none".into(),
            isolation_fallback_reason: None,
            worktree_branch: None,
            merge_outcome: None,
            failover_history: vec![],
            failure_kind: Some(status.to_string()),
            error: Some(reason.to_string()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_one_task(
        &self,
        session_id: Uuid,
        run_id: String,
        task_id: String,
        agent_id: String,
        spec: SwarmTaskSpec,
        swarm_cfg: SwarmConfig,
        depth: u32,
        auto_merge: bool,
        swarm_budget: SwarmTokenBudget,
        mailbox: SwarmMailbox,
        shared_worktree: Option<(String, PathBuf)>,
        wt_map: &Arc<StdRwLock<HashMap<String, (String, PathBuf)>>>,
        parent_cancel: CancellationToken,
    ) -> SwarmTaskResult {
        let profile = resolve_profile(Path::new(&self.config.project.root), spec.role.as_deref());
        let primary_p = self.llm_router.active_provider_name().await;
        let primary_m = self.llm_router.active_model_name().await;
        let options = self.llm_router.list_enabled_model_entries().await;

        let (role_provider, role_model, role_fallbacks) = if swarm_cfg.multi_provider_routing {
            let role_key = spec.role.as_deref().unwrap_or(&profile.name);
            let parsed = crate::swarm::plan_bridge::resolve_role_route(&swarm_cfg, role_key);
            if parsed.0.is_none() && parsed.1.is_none() && parsed.2.is_empty() {
                crate::swarm::plan_bridge::resolve_role_route(&swarm_cfg, &profile.name)
            } else {
                parsed
            }
        } else {
            (None, None, Vec::new())
        };

        let req_provider = spec
            .provider
            .as_deref()
            .or(role_provider.as_deref())
            .or(profile.preferred_provider.as_deref());
        let req_model = spec
            .model
            .as_deref()
            .or(role_model.as_deref())
            .or(profile.preferred_model.as_deref());
        let mut fallback_specs = role_fallbacks;
        fallback_specs.extend(profile.fallback_models.iter().cloned());
        let route = self
            .model_pool
            .resolve_route(crate::swarm::model_pool::RouteRequest {
                swarm_cfg: &swarm_cfg,
                options: &options,
                primary_provider: &primary_p,
                primary_model: &primary_m,
                requested_provider: req_provider,
                requested_model: req_model,
                fallback_specs: &fallback_specs,
            });
        if let Some(ref notice) = route.clamped_notice {
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::LogEntry {
                        level: "warn".into(),
                        message: notice.clone(),
                    },
                )
                .await;
        }

        // Resolve isolation mode (worktree falls back cleanly to file_lease if non-Git or unborn HEAD)
        let requested_iso = spec
            .isolation
            .as_deref()
            .and_then(IsolationMode::parse)
            .unwrap_or_else(|| {
                if spec.share_worktree_of.is_some() {
                    IsolationMode::SharedWorktree
                } else if spec.isolate_worktree {
                    IsolationMode::Worktree
                } else if spec.role.is_some() {
                    profile.isolation
                } else {
                    IsolationMode::FileLease
                }
            });

        let mut created_own_worktree = false;
        let mut isolation_fallback_reason: Option<String> = None;
        let (effective_iso, workspace_dir, worktree_id, worktree_branch) = match requested_iso {
            IsolationMode::Readonly => (
                IsolationMode::Readonly,
                PathBuf::from(&self.config.project.root),
                None,
                None,
            ),
            IsolationMode::SharedWorktree => {
                if let Some((wt_id, wt_path)) = shared_worktree {
                    let br = WorktreeManager::branch_name(&wt_id);
                    (
                        IsolationMode::SharedWorktree,
                        wt_path,
                        Some(wt_id),
                        Some(br),
                    )
                } else {
                    isolation_fallback_reason =
                        Some("shared worktree unavailable; fell back to file_lease".into());
                    (
                        IsolationMode::FileLease,
                        PathBuf::from(&self.config.project.root),
                        None,
                        None,
                    )
                }
            }
            IsolationMode::Worktree => match self.worktree_manager.create(&task_id, None).await {
                Ok(info) => {
                    created_own_worktree = true;
                    let path = PathBuf::from(&info.path);
                    if let Ok(mut g) = wt_map.write() {
                        g.insert(spec.name.clone(), (task_id.clone(), path.clone()));
                    }
                    (
                        IsolationMode::Worktree,
                        path,
                        Some(task_id.clone()),
                        Some(info.branch),
                    )
                }
                Err(err) => {
                    let reason = format!("worktree unavailable ({err}); fell back to file_lease");
                    tracing::info!(
                        task = %spec.name,
                        reason = %err,
                        "worktree unavailable (non-Git or unborn HEAD); falling back to file_lease isolation"
                    );
                    isolation_fallback_reason = Some(reason);
                    (
                        IsolationMode::FileLease,
                        PathBuf::from(&self.config.project.root),
                        None,
                        None,
                    )
                }
            },
            IsolationMode::FileLease => (
                IsolationMode::FileLease,
                PathBuf::from(&self.config.project.root),
                None,
                None,
            ),
        };

        // Register child cancel token & steer queue
        let child_cancel = parent_cancel.child_token();
        let steer_queue = SteerQueue::default();
        if let Ok(mut g) = self.active_handles.write() {
            g.insert(
                agent_id.clone(),
                ActiveHandle {
                    cancel: child_cancel.clone(),
                    steer: steer_queue.clone(),
                },
            );
        }
        if let Ok(mut g) = self.active_tasks.write() {
            g.insert(
                task_id.clone(),
                SwarmStatusEntry {
                    task_id: task_id.clone(),
                    name: spec.name.clone(),
                    agent_id: agent_id.clone(),
                    role: profile.name.clone(),
                    provider: route.provider.clone(),
                    model: route.model.clone(),
                    state: "running".into(),
                    isolate_worktree: worktree_id.is_some(),
                    tokens_used: 0,
                },
            );
        }

        let think_level = spec
            .think_level
            .as_deref()
            .and_then(ThinkLevel::parse)
            .unwrap_or(profile.think_level);

        let mut extra_skills = spec.preload_skills.clone();
        if let Some(ref sk) = spec.skill {
            extra_skills.push(sk.clone());
        }

        let report: SubagentExecutionReport = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox,
                swarm_budget,
                steer_queue,
                cancel_token: child_cancel,
            },
            SubagentLaunchParams {
                run_id,
                session_id,
                agent_id: agent_id.clone(),
                task_name: spec.name.clone(),
                prompt: spec.prompt,
                profile: profile.clone(),
                provider: route.provider,
                model: route.model,
                think_level,
                isolation: effective_iso,
                workspace_dir,
                worktree_id: worktree_id.clone(),
                depth,
                blackboard_keys: spec.blackboard_keys,
                extra_skills,
                owned_paths: spec.owned_paths,
                initial_messages: None,
                prior_failovers: vec![],
                wave_index: spec.wave_index,
                extra_capabilities: spec.extra_capabilities,
                wall_timeout_secs: spec.wall_timeout_secs,
                handoff_context: None,
                require_finish_subtask: spec.require_finish_subtask,
                thinking_mode: spec.thinking_mode,
                context_profile: spec.context_profile,
                context_limit_tokens: spec.context_limit_tokens,
                max_steps: spec.max_steps,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;

        if let Ok(mut g) = self.active_handles.write() {
            g.remove(&agent_id);
        }
        if let Ok(mut g) = self.active_tasks.write() {
            if let Some(e) = g.get_mut(&task_id) {
                e.state = report.status.clone();
                e.provider = report.provider.clone();
                e.model = report.model.clone();
                e.tokens_used = report.tokens_used;
            }
        }

        // Publish summary to session blackboard
        let _ = self
            .blackboard
            .set(
                session_id,
                &agent_id,
                &format!("swarm.result.{}", spec.name),
                &serde_json::json!({
                    "task_id": task_id,
                    "agent_id": agent_id,
                    "role": report.role,
                    "status": report.status,
                    "summary": report.summary,
                    "changed_files": report.changed_files,
                    "worktree_branch": worktree_branch,
                }),
            )
            .await;

        // Auto-merge if requested & permitted
        let mut merge_outcome = None;
        if created_own_worktree
            && report.status == "completed"
            && (auto_merge || swarm_cfg.auto_merge_verified)
        {
            if let Some(ref wt_id) = worktree_id {
                let can_merge = matches!(
                    self.permission_gate
                        .evaluate(ActionKind::WriteFileWorkspace, &self.config.project.root)
                        .await,
                    Ok(PermissionDecision::Allow)
                );
                if can_merge {
                    match self
                        .worktree_manager
                        .merge_back(wt_id, MergeStrategy::Merge)
                        .await
                    {
                        Ok(outcome) => {
                            let merged = outcome.merged;
                            merge_outcome = Some(outcome);
                            if merged {
                                let _ = self.worktree_manager.cleanup(wt_id).await;
                            }
                        }
                        Err(e) => {
                            merge_outcome = Some(MergeOutcome {
                                task_id: wt_id.clone(),
                                branch: worktree_branch.clone().unwrap_or_default(),
                                merged: false,
                                conflicts: vec![],
                                message: e.to_string(),
                            });
                        }
                    }
                }
            }
        }

        SwarmTaskResult {
            task_id,
            name: spec.name,
            agent_id,
            role: report.role,
            ok: report.status == "completed",
            status: report.status,
            provider: report.provider,
            model: report.model,
            summary: report.summary,
            tokens_used: report.tokens_used,
            duration_ms: report.duration_ms,
            changed_files: report.changed_files,
            effective_isolation: effective_iso.as_str().to_string(),
            isolation_fallback_reason,
            worktree_branch,
            merge_outcome,
            failover_history: report.failover_history,
            failure_kind: report.failure_kind,
            error: report.error,
        }
    }

    /// Tier-2 Orchestrator/Operator Reassignment: loads preserved checkpoint & worktree,
    /// enforces opt-in routing policy, injects handoff note, and finishes the task.
    pub async fn reassign_subagent(
        &self,
        agent_id: &str,
        provider: &str,
        model: &str,
        think_level: Option<ThinkLevel>,
        instruction: Option<String>,
        cancel_token: CancellationToken,
    ) -> Result<SubagentExecutionReport> {
        let swarm_cfg = self.swarm_config.get();
        let primary_p = self.llm_router.active_provider_name().await;
        if !swarm_cfg.multi_provider_routing && !provider.eq_ignore_ascii_case(&primary_p) {
            return Err(CoreError::PermissionDenied(
                "multi_provider_routing is OFF; enable it via `swarm.config.set` before reassigning to another provider".into(),
            ));
        }

        let row = self
            .storage
            .get_subagent_run(agent_id)
            .await?
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("subagent '{agent_id}'")))?;

        let mut msgs: Vec<LlmMessage> =
            serde_json::from_str(&row.messages_checkpoint_json).unwrap_or_default();
        let handoff = format!(
            "Taking over from {}/{} which stopped with status '{}' ({}). Existing files are preserved.{}",
            row.provider,
            row.model,
            row.status,
            row.error.as_deref().unwrap_or("unknown"),
            instruction
                .as_deref()
                .map(|i| format!(" Additional operator instruction: {i}"))
                .unwrap_or_default()
        );
        msgs.push(LlmMessage {
            role: "user".into(),
            content: Some(handoff),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        });

        let mut failovers: Vec<FailoverEvent> =
            serde_json::from_str(&row.failover_history_json).unwrap_or_default();
        failovers.push(FailoverEvent {
            timestamp: Utc::now().to_rfc3339(),
            from_provider: row.provider.clone(),
            from_model: row.model.clone(),
            to_provider: provider.to_string(),
            to_model: model.to_string(),
            reason: row
                .error
                .clone()
                .unwrap_or_else(|| "manual reassignment".into()),
            tier: 2,
        });

        let session_id = Uuid::parse_str(&row.session_id).unwrap_or_else(|_| Uuid::new_v4());
        let _ = self
            .bus
            .emit(
                Some(session_id),
                DaemonEvent::SubagentFailover {
                    run_id: row.run_id.clone(),
                    agent_id: row.agent_id.clone(),
                    from_provider: row.provider.clone(),
                    from_model: row.model.clone(),
                    to_provider: provider.to_string(),
                    to_model: model.to_string(),
                    reason: row.error.clone().unwrap_or_else(|| "reassigned".into()),
                    tier: 2,
                },
            )
            .await;

        let profile = resolve_profile(Path::new(&self.config.project.root), Some(&row.role));
        let workspace_dir = row
            .worktree_path
            .as_deref()
            .filter(|p| Path::new(p).is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.config.project.root));
        let isolation = IsolationMode::parse(&row.isolation).unwrap_or(IsolationMode::FileLease);

        let report = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox: SwarmMailbox::new(),
                swarm_budget: SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens),
                steer_queue: SteerQueue::default(),
                cancel_token,
            },
            SubagentLaunchParams {
                run_id: row.run_id,
                session_id,
                agent_id: row.agent_id,
                task_name: row.task_name,
                prompt: String::new(),
                profile: profile.clone(),
                provider: provider.to_string(),
                model: model.to_string(),
                think_level: think_level.unwrap_or(profile.think_level),
                isolation,
                workspace_dir,
                worktree_id: row.worktree_id,
                depth: row.depth,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: Some(msgs),
                prior_failovers: failovers,
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;
        Ok(report)
    }

    /// Wake a completed or interrupted subagent with its saved checkpoint & worktree intact.
    pub async fn resume_subagent(
        &self,
        agent_id: &str,
        prompt: &str,
        cancel_token: CancellationToken,
    ) -> Result<SubagentExecutionReport> {
        let row = self
            .storage
            .get_subagent_run(agent_id)
            .await?
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("subagent '{agent_id}'")))?;
        let mut msgs: Vec<LlmMessage> =
            serde_json::from_str(&row.messages_checkpoint_json).unwrap_or_default();
        msgs.push(LlmMessage {
            role: "user".into(),
            content: Some(prompt.to_string()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        });
        let swarm_cfg = self.swarm_config.get();
        let session_id = Uuid::parse_str(&row.session_id).unwrap_or_else(|_| Uuid::new_v4());
        let profile = resolve_profile(Path::new(&self.config.project.root), Some(&row.role));
        let workspace_dir = row
            .worktree_path
            .as_deref()
            .filter(|p| Path::new(p).is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.config.project.root));
        let isolation = IsolationMode::parse(&row.isolation).unwrap_or(IsolationMode::FileLease);
        let failovers: Vec<FailoverEvent> =
            serde_json::from_str(&row.failover_history_json).unwrap_or_default();

        let report = run_subagent_loop(
            SubagentRunContext {
                config: self.config.clone(),
                swarm_cfg: swarm_cfg.clone(),
                storage: self.storage.clone(),
                bus: self.bus.clone(),
                permission_gate: self.permission_gate.clone(),
                secret_vault: self.secret_vault.clone(),
                sandbox: self.sandbox.clone(),
                llm_router: self.llm_router.clone(),
                registry: self.registry.clone(),
                blackboard: self.blackboard.clone(),
                ast_indexer: self.ast_indexer.clone(),
                mcp_manager: self.mcp_manager.clone(),
                browser_manager: self.browser_manager.clone(),
                interaction_manager: self.interaction_manager.clone(),
                pending_inputs: self.pending_inputs.clone(),
                model_pool: self.model_pool.clone(),
                file_leases: self.file_leases.clone(),
                mailbox: SwarmMailbox::new(),
                swarm_budget: SwarmTokenBudget::new(swarm_cfg.max_swarm_tokens),
                steer_queue: SteerQueue::default(),
                cancel_token,
            },
            SubagentLaunchParams {
                run_id: row.run_id,
                session_id,
                agent_id: row.agent_id,
                task_name: row.task_name,
                prompt: prompt.to_string(),
                profile: profile.clone(),
                provider: row.provider,
                model: row.model,
                think_level: profile.think_level,
                isolation,
                workspace_dir,
                worktree_id: row.worktree_id,
                depth: row.depth,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: Some(msgs),
                prior_failovers: failovers,
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: self.config.swarm.defaults.inherit_full_capabilities,
            },
        )
        .await;
        Ok(report)
    }

    /// Merge a subagent's preserved worktree into the main branch.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{LlmChunk, MockLlmProvider};
    use fero_protocol::PermissionProfile;
    use tempfile::TempDir;

    #[tokio::test]
    async fn parallel_git_worktrees_swarm_merge_and_conflict_abort() {
        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join(".fero").join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(tmp.path().join("shared.txt"), "base-line\n").unwrap();

        let dirs = crate::config::resolve_project_dirs(tmp.path());
        let mut config = WorkspaceConfig::zero_config(crate::config::build_metadata(&dirs));
        config.default_profile = PermissionProfile::Turbo;

        let storage = Arc::new(SqliteStore::open(state_dir.join("fero.db")).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let gate = PermissionGate::new(PermissionProfile::Turbo);
        let vault = SecretVault::new();
        let sandbox = UvToolRunner::new(10);
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());
        let wt_mgr = WorktreeManager::new(tmp.path(), &state_dir);
        wt_mgr.ensure_git_repo().await.unwrap();

        let mock = Arc::new(MockLlmProvider::new());
        mock.add_script(
            "TASK_ALPHA",
            vec![
                LlmChunk::ToolCallComplete {
                    id: "c_a".into(),
                    name: "write_file".into(),
                    arguments: r#"{"path":"file_a.txt","content":"alpha-ok\n"}"#.into(),
                },
                LlmChunk::Done {
                    finish_reason: "tool_calls".into(),
                },
            ],
        )
        .await;
        mock.add_script(
            "TASK_BETA",
            vec![
                LlmChunk::ToolCallComplete {
                    id: "c_b".into(),
                    name: "write_file".into(),
                    arguments: r#"{"path":"file_b.txt","content":"beta-ok\n"}"#.into(),
                },
                LlmChunk::Done {
                    finish_reason: "tool_calls".into(),
                },
            ],
        )
        .await;

        let router = ProviderRouter::with_provider(mock);
        let swarm = SwarmCoordinator::new(
            config,
            storage.clone(),
            bus,
            hooks,
            gate,
            vault,
            sandbox,
            router,
            registry,
            blackboard.clone(),
            wt_mgr.clone(),
        );

        let parent_sid = Uuid::new_v4();
        storage
            .create_session(
                parent_sid,
                &tmp.path().to_string_lossy(),
                PermissionProfile::Turbo,
            )
            .await
            .unwrap();

        let results = swarm
            .spawn_batch(
                parent_sid,
                vec![
                    SwarmTaskSpec {
                        name: "alpha".into(),
                        prompt: "TASK_ALPHA write file_a".into(),
                        isolate_worktree: true,
                        ..Default::default()
                    },
                    SwarmTaskSpec {
                        name: "beta".into(),
                        prompt: "TASK_BETA write file_b".into(),
                        isolate_worktree: true,
                        ..Default::default()
                    },
                ],
                true,
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.ok));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("file_a.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "alpha-ok\n"
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("file_b.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "beta-ok\n"
        );
        assert!(blackboard
            .get(parent_sid, "swarm.result.alpha")
            .await
            .unwrap()
            .is_some());

        // Verify conflict detection + clean git merge --abort
        let wt1 = wt_mgr.create("conflict_1", None).await.unwrap();
        let wt2 = wt_mgr.create("conflict_2", None).await.unwrap();
        std::fs::write(PathBuf::from(&wt1.path).join("shared.txt"), "branch-1\n").unwrap();
        std::fs::write(PathBuf::from(&wt2.path).join("shared.txt"), "branch-2\n").unwrap();

        let m1 = wt_mgr
            .merge_back("conflict_1", MergeStrategy::Merge)
            .await
            .unwrap();
        assert!(m1.merged);
        let m2 = wt_mgr
            .merge_back("conflict_2", MergeStrategy::Merge)
            .await
            .unwrap();
        assert!(!m2.merged);
        assert!(m2.conflicts.iter().any(|c| c.contains("shared.txt")));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("shared.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "branch-1\n"
        );
        wt_mgr.cleanup("conflict_1").await.unwrap();
        wt_mgr.cleanup("conflict_2").await.unwrap();
    }
}
