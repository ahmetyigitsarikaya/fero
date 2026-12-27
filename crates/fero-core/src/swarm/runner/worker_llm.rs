//! Subagent LLM streaming turn, failover, and rate-limit retry logic.

use chrono::Utc;
use fero_protocol::DaemonEvent;
use futures_util::StreamExt;
use std::time::{Duration, Instant};

use super::super::model_pool::FailureKind;
use super::{
    persist_worker_run, FailoverEvent, SubagentLaunchParams, SubagentRunContext, WorkerLlmStep,
    WorkerLoopState,
};
use crate::llm::types::{LlmChunk, LlmRequest, LlmToolCall};
use crate::telemetry::{emit_global, redact_secrets, StructuredLogRecord};

pub(super) async fn execute_worker_llm_turn(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    ws: &mut WorkerLoopState,
    started: Instant,
    _wall_budget_secs: u64,
    turn_timeout: Duration,
    created_at: &str,
) -> WorkerLlmStep {
    let (projected_tools, est_active_tokens, hard_reset_info) =
        ws.context_engine
            .prepare_request(ws.all_tools.clone(), &mut ws.messages, None);
    ws.max_active_tokens = ws.max_active_tokens.max(est_active_tokens);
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
            model: ws.cur_model.clone(),
            system: Some(ws.context_engine.immutable_prefix.clone()),
            messages: ws.messages.clone(),
            tools: projected_tools.clone(),
            temperature: 0.2,
            max_tokens: 4096,
            stream: true,
            think_level: ws.cur_think,
            max_thinking_tokens: Some(
                ws.context_engine
                    .thinking
                    .effective_max_thinking_tokens(ws.cur_think),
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
                ctx.llm_router.complete_stream_for(&ws.cur_provider, Some(&ws.cur_model), req),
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
                ctx.model_pool
                    .record_success(&ws.cur_provider, &ws.cur_model);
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
                    &ws.cur_provider,
                    &ws.cur_model,
                    kind,
                    &err_str,
                    retry_after,
                );

                // Save checkpoint immediately
                persist_worker_run(
                    ctx,
                    params,
                    ws,
                    "running",
                    params.worktree_id.is_some(),
                    started,
                    created_at,
                )
                .await;

                // Attempt Tier-1 automatic failover when opt-in routing & auto_failover are enabled
                let options = ctx.llm_router.list_enabled_model_entries().await;
                if let Some((next_p, next_m)) = ctx.model_pool.pick_failover_candidate(
                    &ctx.swarm_cfg,
                    &options,
                    &ws.cur_provider,
                    &ws.cur_model,
                    &params.profile.fallback_models,
                ) {
                    let ev = FailoverEvent {
                        timestamp: Utc::now().to_rfc3339(),
                        from_provider: ws.cur_provider.clone(),
                        from_model: ws.cur_model.clone(),
                        to_provider: next_p.clone(),
                        to_model: next_m.clone(),
                        reason: err_str.clone(),
                        tier: 1,
                    };
                    ws.failover_history.push(ev);
                    let _ = ctx
                        .bus
                        .emit(
                            Some(params.session_id),
                            DaemonEvent::SubagentFailover {
                                run_id: params.run_id.clone(),
                                agent_id: params.agent_id.clone(),
                                from_provider: ws.cur_provider.clone(),
                                from_model: ws.cur_model.clone(),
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
                            ws.cur_provider,
                            ws.cur_model,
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
                    ws.cur_provider = next_p;
                    ws.cur_model = next_m;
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
            ws.final_status = st;
            ws.final_failure_kind = fk;
            ws.final_error = Some(err_msg);
            return WorkerLlmStep::BreakLoop;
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
                ws.final_status = "cancelled".into();
                ws.final_error = Some("cancelled".into());
                break;
            }
            item = tokio::time::timeout(turn_timeout, stream.next()) => {
                match item {
                    Ok(opt) => opt,
                    Err(_) => {
                        ws.final_status = "needs_reassignment".into();
                        ws.final_failure_kind = Some("timeout".into());
                        ws.final_error = Some("stream read timed out".into());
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
                ws.final_status = "needs_reassignment".into();
                ws.final_failure_kind = Some("network".into());
                ws.final_error = Some(redact_secrets(&e.to_string()));
                break;
            }
        }
    }

    if let Some(reason) = subagent_loop_reason {
        tool_calls.clear();
        ws.final_status = "needs_reassignment".into();
        ws.final_failure_kind = Some("tool_loop".into());
        ws.final_error = Some(reason);
        return WorkerLlmStep::BreakLoop;
    }

    if ws.final_status != "completed" {
        return WorkerLlmStep::BreakLoop;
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
    ws.tokens_used = ws.tokens_used.saturating_add(est_tokens);
    ws.context_engine.tracker.record_api_usage(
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
                telemetry: ws.context_engine.telemetry(),
            },
        )
        .await;
    let enforce_swarm_budget =
        ctx.swarm_budget.limit() >= 250_000 || ctx.swarm_budget.limit() <= 5_000;
    if enforce_swarm_budget && !ctx.swarm_budget.record(est_tokens) {
        ws.final_status = "budget_exceeded".into();
        ws.final_failure_kind = Some("budget_exceeded".into());
        ws.final_error = Some(format!(
            "swarm token budget exceeded (swarm={}/{})",
            ctx.swarm_budget.used(),
            ctx.swarm_budget.limit()
        ));
        return WorkerLlmStep::BreakLoop;
    }

    if text_buf.trim().is_empty() && tool_calls.is_empty() {
        if let Some(reason) = ws.loop_detector.record_empty_or_malformed() {
            ws.final_status = "needs_reassignment".into();
            ws.final_failure_kind = Some("tool_loop".into());
            ws.final_error = Some(reason);
            return WorkerLlmStep::BreakLoop;
        }
        return WorkerLlmStep::ContinueTurn;
    }

    WorkerLlmStep::Proceed {
        text_buf,
        tool_calls,
        est_active_tokens,
    }
}

fn parse_retry_after_secs(msg: &str) -> Option<u64> {
    let marker = "[retry-after=";
    let start = msg.find(marker)? + marker.len();
    let end = msg[start..].find(']')?;
    msg[start..start + end].trim().parse::<u64>().ok()
}
