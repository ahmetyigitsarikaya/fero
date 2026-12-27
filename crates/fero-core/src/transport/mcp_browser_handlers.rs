use super::TransportComponents;
use crate::transport::handler::JsonRpcDispatcher;
use std::sync::Arc;

#[allow(unused_variables)]
pub(super) fn register_mcp_browser_handlers(
    dispatcher: &Arc<JsonRpcDispatcher>,
    components: &TransportComponents,
    started_at: std::time::Instant,
) {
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
                let task_id = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        crate::error::CoreError::InvalidParams("missing 'task_id'".into())
                    })?;
                let from_line = params
                    .get("from_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize);
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(500) as usize;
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
                let task_id = params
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
}
