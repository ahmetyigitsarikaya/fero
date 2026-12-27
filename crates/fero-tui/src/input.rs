//! Keyboard, modal, and model-picker input handlers.

use crossterm::event::{KeyCode, KeyModifiers};
use fero_protocol::InputKind;
use serde_json::Value;

use fero_tui::client::FeroSessionClient;
use fero_tui::ui::{parse_slash_command, App};

use crate::commands::execute_slash_command;

pub async fn handle_key_event(
    app: &mut App,
    client: &mut FeroSessionClient,
    event_rx: &mut tokio::sync::mpsc::UnboundedReceiver<fero_protocol::EventEnvelope>,
    mock: bool,
    code: KeyCode,
    modifiers: KeyModifiers,
) {
    // Ctrl+C: cancel active agent turn, or detach cleanly when idle
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        if app.is_agent_busy() {
            if let Some(ref sid) = app.session_id {
                let _ = client
                    .call("agent.cancel", serde_json::json!({ "session_id": sid }))
                    .await;
                app.push_system_notice("warn", "Cancellation requested.".into());
            }
        } else {
            app.running = false;
        }
        return;
    }

    // Ctrl+T: cycle ThinkLevel live (Off -> Low -> Medium -> High -> Off)
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('t') {
        let current = fero_protocol::ThinkLevel::parse(&app.think_level).unwrap_or_default();
        let next = current.next();
        match client
            .call(
                "thinking.set",
                serde_json::json!({ "level": next.as_str() }),
            )
            .await
        {
            Ok(_) => {
                app.think_level = next.as_str().to_string();
            }
            Err(e) => {
                app.push_system_notice("error", format!("Failed to change think level: {e}"));
            }
        }
        return;
    }

    // Active HITL modal intercepts key input
    if app.modal.is_some() {
        handle_modal_key(app, client, code).await;
        return;
    }

    // Active /model picker intercepts key input
    if app.model_picker.is_some() {
        handle_model_picker_key(app, client, code).await;
        return;
    }

    // Viewport scrolling shortcuts
    match code {
        KeyCode::PageUp => {
            app.scroll_up(10);
            return;
        }
        KeyCode::PageDown => {
            app.scroll_down(10);
            return;
        }
        KeyCode::Up if modifiers.contains(KeyModifiers::SHIFT) => {
            app.scroll_up(3);
            return;
        }
        KeyCode::Down if modifiers.contains(KeyModifiers::SHIFT) => {
            app.scroll_down(3);
            return;
        }
        _ => {}
    }

    // Single-line input editing & submission
    match code {
        KeyCode::Enter => {
            if let Some(line) = app.take_input() {
                if let Some(cmd) = parse_slash_command(&line) {
                    execute_slash_command(app, client, event_rx, mock, cmd).await;
                } else {
                    app.push_user_message(line.clone());
                    let sid = app.session_id.clone().unwrap_or_default();
                    let resp = client
                        .call(
                            "agent.prompt",
                            serde_json::json!({
                                "session_id": sid,
                                "agent_id": "main",
                                "prompt": line,
                            }),
                        )
                        .await;
                    if let Err(err) = resp {
                        app.push_system_notice("error", format!("Failed to send prompt: {err}"));
                    }
                }
            }
        }
        KeyCode::Char(c) => app.input_insert_char(c),
        KeyCode::Backspace => app.input_backspace(),
        KeyCode::Delete => app.input_delete(),
        KeyCode::Left => app.input_left(),
        KeyCode::Right => app.input_right(),
        KeyCode::Home => app.input_home(),
        KeyCode::End => {
            if !app.auto_follow && app.input.is_empty() {
                app.jump_to_bottom();
            } else {
                app.input_end();
            }
        }
        KeyCode::Up => app.history_prev(),
        KeyCode::Down => app.history_next(),
        _ => {}
    }
}

