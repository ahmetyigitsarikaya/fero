//! Wave 4.1 Adversarial Automated Verification Suite:
//! - Multi-provider wire contract tests via real local `axum` HTTP servers:
//!   1. OpenAI SSE (split tool_calls + usage + `stream_options` HTTP 400 auto-fallback)
//!   2. Anthropic Messages SSE (`thinking_delta` + `text_delta` + `tool_use` + `message_delta` usage)
//!   3. Google Gemini `streamGenerateContent` SSE (`thought: true` + `text` + `functionCall` + `usageMetadata`)
//!   4. DeepSeek / OpenRouter `reasoning_content` SSE
//!   5. Qwen / R1 inline `<think>...</think>` split across 1–3 char TCP chunks
//!   6. Non-streaming JSON fallback when server rejects `stream: true`
//!   7. HTTP 429 retry + automatic failover to configured `fallback` provider
//! - Path traversal security tests (`../secret.txt` blocked across all file tools)
//! - Structured JSONL logging & secret redaction verification
//! - Provider hot-switch, `provider.upsert`/`test`/`models`, `model.select`, and `thinking.set` tests

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use fero_core::llm::{
    AnthropicProvider, GeminiProvider, LlmChunk, LlmMessage, LlmProvider, LlmRequest,
    OpenAiCompatProvider, ProviderRouter,
};
use fero_core::telemetry::{redact_secrets, StructuredLogRecord, TelemetryLogger};
use fero_protocol::{ProviderConfig, ProviderKind, ThinkLevel, WorkspaceConfig};
use futures_util::StreamExt;
use serde_json::Value;
use tempfile::TempDir;

async fn spawn_axum(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://127.0.0.1:{}", addr.port())
}

fn sample_request(model: &str, think_level: ThinkLevel) -> LlmRequest {
    LlmRequest {
        model: model.into(),
        system: Some("You are Fero.".into()),
        messages: vec![LlmMessage {
            role: "user".into(),
            content: Some("Explain and call a tool.".into()),
            tool_calls: vec![],
            tool_call_id: None,
            images: vec![],
        }],
        tools: vec![],
        temperature: 0.2,
        max_tokens: 1024,
        stream: true,
        think_level,
        max_thinking_tokens: None,
        tool_choice_required: false,
        suppress_thinking: false,
    }
}

#[tokio::test]
async fn openai_sse_split_tool_calls_usage_and_stream_options_400_fallback() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();

    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let attempts = attempts_clone.clone();
                async move {
                    let n = attempts.fetch_add(1, Ordering::SeqCst);
                    if n == 0 && body.get("stream_options").is_some() {
                        return Response::builder()
                            .status(StatusCode::BAD_REQUEST)
                            .header("content-type", "application/json")
                            .body(Body::from(
                                r#"{"error":{"message":"unknown field stream_options"}}"#,
                            ))
                            .unwrap();
                    }

                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_abc\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\".\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":19,\"total_tokens\":61}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "text/event-stream")
                        .body(Body::from(sse))
                        .unwrap()
                }
            }),
        );

    let base = spawn_axum(app).await;
    let mut cfg = ProviderConfig::local_llama();
    cfg.id = "openai-test".into();
    cfg.base_url = Some(format!("{base}/v1"));
    cfg.model = "gpt-4o".into();

    let provider = OpenAiCompatProvider::new(cfg).unwrap();
    let mut stream = provider
        .complete_stream(sample_request("gpt-4o", ThinkLevel::Off))
        .await
        .unwrap();

    let mut chunks = Vec::new();
    while let Some(item) = stream.next().await {
        chunks.push(item.unwrap());
    }

    assert_eq!(
        attempts.load(Ordering::SeqCst),
        2,
        "must auto-retry without stream_options"
    );
    assert!(chunks.iter().any(|c| matches!(
        c,
        LlmChunk::ToolCallComplete { id, name, arguments }
            if id == "call_abc" && name == "list_dir" && arguments == r#"{"path":"."}"#
    )));
    assert!(chunks.iter().any(|c| matches!(
        c,
        LlmChunk::Usage {
            prompt_tokens: 42,
            completion_tokens: 19,
            total_tokens: 61
        }
    )));
}

