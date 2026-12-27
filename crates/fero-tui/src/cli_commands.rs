//! CLI subcommand handlers (`provider`, `model`, `think`, `logs`, `doctor`, `agents`, `swarm`).

use std::time::Duration;

use serde_json::Value;

use fero_tui::client::FeroClient;
use fero_tui::{AgentsCommands, ModelCommands, ProviderCommands, SwarmCommands};

use crate::cli_dispatch::{
    detect_workspace_root, try_live_workspace_client, try_running_workspace_client,
};

pub async fn handle_provider_cli(command: ProviderCommands) -> anyhow::Result<()> {
    match command {
        ProviderCommands::List => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let active = cfg.active_provider.as_deref().unwrap_or("");
            println!(
                "{:<2} {:<16} {:<14} {:<30} {:<8} BASE_URL",
                "", "NAME", "KIND", "MODEL", "KEY"
            );
            for p in &cfg.providers {
                let mark = if p.id == active { "*" } else { " " };
                let key = if fero_core::llm::has_api_key_configured(p) {
                    "OK"
                } else {
                    "MISSING"
                };
                println!(
                    "{:<2} {:<16} {:<14} {:<30} {:<8} {}",
                    mark,
                    p.id,
                    p.kind.as_str(),
                    p.model,
                    key,
                    p.base_url.as_deref().unwrap_or("-")
                );
            }
        }
        ProviderCommands::Add {
            name,
            kind,
            base_url,
            model,
            api_key_env,
            api_key,
            fallback,
        } => {
            let parsed_kind = fero_protocol::ProviderKind::parse(&kind)
                .ok_or_else(|| anyhow::anyhow!("unsupported provider kind '{kind}'"))?;
            if let Some(ref raw_key) = api_key {
                fero_core::llm::save_local_secret(&name, raw_key)?;
            }
            let entry = fero_protocol::RuntimeProviderConfig {
                kind: parsed_kind.as_str().to_string(),
                base_url: base_url.clone().unwrap_or_default(),
                model: model.clone(),
                models: Vec::new(),
                api_key_env: api_key_env.clone(),
                fallback: fallback.clone(),
                preset: None,
                context_window: None,
                supports_tools: Some(true),
                supports_thinking: Some(true),
                extra_headers: std::collections::HashMap::new(),
            };
            fero_core::config::persist_global_provider_upsert(&name, entry)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "provider.upsert",
                        serde_json::json!({
                            "name": name,
                            "kind": parsed_kind.as_str(),
                            "base_url": base_url,
                            "model": model,
                            "api_key_env": api_key_env,
                            "fallback": fallback,
                        }),
                    )
                    .await;
            }
            println!(
                "Saved provider '{}' ({}) model='{}'.",
                name,
                parsed_kind.as_str(),
                model
            );
        }
        ProviderCommands::Test { name } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let provider = cfg
                .providers
                .iter()
                .find(|p| p.id == name)
                .ok_or_else(|| anyhow::anyhow!("unknown provider '{name}'"))?;
            let res = fero_core::llm::test_provider_connection(provider).await;
            if res.ok {
                println!(
                    "OK: provider '{}' reachable in {}ms ({} models discovered).",
                    name,
                    res.latency_ms,
                    res.discovered_models.len()
                );
                for m in res.discovered_models.iter().take(15) {
                    println!("  - {}", m.id);
                }
            } else {
                eprintln!(
                    "FAILED: provider '{}' unreachable ({}ms): {}",
                    name,
                    res.latency_ms,
                    res.error.as_deref().unwrap_or("unknown error")
                );
                std::process::exit(1);
            }
        }
        ProviderCommands::Use { name, model } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            let target_model = match model {
                Some(m) => m,
                None => cfg
                    .providers
                    .iter()
                    .find(|p| p.id == name)
                    .map(|p| p.model.clone())
                    .ok_or_else(|| anyhow::anyhow!("unknown provider '{name}'"))?,
            };
            fero_core::config::persist_global_model_selection(&name, &target_model)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": name, "model": target_model }),
                    )
                    .await;
            }
            println!("Active provider set to '{name}/{target_model}'.");
        }
        ProviderCommands::Remove { name } => {
            fero_core::config::persist_global_provider_delete(&name)?;
            let _ = fero_core::llm::delete_local_secret(&name);
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call("provider.delete", serde_json::json!({ "name": name }))
                    .await;
            }
            println!("Removed provider '{name}'.");
        }
    }
    Ok(())
}

