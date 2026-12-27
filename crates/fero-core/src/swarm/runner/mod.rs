//! Fault-tolerant Swarm v2 subagent runner:
//! - Context Firewall (profile instructions, task brief, blackboard keys, agent_memory, preloaded skills, Stage-1 catalog)
//! - Full tool access (read/write/edit/shell/AST/skills/Python/MCP/mailbox/memory) filtered by profile & isolation
//! - Shared atomic token budget + ToolLoop/thrashing detector + turn & wall-clock timeouts
//! - Tier-1 automatic circuit-breaker failover + Tier-2 NeedsReassignment checkpoint preservation
//! - Tagged HITL bubbling with cancellation unblocking

mod cache;
mod prompts;
mod types;
mod worker_exec;
mod worker_llm;
mod worker_tools;

#[cfg(test)]
mod tests;

use cache::WorkerExplorationCache;
use prompts::{build_filtered_tools, build_subagent_system_prompt, load_skill_from_disk};
pub use types::{
    FailoverEvent, HealthyAlternative, SteerQueue, SubagentExecutionReport, SubagentLaunchParams,
    SubagentRunContext,
};
use types::{WorkerLlmStep, WorkerLoopState};
use worker_llm::execute_worker_llm_turn;
use worker_tools::execute_worker_tool_batch;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use fero_protocol::DaemonEvent;

use crate::llm::LlmMessage;
use crate::storage::SubagentRunRow;
use crate::swarm::file_lease::AgentLeaseScope;
use crate::swarm::guard::ToolLoopDetector;
use crate::telemetry::{emit_global, StructuredLogRecord};

