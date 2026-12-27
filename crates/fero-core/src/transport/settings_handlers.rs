use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;

#[allow(unused_variables)]
pub(super) fn register_settings_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
    live_config: &Arc<std::sync::RwLock<fero_protocol::WorkspaceConfig>>,
    started_at: std::time::Instant,
) {
    {
        let live_config = live_config.clone();
        let gate = components.permission_gate.clone();
        let llm_router = components.llm_router.clone();
        let swarm = components.swarm_coordinator.clone();
        let telemetry = components.telemetry.clone();
        let voice_mgr = components.voice_manager.clone();
        let interaction_mgr = components.interaction_manager.clone();
        dispatcher.register("config.get", move |_params| {
                let live_config = live_config.clone();
                let gate = gate.clone();
                let llm_router = llm_router.clone();
                let swarm = swarm.clone();
                let telemetry = telemetry.clone();
                let voice_mgr = voice_mgr.clone();
                let interaction_mgr = interaction_mgr.clone();
                Box::pin(async move {
                    let cfg = live_config
                        .read()
                        .map(|g| g.clone())
                        .unwrap_or_else(|e| e.into_inner().clone());
                    let voice_cfg = voice_mgr.config().await;
                    let interaction_cfg = interaction_mgr.config();
                    let active_cfg = llm_router.active_config().await;
                    let think_level = llm_router.think_level().await;
                    let active_profile = gate.current_profile_async().await;
                    let rules = gate.list_persistent_rules().await;
                    let swarm_cfg = swarm.config();
                    let global_cfg_path = crate::config::resolve_fero_home()
                        .map(|h| h.join(".fero").join("config.toml").to_string_lossy().to_string())
                        .unwrap_or_default();
                    let project_cfg_path = std::path::Path::new(&cfg.project.root)
                        .join(".fero")
                        .join("config.toml")
                        .to_string_lossy()
                        .to_string();
                    let clean_ws = crate::tools::strip_windows_verbatim_prefix(
                        std::path::Path::new(&cfg.project.root),
                    );
                    Ok(serde_json::json!({
                        "general": {
                            "default_profile": cfg.default_profile.as_str(),
                            "auto_seed_skills_on_project_add": cfg.auto_seed_skills_on_project_add,
                            "workspace_root": clean_ws.to_string_lossy(),
                            "global_config_path": global_cfg_path,
                            "project_config_path": project_cfg_path,
                        },
                        "llm": {
                            "active_provider": active_cfg.id,
                            "active_model": active_cfg.model,
                            "has_api_key": crate::llm::has_api_key_configured(&active_cfg),
                            "api_key_env": active_cfg.api_key_env,
                            "think_level": think_level.as_str(),
                            "max_context_tokens": active_cfg.context_window.unwrap_or(cfg.max_context_tokens),
                            "max_agent_turns": cfg.max_agent_turns,
                            "max_auto_continues": cfg.max_auto_continues,
                            "compaction_threshold_ratio": cfg.compaction_threshold_ratio,
                            "stream_enabled": cfg.stream_enabled,
                            "request_timeout_sec": cfg.request_timeout_sec,
                        },
                        "swarm": swarm_cfg,
                        "voice": voice_cfg,
                        "interaction": interaction_cfg,
                        "permissions": {
                            "active_profile": active_profile.as_str(),
                            "shell_default_timeout_ms": cfg.shell_default_timeout_ms,
                            "shell_max_timeout_ms": cfg.shell_max_timeout_ms,
                            "allow_always_rules": rules,
                        },
                        "automations": {
                            "enabled": cfg.automations_enabled,
                            "default_cooldown_sec": cfg.default_cooldown_sec,
                            "default_daily_token_budget": cfg.default_daily_token_budget,
                        },
                        "telemetry": {
                            "log_level": cfg.log_level,
                            "log_dir": crate::tools::strip_windows_verbatim_prefix(telemetry.log_dir()).to_string_lossy(),
                            "max_log_file_mb": cfg.max_log_file_mb,
                            "retain_days": cfg.retain_days,
                        },
                    }))
                })
            });
    }

    {
        let live_config = live_config.clone();
        let gate = components.permission_gate.clone();
        let llm_router = components.llm_router.clone();
        let swarm = components.swarm_coordinator.clone();
        let voice_mgr = components.voice_manager.clone();
        let interaction_mgr = components.interaction_manager.clone();
        let bus = components.bus.clone();
        let telemetry = components.telemetry.clone();
        dispatcher.register("config.update", move |params| {
            let live_config = live_config.clone();
            let gate = gate.clone();
            let llm_router = llm_router.clone();
            let swarm = swarm.clone();
            let voice_mgr = voice_mgr.clone();
            let interaction_mgr = interaction_mgr.clone();
            let bus = bus.clone();
            let telemetry = telemetry.clone();
            Box::pin(async move {
                let scope = params
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .map(|s| {
                        if s.eq_ignore_ascii_case("project") {
                            "project".to_string()
                        } else {
                            "global".to_string()
                        }
                    })
                    .unwrap_or_else(|| "global".to_string());

                let project_root = {
                    let g = live_config
                        .read()
                        .map(|g| g.project.root.clone())
                        .unwrap_or_default();
                    std::path::PathBuf::from(g)
                };

                let (_path, mut runtime) =
                    crate::config::load_scoped_runtime_config(&project_root, &scope)
                        .map_err(|e| crate::error::CoreError::Config(e.to_string()))?;

                let mut sections: Vec<String> = Vec::new();
                let mut new_profile: Option<fero_protocol::PermissionProfile> = None;
                let mut new_think: Option<fero_protocol::ThinkLevel> = None;
                let mut updated_swarm: Option<fero_protocol::SwarmConfig> = None;
                let mut updated_voice: Option<fero_protocol::VoiceConfig> = None;
                let mut updated_interaction: Option<fero_protocol::InteractionConfig> = None;

                if let Some(gen_obj) = params.get("general").and_then(|v| v.as_object()) {
                    sections.push("general".into());
                    if let Some(p) = gen_obj.get("default_profile").and_then(|v| v.as_str()) {
                        if let Ok(parsed) = p.parse::<fero_protocol::PermissionProfile>() {
                            runtime.default_profile = parsed.as_str().to_string();
                            new_profile = Some(parsed);
                        }
                    }
                    if let Some(b) = gen_obj
                        .get("auto_seed_skills_on_project_add")
                        .and_then(|v| v.as_bool())
                    {
                        runtime.auto_seed_skills_on_project_add = b;
                    }
                }

                if let Some(llm_obj) = params.get("llm").and_then(|v| v.as_object()) {
                    sections.push("llm".into());
                    if let Some(tl) = llm_obj
                        .get("think_level")
                        .and_then(|v| v.as_str())
                        .and_then(fero_protocol::ThinkLevel::parse)
                    {
                        runtime.think_level = tl;
                        new_think = Some(tl);
                    }
                    if let Some(ctx) = llm_obj.get("max_context_tokens").and_then(|v| v.as_u64()) {
                        runtime.max_context_tokens = (ctx as u32).clamp(4_096, 2_000_000);
                    }
                    if let Some(mt) = llm_obj.get("max_agent_turns").and_then(|v| v.as_u64()) {
                        runtime.max_agent_turns = (mt as u32).clamp(10, 150);
                    }
                    if let Some(ac) = llm_obj.get("max_auto_continues").and_then(|v| v.as_u64()) {
                        runtime.max_auto_continues = (ac as u32).clamp(0, 15);
                    }
                    if let Some(ratio) = llm_obj
                        .get("compaction_threshold_ratio")
                        .and_then(|v| v.as_f64())
                    {
                        runtime.compaction_threshold_ratio = (ratio as f32).clamp(0.4, 0.95);
                    }
                    if let Some(se) = llm_obj.get("stream_enabled").and_then(|v| v.as_bool()) {
                        runtime.stream_enabled = se;
                    }
                    if let Some(to) = llm_obj.get("request_timeout_sec").and_then(|v| v.as_u64()) {
                        runtime.request_timeout_sec = to.clamp(10, 600);
                    }
                }

                if let Some(sw_obj) = params.get("swarm").and_then(|v| v.as_object()) {
                    sections.push("swarm".into());
                    let mut sw = swarm.config();
                    if let Some(v) = sw_obj.get("enabled").and_then(|v| v.as_bool()) {
                        sw.enabled = v;
                    }
                    if let Some(v) = sw_obj
                        .get("multi_provider_routing")
                        .and_then(|v| v.as_bool())
                    {
                        sw.multi_provider_routing = v;
                    }
                    if let Some(arr) = sw_obj.get("allowed_providers").and_then(|v| v.as_array()) {
                        sw.allowed_providers = arr
                            .iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect();
                    }
                    if let Some(tier) = sw_obj
                        .get("max_cost_tier")
                        .and_then(|v| v.as_str())
                        .and_then(fero_protocol::CostTier::parse)
                    {
                        sw.max_cost_tier = tier;
                    }
                    if let Some(v) = sw_obj.get("auto_failover").and_then(|v| v.as_bool()) {
                        sw.auto_failover = v;
                    }
                    if let Some(v) = sw_obj.get("max_parallel_agents").and_then(|v| v.as_u64()) {
                        sw.max_parallel_agents = v as u32;
                    }
                    if let Some(v) = sw_obj.get("max_depth").and_then(|v| v.as_u64()) {
                        sw.max_depth = v as u32;
                    }
                    if let Some(v) = sw_obj.get("max_swarm_tokens").and_then(|v| v.as_u64()) {
                        sw.max_swarm_tokens = v;
                    }
                    if let Some(v) = sw_obj
                        .get("default_subagent_max_turns")
                        .and_then(|v| v.as_u64())
                    {
                        sw.default_subagent_max_turns = v as u32;
                    }
                    if let Some(v) = sw_obj
                        .get("default_subagent_max_tokens")
                        .and_then(|v| v.as_u64())
                    {
                        sw.default_subagent_max_tokens = v;
                    }
                    if let Some(v) = sw_obj
                        .get("subagent_turn_timeout_sec")
                        .and_then(|v| v.as_u64())
                    {
                        sw.subagent_turn_timeout_sec = v;
                    }
                    if let Some(v) = sw_obj
                        .get("subagent_total_timeout_sec")
                        .and_then(|v| v.as_u64())
                    {
                        sw.subagent_total_timeout_sec = v;
                    }
                    if let Some(v) = sw_obj.get("auto_merge_verified").and_then(|v| v.as_bool()) {
                        sw.auto_merge_verified = v;
                    }
                    if let Some(v) = sw_obj.get("max_tool_loop_repeats").and_then(|v| v.as_u64()) {
                        sw.max_tool_loop_repeats = v as u32;
                    }
                    let sanitized = sw.sanitized();
                    runtime.swarm = sanitized.clone();
                    runtime.max_parallel_agents = sanitized.max_parallel_agents;
                    updated_swarm = Some(sanitized);
                }

                if let Some(voice_val) = params.get("voice") {
                    if !voice_val.is_null() {
                        sections.push("voice".into());
                        let mut merged = serde_json::to_value(&runtime.voice).unwrap_or_default();
                        if let (Some(dst), Some(src)) =
                            (merged.as_object_mut(), voice_val.as_object())
                        {
                            for (k, v) in src {
                                if k == "stt" || k == "tts" {
                                    if let (Some(sub_dst), Some(sub_src)) = (
                                        dst.get_mut(k).and_then(|x| x.as_object_mut()),
                                        v.as_object(),
                                    ) {
                                        for (sk, sv) in sub_src {
                                            sub_dst.insert(sk.clone(), sv.clone());
                                        }
                                        continue;
                                    }
                                }
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                        let vc: fero_protocol::VoiceConfig = serde_json::from_value(merged)
                            .map_err(|e| {
                                crate::error::CoreError::InvalidParams(format!(
                                    "invalid voice config: {e}"
                                ))
                            })?;
                        let sanitized = vc.sanitized();
                        runtime.voice = sanitized.clone();
                        updated_voice = Some(sanitized);
                    }
                }

                if let Some(inter_val) = params.get("interaction") {
                    if !inter_val.is_null() {
                        sections.push("interaction".into());
                        let mut merged =
                            serde_json::to_value(&runtime.interaction).unwrap_or_default();
                        if let (Some(dst), Some(src)) =
                            (merged.as_object_mut(), inter_val.as_object())
                        {
                            for (k, v) in src {
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                        let ic: fero_protocol::InteractionConfig = serde_json::from_value(merged)
                            .map_err(|e| {
                            crate::error::CoreError::InvalidParams(format!(
                                "invalid interaction config: {e}"
                            ))
                        })?;
                        let sanitized = ic.sanitized();
                        runtime.interaction = sanitized.clone();
                        updated_interaction = Some(sanitized);
                    }
                }

                if let Some(perm_obj) = params.get("permissions").and_then(|v| v.as_object()) {
                    sections.push("permissions".into());
                    if let Some(p) = perm_obj.get("active_profile").and_then(|v| v.as_str()) {
                        if let Ok(parsed) = p.parse::<fero_protocol::PermissionProfile>() {
                            runtime.default_profile = parsed.as_str().to_string();
                            new_profile = Some(parsed);
                        }
                    }
                    if let Some(ms) = perm_obj
                        .get("shell_default_timeout_ms")
                        .and_then(|v| v.as_u64())
                    {
                        runtime.shell_default_timeout_ms = ms.clamp(1_000, 600_000);
                    }
                    if let Some(ms) = perm_obj
                        .get("shell_max_timeout_ms")
                        .and_then(|v| v.as_u64())
                    {
                        runtime.shell_max_timeout_ms = ms.clamp(5_000, 1_800_000);
                    }
                }

                if let Some(auto_obj) = params.get("automations").and_then(|v| v.as_object()) {
                    sections.push("automations".into());
                    if let Some(en) = auto_obj.get("enabled").and_then(|v| v.as_bool()) {
                        runtime.automations_enabled = en;
                    }
                    if let Some(cd) = auto_obj
                        .get("default_cooldown_sec")
                        .and_then(|v| v.as_u64())
                    {
                        runtime.default_cooldown_sec = cd.clamp(5, 86_400);
                    }
                    if let Some(bud) = auto_obj
                        .get("default_daily_token_budget")
                        .and_then(|v| v.as_u64())
                    {
                        runtime.default_daily_token_budget = bud.max(1_000);
                    }
                }

                if let Some(tel_obj) = params.get("telemetry").and_then(|v| v.as_object()) {
                    sections.push("telemetry".into());
                    if let Some(lvl) = tel_obj.get("log_level").and_then(|v| v.as_str()) {
                        let clean = match lvl.trim().to_ascii_lowercase().as_str() {
                            "debug" | "info" | "warn" | "error" => lvl.trim().to_ascii_lowercase(),
                            _ => "info".to_string(),
                        };
                        runtime.log_level = clean;
                    }
                    if let Some(mb) = tel_obj.get("max_log_file_mb").and_then(|v| v.as_u64()) {
                        runtime.max_log_file_mb = (mb as u32).clamp(1, 500);
                    }
                    if let Some(days) = tel_obj.get("retain_days").and_then(|v| v.as_u64()) {
                        runtime.retain_days = (days as u32).clamp(1, 365);
                    }
                }

                // Persist atomically to chosen scope
                let saved_path =
                    crate::config::save_scoped_runtime_config(&project_root, &scope, &runtime)
                        .map_err(|e| crate::error::CoreError::Config(e.to_string()))?;

                // Hot-apply to live in-memory WorkspaceConfig (short sync lock, dropped before awaits)
                if let Ok(mut g) = live_config.write() {
                    if let Some(p) = new_profile {
                        g.default_profile = p;
                    }
                    g.auto_seed_skills_on_project_add = runtime.auto_seed_skills_on_project_add;
                    g.max_context_tokens = runtime.max_context_tokens;
                    g.max_agent_turns = runtime.max_agent_turns;
                    g.max_auto_continues = runtime.max_auto_continues;
                    g.compaction_threshold_ratio = runtime.compaction_threshold_ratio;
                    g.stream_enabled = runtime.stream_enabled;
                    g.request_timeout_sec = runtime.request_timeout_sec;
                    g.shell_default_timeout_ms = runtime.shell_default_timeout_ms;
                    g.shell_max_timeout_ms = runtime.shell_max_timeout_ms;
                    g.automations_enabled = runtime.automations_enabled;
                    g.default_cooldown_sec = runtime.default_cooldown_sec;
                    g.default_daily_token_budget = runtime.default_daily_token_budget;
                    g.log_level = runtime.log_level.clone();
                    g.max_log_file_mb = runtime.max_log_file_mb;
                    g.retain_days = runtime.retain_days;
                    if let Some(tl) = new_think {
                        g.think_level = tl;
                    }
                    if let Some(ref sw) = updated_swarm {
                        g.swarm = sw.clone();
                        g.max_parallel_agents = sw.max_parallel_agents;
                    }
                    if let Some(ref vc) = updated_voice {
                        g.voice = vc.clone();
                    }
                    if let Some(ref ic) = updated_interaction {
                        g.interaction = ic.clone();
                    }
                }
                if let Some(ref vc) = updated_voice {
                    voice_mgr.update_config(vc.clone()).await;
                }
                if let Some(ref ic) = updated_interaction {
                    interaction_mgr.update_config(ic.clone()).await;
                }

                // Hot-apply live subsystems & broadcast events
                if let Some(p) = new_profile {
                    let prev = gate.current_profile_async().await;
                    if prev != p {
                        gate.set_profile_async(p).await;
                        let _ = bus
                            .emit(
                                None,
                                fero_protocol::DaemonEvent::ProfileChanged {
                                    previous: prev,
                                    current: p,
                                },
                            )
                            .await;
                    }
                }
                if let Some(tl) = new_think {
                    llm_router.set_think_level(tl).await;
                    let prov = llm_router.active_provider_name().await;
                    let mdl = llm_router.active_model_name().await;
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::ModelChanged {
                                provider: prov,
                                model: mdl,
                                think_level: tl,
                            },
                        )
                        .await;
                }
                if let Some(sw) = updated_swarm {
                    let _ = swarm.set_config_in_memory(sw.clone());
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::SwarmConfigChanged { config: sw },
                        )
                        .await;
                }

                telemetry.record(crate::telemetry::StructuredLogRecord {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    level: "info".into(),
                    target: "config::update".into(),
                    message: format!("Updated config (scope={}, sections={:?})", scope, sections),
                    session_id: None,
                    turn_id: None,
                    request_id: None,
                    provider: None,
                    model: None,
                    duration_ms: None,
                    extra: Some(serde_json::json!({
                        "scope": scope,
                        "sections": sections,
                        "saved_path": saved_path.to_string_lossy(),
                    })),
                });

                let _ = bus
                    .emit(
                        None,
                        fero_protocol::DaemonEvent::ConfigChanged {
                            scope: scope.clone(),
                            sections: sections.clone(),
                        },
                    )
                    .await;

                Ok(serde_json::json!({
                    "updated": true,
                    "scope": scope,
                    "sections": sections,
                    "saved_path": saved_path.to_string_lossy(),
                }))
            })
        });
    }

    {
        let gate = components.permission_gate.clone();
        dispatcher.register("permissions.rules.list", move |_params| {
            let gate = gate.clone();
            Box::pin(async move {
                let rules = gate.list_persistent_rules().await;
                Ok(serde_json::json!({ "rules": rules }))
            })
        });
    }

    {
        let gate = components.permission_gate.clone();
        dispatcher.register("permissions.rules.add", move |params| {
            let gate = gate.clone();
            Box::pin(async move {
                let action = params
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'action'".into())
                    })?;
                let target = params
                    .get("target")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'target'".into())
                    })?;
                let rules = gate.add_persistent_rule(action, target).await?;
                Ok(serde_json::json!({ "rules": rules }))
            })
        });
    }

    {
        let gate = components.permission_gate.clone();
        dispatcher.register("permissions.rules.delete", move |params| {
            let gate = gate.clone();
            Box::pin(async move {
                let action = params
                    .get("action")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'action'".into())
                    })?;
                let target = params
                    .get("target")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'target'".into())
                    })?;
                let deleted = gate.delete_persistent_rule(action, target).await?;
                let rules = gate.list_persistent_rules().await;
                Ok(serde_json::json!({ "deleted": deleted, "rules": rules }))
            })
        });
    }

    {
        let storage = components.storage.clone();
        let config = components.config.clone();
        let gate = components.permission_gate.clone();
        let llm_router = components.llm_router.clone();
        let telemetry = components.telemetry.clone();
        let mcp_manager = components.mcp_manager.clone();
        dispatcher.register("daemon.health", move |_params| {
                let storage = storage.clone();
                let config = config.clone();
                let gate = gate.clone();
                let llm_router = llm_router.clone();
                let telemetry = telemetry.clone();
                let mcp_manager = mcp_manager.clone();
                Box::pin(async move {
                    let counts = storage.capability_count().await?;
                    let active_cfg = llm_router.active_config().await;
                    let provider_id = active_cfg.id.clone();
                    let model_id = active_cfg.model.clone();
                    let effective_ctx = active_cfg
                        .context_window
                        .unwrap_or(config.max_context_tokens);
                    let think_level = llm_router.think_level().await;
                    let brain_memory = mcp_manager.brain_status().await;
                    let meta = crate::llm::infer_model_metadata(
                        active_cfg.kind,
                        active_cfg.preset.as_deref(),
                        &model_id,
                    );
                    let supports_thinking = active_cfg
                        .supports_thinking
                        .unwrap_or(meta.supports_thinking);
                    Ok(serde_json::json!({
                        "status": "healthy",
                        "version": env!("CARGO_PKG_VERSION"),
                        "pid": std::process::id(),
                        "project_root": config.project.root,
                        "project_name": config.project.name,
                        "profile": gate.current_profile_async().await.as_str(),
                        "provider": provider_id,
                        "active_provider": provider_id,
                        "model": model_id,
                        "active_model": model_id,
                        "think_level": think_level.as_str(),
                        "supports_thinking": supports_thinking,
                        "supported_think_levels": if supports_thinking { meta.supported_think_levels } else { Vec::new() },
                        "max_context_tokens": effective_ctx,
                        "capabilities": counts,
                        "brain_memory": brain_memory,
                        "uv_available": crate::config::find_uv_binary().is_some(),
                        "log_dir": telemetry.log_dir().to_string_lossy(),
                        "uptime_secs": started_at.elapsed().as_secs(),
                    }))
                })
            });
    }

    // Managed Hidden Streaming Terminal RPCs
}
