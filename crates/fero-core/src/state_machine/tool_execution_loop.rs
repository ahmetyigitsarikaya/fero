//! Per-turn tool call deduplication, HITL `ask_user`, execution, and recovery hints.

use fero_protocol::{
    ActionKind, AgentState, DaemonEvent, InputKind, InputRequest, PermissionDecision,
};
use serde_json::Value;
use uuid::Uuid;

use super::prompt_builder::tail_utf8_preview;
use super::types::{builtin_tools, LoopState};
use super::AgentRuntime;
use crate::context::ContextEngine;
use crate::error::Result;
use crate::llm::LlmToolCall;
use crate::tools::ToolOutput;

impl AgentRuntime {
    /// Returns `Some(turn_had_only_schema_errors)` or `None` when loop exited early.
    pub(super) async fn execute_turn_tool_calls(
        &self,
        state: &mut LoopState,
        tool_calls: Vec<LlmToolCall>,
        stream_snapshots: &std::collections::HashMap<String, String>,
        context_engine: &mut ContextEngine,
    ) -> Result<Option<bool>> {
        let session_id = state.session_id;
        let agent_id = state.agent_id.as_str();
        let _ = (session_id, agent_id);
        state.saw_any_tool_call_in_run = true;
        state.consecutive_empty_or_eof = 0;
        state.consecutive_recovery_failures = 0;
        state.last_turn_had_issue = false;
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
                            crate::tools::extract_partial_json_string_field(&tc.arguments, "path"),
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
                                        state.session_id,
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
                                        obj.insert("snapshot_id".into(), Value::String(snap_id));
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
                                            Some(state.session_id),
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
                                        state.session_id,
                                        &state.agent_id,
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
                            Some(state.session_id),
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
                        state.session_id,
                        &state.agent_id,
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
                        Some(state.session_id),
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
                    state.session_id,
                    &state.agent_id,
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
                    Some(state.session_id),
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
                            state.session_id,
                            state.agent_id.clone(),
                            InputKind::PermissionApproval {
                                action,
                                target: target.clone(),
                                rationale: format!("Execute {} on {}", action.as_str(), target),
                            },
                        );
                        self.emit_state_change(
                            Some(state.session_id),
                            &state.agent_id,
                            AgentState::Running,
                            AgentState::WaitingForUser,
                            Some("permission_approval".into()),
                        )
                        .await?;

                        let response = match self
                            .wait_for_input(req.clone(), Some(&state.cancel_token))
                            .await
                        {
                            Ok(resp) => resp,
                            Err(err) => {
                                self.emit_state_change(
                                    Some(state.session_id),
                                    &state.agent_id,
                                    AgentState::WaitingForUser,
                                    AgentState::Cancelled,
                                    Some(err.to_string()),
                                )
                                .await?;
                                return Ok(None);
                            }
                        };

                        self.bus
                            .emit(
                                Some(state.session_id),
                                DaemonEvent::InputResolved {
                                    request_id: req.request_id,
                                    session_id: state.session_id,
                                    approved: response.approved,
                                    answer: response.answer.clone(),
                                    selected_option: response.selected_option.clone(),
                                    cancelled: false,
                                },
                            )
                            .await?;
                        self.emit_state_change(
                            Some(state.session_id),
                            &state.agent_id,
                            AgentState::WaitingForUser,
                            AgentState::Resumed,
                            None,
                        )
                        .await?;
                        self.emit_state_change(
                            Some(state.session_id),
                            &state.agent_id,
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
                                let _ = self.permission_gate.remember_always(action, &target).await;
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
                                    let _ =
                                        self.permission_gate.remember_always(action, &target).await;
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
                let start_l = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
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
                    state.session_id,
                    state.agent_id.clone(),
                    InputKind::ClarificationQuestion {
                        prompt: q_prompt.to_string(),
                        options,
                        allow_freeform,
                    },
                );
                self.emit_state_change(
                    Some(state.session_id),
                    &state.agent_id,
                    AgentState::Running,
                    AgentState::WaitingForUser,
                    Some("clarification_question".into()),
                )
                .await?;