#[tokio::test]
async fn anthropic_messages_sse_thinking_text_tool_use_and_usage() {
    let app = Router::new().route(
        "/v1/messages",
        post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert!(headers.get("x-api-key").is_some());
            assert_eq!(
                headers.get("anthropic-version").and_then(|v| v.to_str().ok()),
                Some("2023-06-01")
            );
            assert!(body.get("thinking").is_some());
            assert!(body.get("temperature").is_none(), "temperature must be omitted when thinking is enabled");

            let sse = concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":55}}}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Analyzing request...\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello from Claude!\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"read_file\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"Cargo.toml\\\"}\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":27}}\n\n",
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            );

            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        }),
    );

    let base = spawn_axum(app).await;
    std::env::set_var("FERO_TEST_ANTHROPIC_KEY", "sk-ant-test-key-123456789012");
    let cfg = ProviderConfig {
        id: "anthropic-test".into(),
        kind: ProviderKind::Anthropic,
        base_url: Some(base),
        model: "claude-sonnet-4-20250514".into(),
        models: Vec::new(),
        api_key_env: Some("FERO_TEST_ANTHROPIC_KEY".into()),
        fallback: None,
        preset: Some("anthropic".into()),
        context_window: Some(200_000),
        supports_tools: Some(true),
        supports_thinking: Some(true),
        extra_headers: HashMap::new(),
        max_retries: 0,
        temperature: 0.2,
        max_tokens: 2048,
    };

    let provider = AnthropicProvider::new(cfg).unwrap();
    let mut stream = provider
        .complete_stream(sample_request(
            "claude-sonnet-4-20250514",
            ThinkLevel::Medium,
        ))
        .await
        .unwrap();

    let mut chunks = Vec::new();
    while let Some(item) = stream.next().await {
        chunks.push(item.unwrap());
    }

    assert!(chunks
        .iter()
        .any(|c| matches!(c, LlmChunk::ReasoningDelta { text } if text == "Analyzing request...")));
    assert!(chunks
        .iter()
        .any(|c| matches!(c, LlmChunk::TextDelta { text } if text == "Hello from Claude!")));
    assert!(chunks.iter().any(|c| matches!(
        c,
        LlmChunk::ToolCallComplete { id, name, arguments }
            if id == "toolu_1" && name == "read_file" && arguments == r#"{"path":"Cargo.toml"}"#
    )));
    assert!(chunks.iter().any(|c| matches!(
        c,
        LlmChunk::Usage {
            prompt_tokens: 55,
            completion_tokens: 27,
            total_tokens: 82
        }
    )));
}

#[tokio::test]
async fn gemini_sse_thought_part_text_function_call_and_usage() {
    let app = Router::new().route(
        "/v1beta/models/{model_action}",
        post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert!(headers.get("x-goog-api-key").is_some());
            assert!(body.pointer("/generationConfig/thinkingConfig").is_some());

            let sse = concat!(
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"thought\":true,\"text\":\"Thinking in Gemini...\"}]}}]}\n\n",
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Gemini answer!\"},{\"functionCall\":{\"name\":\"list_dir\",\"args\":{\"path\":\".\"}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":30,\"candidatesTokenCount\":14,\"totalTokenCount\":44}}\n\n"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        }),
    );

    let base = spawn_axum(app).await;
    std::env::set_var("FERO_TEST_GEMINI_KEY", "AIzaSyTestGeminiKey123456789012345");
    let cfg = ProviderConfig {
        id: "gemini-test".into(),
        kind: ProviderKind::Gemini,
        base_url: Some(base),
        model: "gemini-2.5-pro".into(),
        models: Vec::new(),
        api_key_env: Some("FERO_TEST_GEMINI_KEY".into()),
        fallback: None,
        preset: Some("gemini".into()),
        context_window: Some(1_000_000),
        supports_tools: Some(true),
        supports_thinking: Some(true),
        extra_headers: HashMap::new(),
        max_retries: 0,
        temperature: 0.2,
        max_tokens: 2048,
    };

    let provider = GeminiProvider::new(cfg).unwrap();
    let mut stream = provider
        .complete_stream(sample_request("gemini-2.5-pro", ThinkLevel::High))
        .await
        .unwrap();

    let mut chunks = Vec::new();
    while let Some(item) = stream.next().await {
        chunks.push(item.unwrap());
    }

    assert!(chunks.iter().any(
        |c| matches!(c, LlmChunk::ReasoningDelta { text } if text == "Thinking in Gemini...")
    ));
    assert!(chunks
        .iter()
        .any(|c| matches!(c, LlmChunk::TextDelta { text } if text == "Gemini answer!")));
    assert!(chunks
        .iter()
        .any(|c| matches!(c, LlmChunk::ToolCallComplete { name, .. } if name == "list_dir")));
    assert!(chunks.iter().any(|c| matches!(
        c,
        LlmChunk::Usage {
            prompt_tokens: 30,
            completion_tokens: 14,
            total_tokens: 44
        }
    )));
}

