//! DaemonEvent reducer updating TUI App state.

use fero_protocol::{AgentState, DaemonEvent};

use super::state::{preview_args, App, StreamItem, ToolCallStatus};

impl App {
    pub fn apply_event(&mut self, event: DaemonEvent) {
        match event {
            DaemonEvent::SessionCreated {
                session_id,
                profile,
                ..
            } => {
                self.session_id = Some(session_id.to_string());
                self.profile = profile.as_str().to_string();
            }
            DaemonEvent::AgentStateChanged {
                current, reason, ..
            } => {
                self.agent_state = current;
                if matches!(
                    current,
                    AgentState::Completed | AgentState::Failed | AgentState::Cancelled
                ) {
                    if let Some(StreamItem::AssistantMessage { streaming, .. }) =
                        self.items.last_mut()
                    {
                        *streaming = false;
                    }
                }
                if let Some(reason) = reason {
                    if matches!(current, AgentState::Failed | AgentState::Cancelled) {
                        self.push_system_notice("warn", format!("{current}: {reason}"));
                    }
                }
            }
            DaemonEvent::TokenDelta { delta, .. } => {
                self.tokens_used = self
                    .tokens_used
                    .saturating_add((delta.len() / 4).max(1) as u64);
                if let Some(StreamItem::AssistantMessage {
                    text, streaming, ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        text.push_str(&delta);
                        return;
                    }
                }
                self.items.push(StreamItem::AssistantMessage {
                    text: delta,
                    reasoning: String::new(),
                    streaming: true,
                });
            }
            DaemonEvent::ReasoningDelta { delta, .. } => {
                if let Some(StreamItem::AssistantMessage {
                    reasoning,
                    streaming,
                    ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        reasoning.push_str(&delta);
                        return;
                    }
                }
                self.items.push(StreamItem::AssistantMessage {
                    text: String::new(),
                    reasoning: delta,
                    streaming: true,
                });
            }
            DaemonEvent::MessageCompleted { message, .. } => {
                if let Some(StreamItem::AssistantMessage {
                    text, streaming, ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        if text.is_empty() {
                            *text = message;
                        }
                        *streaming = false;
                        return;
                    }
                }
                if !message.is_empty() {
                    self.items.push(StreamItem::AssistantMessage {
                        text: message,
                        reasoning: String::new(),
                        streaming: false,
                    });
                }
            }
            DaemonEvent::ModelChanged {
                provider,
                model,
                think_level,
            } => {
                self.provider = provider.clone();
                self.model = model.clone();
                self.think_level = think_level.as_str().to_string();
                self.push_system_notice(
                    "info",
                    format!(
                        "Active model: {provider}/{model} [THINK: {}]",
                        self.think_level.to_uppercase()
                    ),
                );
            }
            DaemonEvent::TurnTelemetry {
                ttft_ms,
                tokens_per_sec,
                prompt_tokens,
                completion_tokens,
                ..
            } => {
                self.last_ttft_ms = Some(ttft_ms);
                self.last_tok_per_sec = Some(tokens_per_sec);
                if prompt_tokens > 0 || completion_tokens > 0 {
                    self.tokens_used = prompt_tokens.saturating_add(completion_tokens);
                }
            }
            DaemonEvent::ToolCallStarted {
                call_id,
                tool,
                args,
            } => {
                if let Some(StreamItem::AssistantMessage { streaming, .. }) = self.items.last_mut()
                {
                    *streaming = false;
                }
                self.items.push(StreamItem::ToolCall {
                    call_id,
                    tool,
                    args_preview: preview_args(&args),
                    status: ToolCallStatus::Running,
                    duration_ms: None,
                    error: None,
                });
            }
            DaemonEvent::ToolCallFinished {
                call_id,
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                let status = if ok {
                    ToolCallStatus::Ok
                } else if error
                    .as_deref()
                    .map(|e| e.to_lowercase().contains("denied"))
                    .unwrap_or(false)
                {
                    ToolCallStatus::Denied
                } else {
                    ToolCallStatus::Err
                };

                if let Some(StreamItem::ToolCall {
                    status: st,
                    duration_ms: dur,
                    error: err,
                    ..
                }) = self.items.iter_mut().rev().find(|item| {
                    matches!(item, StreamItem::ToolCall { call_id: cid, .. } if cid == &call_id)
                }) {
                    *st = status;
                    *dur = Some(duration_ms);
                    *err = error;
                } else {
                    self.items.push(StreamItem::ToolCall {
                        call_id,
                        tool,
                        args_preview: String::new(),
                        status,
                        duration_ms: Some(duration_ms),
                        error,
                    });
                }
            }
            DaemonEvent::InputRequested { request } => {
                self.agent_state = AgentState::WaitingForUser;
                self.open_or_queue_modal(request);
            }
            DaemonEvent::InputResolved { request_id, .. } => {
                if let Some(ref active) = self.modal {
                    if active.request.request_id == request_id {
                        self.close_modal();
                    }
                }
                self.pending_queue.retain(|r| r.request_id != request_id);
            }
            DaemonEvent::CapabilityIndexUpdated { total, .. } => {
                self.capability_count = total;
                self.push_system_notice(
                    "info",
                    format!("Capability index updated ({total} capabilities)."),
                );
            }
            DaemonEvent::ProfileChanged { current, .. } => {
                self.profile = current.as_str().to_string();
                self.push_system_notice(
                    "info",
                    format!(
                        "Permission profile switched to [{}].",
                        self.profile.to_uppercase()
                    ),
                );
            }
            DaemonEvent::SnapshotCreated {
                snapshot_id, label, ..
            } => {
                let short: String = snapshot_id.chars().take(8).collect();
                self.push_system_notice("info", format!("Snapshot {short} created ({label})."));
            }
            DaemonEvent::LogEntry { level, message } => {
                self.push_system_notice(&level, message);
            }
            DaemonEvent::VoiceError { stage, message, .. } => {
                self.push_system_notice("warn", format!("[voice:{stage}] {message}"));
            }
            DaemonEvent::SubagentSpawned {
                agent_id,
                role,
                provider,
                model,
                isolation,
                ..
            } => {
                self.push_system_notice(
                    "info",
                    format!("[{role} · {provider}/{model}] spawned ({agent_id}, {isolation})"),
                );
            }
            DaemonEvent::SubagentFailover {
                agent_id,
                from_provider,
                from_model,
                to_provider,
                to_model,
                reason,
                tier,
                ..
            } => {
                self.push_system_notice(
                    "warn",
                    format!(
                        "[{agent_id}] Tier-{tier} failover {from_provider}/{from_model} → {to_provider}/{to_model} ({reason})"
                    ),
                );
            }
            DaemonEvent::SubagentToolCallStarted { agent_id, tool, .. } => {
                self.push_system_notice("info", format!("[{agent_id}] tool started: {tool}"));
            }
            DaemonEvent::SubagentToolCallFinished {
                agent_id,
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                if ok {
                    self.push_system_notice(
                        "info",
                        format!("[{agent_id}] tool {tool} ok ({duration_ms}ms)"),
                    );
                } else {
                    let err_msg = error.as_deref().unwrap_or("failed");
                    self.push_system_notice(
                        "warn",
                        format!("[{agent_id}] tool {tool} failed ({duration_ms}ms): {err_msg}"),
                    );
                }
            }
            DaemonEvent::WorkerToolAborted {
                agent_id,
                call_id,
                tool,
                reason,
                ..
            } => {
                for item in self.items.iter_mut().rev() {
                    if let StreamItem::ToolCall {
                        call_id: cid,
                        status,
                        error,
                        ..
                    } = item
                    {
                        if cid == &call_id && *status == ToolCallStatus::Running {
                            *status = ToolCallStatus::Err;
                            *error = Some(format!("Aborted: {reason}"));
                            break;
                        }
                    }
                }
                self.push_system_notice(
                    "warn",
                    format!("[{agent_id}] aborted tool {tool}: {reason}"),
                );
            }
            DaemonEvent::SubagentCompleted {
                agent_id,
                role,
                status,
                tokens_used,
                summary,
                ..
            } => {
                let level = if status == "completed" {
                    "info"
                } else {
                    "warn"
                };
                let brief: String = summary.chars().take(120).collect();
                self.push_system_notice(
                    level,
                    format!("[{role} · {agent_id}] {status} ({tokens_used} tok): {brief}"),
                );
            }
            DaemonEvent::TaskChecklistUpdated { items, .. } => {
                let done = items
                    .iter()
                    .filter(|i| i.status.eq_ignore_ascii_case("completed"))
                    .count();
                self.push_system_notice(
                    "info",
                    format!("Checklist updated: {done}/{} completed", items.len()),
                );
            }
            DaemonEvent::PlanUpdated { plan, .. } => {
                let done = plan
                    .tasks
                    .iter()
                    .filter(|t| t.status == "completed")
                    .count();
                let goal_brief: String = plan.goal.chars().take(100).collect();
                self.push_system_notice(
                    "info",
                    format!(
                        "Plan updated ({done}/{} tasks): {goal_brief}",
                        plan.tasks.len()
                    ),
                );
            }
            DaemonEvent::VerificationGateEvaluated { result, .. } => {
                let level = if result.passed { "info" } else { "warn" };
                let label = if result.passed { "PASSED" } else { "FAILED" };
                let failed: Vec<&str> = result
                    .checks
                    .iter()
                    .filter(|c| !c.passed)
                    .map(|c| c.name.as_str())
                    .collect();
                let detail = if failed.is_empty() {
                    result.summary
                } else {
                    format!("{} (failed: {})", result.summary, failed.join(", "))
                };
                self.push_system_notice(level, format!("Verification gate {label}: {detail}"));
            }
            DaemonEvent::LoopBreakerTriggered {
                turn,
                stream_kind,
                reason,
                attempt,
                switched_to_provider,
                switched_to_model,
                ..
            } => {
                let switch_info = match (
                    switched_to_provider.as_deref(),
                    switched_to_model.as_deref(),
                ) {
                    (Some(p), Some(m)) => format!(" → switched to {p}/{m}"),
                    (Some(p), None) => format!(" → switched to {p}"),
                    _ => String::new(),
                };
                self.push_system_notice(
                    "warn",
                    format!(
                        "Loop breaker (turn {turn}, {stream_kind}, attempt {attempt}): {reason}{switch_info}"
                    ),
                );
            }
            DaemonEvent::CompletionNudge {
                nudge_count,
                max_nudges,
                reason,
                ..
            } => {
                self.push_system_notice(
                    "warn",
                    format!("Completion nudge {nudge_count}/{max_nudges}: {reason}"),
                );
            }
            DaemonEvent::LoopExited { reason, .. } => match reason {
                fero_protocol::LoopExitReason::FinishTaskApproved
                | fero_protocol::LoopExitReason::DirectAnswerComplete => {}
                other => {
                    self.push_system_notice("warn", format!("Loop exited early: {other:?}"));
                }
            },
            DaemonEvent::WaveStateChanged { wave, .. } => {
                let dur = wave
                    .duration_ms
                    .map(|ms| format!(" ({:.1}s)", ms as f64 / 1000.0))
                    .unwrap_or_default();
                let level = if wave.status.eq_ignore_ascii_case("failed") {
                    "warn"
                } else {
                    "info"
                };
                self.push_system_notice(
                    level,
                    format!(
                        "Wave W{} {} ({} tasks){dur}",
                        wave.wave_index,
                        wave.status,
                        wave.task_ids.len()
                    ),
                );
            }
            DaemonEvent::SubagentPhaseChanged {
                agent_id,
                wave_index,
                phase,
                llm_wait_ms,
                tool_exec_ms,
                ..
            } => {
                let level = match phase {
                    fero_protocol::SubAgentPhase::Failed
                    | fero_protocol::SubAgentPhase::TimedOut
                    | fero_protocol::SubAgentPhase::Cancelled => "warn",
                    _ => "info",
                };
                self.push_system_notice(
                    level,
                    format!(
                        "[W{wave_index} · {agent_id}] phase {:?} (LLM {:.1}s, tools {:.1}s)",
                        phase,
                        llm_wait_ms as f64 / 1000.0,
                        tool_exec_ms as f64 / 1000.0
                    ),
                );
            }
            DaemonEvent::ShellRetryObserved {
                agent_id,
                telemetry,
                ..
            } => {
                let state = if telemetry.aborted {
                    "aborted"
                } else {
                    "retrying"
                };
                let cmd_brief: String = telemetry.command.chars().take(60).collect();
                self.push_system_notice(
                    "warn",
                    format!(
                        "[{agent_id}] shell {state} (exit {}, fail #{}): {cmd_brief}",
                        telemetry.exit_code, telemetry.consecutive_failures
                    ),
                );
            }
            DaemonEvent::TaskTimerUpdated {
                ended_at_ms,
                duration_ms,
                budget_secs,
                ..
            } => {
                if let (Some(_), Some(ms)) = (ended_at_ms, duration_ms) {
                    let budget_note = budget_secs
                        .map(|b| format!(" / {b}s budget"))
                        .unwrap_or_default();
                    self.push_system_notice(
                        "info",
                        format!("Task finished in {:.1}s{budget_note}", ms as f64 / 1000.0),
                    );
                }
            }
            DaemonEvent::SwarmConfigChanged { config } => {
                let state = if config.multi_provider_routing {
                    "ON"
                } else {
                    "OFF"
                };
                let allow = if config.allowed_providers.is_empty() {
                    "all".to_string()
                } else {
                    config.allowed_providers.join(",")
                };
                self.push_system_notice(
                    "info",
                    format!(
                        "Swarm routing: {state} (allowed: {allow}, max_cost: {})",
                        config.max_cost_tier.as_str()
                    ),
                );
            }
            _ => {}
        }
    }

    // ---- Single-line input editor helpers ----
}
