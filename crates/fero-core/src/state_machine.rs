//! Async Agent State Machine with Human-in-the-Loop suspension/resume and full ReAct loop.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use fero_protocol::{
    ActionKind, AgentState, CapabilityKind, DaemonEvent, InputKind, InputRequest, InputResponse,
    PermissionDecision, WorkspaceConfig,
};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bus::{Blackboard, EventBus};
use crate::error::{CoreError, Result};
use crate::hooks::HookRegistry;
use crate::input::PendingInputRegistry;
use crate::llm::{LlmChunk, LlmMessage, LlmRequest, LlmTool, LlmToolCall, ProviderRouter};
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::SqliteStore;
use crate::tools::ToolOutput;
use rusqlite::params;

/// Maximum time to wait for user input before considering the request abandoned.
const INPUT_TIMEOUT: Duration = Duration::from_secs(30 * 60); // 30 minutes

/// Built-in native tool name constants.
mod builtin_tools {
    pub const READ_FILE: &str = "read_file";
    pub const WRITE_FILE: &str = "write_file";
    pub const APPEND_FILE: &str = "append_file";
    pub const EDIT_FILE: &str = "edit_file";
    pub const REPLACE_LINES: &str = "replace_lines";
    pub const LIST_DIR: &str = "list_dir";
    pub const GREP_SEARCH: &str = "grep_search";
    pub const GLOB_FILES: &str = "glob_files";
    pub const DELETE_FILE: &str = "delete_file";
    pub const HTTP_PROBE: &str = "http_probe";
    pub const WAIT_FOR_PORT: &str = "wait_for_port";
    pub const SLEEP_MS: &str = "sleep_ms";
    pub const RUN_SHELL: &str = "run_shell";
    pub const TERMINAL_STATUS: &str = "terminal_status";
    pub const TERMINAL_STOP: &str = "terminal_stop";
    pub const TERMINAL_LIST: &str = "terminal_list";
    pub const UPDATE_TASK_CHECKLIST: &str = "update_task_checklist";
    pub const FINISH_TASK: &str = "finish_task";
    pub const CREATE_PLAN: &str = "create_plan";
    pub const UPDATE_PLAN: &str = "update_plan";
    pub const ASK_USER: &str = "ask_user";
    pub const SEARCH_CAPABILITIES: &str = "search_capabilities";
    pub const LOAD_SKILL: &str = "load_skill";
    pub const INVOKE_PYTHON_TOOL: &str = "invoke_python_tool";
    pub const INVOKE_MCP_TOOL: &str = "invoke_mcp_tool";
    pub const AST_MAP: &str = "ast_map";
    pub const READ_SYMBOL: &str = "read_symbol";
    pub const SPAWN_SUBAGENT: &str = "spawn_subagent";
    pub const SPAWN_SUBAGENTS: &str = "spawn_subagents";
    pub const RESUME_SUBAGENT: &str = "resume_subagent";
    pub const REASSIGN_SUBAGENT: &str = "reassign_subagent";
    pub const STEER_SUBAGENT: &str = "steer_subagent";
    pub const CANCEL_SUBAGENT: &str = "cancel_subagent";
    pub const SWARM_STATUS: &str = "swarm_status";
    pub const BLACKBOARD_PUT: &str = "blackboard_put";
    pub const BLACKBOARD_GET: &str = "blackboard_get";
    pub const ENABLE_TOOL_GROUP: &str = "enable_tool_group";
    pub const READ_SPILL: &str = "read_spill";
}

/// AgentRuntime manages the lifecycle of one or more concurrent agent tasks.
#[derive(Clone)]
pub struct AgentRuntime {
    config: WorkspaceConfig,
    storage: Arc<SqliteStore>,
    bus: EventBus,
    hooks: HookRegistry,
    permission_gate: PermissionGate,
    secret_vault: SecretVault,
    sandbox: UvToolRunner,
    llm_router: Arc<ProviderRouter>,
    registry: CapabilityRegistry,
    blackboard: Blackboard,
    ast_indexer: crate::ast::AstIndexer,
    mcp_manager: Option<crate::mcp::McpManager>,
    terminal_manager: Option<crate::terminal::TerminalManager>,
    swarm_coordinator: Option<crate::swarm::SwarmCoordinator>,
    pending_inputs: PendingInputRegistry,
    /// Tracks loaded skills per session to avoid duplicate injection.
    loaded_skills: Arc<RwLock<HashMap<Uuid, Vec<String>>>>,
    /// Per-session live task checklists managed by `update_task_checklist`.
    task_checklists: Arc<RwLock<HashMap<Uuid, Vec<fero_protocol::TaskChecklistItem>>>>,
    /// Per-session active structured plan & contract.
    active_plans: Arc<RwLock<HashMap<Uuid, fero_protocol::PlanDocument>>>,
    /// Per-session file mutation & test freshness ledger for Completion Guard v2.
    mutation_ledgers: Arc<RwLock<HashMap<Uuid, crate::completion_guard::FileMutationLedger>>>,
    /// Whether `finish_task` passed the Verification Gate for the current request.
    finish_task_approved: Arc<RwLock<HashMap<Uuid, bool>>>,
    /// Per-session live task timer `(started_at_ms, Instant)`.
    session_timers: Arc<RwLock<HashMap<Uuid, (i64, std::time::Instant)>>>,
    /// Per-session cancellation tokens for active agent runs.
    active_cancels: Arc<RwLock<HashMap<Uuid, CancellationToken>>>,
    /// Optional sandboxed Chromium manager (registered as `BrowserProvider`).
    browser_manager: Option<crate::browser::BrowserManager>,
    /// Optional shadow turn checkpoint manager (Time Machine).
    checkpoint_manager: Option<crate::checkpoint::CheckpointManager>,
    /// Optional persistent LSP client manager (registered as `LspToolProvider`).
    lsp_manager: Option<crate::diagnostics::lsp_client::LspManager>,
    /// Optional opt-in Voice Chat manager (`VoiceManager`).
    voice_manager: Option<crate::voice::VoiceManager>,
    /// Optional opt-in FeroInteraction desktop control manager.
    interaction_manager: Option<crate::interaction::InteractionManager>,
    /// Per-session transient screenshot attachments queued for the next multimodal LLM turn.
    pending_vision_images: Arc<RwLock<HashMap<Uuid, Vec<crate::llm::types::LlmImageAttachment>>>>,
    /// Unified tool executor backed by `CapabilityToolRegistry` (`WebBrowse` + `Browser` + `LSP`).
    tool_executor: crate::agent::UnifiedToolExecutor,
}

impl AgentRuntime {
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

    /// Return the exact list of tool names currently advertised to the LLM for this workspace.
    pub async fn advertised_tool_names(&self) -> Result<Vec<String>> {
        let caps = self.registry.list(None, None).await?;
        let defs = self.build_tool_definitions(&caps).await?;
        Ok(defs.into_iter().map(|t| t.name).collect())
    }

    /// Return true if `name` is provided by a registered `CapabilityToolRegistry` plugin.
    pub fn is_plugin_tool(&self, name: &str) -> bool {
        self.tool_executor
            .registry()
            .specs_for_role(
                "orchestrator",
                &[
                    fero_protocol::CapabilityTag::WebBrowse,
                    fero_protocol::CapabilityTag::CodeSearch,
                    fero_protocol::CapabilityTag::DesktopInteraction,
                ],
            )
            .iter()
            .any(|s| s.name == name)
    }

    /// Return true if `name` has a concrete registered handler in this runtime.
    pub async fn is_tool_handled(&self, name: &str) -> bool {
        if self.is_builtin_tool(name) || self.is_plugin_tool(name) {
            return true;
        }
        self.registry
            .list(None, None)
            .await
            .map(|caps| caps.iter().any(|c| c.name == name))
            .unwrap_or(false)
    }

    /// Execute a built-in tool directly (used by integration tests).
    pub async fn invoke_builtin_for_test(
        &self,
        session_id: Uuid,
        tool_name: &str,
        args: Value,
    ) -> Result<ToolOutput> {
        self.execute_builtin_tool_inner(session_id, "test", tool_name, &args, true)
            .await
    }

    /// Cancel an active agent run (and any pending HITL inputs) for `session_id`.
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

    /// Execute a native built-in tool and return structured output.
    pub async fn execute_builtin_tool(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
    ) -> Result<ToolOutput> {
        self.execute_builtin_tool_inner(session_id, agent_id, tool_name, args, false)
            .await
    }

