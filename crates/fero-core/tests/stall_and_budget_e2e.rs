use axum::{
    body::Body,
    extract::State,
    http::{header, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use fero_core::swarm::shell_resilience::generate_recovery_hint;
use fero_protocol::{
    AgentState, DaemonEvent, LoopExitReason, PermissionProfile, ProviderConfig, ProviderKind,
};
use futures_util::stream;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn collect_until_idle(
    rx: &mut tokio::sync::broadcast::Receiver<fero_protocol::EventEnvelope>,
    sid: Uuid,
) -> Vec<DaemonEvent> {
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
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

fn sse_text(text: &str, finish: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": null }] }),
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }] }),
    )
}

fn sse_tool_call(id: &str, name: &str, args: Value, usage: Option<Value>) -> String {
    let args_str = serde_json::to_string(&args).unwrap();
    let mut out = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({
            "choices": [{
                "index": 0,
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "type": "function",
                        "function": { "name": name, "arguments": args_str }
                    }]
                },
                "finish_reason": null
            }]
        }),
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
    );
    if let Some(u) = usage {
        out.push_str(&format!(
            "data: {}\n\n",
            json!({ "choices": [], "usage": u })
        ));
    }
    out.push_str("data: [DONE]\n\n");
    out
}

#[tokio::test]
async fn streaming_tool_calls_reset_stall_timer_and_count_argument_tokens() {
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
                        // Stream write_file arguments in 60 chunks * 100ms = 6.0s (> 5s stall timeout)
                        let css_body = ".card { display: flex; padding: 16px; border-radius: 8px; }\n"
                            .repeat(20);
                        let full_args = serde_json::to_string(&json!({
                            "path": "style.css",
                            "content": css_body
                        }))
                        .unwrap();
                        let bytes = full_args.as_bytes().to_vec();
                        let chunk_size = (bytes.len() / 58).max(1);
                        let mut frames: Vec<String> = Vec::new();
                        for (i, slice) in bytes.chunks(chunk_size).enumerate() {
                            let piece = String::from_utf8_lossy(slice).to_string();
                            let tc = if i == 0 {
                                json!([{
                                    "index": 0,
                                    "id": "call_css_1",
                                    "type": "function",
                                    "function": { "name": "write_file", "arguments": piece }
                                }])
                            } else {
                                json!([{
                                    "index": 0,
                                    "function": { "arguments": piece }
                                }])
                            };
                            frames.push(format!(
                                "data: {}\n\n",
                                json!({ "choices": [{ "index": 0, "delta": { "tool_calls": tc }, "finish_reason": null }] })
                            ));
                        }
                        frames.push(format!(
                            "data: {}\n\ndata: [DONE]\n\n",
                            json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] })
                        ));
                        let s = stream::unfold(frames.into_iter(), |mut iter| async move {
                            let next = iter.next()?;
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            Some((Ok::<_, std::io::Error>(next), iter))
                        });
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            Body::from_stream(s),
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            sse_text("Wrote style.css cleanly.", "stop"),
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

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.stream_stall_timeout_sec = 5;
    cfg.tool_call_stall_timeout_secs = 5;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("http://{addr}/v1"));
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "stall-reset", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Write style.css")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    assert!(
        tmp.path().join("style.css").is_file(),
        "slow delta.tool_calls stream must not stall-timeout"
    );
    let max_comp_tokens = events
        .iter()
        .filter_map(|e| match e {
            DaemonEvent::TurnTelemetry {
                completion_tokens, ..
            } => Some(*completion_tokens),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    assert!(
        max_comp_tokens >= 100,
        "expected completion_tokens to reflect tool_call argument bytes, got {max_comp_tokens}"
    );
}

#[tokio::test]
async fn repetitive_css_in_write_file_tool_call_never_triggers_loop_breaker() {
    let tmp = TempDir::new().unwrap();
    let counter = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/v1/chat/completions",
        post({
            let counter = counter.clone();
            move |State(_): State<()>, Json(_body): Json<Value>| {
                let idx = counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    let body = if idx == 0 {
                        let repeated_css = ".item-row { display: flex; align-items: center; justify-content: space-between; padding: 12px 16px; }\n".repeat(25);
                        sse_tool_call(
                            "css1",
                            "write_file",
                            json!({ "path": "styles.css", "content": repeated_css }),
                            None,
                        )
                    } else {
                        sse_text("CSS written.", "stop")
                    };
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        body,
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

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("http://{addr}/v1"));
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "css-no-loop", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Write styles.css")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    assert!(tmp.path().join("styles.css").is_file());
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, DaemonEvent::LoopBreakerTriggered { .. })),
        "RepetitionLoopBreaker must NEVER trigger on tool_calls JSON arguments"
    );
}

