use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[allow(unused_variables)]
pub(super) fn register_swarm_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
    live_config: &Arc<std::sync::RwLock<fero_protocol::WorkspaceConfig>>,
) {
    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.config.get", move |_params| {
            let swarm = swarm.clone();
            Box::pin(async move { Ok(serde_json::to_value(swarm.config())?) })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.config.set", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let mut cfg = swarm.config();
                if let Some(v) = params.get("enabled").and_then(|v| v.as_bool()) {
                    cfg.enabled = v;
                }
                if let Some(v) = params
                    .get("multi_provider_routing")
                    .and_then(|v| v.as_bool())
                {
                    cfg.multi_provider_routing = v;
                }
                if let Some(arr) = params.get("allowed_providers").and_then(|v| v.as_array()) {
                    cfg.allowed_providers = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect();
                }
                if let Some(tier) = params
                    .get("max_cost_tier")
                    .and_then(|v| v.as_str())
                    .and_then(fero_protocol::CostTier::parse)
                {
                    cfg.max_cost_tier = tier;
                }
                if let Some(v) = params.get("auto_failover").and_then(|v| v.as_bool()) {
                    cfg.auto_failover = v;
                }
                if let Some(v) = params.get("max_parallel_agents").and_then(|v| v.as_u64()) {
                    cfg.max_parallel_agents = v as u32;
                }
                if let Some(v) = params.get("max_depth").and_then(|v| v.as_u64()) {
                    cfg.max_depth = v as u32;
                }
                if let Some(v) = params.get("max_swarm_tokens").and_then(|v| v.as_u64()) {
                    cfg.max_swarm_tokens = v;
                }
                if let Some(v) = params.get("auto_merge_verified").and_then(|v| v.as_bool()) {
                    cfg.auto_merge_verified = v;
                }
                let updated = swarm.set_config(cfg).await?;
                Ok(serde_json::to_value(updated)?)
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.model_pool", move |_params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let cfg = swarm.config();
                let pool = swarm.model_pool_snapshot().await;
                Ok(serde_json::json!({
                    "multi_provider_routing": cfg.multi_provider_routing,
                    "allowed_providers": cfg.allowed_providers,
                    "max_cost_tier": cfg.max_cost_tier.as_str(),
                    "pool": pool,
                }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.pool.reset_breaker", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let provider =
                    params
                        .get("provider")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'provider'".into())
                        })?;
                let model = params.get("model").and_then(|v| v.as_str());
                let reset_count = swarm.reset_breaker(provider, model);
                let pool = swarm.model_pool_snapshot().await;
                Ok(serde_json::json!({
                    "reset_count": reset_count,
                    "pool": pool,
                }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.agents.list", move |_params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let profiles = swarm.list_profiles();
                Ok(serde_json::json!({ "agents": profiles }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.agents.upsert", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let profile: crate::swarm::profiles::AgentProfile = serde_json::from_value(params)?;
                let agents = swarm.upsert_profile(&profile)?;
                Ok(serde_json::json!({ "agents": agents }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.agents.delete", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let name = params.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
                    crate::error::CoreError::InvalidParams("missing 'name'".into())
                })?;
                let deleted = swarm.delete_profile(name)?;
                Ok(serde_json::json!({ "deleted": deleted, "agents": swarm.list_profiles() }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.list", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let limit = params
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50)
                    .clamp(1, 200) as usize;
                let runs = swarm.list_runs(limit).await?;
                Ok(serde_json::json!({ "runs": runs }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.inspect", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let info = swarm.inspect_run(agent_id).await?;
                Ok(serde_json::to_value(info)?)
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.steer", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let message = params
                    .get("message")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'message'".into())
                    })?;
                let delivered = swarm.steer_subagent(agent_id, message.to_string())?;
                Ok(serde_json::json!({ "delivered": delivered }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.reassign", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let provider =
                    params
                        .get("provider")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'provider'".into())
                        })?;
                let model = params
                    .get("model")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'model'".into())
                    })?;
                let think = params
                    .get("think_level")
                    .and_then(|v| v.as_str())
                    .and_then(fero_protocol::ThinkLevel::parse);
                let instruction = params
                    .get("instruction")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let report = swarm
                    .reassign_subagent(
                        agent_id,
                        provider,
                        model,
                        think,
                        instruction,
                        CancellationToken::new(),
                    )
                    .await?;
                Ok(serde_json::to_value(report)?)
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.resume", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let prompt = params
                    .get("prompt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Continue and complete your assigned task.");
                let report = swarm
                    .resume_subagent(agent_id, prompt, CancellationToken::new())
                    .await?;
                Ok(serde_json::to_value(report)?)
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.cancel", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let cancelled = swarm.cancel_subagent(agent_id);
                Ok(serde_json::json!({ "cancelled": cancelled }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.runs.merge", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let agent_id =
                    params
                        .get("agent_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'agent_id'".into())
                        })?;
                let strategy = match params.get("strategy").and_then(|v| v.as_str()) {
                    Some("squash") => crate::worktree::MergeStrategy::Squash,
                    _ => crate::worktree::MergeStrategy::Merge,
                };
                let outcome = swarm.merge_subagent(agent_id, strategy).await?;
                Ok(serde_json::to_value(outcome)?)
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.spawn", move |params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let session_id = params
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .unwrap_or_else(uuid::Uuid::new_v4);
                let tasks: Vec<crate::swarm::SwarmTaskSpec> = serde_json::from_value(
                    params
                        .get("tasks")
                        .cloned()
                        .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
                )?;
                let auto_merge = params
                    .get("auto_merge")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let results = swarm
                    .spawn_batch(
                        session_id,
                        tasks,
                        auto_merge,
                        tokio_util::sync::CancellationToken::new(),
                    )
                    .await?;
                Ok(serde_json::json!({ "results": results }))
            })
        });
    }

    {
        let swarm = components.swarm_coordinator.clone();
        dispatcher.register("swarm.status", move |_params| {
            let swarm = swarm.clone();
            Box::pin(async move {
                let tasks = swarm.status().await;
                Ok(serde_json::json!({ "tasks": tasks }))
            })
        });
    }

    {
        let wt = components.worktree_manager.clone();
        dispatcher.register("worktree.list", move |_params| {
            let wt = wt.clone();
            Box::pin(async move {
                let worktrees = wt.list().await?;
                Ok(serde_json::json!({ "worktrees": worktrees }))
            })
        });
    }

    {
        let wt = components.worktree_manager.clone();
        dispatcher.register("worktree.diff", move |params| {
            let wt = wt.clone();
            Box::pin(async move {
                let task_id = params.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
                let diff = wt.diff_summary(task_id).await?;
                Ok(serde_json::to_value(diff)?)
            })
        });
    }

    {
        let wt = components.worktree_manager.clone();
        dispatcher.register("worktree.merge", move |params| {
            let wt = wt.clone();
            Box::pin(async move {
                let task_id = params.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
                let strategy = match params.get("strategy").and_then(|v| v.as_str()) {
                    Some("squash") => crate::worktree::MergeStrategy::Squash,
                    _ => crate::worktree::MergeStrategy::Merge,
                };
                let outcome = wt.merge_back(task_id, strategy).await?;
                Ok(serde_json::to_value(outcome)?)
            })
        });
    }

    {
        let wt = components.worktree_manager.clone();
        dispatcher.register("worktree.cleanup", move |params| {
            let wt = wt.clone();
            Box::pin(async move {
                let task_id = params.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
                wt.cleanup(task_id).await?;
                Ok(serde_json::json!({ "cleaned": true }))
            })
        });
    }

    // =================== Zero-Token Automation RPCs (Phase 3B) ===================
    {
        let auto = components.automation_engine.clone();
        dispatcher.register("automation.list", move |_params| {
            let auto = auto.clone();
            Box::pin(async move {
                let automations = auto.list_status().await?;
                Ok(serde_json::json!({ "automations": automations }))
            })
        });
    }

    {
        let auto = components.automation_engine.clone();
        dispatcher.register("automation.enable", move |params| {
            let auto = auto.clone();
            Box::pin(async move {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                auto.set_enabled(name, true).await?;
                Ok(serde_json::json!({ "enabled": true }))
            })
        });
    }

    {
        let auto = components.automation_engine.clone();
        dispatcher.register("automation.disable", move |params| {
            let auto = auto.clone();
            Box::pin(async move {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                auto.set_enabled(name, false).await?;
                Ok(serde_json::json!({ "enabled": false }))
            })
        });
    }

    {
        let auto = components.automation_engine.clone();
        dispatcher.register("automation.trigger", move |params| {
            let auto = auto.clone();
            Box::pin(async move {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let bypass = params
                    .get("bypass_cooldown")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let outcome = auto.trigger_rule(name, bypass).await?;
                Ok(serde_json::to_value(outcome)?)
            })
        });
    }

    // tool.invoke_builtin - invoke builtin tools directly
}