    async fn execute_builtin_tool_inner(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
        already_approved: bool,
    ) -> Result<ToolOutput> {
        let workspace_root = std::path::Path::new(&self.config.project.root);

        match tool_name {
            builtin_tools::READ_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let start_line = args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                let end_line = args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                crate::tools::read_file(workspace_root, path, start_line, end_line)
            }
            builtin_tools::WRITE_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "write_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-write_file")
                    .await?;
                let mut out = crate::tools::write_file(workspace_root, path, content)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::APPEND_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "append_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-append_file")
                    .await?;
                let mut out = crate::tools::append_file(workspace_root, path, content)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::EDIT_FILE => {
                let (path, old_text, new_text, replace_all) =
                    crate::tools::parse_edit_file_args(args)?;
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-edit_file")
                    .await?;
                let mut out =
                    crate::tools::edit_file(workspace_root, path, old_text, new_text, replace_all)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::REPLACE_LINES => {
                let (path, start_line, end_line, new_content, expected_anchor) =
                    crate::tools::parse_replace_lines_args(args)?;
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-replace_lines")
                    .await?;
                let mut val = crate::tools::replace_lines(
                    workspace_root,
                    path,
                    start_line,
                    end_line,
                    new_content,
                    expected_anchor,
                )?;
                {
                    let mut ledgers = self.mutation_ledgers.write().await;
                    ledgers.entry(session_id).or_default().record_mutation(path);
                }
                self.persist_session_runtime_state(session_id).await;
                let diag =
                    crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path).await;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                    obj.insert(
                        "diagnostics_checker".into(),
                        Value::String(diag.checker.clone()),
                    );
                    obj.insert(
                        "diagnostics".into(),
                        serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                    );
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(ToolOutput {
                    ok: true,
                    value: val,
                })
            }
            builtin_tools::LIST_DIR => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
                let include_hidden = args
                    .get("include_hidden")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::list_dir_with_options(workspace_root, path, depth, include_hidden)
            }
            builtin_tools::GREP_SEARCH => {
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                let path = args.get("path").and_then(|v| v.as_str());
                let glob = args.get("glob").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .or_else(|| args.get("limit"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50) as usize;
                let case_insensitive = args
                    .get("case_insensitive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::grep_search_v2(
                    workspace_root,
                    pattern,
                    path,
                    glob,
                    max_results,
                    case_insensitive,
                )
            }
            builtin_tools::GLOB_FILES => {
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
                let path = args.get("path").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(200) as usize;
                crate::tools::glob_files(workspace_root, pattern, path, max_results)
            }
            builtin_tools::DELETE_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "delete_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-delete_file")
                    .await?;
                let mut out = crate::tools::delete_file(workspace_root, path)?;
                if out.ok {
                    let mut ledgers = self.mutation_ledgers.write().await;
                    ledgers.entry(session_id).or_default().record_mutation(path);
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::HTTP_PROBE => {
                let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
                let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let headers = args.get("headers").and_then(|v| v.as_object());
                let body = args.get("body").and_then(|v| v.as_str());
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(10_000);
                crate::tools::http_probe(
                    method,
                    url,
                    headers,
                    body,
                    timeout_ms,
                    self.config.http_probe_allow_external,
                )
                .await
            }
            builtin_tools::WAIT_FOR_PORT => {
                let host = args
                    .get("host")
                    .and_then(|v| v.as_str())
                    .unwrap_or("127.0.0.1");
                let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                let timeout_secs = args
                    .get("timeout_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15);
                crate::tools::wait_for_port(host, port, timeout_secs).await
            }
            builtin_tools::SLEEP_MS => {
                let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(500);
                crate::tools::sleep_ms(ms).await
            }
            builtin_tools::SPAWN_SUBAGENT => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let role = args
                    .get("role")
                    .and_then(|v| v.as_str())
                    .unwrap_or("coder")
                    .to_string();
                let task = args
                    .get("task")
                    .or_else(|| args.get("prompt"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if task.trim().is_empty() {
                    return Err(CoreError::Config(
                        "spawn_subagent requires a non-empty 'task' argument".into(),
                    ));
                }
                let owned_paths: Vec<String> = args
                    .get("owned_paths")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let extra_capabilities: Vec<fero_protocol::CapabilityTag> = args
                    .get("extra_capabilities")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let mut extra_capabilities = extra_capabilities;
                let is_interaction_app = self
                    .storage
                    .get_session_kind(session_id)
                    .await
                    .unwrap_or_default()
                    == fero_protocol::SessionKind::InteractionApp;
                if is_interaction_app
                    && !extra_capabilities
                        .contains(&fero_protocol::CapabilityTag::DesktopInteraction)
                {
                    extra_capabilities.push(fero_protocol::CapabilityTag::DesktopInteraction);
                }
                let timeout_secs = args.get("timeout_secs").and_then(|v| v.as_u64());
                let thinking_mode = args
                    .get("thinking_mode")
                    .and_then(|v| v.as_str())
                    .and_then(fero_protocol::ThinkingMode::parse);
                let context_profile = args
                    .get("context_profile")
                    .and_then(|v| v.as_str())
                    .and_then(fero_protocol::ContextProfile::parse);
                let context_limit_tokens = args
                    .get("context_limit_tokens")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32);
                let max_steps = args
                    .get("max_steps")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32);
                let res = swarm
                    .spawn_single_on_demand_with_options(
                        session_id,
                        role,
                        task,
                        owned_paths,
                        extra_capabilities,
                        timeout_secs,
                        thinking_mode,
                        context_profile,
                        context_limit_tokens,
                        max_steps,
                        CancellationToken::new(),
                    )
                    .await?;
                Ok(ToolOutput {
                    ok: res.ok,
                    value: serde_json::to_value(&res)?,
                })
            }
            builtin_tools::RUN_SHELL => {
                let command = args
                    .get("command")
                    .or_else(|| args.get("cmd"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let cwd = args.get("cwd").and_then(|v| v.as_str());
                let shell = args.get("shell").and_then(|v| v.as_str());
                let wait_ms = args
                    .get("wait_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(20_000)
                    .min(120_000);
                let background = args
                    .get("background")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let timeout_ms = args.get("timeout_ms").and_then(|v| v.as_u64()).or_else(|| {
                    args.get("timeout_secs")
                        .and_then(|v| v.as_u64())
                        .map(|s| s.saturating_mul(1000))
                });
                if !already_approved {
                    let decision = self
                        .permission_gate
                        .evaluate(ActionKind::RunShell, command)
                        .await?;
                    match decision {
                        PermissionDecision::Allow => {}
                        PermissionDecision::RequireApproval => {
                            return Err(CoreError::PermissionDenied("approval required".into()))
                        }
                        PermissionDecision::Deny { reason } => {
                            return Err(CoreError::PermissionDenied(reason))
                        }
                    }
                }
                if let Some(ref tm) = self.terminal_manager {
                    let idle_timeout_secs = args
                        .get("idle_timeout_secs")
                        .and_then(|v| v.as_u64())
                        .or(Some(self.config.terminal_idle_timeout_sec));
                    let wait_res = tm
                        .run_command_with_idle_timeout(
                            session_id,
                            Some(agent_id.to_string()),
                            command,
                            cwd,
                            wait_ms,
                            timeout_ms,
                            background,
                            idle_timeout_secs,
                        )
                        .await?;
                    let task = wait_res.task;
                    let output_tail = wait_res.recent_output;
                    if !matches!(task.status, fero_protocol::TerminalTaskStatus::Running)
                        && is_test_command(command)
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers
                            .entry(session_id)
                            .or_default()
                            .record_test_run(command, task.exit_code.unwrap_or(-1));
                    }
                    let is_running = task.status == fero_protocol::TerminalTaskStatus::Running;
                    let ok =
                        is_running || task.status == fero_protocol::TerminalTaskStatus::Completed;
                    Ok(ToolOutput {
                        ok,
                        value: if is_running {
                            serde_json::json!({
                                "task_id": task.task_id,
                                "status": "running",
                                "elapsed_ms": task.duration_ms,
                                "total_lines": task.line_count,
                                "idle_timed_out": wait_res.idle_timed_out,
                                "idle_warning": wait_res.warning,
                                "recent_output": output_tail,
                                "hint": "Command is still running in background. Call terminal_status(task_id, wait_ms) to monitor/wait for completion, or terminal_stop(task_id) if you detect a hang or error."
                            })
                        } else {
                            serde_json::json!({
                                "task_id": task.task_id,
                                "status": task.status.as_str(),
                                "exit_code": task.exit_code,
                                "duration_ms": task.duration_ms,
                                "total_lines": task.line_count,
                                "output_tail": output_tail,
                            })
                        },
                    })
                } else {
                    if let Some(reason) = crate::permission::check_dangerous_global_kill(command) {
                        return Err(CoreError::PermissionDenied(reason));
                    }
                    let out = crate::tools::run_shell(
                        workspace_root,
                        command,
                        cwd,
                        shell,
                        timeout_ms,
                        &self.secret_vault,
                    )
                    .await?;
                    if is_test_command(command) {
                        let code = out
                            .value
                            .get("exit_code")
                            .and_then(|v| v.as_i64())
                            .map(|c| c as i32)
                            .unwrap_or(if out.ok { 0 } else { 1 });
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers
                            .entry(session_id)
                            .or_default()
                            .record_test_run(command, code);
                    }
                    Ok(out)
                }
            }
            builtin_tools::TERMINAL_STATUS => {
                let tm = self
                    .terminal_manager
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("terminal manager not configured".into()))?;
                let task_id = args.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
                let wait_ms = args
                    .get("wait_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15_000)
                    .min(60_000);
                let tail_lines = args
                    .get("tail_lines")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(100) as usize;
                let from_line = args
                    .get("from_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let idle_timeout_secs = args
                    .get("idle_timeout_secs")
                    .and_then(|v| v.as_u64())
                    .or(Some(self.config.terminal_idle_timeout_sec));
                let wait_res = tm
                    .wait_status_with_idle_timeout(
                        task_id,
                        wait_ms,
                        from_line,
                        tail_lines,
                        idle_timeout_secs,
                    )
                    .await?;
                let task = wait_res.task;
                if !matches!(task.status, fero_protocol::TerminalTaskStatus::Running)
                    && is_test_command(&task.command)
                {
                    let mut ledgers = self.mutation_ledgers.write().await;
                    ledgers
                        .entry(session_id)
                        .or_default()
                        .record_test_run(&task.command, task.exit_code.unwrap_or(-1));
                }
                Ok(ToolOutput {
                    ok: task.status == fero_protocol::TerminalTaskStatus::Running
                        || task.status == fero_protocol::TerminalTaskStatus::Completed,
                    value: serde_json::json!({
                        "task_id": task.task_id,
                        "status": task.status.as_str(),
                        "exit_code": task.exit_code,
                        "duration_ms": task.duration_ms,
                        "total_lines": task.line_count,
                        "idle_timed_out": wait_res.idle_timed_out,
                        "idle_warning": wait_res.warning,
                        "output": wait_res.recent_output,
                    }),
                })
            }
            builtin_tools::TERMINAL_STOP => {
                let tm = self
                    .terminal_manager
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("terminal manager not configured".into()))?;
                let task_id = args.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
                let (task, output_tail) = tm.stop_task(task_id).await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({
                        "task_id": task.task_id,
                        "status": task.status.as_str(),
                        "output_tail": output_tail,
                    }),
                })
            }
            builtin_tools::TERMINAL_LIST => {
                let tm = self
                    .terminal_manager
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("terminal manager not configured".into()))?;
                let active_only = args
                    .get("active_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let tasks = tm.list_tasks(Some(session_id), active_only);
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({ "tasks": tasks }),
                })
            }
            builtin_tools::UPDATE_TASK_CHECKLIST => {
                let raw_items = args
                    .get("items")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new()));
                let items: Vec<fero_protocol::TaskChecklistItem> =
                    serde_json::from_value(raw_items).unwrap_or_default();
                {
                    let mut map = self.task_checklists.write().await;
                    map.insert(session_id, items.clone());
                }
                self.persist_session_runtime_state(session_id).await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::TaskChecklistUpdated {
                            session_id,
                            items: items.clone(),
                        },
                    )
                    .await;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({ "items": items }),
                })
            }
            builtin_tools::FINISH_TASK => {
                let summary = args
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let verified_commands: Vec<String> = args
                    .get("verified_commands")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let remaining_risks: Vec<String> = args
                    .get("remaining_risks")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();

                let checklist = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let ledger = self
                    .mutation_ledgers
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let active_bg_tasks = self
                    .terminal_manager
                    .as_ref()
                    .map(|tm| tm.list_tasks(Some(session_id), true))
                    .unwrap_or_default();

                let gate = crate::completion_guard::evaluate_verification_gate(
                    workspace_root,
                    &checklist,
                    &ledger,
                    &active_bg_tasks,
                    &verified_commands,
                );
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::VerificationGateEvaluated {
                            session_id,
                            result: gate.clone(),
                        },
                    )
                    .await;

                if gate.passed {
                    self.finish_task_approved
                        .write()
                        .await
                        .insert(session_id, true);
                    Ok(ToolOutput {
                        ok: true,
                        value: serde_json::json!({
                            "status": "APPROVED",
                            "summary": summary,
                            "verified_commands": verified_commands,
                            "remaining_risks": remaining_risks,
                            "gate": gate,
                        }),
                    })
                } else {
                    Ok(ToolOutput {
                        ok: false,
                        value: serde_json::json!({
                            "status": "REJECTED",
                            "error": gate.summary,
                            "gate": gate,
                        }),
                    })
                }
            }
            builtin_tools::CREATE_PLAN | builtin_tools::UPDATE_PLAN => {
                let mut plan: fero_protocol::PlanDocument = serde_json::from_value(args.clone())
                    .map_err(|e| {
                        CoreError::Config(format!(
                            "invalid plan payload ({e}). Example: {{\"goal\":\"Build app\",\"contract\":{{\"api_routes\":[\"GET /api/items\"],\"db_schema_notes\":[\"items(id,name)\"]}},\"tasks\":[{{\"id\":\"backend\",\"title\":\"Build API\",\"role\":\"backend\",\"owned_paths\":[\"src/server.js\"]}}]}}"
                        ))
                    })?;
                if plan.tasks.is_empty() {
                    return Err(CoreError::Config(
                        "create_plan requires a non-empty 'tasks' array. Example: {\"goal\":\"Build app\",\"contract\":{\"api_routes\":[\"GET /api/items\"]},\"tasks\":[{\"id\":\"backend\",\"title\":\"Build API\",\"role\":\"backend\",\"owned_paths\":[\"src/server.js\"]}]}"
                            .into(),
                    ));
                }
                if plan.goal.trim().is_empty() {
                    plan.goal = plan
                        .tasks
                        .first()
                        .map(|t| t.title.clone())
                        .unwrap_or_else(|| "Execute plan".into());
                }
                if plan.plan_id.trim().is_empty() {
                    plan.plan_id = format!(
                        "plan-{}",
                        Uuid::new_v4()
                            .simple()
                            .to_string()
                            .chars()
                            .take(8)
                            .collect::<String>()
                    );
                }
                if plan.updated_at.trim().is_empty() {
                    plan.updated_at = Utc::now().to_rfc3339();
                }
                let waves = crate::swarm::plan_bridge::enforce_wave_dependencies(&mut plan)?;

                {
                    let mut plans = self.active_plans.write().await;
                    plans.insert(session_id, plan.clone());
                }
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::PlanUpdated {
                            session_id,
                            plan: plan.clone(),
                        },
                    )
                    .await;

                let checklist = crate::swarm::plan_bridge::plan_to_checklist(&plan);
                {
                    let mut map = self.task_checklists.write().await;
                    map.insert(session_id, checklist.clone());
                }
                self.persist_session_runtime_state(session_id).await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::TaskChecklistUpdated {
                            session_id,
                            items: checklist.clone(),
                        },
                    )
                    .await;

                let auto_dispatch = args
                    .get("auto_dispatch")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let wave_len = crate::swarm::plan_bridge::ready_wave_tasks(&plan).len();
                let mut dispatched_wave: Option<Value> = None;
                if auto_dispatch && wave_len >= 2 {
                    if let Some(ref swarm) = self.swarm_coordinator {
                        let scfg = swarm.config();
                        if scfg.enabled && scfg.auto_activate_on_plan {
                            let res = swarm
                                .spawn_plan_waves_gated(
                                    session_id,
                                    &mut plan,
                                    scfg.auto_merge_verified,
                                    CancellationToken::new(),
                                )
                                .await?;
                            dispatched_wave = Some(serde_json::to_value(&res)?);
                        }
                    }
                }

                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({
                        "plan": plan,
                        "waves": waves,
                        "checklist_count": checklist.len(),
                        "ready_wave_tasks": wave_len,
                        "dispatched_wave": dispatched_wave,
                    }),
                })
            }
            builtin_tools::AST_MAP => {
                let path = args.get("path").and_then(|v| v.as_str());
                let max_symbols = crate::ast::parse_max_symbols(args);
                self.ast_indexer
                    .ast_map(workspace_root, path, max_symbols)
                    .await
            }
            builtin_tools::READ_SYMBOL => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let symbol = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
                let context_lines = args
                    .get("context_lines")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2) as usize;
                self.ast_indexer
                    .read_symbol(workspace_root, path, symbol, context_lines)
                    .await
            }
            builtin_tools::INVOKE_MCP_TOOL => {
                let server = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
                let tool = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                let arguments = args
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                if !already_approved {
                    let target = format!("{server}:{tool}");
                    match self
                        .permission_gate
                        .evaluate(ActionKind::McpCall, &target)
                        .await?
                    {
                        PermissionDecision::Allow => {}
                        PermissionDecision::RequireApproval => {
                            return Err(CoreError::PermissionDenied("approval required".into()))
                        }
                        PermissionDecision::Deny { reason } => {
                            return Err(CoreError::PermissionDenied(reason))
                        }
                    }
                }
                let manager = self
                    .mcp_manager
                    .as_ref()
                    .ok_or_else(|| CoreError::Mcp("MCP manager not configured".into()))?;
                let value = manager.call_tool(server, tool, arguments).await?;
                Ok(ToolOutput { ok: true, value })
            }
            builtin_tools::SPAWN_SUBAGENTS => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let tasks_val = args
                    .get("tasks")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new()));
                let mut tasks: Vec<crate::swarm::SwarmTaskSpec> =
                    serde_json::from_value(tasks_val)?;
                let is_interaction_app = self
                    .storage
                    .get_session_kind(session_id)
                    .await
                    .unwrap_or_default()
                    == fero_protocol::SessionKind::InteractionApp;
                if is_interaction_app {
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
                let auto_merge = args
                    .get("auto_merge")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let cancel = self
                    .active_cancels
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let results =
                    Box::pin(swarm.spawn_batch(session_id, tasks, auto_merge, cancel)).await?;
                Ok(ToolOutput {
                    ok: results.iter().all(|r| r.ok),
                    value: serde_json::json!({ "results": results }),
                })
            }
            builtin_tools::RESUME_SUBAGENT => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let agent_id_arg = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
                let prompt_arg = args
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Continue and complete your assigned task.");
                let cancel = self
                    .active_cancels
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let report = swarm
                    .resume_subagent(agent_id_arg, prompt_arg, cancel)
                    .await?;
                Ok(ToolOutput {
                    ok: report.status == "completed",
                    value: serde_json::to_value(report)?,
                })
            }
            builtin_tools::REASSIGN_SUBAGENT => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let agent_id_arg = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
                let provider = args.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let model = args.get("model").and_then(|v| v.as_str()).unwrap_or("");
                let think = args
                    .get("think_level")
                    .and_then(|v| v.as_str())
                    .and_then(fero_protocol::ThinkLevel::parse);
                let instruction = args
                    .get("instruction")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let cancel = self
                    .active_cancels
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let report = swarm
                    .reassign_subagent(agent_id_arg, provider, model, think, instruction, cancel)
                    .await?;
                Ok(ToolOutput {
                    ok: report.status == "completed",
                    value: serde_json::to_value(report)?,
                })
            }
            builtin_tools::STEER_SUBAGENT => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let agent_id_arg = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
                let msg = args.get("message").and_then(|v| v.as_str()).unwrap_or("");
                let delivered = swarm.steer_subagent(agent_id_arg, msg.to_string())?;
                Ok(ToolOutput {
                    ok: delivered,
                    value: serde_json::json!({ "delivered": delivered }),
                })
            }
            builtin_tools::CANCEL_SUBAGENT => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let agent_id_arg = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
                let cancelled = swarm.cancel_subagent(agent_id_arg);
                Ok(ToolOutput {
                    ok: cancelled,
                    value: serde_json::json!({ "cancelled": cancelled }),
                })
            }
            builtin_tools::SWARM_STATUS => {
                let swarm = self
                    .swarm_coordinator
                    .as_ref()
                    .ok_or_else(|| CoreError::Config("swarm coordinator not configured".into()))?;
                let active = swarm.status().await;
                let runs = swarm.list_runs(25).await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({ "active": active, "runs": runs }),
                })
            }
            builtin_tools::ASK_USER => {
                let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
                let options: Vec<String> = args
                    .get("options")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let allow_freeform = args
                    .get("allow_freeform")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);

                // Create input request and wait for user response (registers BEFORE emitting InputRequested)
                let request = InputRequest::new(
                    session_id,
                    agent_id,
                    InputKind::ClarificationQuestion {
                        prompt: prompt.to_string(),
                        options: options.clone(),
                        allow_freeform,
                    },
                );

                let response = match self.wait_for_input(request.clone(), None).await {
                    Ok(response) => response,
                    Err(error) => {
                        return Ok(ToolOutput {
                            ok: false,
                            value: serde_json::json!({ "error": error.to_string() }),
                        });
                    }
                };

                self.bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::InputResolved {
                            request_id: request.request_id,
                            session_id,
                            approved: response.approved,
                            answer: response.answer.clone(),
                            selected_option: response.selected_option.clone(),
                            cancelled: false,
                        },
                    )
                    .await?;

                // Return user's answer as tool output
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({
                        "answer": response.answer,
                        "selected_option": response.selected_option,
                        "approved": response.approved,
                    }),
                })
            }
            builtin_tools::SEARCH_CAPABILITIES => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
                let caps = self.registry.search(query, limit).await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({
                        "capabilities": caps.iter().map(|c| serde_json::json!({
                            "name": c.name,
                            "kind": c.kind.label(),
                            "source": c.source.label(),
                            "summary": c.summary,
                        })).collect::<Vec<_>>()
                    }),
                })
            }
            builtin_tools::LOAD_SKILL => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let loaded = self
                    .registry
                    .load_skill_in(Some(workspace_root), name)
                    .await?;
                if let Some(skill) = loaded {
                    // Track as loaded for this session
                    let mut loaded_map = self.loaded_skills.write().await;
                    loaded_map
                        .entry(session_id)
                        .or_default()
                        .push(name.to_string());
                    Ok(ToolOutput {
                        ok: true,
                        value: serde_json::json!({
                            "descriptor": skill.descriptor,
                            "full_content": skill.full_content,
                            "sibling_files": skill.sibling_files,
                        }),
                    })
                } else {
                    Ok(ToolOutput {
                        ok: false,
                        value: serde_json::json!({ "error": "skill not found" }),
                    })
                }
            }
            builtin_tools::INVOKE_PYTHON_TOOL => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let tool_args = args.get("args").cloned().unwrap_or(serde_json::json!({}));
                let caps = self
                    .registry
                    .list(Some(CapabilityKind::PythonTool), None)
                    .await?;
                let tool = caps
                    .iter()
                    .find(|cap| cap.name == name)
                    .ok_or_else(|| CoreError::CapabilityNotFound(name.into()))?;

                if !already_approved {
                    match self
                        .permission_gate
                        .evaluate(ActionKind::RunPythonTool, name)
                        .await?
                    {
                        PermissionDecision::Allow => {}
                        PermissionDecision::RequireApproval => {
                            return Err(CoreError::PermissionDenied("approval required".into()))
                        }
                        PermissionDecision::Deny { reason } => {
                            return Err(CoreError::PermissionDenied(reason))
                        }
                    }
                }

                let request = fero_protocol::JsonRpcRequest::new(
                    Uuid::new_v4().to_string(),
                    "execute",
                    tool_args,
                );
                let raw_entry = std::path::Path::new(&tool.entrypoint_path);
                let resolved_entry = if raw_entry.is_absolute() {
                    raw_entry.to_path_buf()
                } else {
                    workspace_root.join(raw_entry)
                };
                let result = self
                    .sandbox
                    .invoke(&resolved_entry, request, Some(&tool.id))
                    .await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::to_value(result.response.result)?,
                })
            }
            builtin_tools::BLACKBOARD_PUT => {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let value = args.get("value").cloned().unwrap_or(serde_json::json!({}));
                self.blackboard
                    .set(session_id, agent_id, key, &value)
                    .await?;
                self.bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::BlackboardUpdated {
                            session_id,
                            key: key.to_string(),
                            agent_id: agent_id.to_string(),
                        },
                    )
                    .await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({ "key": key }),
                })
            }
            builtin_tools::BLACKBOARD_GET => {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let value = self.blackboard.get(session_id, key).await?;
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({ "key": key, "value": value }),
                })
            }
            _ => {
                let scope =
                    crate::agent::ExecutionScope::main_agent(workspace_root.to_path_buf(), true);
                if let Some(mut out) = self.tool_executor.execute(&scope, tool_name, args).await? {
                    // Vision Loop: intercept `browser_screenshot` or `fi_capture_screen` base64 image so the next LLM
                    // turn sees it natively as a multimodal image attachment without bloating text context.
                    if matches!(tool_name, "browser_screenshot" | "fi_capture_screen") && out.ok {
                        if let Some(obj) = out.value.as_object_mut() {
                            if let Some(b64) = obj
                                .remove("image_base64")
                                .and_then(|v| v.as_str().map(str::to_string))
                            {
                                let mime = obj
                                    .get("mime_type")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("image/png")
                                    .to_string();
                                let mut q = self.pending_vision_images.write().await;
                                q.entry(session_id).or_default().push(
                                    crate::llm::types::LlmImageAttachment {
                                        mime_type: mime,
                                        base64_data: b64,
                                    },
                                );
                                obj.insert("vision_attached".into(), Value::Bool(true));
                            }
                        }
                    }
                    Ok(out)
                } else {
                    Err(CoreError::CapabilityNotFound(format!(
                        "unknown builtin tool: {tool_name}"
                    )))
                }
            }
        }
    }

    /// Core multi-turn ReAct agent loop:
    /// Planning -> Running -> (Tool calls / WaitingForUser -> Resumed -> Running)* -> Completed/Failed/Cancelled
    async fn run_agent_loop_with_modality(
        &self,
        session_id: Uuid,
        agent_id: &str,
        user_prompt: &str,
        cancel_token: CancellationToken,
        modality: fero_protocol::InputModality,
    ) -> Result<()> {
        // Hydrate crash-safe persisted plan, checklist, and mutation ledger if resuming a session.
        self.hydrate_session_runtime_state(session_id).await;

        // Create a shadow Time Machine checkpoint before starting this user turn (never touches .git).
        if let Some(ref cm) = self.checkpoint_manager {
            let turn_idx = cm
                .list_checkpoints(session_id)
                .map(|v| (v.len() + 1) as u32)
                .unwrap_or(1);
            let label: String = user_prompt.chars().take(72).collect();
            if let Err(err) = cm.create_checkpoint(session_id, turn_idx, label.trim()) {
                tracing::warn!(%session_id, error = %err, "failed to create shadow turn checkpoint");
            }
        }

        // Persist the user message and emit UserMessage event so session.history restores prompts cleanly.
        self.append_message(
            session_id,
            agent_id,
            "user",
            user_prompt,
            &[],
            None,
            (user_prompt.len() / 4).max(1) as u64,
        )
        .await?;
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::UserMessage {
                    agent_id: agent_id.into(),
                    content: user_prompt.into(),
                },
            )
            .await?;

        // Run on_user_prompt hooks
        let _ = self
            .hooks
            .execute(
                crate::hooks::HookPoint::OnUserPrompt,
                serde_json::json!({ "session_id": session_id, "agent_id": agent_id, "prompt": user_prompt }),
            )
            .await;

        // Stage 1: Bounded skill catalog (max 20 entries / ~1,500 chars) + total indexed count
        let capabilities = self.registry.search(user_prompt, 20).await?;
        let total_skills = self
            .storage
            .capability_count()
            .await
            .map(|c| c.skills)
            .unwrap_or(capabilities.len());
        let mut capability_summaries: Vec<String> = Vec::new();
        let mut catalog_chars = 0usize;
        for c in capabilities.iter().take(20) {
            let line = format!("- {} [{}] — {}", c.name, c.kind.label(), c.summary);
            if catalog_chars + line.len() > 1500 && !capability_summaries.is_empty() {
                break;
            }
            catalog_chars += line.len();
            capability_summaries.push(line);
        }
        if total_skills > 0 {
            capability_summaries.push(format!(
                "Total {total_skills} skills indexed across .fero/ & .agent/. Use search_capabilities(query) to find specialized skills on demand."
            ));
        }

        let mut system_prompt = build_system_prompt_with_continuation(
            &capability_summaries,
            self.config.continuation_prompt.as_deref(),
        );
        if modality == fero_protocol::InputModality::Voice {
            system_prompt.push_str(
                "\n\n[Voice Mode Active]\nKullanıcı sesli modda. Açıklamalarını kısa, doğal ve konuşma dilinde tut (2-4 cümle); uzun kodları, dosya yollarını veya JSON listelerini sesli okumak yerine araçlarla uygula ve sonucu özetle.\n",
            );
        }
        // Always-on `intent-clarifier` skill injection: understand the user deeply first,
        // then design -> plan -> execute -> spawn sub-agents when appropriate -> finish_task.
        {
            let ws_root = std::path::Path::new(&self.config.project.root);
            let loaded_intent_skill = self
                .registry
                .load_skill_in(Some(ws_root), "intent-clarifier")
                .await
                .ok()
                .flatten()
                .and_then(|s| s.full_content);
            system_prompt.push_str(&build_mandatory_intent_protocol_section(
                loaded_intent_skill.as_deref(),
            ));
        }
        // First-class `agent-brain` MCP memory protocol (when connected)
        if let Some(ref mcp) = self.mcp_manager {
            let brain = mcp.brain_status().await;
            if brain.connected {
                system_prompt.push_str(&build_brain_memory_prompt_section(&brain));
            }
        }
        // Dynamic Swarm & Multi-Agent Operating Playbook + strict opt-in multi-provider isolation.
        if let Some(ref swarm) = self.swarm_coordinator {
            let scfg = swarm.config();
            if scfg.enabled {
                let profiles = swarm.list_profiles();
                let pool = if scfg.multi_provider_routing {
                    swarm.model_pool_snapshot().await
                } else {
                    Vec::new()
                };
                system_prompt.push_str(&build_swarm_playbook_section(&scfg, &profiles, &pool));
            }
        }
        let session_kind = self
            .storage
            .get_session_kind(session_id)
            .await
            .unwrap_or_default();
        let is_interaction_app = session_kind == fero_protocol::SessionKind::InteractionApp;
        if is_interaction_app {
            if let Some(ref im) = self.interaction_manager {
                im.set_enabled(true).await;
                if im.config().default_mode == fero_protocol::InteractionMode::Off {
                    im.set_mode(fero_protocol::InteractionMode::Guide).await;
                }
            }
        }
        let tools = self.build_tool_definitions(&capabilities).await?;
        let fi_tool_count = tools.iter().filter(|t| t.name.starts_with("fi_")).count();
        if is_interaction_app && fi_tool_count == 0 {
            tracing::error!(
                session_id = %session_id,
                "InteractionApp session started with 0 fi_* tools in LlmRequest.tools!"
            );
        } else {
            tracing::info!(
                session_id = %session_id,
                is_interaction_app,
                fi_tool_count,
                total_tools = tools.len(),
                "Main agent tool definitions prepared"
            );
        }
        let interaction_active = is_interaction_app
            || self
                .interaction_manager
                .as_ref()
                .map(|im| im.config().enabled)
                .unwrap_or(self.config.interaction.enabled)
            || tools.iter().any(|t| t.name == "fi_claim_identity");
        if interaction_active {
            let mode_str = self
                .interaction_manager
                .as_ref()
                .map(|im| format!("{:?}", im.config().default_mode))
                .unwrap_or_else(|| format!("{:?}", self.config.interaction.default_mode));
            system_prompt.push_str(&format!(
                "\n\n[FeroInteraction Desktop Agent]\n\
                 You are operating as a **FeroInteraction Desktop Agent** (current mode: `{mode_str}`) with {fi_tool_count} active `fi_*` desktop tools (`fi_claim_identity`, `fi_list_windows`, `fi_inspect_ui`, `fi_capture_screen`, `fi_annotate`, `fi_clear_annotations`, `fi_click`, `fi_type`, `fi_hotkey`, `fi_scroll`).\n\
                 - First call `fi_claim_identity({{ name, short_role? }})` with a short, memorable 1-word name (e.g. `Scout`, `Builder`, `Atlas`).\n\
                 - Follow the workflow: `fi_list_windows` -> `fi_inspect_ui` -> `fi_annotate` (or `fi_click`/`fi_type` when in `Autopilot`).\n\
                 - If you spawn any sub-agents via `spawn_subagent` or `spawn_subagents`, they automatically inherit `DesktopInteraction` (`fi_*` tools); instruct each sub-agent to claim its own unique 1-word name via `fi_claim_identity`.\n\
                 - Do NOT claim you lack desktop tools; your `fi_*` tools are active in your tool list.\n"
            ));
        }

        // Transition: Planning -> Running
        self.emit_state_change(
            Some(session_id),
            agent_id,
            AgentState::Planning,
            AgentState::Running,
            None,
        )
        .await?;

        let base_turns = self.config.max_agent_turns.max(1) as usize;
        let max_nudges = self.config.max_nudges.max(1);
        let mut step: usize = 0;
        let mut total_iterations: usize = 0;
        let mut step_warning_sent = false;
        let mut consecutive_nudges_without_progress: u32 = 0;
        let mut consecutive_empty_or_eof: u32 = 0;
        let mut saw_any_tool_call_in_run = false;
        let mut last_turn_had_issue = false;
        let mut consecutive_loop_breaks: u32 = 0;
        let mut consecutive_recovery_failures: u32 = 0;
        let mut consecutive_stall_retries: u32 = 0;
        let mut force_think_off_next_turn = false;
        let mut force_tool_choice_next_turn = false;
        let mut suppress_thinking_next_turn = false;
        let mut seen_call_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut per_file_edit_failures: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        let mut per_file_read_repeats: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        let mut strategy_recovery_injected: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        {
            self.finish_task_approved
                .write()
                .await
                .insert(session_id, false);
            let started_at_ms = crate::swarm::timer::now_epoch_ms();
            self.session_timers
                .write()
                .await
                .insert(session_id, (started_at_ms, std::time::Instant::now()));
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TaskTimerUpdated {
                        session_id,
                        started_at_ms,
                        ended_at_ms: None,
                        duration_ms: None,
                        budget_secs: self.config.task_wall_timeout_secs,
                    },
                )
                .await;
        }

        let model_context_window = self.llm_router.active_context_window().await;
        let (initial_budget, _) = self.config.context.to_budget(model_context_window);
        let mut context_engine =
            crate::context::ContextEngine::new(crate::context::ContextEngineInit {
                session_id,
                fero_dir: std::path::PathBuf::from(&self.config.project.fero_dir),
                workspace_root: self.config.project.root.clone(),
                session_kind: session_kind.clone(),
                config: self.config.context.clone(),
                budget: initial_budget,
                model_context_window,
                thinking: self.config.thinking.clone(),
                custom_instructions: None,
            });
        context_engine.projector.pre_route_prompt(user_prompt);

        loop {
            if cancel_token.is_cancelled() {
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::UserCancelled,
                )
                .await?;
                return Ok(());
            }

            let has_active_plan_or_checklist = {
                let p = self.active_plans.read().await.contains_key(&session_id);
                let c = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .is_some_and(|v| !v.is_empty());
                p || c
            };
            let effective_max_steps = if has_active_plan_or_checklist {
                base_turns.max(60)
            } else {
                base_turns
            };
            let hard_iteration_cap = effective_max_steps.saturating_add(20);
            if step >= effective_max_steps || total_iterations >= hard_iteration_cap {
                let remaining_items: Vec<String> = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .map(|items| {
                        items
                            .iter()
                            .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
                            .map(|i| i.title.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::MaxStepsReached {
                        step,
                        limit: effective_max_steps,
                        remaining_items,
                    },
                )
                .await?;
                return Ok(());
            }
            if !step_warning_sent && effective_max_steps.saturating_sub(step) == 5 {
                step_warning_sent = true;
                let warn_msg = "Warning: 5 steps remaining before max_steps limit. Finalize any pending edits, run verification tests, and call `finish_task`.";
                self.append_message(
                    session_id,
                    "system",
                    "user",
                    warn_msg,
                    &[],
                    None,
                    (warn_msg.len() / 4).max(1) as u64,
                )
                .await?;
            }
            total_iterations += 1;
            let turn_idx = step;

            // Auto-compaction check before each LLM call
            let _ = self.maybe_compact(session_id).await?;

            // Load active (uncompacted) message history from SQLite and prune superseded artifacts
            let active_rows = self.storage.get_active_messages(session_id).await?;
            let mut messages: Vec<LlmMessage> = active_rows
                .into_iter()
                .map(|row| {
                    let role = row["role"].as_str().unwrap_or("user").to_string();
                    let content = row["content"].as_str().map(|s| s.to_string());
                    let tool_calls: Vec<LlmToolCall> =
                        serde_json::from_value(row["tool_calls"].clone()).unwrap_or_default();
                    let tool_call_id = row["tool_call_id"].as_str().map(|s| s.to_string());
                    LlmMessage {
                        role,
                        content,
                        tool_calls,
                        tool_call_id,
                        images: vec![],
                    }
                })
                .collect();
            let _pruned_count = crate::compaction::prune_superseded_artifacts(&mut messages);

            // Vision Loop + Rolling Vision: attach queued screenshot images and prune older frames
            // beyond `rolling_vision_max_frames` (default 1) so context never bloats with stale images.
            let queued_images = {
                let mut q = self.pending_vision_images.write().await;
                q.remove(&session_id).unwrap_or_default()
            };
            if !queued_images.is_empty() {
                let max_frames = self.config.interaction.rolling_vision_max_frames.max(1);
                prune_rolling_vision_frames(&mut messages, max_frames.saturating_sub(1));
                messages.push(LlmMessage {
                    role: "user".into(),
                    content: Some(
                        "Live screenshot attached. Inspect the rendered layout, spacing, contrast, and UI state before proceeding."
                            .into(),
                    ),
                    tool_calls: vec![],
                    tool_call_id: None,
                    images: queued_images,
                });
            }

            let mut active_cfg = self.llm_router.active_config().await;
            let active_ctx = active_cfg
                .context_window
                .unwrap_or(self.config.max_context_tokens);
            let completion_max_tokens = (active_ctx / 2).clamp(2048, 16384);
            let mut active_provider_id = active_cfg.id.clone();
            let mut active_model_id = active_cfg.model.clone();
            let mut stripped_images_this_turn = false;

            // Pre-flight vision check: if the active model does not support vision, strip images
            // cleanly before sending so text-only models never fail on `image_url`, and notify user.
            let turn_has_images = messages.iter().any(|m| !m.images.is_empty());
            if turn_has_images
                && !crate::llm::catalog::model_supports_vision(active_cfg.kind, &active_model_id)
            {
                strip_images_from_messages(
                    &mut messages,
                    "[Görsel eki çıkarıldı: seçili model görsel desteklemiyor, metin modunda devam et.]",
                );
                stripped_images_this_turn = true;
                let notice = format!(
                    "> ℹ️ **Metin moduna geçildi:** `{active_model_id}` görsel desteklemediği için ekran görüntüsü çıkarıldı ve metin modunda devam ediliyor.\n\n"
                );
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::TokenDelta {
                            agent_id: agent_id.into(),
                            delta: notice.clone(),
                        },
                    )
                    .await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: notice.trim().to_string(),
                        },
                    )
                    .await;
            }
            let meta = crate::llm::infer_model_metadata(
                active_cfg.kind,
                active_cfg.preset.as_deref(),
                &active_model_id,
            );
            let supports_thinking = active_cfg
                .supports_thinking
                .unwrap_or(meta.supports_thinking);
            let mut active_think = if !supports_thinking || force_think_off_next_turn {
                fero_protocol::ThinkLevel::Off
            } else {
                self.llm_router.think_level().await
            };
            if supports_thinking
                && !meta.supported_think_levels.is_empty()
                && !meta.supported_think_levels.contains(&active_think)
            {
                active_think = meta
                    .supported_think_levels
                    .last()
                    .copied()
                    .unwrap_or(fero_protocol::ThinkLevel::Off);
            }
            force_think_off_next_turn = false;
            let turn_start = std::time::Instant::now();
            let mut first_token_at: Option<std::time::Instant> = None;
            let mut usage_prompt_tokens: u64 = 0;
            let mut usage_completion_tokens: u64 = 0;

            let interaction_mode = self
                .interaction_manager
                .as_ref()
                .map(|im| im.config().default_mode);
            let (projected_tools, est_active_tokens, hard_reset_info) =
                context_engine.prepare_request(tools.clone(), &mut messages, interaction_mode);
            if let Some((before_tokens, after_tokens)) = hard_reset_info {
                let _ = self
                    .bus
                    .broadcast_live(
                        Some(session_id),
                        DaemonEvent::ContextHardReset {
                            agent_id: agent_id.into(),
                            before_tokens,
                            after_tokens,
                        },
                    )
                    .await;
            }

            let turn_tool_choice_required =
                force_tool_choice_next_turn && !projected_tools.is_empty();
            let turn_suppress_thinking = suppress_thinking_next_turn;
            force_tool_choice_next_turn = false;
            suppress_thinking_next_turn = false;

            let mut tried_models: Vec<(String, String)> =
                vec![(active_provider_id.clone(), active_model_id.clone())];

            let mut stream = {
                let mut stream_attempt: u32 = 0;
                loop {
                    let req_try = LlmRequest {
                        model: active_model_id.clone(),
                        system: Some(context_engine.immutable_prefix.clone()),
                        messages: messages.clone(),
                        tools: projected_tools.clone(),
                        temperature: 0.2,
                        max_tokens: completion_max_tokens,
                        stream: true,
                        think_level: active_think,
                        max_thinking_tokens: Some(
                            context_engine
                                .thinking
                                .effective_max_thinking_tokens(active_think),
                        ),
                        tool_choice_required: turn_tool_choice_required,
                        suppress_thinking: turn_suppress_thinking,
                    };
                    let res = tokio::select! {
                        _ = cancel_token.cancelled() => {
                            self.emit_loop_exit(
                                session_id,
                                agent_id,
                                fero_protocol::LoopExitReason::UserCancelled,
                            )
                            .await?;
                            return Ok(());
                        }
                        res = self.llm_router.complete_stream(req_try) => res,
                    };
                    match res {
                        Ok(s) => break s,
                        Err(err) => {
                            stream_attempt += 1;
                            let err_str = err.to_string();
                            let _ = self
                                .bus
                                .emit(
                                    Some(session_id),
                                    DaemonEvent::LogEntry {
                                        level: "warn".into(),
                                        message: format!(
                                            "LLM stream connect error (attempt {stream_attempt}/3): {err_str}"
                                        ),
                                    },
                                )
                                .await;

                            let has_images_now = messages.iter().any(|m| !m.images.is_empty());
                            let err_lc = err_str.to_ascii_lowercase();
                            let looks_like_vision_or_safety_err = err_lc
                                .contains("safety screening")
                                || err_lc.contains("image")
                                || err_lc.contains("vision")
                                || err_lc.contains("multimodal")
                                || err_lc.contains("503");

                            // 1) Try switching to a fallback model (explicit fallback or another enabled model)
                            let mut recovered = false;
                            if stream_attempt >= 1 && !cancel_token.is_cancelled() {
                                if let Some((fb_prov, fb_model)) = self
                                    .llm_router
                                    .pick_fallback_candidate(
                                        &active_provider_id,
                                        &active_model_id,
                                        has_images_now && looks_like_vision_or_safety_err,
                                    )
                                    .await
                                {
                                    if !tried_models
                                        .iter()
                                        .any(|(p, m)| p == &fb_prov && m == &fb_model)
                                    {
                                        if let Ok((new_p, new_m)) = self
                                            .llm_router
                                            .set_active_model(&fb_prov, Some(fb_model.clone()))
                                            .await
                                        {
                                            let prev_model = active_model_id.clone();
                                            active_cfg = self.llm_router.active_config().await;
                                            active_provider_id = new_p.clone();
                                            active_model_id = new_m.clone();
                                            tried_models.push((new_p.clone(), new_m.clone()));

                                            let mut text_mode_suffix = "";
                                            if has_images_now
                                                && !crate::llm::catalog::model_supports_vision(
                                                    active_cfg.kind,
                                                    &active_model_id,
                                                )
                                            {
                                                strip_images_from_messages(
                                                    &mut messages,
                                                    "[Görsel eki çıkarıldı: fallback model görsel desteklemiyor, metin modunda devam et.]",
                                                );
                                                stripped_images_this_turn = true;
                                                text_mode_suffix = " (Görsel desteği olmadığı için metin modunda devam ediliyor.)";
                                            }

                                            let _ = self
                                                .bus
                                                .emit(
                                                    Some(session_id),
                                                    DaemonEvent::ModelChanged {
                                                        provider: new_p.clone(),
                                                        model: new_m.clone(),
                                                        think_level: active_think,
                                                    },
                                                )
                                                .await;
                                            let notice = format!(
                                                "\n> ⚠️ **Model geçişi:** `{prev_model}` geçici olarak yanıt veremedi; otomatik olarak `{new_p}/{new_m}` modeline geçildi.{text_mode_suffix}\n\n"
                                            );
                                            let _ = self
                                                .bus
                                                .emit(
                                                    Some(session_id),
                                                    DaemonEvent::TokenDelta {
                                                        agent_id: agent_id.into(),
                                                        delta: notice.clone(),
                                                    },
                                                )
                                                .await;
                                            let _ = self
                                                .bus
                                                .emit(
                                                    Some(session_id),
                                                    DaemonEvent::LogEntry {
                                                        level: "warn".into(),
                                                        message: notice.trim().to_string(),
                                                    },
                                                )
                                                .await;
                                            recovered = true;
                                        }
                                    }
                                }
                            }

                            // 2) If still failing with images attached, strip images and retry in text-only mode
                            if !recovered
                                && has_images_now
                                && !stripped_images_this_turn
                                && !cancel_token.is_cancelled()
                            {
                                strip_images_from_messages(
                                    &mut messages,
                                    "[Ekran görüntüsü görsel servisi/model hatası nedeniyle çıkarıldı; metin ve DOM snapshot ile devam et.]",
                                );
                                stripped_images_this_turn = true;
                                let notice = "\n> ⚠️ **Metin moduna geçildi:** Görsel işleme/güvenlik servisi geçici olarak yanıt vermediği için ekran görüntüsü çıkarıldı ve metin modunda devam ediliyor.\n\n";
                                let _ = self
                                    .bus
                                    .emit(
                                        Some(session_id),
                                        DaemonEvent::TokenDelta {
                                            agent_id: agent_id.into(),
                                            delta: notice.into(),
                                        },
                                    )
                                    .await;
                                let _ = self
                                    .bus
                                    .emit(
                                        Some(session_id),
                                        DaemonEvent::LogEntry {
                                            level: "warn".into(),
                                            message: notice.trim().to_string(),
                                        },
                                    )
                                    .await;
                                recovered = true;
                            }

                            if (recovered || stream_attempt < 3) && !cancel_token.is_cancelled() {
                                let backoff = if recovered {
                                    std::time::Duration::from_millis(200)
                                } else {
                                    std::time::Duration::from_secs(
                                        1u64 << (stream_attempt.saturating_sub(1)).min(2),
                                    )
                                };
                                tokio::select! {
                                    _ = cancel_token.cancelled() => {
                                        self.emit_loop_exit(
                                            session_id,
                                            agent_id,
                                            fero_protocol::LoopExitReason::UserCancelled,
                                        )
                                        .await?;
                                        return Ok(());
                                    }
                                    _ = tokio::time::sleep(backoff) => {}
                                }
                                continue;
                            }
                            self.emit_loop_exit(
                                session_id,
                                agent_id,
                                fero_protocol::LoopExitReason::StreamError { message: err_str },
                            )
                            .await?;
                            return Ok(());
                        }
                    }
                }
            };
            let mut tool_calls: Vec<LlmToolCall> = Vec::new();
            let mut accumulated_text = String::new();
            let mut accumulated_reasoning = String::new();
            let mut finish_reason: Option<String> = None;
            let mut saw_stream_error: Option<String> = None;
            let mut loop_detector = crate::llm::RepetitionLoopDetector::new()
                .with_max_reasoning_tokens(self.config.max_reasoning_tokens);
            let mut think_loop_reason: Option<(String, String)> = None;
            let mut stream_stalled_reason: Option<(u64, bool)> = None;
            let mut speech_handle = if let Some(ref vm) = self.voice_manager {
                vm.start_speech_session(session_id, Uuid::new_v4().to_string())
                    .await
            } else {
                None
            };
            let base_stall_secs = self.config.stream_stall_timeout_sec.max(5);
            let tool_call_stall_secs = self
                .config
                .tool_call_stall_timeout_secs
                .max(base_stall_secs);
            let mut last_delta_emit = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(120))
                .unwrap_or_else(std::time::Instant::now);
            let mut pending_arg_deltas: std::collections::HashMap<usize, String> =
                std::collections::HashMap::new();
            let mut last_disk_checkpoint = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_millis(600))
                .unwrap_or_else(std::time::Instant::now);
            let mut stream_snapshots: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();

            loop {
                let next_chunk = tokio::select! {
                    _ = cancel_token.cancelled() => {
                        if !accumulated_text.is_empty() {
                            let dur_ms = turn_start.elapsed().as_millis() as u64;
                            let est_comp = (accumulated_text.len() / 4).max(1) as u64;
                            let total_tok = usage_prompt_tokens.saturating_add(est_comp);
                            let meta_str = serde_json::json!({
                                "provider": active_provider_id,
                                "model": active_model_id,
                                "duration_ms": dur_ms,
                                "prompt_tokens": usage_prompt_tokens,
                                "completion_tokens": est_comp,
                                "total_tokens": total_tok,
                            })
                            .to_string();
                            let _ = self
                                .append_message_with_metadata(
                                    session_id,
                                    agent_id,
                                    "assistant",
                                    &accumulated_text,
                                    &[],
                                    None,
                                    est_comp,
                                    &meta_str,
                                )
                                .await;
                            let _ = self
                                .bus
                                .emit(
                                    Some(session_id),
                                    DaemonEvent::MessageCompleted {
                                        agent_id: agent_id.into(),
                                        message: accumulated_text,
                                        finish_reason: Some("cancelled".into()),
                                        provider: Some(active_provider_id),
                                        model: Some(active_model_id),
                                        duration_ms: Some(dur_ms),
                                        prompt_tokens: Some(usage_prompt_tokens),
                                        completion_tokens: Some(est_comp),
                                        total_tokens: Some(total_tok),
                                    },
                                )
                                .await;
                        }
                        self.emit_state_change(
                            Some(session_id),
                            agent_id,
                            AgentState::Running,
                            AgentState::Cancelled,
                            Some("cancelled by user".into()),
                        )
                        .await?;
                        return Ok(());
                    }
                    item = tokio::time::timeout(
                        std::time::Duration::from_secs(if !tool_calls.is_empty() || first_token_at.is_none() {
                            tool_call_stall_secs
                        } else {
                            base_stall_secs
                        }),
                        stream.next(),
                    ) => {
                        match item {
                            Ok(opt) => opt,
                            Err(_) => {
                                let waited = if !tool_calls.is_empty() || first_token_at.is_none() {
                                    tool_call_stall_secs
                                } else {
                                    base_stall_secs
                                };
                                stream_stalled_reason = Some((waited, !tool_calls.is_empty()));
                                break;
                            }
                        }
                    }
                };

                let Some(chunk) = next_chunk else {
                    break;
                };

                let chunk_val = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        saw_stream_error = Some(e.to_string());
                        break;
                    }
                };
                match chunk_val {
                    LlmChunk::TextDelta { text } => {
                        if first_token_at.is_none() {
                            first_token_at = Some(std::time::Instant::now());
                        }
                        if let Some(reason) = loop_detector.push(&text) {
                            think_loop_reason = Some(("text".to_string(), reason));
                            break;
                        }
                        accumulated_text.push_str(&text);
                        if let Some(ref mut sh) = speech_handle {
                            sh.push_delta(&text).await;
                        }
                        self.bus
                            .emit(
                                Some(session_id),
                                DaemonEvent::TokenDelta {
                                    agent_id: agent_id.into(),
                                    delta: text,
                                },
                            )
                            .await?;
                    }
                    LlmChunk::ReasoningDelta { text } => {
                        if first_token_at.is_none() {
                            first_token_at = Some(std::time::Instant::now());
                        }
                        if let Some(trigger) = loop_detector.observe_reasoning(&text) {
                            let reason = match trigger {
                                crate::llm::stream_normalizer::LoopBreakerTrigger::RepetitionLoop(r) => r,
                                crate::llm::stream_normalizer::LoopBreakerTrigger::ReasoningBudgetExceeded => {
                                    format!(
                                        "Reasoning token budget exceeded ({} tokens)",
                                        self.config.max_reasoning_tokens
                                    )
                                }
                            };
                            think_loop_reason = Some(("reasoning".to_string(), reason));
                            break;
                        }
                        accumulated_reasoning.push_str(&text);
                        self.bus
                            .emit(
                                Some(session_id),
                                DaemonEvent::ReasoningDelta {
                                    agent_id: agent_id.into(),
                                    delta: text,
                                },
                            )
                            .await?;
                    }
                    LlmChunk::ToolCallDelta {
                        index,
                        name,
                        arguments,
                    } => {
                        if first_token_at.is_none() {
                            first_token_at = Some(std::time::Instant::now());
                        }
                        // Guard against malformed huge indices causing OOM
                        let idx = (index as usize).min(64);
                        if tool_calls.len() <= idx {
                            tool_calls.resize(
                                idx + 1,
                                LlmToolCall {
                                    id: format!("call_{idx}"),
                                    name: String::new(),
                                    arguments: String::new(),
                                },
                            );
                        }
                        if !name.is_empty() {
                            tool_calls[idx].name = name;
                        }
                        tool_calls[idx].arguments.push_str(&arguments);

                        let tc_name = tool_calls[idx].name.clone();
                        if !arguments.is_empty()
                            && matches!(
                                tc_name.as_str(),
                                builtin_tools::WRITE_FILE
                                    | builtin_tools::APPEND_FILE
                                    | builtin_tools::EDIT_FILE
                            )
                        {
                            pending_arg_deltas
                                .entry(idx)
                                .or_default()
                                .push_str(&arguments);
                            if last_delta_emit.elapsed() >= std::time::Duration::from_millis(65) {
                                if let Some(buf) = pending_arg_deltas.remove(&idx) {
                                    self.bus
                                        .broadcast_live(
                                            Some(session_id),
                                            DaemonEvent::ToolCallArgsDelta {
                                                session_id,
                                                tool_call_id: tool_calls[idx].id.clone(),
                                                tool_name: tc_name.clone(),
                                                arguments_delta: buf,
                                            },
                                        )
                                        .await;
                                    last_delta_emit = std::time::Instant::now();
                                }
                            }
                            // Live disk checkpointing for `write_file` (with one-time rollback snapshot)
                            if tc_name == builtin_tools::WRITE_FILE
                                && last_disk_checkpoint.elapsed()
                                    >= std::time::Duration::from_millis(500)
                            {
                                if let (Some(p), Some(partial_content)) = (
                                    crate::tools::extract_partial_json_string_field(
                                        &tool_calls[idx].arguments,
                                        "path",
                                    ),
                                    crate::tools::extract_partial_json_string_field(
                                        &tool_calls[idx].arguments,
                                        "content",
                                    ),
                                ) {
                                    let p_trimmed = p.trim();
                                    if !p_trimmed.is_empty()
                                        && !partial_content.is_empty()
                                        && matches!(
                                            self.permission_gate
                                                .evaluate(ActionKind::WriteFileWorkspace, p_trimmed)
                                                .await,
                                            Ok(PermissionDecision::Allow)
                                        )
                                    {
                                        if !stream_snapshots.contains_key(p_trimmed) {
                                            if let Ok(snap_id) = self
                                                .snapshot_file_before_mutation(
                                                    session_id,
                                                    p_trimmed,
                                                    "pre-stream-write_file",
                                                )
                                                .await
                                            {
                                                stream_snapshots
                                                    .insert(p_trimmed.to_string(), snap_id);
                                            }
                                        }
                                        let ws = std::path::Path::new(&self.config.project.root);
                                        let _ = crate::tools::write_file(
                                            ws,
                                            p_trimmed,
                                            &partial_content,
                                        );
                                        last_disk_checkpoint = std::time::Instant::now();
                                    }
                                }
                            }
                        }
                    }
                    LlmChunk::ToolCallComplete {
                        id,
                        name,
                        arguments,
                    } => {
                        // Flush any buffered arg deltas before completing
                        for (idx, buf) in pending_arg_deltas.drain() {
                            if let Some(tc) = tool_calls.get(idx) {
                                if !buf.is_empty() {
                                    self.bus
                                        .broadcast_live(
                                            Some(session_id),
                                            DaemonEvent::ToolCallArgsDelta {
                                                session_id,
                                                tool_call_id: tc.id.clone(),
                                                tool_name: tc.name.clone(),
                                                arguments_delta: buf,
                                            },
                                        )
                                        .await;
                                }
                            }
                        }
                        if let Some(existing) = tool_calls
                            .iter_mut()
                            .find(|tc| (!id.is_empty() && tc.id == id) || tc.name == name)
                        {
                            if !id.is_empty() {
                                existing.id = id;
                            }
                            existing.name = name;
                            existing.arguments = arguments;
                        } else {
                            tool_calls.push(LlmToolCall {
                                id: if id.is_empty() {
                                    format!("call_{}", tool_calls.len())
                                } else {
                                    id
                                },
                                name,
                                arguments,
                            });
                        }
                    }
                    LlmChunk::Done { finish_reason: fr } => {
                        finish_reason = Some(fr);
                        break;
                    }
                    LlmChunk::Usage {
                        prompt_tokens,
                        completion_tokens,
                        ..
                    } => {
                        if prompt_tokens > 0 {
                            usage_prompt_tokens = prompt_tokens as u64;
                        }
                        if completion_tokens > 0 {
                            usage_completion_tokens = completion_tokens as u64;
                        }
                    }
                }
            }

            // Emit live turn telemetry (TTFT, duration, tok/s) and write structured JSONL log
            let duration_ms = turn_start.elapsed().as_millis() as u64;
            let ttft_ms = first_token_at
                .map(|t| t.saturating_duration_since(turn_start).as_millis() as u64)
                .unwrap_or(duration_ms);
            let tool_arg_bytes: usize = tool_calls.iter().map(|tc| tc.arguments.len()).sum();
            let stream_char_count = accumulated_text
                .len()
                .saturating_add(accumulated_reasoning.len())
                .saturating_add(tool_arg_bytes);
            let effective_completion_tokens = if usage_completion_tokens > 0 {
                usage_completion_tokens
            } else if stream_char_count > 0 {
                (stream_char_count / 4).max(1) as u64
            } else {
                0
            };
            let gen_secs = (duration_ms.saturating_sub(ttft_ms).max(1)) as f64 / 1000.0;
            let tokens_per_sec = effective_completion_tokens as f64 / gen_secs;
            self.bus
                .broadcast_live(
                    Some(session_id),
                    DaemonEvent::TurnTelemetry {
                        agent_id: agent_id.into(),
                        provider: active_provider_id.clone(),
                        model: active_model_id.clone(),
                        ttft_ms,
                        duration_ms,
                        prompt_tokens: usage_prompt_tokens,
                        completion_tokens: effective_completion_tokens,
                        tokens_per_sec,
                    },
                )
                .await;
            context_engine.tracker.record_api_usage(
                est_active_tokens,
                (usage_prompt_tokens > 0).then_some(usage_prompt_tokens),
                (effective_completion_tokens > 0).then_some(effective_completion_tokens),
                None,
            );
            self.bus
                .broadcast_live(
                    Some(session_id),
                    DaemonEvent::ContextTelemetryUpdated {
                        agent_id: agent_id.into(),
                        telemetry: context_engine.telemetry(),
                    },
                )
                .await;
            crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                level: "info".into(),
                target: "llm::turn".into(),
                message: format!(
                    "turn completed ({active_provider_id}/{active_model_id}): ttft={ttft_ms}ms duration={duration_ms}ms tok/s={tokens_per_sec:.1}"
                ),
                session_id: Some(session_id.to_string()),
                turn_id: None,
                request_id: None,
                provider: Some(active_provider_id.clone()),
                model: Some(active_model_id.clone()),
                duration_ms: Some(duration_ms),
                extra: Some(serde_json::json!({
                    "ttft_ms": ttft_ms,
                    "prompt_tokens": usage_prompt_tokens,
                    "completion_tokens": effective_completion_tokens,
                    "tokens_per_sec": tokens_per_sec,
                    "finish_reason": finish_reason,
                })),
            });

            if let Some(sh) = speech_handle.take() {
                sh.finish().await;
            }

            // Separate StreamStallTimeout handling: retry cleanly up to 2 times (with compact/2-part
            // write hint if a tool call was active) before falling back or exiting with StreamStallTimeout.
            if let Some((timeout_secs, had_active_tool_call)) = stream_stalled_reason {
                tool_calls.clear();
                pending_arg_deltas.clear();
                consecutive_stall_retries = consecutive_stall_retries.saturating_add(1);
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: format!(
                                "Stream stalled after {timeout_secs}s (attempt {consecutive_stall_retries}/2, active_tool={had_active_tool_call})"
                            ),
                        },
                    )
                    .await;
                if consecutive_stall_retries <= 2 {
                    force_tool_choice_next_turn = true;
                    let hint = if had_active_tool_call {
                        "Önceki dosya yazma/araç akışı zaman aşımına uğradı. Dosyayı daha kompakt yaz veya 2 parça halinde (`write_file` + `append_file`) oluştur ve hemen devam et."
                    } else {
                        "Önceki akış zaman aşımına uğradı. Uzun düşünme yapmadan hemen sıradaki tek bir somut aracı çağır."
                    };
                    self.append_message(
                        session_id,
                        "system",
                        "user",
                        hint,
                        &[],
                        None,
                        (hint.len() / 4).max(1) as u64,
                    )
                    .await?;
                    continue;
                }
                if let Some(ref fb) = active_cfg.fallback {
                    if self.llm_router.set_active_model(fb, None).await.is_ok() {
                        consecutive_stall_retries = 0;
                        force_tool_choice_next_turn = true;
                        continue;
                    }
                }
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::StreamStallTimeout {
                        timeout_secs,
                        had_active_tool_call,
                    },
                )
                .await?;
                return Ok(());
            } else {
                consecutive_stall_retries = 0;
            }

            // Soft-Cut Thinking Interrupter: cut ONLY the looping stream, keep the first ~400 chars
            // of clean reasoning before the loop, discard the repeating tail, do NOT count as
            // EmptyResponse, and immediately launch an Action-Force Soft-Cut Recovery Turn
            // (`tool_choice: "required"` + optional thinking suppression).
            if let Some((stream_kind, loop_reason)) = think_loop_reason {
                tool_calls.clear();
                pending_arg_deltas.clear();
                consecutive_loop_breaks = consecutive_loop_breaks.saturating_add(1);
                consecutive_recovery_failures = consecutive_recovery_failures.saturating_add(1);
                let mut switched_to_provider: Option<String> = None;
                let mut switched_to_model: Option<String> = None;
                if consecutive_recovery_failures >= 3 {
                    if let Some(ref fb) = active_cfg.fallback {
                        if let Ok((new_p, new_m)) = self.llm_router.set_active_model(fb, None).await
                        {
                            switched_to_provider = Some(new_p);
                            switched_to_model = Some(new_m);
                            consecutive_recovery_failures = 0;
                        }
                    }
                }
                crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                    timestamp: Utc::now().to_rfc3339(),
                    level: "warn".into(),
                    target: "llm::think_loop_aborted".into(),
                    message: format!(
                        "Soft-cut streaming repetition/budget ({stream_kind}): {loop_reason}"
                    ),
                    session_id: Some(session_id.to_string()),
                    turn_id: None,
                    request_id: None,
                    provider: Some(active_provider_id.clone()),
                    model: Some(active_model_id.clone()),
                    duration_ms: Some(turn_start.elapsed().as_millis() as u64),
                    extra: None,
                });
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LoopBreakerTriggered {
                            session_id,
                            turn: turn_idx,
                            stream_kind,
                            reason: loop_reason.clone(),
                            attempt: consecutive_loop_breaks,
                            switched_to_provider: switched_to_provider.clone(),
                            switched_to_model: switched_to_model.clone(),
                        },
                    )
                    .await;
                if consecutive_recovery_failures < 3 || switched_to_provider.is_some() {
                    force_think_off_next_turn = true;
                    force_tool_choice_next_turn = true;
                    suppress_thinking_next_turn = self.config.suppress_thinking_on_recovery;
                    let clean_head: String =
                        accumulated_reasoning.trim().chars().take(400).collect();
                    let recovery_prompt = if clean_head.is_empty() {
                        "Düşünme aşaması döngü/uzama nedeniyle kesildi. Uzun açıklama yazma ve tekrar düşünme döngüsüne girme; hemen sıradaki tek bir somut aracı çağır.".to_string()
                    } else {
                        format!(
                            "[Kesilen Düşünme Özeti]: {clean_head}\n\nDüşünme aşaması döngü/uzama nedeniyle kesildi. Uzun açıklama yazma ve tekrar düşünme döngüsüne girme; hemen sıradaki tek bir somut aracı çağır."
                        )
                    };
                    self.append_message(
                        session_id,
                        "system",
                        "user",
                        &recovery_prompt,
                        &[],
                        None,
                        (recovery_prompt.len() / 4).max(1) as u64,
                    )
                    .await?;
                    continue;
                }
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::SoftCutExhausted {
                        attempts: consecutive_recovery_failures,
                    },
                )
                .await?;
                return Ok(());
            } else {
                consecutive_loop_breaks = 0;
            }

            // Guarantee every tool_call_id is globally unique within the session (fixes NIM/local duplicate IDs)
            normalize_turn_tool_call_ids(&mut tool_calls, &mut seen_call_ids);

            let total_tokens_used = usage_prompt_tokens.saturating_add(effective_completion_tokens);
            let msg_metadata_json = serde_json::json!({
                "provider": active_provider_id,
                "model": active_model_id,
                "duration_ms": duration_ms,
                "prompt_tokens": usage_prompt_tokens,
                "completion_tokens": effective_completion_tokens,
                "total_tokens": total_tokens_used,
            })
            .to_string();

            // Persist assistant turn to SQLite (sanitize invalid JSON tool arguments so history stays valid)
            if !accumulated_text.is_empty() || !tool_calls.is_empty() {
                let sanitized_calls: Vec<LlmToolCall> = tool_calls
                    .iter()
                    .map(|tc| {
                        let valid_args = if serde_json::from_str::<Value>(&tc.arguments).is_ok() {
                            tc.arguments.clone()
                        } else {
                            "{}".to_string()
                        };
                        LlmToolCall {
                            id: tc.id.clone(),
                            name: tc.name.clone(),
                            arguments: valid_args,
                        }
                    })
                    .collect();
                self.append_message_with_metadata(
                    session_id,
                    agent_id,
                    "assistant",
                    &accumulated_text,
                    &sanitized_calls,
                    None,
                    effective_completion_tokens,
                    &msg_metadata_json,
                )
                .await?;
            }

            // If no tool calls, run the Autonomous Completion Guard before exiting to Completed
            if tool_calls.is_empty() {
                let checklist = self
                    .task_checklists
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let active_plan = self.active_plans.read().await.get(&session_id).cloned();
                let ledger = self
                    .mutation_ledgers
                    .read()
                    .await
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_default();
                let finish_approved = self
                    .finish_task_approved
                    .read()
                    .await
                    .get(&session_id)
                    .copied()
                    .unwrap_or(false);
                let running_terminals = self
                    .terminal_manager
                    .as_ref()
                    .map(|tm| tm.running_count(session_id))
                    .unwrap_or(0);

                let mut continue_reason = should_auto_continue(
                    &accumulated_text,
                    &checklist,
                    running_terminals,
                    last_turn_had_issue,
                );
                if continue_reason.is_none() && finish_reason.as_deref() == Some("length") {
                    continue_reason = Some(
                        "response stopped due to max output token limit (`finish_reason: length`)"
                            .into(),
                    );
                }
                if continue_reason.is_none()
                    && !finish_approved
                    && (active_plan.is_some()
                        || !checklist.is_empty()
                        || ledger.mutated_files().len() >= 2)
                {
                    continue_reason = Some(
                        "task has active plan, checklist, or multi-file mutations and requires calling `finish_task` to pass verification before exiting"
                            .into(),
                    );
                }
                if continue_reason.is_none() {
                    if let Some(phrase) =
                        crate::completion_guard::detect_incomplete_intent(&accumulated_text)
                    {
                        continue_reason = Some(format!(
                            "response ended with mid-work intent phrase ('{phrase}') without calling a tool"
                        ));
                    }
                }

                if !cancel_token.is_cancelled() {
                    let has_open_checklist = checklist
                        .iter()
                        .any(|i| matches!(i.status.as_str(), "pending" | "in_progress"));
                    let is_true_empty_or_error = saw_stream_error.is_some()
                        || (accumulated_text.trim().is_empty()
                            && (saw_any_tool_call_in_run
                                || !accumulated_reasoning.trim().is_empty()
                                || active_plan.is_some()
                                || !checklist.is_empty()));

                    if is_true_empty_or_error {
                        consecutive_empty_or_eof += 1;
                        if consecutive_empty_or_eof >= 2 {
                            if let Some(ref fb) = active_cfg.fallback {
                                if self.llm_router.set_active_model(fb, None).await.is_ok() {
                                    consecutive_empty_or_eof = 0;
                                    force_tool_choice_next_turn = true;
                                    let fb_msg = "Previous model returned consecutive empty/broken responses; switched to fallback model. Continue the task by calling the next required tool.";
                                    self.append_message(
                                        session_id,
                                        "system",
                                        "user",
                                        fb_msg,
                                        &[],
                                        None,
                                        (fb_msg.len() / 4).max(1) as u64,
                                    )
                                    .await?;
                                    step += 1;
                                    continue;
                                }
                            }
                            if consecutive_empty_or_eof >= 3 {
                                let exit_reason = if let Some(err) = saw_stream_error {
                                    fero_protocol::LoopExitReason::StreamError { message: err }
                                } else {
                                    fero_protocol::LoopExitReason::EmptyResponseExhausted
                                };
                                self.emit_loop_exit(session_id, agent_id, exit_reason)
                                    .await?;
                                return Ok(());
                            }
                        }
                        if consecutive_nudges_without_progress < max_nudges {
                            consecutive_nudges_without_progress += 1;
                            force_tool_choice_next_turn = true;
                            suppress_thinking_next_turn = self.config.suppress_thinking_on_recovery;
                            let reason = if let Some(ref err) = saw_stream_error {
                                format!("stream ended with error: {err}")
                            } else {
                                "model returned empty response without calling a tool".to_string()
                            };
                            let _ = self
                                .bus
                                .emit(
                                    Some(session_id),
                                    DaemonEvent::CompletionNudge {
                                        session_id,
                                        nudge_count: consecutive_nudges_without_progress,
                                        max_nudges,
                                        reason: reason.clone(),
                                    },
                                )
                                .await;
                            let nudge = if has_open_checklist || active_plan.is_some() {
                                "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                            } else {
                                "Son yanıtın boş kaldı. Hemen sıradaki somut aracı çağır veya doğrulamayı tamamla.".to_string()
                            };
                            self.append_message(
                                session_id,
                                "system",
                                "user",
                                &nudge,
                                &[],
                                None,
                                (nudge.len() / 4).max(1) as u64,
                            )
                            .await?;
                            step += 1;
                            continue;
                        }
                        let exit_reason = if let Some(err) = saw_stream_error {
                            fero_protocol::LoopExitReason::StreamError { message: err }
                        } else {
                            fero_protocol::LoopExitReason::EmptyResponseExhausted
                        };
                        self.emit_loop_exit(session_id, agent_id, exit_reason)
                            .await?;
                        return Ok(());
                    }

                    // Non-empty text response: reset empty counter (NarrationWithoutTool is NOT EmptyResponse!)
                    consecutive_empty_or_eof = 0;

                    if let Some(reason) = continue_reason {
                        if consecutive_nudges_without_progress < max_nudges {
                            consecutive_nudges_without_progress += 1;
                            consecutive_recovery_failures =
                                consecutive_recovery_failures.saturating_add(1);
                            force_tool_choice_next_turn = true;
                            suppress_thinking_next_turn = self.config.suppress_thinking_on_recovery;
                            let _ = self
                                .bus
                                .emit(
                                    Some(session_id),
                                    DaemonEvent::CompletionNudge {
                                        session_id,
                                        nudge_count: consecutive_nudges_without_progress,
                                        max_nudges,
                                        reason: format!("NarrationWithoutTool: {reason}"),
                                    },
                                )
                                .await;
                            crate::telemetry::emit_global(crate::telemetry::StructuredLogRecord {
                                timestamp: Utc::now().to_rfc3339(),
                                level: "info".into(),
                                target: "agent::auto_continue".into(),
                                message: format!(
                                    "Action-Force NarrationWithoutTool recovery ({consecutive_nudges_without_progress}/{max_nudges}): {reason}"
                                ),
                                session_id: Some(session_id.to_string()),
                                turn_id: None,
                                request_id: None,
                                provider: None,
                                model: None,
                                duration_ms: None,
                                extra: Some(serde_json::json!({ "reason": reason })),
                            });
                            // NEVER mention `finish_task` while checklist items or work remain incomplete!
                            let nudge = if has_open_checklist || running_terminals > 0 {
                                "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                            } else if !finish_approved
                                && (active_plan.is_some()
                                    || !checklist.is_empty()
                                    || ledger.mutated_files().len() >= 2)
                            {
                                "Tüm maddeler tamamlandıysa testlerin geçtiğini doğrula ve `finish_task` aracını çağır; hâlâ eksik iş varsa doğrudan sonraki dosya/komut aracını çağır.".to_string()
                            } else {
                                "Açıklama/niyet metni yazma. Doğrudan bir sonraki dosya yazma, düzenleme veya komut aracını çağır.".to_string()
                            };
                            self.append_message(
                                session_id,
                                "system",
                                "user",
                                &nudge,
                                &[],
                                None,
                                (nudge.len() / 4).max(1) as u64,
                            )
                            .await?;
                            last_turn_had_issue = false;
                            step += 1;
                            continue;
                        }
                        let pending_items: Vec<String> = checklist
                            .iter()
                            .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
                            .map(|i| i.title.clone())
                            .collect();
                        self.emit_loop_exit(
                            session_id,
                            agent_id,
                            fero_protocol::LoopExitReason::MaxNudgesReached {
                                nudges: consecutive_nudges_without_progress,
                                pending_items,
                            },
                        )
                        .await?;
                        return Ok(());
                    }
                }

                if accumulated_text.trim().is_empty() {
                    self.emit_loop_exit(
                        session_id,
                        agent_id,
                        fero_protocol::LoopExitReason::EmptyResponseExhausted,
                    )
                    .await?;
                    return Ok(());
                }

                self.bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::MessageCompleted {
                            agent_id: agent_id.into(),
                            message: accumulated_text,
                            finish_reason,
                            provider: Some(active_provider_id),
                            model: Some(active_model_id),
                            duration_ms: Some(duration_ms),
                            prompt_tokens: Some(usage_prompt_tokens),
                            completion_tokens: Some(effective_completion_tokens),
                            total_tokens: Some(total_tokens_used),
                        },
                    )
                    .await?;

                let clean_exit = if finish_approved {
                    fero_protocol::LoopExitReason::FinishTaskApproved
                } else {
                    fero_protocol::LoopExitReason::DirectAnswerComplete
                };
                self.emit_loop_exit(session_id, agent_id, clean_exit)
                    .await?;
                return Ok(());
            }

            saw_any_tool_call_in_run = true;
            consecutive_empty_or_eof = 0;
            consecutive_recovery_failures = 0;
            last_turn_had_issue = false;
            let mut same_turn_mutated_files: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let mut seen_turn_tool_keys: std::collections::HashSet<(String, String)> =
                std::collections::HashSet::new();
            let mut turn_had_only_schema_errors = !tool_calls.is_empty();
            let mut abort_tool_loop_file: Option<String> = None;

            // Execute each tool call and persist tool outputs for the next turn
            for tc in tool_calls {
                let parsed_args = if tc.arguments.trim().is_empty() {
                    Ok(serde_json::json!({}))
                } else {
                    serde_json::from_str::<Value>(&tc.arguments)
                };

                let call_id = if tc.id.is_empty() {
                    Uuid::new_v4().to_string()
                } else {
                    tc.id.clone()
                };

                let args = match parsed_args {
                    Ok(v) => v,
                    Err(parse_err) => {
                        // Graceful partial-save + auto-continuation recovery for truncated write_file / append_file
                        if matches!(
                            tc.name.as_str(),
                            builtin_tools::WRITE_FILE | builtin_tools::APPEND_FILE
                        ) {
                            if let (Some(p), Some(partial_content)) = (
                                crate::tools::extract_partial_json_string_field(
                                    &tc.arguments,
                                    "path",
                                ),
                                crate::tools::extract_partial_json_string_field(
                                    &tc.arguments,
                                    "content",
                                ),
                            ) {
                                let p_trimmed = p.trim();
                                if !p_trimmed.is_empty()
                                    && !partial_content.is_empty()
                                    && matches!(
                                        self.permission_gate
                                            .evaluate(ActionKind::WriteFileWorkspace, p_trimmed)
                                            .await,
                                        Ok(PermissionDecision::Allow)
                                    )
                                {
                                    let snap_id = if let Some(existing) =
                                        stream_snapshots.get(p_trimmed).cloned()
                                    {
                                        existing
                                    } else {
                                        self.snapshot_file_before_mutation(
                                            session_id,
                                            p_trimmed,
                                            "pre-partial-write",
                                        )
                                        .await
                                        .unwrap_or_default()
                                    };
                                    let ws = std::path::Path::new(&self.config.project.root);
                                    let save_res = if tc.name == builtin_tools::APPEND_FILE {
                                        crate::tools::append_file(ws, p_trimmed, &partial_content)
                                    } else {
                                        crate::tools::write_file(ws, p_trimmed, &partial_content)
                                    };
                                    if let Ok(mut saved_out) = save_res {
                                        let tail_preview = tail_utf8_preview(&partial_content, 500);
                                        let cont_instruction = format!(
                                            "PARTIAL SAVE SUCCEEDED: Your {} call for '{}' was truncated by output token limits ({}). All {} bytes streamed so far have been saved to disk (snapshot_id: {}). Continue immediately by calling `append_file` on '{}' starting verbatim after the final characters shown in `tail_preview` without repeating already-written lines.",
                                            tc.name,
                                            p_trimmed,
                                            parse_err,
                                            partial_content.len(),
                                            snap_id,
                                            p_trimmed
                                        );
                                        if let Some(obj) = saved_out.value.as_object_mut() {
                                            obj.insert("partial_saved".into(), Value::Bool(true));
                                            obj.insert(
                                                "continuation_required".into(),
                                                Value::Bool(true),
                                            );
                                            obj.insert(
                                                "snapshot_id".into(),
                                                Value::String(snap_id),
                                            );
                                            obj.insert(
                                                "tail_preview".into(),
                                                Value::String(tail_preview),
                                            );
                                            obj.insert(
                                                "instruction".into(),
                                                Value::String(cont_instruction),
                                            );
                                        }
                                        self.bus
                                            .emit(
                                                Some(session_id),
                                                DaemonEvent::ToolCallFinished {
                                                    call_id: call_id.clone(),
                                                    tool: tc.name.clone(),
                                                    ok: true,
                                                    duration_ms: 0,
                                                    output: Some(saved_out.value.clone()),
                                                    error: None,
                                                },
                                            )
                                            .await?;
                                        let tool_json = serde_json::to_string(&saved_out.value)?;
                                        self.append_message(
                                            session_id,
                                            agent_id,
                                            "tool",
                                            &tool_json,
                                            &[],
                                            Some(&call_id),
                                            (tool_json.len() / 4).max(1) as u64,
                                        )
                                        .await?;
                                        continue;
                                    }
                                }
                            }
                        }

                        let err_msg = format!(
                            "Invalid JSON tool arguments for '{}': {}. Provide complete valid JSON.",
                            tc.name, parse_err
                        );
                        self.bus
                            .emit(
                                Some(session_id),
                                DaemonEvent::ToolCallFinished {
                                    call_id: call_id.clone(),
                                    tool: tc.name.clone(),
                                    ok: false,
                                    duration_ms: 0,
                                    output: None,
                                    error: Some(err_msg.clone()),
                                },
                            )
                            .await?;
                        let tool_json = serde_json::to_string(&serde_json::json!({
                            "ok": false,
                            "error": err_msg,
                        }))?;
                        self.append_message(
                            session_id,
                            agent_id,
                            "tool",
                            &tool_json,
                            &[],
                            Some(&call_id),
                            (tool_json.len() / 4).max(1) as u64,
                        )
                        .await?;
                        continue;
                    }
                };

                let norm_key = (
                    tc.name.clone(),
                    serde_json::to_string(&args).unwrap_or_default(),
                );
                if !seen_turn_tool_keys.insert(norm_key) {
                    let dedup_val = serde_json::json!({
                        "ok": true,
                        "deduplicated": true,
                        "notice": format!("Skipped duplicate '{}' call with identical arguments in the same turn.", tc.name),
                    });
                    self.bus
                        .emit(
                            Some(session_id),
                            DaemonEvent::ToolCallFinished {
                                call_id: call_id.clone(),
                                tool: tc.name.clone(),
                                ok: true,
                                duration_ms: 0,
                                output: Some(dedup_val.clone()),
                                error: None,
                            },
                        )
                        .await?;
                    let tool_json = serde_json::to_string(&dedup_val)?;
                    self.append_message(
                        session_id,
                        agent_id,
                        "tool",
                        &tool_json,
                        &[],
                        Some(&call_id),
                        (tool_json.len() / 4).max(1) as u64,
                    )
                    .await?;
                    continue;
                }

                let (tool_name, mut args) =
                    if self.is_builtin_tool(&tc.name) || self.is_plugin_tool(&tc.name) {
                        (tc.name.clone(), args)
                    } else {
                        (
                            builtin_tools::INVOKE_PYTHON_TOOL.to_string(),
                            serde_json::json!({
                                "name": tc.name,
                                "args": args,
                            }),
                        )
                    };

                self.bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::ToolCallStarted {
                            call_id: call_id.clone(),
                            tool: tool_name.clone(),
                            args: args.clone(),
                        },
                    )
                    .await?;

                // Permission check for gated actions
                let (action, target): (ActionKind, String) = match tool_name.as_str() {
                    builtin_tools::RUN_SHELL => (
                        ActionKind::RunShell,
                        args.get("command")
                            .or_else(|| args.get("cmd"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    ),
                    builtin_tools::EDIT_FILE
                    | builtin_tools::WRITE_FILE
                    | builtin_tools::APPEND_FILE => (
                        ActionKind::WriteFileWorkspace,
                        args.get("path")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    ),
                    builtin_tools::INVOKE_PYTHON_TOOL => (
                        ActionKind::RunPythonTool,
                        args.get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    ),
                    builtin_tools::INVOKE_MCP_TOOL => {
                        let srv = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
                        let tl = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                        if srv.is_empty() && tl.is_empty() {
                            (ActionKind::McpCall, String::new())
                        } else {
                            (ActionKind::McpCall, format!("{srv}:{tl}"))
                        }
                    }
                    _ => (ActionKind::ReadFile, String::new()),
                };

                let mut permission_denied_msg: Option<String> = None;
                if !target.is_empty() && !matches!(action, ActionKind::ReadFile) {
                    match self.permission_gate.evaluate(action, &target).await? {
                        PermissionDecision::Allow => {}
                        PermissionDecision::RequireApproval => {
                            let req = InputRequest::new(
                                session_id,
                                agent_id,
                                InputKind::PermissionApproval {
                                    action,
                                    target: target.clone(),
                                    rationale: format!("Execute {} on {}", action.as_str(), target),
                                },
                            );
                            self.emit_state_change(
                                Some(session_id),
                                agent_id,
                                AgentState::Running,
                                AgentState::WaitingForUser,
                                Some("permission_approval".into()),
                            )
                            .await?;

                            let response =
                                match self.wait_for_input(req.clone(), Some(&cancel_token)).await {
                                    Ok(resp) => resp,
                                    Err(err) => {
                                        self.emit_state_change(
                                            Some(session_id),
                                            agent_id,
                                            AgentState::WaitingForUser,
                                            AgentState::Cancelled,
                                            Some(err.to_string()),
                                        )
                                        .await?;
                                        return Ok(());
                                    }
                                };

                            self.bus
                                .emit(
                                    Some(session_id),
                                    DaemonEvent::InputResolved {
                                        request_id: req.request_id,
                                        session_id,
                                        approved: response.approved,
                                        answer: response.answer.clone(),
                                        selected_option: response.selected_option.clone(),
                                        cancelled: false,
                                    },
                                )
                                .await?;
                            self.emit_state_change(
                                Some(session_id),
                                agent_id,
                                AgentState::WaitingForUser,
                                AgentState::Resumed,
                                None,
                            )
                            .await?;
                            self.emit_state_change(
                                Some(session_id),
                                agent_id,
                                AgentState::Resumed,
                                AgentState::Running,
                                None,
                            )
                            .await?;

                            let approved = match &response.decision {
                                Some(fero_protocol::InputDecision::AllowOnce) => true,
                                Some(fero_protocol::InputDecision::AllowSession) => {
                                    self.permission_gate.remember(action, &target, true).await;
                                    true
                                }
                                Some(fero_protocol::InputDecision::AllowAlways) => {
                                    self.permission_gate.remember(action, &target, true).await;
                                    let _ =
                                        self.permission_gate.remember_always(action, &target).await;
                                    true
                                }
                                Some(fero_protocol::InputDecision::ApproveWithModifiedArgs {
                                    args: new_args,
                                }) => {
                                    args = new_args.clone();
                                    true
                                }
                                Some(fero_protocol::InputDecision::Deny { reason }) => {
                                    let msg = match reason
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        Some(r) => format!("User denied this action. Reason: {r}"),
                                        None => "permission denied by user".into(),
                                    };
                                    permission_denied_msg = Some(msg);
                                    false
                                }
                                None => {
                                    let ok = response.approved.unwrap_or(false);
                                    if response.remember_always && ok {
                                        let _ = self
                                            .permission_gate
                                            .remember_always(action, &target)
                                            .await;
                                    }
                                    if response.remember_for_session {
                                        self.permission_gate.remember(action, &target, ok).await;
                                    }
                                    if let Some(mod_args) = response.modified_args.clone() {
                                        if ok {
                                            args = mod_args;
                                        }
                                    }
                                    if !ok {
                                        let msg = match response
                                            .reason
                                            .as_deref()
                                            .or(response.answer.as_deref())
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                        {
                                            Some(r) => {
                                                format!("User denied this action. Reason: {r}")
                                            }
                                            None => "permission denied by user".into(),
                                        };
                                        permission_denied_msg = Some(msg);
                                    }
                                    ok
                                }
                            };
                            let _ = approved;
                        }
                        PermissionDecision::Deny { reason } => {
                            permission_denied_msg = Some(reason);
                        }
                    }
                }

                let start = std::time::Instant::now();
                let mut output = if let Some(reason) = permission_denied_msg {
                    ToolOutput {
                        ok: false,
                        value: serde_json::json!({
                            "ok": false,
                            "denied": true,
                            "error": reason,
                        }),
                    }
                } else if tool_name == builtin_tools::ENABLE_TOOL_GROUP {
                    let grp = args.get("group").and_then(|v| v.as_str()).unwrap_or("");
                    let enabled = context_engine.projector.enable_group(grp);
                    ToolOutput {
                        ok: enabled,
                        value: serde_json::json!({
                            "enabled": enabled,
                            "group": grp,
                        }),
                    }
                } else if tool_name == builtin_tools::READ_SPILL {
                    let sid = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let start_l =
                        args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                    let end_l = args
                        .get("end_line")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(start_l as u64 + 199) as usize;
                    match context_engine.budgeter.read_spill(sid, start_l, end_l) {
                        Ok(val) => ToolOutput {
                            ok: true,
                            value: val,
                        },
                        Err(err) => ToolOutput {
                            ok: false,
                            value: serde_json::json!({ "ok": false, "error": err.to_string() }),
                        },
                    }
                } else if tool_name == builtin_tools::ASK_USER {
                    // Handle ask_user with full WaitingForUser -> Resumed -> Running state transitions
                    let q_prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
                    let options: Vec<String> = args
                        .get("options")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let allow_freeform = args
                        .get("allow_freeform")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);

                    let req = InputRequest::new(
                        session_id,
                        agent_id,
                        InputKind::ClarificationQuestion {
                            prompt: q_prompt.to_string(),
                            options,
                            allow_freeform,
                        },
                    );
                    self.emit_state_change(
                        Some(session_id),
                        agent_id,
                        AgentState::Running,
                        AgentState::WaitingForUser,
                        Some("clarification_question".into()),
                    )
                    .await?;

                    let response = match self.wait_for_input(req.clone(), Some(&cancel_token)).await
                    {
                        Ok(resp) => resp,
                        Err(err) => {
                            self.emit_state_change(
                                Some(session_id),
                                agent_id,
                                AgentState::WaitingForUser,
                                AgentState::Cancelled,
                                Some(err.to_string()),
                            )
                            .await?;
                            return Ok(());
                        }
                    };

                    self.bus
                        .emit(
                            Some(session_id),
                            DaemonEvent::InputResolved {
                                request_id: req.request_id,
                                session_id,
                                approved: response.approved,
                                answer: response.answer.clone(),
                                selected_option: response.selected_option.clone(),
                                cancelled: false,
                            },
                        )
                        .await?;
                    self.emit_state_change(
                        Some(session_id),
                        agent_id,
                        AgentState::WaitingForUser,
                        AgentState::Resumed,
                        None,
                    )
                    .await?;
                    self.emit_state_change(
                        Some(session_id),
                        agent_id,
                        AgentState::Resumed,
                        AgentState::Running,
                        None,
                    )
                    .await?;

                    ToolOutput {
                        ok: true,
                        value: serde_json::json!({
                            "answer": response.answer,
                            "selected_option": response.selected_option,
                            "approved": response.approved,
                        }),
                    }
                } else {
                    let exec_res = tokio::select! {
                        _ = cancel_token.cancelled() => {
                            self.emit_state_change(
                                Some(session_id),
                                agent_id,
                                AgentState::Running,
                                AgentState::Cancelled,
                                Some("cancelled by user".into()),
                            )
                            .await?;
                            return Ok(());
                        }
                        res = self.execute_builtin_tool_inner(
                            session_id,
                            agent_id,
                            &tool_name,
                            &args,
                            true,
                        ) => res,
                    };
                    match exec_res {
                        Ok(out) => out,
                        Err(err) => ToolOutput {
                            ok: false,
                            value: serde_json::json!({ "error": err.to_string() }),
                        },
                    }
                };
                let duration_ms = start.elapsed().as_millis() as u64;
                turn_had_only_schema_errors = false;

                if output.ok {
                    consecutive_nudges_without_progress = 0;
                    consecutive_recovery_failures = 0;
                    consecutive_stall_retries = 0;
                    consecutive_loop_breaks = 0;
                    if matches!(
                        tool_name.as_str(),
                        builtin_tools::WRITE_FILE
                            | builtin_tools::APPEND_FILE
                            | builtin_tools::EDIT_FILE
                            | builtin_tools::REPLACE_LINES
                    ) {
                        if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
                            let p_trimmed = p.trim().to_string();
                            same_turn_mutated_files.insert(p_trimmed.clone());
                            per_file_edit_failures.remove(&p_trimmed);
                            per_file_read_repeats.remove(&p_trimmed);
                        }
                    } else if tool_name == builtin_tools::READ_FILE {
                        if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
                            let p_trimmed = p.trim().to_string();
                            let count = per_file_read_repeats.entry(p_trimmed.clone()).or_insert(0);
                            *count += 1;
                            if *count >= 3 && !strategy_recovery_injected.contains(&p_trimmed) {
                                strategy_recovery_injected.insert(p_trimmed.clone());
                                let rec_msg = format!(
                                    "Bu dosyada ({p_trimmed}) tekrarlayan okuma/düzenleme döngüsüne girdin; dosyayı tek seferde `write_file` ile temiz yaz ve testi çalıştır."
                                );
                                self.append_message(
                                    session_id,
                                    "system",
                                    "user",
                                    &rec_msg,
                                    &[],
                                    None,
                                    (rec_msg.len() / 4).max(1) as u64,
                                )
                                .await?;
                            }
                        }
                    }
                } else if matches!(
                    tool_name.as_str(),
                    builtin_tools::EDIT_FILE | builtin_tools::REPLACE_LINES
                ) {
                    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
                        let p_trimmed = p.trim().to_string();
                        if same_turn_mutated_files.contains(&p_trimmed)
                            && tool_name == builtin_tools::EDIT_FILE
                        {
                            let ws = std::path::Path::new(&self.config.project.root);
                            if let Ok(read_out) =
                                crate::tools::read_file(ws, &p_trimmed, Some(1), Some(80))
                            {
                                if let Some(obj) = output.value.as_object_mut() {
                                    obj.insert(
                                        "same_turn_current_file_preview".into(),
                                        read_out.value,
                                    );
                                }
                            }
                        }
                        let err_count =
                            per_file_edit_failures.entry(p_trimmed.clone()).or_insert(0);
                        *err_count += 1;
                        if *err_count >= 3 {
                            if !strategy_recovery_injected.contains(&p_trimmed) {
                                strategy_recovery_injected.insert(p_trimmed.clone());
                                *err_count = 0;
                                let rec_msg = format!(
                                    "Bu dosyada ({p_trimmed}) düzenleme döngüsüne girdin; dosyayı tek seferde `write_file` ile temiz yaz ve testi çalıştır."
                                );
                                self.append_message(
                                    session_id,
                                    "system",
                                    "user",
                                    &rec_msg,
                                    &[],
                                    None,
                                    (rec_msg.len() / 4).max(1) as u64,
                                )
                                .await?;
                            } else {
                                abort_tool_loop_file = Some(p_trimmed);
                            }
                        }
                    }
                }

                let error_str = if output.ok {
                    None
                } else {
                    output
                        .value
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| Some(output.value.to_string()))
                };

                self.bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::ToolCallFinished {
                            call_id: call_id.clone(),
                            tool: tool_name.clone(),
                            ok: output.ok,
                            duration_ms,
                            output: Some(output.value.clone()),
                            error: error_str,
                        },
                    )
                    .await?;

                let raw_tool_json = serde_json::to_string(&output.value)?;
                let (tool_json, saved_tok) = context_engine.budgeter.budget_tool_output(
                    &tool_name,
                    &call_id,
                    &raw_tool_json,
                );
                context_engine.tracker.record_saved(saved_tok);
                self.append_message(
                    session_id,
                    agent_id,
                    "tool",
                    &tool_json,
                    &[],
                    Some(&call_id),
                    (tool_json.len() / 4).max(1) as u64,
                )
                .await?;
            }

            if let Some(loop_file) = abort_tool_loop_file {
                self.emit_loop_exit(
                    session_id,
                    agent_id,
                    fero_protocol::LoopExitReason::ToolLoopAborted {
                        file: Some(loop_file),
                    },
                )
                .await?;
                return Ok(());
            }

            if !turn_had_only_schema_errors {
                step += 1;
            }
        }
    }

    async fn emit_loop_exit(
        &self,
        session_id: Uuid,
        agent_id: &str,
        reason: fero_protocol::LoopExitReason,
    ) -> Result<()> {
        if let Some((started_at_ms, started_inst)) =
            self.session_timers.write().await.remove(&session_id)
        {
            let _ = self
                .bus
                .emit(
                    Some(session_id),
                    DaemonEvent::TaskTimerUpdated {
                        session_id,
                        started_at_ms,
                        ended_at_ms: Some(crate::swarm::timer::now_epoch_ms()),
                        duration_ms: Some(started_inst.elapsed().as_millis() as u64),
                        budget_secs: self.config.task_wall_timeout_secs,
                    },
                )
                .await;
        }
        match &reason {
            fero_protocol::LoopExitReason::FinishTaskApproved
            | fero_protocol::LoopExitReason::DirectAnswerComplete => {
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Completed,
                    None,
                )
                .await?;
            }
            fero_protocol::LoopExitReason::UserCancelled => {
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LoopExited {
                            session_id,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Cancelled,
                    Some("cancelled by user".into()),
                )
                .await?;
            }
            _ => {
                let msg = format!("Agent loop stopped: {:?}", reason);
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LoopExited {
                            session_id,
                            reason: reason.clone(),
                        },
                    )
                    .await;
                let _ = self
                    .bus
                    .emit(
                        Some(session_id),
                        DaemonEvent::LogEntry {
                            level: "warn".into(),
                            message: msg.clone(),
                        },
                    )
                    .await;
                self.emit_state_change(
                    Some(session_id),
                    agent_id,
                    AgentState::Running,
                    AgentState::Completed,
                    Some(msg),
                )
                .await?;
            }
        }
        Ok(())
    }

    fn is_builtin_tool(&self, name: &str) -> bool {
        matches!(
            name,
            builtin_tools::READ_FILE
                | builtin_tools::WRITE_FILE
                | builtin_tools::APPEND_FILE
                | builtin_tools::EDIT_FILE
                | builtin_tools::REPLACE_LINES
                | builtin_tools::LIST_DIR
                | builtin_tools::GREP_SEARCH
                | builtin_tools::GLOB_FILES
                | builtin_tools::DELETE_FILE
                | builtin_tools::HTTP_PROBE
                | builtin_tools::WAIT_FOR_PORT
                | builtin_tools::SLEEP_MS
                | builtin_tools::RUN_SHELL
                | builtin_tools::TERMINAL_STATUS
                | builtin_tools::TERMINAL_STOP
                | builtin_tools::TERMINAL_LIST
                | builtin_tools::UPDATE_TASK_CHECKLIST
                | builtin_tools::FINISH_TASK
                | builtin_tools::CREATE_PLAN
                | builtin_tools::ENABLE_TOOL_GROUP
                | builtin_tools::READ_SPILL
                | builtin_tools::UPDATE_PLAN
                | builtin_tools::ASK_USER
                | builtin_tools::SEARCH_CAPABILITIES
                | builtin_tools::LOAD_SKILL
                | builtin_tools::INVOKE_PYTHON_TOOL
                | builtin_tools::INVOKE_MCP_TOOL
                | builtin_tools::AST_MAP
                | builtin_tools::READ_SYMBOL
                | builtin_tools::SPAWN_SUBAGENT
                | builtin_tools::SPAWN_SUBAGENTS
                | builtin_tools::RESUME_SUBAGENT
                | builtin_tools::REASSIGN_SUBAGENT
                | builtin_tools::STEER_SUBAGENT
                | builtin_tools::CANCEL_SUBAGENT
                | builtin_tools::SWARM_STATUS
                | builtin_tools::BLACKBOARD_PUT
                | builtin_tools::BLACKBOARD_GET
        )
    }

    async fn build_tool_definitions(
        &self,
        capabilities: &[fero_protocol::CapabilityDescriptor],
    ) -> Result<Vec<LlmTool>> {
        let mut tools = Vec::new();

        // Built-in tools
        tools.push(LlmTool {
            name: builtin_tools::READ_FILE.into(),
            description: "Read a file from the workspace".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::WRITE_FILE.into(),
            description: "Write a file to the workspace (for large files, write the initial part and continue with append_file)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::APPEND_FILE.into(),
            description: "Append additional content to the end of an existing workspace file (use to continue after partial_saved write_file or build large files in chunks)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::EDIT_FILE.into(),
            description: "Edit a file in the workspace (4-stage CRLF/whitespace-aware matcher). Accepts old_text/old_string and new_text/new_string."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "old_text": { "type": "string", "description": "Exact non-empty text to replace (alias: old_string)" },
                    "new_text": { "type": "string", "description": "Replacement text (alias: new_string)" },
                    "old_string": { "type": "string" },
                    "new_string": { "type": "string" },
                    "replace_all": { "type": "boolean" }
                },
                "required": ["path", "old_text", "new_text"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::REPLACE_LINES.into(),
            description: "Replace an exact 1-based inclusive line range in a workspace file (accepts new_content, content, or replacement)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" },
                    "new_content": { "type": "string", "description": "Replacement block (aliases: content, replacement)" },
                    "content": { "type": "string" },
                    "replacement": { "type": "string" },
                    "expected_anchor": { "type": "string" }
                },
                "required": ["path", "start_line", "end_line", "new_content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::FINISH_TASK.into(),
            description: "Finalize a multi-step or file-mutating task after running the mandatory verification gate (syntax, test freshness, checklist, temp-file cleanup)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string" },
                    "verified_commands": { "type": "array", "items": { "type": "string" } },
                    "remaining_risks": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["summary", "verified_commands"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::GLOB_FILES.into(),
            description:
                "Fast workspace file discovery by glob pattern (skips .git, node_modules, target)"
                    .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string" },
                    "path": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["pattern"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::DELETE_FILE.into(),
            description: "Delete a temporary or obsolete file inside the workspace".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::HTTP_PROBE.into(),
            description: "Native HTTP client probe (localhost/127.0.0.1 by default) returning status, headers, latency_ms, set_cookie, and body_snippet".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "method": { "type": "string" },
                    "url": { "type": "string" },
                    "headers": { "type": "object" },
                    "body": { "type": "string" },
                    "timeout_ms": { "type": "integer" }
                },
                "required": ["method", "url"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::WAIT_FOR_PORT.into(),
            description: "Wait until a local TCP port accepts connections instead of blind sleep"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "timeout_secs": { "type": "integer" }
                },
                "required": ["port"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SLEEP_MS.into(),
            description: "Bounded sleep helper (max 15000 ms)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "ms": { "type": "integer" }
                },
                "required": ["ms"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SPAWN_SUBAGENT.into(),
            description: "Spawn a single on-demand specialist sub-agent (e.g. tester, coder, reviewer) and return its structured report".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "role": { "type": "string" },
                    "task": { "type": "string" },
                    "owned_paths": { "type": "array", "items": { "type": "string" } },
                    "extra_capabilities": { "type": "array", "items": { "type": "string" } },
                    "timeout_secs": { "type": "integer" },
                    "thinking_mode": { "type": "string", "enum": ["off", "low", "medium", "high", "max"] },
                    "context_profile": { "type": "string", "enum": ["local_tight", "balanced", "extended", "max_recall"] },
                    "context_limit_tokens": { "type": "integer" },
                    "max_steps": { "type": "integer" }
                },
                "required": ["role", "task"]
            }),
        });
        tools.push(crate::context::read_spill_tool_spec());
        tools.push(LlmTool {
            name: builtin_tools::CREATE_PLAN.into(),
            description: "Create a structured PlanDocument with shared interface contract, DAG tasks, and verification commands; auto-syncs checklist and dispatches parallel Swarm waves when ready".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string" },
                    "complexity": { "type": "string", "enum": ["direct", "auto_plan"] },
                    "contract": {
                        "type": "object",
                        "properties": {
                            "api_routes": { "type": "array", "items": { "type": "string" } },
                            "response_shapes": { "type": "array", "items": { "type": "string" } },
                            "db_schema_notes": { "type": "array", "items": { "type": "string" } },
                            "dom_ids_and_classes": { "type": "array", "items": { "type": "string" } }
                        }
                    },
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "role": { "type": "string" },
                                "owned_paths": { "type": "array", "items": { "type": "string" } },
                                "depends_on": { "type": "array", "items": { "type": "string" } },
                                "acceptance_criteria": { "type": "array", "items": { "type": "string" } },
                                "status": { "type": "string" }
                            },
                            "required": ["id", "title", "role"]
                        }
                    },
                    "verification_commands": { "type": "array", "items": { "type": "string" } },
                    "auto_dispatch": { "type": "boolean" }
                },
                "required": ["goal", "tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::UPDATE_PLAN.into(),
            description: "Update the active structured PlanDocument and re-sync checklist/DAG"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "plan_id": { "type": "string" },
                    "goal": { "type": "string" },
                    "contract": { "type": "object" },
                    "tasks": { "type": "array", "items": { "type": "object" } },
                    "verification_commands": { "type": "array", "items": { "type": "string" } },
                    "auto_dispatch": { "type": "boolean" }
                },
                "required": ["goal", "tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::LIST_DIR.into(),
            description: "List directory contents".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "depth": { "type": "integer" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::GREP_SEARCH.into(),
            description: "Search for a pattern in files".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["pattern"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::RUN_SHELL.into(),
            description: "Run a shell command inside the workspace (PowerShell on Windows, sh on Unix) and return exit_code, stdout, stderr".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "cwd": { "type": "string", "description": "Optional workspace-relative working directory" },
                    "shell": { "type": "string", "description": "Optional shell override: powershell, pwsh, cmd, or sh" },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (default 30000, max 300000)" }
                },
                "required": ["command"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::ASK_USER.into(),
            description: "Ask the user a clarification question".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "allow_freeform": { "type": "boolean" }
                },
                "required": ["prompt"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SEARCH_CAPABILITIES.into(),
            description: "Search for relevant capabilities/skills".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["query"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::LOAD_SKILL.into(),
            description: "Load full skill content on demand".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }),
        });
        if capabilities
            .iter()
            .any(|c| c.kind == CapabilityKind::PythonTool)
        {
            tools.push(LlmTool {
                name: builtin_tools::INVOKE_PYTHON_TOOL.into(),
                description: "Invoke a registered Python tool".into(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "args": { "type": "object" }
                    },
                    "required": ["name"]
                }),
            });
        }
        tools.push(LlmTool {
            name: builtin_tools::AST_MAP.into(),
            description: "Generate a compact tree-sitter symbol outline across workspace files"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "max_symbols": { "type": "integer" }
                }
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::READ_SYMBOL.into(),
            description: "Read only the exact line range of a named symbol using tree-sitter"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "symbol": { "type": "string" },
                    "context_lines": { "type": "integer" }
                },
                "required": ["path", "symbol"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::INVOKE_MCP_TOOL.into(),
            description: "Invoke a tool on a configured external MCP server".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "server": { "type": "string" },
                    "tool": { "type": "string" },
                    "arguments": { "type": "object" }
                },
                "required": ["server", "tool"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SPAWN_SUBAGENTS.into(),
            description: "Spawn parallel/DAG isolated subagents (supports optional name/agent_id, role, depends_on, share_worktree_of, isolation, preload_skills, blackboard_keys)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "description": "Optional task name (derived from agent_id or role if omitted)" },
                                "agent_id": { "type": "string", "description": "Optional subagent identifier" },
                                "role": { "type": "string" },
                                "prompt": { "type": "string" },
                                "isolation": { "type": "string" },
                                "depends_on": { "type": "array", "items": { "type": "string" } },
                                "share_worktree_of": { "type": "string" },
                                "preload_skills": { "type": "array", "items": { "type": "string" } },
                                "blackboard_keys": { "type": "array", "items": { "type": "string" } },
                                "provider": { "type": "string" },
                                "model": { "type": "string" }
                            },
                            "required": ["prompt"]
                        }
                    },
                    "auto_merge": { "type": "boolean" }
                },
                "required": ["tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_STATUS.into(),
            description: "Wait for or poll a running/recent background terminal task and read its numbered output lines".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "wait_ms": { "type": "integer" },
                    "tail_lines": { "type": "integer" },
                    "from_line": { "type": "integer" }
                },
                "required": ["task_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_STOP.into(),
            description:
                "Stop a running background terminal task and terminate its entire process tree"
                    .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "required": ["task_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_LIST.into(),
            description: "List running and recent managed terminal tasks in the current session"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "active_only": { "type": "boolean" }
                }
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::UPDATE_TASK_CHECKLIST.into(),
            description: "Update the live session task checklist (pending | in_progress | completed | blocked)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed", "blocked"] }
                            },
                            "required": ["id", "title", "status"]
                        }
                    }
                },
                "required": ["items"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::RESUME_SUBAGENT.into(),
            description: "Wake a completed or interrupted subagent with its saved checkpoint and worktree intact".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "prompt": { "type": "string" }
                },
                "required": ["agent_id", "prompt"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::REASSIGN_SUBAGENT.into(),
            description: "Reassign a NeedsReassignment/failed subagent to another provider/model preserving its checkpoint and worktree".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "think_level": { "type": "string" },
                    "instruction": { "type": "string" }
                },
                "required": ["agent_id", "provider", "model"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::STEER_SUBAGENT.into(),
            description: "Queue live guidance for a running subagent before its next turn".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "message": { "type": "string" }
                },
                "required": ["agent_id", "message"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::CANCEL_SUBAGENT.into(),
            description: "Cancel a specific running subagent cleanly".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": { "agent_id": { "type": "string" } },
                "required": ["agent_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SWARM_STATUS.into(),
            description: "Inspect active and recent subagent runs, models, failovers, and token usage".into(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        });
        tools.push(LlmTool {
            name: builtin_tools::BLACKBOARD_PUT.into(),
            description: "Store a finding in the session blackboard".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "value": { "type": "object" }
                },
                "required": ["key", "value"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::BLACKBOARD_GET.into(),
            description: "Retrieve a finding from the session blackboard".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" }
                },
                "required": ["key"]
            }),
        });

        // Add registered capability plugin tools (WebBrowse, Sandboxed Chromium Browser, Live LSP, FeroInteraction)
        for spec in self.tool_executor.registry().specs_for_role(
            "orchestrator",
            &[
                fero_protocol::CapabilityTag::WebBrowse,
                fero_protocol::CapabilityTag::CodeSearch,
                fero_protocol::CapabilityTag::DesktopInteraction,
            ],
        ) {
            if !tools.iter().any(|t| t.name == spec.name) {
                tools.push(LlmTool {
                    name: spec.name,
                    description: spec.description,
                    parameters: spec.parameters,
                });
            }
        }

        // Add discovered callable Python tools (skills & workflows are loaded via `load_skill`)
        for cap in capabilities {
            if cap.kind != fero_protocol::CapabilityKind::PythonTool {
                continue;
            }
            tools.push(LlmTool {
                name: cap.name.clone(),
                description: cap.summary.clone(),
                parameters: cap.input_schema.clone().unwrap_or(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "cli_args": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional CLI arguments for standard Python auditor/scanner scripts"
                        }
                    }
                })),
            });
        }

        Ok(tools)
    }

    /// Register a pending input request FIRST, then emit `DaemonEvent::InputRequested`
    /// and wait for a user response with timeout and cancellation cleanup.
    async fn wait_for_input(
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

    async fn emit_state_change(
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

/// Return the final `max_chars` characters of `text` safely on UTF-8 char boundaries.
fn tail_utf8_preview(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

/// Build the dynamic Stage-1 system prompt with gentle, non-coercive skill guidance
/// and the default English continuation prompt.
pub fn build_system_prompt(capability_summaries: &[String]) -> String {
    build_system_prompt_with_continuation(capability_summaries, None)
}

/// Build the dynamic Stage-1 system prompt with an optional global `continuation_prompt` override.
pub fn build_system_prompt_with_continuation(
    capability_summaries: &[String],
    continuation_prompt: Option<&str>,
) -> String {
    let continuation = continuation_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fero_protocol::DEFAULT_CONTINUATION_PROMPT);

    let os_shell_contract = if cfg!(windows) {
        "Runtime Shell Contract (Windows PowerShell 5.1): NEVER use bash operators (`&&`, `||`, `mkdir -p`, `rm -f`, `grep`, `head`, `curl -s`, `VAR=val cmd &`). Use `;`, `New-Item -ItemType Directory -Force`, `Remove-Item`, `Select-String`, `Invoke-RestMethod`, and `$env:PORT=3456`. Use `terminal_stop(task_id)` instead of global `taskkill /IM` or `Stop-Process -Name`."
    } else {
        "Runtime Shell Contract (POSIX sh): Use standard POSIX commands and `terminal_stop(task_id)` for managed background tasks; never run global `pkill`/`killall`."
    };

    let workflow_contract = "Planning & Completion Rules:\n\
- Simple Q&A or single-file edits: act directly without creating a heavy plan.\n\
- Multi-layer or multi-file tasks (3+ files, backend+frontend+DB+test): call `create_plan` first with shared `contract` (`api_routes`, `response_shapes`, `db_schema_notes`, `dom_ids_and_classes`), `tasks`, `owned_paths`, and `verification_commands`.\n\
- For surgical edits, prefer `edit_file` or `replace_lines(path, start_line, end_line, new_content)` instead of writing temporary `fix*.py` scripts.\n\
- For multi-step or file-mutating tasks, always finish by calling `finish_task(summary, verified_commands)` after all tests pass and temp files are removed.";

    if capability_summaries.is_empty() {
        format!(
            "You are Fero, a helpful coding agent. Prefer `ast_map` and `read_symbol` before reading full files so context stays lean.\n\n\
             {os_shell_contract}\n\n\
             {workflow_contract}\n\n\
             Continuation policy:\n{continuation}"
        )
    } else {
        format!(
            "You are Fero, a helpful coding agent. Prefer `ast_map` and `read_symbol` before reading full files so context stays lean.\n\n\
             {os_shell_contract}\n\n\
             {workflow_contract}\n\n\
             Available workspace capabilities and skills:\n{}\n\n\
             This workspace includes specialized skills listed above. Whenever a user's request overlaps with one of these domains (such as UI/frontend craft, architecture, testing, or tooling), you should check and load the relevant skill via `load_skill` (or discover more with `search_capabilities`) before implementing so your output follows those standards. Do not force-load unrelated skills for simple tasks that do not need them.\n\n\
             Continuation policy:\n{continuation}",
            capability_summaries.join("\n")
        )
    }
}

/// Normalize tool call IDs for a single LLM turn so empty, index-only (`"0"`), or duplicate
/// provider IDs are rewritten to globally unique `call_<8hex>` IDs within the session.
pub fn normalize_turn_tool_call_ids(
    tool_calls: &mut [LlmToolCall],
    seen: &mut std::collections::HashSet<String>,
) {
    for tc in tool_calls.iter_mut() {
        let trimmed = tc.id.trim();
        let is_weak = trimmed.is_empty()
            || trimmed.len() <= 2
            || trimmed.chars().all(|c| c.is_ascii_digit())
            || seen.contains(trimmed);
        if is_weak {
            let short: String = Uuid::new_v4()
                .simple()
                .to_string()
                .chars()
                .take(8)
                .collect();
            tc.id = format!("call_{short}");
        }
        seen.insert(tc.id.clone());
    }
}

/// Build the mandatory always-on `intent-clarifier` & end-to-end delivery protocol section.
/// Ensures the agent deeply understands the user first (asking <= 3 high-leverage questions only
/// when ambiguous/high-impact), then designs -> plans (`create_plan`) -> executes (calling
/// `spawn_subagent` / Swarm waves when appropriate) -> keeps running continuously until verified
/// and approved by `finish_task`.
pub fn build_mandatory_intent_protocol_section(skill_body: Option<&str>) -> String {
    let skill_excerpt = skill_body
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(1800).collect::<String>())
        .unwrap_or_else(|| {
            "1. Check workspace & agent-brain context first.\n\
             2. Clarify ONLY when multiple valid interpretations, irreversible boundaries (DB/auth/API/security), or conflicting constraints exist — ask at most 2-3 high-leverage questions via `ask_user` with a `(Recommended)` default.\n\
             3. Never interrogate on clear, well-scoped requests; align quickly and proceed."
                .to_string()
        });

    format!(
        "\n\n## Mandatory User Intent & End-to-End Execution Protocol (`intent-clarifier` — ALWAYS ACTIVE)\n\
         {skill_excerpt}\n\n\
         ### End-to-End Delivery Flow (NEVER STOP HALFWAY)\n\
         1. **Understand the User First (`intent-clarifier`)**: Inspect existing workspace files and memory. If requirements are ambiguous or high-impact, align via `ask_user` (max 2-3 questions with recommended defaults). If the request is clear, move straight to design.\n\
         2. **Design & Plan (`create_plan`)**: For multi-file or full-stack projects, design the architecture and shared interface contract (`api_routes`, `response_shapes`, `db_schema_notes`, `dom_ids_and_classes`) and call `create_plan`.\n\
         3. **Execute & Delegate Smartly (`spawn_subagent` / Wave DAG)**: Handle small single-file tasks directly. For multi-layer or specialized work (backend + frontend + tests + verification), spawn specialist sub-agents on demand via `spawn_subagent` or let the Wave-Gated DAG run Wave 1 (code) -> Wave 2 (tester) -> Wave 3 (verify).\n\
         4. **Unbreakable Execution Bridge**: Keep working continuously until the entire project is complete, syntax-checked, tested, and approved by `finish_task`. If a tool or shell command fails, diagnose the root cause, fix the code, and re-run — NEVER stop early or leave partial work."
    )
}

/// Heuristic check for shell commands that execute project test suites.
fn is_test_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    lower.contains("cargo test")
        || lower.contains("npm test")
        || lower.contains("npm run test")
        || lower.contains("pnpm test")
        || lower.contains("vitest")
        || lower.contains("jest")
        || lower.contains("pytest")
        || lower.contains("node --test")
}

