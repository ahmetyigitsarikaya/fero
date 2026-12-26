use axum::{extract::State, response::IntoResponse, routing::post, Json, Router};
use fero_core::tools::{parse_edit_file_args, parse_replace_lines_args};
use fero_protocol::{
    AgentState, DaemonEvent, LoopExitReason, PermissionProfile, ProviderConfig, ProviderKind,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tempfile::TempDir;
use tokio::net::TcpListener;
use uuid::Uuid;

async fn spawn_sse_mock(
    handler: impl Fn(usize, Value) -> String + Send + Sync + 'static,
) -> String {
    let counter = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);
    let app = Router::new().route(
        "/v1/chat/completions",
        post({
            let counter = counter.clone();
            let handler = handler.clone();
            move |State(_): State<()>, Json(body): Json<Value>| {
                let idx = counter.fetch_add(1, Ordering::SeqCst);
                let sse_body = handler(idx, body);
                async move {
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        sse_body,
                    )
                        .into_response()
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}/v1")
}

fn sse_text_chunk(text: &str, finish: Option<&str>) -> String {
    let delta = if text.is_empty() {
        json!({})
    } else {
        json!({ "content": text })
    };
    let fr = finish
        .map(|s| Value::String(s.into()))
        .unwrap_or(Value::Null);
    format!(
        "data: {}\n\n",
        json!({
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": fr
            }]
        })
    )
}

fn sse_tool_calls(calls: Vec<(&str, &str, Value)>) -> String {
    let mut out = String::new();
    for (idx, (id, name, args)) in calls.into_iter().enumerate() {
        let args_str = serde_json::to_string(&args).unwrap();
        out.push_str(&format!(
            "data: {}\n\n",
            json!({
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": idx,
                            "id": id,
                            "type": "function",
                            "function": { "name": name, "arguments": args_str }
                        }]
                    },
                    "finish_reason": null
                }]
            })
        ));
    }
    out.push_str(&sse_text_chunk("", Some("tool_calls")));
    out.push_str("data: [DONE]\n\n");
    out
}

async fn collect_until_idle(
    rx: &mut tokio::sync::broadcast::Receiver<fero_protocol::EventEnvelope>,
    sid: Uuid,
) -> Vec<DaemonEvent> {
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
            Ok(Ok(env)) => {
                let done = matches!(
                    env.event,
                    DaemonEvent::AgentStateChanged {
                        current: AgentState::Completed | AgentState::Failed | AgentState::Cancelled,
                        ..
                    }
                ) && env.session_id == Some(sid);
                events.push(env.event);
                if done {
                    break;
                }
            }
            _ => continue,
        }
    }
    events
}

#[test]
fn edit_file_aliases_and_replace_lines_refuses_missing_or_null_content() {
    let a = json!({
        "path": "src/app.js",
        "old_string": "const x = 1;",
        "new_string": "const x = 2;"
    });
    let (p, old_t, new_t, _) = parse_edit_file_args(&a).unwrap();
    assert_eq!(p, "src/app.js");
    assert_eq!(old_t, "const x = 1;");
    assert_eq!(new_t, "const x = 2;");

    let v_missing_old = json!({ "path": "a.js", "new_text": "x" });
    let missing_old = parse_edit_file_args(&v_missing_old);
    assert!(missing_old
        .unwrap_err()
        .to_string()
        .contains("missing required 'old_text'"));

    let v_empty_old = json!({ "path": "a.js", "old_text": "", "new_text": "x" });
    let empty_old = parse_edit_file_args(&v_empty_old);
    assert!(empty_old.unwrap_err().to_string().contains("empty string"));

    let v_repl = json!({
        "path": "a.js", "start_line": 1, "end_line": 2, "replacement": "ok"
    });
    let (_, _, _, c1, _) = parse_replace_lines_args(&v_repl).unwrap();
    assert_eq!(c1, "ok");

    let v_missing = json!({ "path": "a.js", "start_line": 1, "end_line": 2 });
    let err_missing = parse_replace_lines_args(&v_missing);
    assert!(err_missing
        .unwrap_err()
        .to_string()
        .contains("refusing to delete lines"));

    let v_null = json!({ "path": "a.js", "start_line": 1, "end_line": 2, "new_content": null });
    let err_null = parse_replace_lines_args(&v_null);
    assert!(err_null
        .unwrap_err()
        .to_string()
        .contains("refusing to delete lines"));
}

#[tokio::test]
async fn create_plan_works_without_plan_id() {
    let tmp = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    let sid = Uuid::new_v4();
    let out = daemon
        .state_machine
        .invoke_builtin_for_test(
            sid,
            "create_plan",
            json!({
                "goal": "Build ClipVault",
                "tasks": [{ "id": "t1", "title": "Init DB", "role": "backend" }]
            }),
        )
        .await
        .unwrap();
    assert!(out.ok);
    let pid = out.value["plan"]["plan_id"].as_str().unwrap_or("");
    assert!(pid.starts_with("plan-"), "expected auto plan_id, got {pid}");
}

