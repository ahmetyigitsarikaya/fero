use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;

#[allow(unused_variables)]
pub(super) fn register_chat_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
) {
    {
        let state_machine = components.state_machine.clone();
        let bus = components.bus.clone();
        let im = components.interaction_manager.clone();
        let storage_for_prompt = components.storage.clone();
        dispatcher.register("agent.prompt", move |params| {
            let state_machine = state_machine.clone();
            let bus = bus.clone();
            let im = im.clone();
            let storage = storage_for_prompt.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4);
                let agent_id = params
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                let prompt = params
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let modality = match params
                    .get("modality")
                    .and_then(|v| v.as_str())
                    .unwrap_or("text")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "voice" => fero_protocol::InputModality::Voice,
                    _ => fero_protocol::InputModality::Text,
                };
                let agent_id_bg = agent_id.clone();
                tokio::spawn(async move {
                    let is_interaction_app = storage
                        .get_session_kind(session_id)
                        .await
                        .unwrap_or_default()
                        == fero_protocol::SessionKind::InteractionApp;
                    if is_interaction_app {
                        im.set_enabled(true).await;
                        if im.config().default_mode == fero_protocol::InteractionMode::Off {
                            im.set_mode(fero_protocol::InteractionMode::Guide).await;
                        }
                    }
                    let interaction_active = im.config().enabled || is_interaction_app;
                    if interaction_active {
                        let _ = im.arbiter().ensure_agent_identity(&agent_id_bg).await;
                        im.arbiter()
                            .set_agent_state(
                                &agent_id_bg,
                                fero_protocol::InteractionState::Inspecting,
                            )
                            .await;
                    }
                    if let Err(err) = state_machine
                        .submit_prompt_with_modality(session_id, &agent_id_bg, &prompt, modality)
                        .await
                    {
                        let _ = bus
                            .emit(
                                Some(session_id),
                                fero_protocol::DaemonEvent::AgentStateChanged {
                                    agent_id: agent_id_bg.clone(),
                                    previous: fero_protocol::AgentState::Running,
                                    current: fero_protocol::AgentState::Failed,
                                    reason: Some(err.to_string()),
                                },
                            )
                            .await;
                    }
                    if interaction_active {
                        im.arbiter()
                            .set_agent_state(&agent_id_bg, fero_protocol::InteractionState::Idle)
                            .await;
                    }
                });
                Ok(serde_json::json!({ "accepted": true, "session_id": session_id }))
            })
        });
    }

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("agent.cancel", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Cancelled,
                    })?;
                let cancelled = state_machine.cancel_session(session_id).await;
                Ok(serde_json::json!({ "cancelled": cancelled }))
            })
        });
    }

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("input.list_pending", move |_params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                Ok(serde_json::to_value(
                    state_machine.list_pending_inputs().await,
                )?)
            })
        });
    }

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("input.respond", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let request_id = params
                    .get("request_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| {
                        crate::error::CoreError::InputRequestNotFound(uuid::Uuid::nil())
                    })?;
                let remember = params
                    .get("remember_for_session")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let remember_always = params
                    .get("remember_always")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let reason = params
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let selected_option = params
                    .get("selected_option")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let modified_args = params.get("modified_args").cloned();
                let decision = params.get("decision").and_then(|v| {
                    serde_json::from_value::<fero_protocol::InputDecision>(v.clone()).ok()
                });

                let mut response = if let Some(dec) = decision {
                    fero_protocol::InputResponse::with_decision(request_id, dec)
                } else if let Some(approved) = params.get("approved").and_then(|v| v.as_bool()) {
                    let mut resp =
                        fero_protocol::InputResponse::approval(request_id, approved, remember);
                    resp.remember_always = remember_always;
                    resp.reason = reason;
                    resp.modified_args = modified_args;
                    resp
                } else {
                    let answer = params
                        .get("answer")
                        .and_then(|v| v.as_str())
                        .or(selected_option.as_deref())
                        .unwrap_or("");
                    fero_protocol::InputResponse::answer(request_id, answer)
                };
                if response.selected_option.is_none() {
                    response.selected_option = selected_option;
                }
                state_machine.resolve_input(response).await?;
                Ok(serde_json::json!({ "resolved": true }))
            })
        });
    }

    {
        let registry = components.registry.clone();
        let gate = components.permission_gate.clone();
        let sandbox = components.sandbox.clone();
        let root = std::path::PathBuf::from(&components.config.project.root);
        dispatcher.register("tool.invoke", move |params| {
            let registry = registry.clone();
            let gate = gate.clone();
            let sandbox = sandbox.clone();
            let root = root.clone();
            Box::pin(async move {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("args").cloned().unwrap_or(serde_json::json!({}));
                let caps = registry
                    .list(Some(fero_protocol::CapabilityKind::PythonTool), None)
                    .await?;
                let tool = caps
                    .iter()
                    .find(|cap| cap.name == name)
                    .ok_or_else(|| crate::error::CoreError::CapabilityNotFound(name.into()))?;
                match gate
                    .evaluate(fero_protocol::ActionKind::RunPythonTool, name)
                    .await?
                {
                    fero_protocol::PermissionDecision::Allow => {}
                    fero_protocol::PermissionDecision::RequireApproval => {
                        return Err(crate::error::CoreError::PermissionDenied(
                            "approval required".into(),
                        ))
                    }
                    fero_protocol::PermissionDecision::Deny { reason } => {
                        return Err(crate::error::CoreError::PermissionDenied(reason))
                    }
                }
                let request = fero_protocol::JsonRpcRequest::new(
                    uuid::Uuid::new_v4().to_string(),
                    "execute",
                    args,
                );
                let raw_entry = std::path::Path::new(&tool.entrypoint_path);
                let resolved_entry = if raw_entry.is_absolute() {
                    raw_entry.to_path_buf()
                } else {
                    root.join(raw_entry)
                };
                let result = sandbox
                    .invoke(&resolved_entry, request, Some(&tool.id))
                    .await?;
                Ok(serde_json::to_value(result.response.result)?)
            })
        });
    }

    // session.compact - trigger context compaction

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("tool.invoke_builtin", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4);
                let agent_id = params
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let tool_name = params.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("args").cloned().unwrap_or(serde_json::json!({}));
                let output = state_machine
                    .execute_builtin_tool(session_id, agent_id, tool_name, &args)
                    .await?;
                Ok(serde_json::to_value(output)?)
            })
        });
    }
}
