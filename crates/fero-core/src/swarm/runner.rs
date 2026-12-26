//! Fault-tolerant Swarm v2 subagent runner:
//! - Context Firewall (profile instructions, task brief, blackboard keys, agent_memory, preloaded skills, Stage-1 catalog)
//! - Full tool access (read/write/edit/shell/AST/skills/Python/MCP/mailbox/memory) filtered by profile & isolation
//! - Shared atomic token budget + ToolLoop/thrashing detector + turn & wall-clock timeouts
//! - Tier-1 automatic circuit-breaker failover + Tier-2 NeedsReassignment checkpoint preservation
//! - Tagged HITL bubbling with cancellation unblocking

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use fero_protocol::{
    ActionKind, DaemonEvent, InputKind, InputRequest, PermissionDecision, SwarmConfig, ThinkLevel,
    WorkspaceConfig,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::ast::AstIndexer;
use crate::bus::{Blackboard, EventBus};
use crate::input::PendingInputRegistry;
use crate::llm::{LlmChunk, LlmMessage, LlmRequest, LlmTool, LlmToolCall, ProviderRouter};
use crate::mcp::McpManager;
use crate::permission::{PermissionGate, SecretVault};
use crate::registry::CapabilityRegistry;
use crate::sandbox::UvToolRunner;
use crate::storage::{SqliteStore, SubagentRunRow};
use crate::swarm::file_lease::{AgentLeaseScope, FileLeaseManager};
use crate::swarm::guard::{SwarmTokenBudget, ToolLoopDetector};
use crate::swarm::mailbox::SwarmMailbox;
use crate::swarm::model_pool::{FailureKind, ModelPool};
use crate::swarm::profiles::{AgentProfile, IsolationMode};
use crate::telemetry::{emit_global, redact_secrets, StructuredLogRecord};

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

/// Execute a single subagent ReAct loop with full checkpointing, Tier-1 failover,
/// ToolLoop detection, RAII file leases, mailbox, memory, and tagged HITL.
pub async fn run_subagent_loop(
    ctx: SubagentRunContext,
    mut params: SubagentLaunchParams,
) -> SubagentExecutionReport {
    let started = Instant::now();
    let created_at = Utc::now().to_rfc3339();
    let project_id = crate::config::workspace_hash(Path::new(&ctx.config.project.root));
    let wall_budget_secs = if params.wall_timeout_secs > 0 {
        params.wall_timeout_secs
    } else {
        ctx.config.worker_wall_timeout_secs
    };
    let mut worker_timer = crate::swarm::timer::WorkerTimer::new(wall_budget_secs);
    let mut shell_recovery = crate::swarm::shell_resilience::ShellRecoveryState::new();
    let mut finish_subtask_report: Option<fero_protocol::SubtaskReport> = None;
    let mut subagent_nudges: u32 = 0;

    let _ = ctx
        .bus
        .emit(
            Some(params.session_id),
            DaemonEvent::SubagentPhaseChanged {
                session_id: params.session_id,
                run_id: params.run_id.clone(),
                agent_id: params.agent_id.clone(),
                wave_index: params.wave_index,
                phase: fero_protocol::SubAgentPhase::Running,
                started_at_ms: worker_timer.started_at_ms(),
                llm_wait_ms: 0,
                tool_exec_ms: 0,
            },
        )
        .await;

    // Register participant in mailbox & acquire RAII lease scope
    ctx.mailbox
        .register_participant(&params.agent_id, &params.profile.name);
    let lease_scope: AgentLeaseScope = ctx
        .file_leases
        .scope(&params.agent_id, &params.profile.name);

    let mut cur_provider = params.provider.clone();
    let mut cur_model = params.model.clone();
    let mut failover_history = params.prior_failovers.clone();
    let mut changed_files: HashSet<String> = HashSet::new();
    let mut tokens_used: u64 = 0;

    // Preload requested skills (profile + explicit extra_skills)
    let mut preloaded_skill_names: Vec<String> = Vec::new();
    let mut preloaded_skill_bodies: Vec<String> = Vec::new();
    let mut want_skills = params.profile.preload_skills.clone();
    for s in &params.extra_skills {
        if !want_skills.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            want_skills.push(s.clone());
        }
    }
    for skill_name in &want_skills {
        if let Ok(Some(loaded)) = ctx
            .registry
            .load_skill_in(Some(&params.workspace_dir), skill_name)
            .await
        {
            preloaded_skill_names.push(loaded.descriptor.name.clone());
            if let Some(body) = loaded.full_content {
                let snippet: String = body.chars().take(4000).collect();
                preloaded_skill_bodies.push(format!(
                    "### Preloaded Skill: {}\n{}",
                    loaded.descriptor.name, snippet
                ));
            }
        } else if let Some(body) = load_skill_from_disk(&params.workspace_dir, skill_name) {
            preloaded_skill_names.push(skill_name.clone());
            let snippet: String = body.chars().take(4000).collect();
            preloaded_skill_bodies
                .push(format!("### Preloaded Skill: {}\n{}", skill_name, snippet));
        }
    }

    // Emit SubagentSpawned
    let _ = ctx
        .bus
        .emit(
            Some(params.session_id),
            DaemonEvent::SubagentSpawned {
                run_id: params.run_id.clone(),
                agent_id: params.agent_id.clone(),
                role: params.profile.name.clone(),
                task_name: params.task_name.clone(),
                provider: cur_provider.clone(),
                model: cur_model.clone(),
                isolation: params.isolation.as_str().to_string(),
                depth: params.depth,
                preloaded_skills: preloaded_skill_names.clone(),
            },
        )
        .await;

    // Build Context Firewall system prompt
    let system_prompt =
        build_subagent_system_prompt(&ctx, &params, &project_id, &preloaded_skill_bodies).await;

    let mut messages: Vec<LlmMessage> = params.initial_messages.take().unwrap_or_else(|| {
        vec![LlmMessage {
            role: "user".into(),
            content: Some(params.prompt.clone()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }]
    });

    // Persist initial running row
    let save_row = |status: &str,
                    prov: &str,
                    mdl: &str,
                    toks: u64,
                    summary: &str,
                    files: &HashSet<String>,
                    failovers: &[FailoverEvent],
                    msgs: &[LlmMessage],
                    failure_kind: Option<String>,
                    error: Option<String>,
                    wt_preserved: bool| SubagentRunRow {
        agent_id: params.agent_id.clone(),
        run_id: params.run_id.clone(),
        session_id: params.session_id.to_string(),
        task_name: params.task_name.clone(),
        role: params.profile.name.clone(),
        status: status.to_string(),
        provider: prov.to_string(),
        model: mdl.to_string(),
        isolation: params.isolation.as_str().to_string(),
        depth: params.depth,
        worktree_id: params.worktree_id.clone(),
        worktree_path: params
            .worktree_id
            .as_ref()
            .map(|_| params.workspace_dir.to_string_lossy().to_string()),
        worktree_preserved: wt_preserved,
        tokens_used: toks,
        duration_ms: started.elapsed().as_millis() as u64,
        summary: summary.to_string(),
        changed_files_json: serde_json::to_string(&files.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_else(|_| "[]".into()),
        failover_history_json: serde_json::to_string(failovers).unwrap_or_else(|_| "[]".into()),
        messages_checkpoint_json: serde_json::to_string(msgs).unwrap_or_else(|_| "[]".into()),
        failure_kind,
        error,
        created_at: created_at.clone(),
        updated_at: Utc::now().to_rfc3339(),
    };

    let _ = ctx
        .storage
        .upsert_subagent_run(&save_row(
            "running",
            &cur_provider,
            &cur_model,
            0,
            "",
            &changed_files,
            &failover_history,
            &messages,
            None,
            None,
            params.worktree_id.is_some(),
        ))
        .await;

    let raw_tools = build_filtered_tools(
        &params.profile,
        params.isolation,
        &params.extra_capabilities,
    );
    let mut all_tools = raw_tools;
    all_tools.push(crate::context::read_spill_tool_spec());

    let model_context_window = ctx
        .llm_router
        .get_provider_config(&cur_provider)
        .await
        .and_then(|c| c.context_window)
        .unwrap_or(ctx.config.max_context_tokens)
        .max(8192);
    let requested_profile = params
        .context_profile
        .unwrap_or(ctx.config.swarm.defaults.default_context_profile);
    let requested_budget =
        fero_protocol::ContextBudget::from_profile(requested_profile, params.context_limit_tokens);
    let effective_thinking_mode = params
        .thinking_mode
        .unwrap_or(ctx.config.swarm.defaults.default_thinking_mode);
    let effective_think = effective_thinking_mode.resolve_to_think_level(params.think_level);
    let mut subagent_thinking = ctx.config.thinking.clone();
    subagent_thinking.mode = effective_thinking_mode;

    let session_kind = ctx
        .storage
        .get_session_kind(params.session_id)
        .await
        .unwrap_or_default();
    let clean_ws_str = crate::tools::strip_windows_verbatim_prefix(&params.workspace_dir)
        .to_string_lossy()
        .to_string();
    let mut context_engine =
        crate::context::ContextEngine::new(crate::context::ContextEngineInit {
            session_id: params.session_id,
            fero_dir: std::path::PathBuf::from(&ctx.config.project.fero_dir),
            workspace_root: clean_ws_str,
            session_kind,
            config: ctx.config.context.clone(),
            budget: requested_budget,
            model_context_window,
            thinking: subagent_thinking,
            custom_instructions: Some(&system_prompt),
        });
    context_engine.projector.pre_route_prompt(&params.prompt);

    let fi_tool_count = all_tools
        .iter()
        .filter(|t| t.name.starts_with("fi_"))
        .count();
    let has_desktop_cap = params
        .extra_capabilities
        .contains(&fero_protocol::CapabilityTag::DesktopInteraction);
    if has_desktop_cap && fi_tool_count == 0 {
        tracing::error!(
            agent_id = %params.agent_id,
            role = %params.profile.name,
            "DesktopInteraction capability granted to subagent but 0 fi_* tools were wired!"
        );
    } else {
        tracing::info!(
            agent_id = %params.agent_id,
            role = %params.profile.name,
            fi_tool_count,
            total_tools = all_tools.len(),
            "Subagent tool definitions prepared"
        );
    }
    let max_turns = params
        .max_steps
        .map(|s| s as usize)
        .unwrap_or_else(|| {
            params.profile.max_turns.unwrap_or(
                context_engine
                    .budget
                    .max_steps
                    .max(ctx.swarm_cfg.default_subagent_max_turns),
            ) as usize
        })
        .max(1);
    let turn_timeout = Duration::from_secs(ctx.swarm_cfg.subagent_turn_timeout_sec);
    let total_timeout = Duration::from_secs(ctx.swarm_cfg.subagent_total_timeout_sec);
    let mut loop_detector = ToolLoopDetector::new(ctx.swarm_cfg.max_tool_loop_repeats);
    let mut exploration_cache = WorkerExplorationCache::default();
    let mut in_flight_tool_calls: HashMap<String, String> = HashMap::new();

    let mut final_status = "completed".to_string();
    let mut final_summary = String::new();
    let mut final_failure_kind: Option<String> = None;
    let mut final_error: Option<String> = None;
    let mut turns_executed: usize = 0;
    let mut max_active_tokens: u64 = 0;
    let mut consecutive_tool_errors: HashMap<String, u32> = HashMap::new();

    for turn_idx in 0..max_turns {
        turns_executed = turn_idx + 1;
        if ctx.cancel_token.is_cancelled() {
            final_status = "cancelled".into();
            final_error = Some("cancelled".into());
            break;
        }
        if started.elapsed() >= total_timeout {
            final_status = "needs_reassignment".into();
            final_failure_kind = Some("timeout".into());
            final_error = Some(format!(
                "subagent exceeded wall-clock timeout ({}s)",
                ctx.swarm_cfg.subagent_total_timeout_sec
            ));
            break;
        }
        if ctx.swarm_budget.limit() >= 250_000 && ctx.swarm_budget.is_exceeded() {
            final_status = "budget_exceeded".into();
            final_failure_kind = Some("budget_exceeded".into());
            final_error = Some(format!(
                "swarm token budget reached ({}/{})",
                ctx.swarm_budget.used(),
                ctx.swarm_budget.limit()
            ));
            break;
        }

        // Active wall-clock time budget check: 100% -> clean Timeout; 75% -> one-shot soft warning
        if worker_timer.is_expired() {
            final_status = "timed_out".into();
            final_failure_kind = Some("timeout".into());
            final_error = Some(format!(
                "Worker wall-clock time budget exceeded ({wall_budget_secs}s)"
            ));
            break;
        }
        if let Some(soft_warn) = worker_timer.check_soft_warning() {
            messages.push(LlmMessage {
                role: "user".into(),
                content: Some(soft_warn),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            });
        }

        // Inject live unread mailbox messages + operator steering before next LLM turn
        let unread = ctx.mailbox.drain_unread(&params.agent_id);
        let steers = ctx.steer_queue.drain();
        if !unread.is_empty() || !steers.is_empty() {
            let mut note = String::new();
            for m in unread {
                note.push_str(&format!(
                    "[Mailbox Update from {} — {}]: {}\n",
                    m.from_agent, m.subject, m.body
                ));
            }
            for s in steers {
                note.push_str(&format!("[Live Operator Guidance]: {s}\n"));
            }
            messages.push(LlmMessage {
                role: "user".into(),
                content: Some(note),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            });
        }

        let (projected_tools, est_active_tokens, hard_reset_info) =
            context_engine.prepare_request(all_tools.clone(), &mut messages, None);
        max_active_tokens = max_active_tokens.max(est_active_tokens);
        if let Some((before_tokens, after_tokens)) = hard_reset_info {
            let _ = ctx
                .bus
                .broadcast_live(
                    Some(params.session_id),
                    DaemonEvent::ContextHardReset {
                        agent_id: params.agent_id.clone(),
                        before_tokens,
                        after_tokens,
                    },
                )
                .await;
        }

        // Call LLM with Tier-1 circuit-breaker failover retry loop
        let stream_res = loop {
            let req = LlmRequest {
                model: cur_model.clone(),
                system: Some(context_engine.immutable_prefix.clone()),
                messages: messages.clone(),
                tools: projected_tools.clone(),
                temperature: 0.2,
                max_tokens: 4096,
                stream: true,
                think_level: effective_think,
                max_thinking_tokens: Some(
                    context_engine
                        .thinking
                        .effective_max_thinking_tokens(effective_think),
                ),
                tool_choice_required: false,
                suppress_thinking: false,
            };

            let attempt = tokio::select! {
                _ = ctx.cancel_token.cancelled() => {
                    Err(crate::error::CoreError::AgentBusy("cancelled".into()))
                }
                res = tokio::time::timeout(
                    turn_timeout,
                    ctx.llm_router.complete_stream_for(&cur_provider, Some(&cur_model), req),
                ) => {
                    match res {
                        Ok(inner) => inner,
                        Err(_) => Err(crate::error::CoreError::LlmProvider(format!(
                            "turn timed out after {}s",
                            ctx.swarm_cfg.subagent_turn_timeout_sec
                        ))),
                    }
                }
            };

            match attempt {
                Ok(stream) => {
                    ctx.model_pool.record_success(&cur_provider, &cur_model);
                    break Ok(stream);
                }
                Err(err) => {
                    if ctx.cancel_token.is_cancelled() {
                        break Err(("cancelled".to_string(), None, "cancelled".to_string()));
                    }
                    let err_str = redact_secrets(&err.to_string());
                    let kind = FailureKind::classify(&err_str);
                    let retry_after = parse_retry_after_secs(&err_str);
                    ctx.model_pool.record_failure(
                        &cur_provider,
                        &cur_model,
                        kind,
                        &err_str,
                        retry_after,
                    );

                    // Save checkpoint immediately
                    let _ = ctx
                        .storage
                        .upsert_subagent_run(&save_row(
                            "running",
                            &cur_provider,
                            &cur_model,
                            tokens_used,
                            &final_summary,
                            &changed_files,
                            &failover_history,
                            &messages,
                            Some(format!("{kind:?}").to_ascii_lowercase()),
                            Some(err_str.clone()),
                            params.worktree_id.is_some(),
                        ))
                        .await;

                    // Attempt Tier-1 automatic failover when opt-in routing & auto_failover are enabled
                    let options = ctx.llm_router.list_enabled_model_entries().await;
                    if let Some((next_p, next_m)) = ctx.model_pool.pick_failover_candidate(
                        &ctx.swarm_cfg,
                        &options,
                        &cur_provider,
                        &cur_model,
                        &params.profile.fallback_models,
                    ) {
                        let ev = FailoverEvent {
                            timestamp: Utc::now().to_rfc3339(),
                            from_provider: cur_provider.clone(),
                            from_model: cur_model.clone(),
                            to_provider: next_p.clone(),
                            to_model: next_m.clone(),
                            reason: err_str.clone(),
                            tier: 1,
                        };
                        failover_history.push(ev);
                        let _ = ctx
                            .bus
                            .emit(
                                Some(params.session_id),
                                DaemonEvent::SubagentFailover {
                                    run_id: params.run_id.clone(),
                                    agent_id: params.agent_id.clone(),
                                    from_provider: cur_provider.clone(),
                                    from_model: cur_model.clone(),
                                    to_provider: next_p.clone(),
                                    to_model: next_m.clone(),
                                    reason: err_str.clone(),
                                    tier: 1,
                                },
                            )
                            .await;
                        emit_global(StructuredLogRecord {
                            timestamp: Utc::now().to_rfc3339(),
                            level: "warn".into(),
                            target: "swarm::failover".into(),
                            message: format!(
                                "Tier-1 failover for {} ({}): {}/{} -> {}/{} ({})",
                                params.agent_id,
                                params.profile.name,
                                cur_provider,
                                cur_model,
                                next_p,
                                next_m,
                                err_str
                            ),
                            session_id: Some(params.session_id.to_string()),
                            turn_id: None,
                            request_id: None,
                            provider: Some(next_p.clone()),
                            model: Some(next_m.clone()),
                            duration_ms: None,
                            extra: None,
                        });
                        cur_provider = next_p;
                        cur_model = next_m;
                        continue;
                    }

                    // Tier-2: freeze in NeedsReassignment with checkpoint & worktree preserved
                    break Err((
                        "needs_reassignment".to_string(),
                        Some(format!("{kind:?}").to_ascii_lowercase()),
                        err_str,
                    ));
                }
            }
        };

        let mut stream = match stream_res {
            Ok(s) => s,
            Err((st, fk, err_msg)) => {
                final_status = st;
                final_failure_kind = fk;
                final_error = Some(err_msg);
                break;
            }
        };

        let mut text_buf = String::new();
        let mut tool_calls: Vec<LlmToolCall> = Vec::new();
        let mut turn_usage_tokens: u64 = 0;
        let mut rep_detector = crate::llm::RepetitionLoopDetector::new()
            .with_max_reasoning_tokens(crate::llm::stream_normalizer::DEFAULT_MAX_REASONING_TOKENS);
        let mut subagent_loop_reason: Option<String> = None;

        loop {
            let next_item = tokio::select! {
                _ = ctx.cancel_token.cancelled() => {
                    final_status = "cancelled".into();
                    final_error = Some("cancelled".into());
                    break;
                }
                item = tokio::time::timeout(turn_timeout, stream.next()) => {
                    match item {
                        Ok(opt) => opt,
                        Err(_) => {
                            final_status = "needs_reassignment".into();
                            final_failure_kind = Some("timeout".into());
                            final_error = Some("stream read timed out".into());
                            break;
                        }
                    }
                }
            };

            let Some(chunk_res) = next_item else {
                break;
            };
            match chunk_res {
                Ok(LlmChunk::TextDelta { text }) => {
                    if let Some(reason) = rep_detector.push(&text) {
                        subagent_loop_reason = Some(reason);
                        break;
                    }
                    text_buf.push_str(&text);
                    ctx.bus
                        .broadcast_live(
                            Some(params.session_id),
                            DaemonEvent::SubagentTokenDelta {
                                run_id: params.run_id.clone(),
                                agent_id: params.agent_id.clone(),
                                delta: text,
                            },
                        )
                        .await;
                }
                Ok(LlmChunk::ReasoningDelta { text }) => {
                    if let Some(trigger) = rep_detector.observe_reasoning(&text) {
                        let reason = match trigger {
                            crate::llm::stream_normalizer::LoopBreakerTrigger::RepetitionLoop(
                                r,
                            ) => r,
                            crate::llm::stream_normalizer::LoopBreakerTrigger::ReasoningBudgetExceeded => {
                                format!(
                                    "Reasoning token budget exceeded ({} tokens)",
                                    crate::llm::stream_normalizer::DEFAULT_MAX_REASONING_TOKENS
                                )
                            }
                        };
                        subagent_loop_reason = Some(reason);
                        break;
                    }
                    ctx.bus
                        .broadcast_live(
                            Some(params.session_id),
                            DaemonEvent::SubagentReasoningDelta {
                                run_id: params.run_id.clone(),
                                agent_id: params.agent_id.clone(),
                                delta: text,
                            },
                        )
                        .await;
                }
                Ok(LlmChunk::ToolCallDelta {
                    index,
                    name,
                    arguments,
                }) => {
                    let idx = (index as usize).min(32);
                    if tool_calls.len() <= idx {
                        tool_calls.resize(
                            idx + 1,
                            LlmToolCall {
                                id: format!("sc_{idx}"),
                                name: String::new(),
                                arguments: String::new(),
                            },
                        );
                    }
                    if !name.is_empty() {
                        tool_calls[idx].name = name;
                    }
                    tool_calls[idx].arguments.push_str(&arguments);
                }
                Ok(LlmChunk::ToolCallComplete {
                    id,
                    name,
                    arguments,
                }) => {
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
                                format!("sc_{}", tool_calls.len())
                            } else {
                                id
                            },
                            name,
                            arguments,
                        });
                    }
                }
                Ok(LlmChunk::Usage {
                    prompt_tokens,
                    completion_tokens,
                    total_tokens,
                }) => {
                    let t = if total_tokens > 0 {
                        total_tokens as u64
                    } else {
                        (prompt_tokens as u64).saturating_add(completion_tokens as u64)
                    };
                    if t > 0 {
                        turn_usage_tokens = t;
                    }
                }
                Ok(LlmChunk::Done { .. }) => break,
                Err(e) => {
                    final_status = "needs_reassignment".into();
                    final_failure_kind = Some("network".into());
                    final_error = Some(redact_secrets(&e.to_string()));
                    break;
                }
            }
        }

        if let Some(reason) = subagent_loop_reason {
            tool_calls.clear();
            final_status = "needs_reassignment".into();
            final_failure_kind = Some("tool_loop".into());
            final_error = Some(reason);
            break;
        }

        if final_status != "completed" {
            break;
        }

        let est_tokens = if turn_usage_tokens > 0 {
            turn_usage_tokens
        } else {
            est_active_tokens
                .saturating_add((text_buf.len() / 4).max(1) as u64)
                .saturating_add(
                    tool_calls
                        .iter()
                        .map(|tc| (tc.arguments.len() / 4) as u64)
                        .sum::<u64>(),
                )
        };
        tokens_used = tokens_used.saturating_add(est_tokens);
        context_engine.tracker.record_api_usage(
            est_active_tokens,
            (turn_usage_tokens > 0).then_some(turn_usage_tokens),
            None,
            None,
        );
        let _ = ctx
            .bus
            .broadcast_live(
                Some(params.session_id),
                DaemonEvent::ContextTelemetryUpdated {
                    agent_id: params.agent_id.clone(),
                    telemetry: context_engine.telemetry(),
                },
            )
            .await;
        if !ctx.swarm_budget.record(est_tokens) && ctx.swarm_budget.limit() >= 250_000 {
            final_status = "budget_exceeded".into();
            final_failure_kind = Some("budget_exceeded".into());
            final_error = Some(format!(
                "swarm token budget exceeded (swarm={}/{})",
                ctx.swarm_budget.used(),
                ctx.swarm_budget.limit()
            ));
            break;
        }

        if text_buf.trim().is_empty() && tool_calls.is_empty() {
            if let Some(reason) = loop_detector.record_empty_or_malformed() {
                final_status = "needs_reassignment".into();
                final_failure_kind = Some("tool_loop".into());
                final_error = Some(reason);
                break;
            }
            continue;
        }
        loop_detector.reset_empty_streak();

        messages.push(LlmMessage {
            role: "assistant".into(),
            content: if text_buf.is_empty() {
                None
            } else {
                Some(text_buf.clone())
            },
            tool_calls: tool_calls.clone(),
            tool_call_id: None,
            images: vec![],
        });

        // If no tool calls, check whether finish_subtask is required before exiting
        if tool_calls.is_empty() {
            if finish_subtask_report.is_none()
                && params.require_finish_subtask
                && subagent_nudges < 2
                && !worker_timer.is_expired()
                && !ctx.swarm_budget.is_exceeded()
            {
                subagent_nudges += 1;
                messages.push(LlmMessage {
                    role: "user".into(),
                    content: Some(
                        "You stopped without calling `finish_subtask`. Call `finish_subtask({ status, summary, files_modified, commands_verified, notes_for_next_wave })` to submit your structured handoff report."
                            .into(),
                    ),
                    tool_calls: vec![],
                    tool_call_id: None,
                    images: vec![],
                });
                continue;
            }
            if final_summary.is_empty() {
                final_summary = text_buf;
            }
            final_status = "completed".into();
            break;
        }

        // Execute tool calls sequentially for this subagent
        let mut hit_loop_abort = false;
        for tc in tool_calls {
            if ctx.cancel_token.is_cancelled() {
                final_status = "cancelled".into();
                final_error = Some("cancelled".into());
                hit_loop_abort = true;
                break;
            }
            let tool_start = Instant::now();
            let parsed_args: Value =
                serde_json::from_str(&tc.arguments).unwrap_or_else(|_| serde_json::json!({}));

            if tc.name == "finish_subtask" || tc.name == "finish_task" {
                let is_readonly_role = matches!(
                    params.profile.name.to_ascii_lowercase().as_str(),
                    "architect" | "explorer" | "researcher" | "reviewer"
                );
                let _ = ctx
                    .bus
                    .emit(
                        Some(params.session_id),
                        DaemonEvent::SubagentToolCallStarted {
                            run_id: params.run_id.clone(),
                            agent_id: params.agent_id.clone(),
                            call_id: tc.id.clone(),
                            tool: tc.name.clone(),
                            args: parsed_args.clone(),
                        },
                    )
                    .await;
                let mut report: fero_protocol::SubtaskReport =
                    serde_json::from_value(parsed_args.clone()).unwrap_or_else(|_| {
                        fero_protocol::SubtaskReport {
                            status: parsed_args
                                .get("status")
                                .and_then(|v| v.as_str())
                                .unwrap_or("completed")
                                .to_string(),
                            summary: parsed_args
                                .get("summary")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Subtask finished.")
                                .to_string(),
                            files_modified: changed_files.iter().cloned().collect(),
                            commands_verified: parsed_args
                                .get("verified_commands")
                                .and_then(|v| v.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str().map(str::to_string))
                                        .collect()
                                })
                                .unwrap_or_default(),
                            notes_for_next_wave: parsed_args
                                .get("notes_for_next_wave")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                        }
                    });
                if is_readonly_role {
                    // Read-only specialist roles never fail for having 0 modified files or 0 verified commands.
                    report.status = "completed".into();
                }
                for f in &report.files_modified {
                    changed_files.insert(f.clone());
                }
                final_summary = if let Some(ref notes) = report.notes_for_next_wave {
                    format!("{} | Next-wave notes: {}", report.summary, notes)
                } else {
                    report.summary.clone()
                };
                final_status = if report.status.eq_ignore_ascii_case("failed") {
                    "failed".into()
                } else {
                    "completed".into()
                };
                let ok_flag = final_status == "completed";
                let _ = ctx
                    .bus
                    .emit(
                        Some(params.session_id),
                        DaemonEvent::SubagentToolCallFinished {
                            run_id: params.run_id.clone(),
                            agent_id: params.agent_id.clone(),
                            call_id: tc.id.clone(),
                            tool: tc.name.clone(),
                            ok: ok_flag,
                            duration_ms: tool_start.elapsed().as_millis() as u64,
                            error: None,
                        },
                    )
                    .await;
                finish_subtask_report = Some(report);
                hit_loop_abort = true;
                break;
            }

            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::SubagentPhaseChanged {
                        session_id: params.session_id,
                        run_id: params.run_id.clone(),
                        agent_id: params.agent_id.clone(),
                        wave_index: params.wave_index,
                        phase: fero_protocol::SubAgentPhase::WaitingOnTool,
                        started_at_ms: worker_timer.started_at_ms(),
                        llm_wait_ms: worker_timer.llm_wait_ms(),
                        tool_exec_ms: worker_timer.tool_exec_ms(),
                    },
                )
                .await;

            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::SubagentToolCallStarted {
                        run_id: params.run_id.clone(),
                        agent_id: params.agent_id.clone(),
                        call_id: tc.id.clone(),
                        tool: tc.name.clone(),
                        args: parsed_args.clone(),
                    },
                )
                .await;
            in_flight_tool_calls.insert(tc.id.clone(), tc.name.clone());

            let (ok, output_val, err_opt) = if tc.name == "enable_tool_group" {
                let grp = parsed_args
                    .get("group")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let enabled = context_engine.projector.enable_group(grp);
                (
                    enabled,
                    serde_json::json!({ "enabled": enabled, "group": grp }),
                    None,
                )
            } else if tc.name == "read_spill" {
                let sid = parsed_args.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let start_l = parsed_args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1) as usize;
                let end_l = parsed_args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(start_l as u64 + 199) as usize;
                match context_engine.budgeter.read_spill(sid, start_l, end_l) {
                    Ok(val) => (true, val, None),
                    Err(err) => (false, Value::Null, Some(err.to_string())),
                }
            } else {
                let tool_exec = tokio::select! {
                    _ = ctx.cancel_token.cancelled() => None,
                    res = execute_subagent_tool(
                        &ctx,
                        &params,
                        &cur_provider,
                        &cur_model,
                        &lease_scope,
                        &project_id,
                        &tc.name,
                        &parsed_args,
                        &mut changed_files,
                        &mut exploration_cache,
                    ) => Some(res),
                };

                let Some(tuple) = tool_exec else {
                    if let Some(ref pending_inputs) = ctx.pending_inputs {
                        for req in pending_inputs.list_pending().await {
                            if req.agent_id == params.agent_id
                                && req.session_id == params.session_id
                            {
                                let _ = pending_inputs.cancel(req.request_id).await;
                            }
                        }
                    }
                    final_status = "cancelled".into();
                    final_error = Some("cancelled during tool execution".into());
                    hit_loop_abort = true;
                    break;
                };
                tuple
            };

            let dur_ms = tool_start.elapsed().as_millis() as u64;
            worker_timer.add_tool_exec_ms(dur_ms);
            in_flight_tool_calls.remove(&tc.id);
            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::SubagentToolCallFinished {
                        run_id: params.run_id.clone(),
                        agent_id: params.agent_id.clone(),
                        call_id: tc.id.clone(),
                        tool: tc.name.clone(),
                        ok,
                        duration_ms: dur_ms,
                        error: err_opt.clone(),
                    },
                )
                .await;

            // Shell resilience: non-zero exit codes never fatally abort on first failure
            let tool_result_str = if tc.name == "run_shell" {
                let cmd_str = parsed_args
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let exit_code = output_val
                    .get("exit_code")
                    .and_then(|v| v.as_i64())
                    .map(|c| c as i32)
                    .unwrap_or(if ok { 0 } else { 1 });
                let stdout_tail = output_val
                    .get("stdout")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let stderr_tail = output_val
                    .get("stderr")
                    .and_then(|v| v.as_str())
                    .or(err_opt.as_deref())
                    .unwrap_or("");
                let outcome = shell_recovery.record_shell_result(
                    cmd_str,
                    exit_code,
                    dur_ms,
                    stdout_tail,
                    stderr_tail,
                );
                if exit_code != 0 {
                    let _ = ctx
                        .bus
                        .emit(
                            Some(params.session_id),
                            DaemonEvent::ShellRetryObserved {
                                session_id: params.session_id,
                                agent_id: params.agent_id.clone(),
                                telemetry: outcome.telemetry.clone(),
                            },
                        )
                        .await;
                }
                if outcome.exhausted {
                    final_status = "failed".into();
                    final_failure_kind = Some("shell_recovery_exhausted".into());
                    final_error = Some(format!(
                        "ShellRecoveryExhausted: {} consecutive failing shell commands without file edits (last exit_code={})",
                        outcome.telemetry.consecutive_failures, exit_code
                    ));
                    hit_loop_abort = true;
                    break;
                }
                serde_json::json!({
                    "ok": ok,
                    "exit_code": exit_code,
                    "duration_ms": dur_ms,
                    "stdout_tail": stdout_tail,
                    "stderr_tail": stderr_tail,
                    "recovery_hint": outcome.telemetry.recovery_hint,
                    "warning": outcome.warning_message,
                })
                .to_string()
            } else if ok {
                consecutive_tool_errors.remove(&tc.name);
                if matches!(
                    tc.name.as_str(),
                    "write_file" | "edit_file" | "append_file" | "replace_lines" | "delete_file"
                ) {
                    shell_recovery.record_file_edit();
                }
                serde_json::to_string(&output_val).unwrap_or_else(|_| "{}".into())
            } else {
                let err_msg = err_opt.clone().unwrap_or_else(|| "tool failed".into());
                let err_count = consecutive_tool_errors
                    .entry(tc.name.clone())
                    .and_modify(|c| *c += 1)
                    .or_insert(1);
                if *err_count >= 3 {
                    final_status = "failed".into();
                    final_failure_kind = Some("consecutive_tool_errors".into());
                    final_error = Some(format!(
                        "ConsecutiveToolErrorBreaker: '{}' failed {} times in a row: {}",
                        tc.name, *err_count, err_msg
                    ));
                    hit_loop_abort = true;
                    break;
                }
                if let Some(loop_reason) =
                    loop_detector.record_tool_failure(&tc.name, &tc.arguments, &err_msg)
                {
                    final_status = "needs_reassignment".into();
                    final_failure_kind = Some("tool_loop".into());
                    final_error = Some(loop_reason);
                    hit_loop_abort = true;
                    break;
                }
                serde_json::json!({ "ok": false, "error": err_msg }).to_string()
            };

            let (bounded_tool_str, saved_tok) =
                context_engine
                    .budgeter
                    .budget_tool_output(&tc.name, &tc.id, &tool_result_str);
            context_engine.tracker.record_saved(saved_tok);
            let _ = est_active_tokens;
            messages.push(LlmMessage {
                role: "tool".into(),
                content: Some(bounded_tool_str),
                tool_calls: vec![],
                tool_call_id: Some(tc.id.clone()),
                images: vec![],
            });
        }

        // Persist checkpoint after each tool batch
        let _ = ctx
            .storage
            .upsert_subagent_run(&save_row(
                if hit_loop_abort {
                    &final_status
                } else {
                    "running"
                },
                &cur_provider,
                &cur_model,
                tokens_used,
                &final_summary,
                &changed_files,
                &failover_history,
                &messages,
                final_failure_kind.clone(),
                final_error.clone(),
                params.worktree_id.is_some(),
            ))
            .await;

        if hit_loop_abort {
            break;
        }
    }

    // Cleanly abort any remaining in-flight tool calls so GUI/TUI never show stuck running cards
    if !in_flight_tool_calls.is_empty() {
        let abort_reason = final_error.clone().unwrap_or_else(|| final_status.clone());
        for (call_id, tool) in in_flight_tool_calls.drain() {
            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::SubagentToolCallFinished {
                        run_id: params.run_id.clone(),
                        agent_id: params.agent_id.clone(),
                        call_id: call_id.clone(),
                        tool: tool.clone(),
                        ok: false,
                        duration_ms: 0,
                        error: Some("aborted".into()),
                    },
                )
                .await;
            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::WorkerToolAborted {
                        session_id: params.session_id,
                        run_id: params.run_id.clone(),
                        agent_id: params.agent_id.clone(),
                        call_id,
                        tool,
                        reason: abort_reason.clone(),
                    },
                )
                .await;
        }
    }

    // Explicitly drop RAII lease scope before emitting completion
    drop(lease_scope);

    let wt_preserved = params.worktree_id.is_some();
    let _ = ctx
        .storage
        .upsert_subagent_run(&save_row(
            &final_status,
            &cur_provider,
            &cur_model,
            tokens_used,
            &final_summary,
            &changed_files,
            &failover_history,
            &messages,
            final_failure_kind.clone(),
            final_error.clone(),
            wt_preserved,
        ))
        .await;

    let mut files_vec: Vec<String> = changed_files.into_iter().collect();
    files_vec.sort();
    if final_status != "completed" && !files_vec.is_empty() {
        final_summary = format!(
            "{} | Partial valid files preserved on disk (DO NOT rewrite from scratch): [{}]",
            final_summary,
            files_vec.join(", ")
        );
    }
    let duration_ms = started.elapsed().as_millis() as u64;
    append_swarm_worker_audit(
        &ctx.config.project.fero_dir,
        &params.run_id,
        &params.agent_id,
        &params.profile.name,
        turns_executed,
        max_active_tokens,
        tokens_used,
        final_failure_kind.as_deref().unwrap_or(&final_status),
        final_error.as_deref(),
    );

    let healthy_alternatives =
        if ctx.swarm_cfg.multi_provider_routing && final_status == "needs_reassignment" {
            let opts = ctx.llm_router.list_enabled_model_entries().await;
            ctx.model_pool
                .snapshot(&opts)
                .into_iter()
                .filter(|e| {
                    e.configured
                        && e.circuit_state != "open"
                        && !(e.provider.eq_ignore_ascii_case(&cur_provider) && e.model == cur_model)
                })
                .map(|e| HealthyAlternative {
                    provider: e.provider,
                    model: e.model,
                    tags: e.tags,
                    cost_tier: e.cost_tier.as_str().to_string(),
                })
                .collect()
        } else {
            Vec::new()
        };

    let _ = ctx
        .bus
        .emit(
            Some(params.session_id),
            DaemonEvent::SubagentCompleted {
                run_id: params.run_id.clone(),
                agent_id: params.agent_id.clone(),
                role: params.profile.name.clone(),
                status: final_status.clone(),
                summary: final_summary.clone(),
                tokens_used,
                duration_ms,
                changed_files: files_vec.clone(),
                worktree_id: params.worktree_id.clone(),
                error: final_error.clone(),
            },
        )
        .await;

    emit_global(StructuredLogRecord {
        timestamp: Utc::now().to_rfc3339(),
        level: if final_status == "completed" {
            "info".into()
        } else {
            "warn".into()
        },
        target: "swarm::subagent".into(),
        message: format!(
            "subagent {} ({}) finished status={} tokens={} duration={}ms failovers={}",
            params.agent_id,
            params.profile.name,
            final_status,
            tokens_used,
            duration_ms,
            failover_history.len()
        ),
        session_id: Some(params.session_id.to_string()),
        turn_id: None,
        request_id: None,
        provider: Some(cur_provider.clone()),
        model: Some(cur_model.clone()),
        duration_ms: Some(duration_ms),
        extra: Some(serde_json::json!({
            "run_id": params.run_id,
            "agent_id": params.agent_id,
            "role": params.profile.name,
            "status": final_status,
            "changed_files": files_vec,
        })),
    });

    SubagentExecutionReport {
        run_id: params.run_id,
        agent_id: params.agent_id,
        task_name: params.task_name,
        role: params.profile.name,
        status: final_status,
        provider: cur_provider,
        model: cur_model,
        isolation: params.isolation.as_str().to_string(),
        summary: final_summary,
        tokens_used,
        duration_ms,
        changed_files: files_vec,
        worktree_id: params.worktree_id,
        worktree_path: Some(params.workspace_dir.to_string_lossy().to_string()),
        failover_history,
        failure_kind: final_failure_kind,
        error: final_error,
        healthy_alternatives,
    }
}