/// Deterministic Autonomous Completion Guard: returns `Some(reason)` when the model emits a
/// text-only response while requested work is still visibly incomplete.
pub fn should_auto_continue(
    text: &str,
    checklist: &[fero_protocol::TaskChecklistItem],
    running_terminals: usize,
    last_turn_had_issue: bool,
) -> Option<String> {
    let unfinished: Vec<&str> = checklist
        .iter()
        .filter(|i| matches!(i.status.as_str(), "pending" | "in_progress"))
        .map(|i| i.title.as_str())
        .collect();
    if !unfinished.is_empty() {
        return Some(format!(
            "{} unfinished checklist item(s): {}",
            unfinished.len(),
            unfinished.join(", ")
        ));
    }
    if running_terminals > 0 {
        return Some(format!(
            "{running_terminals} background terminal task(s) still running — call terminal_status to monitor/verify"
        ));
    }
    if last_turn_had_issue {
        let lower = text.to_ascii_lowercase();
        const INTENT_PHRASES: &[&str] = &[
            "now i will",
            "let me ",
            "i'll now",
            "next i will",
            "şimdi ",
            "devam edeceğim",
            "checking...",
        ];
        if INTENT_PHRASES.iter().any(|p| lower.contains(p)) {
            return Some(
                "previous turn encountered an error/compaction and response narrated next steps without calling tools"
                    .into(),
            );
        }
    }
    None
}