#[tokio::test]
async fn successful_write_file_resets_soft_cut_counter_across_turns() {
    let tmp = TempDir::new().unwrap();
    let counter = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/v1/chat/completions",
        post({
            let counter = counter.clone();
            move |State(_): State<()>, Json(_body): Json<Value>| {
                let idx = counter.fetch_add(1, Ordering::SeqCst);
                async move {
                    let loop_think = format!(
                        "<think>{}</think>",
                        "Re-checking the exact layout and structure of the next file before writing.\n"
                            .repeat(6)
                    );
                    let body = match idx {
                        0 => sse_text(&loop_think, "stop"),
                        1 => sse_tool_call(
                            "f1",
                            "write_file",
                            json!({ "path": "a.js", "content": "export const a = 1;\n" }),
                            None,
                        ),
                        2 => sse_text(&loop_think, "stop"),
                        3 => sse_tool_call(
                            "f2",
                            "write_file",
                            json!({ "path": "b.js", "content": "export const b = 2;\n" }),
                            None,
                        ),
                        4 => sse_text(&loop_think, "stop"),
                        5 => sse_tool_call(
                            "f3",
                            "write_file",
                            json!({ "path": "c.js", "content": "export const c = 3;\n" }),
                            None,
                        ),
                        6 => sse_tool_call(
                            "fin",
                            "finish_task",
                            json!({ "summary": "Wrote a/b/c", "verified_commands": [] }),
                            None,
                        ),
                        _ => sse_text("All 3 files created.", "stop"),
                    };
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        body,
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

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("http://{addr}/v1"));
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(true);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "reset-soft-cut", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Create a.js, b.js, c.js")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    assert!(tmp.path().join("a.js").is_file());
    assert!(tmp.path().join("b.js").is_file());
    assert!(tmp.path().join("c.js").is_file());
    assert!(!events.iter().any(|e| matches!(
        e,
        DaemonEvent::LoopExited {
            reason: LoopExitReason::ToolLoopAborted { .. }
                | LoopExitReason::SoftCutExhausted { .. },
            ..
        }
    )));
}

#[tokio::test]
async fn swarm_worker_stops_at_token_budget_reports_partial_files_and_native_build_hint_works() {
    let hint = generate_recovery_hint(
        "npm install better-sqlite3",
        "",
        "gyp ERR! build error MSB8036 Visual Studio not found",
        1,
    )
    .expect("expected native build hint");
    assert!(hint.contains("node:sqlite"));

    let tmp = TempDir::new().unwrap();
    let turns_called = Arc::new(AtomicUsize::new(0));
    let tc = turns_called.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |State(_): State<()>, Json(_body): Json<Value>| {
            let idx = tc.fetch_add(1, Ordering::SeqCst);
            async move {
                let body = if idx == 0 {
                    // Write src/db.js and report 2700 total tokens (exceeds 2500 budget)
                    sse_tool_call(
                        "wdb",
                        "write_file",
                        json!({ "path": "src/db.js", "content": "export const db = 1;\n" }),
                        Some(json!({ "prompt_tokens": 1500, "completion_tokens": 1200, "total_tokens": 2700 })),
                    )
                } else {
                    sse_text("Should never be reached after budget exceeded.", "stop")
                };
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    body,
                )
                    .into_response()
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.swarm.default_subagent_max_tokens = 2500;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("http://{addr}/v1"));
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let sid = Uuid::new_v4();
    let res = daemon
        .swarm_coordinator
        .spawn_single_on_demand(
            sid,
            "backend".into(),
            "Create src/db.js".into(),
            vec!["src/db.js".into()],
            vec![],
            Some(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.status, "budget_exceeded");
    assert_eq!(
        turns_called.load(Ordering::SeqCst),
        1,
        "worker must stop immediately once budget is exceeded without starting another LLM turn"
    );
}
