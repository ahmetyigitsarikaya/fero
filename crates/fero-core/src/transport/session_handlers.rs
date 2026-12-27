use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;

#[allow(unused_variables)]
pub(super) fn register_session_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
) {
    {
        let config = components.config.clone();
        dispatcher.register(fero_protocol::methods::CONTEXT_STATUS, move |_params| {
            let config = config.clone();
            Box::pin(async move {
                Ok(serde_json::json!({
                    "context": config.context,
                    "thinking": config.thinking,
                    "swarm_defaults": config.swarm.defaults,
                }))
            })
        });
    }
    {
        let bus = components.bus.clone();
        dispatcher.register(fero_protocol::methods::CONTEXT_RESET, move |params| {
            let bus = bus.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok());
                let agent_id = params
                    .get("agent_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default")
                    .to_string();
                bus.broadcast_live(
                    session_id,
                    fero_protocol::DaemonEvent::ContextHardReset {
                        agent_id,
                        before_tokens: 0,
                        after_tokens: 0,
                    },
                )
                .await;
                Ok(serde_json::json!({ "ok": true }))
            })
        });
    }

    {
        let storage = components.storage.clone();
        let bus = components.bus.clone();
        let config = components.config.clone();
        let projects = components.project_registry.clone();
        let im = components.interaction_manager.clone();
        dispatcher.register("session.create", move |params| {
            let storage = storage.clone();
            let bus = bus.clone();
            let config = config.clone();
            let projects = projects.clone();
            let im = im.clone();
            Box::pin(async move {
                let profile = params
                    .get("profile")
                    .and_then(|v| v.as_str())
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(fero_protocol::PermissionProfile::Safe);
                let session_kind = params
                    .get("session_kind")
                    .map(|v| {
                        if let Some(s) = v.as_str() {
                            fero_protocol::SessionKind::from_scope_key(s)
                        } else {
                            serde_json::from_value::<fero_protocol::SessionKind>(v.clone())
                                .unwrap_or_default()
                        }
                    })
                    .unwrap_or_default();
                if session_kind == fero_protocol::SessionKind::InteractionApp {
                    im.set_enabled(true).await;
                    if im.config().default_mode == fero_protocol::InteractionMode::Off {
                        im.set_mode(fero_protocol::InteractionMode::Guide).await;
                    }
                }
                let session_id = uuid::Uuid::new_v4();
                storage
                    .create_session_with_kind(
                        session_id,
                        &config.project.root,
                        profile,
                        &session_kind,
                    )
                    .await?;
                let _ = projects
                    .touch_session(std::path::Path::new(&config.project.root), Some(session_id));
                bus.emit(
                    Some(session_id),
                    fero_protocol::DaemonEvent::SessionCreated {
                        session_id,
                        project_root: config.project.root.clone(),
                        profile,
                        session_kind: session_kind.clone(),
                    },
                )
                .await?;
                Ok(serde_json::json!({
                    "session_id": session_id,
                    "session_kind": session_kind.scope_key(),
                }))
            })
        });
    }

    {
        let storage = components.storage.clone();
        dispatcher.register("session.list", move |params| {
            let storage = storage.clone();
            Box::pin(async move {
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
                let include_all = params
                    .get("include_all")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let kind_filter = if include_all {
                    None
                } else if let Some(v) = params.get("session_kind") {
                    if let Some(s) = v.as_str() {
                        Some(fero_protocol::SessionKind::from_scope_key(s))
                    } else {
                        Some(
                            serde_json::from_value::<fero_protocol::SessionKind>(v.clone())
                                .unwrap_or_default(),
                        )
                    }
                } else {
                    Some(fero_protocol::SessionKind::MainWorkspace)
                };
                let sessions = storage
                    .list_sessions_filtered(limit, kind_filter.as_ref())
                    .await?;
                Ok(serde_json::json!({ "sessions": sessions }))
            })
        });
    }

    {
        let storage = components.storage.clone();
        dispatcher.register("session.history", move |params| {
            let storage = storage.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
                let offset = params.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                Ok(serde_json::to_value(
                    storage.get_events(session_id, limit, offset).await?,
                )?)
            })
        });
    }

    {
        let gate = components.permission_gate.clone();
        dispatcher.register("profile.get", move |_params| {
            let gate = gate.clone();
            Box::pin(async move {
                Ok(serde_json::json!({ "profile": gate.current_profile_async().await.as_str() }))
            })
        });
    }

    {
        let gate = components.permission_gate.clone();
        let bus = components.bus.clone();
        dispatcher.register("profile.set", move |params| {
            let gate = gate.clone();
            let bus = bus.clone();
            Box::pin(async move {
                let profile = params
                    .get("profile")
                    .and_then(|v| v.as_str())
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(fero_protocol::PermissionProfile::Safe);
                let previous = gate.current_profile_async().await;
                gate.set_profile_async(profile).await;
                tokio::spawn(async move {
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::ProfileChanged {
                                previous,
                                current: profile,
                            },
                        )
                        .await;
                });
                Ok(serde_json::json!({ "profile": profile.as_str() }))
            })
        });
    }

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("session.snapshots", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let snapshots = state_machine.list_snapshots(session_id).await?;
                Ok(serde_json::json!({ "snapshots": snapshots }))
            })
        });
    }

    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("session.compact", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let compacted = state_machine.maybe_compact(session_id).await?;
                Ok(serde_json::json!({ "compacted": compacted }))
            })
        });
    }

    // session.snapshot - create a snapshot
    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("session.snapshot", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let label = params
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("snapshot");
                let reason = params
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("manual snapshot");
                let snapshot_id = state_machine
                    .create_snapshot(session_id, label, reason)
                    .await?;
                Ok(serde_json::json!({ "snapshot_id": snapshot_id }))
            })
        });
    }

    // session.snapshot_diff - read-only unified diff between snapshot backup and current workspace
    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("session.snapshot_diff", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let snapshot_id = params
                    .get("snapshot_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let diff = state_machine.snapshot_diff(session_id, snapshot_id).await?;
                Ok(diff)
            })
        });
    }

    // session.rollback - rollback to a snapshot
    {
        let state_machine = components.state_machine.clone();
        dispatcher.register("session.rollback", move |params| {
            let state_machine = state_machine.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                    .ok_or_else(|| crate::error::CoreError::InvalidStateTransition {
                        current: fero_protocol::AgentState::Idle,
                        next: fero_protocol::AgentState::Failed,
                    })?;
                let snapshot_id = params
                    .get("snapshot_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                state_machine
                    .rollback_snapshot(session_id, snapshot_id)
                    .await?;
                Ok(serde_json::json!({ "rolled_back": true }))
            })
        });
    }

    // ast.map - tree-sitter compact workspace symbol map

    {
        let projects = components.project_registry.clone();
        let root = components.config.project.root.clone();
        dispatcher.register("project.register", move |params| {
            let projects = projects.clone();
            let root = root.clone();
            Box::pin(async move {
                let path_str = params.get("path").and_then(|v| v.as_str()).unwrap_or(&root);
                let name = params.get("name").and_then(|v| v.as_str());
                let default_profile = params
                    .get("default_profile")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse().ok());
                let notes = params
                    .get("notes")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let rec = projects.register(
                    std::path::Path::new(path_str),
                    name,
                    default_profile,
                    notes,
                )?;
                Ok(serde_json::to_value(rec)?)
            })
        });
    }

    {
        let projects = components.project_registry.clone();
        dispatcher.register("project.list", move |_params| {
            let projects = projects.clone();
            Box::pin(async move {
                let list = projects.list()?;
                Ok(serde_json::json!({ "projects": list }))
            })
        });
    }

    {
        let projects = components.project_registry.clone();
        dispatcher.register("project.remove", move |params| {
            let projects = projects.clone();
            Box::pin(async move {
                let name_or_id = params
                    .get("name_or_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let removed = projects.remove(name_or_id)?;
                Ok(serde_json::json!({ "removed": removed }))
            })
        });
    }

    {
        let projects = components.project_registry.clone();
        let meta = components.config.project.clone();
        dispatcher.register("project.current", move |_params| {
            let projects = projects.clone();
            let meta = meta.clone();
            Box::pin(async move {
                let record = projects.find_by_root(std::path::Path::new(&meta.root))?;
                Ok(serde_json::json!({
                    "workspace": meta,
                    "registered": record,
                }))
            })
        });
    }

    {
        let projects = components.project_registry.clone();
        dispatcher.register("project.open", move |params| {
            let projects = projects.clone();
            Box::pin(async move {
                let name_or_id = params
                    .get("name_or_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let info = projects.open(name_or_id)?;
                Ok(serde_json::to_value(info)?)
            })
        });
    }

    // =================== Swarm v2 & Git Worktree RPCs ===================
}
