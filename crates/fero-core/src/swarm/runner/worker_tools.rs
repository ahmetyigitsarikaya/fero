//! Subagent tool-batch execution, error-breaker, and shell resilience handling.

use fero_protocol::DaemonEvent;
use serde_json::Value;
use std::time::Instant;

use super::worker_exec::execute_subagent_tool;
use super::{persist_worker_run, SubagentLaunchParams, SubagentRunContext, WorkerLoopState};
use crate::llm::types::{LlmMessage, LlmToolCall};

/// Returns `true` when the worker loop should terminate after this batch.
#[allow(clippy::too_many_arguments)]
pub(super) async fn execute_worker_tool_batch(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    ws: &mut WorkerLoopState,
    tool_calls: Vec<LlmToolCall>,
    est_active_tokens: u64,
    started: Instant,
    created_at: &str,
    project_id: &str,
) -> bool {
    let mut hit_loop_abort = false;
    for tc in tool_calls {
        if ctx.cancel_token.is_cancelled() {
            ws.final_status = "cancelled".into();
            ws.final_error = Some("cancelled".into());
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
                        files_modified: ws.changed_files.iter().cloned().collect(),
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
                ws.changed_files.insert(f.clone());
            }
            ws.final_summary = if let Some(ref notes) = report.notes_for_next_wave {
                format!("{} | Next-wave notes: {}", report.summary, notes)
            } else {
                report.summary.clone()
            };
            ws.final_status = if report.status.eq_ignore_ascii_case("failed") {
                "failed".into()
            } else {
                "completed".into()
            };
            let ok_flag = ws.final_status == "completed";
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
            ws.finish_subtask_report = Some(report);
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
                    started_at_ms: ws.worker_timer.started_at_ms(),
                    llm_wait_ms: ws.worker_timer.llm_wait_ms(),
                    tool_exec_ms: ws.worker_timer.tool_exec_ms(),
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
        ws.in_flight_tool_calls
            .insert(tc.id.clone(), tc.name.clone());

        let (ok, output_val, err_opt) = if tc.name == "enable_tool_group" {
            let grp = parsed_args
                .get("group")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let enabled = ws.context_engine.projector.enable_group(grp);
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
            match ws.context_engine.budgeter.read_spill(sid, start_l, end_l) {
                Ok(val) => (true, val, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        } else {
            let tool_exec = tokio::select! {
                _ = ctx.cancel_token.cancelled() => None,
                res = execute_subagent_tool(
                    ctx,
                    params,
                    ws,
                    project_id,
                    &tc.name,
                    &parsed_args,
                ) => Some(res),
            };

            let Some(tuple) = tool_exec else {
                if let Some(ref pending_inputs) = ctx.pending_inputs {
                    for req in pending_inputs.list_pending().await {
                        if req.agent_id == params.agent_id && req.session_id == params.session_id {
                            let _ = pending_inputs.cancel(req.request_id).await;
                        }
                    }
                }
                ws.final_status = "cancelled".into();
                ws.final_error = Some("cancelled during tool execution".into());
                hit_loop_abort = true;
                break;
            };
            tuple
        };

        let dur_ms = tool_start.elapsed().as_millis() as u64;
        ws.worker_timer.add_tool_exec_ms(dur_ms);
        ws.in_flight_tool_calls.remove(&tc.id);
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
            let outcome = ws.shell_recovery.record_shell_result(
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
                ws.final_status = "failed".into();
                ws.final_failure_kind = Some("shell_recovery_exhausted".into());
                ws.final_error = Some(format!(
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
            ws.consecutive_tool_errors.remove(&tc.name);
            if matches!(
                tc.name.as_str(),
                "write_file" | "edit_file" | "append_file" | "replace_lines" | "delete_file"
            ) {
                ws.shell_recovery.record_file_edit();
            }
            serde_json::to_string(&output_val).unwrap_or_else(|_| "{}".into())
        } else {
            let err_msg = err_opt.clone().unwrap_or_else(|| "tool failed".into());
            // Check repeated identical/looping tool calls first so loop_detector can trigger needs_reassignment.
            if let Some(loop_reason) =
                ws.loop_detector
                    .record_tool_failure(&tc.name, &tc.arguments, &err_msg)
            {
                ws.final_status = "needs_reassignment".into();
                ws.final_failure_kind = Some("tool_loop".into());
                ws.final_error = Some(loop_reason);
                hit_loop_abort = true;
                break;
            }
            let err_count = ws
                .consecutive_tool_errors
                .entry(tc.name.clone())
                .and_modify(|c| *c += 1)
                .or_insert(1);
            if *err_count >= 3 {
                ws.final_status = "failed".into();
                ws.final_failure_kind = Some("consecutive_tool_errors".into());
                ws.final_error = Some(format!(
                    "ConsecutiveToolErrorBreaker: '{}' failed {} times in a row: {}",
                    tc.name, *err_count, err_msg
                ));
                hit_loop_abort = true;
                break;
            }
            serde_json::json!({ "ok": false, "error": err_msg }).to_string()
        };

        let (bounded_tool_str, saved_tok) =
            ws.context_engine
                .budgeter
                .budget_tool_output(&tc.name, &tc.id, &tool_result_str);
        ws.context_engine.tracker.record_saved(saved_tok);
        let _ = est_active_tokens;
        ws.messages.push(LlmMessage {
            role: "tool".into(),
            content: Some(bounded_tool_str),
            tool_calls: vec![],
            tool_call_id: Some(tc.id.clone()),
            images: vec![],
        });
    }

    let persist_status = if hit_loop_abort {
        ws.final_status.clone()
    } else {
        "running".to_string()
    };
    persist_worker_run(
        ctx,
        params,
        ws,
        &persist_status,
        params.worktree_id.is_some(),
        started,
        created_at,
    )
    .await;

    hit_loop_abort
}
