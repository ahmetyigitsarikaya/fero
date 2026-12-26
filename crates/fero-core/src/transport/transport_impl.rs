//! TransportManager implementation.

use std::sync::Arc;
use std::time::Duration;

use fero_protocol::{WorkspaceConfig, DEFAULT_WS_PORT};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::error::Result;
use crate::transport::handler::JsonRpcDispatcher;
use crate::transport::ipc::IpcServer;
use crate::transport::ws::WsServer;

/// Grouped daemon components passed into transport startup.
#[derive(Clone)]
pub struct TransportComponents {
    pub config: WorkspaceConfig,
    pub storage: Arc<crate::storage::SqliteStore>,
    pub telemetry: Arc<crate::telemetry::TelemetryLogger>,
    pub registry: crate::registry::CapabilityRegistry,
    pub bus: crate::bus::EventBus,
    pub permission_gate: crate::permission::PermissionGate,
    pub sandbox: crate::sandbox::UvToolRunner,
    pub llm_router: crate::llm::ProviderRouter,
    pub state_machine: crate::state_machine::AgentRuntime,
    pub secret_vault: crate::permission::SecretVault,
    pub blackboard: crate::bus::Blackboard,
    pub ast_indexer: crate::ast::AstIndexer,
    pub mcp_manager: crate::mcp::McpManager,
    pub project_registry: crate::projects::ProjectRegistry,
    pub worktree_manager: crate::worktree::WorktreeManager,
    pub terminal_manager: crate::terminal::TerminalManager,
    pub browser_manager: crate::browser::BrowserManager,
    pub checkpoint_manager: crate::checkpoint::CheckpointManager,
    pub voice_manager: crate::voice::VoiceManager,
    pub interaction_manager: crate::interaction::InteractionManager,
    pub swarm_coordinator: crate::swarm::SwarmCoordinator,
    pub automation_engine: crate::automation::AutomationEngine,
}

/// Manages WebSocket and IPC transport servers.
pub struct TransportManager {
    config: WorkspaceConfig,
    dispatcher: Arc<JsonRpcDispatcher>,
    ws_server: Option<WsServer>,
    ipc_server: Option<IpcServer>,
    shutdown: CancellationToken,
    started_at: std::time::Instant,
}

impl TransportManager {
    pub fn new(config: WorkspaceConfig) -> Self {
        Self {
            config,
            dispatcher: Arc::new(JsonRpcDispatcher::new()),
            ws_server: None,
            ipc_server: None,
            shutdown: CancellationToken::new(),
            started_at: std::time::Instant::now(),
        }
    }

    /// Register all daemon JSON-RPC methods and return the dispatcher (useful for direct RPC tests).
    pub fn build_dispatcher(&self, components: &TransportComponents) -> Arc<JsonRpcDispatcher> {
        self.register_methods(components);
        self.dispatcher.clone()
    }