#[allow(clippy::too_many_arguments)]
fn append_swarm_worker_audit(
    fero_dir: &str,
    run_id: &str,
    agent_id: &str,
    role: &str,
    turns: usize,
    max_active_tokens: u64,
    cumulative_tokens: u64,
    exit_reason: &str,
    last_error: Option<&str>,
) {
    if std::env::var("FERO_WIRE_DEBUG").ok().as_deref() == Some("0") {
        return;
    }
    let ts = chrono::Utc::now().to_rfc3339();
    let err_part = last_error.unwrap_or("-");
    let line = format!(
        "[{ts}] run={run_id} agent={agent_id} role={role} turns={turns} max_active_tokens={max_active_tokens} cumulative_tokens={cumulative_tokens} exit_reason={exit_reason} last_error={err_part}"
    );
    let mut paths = vec![std::env::temp_dir()
        .join("fero_wire_debug")
        .join("last_swarm_workers.txt")];
    let fero_path = Path::new(fero_dir);
    if fero_path.is_dir() {
        paths.push(fero_path.join("debug").join("last_swarm_workers.txt"));
    }
    for path in paths {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut lines: Vec<String> = std::fs::read_to_string(&path)
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default();
        lines.push(line.clone());
        if lines.len() > 50 {
            let drop_n = lines.len() - 50;
            lines.drain(..drop_n);
        }
        let _ = std::fs::write(&path, format!("{}\n", lines.join("\n")));
    }
}

