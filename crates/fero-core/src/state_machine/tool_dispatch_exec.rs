//! Built-in shell, terminal, plan, checklist, HITL, skill, Python, and MCP tool dispatch.

use chrono::Utc;
use fero_protocol::{
    ActionKind, CapabilityKind, DaemonEvent, InputKind, InputRequest, PermissionDecision,
};
use serde_json::Value;
use std::path::Path;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::prompt_builder::is_test_command;
use super::types::builtin_tools;
use super::AgentRuntime;
use crate::error::{CoreError, Result};
use crate::tools::ToolOutput;

impl AgentRuntime {
    pub(super) async fn execute_shell_plan_and_skill_tool(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
        workspace_root: &Path,
        already_approved: bool,
    ) -> Result<ToolOutput> {
        match tool_name {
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
            builtin_tools::SEARCH_SKILLS => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let all_skills = self
                    .registry
                    .list(Some(fero_protocol::CapabilityKind::Skill), None)
                    .await?;
                let idx = crate::registry::SkillIndex::from_descriptors(&all_skills);
                let hits = idx.search(query, limit);
                Ok(ToolOutput {
                    ok: true,
                    value: serde_json::json!({
                        "total_indexed": idx.len(),
                        "skills": hits.iter().map(|h| serde_json::json!({
                            "name": h.name,
                            "summary": h.summary,
                        })).collect::<Vec<_>>()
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
}