async fn handle_modal_key(app: &mut App, client: &FeroSessionClient, code: KeyCode) {
    let Some(modal) = app.modal.as_mut() else {
        return;
    };
    let req_id = modal.request.request_id.to_string();

    if modal.is_permission() {
        if modal.deny_feedback_mode {
            match code {
                KeyCode::Esc => {
                    modal.deny_feedback_mode = false;
                    modal.freeform.clear();
                }
                KeyCode::Backspace => {
                    modal.freeform.pop();
                }
                KeyCode::Char(c) => {
                    modal.freeform.push(c);
                }
                KeyCode::Enter => {
                    let note = modal.freeform.trim().to_string();
                    let _ = client
                        .call(
                            "input.respond",
                            serde_json::json!({
                                "request_id": req_id,
                                "approved": false,
                                "remember_for_session": false,
                                "reason": if note.is_empty() { Value::Null } else { Value::String(note) },
                            }),
                        )
                        .await;
                    app.close_modal();
                }
                _ => {}
            }
            return;
        }

        if matches!(code, KeyCode::Char('f') | KeyCode::Char('F')) {
            modal.deny_feedback_mode = true;
            modal.freeform.clear();
            return;
        }

        let decision = match code {
            KeyCode::Char('y') | KeyCode::Char('Y') => Some((true, false, false)),
            KeyCode::Char('a') | KeyCode::Char('A') => Some((true, true, false)),
            KeyCode::Char('p') | KeyCode::Char('P') => Some((true, true, true)),
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => Some((false, false, false)),
            _ => None,
        };
        if let Some((approved, remember_session, remember_always)) = decision {
            let _ = client
                .call(
                    "input.respond",
                    serde_json::json!({
                        "request_id": req_id,
                        "approved": approved,
                        "remember_for_session": remember_session,
                        "remember_always": remember_always,
                    }),
                )
                .await;
            app.close_modal();
        }
        return;
    }

    // ClarificationQuestion mode
    match code {
        KeyCode::Up => modal.select_prev(),
        KeyCode::Down => modal.select_next(),
        KeyCode::Char(c) if c.is_ascii_digit() && modal.freeform.is_empty() => {
            let idx = (c as u8 - b'1') as usize;
            if let InputKind::ClarificationQuestion { options, .. } = &modal.request.kind {
                if let Some(opt) = options.get(idx).cloned() {
                    let _ = client
                        .call(
                            "input.respond",
                            serde_json::json!({ "request_id": req_id, "answer": opt }),
                        )
                        .await;
                    app.close_modal();
                }
            }
        }
        KeyCode::Char(c) if modal.allows_freeform() => {
            modal.freeform.push(c);
        }
        KeyCode::Backspace if modal.allows_freeform() => {
            modal.freeform.pop();
        }
        KeyCode::Enter => {
            let answer = if !modal.freeform.trim().is_empty() {
                modal.freeform.trim().to_string()
            } else if let InputKind::ClarificationQuestion { options, .. } = &modal.request.kind {
                options.get(modal.selected_idx).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let _ = client
                .call(
                    "input.respond",
                    serde_json::json!({ "request_id": req_id, "answer": answer }),
                )
                .await;
            app.close_modal();
        }
        _ => {}
    }
}

async fn handle_model_picker_key(app: &mut App, client: &FeroSessionClient, code: KeyCode) {
    let Some(picker) = app.model_picker.as_mut() else {
        return;
    };
    match code {
        KeyCode::Esc => {
            app.model_picker = None;
        }
        KeyCode::Up => picker.select_prev(),
        KeyCode::Down => picker.select_next(),
        KeyCode::Backspace => {
            picker.query.pop();
            picker.selected_idx = 0;
        }
        KeyCode::Char(c) => {
            picker.query.push(c);
            picker.selected_idx = 0;
        }
        KeyCode::Enter => {
            let chosen = picker
                .selected_entry()
                .map(|e| (e.provider.clone(), e.model.clone()));
            app.model_picker = None;
            if let Some((provider, model)) = chosen {
                match client
                    .call(
                        "model.select",
                        serde_json::json!({ "provider": provider, "model": model }),
                    )
                    .await
                {
                    Ok(resp) => {
                        if let Some(err) = resp.error {
                            app.push_system_notice("error", err.message);
                        } else {
                            app.provider = provider;
                            app.model = model;
                        }
                    }
                    Err(e) => {
                        app.push_system_notice("error", format!("Failed to switch model: {e}"));
                    }
                }
            }
        }
        _ => {}
    }
}
