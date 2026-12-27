//! Extended slash commands (agents, swarm, worktrees, automations, snapshots, session).

use serde_json::Value;

use fero_tui::client::FeroSessionClient;
use fero_tui::ui::{App, SlashCommand};

pub(super) async fn execute_extra_slash_command(
    app: &mut App,
    client: &FeroSessionClient,
    cmd: SlashCommand,
) {
    match cmd {
        SlashCommand::Agents => {
            let cfg_resp = client.call("swarm.config.get", serde_json::json!({})).await;
            let routing_on = cfg_resp
                .ok()
                .and_then(|r| r.result)
                .and_then(|v| v["multi_provider_routing"].as_bool())
                .unwrap_or(false);
            match client
                .call("swarm.agents.list", serde_json::json!({}))
                .await
            {
                Ok(resp) => {
                    let agents = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("agents"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut lines = vec![format!(
                        "Specialist Agent Profiles (multi_provider_routing: {}):",
                        if routing_on { "ON" } else { "OFF" }
                    )];
                    for a in agents {
                        let name = a["name"].as_str().unwrap_or("?");
                        let iso = a["isolation"].as_str().unwrap_or("worktree");
                        let src = a["source"].as_str().unwrap_or("builtin");
                        let desc = a["description"].as_str().unwrap_or("");
                        lines.push(format!("  - {name:<12} [{iso:<15}] ({src}) {desc}"));
                    }
                    app.push_system_notice("info", lines.join("\n"));
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list agents: {e}")),
            }
        }
        SlashCommand::Swarm { sub } => {
            if let Some(arg) = sub.as_deref() {
                let mut parts = arg.split_whitespace();
                match parts.next() {
                    Some("routing") => {
                        let on = match parts.next() {
                            Some("on") | Some("true") | Some("1") => true,
                            Some("off") | Some("false") | Some("0") => false,
                            _ => {
                                app.push_system_notice(
                                    "warn",
                                    "Usage: /swarm routing <on|off>".into(),
                                );
                                return;
                            }
                        };
                        match client
                            .call(
                                "swarm.config.set",
                                serde_json::json!({ "multi_provider_routing": on }),
                            )
                            .await
                        {
                            Ok(resp) => {
                                if let Some(err) = resp.error {
                                    app.push_system_notice("error", err.message);
                                } else {
                                    app.push_system_notice(
                                        "info",
                                        format!(
                                            "Multi-provider subagent routing set to {}.",
                                            if on { "ON" } else { "OFF" }
                                        ),
                                    );
                                }
                            }
                            Err(e) => app.push_system_notice(
                                "error",
                                format!("Failed to update swarm routing: {e}"),
                            ),
                        }
                        return;
                    }
                    Some("cancel") => {
                        if let Some(agent_id) = parts.next() {
                            match client
                                .call(
                                    "swarm.runs.cancel",
                                    serde_json::json!({ "agent_id": agent_id }),
                                )
                                .await
                            {
                                Ok(resp) => {
                                    let cancelled = resp
                                        .result
                                        .as_ref()
                                        .and_then(|v| v["cancelled"].as_bool())
                                        .unwrap_or(false);
                                    app.push_system_notice(
                                        "info",
                                        if cancelled {
                                            format!("Cancelled subagent '{agent_id}'.")
                                        } else {
                                            format!(
                                                "Subagent '{agent_id}' is not currently running."
                                            )
                                        },
                                    );
                                }
                                Err(e) => {
                                    app.push_system_notice("error", format!("Cancel failed: {e}"))
                                }
                            }
                        } else {
                            app.push_system_notice(
                                "warn",
                                "Usage: /swarm cancel <agent_id>".into(),
                            );
                        }
                        return;
                    }
                    Some("merge") => {
                        if let Some(agent_id) = parts.next() {
                            match client
                                .call(
                                    "swarm.runs.merge",
                                    serde_json::json!({ "agent_id": agent_id }),
                                )
                                .await
                            {
                                Ok(resp) => {
                                    let v = resp.result.unwrap_or(Value::Null);
                                    let merged = v["merged"].as_bool().unwrap_or(false);
                                    let msg = v["message"].as_str().unwrap_or("");
                                    app.push_system_notice(
                                        if merged { "info" } else { "warn" },
                                        format!("Merge '{agent_id}': {msg}"),
                                    );
                                }
                                Err(e) => {
                                    app.push_system_notice("error", format!("Merge failed: {e}"))
                                }
                            }
                        } else {
                            app.push_system_notice("warn", "Usage: /swarm merge <agent_id>".into());
                        }
                        return;
                    }
                    Some("reassign") => {
                        let (Some(agent_id), Some(spec)) = (parts.next(), parts.next()) else {
                            app.push_system_notice(
                                "warn",
                                "Usage: /swarm reassign <agent_id> <provider>/<model>".into(),
                            );
                            return;
                        };
                        let Some((provider, model)) = spec.split_once('/') else {
                            app.push_system_notice(
                                "warn",
                                "Model spec must be <provider>/<model>".into(),
                            );
                            return;
                        };
                        match client
                            .call(
                                "swarm.runs.reassign",
                                serde_json::json!({
                                    "agent_id": agent_id,
                                    "provider": provider,
                                    "model": model,
                                }),
                            )
                            .await
                        {
                            Ok(resp) => {
                                if let Some(err) = resp.error {
                                    app.push_system_notice("error", err.message);
                                } else {
                                    app.push_system_notice(
                                        "info",
                                        format!("Reassigned '{agent_id}' to {provider}/{model}."),
                                    );
                                }
                            }
                            Err(e) => {
                                app.push_system_notice("error", format!("Reassign failed: {e}"))
                            }
                        }
                        return;
                    }
                    _ => {}
                }
            }

            let cfg = client
                .call("swarm.config.get", serde_json::json!({}))
                .await
                .ok()
                .and_then(|r| r.result)
                .unwrap_or(Value::Null);
            let routing_on = cfg["multi_provider_routing"].as_bool().unwrap_or(false);
            match client
                .call("swarm.runs.list", serde_json::json!({ "limit": 20 }))
                .await
            {
                Ok(resp) => {
                    let runs = resp
                        .result
                        .as_ref()
                        .and_then(|v| v.get("runs"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut lines = vec![format!(
                        "Swarm Dashboard (routing: {} | commands: /swarm routing on|off, /swarm cancel <id>, /swarm merge <id>, /swarm reassign <id> <prov/model>):",
                        if routing_on { "ON" } else { "OFF" }
                    )];
                    if runs.is_empty() {
                        lines.push("  No subagent runs recorded yet.".into());
                    } else {
                        for r in runs {
                            let id = r["agent_id"].as_str().unwrap_or("?");
                            let role = r["role"].as_str().unwrap_or("?");
                            let status = r["status"].as_str().unwrap_or("?");
                            let prov = r["provider"].as_str().unwrap_or("?");
                            let model = r["model"].as_str().unwrap_or("?");
                            let tok = r["tokens_used"].as_u64().unwrap_or(0);
                            let failovers = r["failover_history_json"]
                                .as_str()
                                .and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok())
                                .map(|arr| {
                                    if arr.is_empty() {
                                        String::new()
                                    } else {
                                        let arrow = arr
                                            .last()
                                            .map(|f| {
                                                format!(
                                                    " ({} → {})",
                                                    f["from_provider"].as_str().unwrap_or("?"),
                                                    f["to_provider"].as_str().unwrap_or("?")
                                                )
                                            })
                                            .unwrap_or_default();
                                        arrow
                                    }
                                })
                                .unwrap_or_default();
                            lines.push(format!(
                                "  - {id} [{role} · {prov}/{model}]{failovers} {status} ({tok} tok)"
                            ));
                        }
                    }
                    app.push_system_notice("info", lines.join("\n"));
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to fetch swarm runs: {e}"))
                }
            }
        }
        SlashCommand::Worktrees => {
            match client.call("worktree.list", serde_json::json!({})).await {
                Ok(r) => {
                    let wts = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("worktrees"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if wts.is_empty() {
                        app.push_system_notice("info", "No active Git worktrees.".into());
                    } else {
                        let lines: Vec<String> = wts
                            .iter()
                            .map(|w| {
                                format!(
                                    "{} [{}] — {}",
                                    w["task_id"].as_str().unwrap_or("?"),
                                    w["branch"].as_str().unwrap_or("?"),
                                    w["path"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list worktrees: {e}")),
            }
        }
        SlashCommand::Automations => {
            match client.call("automation.list", serde_json::json!({})).await {
                Ok(r) => {
                    let items = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("automations"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    if items.is_empty() {
                        app.push_system_notice("info", "No automation rules configured.".into());
                    } else {
                        let lines: Vec<String> = items
                            .iter()
                            .map(|a| {
                                let state = if let Some(paused) = a["paused_reason"].as_str() {
                                    format!("PAUSED: {paused}")
                                } else if a["enabled"].as_bool().unwrap_or(false) {
                                    "enabled".into()
                                } else {
                                    "disabled".into()
                                };
                                format!(
                                    "{} [{}] — {} | runs: {}, skips: {}, tok: {}/{}",
                                    a["name"].as_str().unwrap_or("?"),
                                    state,
                                    a["trigger_summary"].as_str().unwrap_or(""),
                                    a["total_runs"].as_u64().unwrap_or(0),
                                    a["total_condition_skips"].as_u64().unwrap_or(0),
                                    a["daily_tokens_used"].as_u64().unwrap_or(0),
                                    a["daily_token_budget"].as_u64().unwrap_or(0),
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to list automations: {e}"))
                }
            }
        }
        SlashCommand::TriggerAutomation { name } => {
            match client
                .call(
                    "automation.trigger",
                    serde_json::json!({ "name": name, "bypass_cooldown": true }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    let invoked = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("invoked_llm"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let reason = r
                        .result
                        .as_ref()
                        .and_then(|v| v.get("skipped_reason"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if invoked {
                        app.push_system_notice(
                            "info",
                            format!("Automation '{name}' triggered and woke LLM."),
                        );
                    } else {
                        app.push_system_notice(
                            "info",
                            format!("Automation '{name}' skipped (0 tokens): {reason}"),
                        );
                    }
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "automation.trigger failed".into());
                    app.push_system_notice("error", msg);
                }
                Err(e) => {
                    app.push_system_notice("error", format!("Failed to trigger automation: {e}"))
                }
            }
        }
        SlashCommand::Profile { profile } => {
            if !matches!(profile.as_str(), "safe" | "dev" | "turbo") {
                app.push_system_notice("warn", "Invalid profile. Use: safe, dev, or turbo.".into());
                return;
            }
            match client
                .call("profile.set", serde_json::json!({ "profile": profile }))
                .await
            {
                Ok(_) => {
                    app.profile = profile;
                }
                Err(e) => app.push_system_notice("error", format!("Failed to set profile: {e}")),
            }
        }
        SlashCommand::Snapshots => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call(
                    "session.snapshots",
                    serde_json::json!({ "session_id": sid }),
                )
                .await
            {
                Ok(r) => {
                    let snaps = r
                        .result
                        .and_then(|v| v.get("snapshots").and_then(|s| s.as_array()).cloned())
                        .unwrap_or_default();
                    if snaps.is_empty() {
                        app.push_system_notice("info", "No snapshots in this session yet.".into());
                    } else {
                        let lines: Vec<String> = snaps
                            .iter()
                            .map(|s| {
                                format!(
                                    "{}  {}  ({})",
                                    s["id"].as_str().unwrap_or("?"),
                                    s["label"].as_str().unwrap_or(""),
                                    s["created_at"].as_str().unwrap_or("")
                                )
                            })
                            .collect();
                        app.push_system_notice("info", lines.join("\n"));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to list snapshots: {e}")),
            }
        }
        SlashCommand::Rollback { id } => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call(
                    "session.rollback",
                    serde_json::json!({ "session_id": sid, "snapshot_id": id }),
                )
                .await
            {
                Ok(r) if !r.is_error() => {
                    app.push_system_notice("info", format!("Rolled back to snapshot {id}."));
                }
                Ok(r) => {
                    let msg = r
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "rollback failed".into());
                    app.push_system_notice("error", format!("Rollback failed: {msg}"));
                }
                Err(e) => app.push_system_notice("error", format!("Rollback failed: {e}")),
            }
        }
        SlashCommand::Compact => {
            let Some(ref sid) = app.session_id else {
                app.push_system_notice("warn", "No active session.".into());
                return;
            };
            match client
                .call("session.compact", serde_json::json!({ "session_id": sid }))
                .await
            {
                Ok(r) => {
                    let compacted = r
                        .result
                        .and_then(|v| v.get("compacted").and_then(|b| b.as_bool()))
                        .unwrap_or(false);
                    app.push_system_notice(
                        "info",
                        if compacted {
                            "Context compacted.".into()
                        } else {
                            "Context below compaction threshold.".into()
                        },
                    );
                }
                Err(e) => app.push_system_notice("error", format!("Compact failed: {e}")),
            }
        }
        SlashCommand::NewSession => {
            match client
                .call(
                    "session.create",
                    serde_json::json!({ "profile": app.profile }),
                )
                .await
            {
                Ok(r) => {
                    if let Some(new_sid) = r.result.and_then(|v| {
                        v.get("session_id")
                            .and_then(|s| s.as_str())
                            .map(String::from)
                    }) {
                        app.session_id = Some(new_sid.clone());
                        app.clear_stream();
                        app.tokens_used = 0;
                        app.push_system_notice("info", format!("Started new session {new_sid}."));
                    }
                }
                Err(e) => app.push_system_notice("error", format!("Failed to create session: {e}")),
            }
        }
        SlashCommand::Cancel => {
            if let Some(ref sid) = app.session_id {
                let _ = client
                    .call("agent.cancel", serde_json::json!({ "session_id": sid }))
                    .await;
                app.push_system_notice("warn", "Cancellation requested.".into());
            }
        }
        SlashCommand::Clear => app.clear_stream(),
        SlashCommand::Quit => app.running = false,
        SlashCommand::Unknown(msg) => app.push_system_notice("warn", msg),
        _ => {}
    }
}