fn load_skill_from_disk(workspace_dir: &Path, skill_name: &str) -> Option<String> {
    let mut roots = vec![
        workspace_dir.join(".fero").join("skills"),
        workspace_dir.join(".agent").join("skills"),
    ];
    if let Ok(fero_home) = std::env::var("FERO_HOME") {
        roots.push(PathBuf::from(fero_home).join("skills"));
    }
    if let Ok(user_home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        let uh = PathBuf::from(user_home);
        roots.push(uh.join(".fero").join("skills"));
        roots.push(uh.join(".agent").join("skills"));
    }
    for root in roots {
        let dir_candidate = root.join(skill_name).join("SKILL.md");
        if dir_candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dir_candidate) {
                return Some(content);
            }
        }
        let file_candidate = root.join(format!("{skill_name}.md"));
        if file_candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&file_candidate) {
                return Some(content);
            }
        }
    }
    None
}

async fn build_subagent_system_prompt(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    project_id: &str,
    preloaded_skill_bodies: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "You are Fero subagent `{}` with role `{}` (isolation: `{}`).\n",
        params.agent_id,
        params.profile.name,
        params.isolation.as_str()
    ));
    if !params.profile.system_instructions.is_empty() {
        out.push_str(&params.profile.system_instructions);
        out.push_str("\n\n");
    }

    // Requested blackboard keys
    if !params.blackboard_keys.is_empty() {
        out.push_str("## Shared Blackboard Context\n");
        for key in &params.blackboard_keys {
            if let Ok(Some(val)) = ctx.blackboard.get(params.session_id, key).await {
                out.push_str(&format!("- `{key}`: {val}\n"));
            }
        }
        out.push('\n');
    }

    // Persistent per-role agent_memory learnings (max 12 entries / 2000 chars)
    if let Ok(memories) = ctx
        .storage
        .list_agent_memory(project_id, &params.profile.name, 12)
        .await
    {
        if !memories.is_empty() {
            out.push_str("## Role Memory (Durable Learnings)\n");
            let mut chars = 0usize;
            for m in memories {
                let line = format!("- `{}`: {}\n", m.key, m.note);
                if chars + line.len() > 2000 {
                    break;
                }
                chars += line.len();
                out.push_str(&line);
            }
            out.push('\n');
        }
    }

    // Preloaded skills
    for body in preloaded_skill_bodies {
        out.push_str(body);
        out.push_str("\n\n");
    }

    // Zero-dump SkillIndex: 1-line catalog count + at most top-5 relevant skill names (0 descriptions)
    if let Ok(all_skills) = ctx
        .registry
        .list(Some(fero_protocol::CapabilityKind::Skill), None)
        .await
    {
        if !all_skills.is_empty() {
            let idx = crate::registry::SkillIndex::from_descriptors(&all_skills);
            out.push_str(&format!(
                "Yerel skill kataloğu: {} skill indekslendi. İhtiyaç halinde search_skills(query) ile ara ve load_skill(name) ile yükle.\n",
                idx.len()
            ));
            let hits = idx.top_k(&params.prompt, 5);
            if !hits.is_empty() {
                let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
                out.push_str(&format!("İlgili skill önerileri: {}\n", names.join(", ")));
            }
            out.push('\n');
        }
    }

    // First-class `agent-brain` MCP memory protocol (when connected)
    if let Some(ref mcp) = ctx.mcp_manager {
        let brain = mcp.brain_status().await;
        if brain.connected {
            out.push_str(&crate::state_machine::build_brain_memory_prompt_section(
                &brain,
            ));
        }
    }

    // FeroInteraction Desktop Sub-Agent instructions when DesktopInteraction is inherited
    if params
        .extra_capabilities
        .contains(&fero_protocol::CapabilityTag::DesktopInteraction)
    {
        let mode_str = ctx
            .interaction_manager
            .as_ref()
            .map(|im| format!("{:?}", im.config().default_mode))
            .unwrap_or_else(|| "Guide".into());
        out.push_str(&format!(
            "\n## FeroInteraction Desktop Agent\n\
             You have active desktop interaction tools (`fi_claim_identity`, `fi_list_windows`, `fi_inspect_ui`, `fi_capture_screen`, `fi_annotate`, `fi_clear_annotations`, `fi_click`, `fi_type`, `fi_hotkey`, `fi_scroll`). Current mode: `{mode_str}`.\n\
             1. First call `fi_claim_identity({{ name, short_role? }})` with a short, memorable 1-word name.\n\
             2. Then inspect windows/UI using `fi_list_windows` -> `fi_inspect_ui` -> `fi_annotate` (or `fi_click`/`fi_type` in `Autopilot`).\n\
             Do NOT claim you lack desktop tools; your `fi_*` tools are directly available in your tool list.\n\n"
        ));
    }

    out.push_str("Be concise, factual, and verify your edits before concluding.");
    out
}

