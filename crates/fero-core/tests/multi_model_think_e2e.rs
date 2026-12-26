//! Tests for Multi-Model Provider Catalog, Auto Metadata Inference, Think-Loop Breaker,
//! Per-Model Think Level Gating, and Message Telemetry Persistence.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use fero_core::llm::{infer_model_metadata, LlmChunk};
use fero_protocol::{DaemonEvent, ProviderKind, ThinkLevel};
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;

async fn spawn_axum(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://127.0.0.1:{}", addr.port())
}

#[test]
fn infer_model_metadata_populates_context_window_and_think_levels_automatically() {
    let claude = infer_model_metadata(
        ProviderKind::Anthropic,
        Some("anthropic"),
        "claude-sonnet-4-20250514",
    );
    assert_eq!(claude.context_window, 200_000);
    assert!(claude.supports_thinking);
    assert_eq!(claude.supported_think_levels.len(), 4);

    let haiku = infer_model_metadata(
        ProviderKind::Anthropic,
        Some("anthropic"),
        "claude-3-5-haiku-20241022",
    );
    assert!(!haiku.supports_thinking);
    assert!(haiku.supported_think_levels.is_empty());

    let gpt4o = infer_model_metadata(ProviderKind::OpenAiCompat, Some("openai"), "gpt-4o");
    assert_eq!(gpt4o.context_window, 128_000);
    assert!(!gpt4o.supports_thinking);

    let r1 = infer_model_metadata(
        ProviderKind::OpenAiCompat,
        Some("deepseek"),
        "deepseek-reasoner",
    );
    assert_eq!(r1.context_window, 128_000);
    assert!(r1.supports_thinking);
    assert_eq!(
        r1.supported_think_levels,
        vec![ThinkLevel::Off, ThinkLevel::Medium, ThinkLevel::High]
    );
}

#[tokio::test]
async fn multi_model_discovery_toggle_and_auto_context_window_sync() {
    let server = spawn_axum(Router::new().route(
        "/v1/models",
        get(|| async {
            Json(json!({
                "data": [
                    { "id": "qwen3-coder-30b", "context_length": 65536 },
                    { "id": "gpt-4o", "context_length": 128000 }
                ]
            }))
        }),
    ))
    .await;

    let tmp = TempDir::new().unwrap();
    let prev_home = std::env::var("FERO_HOME").ok();
    std::env::set_var("FERO_HOME", tmp.path());
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    let dispatcher = daemon.build_dispatcher();

    // Upsert provider
    let up = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "1",
            "provider.upsert",
            json!({
                "name": "multi",
                "kind": "openai_compat",
                "base_url": format!("{server}/v1"),
                "model": "qwen3-coder-30b"
            }),
        ))
        .await;
    assert!(up.result.is_some());

    // Discover live models
    let disc = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "2",
            "provider.models",
            json!({ "name": "multi" }),
        ))
        .await
        .result
        .unwrap();
    assert_eq!(disc["models"].as_array().unwrap().len(), 2);

    // Toggle gpt-4o enabled, then disabled
    let t_on = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "3",
            "provider.models.toggle",
            json!({
                "provider": "multi",
                "model": "gpt-4o",
                "enabled": true,
                "context_window": 128000,
                "supports_thinking": false
            }),
        ))
        .await
        .result
        .unwrap();
    assert!(t_on["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "gpt-4o" && m["enabled"] == true));

    let pool_on = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "3b",
            "swarm.model_pool",
            json!({}),
        ))
        .await
        .result
        .unwrap();
    let pool_on = pool_on["pool"].as_array().unwrap();
    assert!(pool_on
        .iter()
        .any(|e| e["provider"] == "multi" && e["model"] == "gpt-4o"));
    assert!(pool_on
        .iter()
        .any(|e| e["provider"] == "multi" && e["model"] == "qwen3-coder-30b"));

    let t_off = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "4",
            "provider.models.toggle",
            json!({ "provider": "multi", "model": "gpt-4o", "enabled": false }),
        ))
        .await
        .result
        .unwrap();
    assert!(t_off["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "gpt-4o" && m["enabled"] == false));

    let pool_off = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "4b",
            "swarm.model_pool",
            json!({}),
        ))
        .await
        .result
        .unwrap();
    let pool_off = pool_off["pool"].as_array().unwrap();
    assert!(!pool_off
        .iter()
        .any(|e| e["provider"] == "multi" && e["model"] == "gpt-4o"));
    assert!(pool_off
        .iter()
        .any(|e| e["provider"] == "multi" && e["model"] == "qwen3-coder-30b"));

    // Selecting gpt-4o automatically updates context window to 128k & disables thinking
    let sel = dispatcher
        .dispatch(fero_protocol::JsonRpcRequest::new(
            "5",
            "model.select",
            json!({ "provider": "multi", "model": "gpt-4o" }),
        ))
        .await
        .result
        .unwrap();
    assert_eq!(sel["active_model"], "gpt-4o");
    assert_eq!(sel["max_context_tokens"], 128000);

    match prev_home {
        Some(v) => std::env::set_var("FERO_HOME", v),
        None => std::env::remove_var("FERO_HOME"),
    }
}