pub async fn handle_model_cli(command: ModelCommands) -> anyhow::Result<()> {
    match command {
        ModelCommands::List { provider } => {
            let root = detect_workspace_root().await;
            let cfg = fero_core::config::resolve_zero_config(Some(root)).await?;
            if let Some(prov_name) = provider {
                let p = cfg
                    .providers
                    .iter()
                    .find(|p| p.id == prov_name)
                    .ok_or_else(|| anyhow::anyhow!("unknown provider '{prov_name}'"))?;
                let models = fero_core::llm::discover_models(p).await?;
                println!(
                    "Models for provider '{prov_name}' ({} found):",
                    models.len()
                );
                for m in models {
                    let ctx = m
                        .context_window
                        .map(|c| format!(" [{}k]", c / 1000))
                        .unwrap_or_default();
                    let think = if m.supports_thinking { " [think]" } else { "" };
                    println!("  - {}{}{}", m.id, ctx, think);
                }
            } else {
                let active = cfg.active_provider.as_deref().unwrap_or("");
                println!("{:<2} {:<16} {:<32} KIND", "", "PROVIDER", "MODEL");
                for p in &cfg.providers {
                    let mark = if p.id == active { "*" } else { " " };
                    println!(
                        "{:<2} {:<16} {:<32} {}",
                        mark,
                        p.id,
                        p.model,
                        p.kind.as_str()
                    );
                }
            }
        }
        ModelCommands::Use { spec } => {
            let (provider, model) = spec
                .split_once('/')
                .ok_or_else(|| anyhow::anyhow!("expected '<provider>/<model>', got '{spec}'"))?;
            fero_core::config::persist_global_model_selection(provider, model)?;
            if let Some(client) = try_running_workspace_client().await {
                let _ = client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": provider, "model": model }),
                    )
                    .await;
            }
            println!("Active model switched to '{provider}/{model}'.");
        }
    }
    Ok(())
}

pub async fn handle_think_cli(level: &str) -> anyhow::Result<()> {
    let parsed = fero_protocol::ThinkLevel::parse(level).ok_or_else(|| {
        anyhow::anyhow!("invalid think level '{level}' (expected off|low|medium|high)")
    })?;
    fero_core::config::persist_global_think_level(parsed)?;
    if let Some(client) = try_running_workspace_client().await {
        let _ = client
            .call(
                "thinking.set",
                serde_json::json!({ "level": parsed.as_str() }),
            )
            .await;
    }
    println!("Think level set to '{}'.", parsed.as_str());
    Ok(())
}