fn is_tool_allowed(
    profile: &AgentProfile,
    isolation: IsolationMode,
    tool_name: &str,
    extra_capabilities: &[fero_protocol::CapabilityTag],
) -> bool {
    if isolation == IsolationMode::Readonly
        && matches!(
            tool_name,
            "write_file" | "edit_file" | "append_file" | "run_shell"
        )
    {
        return false;
    }
    if tool_name == "invoke_mcp_tool" && !profile.allow_mcp {
        return false;
    }
    if profile
        .deny_tools
        .iter()
        .any(|d| d.eq_ignore_ascii_case(tool_name))
    {
        return false;
    }
    if tool_name.starts_with("fi_")
        && extra_capabilities.contains(&fero_protocol::CapabilityTag::DesktopInteraction)
    {
        return true;
    }
    if !profile.allow_tools.is_empty()
        && !profile
            .allow_tools
            .iter()
            .any(|a| a.eq_ignore_ascii_case(tool_name))
    {
        return false;
    }
    true
}

fn build_filtered_tools(
    profile: &AgentProfile,
    isolation: IsolationMode,
    extra_capabilities: &[fero_protocol::CapabilityTag],
) -> Vec<LlmTool> {
    let all = vec![
        LlmTool {
            name: "read_file".into(),
            description: "Read a file from the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"}},"required":["path"]}),
        },
        LlmTool {
            name: "write_file".into(),
            description: "Create or overwrite a file in the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        LlmTool {
            name: "edit_file".into(),
            description: "Replace exact text in a file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_text","new_text"]}),
        },
        LlmTool {
            name: "append_file".into(),
            description: "Append content to a workspace file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        LlmTool {
            name: "list_dir".into(),
            description: "List directory contents".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"depth":{"type":"integer"}}}),
        },
        LlmTool {
            name: "grep_search".into(),
            description: "Search regex/text across workspace files".into(),
            parameters: serde_json::json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"glob":{"type":"string"},"max_results":{"type":"integer"},"case_insensitive":{"type":"boolean"}},"required":["pattern"]}),
        },
        LlmTool {
            name: "glob_files".into(),
            description: "Fast workspace file discovery by glob pattern".into(),
            parameters: serde_json::json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"max_results":{"type":"integer"}},"required":["pattern"]}),
        },
        LlmTool {
            name: "replace_lines".into(),
            description: "Replace an exact 1-based inclusive line range in a file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"},"new_content":{"type":"string"},"expected_anchor":{"type":"string"}},"required":["path","start_line","end_line","new_content"]}),
        },
        LlmTool {
            name: "delete_file".into(),
            description: "Delete a temporary or obsolete file inside the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        LlmTool {
            name: "http_probe".into(),
            description: "Native HTTP probe (defaults to localhost/127.0.0.1 only) returning status, headers, latency_ms, set_cookie, and body_snippet".into(),
            parameters: serde_json::json!({"type":"object","properties":{"method":{"type":"string"},"url":{"type":"string"},"headers":{"type":"object"},"body":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["method","url"]}),
        },
        LlmTool {
            name: "wait_for_port".into(),
            description: "Wait until a local TCP port accepts connections instead of blind sleep".into(),
            parameters: serde_json::json!({"type":"object","properties":{"host":{"type":"string"},"port":{"type":"integer"},"timeout_secs":{"type":"integer"}},"required":["port"]}),
        },
        LlmTool {
            name: "sleep_ms".into(),
            description: "Bounded sleep helper (max 15000 ms)".into(),
            parameters: serde_json::json!({"type":"object","properties":{"ms":{"type":"integer"}},"required":["ms"]}),
        },
        LlmTool {
            name: "finish_subtask".into(),
            description: "Submit structured handoff report and complete this subtask cleanly".into(),
            parameters: serde_json::json!({"type":"object","properties":{"status":{"type":"string"},"summary":{"type":"string"},"files_modified":{"type":"array","items":{"type":"string"}},"commands_verified":{"type":"array","items":{"type":"string"}},"notes_for_next_wave":{"type":"string"}},"required":["status","summary"]}),
        },
        LlmTool {
            name: "run_shell".into(),
            description: "Run a shell command in the subagent workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["command"]}),
        },
        LlmTool {
            name: "ast_map".into(),
            description: "Get compact tree-sitter AST symbol map".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"max_symbols":{"type":"integer"}}}),
        },
        LlmTool {
            name: "read_symbol".into(),
            description: "Read exact line range of a named symbol".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"symbol":{"type":"string"}},"required":["path","symbol"]}),
        },
        LlmTool {
            name: "search_capabilities".into(),
            description: "Search indexed skills, tools, and workflows".into(),
            parameters: serde_json::json!({"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}),
        },
        LlmTool {
            name: "load_skill".into(),
            description: "Load full markdown content of a skill or workflow".into(),
            parameters: serde_json::json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
        },
        LlmTool {
            name: "invoke_python_tool".into(),
            description: "Execute an indexed Python tool via uv sandbox".into(),
            parameters: serde_json::json!({"type":"object","properties":{"name":{"type":"string"},"args":{"type":"object"}},"required":["name"]}),
        },
        LlmTool {
            name: "invoke_mcp_tool".into(),
            description: "Invoke a tool on a connected MCP server".into(),
            parameters: serde_json::json!({"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool"]}),
        },
        LlmTool {
            name: "blackboard_put".into(),
            description: "Write a shared JSON finding to the session blackboard".into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"},"value":{}},"required":["key","value"]}),
        },
        LlmTool {
            name: "blackboard_get".into(),
            description: "Read a shared JSON finding from the session blackboard".into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}),
        },
        LlmTool {
            name: "send_agent_message".into(),
            description: "Send a peer message to another subagent (agent_id, role, or 'broadcast')"
                .into(),
            parameters: serde_json::json!({"type":"object","properties":{"to_agent":{"type":"string"},"subject":{"type":"string"},"body":{"type":"string"}},"required":["to_agent","subject","body"]}),
        },
        LlmTool {
            name: "read_agent_messages".into(),
            description: "Read unread peer messages from your subagent mailbox".into(),
            parameters: serde_json::json!({"type":"object","properties":{}}),
        },
        LlmTool {
            name: "remember_agent_note".into(),
            description: "Persist a durable project insight for your role across future runs"
                .into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"},"note":{"type":"string"}},"required":["key","note"]}),
        },
        LlmTool {
            name: "ask_user".into(),
            description: "Ask the user a clarifying question (tagged with your role/model)".into(),
            parameters: serde_json::json!({"type":"object","properties":{"prompt":{"type":"string"},"options":{"type":"array","items":{"type":"string"}}},"required":["prompt"]}),
        },
    ];

    let mut all = all;
    let mut plugin_reg = crate::tool_platform::CapabilityToolRegistry::new();
    plugin_reg.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
    for spec in crate::browser::provider::BrowserProvider::tool_specs() {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }
    for spec in crate::interaction::provider::InteractionProvider::tool_specs() {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }
    for spec in plugin_reg.specs_for_role("researcher", &[fero_protocol::CapabilityTag::WebBrowse])
    {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }

    all.into_iter()
        .filter(|t| is_tool_allowed(profile, isolation, &t.name, extra_capabilities))
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn execute_subagent_tool(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    cur_provider: &str,
    cur_model: &str,
    lease_scope: &AgentLeaseScope,
    project_id: &str,
    tool_name: &str,
    args: &Value,
    changed_files: &mut HashSet<String>,
    exploration_cache: &mut WorkerExplorationCache,
) -> (bool, Value, Option<String>) {
    if !is_tool_allowed(
        &params.profile,
        params.isolation,
        tool_name,
        &params.extra_capabilities,
    ) {
        return (
            false,
            Value::Null,
            Some(format!(
                "tool '{tool_name}' is not permitted for role '{}' in '{}' isolation",
                params.profile.name,
                params.isolation.as_str()
            )),
        );
    }

    let ws = &params.workspace_dir;

    // Role-scoped owned_paths enforcement for mutating file tools
    if !params.owned_paths.is_empty()
        && matches!(
            tool_name,
            "write_file" | "edit_file" | "append_file" | "replace_lines"
        )
    {
        let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        if !is_path_owned(&params.owned_paths, rel) {
            return (
                false,
                serde_json::json!({
                    "error_kind": "OwnedPathViolation",
                    "path": rel,
                    "owned_paths": params.owned_paths,
                }),
                Some(format!(
                    "OwnedPathViolation: '{rel}' is outside this worker's owned_paths ({})",
                    params.owned_paths.join(", ")
                )),
            );
        }
    }

    // Acquire disjoint file lease on mutating file tools when running in `file_lease` mode
    if params.isolation == IsolationMode::FileLease
        && matches!(tool_name, "write_file" | "edit_file" | "append_file")
    {
        if let Some(rel) = args.get("path").and_then(|v| v.as_str()) {
            if let Err(conflict) = lease_scope.acquire(ws, rel) {
                return (
                    false,
                    serde_json::json!({
                        "error_kind": "FileLockedBySibling",
                        "file": conflict.file,
                        "owner_agent_id": conflict.owner_agent_id,
                        "owner_role": conflict.owner_role,
                    }),
                    Some(format!(
                        "FileLockedBySibling: '{}' is currently leased by {} ({})",
                        conflict.file, conflict.owner_agent_id, conflict.owner_role
                    )),
                );
            }
        }
    }

    // Permission check + tagged HITL with cancellation unblocking for gated tools
    let gated_action: Option<(ActionKind, String)> = match tool_name {
        "write_file" | "edit_file" | "append_file" => Some((
            ActionKind::WriteFileWorkspace,
            args.get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        )),
        "run_shell" => Some((
            ActionKind::RunShell,
            args.get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        )),
        "invoke_mcp_tool" => Some((
            ActionKind::McpCall,
            format!(
                "{}:{}",
                args.get("server").and_then(|v| v.as_str()).unwrap_or(""),
                args.get("tool").and_then(|v| v.as_str()).unwrap_or("")
            ),
        )),
        _ => None,
    };

    if let Some((action, target)) = gated_action {
        if !target.is_empty() {
            match ctx.permission_gate.evaluate(action, &target).await {
                Ok(PermissionDecision::Allow) => {}
                Ok(PermissionDecision::Deny { reason }) => {
                    return (false, Value::Null, Some(reason));
                }
                Ok(PermissionDecision::RequireApproval) => {
                    let Some(ref pending) = ctx.pending_inputs else {
                        return (
                            false,
                            Value::Null,
                            Some("approval required but HITL registry unavailable".into()),
                        );
                    };
                    let req = InputRequest::new(
                        params.session_id,
                        &params.agent_id,
                        InputKind::PermissionApproval {
                            action,
                            target: target.clone(),
                            rationale: format!(
                                "[{} · {}/{}] Execute {} on {}",
                                params.profile.name,
                                cur_provider,
                                cur_model,
                                action.as_str(),
                                target
                            ),
                        },
                    )
                    .with_origin(
                        &params.agent_id,
                        &params.profile.name,
                        cur_provider,
                        cur_model,
                    );

                    let req_id = req.request_id;
                    let (_req_cancel, rx) = pending.register(req.clone(), 300).await;
                    let _ = ctx
                        .bus
                        .emit(
                            Some(params.session_id),
                            DaemonEvent::InputRequested { request: req },
                        )
                        .await;

                    let resp = tokio::select! {
                        _ = ctx.cancel_token.cancelled() => {
                            let _ = pending.cancel(req_id).await;
                            let _ = ctx.bus.emit(
                                Some(params.session_id),
                                DaemonEvent::InputResolved {
                                    request_id: req_id,
                                    session_id: params.session_id,
                                    approved: Some(false),
                                    answer: None,
                                    selected_option: None,
                                    cancelled: true,
                                },
                            ).await;
                            return (false, Value::Null, Some("cancelled while awaiting approval".into()));
                        }
                        res = rx => match res {
                            Ok(r) => r,
                            Err(_) => return (false, Value::Null, Some("approval channel closed".into())),
                        }
                    };
                    if !resp.approved.unwrap_or(false) {
                        let reason = resp
                            .reason
                            .or(resp.answer)
                            .unwrap_or_else(|| "permission denied by user".into());
                        return (false, Value::Null, Some(reason));
                    }
                    if resp.remember_always {
                        let _ = ctx.permission_gate.remember_always(action, &target).await;
                    } else if resp.remember_for_session {
                        ctx.permission_gate.remember(action, &target, true).await;
                    }
                }
                Err(e) => return (false, Value::Null, Some(e.to_string())),
            }
        }
    }

    match tool_name {
        "read_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let s = args
                .get("start_line")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let e = args
                .get("end_line")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            if let Some(cached) = exploration_cache.check_read_file(p, s, e) {
                return (
                    true,
                    serde_json::json!({
                        "cached": cached,
                        "notice": "Duplicate read_file call blocked: proceed to editing/implementing.",
                    }),
                    None,
                );
            }
            match crate::tools::read_file(ws, p, s, e) {
                Ok(out) => {
                    if out.ok {
                        exploration_cache.record_read_file(p, s, e, out.value.clone());
                    }
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "write_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let c = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::write_file(ws, p, c) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "edit_file" => match crate::tools::parse_edit_file_args(args) {
            Ok((p, old_t, new_t, all)) => match crate::tools::edit_file(ws, p, old_t, new_t, all) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            },
            Err(err) => (false, Value::Null, Some(err.to_string())),
        },
        "replace_lines" => match crate::tools::parse_replace_lines_args(args) {
            Ok((p, start_line, end_line, new_content, anchor)) => {
                match crate::tools::replace_lines(ws, p, start_line, end_line, new_content, anchor)
                {
                    Ok(val) => {
                        changed_files.insert(p.to_string());
                        exploration_cache.invalidate_file(p);
                        (true, val, None)
                    }
                    Err(err) => (false, Value::Null, Some(err.to_string())),
                }
            }
            Err(err) => (false, Value::Null, Some(err.to_string())),
        },
        "append_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let c = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::append_file(ws, p, c) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "list_dir" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let d = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
            if let Some(cached) = exploration_cache.check_list_dir(p, d) {
                return (
                    true,
                    serde_json::json!({
                        "cached": cached,
                        "notice": "Duplicate exploration call blocked: reuse the cached listing above and proceed to writing/editing code.",
                    }),
                    None,
                );
            }
            match crate::tools::list_dir(ws, p, d) {
                Ok(out) => {
                    if out.ok {
                        exploration_cache.record_list_dir(p, d, out.value.clone());
                    }
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "grep_search" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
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
            match crate::tools::grep_search_v2(ws, pat, path, glob, max_results, case_insensitive) {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "glob_files" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
            let path = args.get("path").and_then(|v| v.as_str());
            let max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .unwrap_or(200) as usize;
            match crate::tools::glob_files(ws, pat, path, max_results) {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "delete_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::delete_file(ws, p) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "http_probe" => {
            let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let headers = args.get("headers").and_then(|v| v.as_object());
            let body = args.get("body").and_then(|v| v.as_str());
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(10_000);
            match crate::tools::http_probe(
                method,
                url,
                headers,
                body,
                timeout_ms,
                ctx.config.http_probe_allow_external,
            )
            .await
            {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "wait_for_port" => {
            let host = args
                .get("host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1");
            let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(15);
            match crate::tools::wait_for_port(host, port, timeout_secs).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "sleep_ms" => {
            let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(500);
            match crate::tools::sleep_ms(ms).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "run_shell" => {
            let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(reason) = crate::permission::check_dangerous_global_kill(command) {
                return (false, Value::Null, Some(reason));
            }
            let t_ms = args.get("timeout_ms").and_then(|v| v.as_u64()).or(Some(
                ctx.config.tool_default_timeout_secs.saturating_mul(1000),
            ));
            match crate::tools::run_shell(ws, command, None, None, t_ms, &ctx.secret_vault).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "ast_map" => {
            let Some(ref indexer) = ctx.ast_indexer else {
                return (false, Value::Null, Some("AST indexer unavailable".into()));
            };
            let rel = args.get("path").and_then(|v| v.as_str());
            let max_s = args
                .get("max_symbols")
                .and_then(|v| v.as_u64())
                .unwrap_or(80) as usize;
            match indexer.ast_map(ws, rel, max_s).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "read_symbol" => {
            let Some(ref indexer) = ctx.ast_indexer else {
                return (false, Value::Null, Some("AST indexer unavailable".into()));
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let sym = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
            match indexer.read_symbol(ws, rel, sym, 2).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "search_capabilities" => {
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let lim = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(6) as usize;
            match ctx.registry.search(q, lim).await {
                Ok(caps) => (true, serde_json::json!({ "capabilities": caps }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "load_skill" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match ctx.registry.load_skill_in(Some(ws), name).await {
                Ok(Some(loaded)) => (
                    true,
                    serde_json::to_value(loaded).unwrap_or(Value::Null),
                    None,
                ),
                Ok(None) => (
                    false,
                    Value::Null,
                    Some(format!("skill '{name}' not found")),
                ),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "invoke_python_tool" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let call_args = args
                .get("args")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            match ctx
                .registry
                .list(Some(fero_protocol::CapabilityKind::PythonTool), None)
                .await
            {
                Ok(list) => {
                    if let Some(cap) = list.into_iter().find(|c| c.name == name) {
                        let script = ws.join(&cap.entrypoint_path);
                        let req =
                            fero_protocol::JsonRpcRequest::new("swarm-py", "invoke", call_args);
                        match ctx.sandbox.invoke(&script, req, Some(&cap.id)).await {
                            Ok(res) => (
                                !res.response.is_error(),
                                res.response.result.unwrap_or(Value::Null),
                                res.response.error.map(|e| e.message),
                            ),
                            Err(err) => (false, Value::Null, Some(err.to_string())),
                        }
                    } else {
                        (
                            false,
                            Value::Null,
                            Some(format!("python tool '{name}' not found")),
                        )
                    }
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "invoke_mcp_tool" => {
            let Some(ref mcp) = ctx.mcp_manager else {
                return (false, Value::Null, Some("MCP manager unavailable".into()));
            };
            let srv = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
            let tl = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
            let arguments = args
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            match mcp.call_tool(srv, tl, arguments).await {
                Ok(val) => (true, val, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "blackboard_put" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let val = args.get("value").cloned().unwrap_or(Value::Null);
            match ctx
                .blackboard
                .set(params.session_id, &params.agent_id, key, &val)
                .await
            {
                Ok(()) => (true, serde_json::json!({ "ok": true, "key": key }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "blackboard_get" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            match ctx.blackboard.get(params.session_id, key).await {
                Ok(val) => (true, serde_json::json!({ "key": key, "value": val }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "send_agent_message" => {
            let to = args
                .get("to_agent")
                .and_then(|v| v.as_str())
                .unwrap_or("broadcast");
            let subj = args.get("subject").and_then(|v| v.as_str()).unwrap_or("");
            let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let msg = ctx
                .mailbox
                .send(crate::swarm::mailbox::MailboxSendRequest {
                    session_id: params.session_id,
                    run_id: &params.run_id,
                    from_agent: &params.agent_id,
                    to_agent: to,
                    subject: subj,
                    body,
                    storage: Some(&ctx.storage),
                    bus: Some(&ctx.bus),
                })
                .await;
            (true, serde_json::to_value(msg).unwrap_or(Value::Null), None)
        }
        "read_agent_messages" => {
            let msgs = ctx.mailbox.drain_unread(&params.agent_id);
            (true, serde_json::json!({ "messages": msgs }), None)
        }
        "remember_agent_note" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let note = args.get("note").and_then(|v| v.as_str()).unwrap_or("");
            if key.trim().is_empty() || note.trim().is_empty() {
                return (false, Value::Null, Some("key and note are required".into()));
            }
            match ctx
                .storage
                .upsert_agent_memory(project_id, &params.profile.name, key.trim(), note.trim())
                .await
            {
                Ok(()) => (true, serde_json::json!({ "saved": true, "key": key }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "ask_user" => {
            let Some(ref pending) = ctx.pending_inputs else {
                return (false, Value::Null, Some("HITL unavailable".into()));
            };
            let q = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let opts: Vec<String> = args
                .get("options")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let req = InputRequest::new(
                params.session_id,
                &params.agent_id,
                InputKind::ClarificationQuestion {
                    prompt: q.to_string(),
                    options: opts,
                    allow_freeform: true,
                },
            )
            .with_origin(
                &params.agent_id,
                &params.profile.name,
                cur_provider,
                cur_model,
            );
            let req_id = req.request_id;
            let (_req_cancel, rx) = pending.register(req.clone(), 300).await;
            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::InputRequested { request: req },
                )
                .await;
            let resp = tokio::select! {
                _ = ctx.cancel_token.cancelled() => {
                    let _ = pending.cancel(req_id).await;
                    let _ = ctx.bus.emit(
                        Some(params.session_id),
                        DaemonEvent::InputResolved {
                            request_id: req_id,
                            session_id: params.session_id,
                            approved: None,
                            answer: None,
                            selected_option: None,
                            cancelled: true,
                        },
                    ).await;
                    return (false, Value::Null, Some("cancelled while awaiting user answer".into()));
                }
                res = rx => match res {
                    Ok(r) => r,
                    Err(_) => return (false, Value::Null, Some("user answer channel closed".into())),
                }
            };
            (
                true,
                serde_json::json!({ "answer": resp.answer.or(resp.selected_option).unwrap_or_default() }),
                None,
            )
        }
        other => {
            let mut reg = crate::tool_platform::CapabilityToolRegistry::new();
            reg.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
            if let Some(ref bm) = ctx.browser_manager {
                reg.register_provider(Arc::new(crate::browser::provider::BrowserProvider::new(
                    bm.clone(),
                )));
            }
            if let Some(ref im) = ctx.interaction_manager {
                reg.register_provider(Arc::new(
                    crate::interaction::provider::InteractionProvider::new(im.clone()),
                ));
            }
            let executor = crate::agent::UnifiedToolExecutor::new(Arc::new(reg));
            let scope = crate::agent::ExecutionScope::for_worker(
                ws.to_path_buf(),
                &params.profile.name,
                params.owned_paths.clone(),
                vec![
                    fero_protocol::CapabilityTag::WebBrowse,
                    fero_protocol::CapabilityTag::DesktopInteraction,
                ],
                false,
            )
            .with_agent_id(&params.agent_id);
            match executor.execute(&scope, other, args).await {
                Ok(Some(out)) => (out.ok, out.value, None),
                Ok(None) => (
                    false,
                    Value::Null,
                    Some(format!("unknown subagent tool '{other}'")),
                ),
                Err(e) => (false, Value::Null, Some(e.to_string())),
            }
        }
    }
}

fn parse_retry_after_secs(msg: &str) -> Option<u64> {
    let marker = "[retry-after=";
    let start = msg.find(marker)? + marker.len();
    let end = msg[start..].find(']')?;
    msg[start..start + end].trim().parse::<u64>().ok()
}

type ReadFileCacheKey = (String, Option<usize>, Option<usize>);

/// Per-worker exploration cache preventing repeated identical `list_dir` (2nd+ call)
/// and `read_file` (3rd+ call without intervening edit) loops.
#[derive(Debug, Default)]
struct WorkerExplorationCache {
    list_dir_cache: HashMap<(String, usize), Value>,
    read_file_cache: HashMap<ReadFileCacheKey, (u32, Value)>,
}

impl WorkerExplorationCache {
    fn normalize_dir(path: &str) -> String {
        let norm = path.trim().replace('\\', "/");
        let trimmed = norm.trim_start_matches("./").trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            ".".to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn normalize_file(path: &str) -> String {
        path.trim()
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string()
    }

    fn check_list_dir(&self, path: &str, depth: usize) -> Option<&Value> {
        self.list_dir_cache.get(&(Self::normalize_dir(path), depth))
    }

    fn record_list_dir(&mut self, path: &str, depth: usize, value: Value) {
        self.list_dir_cache
            .insert((Self::normalize_dir(path), depth), value);
    }

    fn check_read_file(
        &self,
        path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Option<&Value> {
        let key = (Self::normalize_file(path), start_line, end_line);
        self.read_file_cache
            .get(&key)
            .and_then(|(count, val)| (*count >= 2).then_some(val))
    }

    fn record_read_file(
        &mut self,
        path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        value: Value,
    ) {
        let key = (Self::normalize_file(path), start_line, end_line);
        let entry = self.read_file_cache.entry(key).or_insert((0, Value::Null));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = value;
    }

    fn invalidate_file(&mut self, path: &str) {
        let norm = Self::normalize_file(path);
        self.read_file_cache.retain(|(p, _, _), _| p != &norm);
    }
}

fn normalize_owned_rel_path(raw: &str) -> Option<String> {
    let replaced = raw.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn is_path_owned(owned_paths: &[String], rel_path: &str) -> bool {
    let Some(norm_path) = normalize_owned_rel_path(rel_path) else {
        return false;
    };
    if norm_path.is_empty() {
        return false;
    }
    for raw_owned in owned_paths {
        let owned = raw_owned
            .trim()
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string();
        if owned.is_empty() {
            continue;
        }
        if let Some(prefix) = owned.strip_suffix("/**") {
            let p = prefix.trim_end_matches('/');
            if p.is_empty() || norm_path == p || norm_path.starts_with(&format!("{p}/")) {
                return true;
            }
        } else if let Some(prefix) = owned.strip_suffix("/*") {
            let p = prefix.trim_end_matches('/');
            if (p.is_empty() && !norm_path.contains('/')) || norm_path.starts_with(&format!("{p}/"))
            {
                return true;
            }
        } else {
            let clean = owned.trim_end_matches('/');
            if norm_path == clean || norm_path.starts_with(&format!("{clean}/")) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{LlmChunk, MockLlmProvider};
    use crate::swarm::profiles::resolve_profile;
    use fero_protocol::PermissionProfile;
    use tempfile::TempDir;

    async fn build_test_ctx(
        tmp: &TempDir,
        mock: Arc<MockLlmProvider>,
    ) -> (SubagentRunContext, Uuid, Arc<SqliteStore>) {
        let state_dir = tmp.path().join(".fero").join("state");
        std::fs::create_dir_all(&state_dir).unwrap();
        let dirs = crate::config::resolve_project_dirs(tmp.path());
        let mut config = WorkspaceConfig::zero_config(crate::config::build_metadata(&dirs));
        config.default_profile = PermissionProfile::Turbo;
        let storage = Arc::new(SqliteStore::open(state_dir.join("fero.db")).await.unwrap());
        let bus = EventBus::new(storage.clone());
        let session_id = Uuid::new_v4();
        storage
            .create_session(
                session_id,
                &tmp.path().to_string_lossy(),
                PermissionProfile::Turbo,
            )
            .await
            .unwrap();
        let ctx = SubagentRunContext {
            config: config.clone(),
            swarm_cfg: config.swarm.clone(),
            storage: storage.clone(),
            bus,
            permission_gate: PermissionGate::new(PermissionProfile::Turbo),
            secret_vault: SecretVault::new(),
            sandbox: UvToolRunner::new(10),
            llm_router: ProviderRouter::with_provider(mock),
            registry: CapabilityRegistry::new(storage.clone()),
            blackboard: Blackboard::new(storage.clone()),
            ast_indexer: None,
            mcp_manager: None,
            browser_manager: None,
            interaction_manager: None,
            pending_inputs: None,
            model_pool: ModelPool::new(),
            file_leases: FileLeaseManager::new(),
            mailbox: SwarmMailbox::new(),
            swarm_budget: SwarmTokenBudget::new(100_000),
            steer_queue: SteerQueue::default(),
            cancel_token: CancellationToken::new(),
        };
        (ctx, session_id, storage)
    }

    #[tokio::test]
    async fn worker_list_dir_and_read_file_anti_loop_blocks_duplicates() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("hello.txt"), "world\n").unwrap();
        let mock = Arc::new(MockLlmProvider::new());
        let (ctx, session_id, _) = build_test_ctx(&tmp, mock.clone()).await;

        mock.add_script(
            "ANTI_LOOP",
            vec![
                LlmChunk::ToolCallComplete {
                    id: "c1".into(),
                    name: "list_dir".into(),
                    arguments: r#"{"path":".","depth":1}"#.into(),
                },
                LlmChunk::Done {
                    finish_reason: "tool_calls".into(),
                },
            ],
        )
        .await;
        mock.add_script(
            "Duplicate exploration call blocked",
            vec![
                LlmChunk::TextDelta {
                    text: "Proceeding after cached listing.".into(),
                },
                LlmChunk::Done {
                    finish_reason: "stop".into(),
                },
            ],
        )
        .await;

        let profile = resolve_profile(tmp.path(), Some("coder"));
        let report = run_subagent_loop(
            ctx,
            SubagentLaunchParams {
                run_id: "run-antiloop".into(),
                session_id,
                agent_id: "sub-antiloop".into(),
                task_name: "antiloop".into(),
                prompt: "ANTI_LOOP".into(),
                profile,
                provider: "mock".into(),
                model: "mock-model".into(),
                think_level: ThinkLevel::Low,
                isolation: IsolationMode::FileLease,
                workspace_dir: tmp.path().to_path_buf(),
                worktree_id: None,
                depth: 1,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: None,
                prior_failovers: vec![],
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: true,
            },
        )
        .await;

        // First turn calls list_dir; mock replays ANTI_LOOP on 2nd turn because tool output
        // doesn't match ANTI_LOOP -> wait: MockLlmProvider matches the LAST user/tool message!
        // Let's also verify WorkerExplorationCache directly for both list_dir and read_file.
        assert_eq!(report.status, "completed");

        let mut cache = WorkerExplorationCache::default();
        assert!(cache.check_list_dir(".", 1).is_none());
        cache.record_list_dir(".", 1, serde_json::json!({"entries": ["hello.txt"]}));
        assert!(cache.check_list_dir("./", 1).is_some());

        // read_file allows 2 reads, blocks 3rd without edit, resets on invalidate_file
        assert!(cache.check_read_file("hello.txt", None, None).is_none());
        cache.record_read_file(
            "hello.txt",
            None,
            None,
            serde_json::json!({"content": "world"}),
        );
        assert!(cache.check_read_file("hello.txt", None, None).is_none());
        cache.record_read_file(
            "hello.txt",
            None,
            None,
            serde_json::json!({"content": "world"}),
        );
        assert!(cache.check_read_file("./hello.txt", None, None).is_some());
        cache.invalidate_file("hello.txt");
        assert!(cache.check_read_file("hello.txt", None, None).is_none());
    }

    #[test]
    fn worker_owned_paths_enforces_scope_and_blocks_traversal() {
        let owned = vec!["src/backend/".to_string(), "package.json".to_string()];
        assert!(is_path_owned(&owned, "src/backend/server.js"));
        assert!(is_path_owned(&owned, "./package.json"));
        assert!(!is_path_owned(&owned, "src/frontend/app.js"));
        assert!(!is_path_owned(&owned, "src/backend/../../etc/passwd"));
    }

    #[tokio::test]
    async fn worker_tool_aborted_emits_cleanup_events_on_mid_tool_cancel() {
        let tmp = TempDir::new().unwrap();
        let mock = Arc::new(MockLlmProvider::new());
        let (ctx, session_id, storage) = build_test_ctx(&tmp, mock.clone()).await;
        let cancel = ctx.cancel_token.clone();

        mock.add_script(
            "CANCEL_MID_TOOL",
            vec![
                LlmChunk::ToolCallComplete {
                    id: "call-slow-1".into(),
                    name: "run_shell".into(),
                    arguments: r#"{"command":"ping -n 6 127.0.0.1"}"#.into(),
                },
                LlmChunk::Done {
                    finish_reason: "tool_calls".into(),
                },
            ],
        )
        .await;

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            cancel.cancel();
        });

        let profile = resolve_profile(tmp.path(), Some("coder"));
        let report = run_subagent_loop(
            ctx,
            SubagentLaunchParams {
                run_id: "run-abort".into(),
                session_id,
                agent_id: "sub-abort".into(),
                task_name: "abort-test".into(),
                prompt: "CANCEL_MID_TOOL".into(),
                profile,
                provider: "mock".into(),
                model: "mock-model".into(),
                think_level: ThinkLevel::Low,
                isolation: IsolationMode::FileLease,
                workspace_dir: tmp.path().to_path_buf(),
                worktree_id: None,
                depth: 1,
                blackboard_keys: vec![],
                extra_skills: vec![],
                owned_paths: vec![],
                initial_messages: None,
                prior_failovers: vec![],
                wave_index: 0,
                extra_capabilities: vec![],
                wall_timeout_secs: 0,
                handoff_context: None,
                require_finish_subtask: false,
                thinking_mode: None,
                context_profile: None,
                context_limit_tokens: None,
                max_steps: None,
                inherit_full_capabilities: true,
            },
        )
        .await;

        assert_eq!(report.status, "cancelled");
        let events = storage.get_events(session_id, 100, 0).await.unwrap();
        let has_finished_aborted = events.iter().any(|env| {
            matches!(
                &env.event,
                DaemonEvent::SubagentToolCallFinished {
                    call_id,
                    ok: false,
                    error: Some(err),
                    ..
                } if call_id == "call-slow-1" && err == "aborted"
            )
        });
        let has_worker_tool_aborted = events.iter().any(|env| {
            matches!(
                &env.event,
                DaemonEvent::WorkerToolAborted {
                    call_id,
                    tool,
                    ..
                } if call_id == "call-slow-1" && tool == "run_shell"
            )
        });
        assert!(
            has_finished_aborted,
            "expected SubagentToolCallFinished(ok=false, error=aborted)"
        );
        assert!(
            has_worker_tool_aborted,
            "expected WorkerToolAborted event on mid-tool cancellation"
        );
    }

    #[test]
    fn swarm_workers_receive_web_search_and_web_fetch_tools() {
        let profiles = crate::swarm::profiles::builtin_profiles();
        for role in ["researcher", "explorer", "architect", "coder", "frontend"] {
            let profile = profiles
                .iter()
                .find(|p| p.name == role)
                .unwrap_or_else(|| panic!("missing builtin profile '{role}'"));
            let tools = build_filtered_tools(profile, profile.isolation, &[]);
            let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
            assert!(
                names.contains(&"web_search"),
                "role '{role}' should have web_search"
            );
            assert!(
                names.contains(&"web_fetch"),
                "role '{role}' should have web_fetch"
            );
        }

        // Respect explicit deny_tools
        let mut restricted = profiles
            .into_iter()
            .find(|p| p.name == "researcher")
            .unwrap();
        restricted.deny_tools.push("web_fetch".into());
        let tools = build_filtered_tools(&restricted, restricted.isolation, &[]);
        assert!(tools.iter().any(|t| t.name == "web_search"));
        assert!(!tools.iter().any(|t| t.name == "web_fetch"));
    }
}
