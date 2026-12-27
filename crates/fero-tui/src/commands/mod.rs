//! Interactive slash-command dispatcher.

mod extra;

use serde_json::Value;

use fero_tui::client::FeroSessionClient;
use fero_tui::ui::{App, ModelPickerEntry, ModelPickerState, SlashCommand};

use crate::cli_dispatch::ensure_daemon_running_for_root;

pub async fn execute_slash_command(
    app: &mut App,
    client: &mut FeroSessionClient,
    event_rx: &mut tokio::sync::mpsc::UnboundedReceiver<fero_protocol::EventEnvelope>,
    mock: bool,
    cmd: SlashCommand,
) {
    match cmd {
        SlashCommand::Help => {
            app.push_system_notice(
                "info",
                [
                    "Slash commands:",
                    "  /help                     Show this reference",
                    "  /model                    Open interactive Model & Provider picker",
                    "  /provider [test <name>]   List or test configured LLM providers",
                    "  /think <off|low|med|high> Set reasoning effort (or press Ctrl+T)",
                    "  /logs [error|warn|info]   Inspect recent structured daemon logs",
                    "  /skills [query]           List or FTS5-search indexed capabilities",
                    "  /skill <name>             Inspect a skill preview",
                    "  /map [path]               Show compact tree-sitter AST symbol map",
                    "  /mcp                      Show external MCP server status & tool counts",
                    "  /projects                 List globally registered projects",
                    "  /project add [name]       Register current workspace in global registry",
                    "  /open <name>              Switch TUI cleanly to another registered project",
                    "  /agents                   List specialist subagent profiles & routing state",
                    "  /swarm [routing on|off]   Inspect Swarm runs, toggle routing, cancel/merge/reassign",
                    "  /worktrees                List active isolated Git worktrees",
                    "  /automations              Show zero-token automation status & budgets",
                    "  /trigger <name>           Manually trigger an automation rule",
                    "  /profile <safe|dev|turbo> Switch permission profile live",
                    "  /snapshots                List session rollback snapshots",
                    "  /rollback <id>            Restore a snapshot",
                    "  /compact                  Trigger context compaction",
                    "  /new                      Start a fresh session",
                    "  /cancel                   Cancel the active agent turn",
                    "  /clear                    Clear the viewport stream",
                    "  /quit                     Detach TUI (daemon keeps running)",
                ]
                .join("\n"),
            );
        }
        SlashCommand::Model => match client.call("provider.list", serde_json::json!({})).await {
            Ok(resp) => {
                let items: Vec<ModelPickerEntry> = resp
                    .result
                    .as_ref()
                    .and_then(|v| v.get("providers"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|p| ModelPickerEntry {
                                provider: p["provider"]
                                    .as_str()
                                    .or_else(|| p["id"].as_str())
                                    .unwrap_or("?")
                                    .to_string(),
                                model: p["model"].as_str().unwrap_or("?").to_string(),
                                kind: p["kind"].as_str().unwrap_or("openai_compat").to_string(),
                                active: p["active"]
                                    .as_bool()
                                    .or_else(|| p["is_active"].as_bool())
                                    .unwrap_or(false),
                                has_api_key: p["has_api_key"].as_bool().unwrap_or(true),
                                context_window: p["context_window"].as_u64().map(|n| n as u32),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                app.model_picker = Some(ModelPickerState::new(items));
            }
            Err(e) => app.push_system_notice("error", format!("Failed to load models: {e}")),
        },
        SlashCommand::Provider { sub } => {
            if let Some(arg) = sub.as_deref() {
                if let Some(name) = arg
                    .strip_prefix("test")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    match client
                        .call("provider.test", serde_json::json!({ "name": name }))
                        .await
                    {
                        Ok(resp) => {
                            let v = resp.result.unwrap_or(Value::Null);
                            let ok = v["ok"].as_bool().unwrap_or(false);
                            let ms = v["latency_ms"].as_u64().unwrap_or(0);
                            let count =
                                v["discovered_models"].as_array().map(Vec::len).unwrap_or(0);
                            if ok {
                                app.push_system_notice(
                                    "info",
                                    format!(
                                        "Provider '{name}' OK ({ms}ms, {count} models discovered)."
                                    ),
                                );
                            } else {
                                let err = v["error"].as_str().unwrap_or("unreachable");
                                app.push_system_notice(
                                    "error",
                                    format!("Provider '{name}' FAILED ({ms}ms): {err}"),
                                );
                            }
                        }
                        Err(e) => app.push_system_notice("error", format!("Test failed: {e}")),
                    }
                    return;
                }
            }
            match client.call("provider.list", serde_json::json!({})).await {
                Ok(resp) => {
                    let lines: Vec<String> = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("providers"))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .map(|p| {
                                    let active = if p["active"].as_bool().unwrap_or(false) {
                                        "*"
                                    } else {
                                        " "
                                    };
                                    let key = if p["has_api_key"].as_bool().unwrap_or(false) {
                                        "key:OK"
                                    } else {
                                        "key:MISSING"
                                    };
                                    format!(
                                        "{active} {} ({}) model={} [{}]",
                                        p["provider"].as_str().unwrap_or("?"),
                                        p["kind"].as_str().unwrap_or("?"),
                                        p["model"].as_str().unwrap_or("?"),
                                        key
                                    )
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    app.push_system_notice(
                        "info",
                        if lines.is_empty() {
                            "No providers configured.".into()
                        } else {
                            format!(
                                "Providers (use `/model` to switch or `/provider test <name>`):\n{}",
                                lines.join("\n")
                            )
                        },
                    );
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list providers: {e}")),
            }
        }
        SlashCommand::Think { level } => {
            let target = match level {
                Some(l) => l,
                None => fero_protocol::ThinkLevel::parse(&app.think_level)
                    .unwrap_or_default()
                    .next()
                    .as_str()
                    .to_string(),
            };
            match client
                .call("thinking.set", serde_json::json!({ "level": target }))
                .await
            {
                Ok(resp) => {
                    if let Some(err) = resp.error {
                        app.push_system_notice("error", err.message);
                    } else {
                        app.think_level = target;
                    }
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to set think level: {e}"))
                }
            }
        }
        SlashCommand::Logs { level } => {
            let mut params = serde_json::json!({ "limit": 20 });
            if let Some(lvl) = level {
                params["level"] = Value::String(lvl);
            }
            match client.call("logs.tail", params).await {
                Ok(resp) => {
                    let entries = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("entries"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if entries.is_empty() {
                        app.push_system_notice("info", "No matching log entries.".into());
                    } else {
                        let lines: Vec<String> = entries
                            .iter()
                            .map(|e| {
                                format!(
                                    "[{}] {} ({}): {}",
                                    e["level"].as_str().unwrap_or("info").to_uppercase(),
                                    e["timestamp"].as_str().unwrap_or(""),
                                    e["target"].as_str().unwrap_or(""),
                                    e["message"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to read logs: {e}")),
            }
        }
        SlashCommand::Skills { query } => {
            let resp = if let Some(q) = query {
                client
                    .call(
                        "registry.search",
                        serde_json::json!({ "query": q, "limit": 15 }),
                    )
                    .await
            } else {
                client.call("registry.list", serde_json::json!({})).await
            };
            match resp {
                Ok(r) => {
                    let items = r
                        .result
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default();
                    if items.is_empty() {
                        app.push_system_notice("info", "No matching capabilities found.".into());
                    } else {
                        let lines: Vec<String> = items
                            .iter()
                            .take(15)
                            .map(|c| {
                                format!(
                                    "{} [{}] — {}",
                                    c["name"].as_str().unwrap_or("?"),
                                    c["kind"].as_str().unwrap_or("?"),
                                    c["summary"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to query skills: {e}")),
            }
        }
        SlashCommand::Skill { name } => {
            match client
                .call("registry.load_skill", serde_json::json!({ "name": name }))
                .await
            {
                Ok(r) => {
                    if let Some(content) = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("full_content"))
                        .and_then(|v| v.as_str())
                    {
                        let preview: String =
                            content.lines().take(12).collect::<Vec<_>>().join("\n");
                        app.push_system_notice("info", format!("Skill '{name}':\n{preview}"));
                    } else {
                        app.push_system_notice("warn", format!("Skill '{name}' not found."));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to load skill: {e}")),
            }
        }
        SlashCommand::Map { path } => {
            match client
                .call(
                    "ast.map",
                    serde_json::json!({ "path": path, "max_symbols": 100 }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let outline = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("value"))
                        .and_then(|v| v.get("outline"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if outline.is_empty() {
                        app.push_system_notice("info", "No AST symbols found.".into());
                    } else {
                        app.push_system_notice("info", outline.to_string());
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "ast.map failed".into());
                    app.push_system_notice("error", format!("AST map failed: {msg}"));
                }
                Err(e) => app.push_system_notice("error", format!("AST map failed: {e}")),
            }
        }
        SlashCommand::Mcp => match client.call("mcp.status", serde_json::json!({})).await {
            Ok(r) => {
                let servers = r
                    .result
                    .as_ref()
                    .and_then(|v| v.get("servers"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if servers.is_empty() {
                    app.push_system_notice("info", "No MCP servers configured.".into());
                } else {
                    let lines: Vec<String> = servers
                        .iter()
                        .map(|s| {
                            let name = s["name"].as_str().unwrap_or("?");
                            let connected = s["connected"].as_bool().unwrap_or(false);
                            let disabled = s["disabled"].as_bool().unwrap_or(false);
                            let count = s["tool_count"].as_u64().unwrap_or(0);
                            let state = if disabled {
                                "disabled"
                            } else if connected {
                                "connected"
                            } else {
                                "disconnected"
                            };
                            format!("{name} [{state}] — {count} tools")
                        })
                        .collect();
                    app.push_system_notice("info", lines.join("\n"));
                }
            }
            Err(e) => app.push_system_notice("error", format!("MCP status failed: {e}")),
        },
        SlashCommand::Projects => match client.call("project.list", serde_json::json!({})).await {
            Ok(r) => {
                let list = r
                    .result
                    .as_ref()
                    .and_then(|v| v.get("projects"))
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if list.is_empty() {
                    app.push_system_notice(
                        "info",
                        "No registered projects. Use /project add [name] to register this workspace.".into(),
                    );
                } else {
                    let lines: Vec<String> = list
                        .iter()
                        .map(|p| {
                            let status = if p["exists"].as_bool().unwrap_or(false) {
                                "OK"
                            } else {
                                "MISSING"
                            };
                            format!(
                                "{} [{} | {}] — {}",
                                p["name"].as_str().unwrap_or("?"),
                                p["default_profile"].as_str().unwrap_or("dev"),
                                status,
                                p["root_path"].as_str().unwrap_or("")
                            )
                        })
                        .collect();
                    app.push_system_notice("info", lines.join("\n"));
                }
            }
            Err(e) => app.push_system_notice("error", format!("Failed to list projects: {e}")),
        },
        SlashCommand::ProjectAdd { name } => {
            match client
                .call("project.register", serde_json::json!({ "name": name }))
                .await
            {
                Ok(r) if !r.is_error() => {
                    let reg_name = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("workspace");
                    app.push_system_notice(
                        "info",
                        format!("Registered workspace as '{reg_name}' in global project memory."),
                    );
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "project.register failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to register project: {e}"))
                }
            }
        }
        SlashCommand::OpenProject { name_or_id } => {
            match client
                .call(
                    "project.open",
                    serde_json::json!({ "name_or_id": name_or_id }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let Some(res) = r.result else {
                        app.push_system_notice(
                            "error",
                            "project.open returned empty result".into(),
                        );
                        return;
                    };
                    let root_path = res["record"]["root_path"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    let target_profile = res["record"]["default_profile"]
                        .as_str()
                        .unwrap_or("dev")
                        .to_string();
                    match ensure_daemon_running_for_root(std::path::Path::new(&root_path), mock)
                        .await
                    {
                        Ok((new_client, new_health)) => match new_client.connect_session().await {
                            Ok((new_sc, new_rx)) => {
                                let _ = new_sc
                                    .call(
                                        "profile.set",
                                        serde_json::json!({ "profile": target_profile }),
                                    )
                                    .await;
                                let new_sid = new_sc
                                    .call(
                                        "session.create",
                                        serde_json::json!({ "profile": target_profile }),
                                    )
                                    .await
                                    .ok()
                                    .and_then(|sr| {
                                        sr.result.and_then(|v| {
                                            v.get("session_id")
                                                .and_then(|s| s.as_str())
                                                .map(String::from)
                                        })
                                    });
                                *client = new_sc;
                                *event_rx = new_rx;
                                app.clear_stream();
                                app.profile = target_profile;
                                app.project_name = new_health
                                    .get("project_name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("workspace")
                                    .to_string();
                                app.provider = new_health
                                    .get("active_provider")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("mock")
                                    .to_string();
                                app.model = new_health
                                    .get("active_model")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("mock-echo-1")
                                    .to_string();
                                app.capability_count = new_health
                                    .get("capabilities")
                                    .and_then(|c| c.get("total"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0)
                                    as usize;
                                app.max_tokens = new_health
                                    .get("max_context_tokens")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(32768);
                                app.tokens_used = 0;
                                app.session_id = new_sid;
                                app.push_system_notice(
                                    "info",
                                    format!(
                                        "Switched to project '{}' ({}).",
                                        app.project_name, root_path
                                    ),
                                );
                            }
                            Err(e) => app.push_system_notice(
                                "error",
                                format!("Failed to connect to project session: {e}"),
                            ),
                        },
                        Err(e) => app.push_system_notice(
                            "error",
                            format!("Failed to start daemon for '{name_or_id}': {e}"),
                        ),
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "project.open failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => app.push_system_notice("error", format!("project.open failed: {e}")),
            }
        }
        other => extra::execute_extra_slash_command(app, client, other).await,
    }
}
