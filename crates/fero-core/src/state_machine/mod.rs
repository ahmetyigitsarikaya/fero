//! Async Agent State Machine with Human-in-the-Loop suspension/resume and full ReAct loop.

mod compaction_bridge;
mod prompt_builder;
mod recovery;
mod stream_turn;
mod tool_dispatch_exec;
mod tool_dispatch_fs;
mod tool_dispatch_swarm;
mod tool_execution_loop;
mod tool_schemas;
mod turn_loop;
mod types;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use fero_protocol::{AgentState, DaemonEvent, InputRequest, InputResponse, WorkspaceConfig};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bus::{Blackboard, EventBus};
use crate::error::{CoreError, Result};
use crate::hooks::HookRegistry;
use crate::input::PendingInputRegistry;
use crate::llm::ProviderRouter;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use types::INPUT_TIMEOUT;

pub use prompt_builder::{
    build_brain_memory_prompt_section, build_mandatory_intent_protocol_section,
    build_swarm_playbook_section, build_system_prompt, build_system_prompt_with_continuation,
    normalize_turn_tool_call_ids, should_auto_continue,
};

#[derive(Clone)]
pub struct AgentRuntime {
    pub(super) config: WorkspaceConfig,
    pub(super) storage: Arc<SqliteStore>,
    pub(super) bus: EventBus,
    pub(super) hooks: HookRegistry,
    pub(super) permission_gate: PermissionGate,
    pub(super) secret_vault: SecretVault,
    pub(super) sandbox: UvToolRunner,
    pub(super) llm_router: Arc<ProviderRouter>,
    pub(super) registry: CapabilityRegistry,
    pub(super) blackboard: Blackboard,
    pub(super) ast_indexer: crate::ast::AstIndexer,
    pub(super) mcp_manager: Option<crate::mcp::McpManager>,
    pub(super) terminal_manager: Option<crate::terminal::TerminalManager>,
    pub(super) swarm_coordinator: Option<crate::swarm::SwarmCoordinator>,
    pub(super) pending_inputs: PendingInputRegistry,
    /// Tracks loaded skills per session to avoid duplicate injection.
    pub(super) loaded_skills: Arc<RwLock<HashMap<Uuid, Vec<String>>>>,
    /// Per-session live task checklists managed by `update_task_checklist`.
    pub(super) task_checklists: Arc<RwLock<HashMap<Uuid, Vec<fero_protocol::TaskChecklistItem>>>>,
    /// Per-session active structured plan & contract.
    pub(super) active_plans: Arc<RwLock<HashMap<Uuid, fero_protocol::PlanDocument>>>,
    /// Per-session file mutation & test freshness ledger for Completion Guard v2.
    pub(super) mutation_ledgers:
        Arc<RwLock<HashMap<Uuid, crate::completion_guard::FileMutationLedger>>>,
    /// Whether `finish_task` passed the Verification Gate for the current request.
    pub(super) finish_task_approved: Arc<RwLock<HashMap<Uuid, bool>>>,
    /// Per-session live task timer `(started_at_ms, Instant)`.
    pub(super) session_timers: Arc<RwLock<HashMap<Uuid, (i64, std::time::Instant)>>>,
    /// Per-session cancellation tokens for active agent runs.
    pub(super) active_cancels: Arc<RwLock<HashMap<Uuid, CancellationToken>>>,
    /// Optional sandboxed Chromium manager (registered as `BrowserProvider`).
    pub(super) browser_manager: Option<crate::browser::BrowserManager>,
    /// Optional shadow turn checkpoint manager (Time Machine).
    pub(super) checkpoint_manager: Option<crate::checkpoint::CheckpointManager>,
    /// Optional persistent LSP client manager (registered as `LspToolProvider`).
    pub(super) lsp_manager: Option<crate::diagnostics::lsp_client::LspManager>,
    /// Optional opt-in Voice Chat manager (`VoiceManager`).
    pub(super) voice_manager: Option<crate::voice::VoiceManager>,
    /// Optional opt-in FeroInteraction desktop control manager.
    pub(super) interaction_manager: Option<crate::interaction::InteractionManager>,
    /// Per-session transient screenshot attachments queued for the next multimodal LLM turn.
    pub(super) pending_vision_images:
        Arc<RwLock<HashMap<Uuid, Vec<crate::llm::types::LlmImageAttachment>>>>,
    /// Unified tool executor backed by `CapabilityToolRegistry` (`WebBrowse` + `Browser` + `LSP`).
    pub(super) tool_executor: crate::agent::UnifiedToolExecutor,
}