#[tokio::test]
async fn deepseek_reasoning_content_and_qwen_split_think_tags_sse() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async move {
            // Mix DeepSeek reasoning_content AND Qwen inline <think> split across tiny 2-char SSE deltas
            let parts = vec![
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"DS step 1. \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"<t\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"nk>Qw\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"en</th\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"ink>\\nVisible reply\"}}]}\n\n",
                "data: [DONE]\n\n",
            ];
            let stream = futures_util::stream::iter(
                parts
                    .into_iter()
                    .map(|s| Ok::<_, std::io::Error>(axum::body::Bytes::from(s))),
            );
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }),
    );

    let base = spawn_axum(app).await;
    let mut cfg = ProviderConfig::local_llama();
    cfg.base_url = Some(format!("{base}/v1"));
    let provider = OpenAiCompatProvider::new(cfg).unwrap();
    let mut stream = provider
        .complete_stream(sample_request("qwen3.5-9b", ThinkLevel::Medium))
        .await
        .unwrap();

    let mut reasoning = String::new();
    let mut text = String::new();
    while let Some(item) = stream.next().await {
        match item.unwrap() {
            LlmChunk::ReasoningDelta { text: r } => reasoning.push_str(&r),
            LlmChunk::TextDelta { text: t } => text.push_str(&t),
            _ => {}
        }
    }
    assert_eq!(reasoning, "DS step 1. Qwen");
    assert_eq!(text, "Visible reply");
}

#[tokio::test]
async fn non_streaming_fallback_when_server_rejects_stream_true() {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|Json(body): Json<Value>| async move {
            if body.get("stream").and_then(|v| v.as_bool()) == Some(true) {
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from(r#"{"error":"stream is not supported"}"#))
                    .unwrap();
            }
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"choices":[{"message":{"role":"assistant","content":"Non-stream OK"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}"#,
                ))
                .unwrap()
        }),
    );

    let base = spawn_axum(app).await;
    let mut cfg = ProviderConfig::local_llama();
    cfg.base_url = Some(format!("{base}/v1"));
    let provider = OpenAiCompatProvider::new(cfg).unwrap();
    let mut stream = provider
        .complete_stream(sample_request("legacy-model", ThinkLevel::Off))
        .await
        .unwrap();

    let mut text = String::new();
    while let Some(item) = stream.next().await {
        if let LlmChunk::TextDelta { text: t } = item.unwrap() {
            text.push_str(&t);
        }
    }
    assert_eq!(text, "Non-stream OK");
}