    pub async fn run_with_components(&mut self, components: TransportComponents) -> Result<()> {
        let config = components.config.clone();
        self.register_methods(&components);

        let ws_port = std::env::var("FERO_WS_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(DEFAULT_WS_PORT);

        let mut ws = WsServer::new(ws_port, self.dispatcher.clone());
        ws.start().await?;

        let workspace_root = std::path::Path::new(&config.project.root);
        let state_dir = std::path::Path::new(&config.project.state_dir);
        let ipc = IpcServer::new(self.dispatcher.clone(), workspace_root, state_dir);
        ipc.start().await?;

        let actual_ws_port = ws.bound_port().unwrap_or(ws_port);
        self.write_daemon_descriptor(actual_ws_port, ipc.endpoint())
            .await?;

        let mut event_rx = components.bus.subscribe();
        let ws_broadcast = ws.broadcaster();
        tokio::spawn(async move {
            loop {
                match event_rx.recv().await {
                    Ok(env) => {
                        let _ = ws_broadcast.send(env);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let _watcher = crate::registry::CapabilityWatcher::start_with_bus(
            workspace_root,
            Arc::new(components.registry.clone()),
            config.clone(),
            Some(components.bus.clone()),
        )
        .ok();

        let _ = components.registry.full_reindex(&config.project).await;
        let _ = components.swarm_coordinator.reconcile_on_startup().await;
        let _ = components.automation_engine.reload().await;
        // Auto-connect configured MCP servers (e.g. global agent-brain) in the background
        // so MCP tools are immediately available without blocking daemon startup.
        {
            let mcp_mgr = components.mcp_manager.clone();
            let bus = components.bus.clone();
            let agent_md = config.project.agent_md_path.clone();
            tokio::spawn(async move {
                if let Ok((_, counts)) = mcp_mgr.refresh_all().await {
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::CapabilityIndexUpdated {
                                total: counts.total,
                                skills: counts.skills,
                                python_tools: counts.python_tools,
                                mcp_tools: counts.mcp_tools,
                                slash_commands: counts.slash_commands,
                                automations: counts.automations,
                                agent_md_path: agent_md,
                            },
                        )
                        .await;
                }
            });
        }
        components
            .automation_engine
            .clone()
            .start_background(self.shutdown.clone());

        self.ws_server = Some(ws);
        self.ipc_server = Some(ipc);

        loop {
            tokio::select! {
                _ = sleep(Duration::from_secs(1)) => {}
                _ = self.shutdown.cancelled() => break,
            }
        }
        if let Some(watcher) = _watcher {
            let _ = watcher.stop().await;
        }
        let _ = components.worktree_manager.prune_orphans().await;
        components.terminal_manager.shutdown_all().await;
        components.mcp_manager.shutdown_all().await;
        Ok(())
    }

    fn register_methods(&self, components: &TransportComponents) {
        let dispatcher = self.dispatcher.clone();
        let started_at = self.started_at;

        let live_config = Arc::new(std::sync::RwLock::new(components.config.clone()));

        {
            let storage = components.storage.clone();
            let config = components.config.clone();
            let gate = components.permission_gate.clone();
            let llm_router = components.llm_router.clone();
            let telemetry = components.telemetry.clone();
            let mcp_manager = components.mcp_manager.clone();
            let swarm = components.swarm_coordinator.clone();
            dispatcher.register("daemon.doctor", move |_params| {
                let storage = storage.clone();
                let config = config.clone();
                let gate = gate.clone();
                let llm_router = llm_router.clone();
                let telemetry = telemetry.clone();
                let mcp_manager = mcp_manager.clone();
                let swarm = swarm.clone();
                Box::pin(async move {
                    let counts = storage.capability_count().await?;
                    let uv_bin = crate::config::find_uv_binary();
                    let uv_version = uv_bin.as_ref().and_then(|p| {
                        let mut cmd = std::process::Command::new(p);
                        crate::process_util::configure_hidden_std_command(&mut cmd);
                        cmd.arg("--version")
                            .output()
                            .ok()
                            .filter(|o| o.status.success())
                            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    });
                    let git_version = {
                        let mut cmd = std::process::Command::new("git");
                        crate::process_util::configure_hidden_std_command(&mut cmd);
                        cmd.arg("--version")
                            .output()
                            .ok()
                            .filter(|o| o.status.success())
                            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    };
                    let log_dir = telemetry.log_dir().to_path_buf();
                    let log_file_count = std::fs::read_dir(&log_dir)
                        .ok()
                        .map(|rd| rd.filter_map(|e| e.ok()).count())
                        .unwrap_or(0);
                    let active_id = llm_router.active_provider_name().await;
                    let models = llm_router.list_models().await;
                    let mut provider_checks = Vec::new();
                    for opt in &models {
                        let res = llm_router.test_provider(&opt.provider).await.ok();
                        provider_checks.push(serde_json::json!({
                            "provider": opt.provider,
                            "kind": opt.kind,
                            "model": opt.model,
                            "active": opt.provider == active_id,
                            "has_api_key": opt.has_api_key,
                            "ok": res.as_ref().map(|r| r.ok).unwrap_or(false),
                            "latency_ms": res.as_ref().map(|r| r.latency_ms).unwrap_or(0),
                            "discovered_models": res.as_ref().map(|r| r.discovered_models.len()).unwrap_or(0),
                            "error": res.and_then(|r| r.error),
                        }));
                    }
                    let mcp_status = mcp_manager.status().await.unwrap_or_default();
                    let brain_memory = mcp_manager.brain_status().await;
                    let swarm_cfg = swarm.config();
                    let pool = swarm.model_pool_snapshot().await;
                    let clean_ws = crate::tools::strip_windows_verbatim_prefix(
                        std::path::Path::new(&config.project.root),
                    );
                    Ok(serde_json::json!({
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                        "version": env!("CARGO_PKG_VERSION"),
                        "workspace_root": clean_ws.to_string_lossy(),
                        "profile": gate.current_profile_async().await.as_str(),
                        "think_level": llm_router.think_level().await.as_str(),
                        "uv_available": uv_version.is_some(),
                        "uv_version": uv_version,
                        "git_available": git_version.is_some(),
                        "git_version": git_version,
                        "daemon": {
                            "status": "running",
                            "pid": std::process::id(),
                            "uptime_secs": started_at.elapsed().as_secs(),
                            "daemon_file": config.project.daemon_file,
                        },
                        "capabilities": counts,
                        "providers": provider_checks,
                        "mcp": mcp_status,
                        "brain_memory": brain_memory,
                        "swarm": {
                            "enabled": swarm_cfg.enabled,
                            "multi_provider_routing": swarm_cfg.multi_provider_routing,
                            "max_parallel_agents": swarm_cfg.max_parallel_agents,
                            "pool_size": pool.len(),
                            "healthy_models": pool.iter().filter(|e| e.configured && e.circuit_state != "open").count(),
                        },
                        "logs": {
                            "log_dir": crate::tools::strip_windows_verbatim_prefix(&log_dir).to_string_lossy(),
                            "file_count": log_file_count,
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
                        if let Some(ctx) =
                            llm_obj.get("max_context_tokens").and_then(|v| v.as_u64())
                        {
                            runtime.max_context_tokens = (ctx as u32).clamp(4_096, 2_000_000);
                        }
                        if let Some(mt) = llm_obj.get("max_agent_turns").and_then(|v| v.as_u64()) {
                            runtime.max_agent_turns = (mt as u32).clamp(10, 150);
                        }
                        if let Some(ac) = llm_obj.get("max_auto_continues").and_then(|v| v.as_u64())
                        {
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
                        if let Some(to) =
                            llm_obj.get("request_timeout_sec").and_then(|v| v.as_u64())
                        {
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
                        if let Some(arr) =
                            sw_obj.get("allowed_providers").and_then(|v| v.as_array())
                        {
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
                        if let Some(v) = sw_obj.get("max_parallel_agents").and_then(|v| v.as_u64())
                        {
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
                        if let Some(v) = sw_obj.get("auto_merge_verified").and_then(|v| v.as_bool())
                        {
                            sw.auto_merge_verified = v;
                        }
                        if let Some(v) =
                            sw_obj.get("max_tool_loop_repeats").and_then(|v| v.as_u64())
                        {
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
                            let mut merged =
                                serde_json::to_value(&runtime.voice).unwrap_or_default();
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
                            let ic: fero_protocol::InteractionConfig =
                                serde_json::from_value(merged).map_err(|e| {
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
                                "debug" | "info" | "warn" | "error" => {
                                    lvl.trim().to_ascii_lowercase()
                                }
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
                        message: format!(
                            "Updated config (scope={}, sections={:?})",
                            scope, sections
                        ),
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
                    let action =
                        params
                            .get("action")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams("missing 'action'".into())
                            })?;
                    let target =
                        params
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
                    let action =
                        params
                            .get("action")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams("missing 'action'".into())
                            })?;
                    let target =
                        params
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
        {
            let term = components.terminal_manager.clone();
            dispatcher.register("terminal.list", move |params| {
                let term = term.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok());
                    let active_only = params
                        .get("active_only")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let tasks = term.list_tasks(sid, active_only);
                    Ok(serde_json::json!({ "tasks": tasks }))
                })
            });
        }

        {
            let term = components.terminal_manager.clone();
            dispatcher.register("terminal.output", move |params| {
                let term = term.clone();
                Box::pin(async move {
                    let task_id =
                        params
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams("missing 'task_id'".into())
                            })?;
                    let from_line = params
                        .get("from_line")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize);
                    let limit =
                        params.get("limit").and_then(|v| v.as_u64()).unwrap_or(500) as usize;
                    let page = term.get_output(task_id, from_line, limit)?;
                    Ok(serde_json::to_value(page)?)
                })
            });
        }

        {
            let term = components.terminal_manager.clone();
            dispatcher.register("terminal.stop", move |params| {
                let term = term.clone();
                Box::pin(async move {
                    let task_id =
                        params
                            .get("task_id")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams("missing 'task_id'".into())
                            })?;
                    let (task, output_tail) = term.stop_task(task_id).await?;
                    Ok(serde_json::json!({ "task": task, "output_tail": output_tail }))
                })
            });
        }

        // Sandboxed Chromium browser live control & user takeover RPCs
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.status", move |_params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let st = bm.status().await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.open", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let url = params.get("url").and_then(|v| v.as_str());
                    let headless = params
                        .get("headless")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let st = bm.open(url, headless).await?;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.navigate", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let url = params.get("url").and_then(|v| v.as_str()).ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'url'".into())
                    })?;
                    bm.navigate(url).await
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.pause", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let paused = params
                        .get("paused")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let st = bm.set_paused(paused).await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.input.mouse", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let kind = params
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("move");
                    let x = params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let button = params
                        .get("button")
                        .and_then(|v| v.as_str())
                        .unwrap_or("left");
                    let delta_y = params
                        .get("delta_y")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    bm.user_mouse_input(kind, x, y, button, delta_y).await?;
                    Ok(serde_json::json!({ "ok": true }))
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.input.key", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let kind = params
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("combo");
                    let key = params.get("key").and_then(|v| v.as_str());
                    let text = params.get("text").and_then(|v| v.as_str());
                    let combo = params.get("combo").and_then(|v| v.as_str());
                    bm.user_key_input(kind, key, text, combo).await?;
                    Ok(serde_json::json!({ "ok": true }))
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.viewport", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let preset = params.get("preset").and_then(|v| v.as_str());
                    let (default_w, default_h, default_m) = match preset {
                        Some("tablet") => (768u32, 1024u32, true),
                        Some("mobile") => (390u32, 844u32, true),
                        _ => (1280u32, 800u32, false),
                    };
                    let width = params
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32)
                        .unwrap_or(default_w);
                    let height = params
                        .get("height")
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32)
                        .unwrap_or(default_h);
                    let mobile = params
                        .get("mobile")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(default_m);
                    let st = bm.set_viewport(width, height, mobile).await?;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.pick_element", move |params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let x = params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    bm.pick_element_at(x, y).await
                })
            });
        }
        {
            let bm = components.browser_manager.clone();
            dispatcher.register("browser.close", move |_params| {
                let bm = bm.clone();
                Box::pin(async move {
                    let st = bm.close().await?;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }

        // Shadow Turn Checkpoints (Time Machine) RPCs
        {
            let cm = components.checkpoint_manager.clone();
            dispatcher.register("checkpoint.list", move |params| {
                let cm = cm.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing or invalid 'session_id'".into(),
                            )
                        })?;
                    let checkpoints = cm.list_checkpoints(sid)?;
                    Ok(serde_json::json!({ "checkpoints": checkpoints }))
                })
            });
        }
        {
            let cm = components.checkpoint_manager.clone();
            dispatcher.register("checkpoint.diff", move |params| {
                let cm = cm.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing or invalid 'session_id'".into(),
                            )
                        })?;
                    let cid = params
                        .get("checkpoint_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'checkpoint_id'".into())
                        })?;
                    let diffs = cm.diff_checkpoint(sid, cid)?;
                    Ok(serde_json::json!({ "diffs": diffs }))
                })
            });
        }
        {
            let cm = components.checkpoint_manager.clone();
            dispatcher.register("checkpoint.restore", move |params| {
                let cm = cm.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing or invalid 'session_id'".into(),
                            )
                        })?;
                    let cid = params
                        .get("checkpoint_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'checkpoint_id'".into())
                        })?;
                    let report = cm.restore_checkpoint(sid, cid)?;
                    Ok(serde_json::to_value(report)?)
                })
            });
        }

        // Opt-In Voice Chat RPCs (`voice.status`, `voice.transcribe`, `voice.speak`, `voice.cancel`, `voice.test`)
        {
            let vm = components.voice_manager.clone();
            dispatcher.register("voice.status", move |_params| {
                let vm = vm.clone();
                Box::pin(async move {
                    let st = vm.status().await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let vm = components.voice_manager.clone();
            let storage = components.storage.clone();
            dispatcher.register("voice.transcribe", move |params| {
                let vm = vm.clone();
                let storage = storage.clone();
                Box::pin(async move {
                    let b64 = params
                        .get("audio_base64")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'audio_base64'".into())
                        })?;
                    let bytes = crate::voice::decode_base64(b64).map_err(|e| {
                        crate::error::CoreError::InvalidParams(format!("invalid base64: {e}"))
                    })?;
                    let mime_type = params
                        .get("mime_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("audio/wav")
                        .to_string();
                    let filename = params
                        .get("filename")
                        .and_then(|v| v.as_str())
                        .unwrap_or("speech.wav")
                        .to_string();
                    let session_id = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok());
                    let explicit_hint = params
                        .get("context_hint")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let derived_hint = if explicit_hint.is_some() {
                        explicit_hint
                    } else if let Some(sid) = session_id {
                        storage
                            .get_active_messages(sid)
                            .await
                            .ok()
                            .map(|rows| {
                                rows.iter()
                                    .rev()
                                    .take(2)
                                    .filter_map(|r| r["content"].as_str())
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                            .map(|joined| joined.chars().take(180).collect::<String>())
                            .filter(|s| !s.trim().is_empty())
                    } else {
                        None
                    };
                    let transcript = vm
                        .transcribe_with_context(
                            crate::voice::traits::AudioPayload {
                                bytes,
                                mime_type,
                                filename,
                            },
                            session_id,
                            derived_hint.as_deref(),
                        )
                        .await?;
                    Ok(serde_json::json!({
                        "text": transcript.text,
                        "language": transcript.language,
                        "duration_ms": transcript.duration_ms,
                        "ignored": transcript.ignored,
                        "ignore_reason": transcript.ignore_reason,
                    }))
                })
            });
        }
        {
            let vm = components.voice_manager.clone();
            dispatcher.register("voice.speak", move |params| {
                let vm = vm.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        .unwrap_or_else(uuid::Uuid::new_v4);
                    let text = params.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    let turn_id = uuid::Uuid::new_v4().to_string();
                    let count = vm.speak_text_once(sid, &turn_id, text).await?;
                    Ok(serde_json::json!({ "sentence_count": count, "turn_id": turn_id }))
                })
            });
        }
        {
            let vm = components.voice_manager.clone();
            dispatcher.register("voice.cancel", move |params| {
                let vm = vm.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok());
                    let reason = params
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("user_barge_in");
                    vm.cancel_playback(sid, reason).await;
                    Ok(serde_json::json!({ "ok": true }))
                })
            });
        }
        {
            let vm = components.voice_manager.clone();
            let sm = components.state_machine.clone();
            let im = components.interaction_manager.clone();
            dispatcher.register("voice.interrupt", move |params| {
                let vm = vm.clone();
                let sm = sm.clone();
                let im = im.clone();
                Box::pin(async move {
                    let sid = params
                        .get("session_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        .unwrap_or_else(uuid::Uuid::new_v4);
                    let reason = params
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("voice_barge_in");
                    let stop_only = params
                        .get("stop_only")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    vm.interrupt(sid, reason, stop_only).await;
                    im.emergency_stop(fero_protocol::EmergencyTakeoverReason::VoiceInterrupt)
                        .await;
                    let cancelled_run = sm.cancel_session(sid).await;
                    Ok(serde_json::json!({ "ok": true, "cancelled_run": cancelled_run }))
                })
            });
        }
        {
            let vm = components.voice_manager.clone();
            dispatcher.register("voice.test", move |params| {
                let vm = vm.clone();
                Box::pin(async move {
                    let kind = params.get("kind").and_then(|v| v.as_str()).unwrap_or("tts");
                    if kind == "stt" {
                        vm.test_stt().await
                    } else {
                        let sample = params.get("text").and_then(|v| v.as_str());
                        vm.test_tts(sample).await
                    }
                })
            });
        }

        // FeroInteraction (Hybrid Desktop Control + HUD + Overlay) RPCs
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.status", move |_params| {
                let im = im.clone();
                Box::pin(async move {
                    let st = im.status().await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.set_mode", move |params| {
                let im = im.clone();
                Box::pin(async move {
                    let mode_val = params
                        .get("mode")
                        .cloned()
                        .unwrap_or(serde_json::json!("guide"));
                    let mode: fero_protocol::InteractionMode = serde_json::from_value(mode_val)
                        .map_err(|e| {
                            crate::error::CoreError::InvalidParams(format!(
                                "invalid interaction mode: {e}"
                            ))
                        })?;
                    let st = im.set_mode(mode).await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.stop", move |_params| {
                let im = im.clone();
                Box::pin(async move {
                    im.emergency_stop(fero_protocol::EmergencyTakeoverReason::HudStop)
                        .await;
                    let st = im.status().await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.resume", move |_params| {
                let im = im.clone();
                Box::pin(async move {
                    let st = im.resume().await;
                    Ok(serde_json::to_value(st)?)
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.confirm", move |params| {
                let im = im.clone();
                Box::pin(async move {
                    let action_id = params
                        .get("action_id")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams("missing 'action_id'".into())
                        })?;
                    let approved = params
                        .get("approved")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let resolved = im.confirm_action(action_id, approved).await;
                    Ok(serde_json::json!({ "resolved": resolved }))
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register("interaction.clear_annotations", move |_params| {
                let im = im.clone();
                Box::pin(async move {
                    im.clear_annotations(None).await;
                    Ok(serde_json::json!({ "ok": true }))
                })
            });
        }
        {
            let im = components.interaction_manager.clone();
            dispatcher.register(
                fero_protocol::methods::INTERACTION_RELEASE_AGENT,
                move |params| {
                    let im = im.clone();
                    Box::pin(async move {
                        let agent_id =
                            params
                                .get("agent_id")
                                .and_then(|v| v.as_str())
                                .ok_or_else(|| {
                                    crate::error::CoreError::InvalidParams(
                                        "missing 'agent_id'".into(),
                                    )
                                })?;
                        im.release_agent(agent_id).await;
                        Ok(serde_json::json!({ "ok": true, "agent_id": agent_id }))
                    })
                },
            );
        }
        {
            let bus = components.bus.clone();
            dispatcher.register(fero_protocol::methods::VOICE_SET_MIC_OWNER, move |params| {
                let bus = bus.clone();
                Box::pin(async move {
                    let owner_window = params
                        .get("owner_window")
                        .and_then(|v| v.as_str())
                        .unwrap_or("main")
                        .to_string();
                    bus.emit(
                        None,
                        fero_protocol::DaemonEvent::VoiceMicFocusChanged {
                            owner_window: owner_window.clone(),
                        },
                    )
                    .await?;
                    Ok(serde_json::json!({ "ok": true, "owner_window": owner_window }))
                })
            });
        }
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
            let llm_router = components.llm_router.clone();
            dispatcher.register("provider.list", move |_params| {
                let llm_router = llm_router.clone();
                Box::pin(async move {
                    let active_provider = llm_router.active_provider_name().await;
                    let active_model = llm_router.active_model_name().await;
                    let think_level = llm_router.think_level().await;
                    let providers = llm_router.list_models().await;
                    let presets = crate::llm::builtin_presets();
                    Ok(serde_json::json!({
                        "active_provider": active_provider,
                        "active_model": active_model,
                        "think_level": think_level.as_str(),
                        "providers": providers,
                        "presets": presets,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            let telemetry = components.telemetry.clone();
            let default_ctx = components.config.max_context_tokens;
            dispatcher.register("provider.upsert", move |params| {
                let llm_router = llm_router.clone();
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let id = params
                        .get("name")
                        .or_else(|| params.get("id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing 'name' parameter".into(),
                            )
                        })?
                        .to_string();
                    let kind_str = params
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("openai_compat");
                    let kind = fero_protocol::ProviderKind::parse(kind_str).ok_or_else(|| {
                        crate::error::CoreError::InvalidParams(format!(
                            "unsupported provider kind '{kind_str}'"
                        ))
                    })?;
                    let base_url = params
                        .get("base_url")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let model = params
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "default".into());
                    let api_key_env = params
                        .get("api_key_env")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let fallback = params
                        .get("fallback")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let preset = params
                        .get("preset")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let context_window = params
                        .get("context_window")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as u32);
                    let supports_tools = params.get("supports_tools").and_then(|v| v.as_bool());
                    let supports_thinking =
                        params.get("supports_thinking").and_then(|v| v.as_bool());
                    let extra_headers: std::collections::HashMap<String, String> = params
                        .get("extra_headers")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or_default();
                    let models: Vec<fero_protocol::ProviderModelEntry> = params
                        .get("models")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or_default();

                    if let Some(raw_key) = params.get("api_key").and_then(|v| v.as_str()) {
                        crate::llm::save_local_secret(&id, raw_key)?;
                    }

                    let cfg = fero_protocol::ProviderConfig {
                        id: id.clone(),
                        kind,
                        base_url: base_url.clone(),
                        model: model.clone(),
                        models: models.clone(),
                        api_key_env: api_key_env.clone(),
                        fallback: fallback.clone(),
                        preset: preset.clone(),
                        context_window,
                        supports_tools,
                        supports_thinking,
                        extra_headers: extra_headers.clone(),
                        max_retries: 2,
                        temperature: 0.2,
                        max_tokens: context_window.unwrap_or(32_768),
                    };

                    let option = llm_router.upsert_provider(cfg).await?;
                    let runtime_entry = fero_protocol::RuntimeProviderConfig {
                        kind: kind.as_str().to_string(),
                        base_url: base_url.unwrap_or_default(),
                        model,
                        models: option.models.clone(),
                        api_key_env,
                        fallback,
                        preset,
                        context_window,
                        supports_tools,
                        supports_thinking,
                        extra_headers,
                    };
                    if let Err(err) =
                        crate::config::persist_global_provider_upsert(&id, runtime_entry)
                    {
                        tracing::warn!(error = %err, "failed to persist provider upsert");
                    }
                    telemetry.log(
                        "info",
                        "provider::upsert",
                        format!("Upserted provider '{id}' ({})", kind.as_str()),
                        None,
                    );
                    let active_ctx = llm_router
                        .active_config()
                        .await
                        .context_window
                        .unwrap_or(default_ctx);
                    Ok(serde_json::json!({
                        "provider": option,
                        "providers": llm_router.list_models().await,
                        "max_context_tokens": active_ctx,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            let telemetry = components.telemetry.clone();
            dispatcher.register("provider.delete", move |params| {
                let llm_router = llm_router.clone();
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let id = params
                        .get("name")
                        .or_else(|| params.get("id"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing 'name' parameter".into(),
                            )
                        })?;
                    let deleted = llm_router.delete_provider(id).await?;
                    let _ = crate::llm::delete_local_secret(id);
                    if let Err(err) = crate::config::persist_global_provider_delete(id) {
                        tracing::warn!(error = %err, "failed to persist provider delete");
                    }
                    telemetry.log(
                        "info",
                        "provider::delete",
                        format!("Deleted provider '{id}' (existed={deleted})"),
                        None,
                    );
                    Ok(serde_json::json!({
                        "deleted": deleted,
                        "providers": llm_router.list_models().await,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            dispatcher.register("provider.test", move |params| {
                let llm_router = llm_router.clone();
                Box::pin(async move {
                    if let Some(name) = params
                        .get("name")
                        .or_else(|| params.get("provider"))
                        .and_then(|v| v.as_str())
                    {
                        let res = llm_router.test_provider(name).await?;
                        return Ok(serde_json::to_value(res)?);
                    }
                    Err(crate::error::CoreError::InvalidParams(
                        "missing 'name' or 'provider' parameter".into(),
                    ))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            dispatcher.register("provider.models", move |params| {
                let llm_router = llm_router.clone();
                Box::pin(async move {
                    let name = params
                        .get("name")
                        .or_else(|| params.get("provider"))
                        .and_then(|v| v.as_str());
                    let target = match name {
                        Some(n) => n.to_string(),
                        None => llm_router.active_provider_name().await,
                    };
                    let models = llm_router.discover_provider_models(&target).await?;
                    Ok(serde_json::json!({
                        "provider": target,
                        "models": models,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            dispatcher.register("provider.models.toggle", move |params| {
                let llm_router = llm_router.clone();
                Box::pin(async move {
                    let provider = params
                        .get("provider")
                        .or_else(|| params.get("name"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing 'provider' parameter".into(),
                            )
                        })?;
                    let model_id = params
                        .get("model")
                        .or_else(|| params.get("id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            crate::error::CoreError::InvalidParams(
                                "missing 'model' parameter".into(),
                            )
                        })?
                        .to_string();
                    let enabled = params
                        .get("enabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let remove = params
                        .get("remove")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let display_name = params
                        .get("display_name")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    let context_window = params
                        .get("context_window")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as u32);
                    let max_output_tokens = params
                        .get("max_output_tokens")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as u32);
                    let supports_tools = params.get("supports_tools").and_then(|v| v.as_bool());
                    let supports_thinking =
                        params.get("supports_thinking").and_then(|v| v.as_bool());
                    let supported_think_levels: Vec<fero_protocol::ThinkLevel> = params
                        .get("supported_think_levels")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| {
                                    x.as_str().and_then(fero_protocol::ThinkLevel::parse)
                                })
                                .collect()
                        })
                        .unwrap_or_default();

                    let entry = fero_protocol::ProviderModelEntry {
                        id: model_id,
                        display_name,
                        enabled,
                        context_window,
                        max_output_tokens,
                        supports_tools,
                        supports_thinking,
                        supported_think_levels,
                    };
                    let models = llm_router
                        .toggle_provider_model(provider, entry, remove)
                        .await?;
                    if let Err(err) =
                        crate::config::persist_global_provider_models(provider, models.clone())
                    {
                        tracing::warn!(error = %err, "failed to persist provider models");
                    }
                    Ok(serde_json::json!({
                        "provider": provider,
                        "models": models,
                        "providers": llm_router.list_models().await,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            dispatcher.register("model.list", move |_params| {
                let llm_router = llm_router.clone();
                Box::pin(async move {
                    let active_provider = llm_router.active_provider_name().await;
                    let active_model = llm_router.active_model_name().await;
                    let think_level = llm_router.think_level().await;
                    let providers = llm_router.list_models().await;
                    Ok(serde_json::json!({
                        "active_provider": active_provider,
                        "active_model": active_model,
                        "think_level": think_level.as_str(),
                        "providers": providers,
                    }))
                })
            });
        }

        for method_name in ["model.set", "model.select"] {
            let llm_router = components.llm_router.clone();
            let bus = components.bus.clone();
            let telemetry = components.telemetry.clone();
            let default_ctx = components.config.max_context_tokens;
            dispatcher.register(method_name, move |params| {
                let llm_router = llm_router.clone();
                let bus = bus.clone();
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let provider =
                        params
                            .get("provider")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams(
                                    "missing 'provider' parameter".into(),
                                )
                            })?;
                    let model = params
                        .get("model")
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    let (active_provider, active_model) =
                        llm_router.set_active_model(provider, model).await?;
                    if let Some(level_str) = params.get("think_level").and_then(|v| v.as_str()) {
                        if let Some(lvl) = fero_protocol::ThinkLevel::parse(level_str) {
                            llm_router.set_think_level(lvl).await;
                            let _ = crate::config::persist_global_think_level(lvl);
                        }
                    }
                    let think_level = llm_router.think_level().await;
                    if let Err(err) = crate::config::persist_global_model_selection(
                        &active_provider,
                        &active_model,
                    ) {
                        tracing::warn!(error = %err, "failed to persist global model selection");
                    }
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::ModelChanged {
                                provider: active_provider.clone(),
                                model: active_model.clone(),
                                think_level,
                            },
                        )
                        .await;
                    telemetry.log(
                        "info",
                        "model::select",
                        format!(
                            "Switched active model to {active_provider}/{active_model} (think={think_level})"
                        ),
                        None,
                    );
                    let active_ctx = llm_router
                        .active_config()
                        .await
                        .context_window
                        .unwrap_or(default_ctx);
                    Ok(serde_json::json!({
                        "active_provider": active_provider,
                        "active_model": active_model,
                        "think_level": think_level.as_str(),
                        "max_context_tokens": active_ctx,
                        "providers": llm_router.list_models().await,
                    }))
                })
            });
        }

        {
            let llm_router = components.llm_router.clone();
            let bus = components.bus.clone();
            let telemetry = components.telemetry.clone();
            dispatcher.register("thinking.set", move |params| {
                let llm_router = llm_router.clone();
                let bus = bus.clone();
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let level_str =
                        params
                            .get("level")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                crate::error::CoreError::InvalidParams(
                                    "missing 'level' parameter (off|low|medium|high)".into(),
                                )
                            })?;
                    let level = fero_protocol::ThinkLevel::parse(level_str).ok_or_else(|| {
                        crate::error::CoreError::InvalidParams(format!(
                            "invalid think level '{level_str}' (expected off|low|medium|high)"
                        ))
                    })?;
                    llm_router.set_think_level(level).await;
                    let _ = crate::config::persist_global_think_level(level);
                    let active_provider = llm_router.active_provider_name().await;
                    let active_model = llm_router.active_model_name().await;
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::ModelChanged {
                                provider: active_provider.clone(),
                                model: active_model.clone(),
                                think_level: level,
                            },
                        )
                        .await;
                    telemetry.log(
                        "info",
                        "thinking::set",
                        format!("Think level set to {level}"),
                        None,
                    );
                    Ok(serde_json::json!({
                        "think_level": level.as_str(),
                        "active_provider": active_provider,
                        "active_model": active_model,
                    }))
                })
            });
        }

        {
            let telemetry = components.telemetry.clone();
            dispatcher.register("logs.tail", move |params| {
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let limit = params
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(100)
                        .clamp(1, 1000) as usize;
                    let level = params.get("level").and_then(|v| v.as_str());
                    let component = params.get("component").and_then(|v| v.as_str());
                    let search = params.get("search").and_then(|v| v.as_str());
                    let entries = telemetry.tail(limit, level, component, search);
                    Ok(serde_json::json!({
                        "log_dir": telemetry.log_dir().to_string_lossy(),
                        "log_file": telemetry.current_log_file().to_string_lossy(),
                        "entries": entries,
                    }))
                })
            });
        }

        {
            let telemetry = components.telemetry.clone();
            dispatcher.register("logs.export", move |params| {
                let telemetry = telemetry.clone();
                Box::pin(async move {
                    let limit = params
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(500)
                        .clamp(1, 5000) as usize;
                    let jsonl = telemetry.export_jsonl(limit);
                    Ok(serde_json::json!({
                        "log_dir": telemetry.log_dir().to_string_lossy(),
                        "jsonl": jsonl,
                    }))
                })
            });
        }

        {
            let state_path = components.config.project.daemon_file.clone();
            let shutdown = self.shutdown.clone();
            dispatcher.register("daemon.shutdown", move |_params| {
                let state_path = state_path.clone();
                let shutdown = shutdown.clone();
                Box::pin(async move {
                    if let Ok(bytes) = tokio::fs::read(&state_path).await {
                        if let Ok(state) =
                            serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes)
                        {
                            if state.pid == std::process::id() {
                                tokio::fs::remove_file(&state_path).await.ok();
                            }
                        }
                    }
                    shutdown.cancel();
                    Ok(serde_json::json!({ "shutting_down": true }))
                })
            });
        }

        {
            let registry = components.registry.clone();
            let config = components.config.clone();
            let automation = components.automation_engine.clone();
            dispatcher.register("registry.reindex", move |_params| {
                let registry = registry.clone();
                let config = config.clone();
                let automation = automation.clone();
                Box::pin(async move {
                    let counts = registry.full_reindex(&config.project).await?;
                    let _ = automation.reload().await;
                    Ok(serde_json::to_value(counts)?)
                })
            });
        }

        {
            let registry = components.registry.clone();
            dispatcher.register("registry.list", move |params| {
                let registry = registry.clone();
                Box::pin(async move {
                    let kind = params
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .and_then(fero_protocol::CapabilityKind::parse);
                    let source = params
                        .get("source")
                        .and_then(|v| v.as_str())
                        .and_then(fero_protocol::CapabilitySource::parse);
                    Ok(serde_json::to_value(registry.list(kind, source).await?)?)
                })
            });
        }

        {
            let registry = components.registry.clone();
            dispatcher.register("registry.search", move |params| {
                let registry = registry.clone();
                Box::pin(async move {
                    let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
                    let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                    Ok(serde_json::to_value(registry.search(query, limit).await?)?)
                })
            });
        }

        {
            let registry = components.registry.clone();
            let root = std::path::PathBuf::from(&components.config.project.root);
            dispatcher.register("registry.load_skill", move |params| {
                let registry = registry.clone();
                let root = root.clone();
                Box::pin(async move {
                    let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    Ok(serde_json::to_value(
                        registry.load_skill_in(Some(&root), name).await?,
                    )?)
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
                    let _ = projects.touch_session(
                        std::path::Path::new(&config.project.root),
                        Some(session_id),
                    );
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
                    let limit =
                        params.get("limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
                    let offset =
                        params.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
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
                            .submit_prompt_with_modality(
                                session_id,
                                &agent_id_bg,
                                &prompt,
                                modality,
                            )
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
                                .set_agent_state(
                                    &agent_id_bg,
                                    fero_protocol::InteractionState::Idle,
                                )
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
                    } else if let Some(approved) = params.get("approved").and_then(|v| v.as_bool())
                    {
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
            let ast = components.ast_indexer.clone();
            let root = std::path::PathBuf::from(&components.config.project.root);
            dispatcher.register("ast.map", move |params| {
                let ast = ast.clone();
                let root = root.clone();
                Box::pin(async move {
                    let path = params.get("path").and_then(|v| v.as_str());
                    let max_symbols = crate::ast::parse_max_symbols(&params);
                    let out = ast.ast_map(&root, path, max_symbols).await?;
                    Ok(serde_json::to_value(out)?)
                })
            });
        }

        // ast.symbol - read exact symbol line slice
        {
            let ast = components.ast_indexer.clone();
            let root = std::path::PathBuf::from(&components.config.project.root);
            dispatcher.register("ast.symbol", move |params| {
                let ast = ast.clone();
                let root = root.clone();
                Box::pin(async move {
                    let path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let symbol = params.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
                    let context_lines = params
                        .get("context_lines")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(2) as usize;
                    let out = ast.read_symbol(&root, path, symbol, context_lines).await?;
                    Ok(serde_json::to_value(out)?)
                })
            });
        }

        // mcp.status - list configured MCP servers and live connection status
        {
            let mcp = components.mcp_manager.clone();
            dispatcher.register("mcp.status", move |_params| {
                let mcp = mcp.clone();
                Box::pin(async move {
                    let servers = mcp.status().await?;
                    let brain_memory = mcp.brain_status().await;
                    Ok(serde_json::json!({ "servers": servers, "brain_memory": brain_memory }))
                })
            });
        }

        // mcp.refresh - connect enabled MCP servers, discover tools, and update FTS5 + AGENT.md
        {
            let mcp = components.mcp_manager.clone();
            dispatcher.register("mcp.refresh", move |_params| {
                let mcp = mcp.clone();
                Box::pin(async move {
                    let (servers, capabilities) = mcp.refresh_all().await?;
                    Ok(serde_json::json!({
                        "servers": servers,
                        "capabilities": capabilities,
                    }))
                })
            });
        }

        // mcp.call - invoke a tool on an external MCP server (gated by PermissionGate)
        {
            let mcp = components.mcp_manager.clone();
            let gate = components.permission_gate.clone();
            dispatcher.register("mcp.call", move |params| {
                let mcp = mcp.clone();
                let gate = gate.clone();
                Box::pin(async move {
                    let server = params.get("server").and_then(|v| v.as_str()).unwrap_or("");
                    let tool = params.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                    let arguments = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({}));
                    let target = format!("{server}:{tool}");
                    match gate
                        .evaluate(fero_protocol::ActionKind::McpCall, &target)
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
                    let result = mcp.call_tool(server, tool, arguments).await?;
                    Ok(result)
                })
            });
        }

        // =================== Global Project Registry RPCs (Phase 3B) ===================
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
                    let profile: crate::swarm::profiles::AgentProfile =
                        serde_json::from_value(params)?;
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
                    let message =
                        params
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

    async fn write_daemon_descriptor(&self, ws_port: u16, ipc_endpoint: &str) -> Result<()> {
        let final_path = std::path::Path::new(&self.config.project.daemon_file);
        if let Some(parent) = final_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
            if let Ok(mut entries) = tokio::fs::read_dir(parent).await {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("daemon.json.tmp.")
                    {
                        tokio::fs::remove_file(entry.path()).await.ok();
                    }
                }
            }
        }

        let descriptor = fero_protocol::DaemonStateFile {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            workspace_root: self.config.project.root.clone(),
            ws_url: format!("ws://127.0.0.1:{ws_port}/ws"),
            ipc_endpoint: ipc_endpoint.to_string(),
            started_at: chrono::Utc::now(),
        };
        let bytes = serde_json::to_vec_pretty(&descriptor)?;
        let temp_path =
            final_path.with_file_name(format!("daemon.json.tmp.{}", std::process::id()));

        tokio::fs::write(&temp_path, &bytes).await?;
        #[cfg(windows)]
        {
            if final_path.exists() {
                tokio::fs::remove_file(final_path).await.ok();
            }
        }
        tokio::fs::rename(&temp_path, final_path).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn daemon_state_file_is_atomic_and_cleaned() {
        let temp = TempDir::new().unwrap();
        let state_dir = temp.path().join(".fero").join("state");
        tokio::fs::create_dir_all(&state_dir).await.unwrap();

        let project = fero_protocol::ProjectMetadata {
            name: "test".into(),
            root: temp.path().to_string_lossy().to_string(),
            markers: vec![],
            fero_dir: temp.path().join(".fero").to_string_lossy().to_string(),
            agent_dir: temp.path().join(".agent").to_string_lossy().to_string(),
            state_dir: state_dir.to_string_lossy().to_string(),
            db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
            daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
            agent_md_path: temp
                .path()
                .join(".fero")
                .join("AGENT.md")
                .to_string_lossy()
                .to_string(),
        };
        let mut config = WorkspaceConfig::zero_config(project);
        config.project.daemon_file = state_dir.join("daemon.json").to_string_lossy().to_string();

        let manager = TransportManager::new(config.clone());
        let hash = crate::config::workspace_hash(temp.path());
        manager
            .write_daemon_descriptor(47831, &format!(r"\\.\pipe\fero-{hash}"))
            .await
            .unwrap();

        let state_path = state_dir.join("daemon.json");
        let bytes = tokio::fs::read(&state_path).await.unwrap();
        let state: fero_protocol::DaemonStateFile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(state.ws_url, "ws://127.0.0.1:47831/ws");
        assert!(state.ipc_endpoint.contains("fero-"));
        assert!(state.pid > 0);

        let mut temp_files = 0;
        let mut entries = tokio::fs::read_dir(&state_dir).await.unwrap();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("daemon.json.tmp.")
            {
                temp_files += 1;
            }
        }
        assert_eq!(temp_files, 0);

        tokio::fs::remove_file(&state_path).await.unwrap();
        assert!(!state_path.exists());
    }
}