                let response = match self
                    .wait_for_input(req.clone(), Some(&state.cancel_token))
                    .await
                {
                    Ok(resp) => resp,
                    Err(err) => {
                        self.emit_state_change(
                            Some(state.session_id),
                            &state.agent_id,
                            AgentState::WaitingForUser,
                            AgentState::Cancelled,
                            Some(err.to_string()),
                        )
                        .await?;
                        return Ok(None);
                    }
                };

                self.bus
                    .emit(
                        Some(state.session_id),
                        DaemonEvent::InputResolved {
                            request_id: req.request_id,
                            session_id: state.session_id,
                            approved: response.approved,
                            answer: response.answer.clone(),
                            selected_option: response.selected_option.clone(),
                            cancelled: false,
                        },
                    )
                    .await?;
                self.emit_state_change(
                    Some(state.session_id),
                    &state.agent_id,
                    AgentState::WaitingForUser,
                    AgentState::Resumed,
                    None,
                )
                .await?;
                self.emit_state_change(
                    Some(state.session_id),
                    &state.agent_id,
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
                    _ = state.cancel_token.cancelled() => {
                        self.emit_state_change(
                            Some(state.session_id),
                            &state.agent_id,
                            AgentState::Running,
                            AgentState::Cancelled,
                            Some("cancelled by user".into()),
                        )
                        .await?;
                        return Ok(None);
                    }
                    res = self.execute_builtin_tool_inner(
                        state.session_id,
                        &state.agent_id,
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
                state.consecutive_nudges_without_progress = 0;
                state.consecutive_recovery_failures = 0;
                state.consecutive_stall_retries = 0;
                state.consecutive_loop_breaks = 0;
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
                        state.per_file_edit_failures.remove(&p_trimmed);
                        state.per_file_read_repeats.remove(&p_trimmed);
                    }
                } else if tool_name == builtin_tools::READ_FILE {
                    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
                        let p_trimmed = p.trim().to_string();
                        let count = state
                            .per_file_read_repeats
                            .entry(p_trimmed.clone())
                            .or_insert(0);
                        *count += 1;
                        if *count >= 3 && !state.strategy_recovery_injected.contains(&p_trimmed) {
                            state.strategy_recovery_injected.insert(p_trimmed.clone());
                            let rec_msg = format!(
                                    "Bu dosyada ({p_trimmed}) tekrarlayan okuma/düzenleme döngüsüne girdin; dosyayı tek seferde `write_file` ile temiz yaz ve testi çalıştır."
                                );
                            self.append_message(
                                state.session_id,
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
                                obj.insert("same_turn_current_file_preview".into(), read_out.value);
                            }
                        }
                    }
                    let err_count = state
                        .per_file_edit_failures
                        .entry(p_trimmed.clone())
                        .or_insert(0);
                    *err_count += 1;
                    if *err_count >= 3 {
                        if !state.strategy_recovery_injected.contains(&p_trimmed) {
                            state.strategy_recovery_injected.insert(p_trimmed.clone());
                            *err_count = 0;
                            let rec_msg = format!(
                                    "Bu dosyada ({p_trimmed}) düzenleme döngüsüne girdin; dosyayı tek seferde `write_file` ile temiz yaz ve testi çalıştır."
                                );
                            self.append_message(
                                state.session_id,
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
                    Some(state.session_id),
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
            let (tool_json, saved_tok) =
                context_engine
                    .budgeter
                    .budget_tool_output(&tool_name, &call_id, &raw_tool_json);
            context_engine.tracker.record_saved(saved_tok);
            self.append_message(
                state.session_id,
                &state.agent_id,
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
                state.session_id,
                &state.agent_id,
                fero_protocol::LoopExitReason::ToolLoopAborted {
                    file: Some(loop_file),
                },
            )
            .await?;
            return Ok(None);
        }

        Ok(Some(turn_had_only_schema_errors))
    }
}