#[tokio::test]
async fn think_loop_breaker_recovers_and_persists_message_telemetry() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cc = calls.clone();

    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let cc = cc.clone();
            async move {
                let n = cc.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Simulate infinite <think> loop repeating the same sentence 6 times
                    let mut chunks = String::new();
                    let open = json!({ "choices": [{ "delta": { "content": "<think>\n" } }] });
                    chunks.push_str(&format!("data: {open}\n\n"));
                    for _ in 0..8 {
                        let rep = json!({
                            "choices": [{
                                "delta": {
                                    "content": "SSE testi için server.address() undefined oluyor. Bu listen callback ile ilgili.\n"
                                }
                            }]
                        });
                        chunks.push_str(&format!("data: {rep}\n\n"));
                    }
                    chunks.push_str("data: [DONE]\n\n");
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "text/event-stream")
                        .body(Body::from(chunks))
                        .unwrap()
                } else {
                    let d1 = json!({ "choices": [{ "delta": { "content": "Clean recovered answer." }, "finish_reason": "stop" }] });
                    let d2 = json!({ "choices": [], "usage": { "prompt_tokens": 40, "completion_tokens": 12, "total_tokens": 52 } });
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "text/event-stream")
                        .body(Body::from(format!("data: {d1}\n\ndata: {d2}\n\ndata: [DONE]\n\n")))
                        .unwrap()
                }
            }
        }),
    ))
    .await;

    let tmp = TempDir::new().unwrap();
    let prev_home = std::env::var("FERO_HOME").ok();
    std::env::set_var("FERO_HOME", tmp.path());
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    daemon
        .llm_router
        .upsert_provider({
            let mut p = fero_protocol::ProviderConfig::local_llama();
            p.id = "loop-prov".into();
            p.base_url = Some(format!("{server}/v1"));
            p.model = "qwen3.5-9b".into();
            p
        })
        .await
        .unwrap();
    daemon
        .llm_router
        .set_active_model("loop-prov", Some("qwen3.5-9b".into()))
        .await
        .unwrap();
    daemon.llm_router.set_think_level(ThinkLevel::High).await;

    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(
            sid,
            "loop-recovery",
            fero_protocol::PermissionProfile::Turbo,
        )
        .await
        .unwrap();

    let mut rx = daemon.bus.subscribe();
    daemon
        .state_machine
        .submit_prompt(sid, "main", "Fix SSE test")
        .await
        .unwrap();

    let mut completed_ev = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(env)) =
            tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
        {
            if let DaemonEvent::MessageCompleted { .. } = env.event {
                completed_ev = Some(env.event);
                break;
            }
        }
    }

    let Some(DaemonEvent::MessageCompleted {
        message,
        provider,
        model,
        duration_ms,
        total_tokens,
        ..
    }) = completed_ev
    else {
        panic!("expected MessageCompleted after think-loop recovery");
    };

    assert_eq!(message, "Clean recovered answer.");
    assert_eq!(provider.as_deref(), Some("loop-prov"));
    assert_eq!(model.as_deref(), Some("qwen3.5-9b"));
    assert!(duration_ms.is_some());
    assert_eq!(total_tokens, Some(52));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // Verify metadata persisted to SQLite session history
    let msgs = daemon.storage.get_messages(sid, 20, 0).await.unwrap();
    assert!(msgs.iter().any(|m| {
        m["role"] == "assistant"
            && m["metadata"]["model"] == "qwen3.5-9b"
            && m["metadata"]["total_tokens"] == 52
    }));

    let _ = std::mem::size_of::<LlmChunk>();
    match prev_home {
        Some(v) => std::env::set_var("FERO_HOME", v),
        None => std::env::remove_var("FERO_HOME"),
    }
}
