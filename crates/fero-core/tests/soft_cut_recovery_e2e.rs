use axum::{extract::State, http::StatusCode, response::IntoResponse, routing::post, Json, Router};
use fero_protocol::{
    AgentState, DaemonEvent, LoopExitReason, PermissionProfile, ProviderConfig, ProviderKind,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tempfile::TempDir;
use tokio::net::TcpListener;
use uuid::Uuid;

async fn spawn_custom_mock(
    handler: impl Fn(usize, Value) -> (StatusCode, String, String) + Send + Sync + 'static,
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
                let (status, content_type, body_str) = handler(idx, body);
                async move {
                    (
                        status,
                        [(axum::http::header::CONTENT_TYPE, content_type)],
                        body_str,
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

fn sse_text(text: &str, finish: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": null }] }),
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }] }),
    )
}

fn sse_tool_call(id: &str, name: &str, args: Value) -> String {
    let args_str = serde_json::to_string(&args).unwrap();
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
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
    )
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

#[tokio::test]
async fn soft_cut_think_loop_forces_tool_choice_required_and_completes_via_write_file() {
    let tmp = TempDir::new().unwrap();
    let saw_required = Arc::new(AtomicBool::new(false));
    let sr = saw_required.clone();

    let base_url = spawn_custom_mock(move |turn, body| {
        if turn == 0 {
            let repeated = "We need to carefully check the exact server.js implementation before editing it.\n";
            let loop_payload = format!("<think>Initial clean plan for app.js.\n{}</think>", repeated.repeat(6));
            (StatusCode::OK, "text/event-stream".into(), sse_text(&loop_payload, "stop"))
        } else if turn == 1 {
            if body.get("tool_choice").and_then(|v| v.as_str()) == Some("required") {
                sr.store(true, Ordering::SeqCst);
            }
            (
                StatusCode::OK,
                "text/event-stream".into(),
                sse_tool_call("w1", "write_file", json!({ "path": "app.js", "content": "export const ok = true;\n" })),
            )
        } else {
            (StatusCode::OK, "text/event-stream".into(), sse_text("Completed cleanly after soft-cut.", "stop"))
        }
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
    p.supports_thinking = Some(true);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "soft-cut", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Create app.js")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    assert!(
        saw_required.load(Ordering::SeqCst),
        "expected recovery turn to send tool_choice: required"
    );
    assert!(
        tmp.path().join("app.js").is_file(),
        "expected write_file to succeed on recovery turn"
    );
    assert!(!events.iter().any(|e| matches!(
        e,
        DaemonEvent::LoopExited {
            reason: LoopExitReason::EmptyResponseExhausted,
            ..
        }
    )));
}

#[tokio::test]
async fn narration_without_tool_recovers_with_tool_choice_required_and_clean_nudge() {
    let tmp = TempDir::new().unwrap();
    let saw_required = Arc::new(AtomicBool::new(false));
    let nudge_had_finish_task = Arc::new(AtomicBool::new(false));
    let sr = saw_required.clone();
    let nhf = nudge_had_finish_task.clone();

    let base_url = spawn_custom_mock(move |turn, body| {
        if turn == 0 {
            (
                StatusCode::OK,
                "text/event-stream".into(),
                sse_text(
                    "Düzgün devam ediyorum. Şimdi dosyaları oluşturuyorum.",
                    "stop",
                ),
            )
        } else if turn == 1 {
            if body.get("tool_choice").and_then(|v| v.as_str()) == Some("required") {
                sr.store(true, Ordering::SeqCst);
            }
            // Verify last user nudge does NOT confuse small models with `finish_task`
            if let Some(last_msg) = body
                .get("messages")
                .and_then(|m| m.as_array())
                .and_then(|a| a.last())
                .and_then(|m| m.get("content"))
                .and_then(|c| c.as_str())
            {
                if last_msg.contains("finish_task") {
                    nhf.store(true, Ordering::SeqCst);
                }
            }
            (
                StatusCode::OK,
                "text/event-stream".into(),
                sse_tool_call(
                    "w2",
                    "write_file",
                    json!({ "path": "out.txt", "content": "ok\n" }),
                ),
            )
        } else {
            (
                StatusCode::OK,
                "text/event-stream".into(),
                sse_text("All done.", "stop"),
            )
        }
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
        .create_session(sid, "narration", PermissionProfile::Turbo)
        .await
        .unwrap();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Create out.txt")
        .await
        .unwrap();
    let events = collect_until_idle(&mut rx, sid).await;

    assert!(
        saw_required.load(Ordering::SeqCst),
        "expected NarrationWithoutTool to trigger tool_choice: required"
    );
    assert!(
        !nudge_had_finish_task.load(Ordering::SeqCst),
        "nudge must not mention finish_task while task is incomplete"
    );
    assert!(tmp.path().join("out.txt").is_file());
    assert!(!events.iter().any(|e| matches!(
        e,
        DaemonEvent::LoopExited {
            reason: LoopExitReason::EmptyResponseExhausted,
            ..
        }
    )));
}

#[tokio::test]
async fn tool_choice_required_http_400_falls_back_to_auto() {
    let saw_required = Arc::new(AtomicBool::new(false));
    let saw_auto = Arc::new(AtomicBool::new(false));
    let sr = saw_required.clone();
    let sa = saw_auto.clone();

    let base_url = spawn_custom_mock(move |_turn, body| {
        match body.get("tool_choice").and_then(|v| v.as_str()) {
            Some("required") => {
                sr.store(true, Ordering::SeqCst);
                (
                    StatusCode::BAD_REQUEST,
                    "application/json".into(),
                    r#"{"error":{"message":"unsupported tool_choice: required"}}"#.into(),
                )
            }
            Some("auto") => {
                sa.store(true, Ordering::SeqCst);
                (
                    StatusCode::OK,
                    "text/event-stream".into(),
                    sse_text("Fallback auto succeeded.", "stop"),
                )
            }
            _ => (
                StatusCode::OK,
                "text/event-stream".into(),
                sse_text("Fallback without tool_choice succeeded.", "stop"),
            ),
        }
    })
    .await;

    let mut p = ProviderConfig::local_llama();
    p.id = "fallback400".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();

    let provider = fero_core::llm::openai_compat::OpenAiCompatProvider::new(p).unwrap();
    let req = fero_core::llm::LlmRequest {
        model: "qwen3.5-9b".into(),
        system: None,
        messages: vec![fero_core::llm::LlmMessage {
            role: "user".into(),
            content: Some("Call tool".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }],
        tools: vec![fero_core::llm::LlmTool {
            name: "read_file".into(),
            description: "Read file".into(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"}}}),
        }],
        temperature: 0.2,
        max_tokens: 512,
        stream: true,
        think_level: fero_protocol::ThinkLevel::Off,
        max_thinking_tokens: None,
        tool_choice_required: true,
        suppress_thinking: false,
    };

    use futures_util::StreamExt;
    let mut stream = fero_core::llm::LlmProvider::complete_stream(&provider, req)
        .await
        .unwrap();
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        if let Ok(fero_core::llm::LlmChunk::TextDelta { text: t }) = chunk {
            text.push_str(&t);
        }
    }

    assert!(saw_required.load(Ordering::SeqCst));
    assert!(saw_auto.load(Ordering::SeqCst));
    assert!(text.contains("Fallback auto succeeded"));
}

#[tokio::test]
async fn lenient_create_plan_accepts_string_fields_and_missing_plan_id_then_dispatches_swarm() {
    let tmp = TempDir::new().unwrap();
    let base_url = spawn_custom_mock(|turn, _body| {
        (
            StatusCode::OK,
            "text/event-stream".into(),
            sse_tool_call(
                Box::leak(format!("fs-{turn}").into_boxed_str()),
                "finish_subtask",
                json!({ "status": "completed", "summary": "Worker done." }),
            ),
        )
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
    let sid = Uuid::new_v4();

    // Pass strings instead of arrays for db_schema_notes, api_routes, owned_paths, verification_commands + omit plan_id
    let out = daemon
        .state_machine
        .invoke_builtin_for_test(
            sid,
            "create_plan",
            json!({
                "goal": "Abonelik Takip",
                "contract": {
                    "api_routes": "GET /api/subscriptions",
                    "db_schema_notes": "users, subscriptions"
                },
                "tasks": [
                    { "id": "backend", "title": "API", "role": "backend", "owned_paths": "src/server.js" },
                    { "id": "frontend", "title": "UI", "role": "frontend", "owned_paths": "public/index.html" }
                ],
                "verification_commands": "npm test"
            }),
        )
        .await
        .unwrap();

    assert!(
        out.ok,
        "lenient create_plan should succeed: {:?}",
        out.value
    );
    assert_eq!(
        out.value["plan"]["contract"]["db_schema_notes"][0],
        "users, subscriptions"
    );
    assert_eq!(
        out.value["plan"]["contract"]["api_routes"][0],
        "GET /api/subscriptions"
    );
    assert!(
        out.value["dispatched_wave"].is_array(),
        "expected Swarm DAG wave to dispatch"
    );
}