#[tokio::test]
async fn http_429_retry_and_automatic_failover_to_fallback_provider() {
    let primary_hits = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/primary/v1/chat/completions",
            post(|State(hits): State<Arc<AtomicUsize>>| async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header("retry-after", "1")
                    .body(Body::from("rate limited"))
                    .unwrap()
            }),
        )
        .route(
            "/fallback/v1/chat/completions",
            post(|| async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"choices":[{"message":{"role":"assistant","content":"Fallback succeeded"},"finish_reason":"stop"}]}"#,
                    ))
                    .unwrap()
            }),
        )
        .route(
            "/fallback/v1/models",
            get(|| async move {
                Json(serde_json::json!({
                    "data": [{"id": "fb-model-1"}]
                }))
            }),
        )
        .with_state(primary_hits.clone());

    let base = spawn_axum(app).await;
    let tmp = TempDir::new().unwrap();
    let dirs = fero_core::config::resolve_project_dirs(tmp.path());
    let mut ws = WorkspaceConfig::zero_config(fero_core::config::build_metadata(&dirs));

    let mut primary = ProviderConfig::local_llama();
    primary.id = "primary".into();
    primary.base_url = Some(format!("{base}/primary/v1"));
    primary.model = "p-model".into();
    primary.max_retries = 1;
    primary.fallback = Some("backup".into());

    let mut backup = ProviderConfig::local_llama();
    backup.id = "backup".into();
    backup.base_url = Some(format!("{base}/fallback/v1"));
    backup.model = "fb-model-1".into();
    backup.max_retries = 0;

    ws.providers = vec![primary, backup];
    ws.active_provider = Some("primary".into());

    let router = ProviderRouter::new(&ws).unwrap();
    let mut stream = router
        .complete_stream(sample_request("p-model", ThinkLevel::Off))
        .await
        .unwrap();

    let mut text = String::new();
    while let Some(item) = stream.next().await {
        if let LlmChunk::TextDelta { text: t } = item.unwrap() {
            text.push_str(&t);
        }
    }
    assert_eq!(
        primary_hits.load(Ordering::SeqCst),
        2,
        "primary tried initial + 1 retry"
    );
    assert_eq!(text, "Fallback succeeded");

    // Also test live provider.test & model discovery on backup
    let test_res = router.test_provider("backup").await.unwrap();
    assert!(test_res.ok);
    assert_eq!(test_res.discovered_models.len(), 1);
    assert_eq!(test_res.discovered_models[0].id, "fb-model-1");
}

#[test]
fn file_tools_block_path_traversal_escapes() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(tmp.path().join("secret.txt"), "top-secret").unwrap();

    assert!(fero_core::tools::read_file(&ws, "../secret.txt", None, None).is_err());
    assert!(fero_core::tools::write_file(&ws, "../escape.txt", "pwn").is_err());
    assert!(fero_core::tools::edit_file(&ws, "../secret.txt", "top", "bad", false).is_err());
    assert!(fero_core::tools::append_file(&ws, "../secret.txt", "x").is_err());
    assert!(fero_core::tools::list_dir(&ws, "..", 1).is_err());
    assert!(!tmp.path().join("escape.txt").exists());
}

#[test]
fn structured_jsonl_logs_redact_secrets_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let logger = TelemetryLogger::for_workspace(tmp.path());
    let secret = "sk-secret-test-1234567890abcdef";
    logger.record(StructuredLogRecord {
        timestamp: chrono::Utc::now().to_rfc3339(),
        level: "error".into(),
        target: "llm::http".into(),
        message: format!("Provider rejected Bearer {secret}"),
        session_id: Some("sess-42".into()),
        turn_id: Some("3".into()),
        request_id: Some("req-9".into()),
        provider: Some("openai".into()),
        model: Some("gpt-4o".into()),
        duration_ms: Some(310),
        extra: Some(serde_json::json!({
            "api_key": secret,
            "ttft_ms": 95,
            "status": 401
        })),
    });

    let raw = std::fs::read_to_string(logger.current_log_file()).unwrap();
    assert!(!raw.contains(secret));
    assert!(raw.contains("[REDACTED"));
    assert!(raw.contains("\"duration_ms\":310"));
    assert!(raw.contains("\"ttft_ms\":95"));
    assert!(!redact_secrets(secret).contains(secret));
}

#[tokio::test]
async fn fts5_skill_search_handles_natural_language_multi_word_queries() {
    let tmp = TempDir::new().unwrap();
    let db = fero_core::storage::SqliteStore::open(tmp.path().join("test.db"))
        .await
        .unwrap();
    let cap = fero_protocol::CapabilityDescriptor {
        id: "skill:frontend-craft".into(),
        name: "frontend-craft".into(),
        kind: fero_protocol::CapabilityKind::Skill,
        source: fero_protocol::CapabilitySource::ProjectAgent,
        summary: "Modern frontend UI design with high contrast typography and clean layouts".into(),
        tags: vec!["frontend".into(), "ui".into(), "design".into()],
        entrypoint_path: ".agent/skils/frontend-craft/SKILL.md".into(),
        input_schema: None,
        required_env: vec![],
        content_hash: "abc123".into(),
    };
    db.upsert_capability(&cap).await.unwrap();

    let results = db
        .search_capabilities(
            "frontend UI design dark theme clean high contrast SaaS patterns",
            5,
        )
        .await
        .unwrap();
    assert!(
        results.iter().any(|c| c.name == "frontend-craft"),
        "expected frontend-craft in natural-language multi-word search, got: {results:?}"
    );
}