pub async fn handle_logs_cli(tail: usize, level: Option<&str>, follow: bool) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    let state_dir = root.join(".fero").join("state");
    let logger = fero_core::telemetry::TelemetryLogger::for_workspace(&state_dir);
    let entries = logger.tail(tail, level, None, None);
    if entries.is_empty() {
        println!("No log entries found in {}.", logger.log_dir().display());
    } else {
        for rec in &entries {
            println!(
                "{} [{:<5}] {:<18} {}",
                rec.timestamp,
                rec.level.to_uppercase(),
                rec.target,
                rec.message
            );
        }
    }
    if follow {
        let mut last_seen = entries
            .last()
            .map(|r| r.timestamp.clone())
            .unwrap_or_default();
        println!(
            "--- following {} (Ctrl+C to stop) ---",
            logger.current_log_file().display()
        );
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => break,
                _ = tokio::time::sleep(Duration::from_millis(500)) => {
                    let latest = logger.tail(50, level, None, None);
                    for rec in latest {
                        if rec.timestamp > last_seen {
                            println!(
                                "{} [{:<5}] {:<18} {}",
                                rec.timestamp,
                                rec.level.to_uppercase(),
                                rec.target,
                                rec.message
                            );
                            last_seen = rec.timestamp;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

pub async fn handle_doctor_cli() -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
    let uv_bin = fero_core::config::find_uv_binary();
    let uv_ver = uv_bin.as_ref().and_then(|p| {
        let mut cmd = std::process::Command::new(p);
        fero_core::process_util::configure_hidden_std_command(&mut cmd);
        cmd.arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    let git_ver = {
        let mut cmd = std::process::Command::new("git");
        fero_core::process_util::configure_hidden_std_command(&mut cmd);
        cmd.arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };

    let daemon_state = FeroClient::discover_state(&root).await.ok().flatten();
    let daemon_health = if let Some(ref st) = daemon_state {
        let client = FeroClient::new(st.ws_url.clone());
        client
            .call_with_timeout(
                "daemon.health",
                serde_json::json!({}),
                Duration::from_secs(2),
            )
            .await
            .ok()
            .and_then(|r| r.result)
    } else {
        None
    };

    let log_dir = std::path::Path::new(&cfg.project.state_dir).join("logs");
    let log_count = std::fs::read_dir(&log_dir)
        .ok()
        .map(|rd| rd.filter_map(|e| e.ok()).count())
        .unwrap_or(0);

    let clean_ws =
        fero_core::tools::strip_windows_verbatim_prefix(std::path::Path::new(&cfg.project.root));
    let clean_log_dir = fero_core::tools::strip_windows_verbatim_prefix(&log_dir);
    println!("FERO DOCTOR — Production Health Check");
    println!("=====================================");
    println!(
        "OS / Arch        : {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("Fero Version     : {}", env!("CARGO_PKG_VERSION"));
    println!("Workspace Root   : {}", clean_ws.display());
    println!("Default Profile  : {}", cfg.default_profile.as_str());
    println!("Think Level      : {}", cfg.think_level.as_str());
    println!(
        "uv Runtime       : {}",
        uv_ver.unwrap_or_else(|| "NOT FOUND".into())
    );
    println!(
        "git Binary       : {}",
        git_ver.unwrap_or_else(|| "NOT FOUND".into())
    );
    match (&daemon_state, &daemon_health) {
        (Some(st), Some(h)) => {
            println!(
                "Daemon           : RUNNING (pid={}, ws={}, uptime={}s)",
                st.pid,
                st.ws_url,
                h["uptime_secs"].as_u64().unwrap_or(0)
            );
            println!(
                "Capabilities     : total={} (skills={}, py={}, mcp={}, auto={})",
                h["capabilities"]["total"].as_u64().unwrap_or(0),
                h["capabilities"]["skills"].as_u64().unwrap_or(0),
                h["capabilities"]["python_tools"].as_u64().unwrap_or(0),
                h["capabilities"]["mcp_tools"].as_u64().unwrap_or(0),
                h["capabilities"]["automations"].as_u64().unwrap_or(0),
            );
            let brain_connected = h["brain_memory"]["connected"].as_bool().unwrap_or(false);
            let brain_tools = h["brain_memory"]["tools"]
                .as_array()
                .map(Vec::len)
                .unwrap_or(0);
            println!(
                "Brain Memory     : {}",
                if brain_connected {
                    format!(
                        "ACTIVE ({}, {} tools)",
                        h["brain_memory"]["server_id"]
                            .as_str()
                            .unwrap_or("agent-brain"),
                        brain_tools
                    )
                } else {
                    "OFFLINE".into()
                }
            );
        }
        (Some(st), None) => {
            println!(
                "Daemon           : STALE daemon.json (pid={}, not reachable)",
                st.pid
            );
        }
        (None, _) => {
            println!("Daemon           : STOPPED (will auto-start on `fero up` or `fero run`)");
        }
    }
    println!(
        "Log Directory    : {} ({} file(s))",
        clean_log_dir.display(),
        log_count
    );

    println!("\nConfigured Providers (live reachability check):");
    let active_id = cfg.active_provider.as_deref().unwrap_or("");
    for p in &cfg.providers {
        let mark = if p.id == active_id { "*" } else { " " };
        let res = fero_core::llm::test_provider_connection(p).await;
        if res.ok {
            println!(
                "  {mark} {:<14} [{:<13}] model={:<24} OK ({}ms, {} models)",
                p.id,
                p.kind.as_str(),
                p.model,
                res.latency_ms,
                res.discovered_models.len()
            );
        } else {
            println!(
                "  {mark} {:<14} [{:<13}] model={:<24} WARN ({}ms: {})",
                p.id,
                p.kind.as_str(),
                p.model,
                res.latency_ms,
                res.error.as_deref().unwrap_or("unreachable")
            );
        }
    }
    Ok(())
}

pub async fn handle_agents_cli(command: AgentsCommands) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    match command {
        AgentsCommands::List => {
            let agents: Vec<Value> = if let Some(client) = try_live_workspace_client(&root).await {
                client
                    .call("swarm.agents.list", serde_json::json!({}))
                    .await
                    .ok()
                    .and_then(|r| r.result)
                    .and_then(|v| v.get("agents").and_then(|a| a.as_array()).cloned())
                    .unwrap_or_else(|| {
                        fero_core::swarm::profiles::load_all_profiles(&root)
                            .into_iter()
                            .filter_map(|p| serde_json::to_value(p).ok())
                            .collect()
                    })
            } else {
                fero_core::swarm::profiles::load_all_profiles(&root)
                    .into_iter()
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .collect()
            };

            println!(
                "{:<14} {:<16} {:<14} {:<24} SKILLS",
                "ROLE", "ISOLATION", "SOURCE", "PREFERRED MODEL"
            );
            for a in agents {
                let role = a["name"].as_str().unwrap_or("?");
                let iso = a["isolation"].as_str().unwrap_or("worktree");
                let src = a["source"].as_str().unwrap_or("builtin");
                let pref = match (
                    a["preferred_provider"].as_str(),
                    a["preferred_model"].as_str(),
                ) {
                    (Some(p), Some(m)) => format!("{p}/{m}"),
                    (Some(p), None) => p.to_string(),
                    (None, Some(m)) => m.to_string(),
                    _ => "-".to_string(),
                };
                let skills = a["preload_skills"]
                    .as_array()
                    .map(|arr| {
                        let s: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).collect();
                        if s.is_empty() {
                            "-".to_string()
                        } else {
                            s.join(",")
                        }
                    })
                    .unwrap_or_else(|| "-".to_string());
                println!("{role:<14} {iso:<16} {src:<14} {pref:<24} {skills}");
            }
        }
    }
    Ok(())
}

pub async fn handle_swarm_cli(command: SwarmCommands) -> anyhow::Result<()> {
    let root = detect_workspace_root().await;
    match command {
        SwarmCommands::Routing { state } => {
            let on = match state.trim().to_ascii_lowercase().as_str() {
                "on" | "true" | "1" => true,
                "off" | "false" | "0" => false,
                other => anyhow::bail!("Invalid routing state '{other}'. Expected 'on' or 'off'."),
            };
            if let Some(client) = try_live_workspace_client(&root).await {
                let resp = client
                    .call(
                        "swarm.config.set",
                        serde_json::json!({ "multi_provider_routing": on }),
                    )
                    .await?;
                if let Some(err) = resp.error {
                    anyhow::bail!("swarm.config.set failed: {}", err.message);
                }
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let mut swarm_cfg = cfg.swarm.clone();
                swarm_cfg.multi_provider_routing = on;
                fero_core::swarm::config::persist_global_swarm_config(&swarm_cfg.sanitized())?;
            }
            println!(
                "Swarm multi_provider_routing: {}",
                if on { "ON" } else { "OFF" }
            );
        }
        SwarmCommands::Allow { providers } => {
            let allowed: Vec<String> =
                if providers.trim().eq_ignore_ascii_case("all") || providers.trim().is_empty() {
                    Vec::new()
                } else {
                    providers
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect()
                };
            if let Some(client) = try_live_workspace_client(&root).await {
                let resp = client
                    .call(
                        "swarm.config.set",
                        serde_json::json!({ "allowed_providers": allowed }),
                    )
                    .await?;
                if let Some(err) = resp.error {
                    anyhow::bail!("swarm.config.set failed: {}", err.message);
                }
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let mut swarm_cfg = cfg.swarm.clone();
                swarm_cfg.allowed_providers = allowed.clone();
                fero_core::swarm::config::persist_global_swarm_config(&swarm_cfg.sanitized())?;
            }
            println!(
                "Swarm allowed_providers: {}",
                if allowed.is_empty() {
                    "all".to_string()
                } else {
                    allowed.join(", ")
                }
            );
        }
        SwarmCommands::Pool => {
            let (routing_on, allowed, pool) =
                if let Some(client) = try_live_workspace_client(&root).await {
                    let resp = client
                        .call("swarm.model_pool", serde_json::json!({}))
                        .await?;
                    let v = resp.result.unwrap_or(Value::Null);
                    let on = v["multi_provider_routing"].as_bool().unwrap_or(false);
                    let allow: Vec<String> = v["allowed_providers"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    let entries = v["pool"].as_array().cloned().unwrap_or_default();
                    (on, allow, entries)
                } else {
                    let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                    let router = fero_core::llm::ProviderRouter::new(&cfg)?;
                    let opts = router.list_enabled_model_entries().await;
                    let pool_mgr = fero_core::swarm::model_pool::ModelPool::new();
                    let entries: Vec<Value> = pool_mgr
                        .snapshot(&opts)
                        .into_iter()
                        .filter_map(|e| serde_json::to_value(e).ok())
                        .collect();
                    (
                        cfg.swarm.multi_provider_routing,
                        cfg.swarm.allowed_providers,
                        entries,
                    )
                };

            println!(
                "Swarm Multi-Provider Routing: {}  (allowed: {})",
                if routing_on { "ON" } else { "OFF" },
                if allowed.is_empty() {
                    "all".to_string()
                } else {
                    allowed.join(",")
                }
            );
            println!(
                "{:<14} {:<26} {:<6} {:<18} {:<16} TAGS",
                "PROVIDER", "MODEL", "COST", "CIRCUIT", "KEY"
            );
            for e in pool {
                let prov = e["provider"].as_str().unwrap_or("?");
                let model = e["model"].as_str().unwrap_or("?");
                let cost = e["cost_tier"].as_str().unwrap_or("mid");
                let circuit = match e["circuit_state"].as_str().unwrap_or("closed") {
                    "open" => format!(
                        "COOLDOWN {}s",
                        e["cooldown_remaining_sec"].as_u64().unwrap_or(0)
                    ),
                    "half_open" => "HALF-OPEN".to_string(),
                    _ => "HEALTHY".to_string(),
                };
                let key = if e["configured"].as_bool().unwrap_or(false) {
                    "OK"
                } else {
                    "MISSING"
                };
                let tags = e["tags"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                println!("{prov:<14} {model:<26} {cost:<6} {circuit:<18} {key:<16} {tags}");
            }
        }
        SwarmCommands::Status => {
            let (routing_on, runs) = if let Some(client) = try_live_workspace_client(&root).await {
                let cfg = client
                    .call("swarm.config.get", serde_json::json!({}))
                    .await
                    .ok()
                    .and_then(|r| r.result)
                    .unwrap_or(Value::Null);
                let on = cfg["multi_provider_routing"].as_bool().unwrap_or(false);
                let resp = client
                    .call("swarm.runs.list", serde_json::json!({ "limit": 30 }))
                    .await?;
                let list = resp
                    .result
                    .as_ref()
                    .and_then(|v| v.get("runs"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                (on, list)
            } else {
                let cfg = fero_core::config::resolve_zero_config(Some(root.clone())).await?;
                let db_path = std::path::Path::new(&cfg.project.state_dir).join("fero.db");
                let list = if db_path.exists() {
                    if let Ok(store) = fero_core::storage::SqliteStore::open(&db_path).await {
                        store
                            .list_subagent_runs(30)
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|r| serde_json::to_value(r).ok())
                            .collect()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                (cfg.swarm.multi_provider_routing, list)
            };

            println!(
                "Swarm Status (multi_provider_routing: {})",
                if routing_on { "ON" } else { "OFF" }
            );
            if runs.is_empty() {
                println!("No subagent runs recorded.");
            } else {
                println!(
                    "{:<18} {:<11} {:<16} {:<26} {:<8} WORKTREE",
                    "AGENT ID", "ROLE", "STATUS", "MODEL", "TOKENS"
                );
                for r in runs {
                    let id = r["agent_id"].as_str().unwrap_or("?");
                    let role = r["role"].as_str().unwrap_or("?");
                    let status = r["status"].as_str().unwrap_or("?");
                    let model = format!(
                        "{}/{}",
                        r["provider"].as_str().unwrap_or("?"),
                        r["model"].as_str().unwrap_or("?")
                    );
                    let tok = r["tokens_used"].as_u64().unwrap_or(0);
                    let wt = r["worktree_id"].as_str().unwrap_or("-");
                    println!("{id:<18} {role:<11} {status:<16} {model:<26} {tok:<8} {wt}");
                }
            }
        }
    }
    Ok(())
}