#[tokio::test]
async fn duplicate_write_file_same_turn_is_deduplicated_and_empty_after_read_nudges() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("note.txt"), "hello clipvault").unwrap();
    let base_url = spawn_sse_mock(|turn, _body| match turn {
        0 => sse_tool_calls(vec![
            (
                "c1",
                "write_file",
                json!({ "path": "src/db.js", "content": "export const db = 1;\n" }),
            ),
            (
                "c2",
                "write_file",
                json!({ "path": "src/db.js", "content": "export const db = 1;\n" }),
            ),
            ("c3", "read_file", json!({ "path": "note.txt" })),
        ]),
        1 => format!("{}data: [DONE]\n\n", sse_text_chunk("", Some("stop"))),
        _ => format!(
            "{}data: [DONE]\n\n",
            sse_text_chunk("Recovered after empty response.", Some("stop"))
        ),
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "hotfix-1", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Read note and write db")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    let mut dedup_seen = false;
    let mut nudge_seen = false;
    let mut completed_msg = String::new();
    for ev in events {
        match ev {
            DaemonEvent::ToolCallFinished {
                tool,
                output: Some(out),
                ..
            } if tool == "write_file" => {
                if out.get("deduplicated") == Some(&Value::Bool(true)) {
                    dedup_seen = true;
                }
            }
            DaemonEvent::CompletionNudge { .. } => nudge_seen = true,
            DaemonEvent::MessageCompleted { message, .. } => completed_msg = message,
            _ => {}
        }
    }
    assert!(
        dedup_seen,
        "expected second identical write_file to be deduplicated"
    );
    assert!(
        nudge_seen,
        "expected CompletionNudge on empty response after read_file"
    );
    assert!(completed_msg.contains("Recovered after empty response"));
}

#[tokio::test]
async fn max_steps_reached_emits_typed_loop_exit_event_and_three_edit_failures_inject_recovery() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("broken.js"), "const a = 1;\n").unwrap();
    let seen_recovery = Arc::new(AtomicUsize::new(0));
    let seen_recovery_c = seen_recovery.clone();

    let base_url = spawn_sse_mock(move |turn, body| {
        if body.to_string().contains("düzenleme döngüsüne girdin") {
            seen_recovery_c.fetch_add(1, Ordering::SeqCst);
        }
        sse_tool_calls(vec![(
            Box::leak(format!("e{turn}").into_boxed_str()),
            "edit_file",
            json!({
                "path": "broken.js",
                "old_text": "NON_EXISTENT_SNIPPET",
                "new_text": "const a = 2;"
            }),
        )])
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.max_agent_turns = 4;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "hotfix-2", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Fix broken.js")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    let mut exit_reason: Option<LoopExitReason> = None;
    for ev in events {
        if let DaemonEvent::LoopExited { reason, .. } = ev {
            exit_reason = Some(reason);
        }
    }
    assert!(
        seen_recovery.load(Ordering::SeqCst) >= 1,
        "expected 3x edit failure to inject write_file strategy recovery"
    );
    assert!(
        matches!(
            exit_reason,
            Some(LoopExitReason::MaxStepsReached { .. } | LoopExitReason::ToolLoopAborted { .. })
        ),
        "expected typed non-silent LoopExitReason, got {exit_reason:?}"
    );
}

#[test]
fn mandatory_intent_clarifier_protocol_always_injected() {
    let fallback = fero_core::state_machine::build_mandatory_intent_protocol_section(None);
    assert!(fallback.contains("intent-clarifier"));
    assert!(fallback.contains("ask_user"));
    assert!(fallback.contains("create_plan"));
    assert!(fallback.contains("spawn_subagent"));
    assert!(fallback.contains("finish_task"));

    let with_skill = fero_core::state_machine::build_mandatory_intent_protocol_section(Some(
        "Custom intent-clarifier guidance from workspace.",
    ));
    assert!(with_skill.contains("Custom intent-clarifier guidance from workspace."));
    assert!(with_skill.contains("Unbreakable Execution Bridge"));
}

#[tokio::test]
async fn stream_connect_error_retries_without_breaking_bridge() {
    let tmp = TempDir::new().unwrap();
    let counter = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/v1/chat/completions",
        post({
            let counter = counter.clone();
            move |State(_): State<()>, Json(_body): Json<Value>| {
                let idx = counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    if idx == 0 {
                        (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            "transient upstream error",
                        )
                            .into_response()
                    } else {
                        (
                            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                            format!(
                                "{}data: [DONE]\n\n",
                                sse_text_chunk("Bridge survived transient error.", Some("stop"))
                            ),
                        )
                            .into_response()
                    }
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base_url = format!("http://{addr}/v1");

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "bridge-retry", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Survive transient stream error")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    let completed_msg = events.into_iter().find_map(|ev| match ev {
        DaemonEvent::MessageCompleted { message, .. } => Some(message),
        _ => None,
    });
    assert_eq!(
        completed_msg.as_deref(),
        Some("Bridge survived transient error.")
    );
}