/// Build the dynamic `agent-brain` MCP memory protocol section listing exact discovered tools.
pub fn build_brain_memory_prompt_section(brain: &fero_protocol::BrainMemoryStatus) -> String {
    if !brain.connected {
        return String::new();
    }
    let server = brain.server_id.as_deref().unwrap_or("agent-brain");
    let tools_list = if brain.tools.is_empty() {
        "(connected)".to_string()
    } else {
        brain
            .tools
            .iter()
            .map(|t| format!("`{t}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "\n\n## Persistent Brain Memory (`{server}` MCP)\n\
         Connected server: `{server}` | Discovered tools: {tools_list}\n\
         1. **Recall Before Acting:** At the start of a new session or non-trivial task, call `invoke_mcp_tool` on `{server}` with its discovered search/recall tool to retrieve project architecture, user preferences, past fixes, and reusable patterns.\n\
         2. **Compaction & Continuity:** After context compaction, rely on pinned task requirements + `{server}` recall to stay 100% aligned.\n\
         3. **Persist High-Value Knowledge:** After completing a significant feature, fixing a tricky root cause, or discovering an important convention, save a concise searchable entry via `{server}` (NEVER save API keys, secrets, or trivial chatter).\n"
    )
}

/// Build the token-efficient Swarm & Multi-Agent Operating Playbook injected into the
/// orchestrator system prompt whenever `swarm.enabled == true`.
/// Enforces strict opt-in multi-provider isolation: when `multi_provider_routing == false`,
/// secondary providers and `ModelPool` entries are NEVER exposed.
pub fn build_swarm_playbook_section(
    swarm_cfg: &fero_protocol::SwarmConfig,
    profiles: &[crate::swarm::profiles::AgentProfile],
    pool: &[crate::swarm::model_pool::ModelPoolEntry],
) -> String {
    if !swarm_cfg.enabled {
        return String::new();
    }

    let mut out = String::from("\n\n## Swarm & Multi-Agent Operating Playbook\n");
    out.push_str("You have first-class Swarm orchestration tools (`spawn_subagents`, `swarm_status`, `steer_subagent`, `resume_subagent`, `reassign_subagent`, `cancel_subagent`).\n\n");

    // 1. Dynamic Role Catalog
    out.push_str("### Active Specialist Roles\n");
    for p in profiles {
        let skills = if p.preload_skills.is_empty() {
            "none".to_string()
        } else {
            p.preload_skills.join(", ")
        };
        out.push_str(&format!(
            "- `{}` [isolation: `{}`, preload_skills: {}] — {}\n",
            p.name,
            p.isolation.as_str(),
            skills,
            p.description
        ));
    }

    // 2. Delegation & Orchestration Rules
    out.push_str(
        "\n### Delegation & Orchestration Rules\n\
         - **Direct vs. Delegate:** Handle single-file fixes, quick lookups, or small edits directly. Use `spawn_subagents` for multi-module features, full-stack (backend + frontend), independent parallel tasks, deep exploration + implementation, or build-test-review pipelines.\n\
         - **Parallel Fan-Out:** Dispatch independent tasks together in one `spawn_subagents` call with `isolation: \"worktree\"` (automatically falls back to `file_lease` in non-Git workspaces).\n\
         - **Dependent Verification Chain:** Wire `tester` with `depends_on: [\"backend\"]` and `share_worktree_of: \"backend\"` so `tester` executes inside `backend`'s exact worktree before merge.\n\
         - **Cross-Agent API Contracts (CRITICAL):** When splitting Backend and Frontend across parallel subagents, ALWAYS either specify the exact shared API endpoints + JSON response field schema upfront in BOTH prompts, OR instruct `backend` to send the exact contract via `send_agent_message(to_agent: \"frontend\", ...)` and instruct `frontend` to read it via `read_agent_messages` before writing client code.\n\
         - **Shared Knowledge & Skills:** Pass `preload_skills` for specialized roles (e.g., frontend/UI skills for `frontend`), share architectural plans via `Blackboard`, and instruct specialists to persist durable project conventions with `remember_agent_note`.\n\
         - **Live Control & Recovery:** Monitor with `swarm_status`, correct running agents with `steer_subagent`, apply targeted follow-ups in preserved worktrees with `resume_subagent`, halt a bad branch with `cancel_subagent`, and run `reviewer` before merging.\n\
         - **Merge Discipline:** Review diffs and verification outputs before merging multi-worktree work (respecting `auto_merge_verified` and user approval).\n",
    );

    // 3. Strict Conditional Opt-In Multi-Provider Guidance
    if !swarm_cfg.multi_provider_routing {
        out.push_str(
            "\n### Subagent Model Policy (Single-Model Mode)\n\
             Multi-provider subagent routing is currently OFF. All subagents automatically run on the active session model — do NOT pass alternate `provider` or `model` overrides.\n",
        );
    } else {
        let allowed = &swarm_cfg.allowed_providers;
        let healthy: Vec<String> = pool
            .iter()
            .filter(|e| {
                e.configured
                    && e.circuit_state != "open"
                    && e.cost_tier <= swarm_cfg.max_cost_tier
                    && (allowed.is_empty()
                        || allowed.iter().any(|a| a.eq_ignore_ascii_case(&e.provider)))
            })
            .map(|e| {
                format!(
                    "- `{}/{}` (cost={}, ctx={}k, tags=[{}])",
                    e.provider,
                    e.model,
                    e.cost_tier.as_str(),
                    e.context_window / 1024,
                    e.tags.join(", ")
                )
            })
            .collect();

        out.push_str("\n### Multi-Provider Subagent Routing (Opt-In Enabled)\n");
        if !healthy.is_empty() {
            out.push_str("Healthy permitted ModelPool:\n");
            out.push_str(&healthy.join("\n"));
            out.push('\n');
        }
        out.push_str(
            "- Assign the best-fit model per role (e.g., fast/local model for `explorer`, strong UI/reasoning model for `frontend`/`architect`/`reviewer`, reliable coding model for `coder`) and supply sensible `fallback_models`.\n\
             - If any subagent returns `status: \"needs_reassignment\"` (quota, auth error, timeout, or `tool_loop`), inspect its report and call `reassign_subagent(agent_id, provider, model, instruction)` to transfer its preserved worktree and checkpoint to a healthy alternative model instead of restarting from scratch.\n",
        );
    }

    out
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SnapshotFileEntry {
    path: String,
    existed: bool,
    backup_file: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SnapshotManifest {
    reason: String,
    #[serde(default)]
    files: Vec<SnapshotFileEntry>,
}

impl AgentRuntime {
    fn snapshots_root(&self) -> std::path::PathBuf {
        if !self.config.project.state_dir.is_empty() {
            std::path::PathBuf::from(&self.config.project.state_dir).join("snapshots")
        } else {
            std::path::PathBuf::from(&self.config.project.root)
                .join(".fero")
                .join("state")
                .join("snapshots")
        }
    }

    /// Snapshot a single workspace file before mutating it (`write_file` / `edit_file`).
    pub async fn snapshot_file_before_mutation(
        &self,
        session_id: Uuid,
        rel_path: &str,
        reason: &str,
    ) -> Result<String> {
        let snapshot_id = Uuid::new_v4().to_string();
        let workspace_root = std::path::Path::new(&self.config.project.root);
        let target = workspace_root.join(rel_path);
        let snap_dir = self.snapshots_root().join(&snapshot_id);
        let files_dir = snap_dir.join("files");
        std::fs::create_dir_all(&files_dir)?;

        let entry = if target.exists() && target.is_file() {
            let original_bytes = std::fs::read(&target)?;
            let backup_rel = "files/0.bak".to_string();
            std::fs::write(snap_dir.join(&backup_rel), &original_bytes)?;
            SnapshotFileEntry {
                path: rel_path.to_string(),
                existed: true,
                backup_file: Some(backup_rel),
            }
        } else {
            SnapshotFileEntry {
                path: rel_path.to_string(),
                existed: false,
                backup_file: None,
            }
        };

        let manifest = SnapshotManifest {
            reason: reason.to_string(),
            files: vec![entry],
        };
        let manifest_json = serde_json::to_string_pretty(&manifest)?;
        std::fs::write(snap_dir.join("manifest.json"), manifest_json.as_bytes())?;

        let now = chrono::Utc::now().to_rfc3339();
        let label = format!("{reason}: {rel_path}");
        {
            let conn = self.storage.conn().await;
            conn.execute(
                "INSERT INTO snapshots (id, session_id, label, git_ref, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    snapshot_id,
                    session_id.to_string(),
                    label,
                    Option::<String>::None,
                    manifest_json,
                    now,
                ],
            )?;
        } // conn dropped before bus.emit

        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::SnapshotCreated {
                    snapshot_id: snapshot_id.clone(),
                    label,
                    git_ref: None,
                    reason: reason.to_string(),
                },
            )
            .await?;

        Ok(snapshot_id)
    }

    /// List snapshots for a session.
    pub async fn list_snapshots(&self, session_id: Uuid) -> Result<Vec<Value>> {
        self.storage.list_snapshots(session_id).await
    }

    /// Compute a unified line diff between a snapshot's backed-up files and the current workspace files.
    pub async fn snapshot_diff(&self, session_id: Uuid, snapshot_id: &str) -> Result<Value> {
        let (label, created_at, metadata_json) = {
            let conn = self.storage.conn().await;
            conn.query_row(
                "SELECT label, created_at, metadata_json FROM snapshots WHERE id = ?1 AND session_id = ?2",
                params![snapshot_id, session_id.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )?
        }; // conn dropped before disk I/O

        let snap_dir = self.snapshots_root().join(snapshot_id);
        let manifest: Option<SnapshotManifest> =
            serde_json::from_str(&metadata_json).ok().or_else(|| {
                std::fs::read_to_string(snap_dir.join("manifest.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
            });

        let workspace_root = std::path::Path::new(&self.config.project.root);
        let mut files_out = Vec::new();

        if let Some(manifest) = manifest {
            for file in manifest.files {
                let target = workspace_root.join(&file.path);
                let before_text = if file.existed {
                    file.backup_file
                        .as_ref()
                        .and_then(|rel| std::fs::read_to_string(snap_dir.join(rel)).ok())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let after_text = std::fs::read_to_string(&target).unwrap_or_default();
                let unified = build_simple_unified_diff(&file.path, &before_text, &after_text);
                files_out.push(serde_json::json!({
                    "path": file.path,
                    "existed_before": file.existed,
                    "exists_now": target.exists(),
                    "diff": unified,
                }));
            }
        }

        Ok(serde_json::json!({
            "snapshot_id": snapshot_id,
            "label": label,
            "created_at": created_at,
            "files": files_out,
        }))
    }

    /// Append a message to the session message history.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_message(
        &self,
        session_id: Uuid,
        agent_id: &str,
        role: &str,
        content: &str,
        tool_calls: &[LlmToolCall],
        tool_call_id: Option<&str>,
        token_estimate: u64,
    ) -> Result<()> {
        self.append_message_with_metadata(
            session_id,
            agent_id,
            role,
            content,
            tool_calls,
            tool_call_id,
            token_estimate,
            "{}",
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn append_message_with_metadata(
        &self,
        session_id: Uuid,
        agent_id: &str,
        role: &str,
        content: &str,
        tool_calls: &[LlmToolCall],
        tool_call_id: Option<&str>,
        token_estimate: u64,
        metadata_json: &str,
    ) -> Result<()> {
        let id = Uuid::new_v4().to_string();
        let seq = Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let tool_calls_json = serde_json::to_string(tool_calls)?;
        self.storage
            .append_message_with_metadata(
                session_id,
                id.as_str(),
                seq,
                agent_id,
                role,
                content,
                tool_calls_json.as_str(),
                tool_call_id,
                token_estimate,
                metadata_json,
            )
            .await?;
        Ok(())
    }

    /// Get active (uncompacted) token count for a session.
    pub async fn active_token_count(&self, session_id: Uuid) -> Result<u64> {
        let conn = self.storage.conn().await;
        let sum: i64 = conn.query_row(
            "SELECT COALESCE(SUM(token_estimate), 0) FROM messages WHERE session_id = ?1 AND compacted = 0",
            [session_id.to_string()],
            |r| r.get(0),
        )?;
        Ok(sum as u64)
    }

    /// Check if compaction is needed and trigger it (55% of context or 60K ceiling, whichever is smaller).
    pub async fn maybe_compact(&self, session_id: Uuid) -> Result<bool> {
        let active_cfg = self.llm_router.active_config().await;
        let active_ctx = if active_cfg.id == "mock" {
            self.config.max_context_tokens
        } else {
            active_cfg
                .context_window
                .unwrap_or(self.config.max_context_tokens)
        }
        .max(1) as usize;
        let ratio = if self.config.compaction_threshold_ratio > 0.0
            && self.config.compaction_threshold_ratio <= 1.0
        {
            self.config.compaction_threshold_ratio
        } else {
            0.55
        };
        let ceiling = if self.config.compaction_token_ceiling > 0 {
            self.config.compaction_token_ceiling as usize
        } else {
            60_000
        };
        let threshold =
            crate::compaction::compute_compaction_threshold(active_ctx, ratio, ceiling) as u64;

        let active_tokens = self.active_token_count(session_id).await?;
        if active_tokens > threshold {
            self.compact_session(session_id).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Compact a session by summarizing older messages into a compact checkpoint while pinning
    /// the original task prompt, active PlanDocument + Contract, checklist, and FileMutationLedger.
    pub async fn compact_session(&self, session_id: Uuid) -> Result<()> {
        let recent_limit: i64 = 6; // Keep last 6 messages uncompacted
        let session_id_str = session_id.to_string();
        let active_plan = self.active_plans.read().await.get(&session_id).cloned();
        let checklist = self
            .task_checklists
            .read()
            .await
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        let ledger = self
            .mutation_ledgers
            .read()
            .await
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        let pinned_artifacts = crate::compaction::build_pinned_context_block(
            active_plan.as_ref(),
            &checklist,
            &ledger,
        );

        // Do all synchronous SQLite work inside tight lock scope
        let summary = {
            let conn = self.storage.conn().await;

            // Pin the initiating user prompt so original task requirements are NEVER lost across compaction
            let pinned_user_prompt: Option<String> = conn
                .query_row(
                    "SELECT content FROM messages WHERE session_id = ?1 AND role = 'user' ORDER BY seq ASC LIMIT 1",
                    [session_id_str.clone()],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .filter(|s| !s.trim().is_empty());

            // Mark older messages as compacted
            conn.execute(
                "UPDATE messages SET compacted = 1 WHERE session_id = ?1 AND compacted = 0 AND id NOT IN (
                    SELECT id FROM messages WHERE session_id = ?1 AND compacted = 0 ORDER BY seq DESC LIMIT ?2
                )",
                params![session_id_str, recent_limit],
            )?;

            // Generate compact summary of compacted messages
            let mut stmt = conn.prepare(
                "SELECT role, content FROM messages WHERE session_id = ?1 AND compacted = 1 ORDER BY seq ASC"
            )?;
            let rows = stmt.query_map([session_id_str.clone()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;

            let mut summary_parts = Vec::new();
            let mut total_chars = 0usize;
            for row in rows {
                let (role, content) = row?;
                if !content.is_empty() && total_chars < 400 {
                    let preview: String = content.chars().take(48).collect();
                    let line = format!("[{role}] {preview}");
                    total_chars += line.len();
                    summary_parts.push(line);
                }
            }

            let mut out = String::new();
            if let Some(pinned) = pinned_user_prompt {
                let clipped: String = pinned.chars().take(2000).collect();
                out.push_str(&format!(
                    "[Pinned Task Requirements — DO NOT FORGET]\n{clipped}\n\n"
                ));
            }
            if !pinned_artifacts.is_empty() {
                out.push_str(&pinned_artifacts);
                out.push_str("\n\n");
            }
            if summary_parts.is_empty() {
                out.push_str("Compacted checkpoint.");
            } else {
                out.push_str(&format!(
                    "Compacted checkpoint ({} turns):\n{}",
                    summary_parts.len(),
                    summary_parts.join("\n")
                ));
            }
            out
        }; // conn dropped here

        // Insert summary checkpoint message (async)
        let id = Uuid::new_v4().to_string();
        let seq = Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let token_estimate = (summary.len() / 4).max(1) as u64;
        self.storage
            .append_message(
                session_id,
                id.as_str(),
                seq,
                "system",
                "system",
                &summary,
                "[]",
                None,
                token_estimate,
            )
            .await?;

        // Broadcast compaction event
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::LogEntry {
                    level: "info".into(),
                    message: "Context compacted".into(),
                },
            )
            .await?;

        Ok(())
    }

    /// Create a snapshot of the current session state.
    pub async fn create_snapshot(
        &self,
        session_id: Uuid,
        label: &str,
        reason: &str,
    ) -> Result<String> {
        let snapshot_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let manifest = SnapshotManifest {
            reason: reason.to_string(),
            files: Vec::new(),
        };
        let metadata_json = serde_json::to_string(&manifest)?;

        {
            let conn = self.storage.conn().await;
            conn.execute(
                "INSERT INTO snapshots (id, session_id, label, git_ref, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    snapshot_id,
                    session_id.to_string(),
                    label,
                    Option::<String>::None,
                    metadata_json,
                    now,
                ],
            )?;
        } // conn dropped before bus.emit (prevents re-entrant mutex deadlock)

        // Broadcast snapshot created event
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::SnapshotCreated {
                    snapshot_id: snapshot_id.clone(),
                    label: label.to_string(),
                    git_ref: None,
                    reason: reason.to_string(),
                },
            )
            .await?;

        Ok(snapshot_id)
    }

    /// Rollback to a snapshot: restores backed-up files byte-for-byte, removes newly created files,
    /// and marks messages created after the snapshot as compacted.
    pub async fn rollback_snapshot(&self, session_id: Uuid, snapshot_id: &str) -> Result<()> {
        let (_snap_time, metadata_json) = {
            let conn = self.storage.conn().await;
            let (snap_time, metadata_json): (String, String) = conn.query_row(
                "SELECT created_at, metadata_json FROM snapshots WHERE id = ?1 AND session_id = ?2",
                params![snapshot_id, session_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;

            conn.execute(
                "UPDATE messages SET compacted = 1 WHERE session_id = ?1 AND created_at > ?2",
                params![session_id.to_string(), snap_time],
            )?;
            (snap_time, metadata_json)
        }; // conn dropped before filesystem/event work

        let snap_dir = self.snapshots_root().join(snapshot_id);
        let manifest: Option<SnapshotManifest> =
            serde_json::from_str(&metadata_json).ok().or_else(|| {
                std::fs::read_to_string(snap_dir.join("manifest.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
            });

        if let Some(manifest) = manifest {
            let workspace_root = std::path::Path::new(&self.config.project.root);
            for file in manifest.files {
                let target = workspace_root.join(&file.path);
                if !target.starts_with(workspace_root) {
                    continue;
                }
                if file.existed {
                    if let Some(backup_rel) = file.backup_file {
                        let backup_path = snap_dir.join(backup_rel);
                        if backup_path.exists() {
                            if let Some(parent) = target.parent() {
                                std::fs::create_dir_all(parent)?;
                            }
                            let raw_bytes = std::fs::read(&backup_path)?;
                            std::fs::write(&target, &raw_bytes)?;
                        }
                    }
                } else if target.exists() {
                    std::fs::remove_file(&target)?;
                }
            }
        }

        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::LogEntry {
                    level: "info".into(),
                    message: format!("Rolled back to snapshot {snapshot_id}"),
                },
            )
            .await?;

        Ok(())
    }
}

fn build_simple_unified_diff(path: &str, before: &str, after: &str) -> String {
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let max_len = old_lines.len().max(new_lines.len());
    let mut has_diff = false;
    for i in 0..max_len {
        match (old_lines.get(i), new_lines.get(i)) {
            (Some(a), Some(b)) if a == b => {
                out.push_str(&format!(" {a}\n"));
            }
            (Some(a), Some(b)) => {
                has_diff = true;
                out.push_str(&format!("-{a}\n+{b}\n"));
            }
            (Some(a), None) => {
                has_diff = true;
                out.push_str(&format!("-{a}\n"));
            }
            (None, Some(b)) => {
                has_diff = true;
                out.push_str(&format!("+{b}\n"));
            }
            (None, None) => {}
        }
    }
    if !has_diff {
        out.push_str(" (no changes)\n");
    }
    out
}

/// Rolling Vision pruner: keep at most `keep_existing` recent messages with attached images,
/// replacing older image payloads with a compact text note `[Önceki ekran görüntüsü temizlendi]`.
pub(crate) fn prune_rolling_vision_frames(messages: &mut [LlmMessage], keep_existing: usize) {
    let mut seen = 0usize;
    for msg in messages.iter_mut().rev() {
        if !msg.images.is_empty() {
            if seen < keep_existing {
                seen += 1;
            } else {
                msg.images.clear();
                msg.content = Some("[Önceki ekran görüntüsü temizlendi]".to_string());
            }
        }
    }
}

fn strip_images_from_messages(messages: &mut [LlmMessage], note: &str) {
    for msg in messages {
        if !msg.images.is_empty() {
            msg.images.clear();
            match msg.content.as_mut() {
                Some(existing) if !existing.is_empty() => {
                    existing.push('\n');
                    existing.push_str(note);
                }
                _ => {
                    msg.content = Some(note.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Blackboard;
    use crate::permission::SecretVault;
    use crate::sandbox::UvToolRunner;
    use crate::storage::SqliteStore;
    use fero_protocol::PermissionProfile;
    use tempfile::TempDir;

    #[tokio::test]
    async fn state_machine_transitions_are_valid() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: "".into(),
            agent_dir: "".into(),
            state_dir: "".into(),
            db_path: "".into(),
            daemon_file: "".into(),
            agent_md_path: "".into(),
        });
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Safe);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage,
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        assert_eq!(runtime.config.default_profile, PermissionProfile::Safe);
    }

    #[tokio::test]
    async fn builtin_tool_read_write_edit_flow() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: "".into(),
            agent_dir: "".into(),
            state_dir: "".into(),
            db_path: "".into(),
            daemon_file: "".into(),
            agent_md_path: "".into(),
        });
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Dev); // Allow writes
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage.clone(),
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();
        let agent_id = "test-agent";

        // Test write_file
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::WRITE_FILE,
                &serde_json::json!({ "path": "test.txt", "content": "hello world" }),
            )
            .await
            .unwrap();
        assert!(output.ok);

        // Test read_file
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::READ_FILE,
                &serde_json::json!({ "path": "test.txt" }),
            )
            .await
            .unwrap();
        assert!(output.ok);
        assert!(output.value["content"]
            .as_str()
            .unwrap()
            .contains("hello world"));

        // Test edit_file
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::EDIT_FILE,
                &serde_json::json!({ "path": "test.txt", "old_text": "hello", "new_text": "goodbye" }),
            )
            .await
            .unwrap();
        assert!(output.ok);

        // Verify edit
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::READ_FILE,
                &serde_json::json!({ "path": "test.txt" }),
            )
            .await
            .unwrap();
        assert!(output.value["content"]
            .as_str()
            .unwrap()
            .contains("goodbye world"));
    }

    #[tokio::test]
    async fn blackboard_put_get() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: "".into(),
            agent_dir: "".into(),
            state_dir: "".into(),
            db_path: "".into(),
            daemon_file: "".into(),
            agent_md_path: "".into(),
        });
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Safe);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage,
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();
        let agent_id = "test-agent";

        // Test blackboard_put
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::BLACKBOARD_PUT,
                &serde_json::json!({ "key": "finding", "value": { "bug": "fixed" } }),
            )
            .await
            .unwrap();
        assert!(output.ok);

        // Test blackboard_get
        let output = runtime
            .execute_builtin_tool(
                session_id,
                agent_id,
                builtin_tools::BLACKBOARD_GET,
                &serde_json::json!({ "key": "finding" }),
            )
            .await
            .unwrap();
        assert!(output.ok);
        assert_eq!(output.value["value"], serde_json::json!({ "bug": "fixed" }));
    }

    #[tokio::test]
    async fn compaction_triggers_and_preserves_recent() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let mut config =
            fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
                name: "test".into(),
                root: tmp.path().to_string_lossy().to_string(),
                markers: vec![],
                fero_dir: "".into(),
                agent_dir: "".into(),
                state_dir: "".into(),
                db_path: "".into(),
                daemon_file: "".into(),
                agent_md_path: "".into(),
            });
        config.max_context_tokens = 1024;
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Safe);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage.clone(),
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();
        let agent_id = "test-agent";

        // Insert many messages to trigger compaction
        for i in 0..20 {
            runtime
                .append_message(
                    session_id,
                    agent_id,
                    "user",
                    &format!(
                        "Message {} with enough payload text to occupy context tokens",
                        i
                    ),
                    &[],
                    None,
                    100,
                )
                .await
                .unwrap();
        }

        let tokens_before = runtime.active_token_count(session_id).await.unwrap();
        assert_eq!(tokens_before, 2000);

        // Check compaction triggers
        let compacted = runtime.maybe_compact(session_id).await.unwrap();
        assert!(compacted);

        // Verify older messages compacted = 1, recent turns preserved, and active token count reduced
        let messages = storage.get_messages(session_id, 50, 0).await.unwrap();
        let compacted_count = messages
            .iter()
            .filter(|m| m["compacted"].as_i64().unwrap_or(0) == 1)
            .count();
        let uncompacted_count = messages
            .iter()
            .filter(|m| m["compacted"].as_i64().unwrap_or(1) == 0)
            .count();
        assert!(compacted_count >= 14);
        assert!(uncompacted_count >= 6);
        assert!(messages.iter().any(|m| {
            m["role"].as_str() == Some("system")
                && m["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Compacted checkpoint")
        }));

        let tokens_after = runtime.active_token_count(session_id).await.unwrap();
        assert!(
            tokens_after < tokens_before,
            "expected active token footprint to drop: before={tokens_before}, after={tokens_after}"
        );
    }

    #[tokio::test]
    async fn snapshot_create_and_rollback() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let config = fero_protocol::WorkspaceConfig::zero_config(fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: "".into(),
            agent_dir: "".into(),
            state_dir: "".into(),
            db_path: "".into(),
            daemon_file: "".into(),
            agent_md_path: "".into(),
        });
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Safe);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage.clone(),
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();

        // Create some messages
        for i in 0..5 {
            runtime
                .append_message(
                    session_id,
                    "agent",
                    "user",
                    &format!("Msg {}", i),
                    &[],
                    None,
                    50,
                )
                .await
                .unwrap();
        }

        // Create snapshot
        let snapshot_id = runtime
            .create_snapshot(session_id, "pre-edit", "before risky edit")
            .await
            .unwrap();

        // Add more messages
        for i in 5..10 {
            runtime
                .append_message(
                    session_id,
                    "agent",
                    "user",
                    &format!("Msg {}", i),
                    &[],
                    None,
                    50,
                )
                .await
                .unwrap();
        }

        // Rollback
        runtime
            .rollback_snapshot(session_id, &snapshot_id)
            .await
            .unwrap();

        // Messages after snapshot should be compacted
        let messages = storage.get_messages(session_id, 20, 0).await.unwrap();
        let compacted_after_snap = messages
            .iter()
            .filter(|m| m["compacted"].as_i64().unwrap_or(0) == 1)
            .count();
        assert!(compacted_after_snap >= 5);
    }

    #[tokio::test]
    async fn native_tools_snapshot_and_byte_exact_rollback() {
        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join(".fero").join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("rust-demo")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("tools")).unwrap();

        std::fs::write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("rust-demo")
                .join("SKILL.md"),
            "---\nname: rust-demo\ndescription: Rust demo skill for testing\n---\n# Rust Demo\nUse cargo test.\n",
        )
        .unwrap();

        std::fs::write(
            tmp.path().join(".fero").join("tools").join("py_echo.py"),
            r#"# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
import json, sys
req = json.loads(sys.stdin.readline())
print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"echo":req["params"]}}))
"#,
        )
        .unwrap();

        let original_bytes = b"line1\r\nhello original\r\nline3\n";
        std::fs::write(tmp.path().join("orig.txt"), original_bytes).unwrap();

        let project = fero_protocol::ProjectMetadata {
            name: "snap-test".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: state_dir.to_string_lossy().to_string(),
            db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
            daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
            agent_md_path: tmp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let config = fero_protocol::WorkspaceConfig::zero_config(project.clone());
        let storage = Arc::new(SqliteStore::open(&project.db_path).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Turbo);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        registry.full_reindex(&project).await.unwrap();
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage.clone(),
            bus,
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();

        // 1. edit_file creates real backup under .fero/state/snapshots/<id>/ and rollback restores byte-for-byte
        let edit_out = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::EDIT_FILE,
                &serde_json::json!({
                    "path": "orig.txt",
                    "old_text": "hello original",
                    "new_text": "mutated text"
                }),
            )
            .await
            .unwrap();
        assert!(edit_out.ok);
        let edit_snap_id = edit_out.value["snapshot_id"].as_str().unwrap().to_string();
        assert!(state_dir.join("snapshots").join(&edit_snap_id).exists());
        assert_ne!(
            std::fs::read(tmp.path().join("orig.txt")).unwrap(),
            original_bytes
        );

        runtime
            .rollback_snapshot(session_id, &edit_snap_id)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(tmp.path().join("orig.txt")).unwrap(),
            original_bytes
        );

        // 2. write_file creating a brand-new file -> rollback removes it cleanly
        let write_out = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::WRITE_FILE,
                &serde_json::json!({
                    "path": "brand_new.txt",
                    "content": "created by agent"
                }),
            )
            .await
            .unwrap();
        assert!(write_out.ok);
        let write_snap_id = write_out.value["snapshot_id"].as_str().unwrap().to_string();
        assert!(tmp.path().join("brand_new.txt").exists());
        assert!(state_dir.join("snapshots").join(&write_snap_id).exists());

        runtime
            .rollback_snapshot(session_id, &write_snap_id)
            .await
            .unwrap();
        assert!(!tmp.path().join("brand_new.txt").exists());

        // 3. search_capabilities + load_skill
        let search_out = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::SEARCH_CAPABILITIES,
                &serde_json::json!({ "query": "rust-demo", "limit": 5 }),
            )
            .await
            .unwrap();
        assert!(search_out.ok);
        assert!(search_out.value["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "rust-demo"));

        let load_out = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::LOAD_SKILL,
                &serde_json::json!({ "name": "rust-demo" }),
            )
            .await
            .unwrap();
        assert!(load_out.ok);
        assert!(load_out.value["full_content"]
            .as_str()
            .unwrap()
            .contains("Use cargo test."));

        // 4. invoke_python_tool (via uv)
        let py_out = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::INVOKE_PYTHON_TOOL,
                &serde_json::json!({ "name": "py_echo", "args": { "hello": "sandbox" } }),
            )
            .await
            .unwrap();
        assert!(py_out.ok);
        assert_eq!(py_out.value["echo"]["hello"], "sandbox");

        // 5. blackboard_put / blackboard_get
        let bb_put = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::BLACKBOARD_PUT,
                &serde_json::json!({ "key": "k1", "value": { "ready": true } }),
            )
            .await
            .unwrap();
        assert!(bb_put.ok);
        let bb_get = runtime
            .execute_builtin_tool(
                session_id,
                "agent",
                builtin_tools::BLACKBOARD_GET,
                &serde_json::json!({ "key": "k1" }),
            )
            .await
            .unwrap();
        assert!(bb_get.ok);
        assert_eq!(bb_get.value["value"]["ready"], true);
    }

    #[tokio::test]
    async fn four_turn_live_websocket_agentic_loop() {
        use crate::llm::MockLlmProvider;
        use crate::transport::handler::JsonRpcDispatcher;
        use crate::transport::ws::WsServer;
        use fero_protocol::{EventEnvelope, JsonRpcRequest, JsonRpcResponse};
        use futures_util::SinkExt;
        use tokio_tungstenite::{connect_async, tungstenite::Message};

        let tmp = TempDir::new().unwrap();
        let state_dir = tmp.path().join(".fero").join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("guide")).unwrap();
        std::fs::write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("guide")
                .join("SKILL.md"),
            "---\nname: guide\ndescription: Project editing guide\n---\n# Guide\nAlways verify edits.\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join("target.txt"), "before edit\n").unwrap();

        let project = fero_protocol::ProjectMetadata {
            name: "ws-4turn".into(),
            root: tmp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: state_dir.to_string_lossy().to_string(),
            db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
            daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
            agent_md_path: tmp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let config = fero_protocol::WorkspaceConfig::zero_config(project.clone());
        let storage = Arc::new(SqliteStore::open(&project.db_path).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let hooks = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Safe);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let registry = CapabilityRegistry::new(storage.clone());
        registry.full_reindex(&project).await.unwrap();
        let blackboard = Blackboard::new(storage.clone());

        let mock = Arc::new(MockLlmProvider::new());
        // Turn 1: search_capabilities + load_skill (auto-allowed)
        mock.push_turn(vec![
            LlmChunk::ToolCallComplete {
                id: "call_1".into(),
                name: "search_capabilities".into(),
                arguments: r#"{"query":"guide","limit":5}"#.into(),
            },
            LlmChunk::ToolCallComplete {
                id: "call_2".into(),
                name: "load_skill".into(),
                arguments: r#"{"name":"guide"}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ])
        .await;
        // Turn 2: ask_user -> WaitingForUser -> input.respond -> resume
        mock.push_turn(vec![
            LlmChunk::ToolCallComplete {
                id: "call_3".into(),
                name: "ask_user".into(),
                arguments: r#"{"prompt":"Which replacement word?","options":["after","next"],"allow_freeform":true}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ])
        .await;
        // Turn 3a: edit_file in Safe mode -> PermissionApproval -> Deny (agent adapts without crashing)
        mock.push_turn(vec![
            LlmChunk::ToolCallComplete {
                id: "call_4".into(),
                name: "edit_file".into(),
                arguments:
                    r#"{"path":"target.txt","old_text":"before","new_text":"denied_attempt"}"#
                        .into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ])
        .await;
        // Turn 3b: edit_file retry -> PermissionApproval -> Allow (file edited + snapshot created)
        mock.push_turn(vec![
            LlmChunk::ToolCallComplete {
                id: "call_5".into(),
                name: "edit_file".into(),
                arguments: r#"{"path":"target.txt","old_text":"before","new_text":"after"}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ])
        .await;
        // Turn 4: final streamed response -> Completed
        mock.push_turn(vec![
            LlmChunk::TextDelta {
                text: "Updated ".into(),
            },
            LlmChunk::TextDelta {
                text: "target.txt safely.".into(),
            },
            LlmChunk::Done {
                finish_reason: "stop".into(),
            },
        ])
        .await;

        let router = ProviderRouter::with_provider(mock);
        let runtime = AgentRuntime::new(
            config,
            storage.clone(),
            bus.clone(),
            hooks,
            permission_gate,
            secret_vault,
            sandbox,
            router,
            registry,
            blackboard,
        );

        let dispatcher = Arc::new(JsonRpcDispatcher::new());
        {
            let rt = runtime.clone();
            dispatcher.register("agent.prompt", move |params| {
                let rt = rt.clone();
                Box::pin(async move {
                    let sid = Uuid::parse_str(params["session_id"].as_str().unwrap()).unwrap();
                    let prompt = params["prompt"].as_str().unwrap().to_string();
                    tokio::spawn(async move {
                        let _ = rt.submit_prompt(sid, "main", &prompt).await;
                    });
                    Ok(serde_json::json!({ "accepted": true }))
                })
            });
        }
        {
            let rt = runtime.clone();
            dispatcher.register("input.respond", move |params| {
                let rt = rt.clone();
                Box::pin(async move {
                    let request_id =
                        Uuid::parse_str(params["request_id"].as_str().unwrap()).unwrap();
                    let resp =
                        if let Some(approved) = params.get("approved").and_then(|v| v.as_bool()) {
                            InputResponse::approval(request_id, approved, false)
                        } else {
                            InputResponse::answer(
                                request_id,
                                params.get("answer").and_then(|v| v.as_str()).unwrap_or(""),
                            )
                        };
                    rt.resolve_input(resp).await?;
                    Ok(serde_json::json!({ "resolved": true }))
                })
            });
        }

        let mut ws = WsServer::new(0, dispatcher);
        ws.start().await.unwrap();
        let port = ws.bound_port().unwrap();
        let mut bus_rx = bus.subscribe();
        let ws_tx = ws.broadcaster();
        tokio::spawn(async move {
            while let Ok(env) = bus_rx.recv().await {
                let _ = ws_tx.send(env);
            }
        });

        let (mut client_ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws"))
            .await
            .unwrap();
        let session_id = Uuid::new_v4();
        let start_req = JsonRpcRequest::new(
            "req-start",
            "agent.prompt",
            serde_json::json!({ "session_id": session_id.to_string(), "prompt": "update target.txt" }),
        );
        client_ws
            .send(Message::Text(
                serde_json::to_string(&start_req).unwrap().into(),
            ))
            .await
            .unwrap();

        let mut approval_count = 0usize;
        let mut saw_completed = false;
        let mut saw_snapshot = false;
        let mut streamed = String::new();
        let mut rpc_seq = 1u32;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline && !saw_completed {
            let msg = tokio::time::timeout(Duration::from_secs(3), client_ws.next())
                .await
                .expect("ws event timeout");
            let Some(Ok(Message::Text(text))) = msg else {
                break;
            };
            if serde_json::from_str::<JsonRpcResponse>(&text).is_ok() {
                continue;
            }
            let Ok(env) = serde_json::from_str::<EventEnvelope>(&text) else {
                continue;
            };
            match env.event {
                DaemonEvent::TokenDelta { delta, .. } => streamed.push_str(&delta),
                DaemonEvent::SnapshotCreated { .. } => saw_snapshot = true,
                DaemonEvent::InputRequested { request } => {
                    rpc_seq += 1;
                    let params = match request.kind {
                        InputKind::ClarificationQuestion { .. } => {
                            serde_json::json!({
                                "request_id": request.request_id.to_string(),
                                "answer": "after"
                            })
                        }
                        InputKind::PermissionApproval { .. } => {
                            approval_count += 1;
                            // First approval: DENY; second approval: ALLOW
                            let approved = approval_count >= 2;
                            serde_json::json!({
                                "request_id": request.request_id.to_string(),
                                "approved": approved
                            })
                        }
                    };
                    let reply =
                        JsonRpcRequest::new(format!("req-{rpc_seq}"), "input.respond", params);
                    client_ws
                        .send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                        .await
                        .unwrap();
                }
                DaemonEvent::AgentStateChanged {
                    current: AgentState::Completed,
                    ..
                } => {
                    saw_completed = true;
                }
                _ => {}
            }
        }

        assert!(saw_completed, "expected Completed state");
        assert!(saw_snapshot, "expected SnapshotCreated event");
        assert_eq!(approval_count, 2, "expected 1 Deny + 1 Allow approval");
        assert_eq!(streamed, "Updated target.txt safely.");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("target.txt")).unwrap(),
            "after edit\n"
        );

        let persisted = storage.get_messages(session_id, 50, 0).await.unwrap();
        assert!(
            persisted.len() >= 8,
            "expected multi-turn messages persisted in SQLite"
        );
    }

    #[test]
    fn system_prompt_includes_gentle_skill_guidance_and_catalog() {
        let caps = vec![
            "- frontend-craft: Design tokens and anti-AI-slop UI craft".to_string(),
            "- testing-strategy: Deterministic testing pyramid".to_string(),
        ];
        let prompt = build_system_prompt(&caps);
        assert!(prompt.contains("frontend-craft"));
        assert!(prompt.contains("testing-strategy"));
        assert!(prompt.contains("load_skill"));
        assert!(prompt.contains("search_capabilities"));
        assert!(prompt.contains("Do not force-load unrelated skills"));
    }

    #[tokio::test]
    async fn run_shell_executes_inside_canonical_windows_verbatim_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        // canonicalize() yields `\\?\C:\...` on Windows
        let canonical = tmp.path().canonicalize().unwrap();
        let meta = fero_protocol::ProjectMetadata {
            name: "shell-test".into(),
            root: canonical.to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: canonical.join(".fero").to_string_lossy().to_string(),
            agent_dir: canonical.join(".agent").to_string_lossy().to_string(),
            state_dir: canonical
                .join(".fero")
                .join("state")
                .to_string_lossy()
                .to_string(),
            db_path: ":memory:".into(),
            daemon_file: canonical
                .join(".fero")
                .join("state")
                .join("daemon.json")
                .to_string_lossy()
                .to_string(),
            agent_md_path: canonical
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let mut config = WorkspaceConfig::zero_config(meta);
        config.default_profile = PermissionProfile::Turbo;

        let storage = Arc::new(SqliteStore::open(":memory:").await.unwrap());
        let bus = EventBus::new(storage.clone());
        let hook_registry = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Turbo);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage,
            bus,
            hook_registry,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();
        let out = runtime
            .execute_builtin_tool(
                session_id,
                "main",
                builtin_tools::RUN_SHELL,
                &serde_json::json!({ "command": "echo fero-utf8-çğıöşü" }),
            )
            .await
            .unwrap();
        assert!(out.ok, "run_shell failed: {:?}", out.value);
        assert_eq!(out.value["exit_code"], 0);
        let stdout = out.value["stdout"].as_str().unwrap_or("");
        assert!(
            stdout.contains("fero-utf8"),
            "unexpected stdout: {stdout:?}"
        );
    }

    #[tokio::test]
    async fn partial_write_file_eof_saves_to_disk_with_snapshot_and_continues_via_append_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let meta = fero_protocol::ProjectMetadata {
            name: "partial-save-test".into(),
            root: root.to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: root.join(".fero").to_string_lossy().to_string(),
            agent_dir: root.join(".agent").to_string_lossy().to_string(),
            state_dir: root
                .join(".fero")
                .join("state")
                .to_string_lossy()
                .to_string(),
            db_path: ":memory:".into(),
            daemon_file: root
                .join(".fero")
                .join("state")
                .join("daemon.json")
                .to_string_lossy()
                .to_string(),
            agent_md_path: root
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let mut config = WorkspaceConfig::zero_config(meta);
        config.default_profile = PermissionProfile::Dev;

        // Verify partial JSON extraction + append_file continuation + rollback
        let truncated_json =
            r#"{"path":"landing.html","content":"<!doctype html>\n<html>\n<body><h1>Hello"#;
        let p = crate::tools::extract_partial_json_string_field(truncated_json, "path").unwrap();
        let c = crate::tools::extract_partial_json_string_field(truncated_json, "content").unwrap();
        assert_eq!(p, "landing.html");
        assert_eq!(c, "<!doctype html>\n<html>\n<body><h1>Hello");

        let storage = Arc::new(SqliteStore::open(":memory:").await.unwrap());
        let bus = EventBus::new(storage.clone());
        let hook_registry = HookRegistry::default();
        let permission_gate = PermissionGate::new(PermissionProfile::Dev);
        let secret_vault = SecretVault::new();
        let sandbox = UvToolRunner::new(30);
        let llm_router = ProviderRouter::new(&config).unwrap();
        let registry = CapabilityRegistry::new(storage.clone());
        let blackboard = Blackboard::new(storage.clone());

        let runtime = AgentRuntime::new(
            config,
            storage,
            bus,
            hook_registry,
            permission_gate,
            secret_vault,
            sandbox,
            llm_router,
            registry,
            blackboard,
        );

        let session_id = Uuid::new_v4();
        let snap_id = runtime
            .snapshot_file_before_mutation(session_id, &p, "pre-partial-write")
            .await
            .unwrap();
        let out1 = crate::tools::write_file(root, &p, &c).unwrap();
        assert!(out1.ok);

        let out2 = runtime
            .execute_builtin_tool(
                session_id,
                "main",
                builtin_tools::APPEND_FILE,
                &serde_json::json!({
                    "path": "landing.html",
                    "content": " World</h1></body></html>"
                }),
            )
            .await
            .unwrap();
        assert!(out2.ok);
        assert_eq!(
            std::fs::read_to_string(root.join("landing.html")).unwrap(),
            "<!doctype html>\n<html>\n<body><h1>Hello World</h1></body></html>"
        );

        // Rollback removes newly created file cleanly
        runtime
            .rollback_snapshot(session_id, &snap_id)
            .await
            .unwrap();
        assert!(!root.join("landing.html").exists());
    }

    #[test]
    fn swarm_playbook_prompt_enforces_opt_in_routing_off_and_exposes_pool_when_on() {
        let profiles = crate::swarm::profiles::builtin_profiles();
        let pool = vec![
            crate::swarm::model_pool::ModelPoolEntry {
                provider: "anthropic".into(),
                model: "claude-sonnet-4".into(),
                dialect: "anthropic".into(),
                context_window: 200_000,
                supports_tools: true,
                supports_thinking: true,
                cost_tier: fero_protocol::CostTier::High,
                tags: vec!["coding".into(), "frontend".into()],
                configured: true,
                circuit_state: "closed".into(),
                cooldown_remaining_sec: 0,
                last_failure_kind: None,
                last_error: None,
            },
            crate::swarm::model_pool::ModelPoolEntry {
                provider: "openrouter".into(),
                model: "broken-model".into(),
                dialect: "openai_compat".into(),
                context_window: 32_768,
                supports_tools: true,
                supports_thinking: false,
                cost_tier: fero_protocol::CostTier::Mid,
                tags: vec!["general".into()],
                configured: true,
                circuit_state: "open".into(),
                cooldown_remaining_sec: 60,
                last_failure_kind: Some("ratelimit".into()),
                last_error: Some("429".into()),
            },
        ];

        // 1. Default OFF: playbook + roles + DAG/Mailbox rules present, secondary providers ABSENT
        let off_cfg = fero_protocol::SwarmConfig::default();
        let prompt_off = build_swarm_playbook_section(&off_cfg, &profiles, &pool);
        assert!(prompt_off.contains("## Swarm & Multi-Agent Operating Playbook"));
        assert!(prompt_off.contains("`coder`"));
        assert!(prompt_off.contains("`frontend`"));
        assert!(prompt_off.contains("`tester`"));
        assert!(prompt_off.contains("`reviewer`"));
        assert!(prompt_off.contains("depends_on"));
        assert!(prompt_off.contains("share_worktree_of"));
        assert!(prompt_off.contains("send_agent_message"));
        assert!(prompt_off.contains("Multi-provider subagent routing is currently OFF"));
        assert!(!prompt_off.contains("anthropic/claude-sonnet-4"));
        assert!(!prompt_off.contains("broken-model"));

        // 2. Opt-In ON: healthy permitted ModelPool + reassign_subagent recovery present, Open breaker excluded
        let on_cfg = fero_protocol::SwarmConfig {
            multi_provider_routing: true,
            ..Default::default()
        };
        let prompt_on = build_swarm_playbook_section(&on_cfg, &profiles, &pool);
        assert!(prompt_on.contains("Multi-Provider Subagent Routing (Opt-In Enabled)"));
        assert!(prompt_on.contains("anthropic/claude-sonnet-4"));
        assert!(prompt_on.contains("reassign_subagent"));
        assert!(!prompt_on.contains("broken-model"));
    }

    #[test]
    fn rolling_vision_keeps_only_latest_frame_and_clears_older_images() {
        let mk_img = |tag: &str| LlmMessage {
            role: "user".into(),
            content: Some(format!("frame {tag}")),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![crate::llm::types::LlmImageAttachment {
                mime_type: "image/jpeg".into(),
                base64_data: format!("b64-{tag}"),
            }],
        };
        let mut msgs = vec![mk_img("1"), mk_img("2"), mk_img("3")];
        // Keep 0 existing before pushing a 4th, or keep 1 when inspecting directly:
        prune_rolling_vision_frames(&mut msgs, 1);
        assert!(msgs[0].images.is_empty());
        assert_eq!(
            msgs[0].content.as_deref(),
            Some("[Önceki ekran görüntüsü temizlendi]")
        );
        assert!(msgs[1].images.is_empty());
        assert_eq!(
            msgs[1].content.as_deref(),
            Some("[Önceki ekran görüntüsü temizlendi]")
        );
        assert_eq!(msgs[2].images.len(), 1);
        assert_eq!(msgs[2].images[0].base64_data, "b64-3");
    }
}