impl AgentRuntime {
    pub async fn invoke_builtin_for_test(
        &self,
        session_id: Uuid,
        tool_name: &str,
        args: serde_json::Value,
    ) -> Result<crate::tools::ToolOutput> {
        self.execute_builtin_tool(session_id, "test-agent", tool_name, &args)
            .await
    }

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
    ) -> Self {
        let mut tool_registry = crate::tool_platform::CapabilityToolRegistry::new();
        tool_registry.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
        let tool_executor = crate::agent::UnifiedToolExecutor::new(Arc::new(tool_registry));
        Self {
            config,
            storage,
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router: Arc::new(llm_router),
            registry,
            blackboard,
            ast_indexer: crate::ast::AstIndexer::new(),
            mcp_manager: None,
            terminal_manager: None,
            swarm_coordinator: None,
            pending_inputs: PendingInputRegistry::new(),
            loaded_skills: Arc::new(RwLock::new(HashMap::new())),
            task_checklists: Arc::new(RwLock::new(HashMap::new())),
            active_plans: Arc::new(RwLock::new(HashMap::new())),
            mutation_ledgers: Arc::new(RwLock::new(HashMap::new())),
            finish_task_approved: Arc::new(RwLock::new(HashMap::new())),
            session_timers: Arc::new(RwLock::new(HashMap::new())),
            active_cancels: Arc::new(RwLock::new(HashMap::new())),
            browser_manager: None,
            checkpoint_manager: None,
            lsp_manager: None,
            voice_manager: None,
            interaction_manager: None,
            pending_vision_images: Arc::new(RwLock::new(HashMap::new())),
            tool_executor,
        }
    }

    /// Persist the session's active plan, checklist, and mutation ledger to SQLite
    /// so daemon restarts recover cleanly without losing in-progress task state.
    async fn persist_session_runtime_state(&self, session_id: Uuid) {
        let plan_json = {
            let plans = self.active_plans.read().await;
            plans
                .get(&session_id)
                .and_then(|p| serde_json::to_string(p).ok())
        };
        let checklist_json = {
            let map = self.task_checklists.read().await;
            map.get(&session_id)
                .and_then(|c| serde_json::to_string(c).ok())
        };
        let ledger_json = {
            let ledgers = self.mutation_ledgers.read().await;
            ledgers
                .get(&session_id)
                .and_then(|l| serde_json::to_string(l).ok())
        };
        if plan_json.is_none() && checklist_json.is_none() && ledger_json.is_none() {
            return;
        }
        let row = crate::storage::SessionRuntimeStateRow {
            session_id: session_id.to_string(),
            plan_json,
            checklist_json,
            ledger_json,
            waves_json: None,
            updated_at: Utc::now().to_rfc3339(),
        };
        if let Err(err) = self.storage.upsert_session_runtime_state(&row).await {
            tracing::warn!(%session_id, error = %err, "failed to persist session_runtime_state");
        }
    }

    /// Hydrate persisted plan, checklist, and mutation ledger from SQLite on session resume.
    pub async fn hydrate_session_runtime_state(&self, session_id: Uuid) {
        let row = match self.storage.get_session_runtime_state(session_id).await {
            Ok(Some(r)) => r,
            _ => return,
        };
        if let Some(plan_raw) = row.plan_json.as_deref() {
            if let Ok(plan) = serde_json::from_str::<fero_protocol::PlanDocument>(plan_raw) {
                let mut plans = self.active_plans.write().await;
                plans.entry(session_id).or_insert(plan);
            }
        }
        if let Some(cl_raw) = row.checklist_json.as_deref() {
            if let Ok(items) = serde_json::from_str::<Vec<fero_protocol::TaskChecklistItem>>(cl_raw)
            {
                let mut map = self.task_checklists.write().await;
                map.entry(session_id).or_insert(items);
            }
        }
        if let Some(ledger_raw) = row.ledger_json.as_deref() {
            if let Ok(ledger) =
                serde_json::from_str::<crate::completion_guard::FileMutationLedger>(ledger_raw)
            {
                let mut ledgers = self.mutation_ledgers.write().await;
                ledgers.entry(session_id).or_insert(ledger);
            }
        }
    }

    pub fn with_ast_indexer(mut self, ast_indexer: crate::ast::AstIndexer) -> Self {
        self.ast_indexer = ast_indexer;
        self
    }

    pub fn with_mcp_manager(mut self, mcp_manager: crate::mcp::McpManager) -> Self {
        self.mcp_manager = Some(mcp_manager);
        self
    }

    pub fn with_terminal_manager(mut self, tm: crate::terminal::TerminalManager) -> Self {
        self.terminal_manager = Some(tm);
        self
    }

    fn rebuild_tool_executor(&mut self) {
        let mut tool_registry = crate::tool_platform::CapabilityToolRegistry::new();
        tool_registry.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
        if let Some(ref bm) = self.browser_manager {
            tool_registry.register_provider(Arc::new(
                crate::browser::provider::BrowserProvider::new(bm.clone()),
            ));
        }
        if let Some(ref lsp) = self.lsp_manager {
            tool_registry.register_provider(Arc::new(
                crate::diagnostics::lsp_client::LspToolProvider::new(lsp.clone()),
            ));
        }
        if let Some(ref im) = self.interaction_manager {
            tool_registry.register_provider(Arc::new(
                crate::interaction::provider::InteractionProvider::new(im.clone()),
            ));
        }
        self.tool_executor = crate::agent::UnifiedToolExecutor::new(Arc::new(tool_registry));
    }

    pub fn with_browser_manager(mut self, bm: crate::browser::BrowserManager) -> Self {
        self.browser_manager = Some(bm);
        self.rebuild_tool_executor();
        self
    }

    pub fn with_checkpoint_manager(mut self, cm: crate::checkpoint::CheckpointManager) -> Self {
        self.checkpoint_manager = Some(cm);
        self
    }

    pub fn with_lsp_manager(mut self, lsp: crate::diagnostics::lsp_client::LspManager) -> Self {
        self.lsp_manager = Some(lsp);
        self.rebuild_tool_executor();
        self
    }

    pub fn with_voice_manager(mut self, vm: crate::voice::VoiceManager) -> Self {
        self.voice_manager = Some(vm);
        self
    }

    pub fn with_interaction_manager(mut self, im: crate::interaction::InteractionManager) -> Self {
        self.interaction_manager = Some(im);
        self.rebuild_tool_executor();
        self
    }

    pub fn with_swarm_coordinator(mut self, swarm: crate::swarm::SwarmCoordinator) -> Self {
        self.swarm_coordinator = Some(swarm);
        self
    }

    pub async fn cancel_session(&self, session_id: Uuid) -> bool {
        let token = self.active_cancels.read().await.get(&session_id).cloned();
        let mut cancelled = if let Some(token) = token {
            token.cancel();
            true
        } else {
            false
        };
        let pending = self.pending_inputs.list_pending().await;
        for req in pending {
            if req.session_id == session_id {
                let _ = self.pending_inputs.cancel(req.request_id).await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::InputResolved {
                            request_id: req.request_id,
                            session_id,
                            approved: Some(false),
                            answer: None,
                            selected_option: None,
                            cancelled: true,
                        },
                    )
                    .await;
                cancelled = true;
            }
        }
        cancelled
    }

    /// Submit a user prompt to start a new agent task (text modality).
    pub async fn submit_prompt(
        &self,
        session_id: Uuid,
        agent_id: &str,
        prompt: &str,
    ) -> Result<()> {
        self.submit_prompt_with_modality(
            session_id,
            agent_id,
            prompt,
            fero_protocol::InputModality::Text,
        )
        .await
    }

    /// Submit a user prompt with explicit input modality (`Text` or `Voice`).
    pub async fn submit_prompt_with_modality(
        &self,
        session_id: Uuid,
        agent_id: &str,
        prompt: &str,
        modality: fero_protocol::InputModality,
    ) -> Result<()> {
        let cancel_token = CancellationToken::new();
        self.active_cancels
            .write()
            .await
            .insert(session_id, cancel_token.clone());

        // Transition: Idle -> Planning
        self.emit_state_change(
            Some(session_id),
            agent_id,
            AgentState::Idle,
            AgentState::Planning,
            None,
        )
        .await?;

        let result = self
            .run_agent_loop_with_modality(session_id, agent_id, prompt, cancel_token, modality)
            .await;

        self.active_cancels.write().await.remove(&session_id);
        result
    }

    /// Resolve a pending input request from a client.
    pub async fn resolve_input(&self, response: InputResponse) -> Result<()> {
        self.pending_inputs.resolve(response).await.map(|_| ())
    }

    pub async fn list_pending_inputs(&self) -> Vec<InputRequest> {
        self.pending_inputs.list_pending().await
    }

    pub fn pending_inputs(&self) -> PendingInputRegistry {
        self.pending_inputs.clone()
    }

    pub(super) async fn wait_for_input(
        &self,
        input_request: InputRequest,
        agent_cancel: Option<&CancellationToken>,
    ) -> Result<InputResponse> {
        let request_id = input_request.request_id;
        let session_id = input_request.session_id;
        let (cancellation, receiver) = self
            .pending_inputs
            .register(input_request.clone(), INPUT_TIMEOUT.as_secs())
            .await;

        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::InputRequested {
                    request: input_request,
                },
            )
            .await?;

        let agent_cancelled = async {
            if let Some(tok) = agent_cancel {
                tok.cancelled().await;
            } else {
                std::future::pending::<()>().await;
            }
        };

        tokio::select! {
            response = receiver => response.map_err(|_| CoreError::InputAlreadyResolved(request_id)),
            _ = cancellation.cancelled() => {
                let _ = self.pending_inputs.prune_expired().await;
                Err(CoreError::AgentBusy("input request cancelled".into()))
            }
            _ = agent_cancelled => {
                let _ = self.pending_inputs.cancel(request_id).await;
                Err(CoreError::AgentBusy("agent cancelled".into()))
            }
            _ = tokio::time::sleep(INPUT_TIMEOUT) => {
                let _ = self.pending_inputs.cancel(request_id).await;
                Err(CoreError::AgentBusy("input request timed out".into()))
            }
        }
    }

    pub(super) async fn emit_state_change(
        &self,
        session_id: Option<Uuid>,
        agent_id: &str,
        from: AgentState,
        to: AgentState,
        reason: Option<String>,
    ) -> Result<()> {
        if !from.can_transition_to(to) {
            return Err(CoreError::InvalidStateTransition {
                current: from,
                next: to,
            });
        }

        self.bus
            .emit(
                session_id,
                DaemonEvent::AgentStateChanged {
                    agent_id: agent_id.into(),
                    previous: from,
                    current: to,
                    reason,
                },
            )
            .await?;

        Ok(())
    }
}