pub(in crate::swarm::runner) async fn persist_worker_run(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    ws: &WorkerLoopState,
    status: &str,
    wt_preserved: bool,
    started: Instant,
    created_at: &str,
) {
    let row = SubagentRunRow {
        agent_id: params.agent_id.clone(),
        run_id: params.run_id.clone(),
        session_id: params.session_id.to_string(),
        task_name: params.task_name.clone(),
        role: params.profile.name.clone(),
        status: status.to_string(),
        provider: ws.cur_provider.clone(),
        model: ws.cur_model.clone(),
        isolation: params.isolation.as_str().to_string(),
        depth: params.depth,
        worktree_id: params.worktree_id.clone(),
        worktree_path: params
            .worktree_id
            .as_ref()
            .map(|_| params.workspace_dir.to_string_lossy().to_string()),
        worktree_preserved: wt_preserved,
        tokens_used: ws.tokens_used,
        duration_ms: started.elapsed().as_millis() as u64,
        summary: ws.final_summary.clone(),
        changed_files_json: serde_json::to_string(
            &ws.changed_files.iter().cloned().collect::<Vec<_>>(),
        )
        .unwrap_or_else(|_| "[]".into()),
        failover_history_json: serde_json::to_string(&ws.failover_history)
            .unwrap_or_else(|_| "[]".into()),
        messages_checkpoint_json: serde_json::to_string(&ws.messages)
            .unwrap_or_else(|_| "[]".into()),
        failure_kind: ws.final_failure_kind.clone(),
        error: ws.final_error.clone(),
        created_at: created_at.to_string(),
        updated_at: Utc::now().to_rfc3339(),
    };
    let _ = ctx.storage.upsert_subagent_run(&row).await;
}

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
    let worker_timer = crate::swarm::timer::WorkerTimer::new(wall_budget_secs);
    let shell_recovery = crate::swarm::shell_resilience::ShellRecoveryState::new();
    let _finish_subtask_report: Option<fero_protocol::SubtaskReport> = None;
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

    let cur_provider = params.provider.clone();
    let cur_model = params.model.clone();
    let failover_history = params.prior_failovers.clone();
    let changed_files: HashSet<String> = HashSet::new();
    let tokens_used: u64 = 0;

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

    let messages: Vec<LlmMessage> = params.initial_messages.take().unwrap_or_else(|| {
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
    let loop_detector = ToolLoopDetector::new(ctx.swarm_cfg.max_tool_loop_repeats);
    let exploration_cache = WorkerExplorationCache::default();
    let in_flight_tool_calls: HashMap<String, String> = HashMap::new();

    let mut ws = WorkerLoopState {
        cur_provider,
        cur_model,
        cur_think: effective_think,
        tokens_used,
        max_active_tokens: 0,
        turns_executed: 0,
        messages,
        all_tools,
        failover_history,
        changed_files,
        in_flight_tool_calls,
        consecutive_tool_errors: HashMap::new(),
        loop_detector,
        exploration_cache,
        shell_recovery,
        finish_subtask_report: None,
        final_status: "completed".to_string(),
        final_summary: String::new(),
        final_failure_kind: None,
        final_error: None,
        context_engine,
        worker_timer,
        lease_scope,
    };

    for turn_idx in 0..max_turns {
        ws.turns_executed = turn_idx + 1;
        if ctx.cancel_token.is_cancelled() {
            ws.final_status = "cancelled".into();
            ws.final_error = Some("cancelled".into());
            break;
        }
        if started.elapsed() >= total_timeout {
            ws.final_status = "needs_reassignment".into();
            ws.final_failure_kind = Some("timeout".into());
            ws.final_error = Some(format!(
                "subagent exceeded wall-clock timeout ({}s)",
                ctx.swarm_cfg.subagent_total_timeout_sec
            ));
            break;
        }
        let enforce_swarm_budget =
            ctx.swarm_budget.limit() >= 250_000 || ctx.swarm_budget.limit() <= 5_000;
        if enforce_swarm_budget && ctx.swarm_budget.is_exceeded() {
            ws.final_status = "budget_exceeded".into();
            ws.final_failure_kind = Some("budget_exceeded".into());
            ws.final_error = Some(format!(
                "swarm token budget reached ({}/{})",
                ctx.swarm_budget.used(),
                ctx.swarm_budget.limit()
            ));
            break;
        }

        // Active wall-clock time budget check: 100% -> clean Timeout; 75% -> one-shot soft warning
        if ws.worker_timer.is_expired() {
            ws.final_status = "timed_out".into();
            ws.final_failure_kind = Some("timeout".into());
            ws.final_error = Some(format!(
                "Worker wall-clock time budget exceeded ({wall_budget_secs}s)"
            ));
            break;
        }
        if let Some(soft_warn) = ws.worker_timer.check_soft_warning() {
            ws.messages.push(LlmMessage {
                role: "user".into(),
                content: Some(soft_warn),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            });
        }

        // Inject live unread mailbox ws.messages + operator steering before next LLM turn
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
            ws.messages.push(LlmMessage {
                role: "user".into(),
                content: Some(note),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            });
        }

        match execute_worker_llm_turn(
            &ctx,
            &params,
            &mut ws,
            started,
            wall_budget_secs,
            turn_timeout,
            &created_at,
        )
        .await
        {
            WorkerLlmStep::ContinueTurn => continue,
            WorkerLlmStep::BreakLoop => break,
            WorkerLlmStep::Proceed {
                text_buf,
                tool_calls,
                est_active_tokens,
            } => {
                ws.loop_detector.reset_empty_streak();

                ws.messages.push(LlmMessage {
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
                    if ws.finish_subtask_report.is_none()
                        && params.require_finish_subtask
                        && subagent_nudges < 2
                        && !ws.worker_timer.is_expired()
                        && !ctx.swarm_budget.is_exceeded()
                    {
                        subagent_nudges += 1;
                        ws.messages.push(LlmMessage {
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
                    if ws.final_summary.is_empty() {
                        ws.final_summary = text_buf;
                    }
                    ws.final_status = "completed".into();
                    break;
                }

                // Execute tool calls sequentially for this subagent
                if execute_worker_tool_batch(
                    &ctx,
                    &params,
                    &mut ws,
                    tool_calls,
                    est_active_tokens,
                    started,
                    &created_at,
                    &project_id,
                )
                .await
                {
                    break;
                }
            }
        }
    }

    // Cleanly abort any remaining in-flight tool calls so GUI/TUI never show stuck running cards
    if !ws.in_flight_tool_calls.is_empty() {
        let abort_reason = ws
            .final_error
            .clone()
            .unwrap_or_else(|| ws.final_status.clone());
        for (call_id, tool) in ws.in_flight_tool_calls.drain() {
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

    // Explicitly drop RAII lease scope before computing final report
    let wt_preserved = params.worktree_id.is_some();
    persist_worker_run(
        &ctx,
        &params,
        &ws,
        &ws.final_status,
        wt_preserved,
        started,
        &created_at,
    )
    .await;
    drop(ws.lease_scope);

    let mut files_vec: Vec<String> = ws.changed_files.into_iter().collect();
    files_vec.sort();
    if ws.final_status != "completed" && !files_vec.is_empty() {
        ws.final_summary = format!(
            "{} | Partial valid files preserved on disk (DO NOT rewrite from scratch): [{}]",
            ws.final_summary,
            files_vec.join(", ")
        );
    }
    let duration_ms = started.elapsed().as_millis() as u64;
    append_swarm_worker_audit(
        &ctx.config.project.fero_dir,
        &params.run_id,
        &params.agent_id,
        &params.profile.name,
        ws.turns_executed,
        ws.max_active_tokens,
        ws.tokens_used,
        ws.final_failure_kind.as_deref().unwrap_or(&ws.final_status),
        ws.final_error.as_deref(),
    );

    let healthy_alternatives =
        if ctx.swarm_cfg.multi_provider_routing && ws.final_status == "needs_reassignment" {
            let opts = ctx.llm_router.list_enabled_model_entries().await;
            ctx.model_pool
                .snapshot(&opts)
                .into_iter()
                .filter(|e| {
                    e.configured
                        && e.circuit_state != "open"
                        && !(e.provider.eq_ignore_ascii_case(&ws.cur_provider)
                            && e.model == ws.cur_model)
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
                status: ws.final_status.clone(),
                summary: ws.final_summary.clone(),
                tokens_used: ws.tokens_used,
                duration_ms,
                changed_files: files_vec.clone(),
                worktree_id: params.worktree_id.clone(),
                error: ws.final_error.clone(),
            },
        )
        .await;

    emit_global(StructuredLogRecord {
        timestamp: Utc::now().to_rfc3339(),
        level: if ws.final_status == "completed" {
            "info".into()
        } else {
            "warn".into()
        },
        target: "swarm::subagent".into(),
        message: format!(
            "subagent {} ({}) finished status={} tokens={} duration={}ms failovers={}",
            params.agent_id,
            params.profile.name,
            ws.final_status,
            ws.tokens_used,
            duration_ms,
            ws.failover_history.len()
        ),
        session_id: Some(params.session_id.to_string()),
        turn_id: None,
        request_id: None,
        provider: Some(ws.cur_provider.clone()),
        model: Some(ws.cur_model.clone()),
        duration_ms: Some(duration_ms),
        extra: Some(serde_json::json!({
            "run_id": params.run_id,
            "agent_id": params.agent_id,
            "role": params.profile.name,
            "status": ws.final_status,
            "changed_files": files_vec,
        })),
    });

    SubagentExecutionReport {
        run_id: params.run_id,
        agent_id: params.agent_id,
        task_name: params.task_name,
        role: params.profile.name,
        status: ws.final_status,
        provider: ws.cur_provider,
        model: ws.cur_model,
        isolation: params.isolation.as_str().to_string(),
        summary: ws.final_summary,
        tokens_used: ws.tokens_used,
        duration_ms,
        changed_files: files_vec,
        worktree_id: params.worktree_id,
        worktree_path: Some(params.workspace_dir.to_string_lossy().to_string()),
        failover_history: ws.failover_history,
        failure_kind: ws.final_failure_kind,
        error: ws.final_error,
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
    if std::env::var("FERO_WIRE_DEBUG")
        .ok()
        .as_deref()
        .map(str::trim)
        != Some("1")
    {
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
