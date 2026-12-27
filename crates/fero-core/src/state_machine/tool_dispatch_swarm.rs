//! Built-in Swarm orchestration and Blackboard tool dispatch.

use fero_protocol::DaemonEvent;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::types::builtin_tools;
use super::AgentRuntime;
use crate::error::{CoreError, Result};
use crate::tools::ToolOutput;

impl AgentRuntime {
    pub(super) async fn execute_swarm_and_blackboard_tool(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
    ) -> Result<ToolOutput> {
        match tool_name {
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
            _ => Err(CoreError::InvalidParams(format!(
                "unknown swarm tool: {tool_name}"
            ))),
        }
    }
}
