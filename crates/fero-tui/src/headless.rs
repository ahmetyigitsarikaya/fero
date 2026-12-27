//! Non-interactive headless prompt execution and stdin HITL prompting.

use std::io::{self, Write};

use fero_protocol::{AgentState, DaemonEvent, InputKind, InputRequest};
use serde_json::Value;

use crate::cli_dispatch::ensure_daemon_running_for_root;

pub async fn run_headless_prompt(
    root: &std::path::Path,
    prompt: &str,
    profile: Option<fero_tui::Profile>,
    mock: bool,
    session_override: Option<String>,
) -> anyhow::Result<i32> {
    let (client, _health) = ensure_daemon_running_for_root(root, mock).await?;

    if let Some(prof) = profile {
        let _ = client
            .call(
                "profile.set",
                serde_json::json!({ "profile": prof.as_str() }),
            )
            .await?;
    }

    let (session_client, mut event_rx) = client.connect_session().await?;

    let session_id = if let Some(existing) = session_override {
        existing
    } else {
        let prof_str = profile.map(|p| p.as_str()).unwrap_or("dev");
        let resp = session_client
            .call("session.create", serde_json::json!({ "profile": prof_str }))
            .await?;
        resp.result
            .and_then(|v| {
                v.get("session_id")
                    .and_then(|s| s.as_str())
                    .map(String::from)
            })
            .ok_or_else(|| anyhow::anyhow!("session.create did not return session_id"))?
    };

    let submit = session_client
        .call(
            "agent.prompt",
            serde_json::json!({
                "session_id": session_id,
                "agent_id": "main",
                "prompt": prompt,
            }),
        )
        .await?;
    if let Some(err) = submit.error {
        anyhow::bail!("agent.prompt failed: {}", err.message);
    }

    let mut streamed_any = false;
    let mut stdout = io::stdout();

    while let Some(env) = event_rx.recv().await {
        if let Some(ev_sid) = env.session_id {
            if ev_sid.to_string() != session_id {
                continue;
            }
        }
        match env.event {
            DaemonEvent::TokenDelta { delta, .. } => {
                streamed_any = true;
                write!(stdout, "{delta}")?;
                stdout.flush()?;
            }
            DaemonEvent::ToolCallStarted { tool, .. } => {
                eprintln!("[tool] {tool}...");
            }
            DaemonEvent::ToolCallFinished {
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                if ok {
                    eprintln!("[tool] {tool} OK ({duration_ms}ms)");
                } else {
                    eprintln!(
                        "[tool] {tool} ERR ({duration_ms}ms): {}",
                        error.unwrap_or_default()
                    );
                }
            }
            DaemonEvent::InputRequested { request } => {
                let response_params = prompt_headless_input(&request)?;
                let _ = session_client.call("input.respond", response_params).await;
            }
            DaemonEvent::AgentStateChanged {
                current, reason, ..
            } => {
                eprintln!("[state] {current}");
                match current {
                    AgentState::Completed => {
                        if streamed_any {
                            writeln!(stdout)?;
                            stdout.flush()?;
                        }
                        return Ok(0);
                    }
                    AgentState::Failed | AgentState::Cancelled => {
                        if let Some(r) = reason {
                            eprintln!("[error] {r}");
                        }
                        return Ok(1);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    Ok(1)
}

fn prompt_headless_input(request: &InputRequest) -> anyhow::Result<Value> {
    let stdin = io::stdin();
    let mut line = String::new();
    match &request.kind {
        InputKind::PermissionApproval {
            action,
            target,
            rationale,
        } => {
            eprintln!(
                "\n[approval] {} on {} ({})",
                action.as_str(),
                target,
                rationale
            );
            eprint!("Allow? [y] once / [a] session / [n] deny: ");
            io::stderr().flush()?;
            stdin.read_line(&mut line)?;
            let choice = line.trim().to_lowercase();
            let (approved, remember) = match choice.as_str() {
                "y" | "yes" => (true, false),
                "a" | "always" => (true, true),
                _ => (false, false),
            };
            Ok(serde_json::json!({
                "request_id": request.request_id.to_string(),
                "approved": approved,
                "remember_for_session": remember,
            }))
        }
        InputKind::ClarificationQuestion {
            prompt, options, ..
        } => {
            eprintln!("\n[question] {prompt}");
            for (idx, opt) in options.iter().enumerate() {
                eprintln!("  [{}] {opt}", idx + 1);
            }
            eprint!("Answer: ");
            io::stderr().flush()?;
            stdin.read_line(&mut line)?;
            let trimmed = line.trim();
            let answer = if let Ok(num) = trimmed.parse::<usize>() {
                options
                    .get(num.saturating_sub(1))
                    .cloned()
                    .unwrap_or_else(|| trimmed.to_string())
            } else {
                trimmed.to_string()
            };
            Ok(serde_json::json!({
                "request_id": request.request_id.to_string(),
                "answer": answer,
            }))
        }
    }
}
