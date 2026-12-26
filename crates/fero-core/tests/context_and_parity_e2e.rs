//! End-to-end verification tests for:
//! 1. Library-style Core Agent API (`Daemon::agent()`) & Full-Parity Sub-Agents
//! 2. Per-agent `ThinkingMode` (`Off`, `Low`, `High`, `Max`) & historical `<think>` stripping
//! 3. Per-agent `ContextBudget` (`extended`) & 80% model window clamp
//! 4. 2-word prompt low initial payload (< 3,500 tokens)
//! 5. 20-turn non-bloating benchmark (Rolling Vision <= 1 frame + lossless `.fero/spill/` + `read_spill`)
//! 6. Byte-for-byte prefix & tools JSON stability across 5 consecutive turns
//! 7. Active vs. cumulative token separation (> 60K cumulative with < 10K active never kills sub-agent)

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use axum::{extract::State, response::IntoResponse, routing::post, Json, Router};
use fero_core::context::{ContextEngine, ContextEngineInit, TokenEstimator};
use fero_core::llm::types::{LlmImageAttachment, LlmMessage, LlmTool, LlmToolCall};
use fero_protocol::{
    AgentIdentity, ContextBudget, ContextConfig, InteractionState, PermissionProfile,
    ProviderConfig, ProviderKind, SessionKind, ThinkLevel, ThinkingConfig, ThinkingMode,
};
use serde_json::{json, Value};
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

fn sse_text_done(text: &str, prompt_tokens: u64, completion_tokens: u64) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{
                "index": 0,
                "delta": { "content": text },
                "finish_reason": null
            }]
        }),
        json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "stop"
            }]
        }),
        json!({
            "choices": [],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "total_tokens": prompt_tokens + completion_tokens
            }
        })
    )
}

fn sse_tool_call(id: &str, name: &str, args: Value, prompt_tokens: u64) -> String {
    let args_str = serde_json::to_string(&args).unwrap();
    format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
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
        json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "tool_calls"
            }]
        }),
        json!({
            "choices": [],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": 64,
                "total_tokens": prompt_tokens + 64
            }
        })
    )
}

#[tokio::test]
async fn core_agent_library_api_and_full_parity() {
    let tmp = TempDir::new().unwrap();
    let seen_tools: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let st = seen_tools.clone();

    let base_url = spawn_sse_mock(move |_turn, body| {
        if let Some(arr) = body.get("tools").and_then(Value::as_array) {
            let mut g = st.lock().unwrap();
            for item in arr {
                if let Some(name) = item
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                {
                    g.push(name.to_string());
                }
            }
        }
        sse_text_done("Library API verified.", 420, 12)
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
    let handle = daemon
        .agent()
        .session_kind(SessionKind::InteractionApp)
        .identity(AgentIdentity {
            agent_id: "sdk-agent".into(),
            display_name: "Nova".into(),
            color_hex: "#22D3EE".into(),
            short_role: Some("Desktop".into()),
            state: InteractionState::Idle,
            queued: false,
        })
        .thinking(ThinkingConfig::medium())
        .context_budget(ContextBudget::extended(Some(48_000)))
        .inherit_full_capabilities(true)
        .spawn()
        .await
        .unwrap();

    handle.prompt("Inspect active windows").await.unwrap();
    let tools = seen_tools.lock().unwrap().clone();
    assert!(tools.iter().any(|t| t == "fi_claim_identity"));
    assert!(tools.iter().any(|t| t == "fi_list_windows"));
    assert!(tools.iter().any(|t| t == "spawn_subagent"));
}

#[test]
fn per_agent_thinking_mode_and_historical_think_stripping() {
    assert_eq!(
        ThinkingMode::Off.resolve_to_think_level(ThinkLevel::High),
        ThinkLevel::Off
    );
    assert_eq!(
        ThinkingMode::Low.resolve_to_think_level(ThinkLevel::High),
        ThinkLevel::Low
    );
    assert_eq!(
        ThinkingMode::High.resolve_to_think_level(ThinkLevel::Off),
        ThinkLevel::High
    );
    assert_eq!(
        ThinkingMode::Max.resolve_to_think_level(ThinkLevel::Off),
        ThinkLevel::High
    );
    assert_eq!(
        ThinkingConfig::max().effective_max_thinking_tokens(ThinkLevel::Off),
        24_576
    );

    let tmp = TempDir::new().unwrap();
    let mut engine = ContextEngine::new(ContextEngineInit {
        session_id: Uuid::new_v4(),
        fero_dir: tmp.path().to_path_buf(),
        workspace_root: "/repo".into(),
        session_kind: SessionKind::MainWorkspace,
        config: ContextConfig::default(),
        budget: ContextBudget::balanced(),
        model_context_window: 65_536,
        thinking: ThinkingConfig::high(),
        custom_instructions: None,
    });

    let mut turn1 = LlmMessage::text(
        "assistant",
        "<think>very long internal chain of thought</think>Final concise answer.",
    );
    turn1.tool_calls.push(LlmToolCall {
        id: "call_1".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"src/main.rs"}"#.into(),
    });
    let mut msgs = vec![
        LlmMessage::text("user", "Check main.rs"),
        turn1,
        LlmMessage::tool_result("call_1", "fn main() {}"),
        LlmMessage::text("user", "Now what?"),
    ];
    engine.prepare_request(vec![], &mut msgs, None);
    let think_count = msgs
        .iter()
        .filter(|m| m.content.as_deref().unwrap_or("").contains("<think>"))
        .count();
    assert_eq!(think_count, 0, "0 historical <think> blocks may remain");
}

#[test]
fn per_agent_extended_context_and_eighty_percent_clamp() {
    let extended = ContextBudget::extended(Some(48_000));
    let (deep, clamped_128k) = extended.clamp_to_model_window(131_072);
    assert!(!clamped_128k);
    assert!(deep.hard_reset_threshold_tokens >= 68_000);

    let (clamped_32k, was_clamped) = extended.clamp_to_model_window(32_768);
    assert!(was_clamped);
    assert!(clamped_32k.hard_reset_threshold_tokens <= (32_768f64 * 0.80) as u32);
    assert!(clamped_32k.target_active_tokens < clamped_32k.hard_reset_threshold_tokens);
}

#[tokio::test]
async fn two_word_prompt_stays_below_3500_tokens() {
    let tmp = TempDir::new().unwrap();
    let captured_body: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let cb = captured_body.clone();

    let base_url = spawn_sse_mock(move |_turn, body| {
        *cb.lock().unwrap() = Some(body);
        sse_text_done("Merhaba!", 900, 8)
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Safe;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let handle = daemon
        .agent()
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    handle.prompt("merhaba").await.unwrap();

    let body = captured_body
        .lock()
        .unwrap()
        .clone()
        .expect("captured body");
    let estimator = TokenEstimator::default();
    let sys_tokens = body["messages"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(|s| estimator.estimate_str(s))
        .unwrap_or(0);
    let tools_tokens = body
        .get("tools")
        .map(|t| estimator.estimate_str(&t.to_string()))
        .unwrap_or(0);
    let history_tokens = body["messages"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .skip(1)
                .map(|m| estimator.estimate_str(&m.to_string()))
                .sum::<u64>()
        })
        .unwrap_or(0);
    let total = sys_tokens + tools_tokens + history_tokens;
    assert!(
        total < 3500,
        "2-word prompt total must be < 3500 tokens (system={sys_tokens}, tools={tools_tokens}, history={history_tokens}, total={total})"
    );
}

#[test]
fn twenty_turn_context_stays_bounded_with_spill_and_rolling_vision() {
    let tmp = TempDir::new().unwrap();
    let mut engine = ContextEngine::new(ContextEngineInit {
        session_id: Uuid::new_v4(),
        fero_dir: tmp.path().to_path_buf(),
        workspace_root: "/repo".into(),
        session_kind: SessionKind::MainWorkspace,
        config: ContextConfig::default(),
        budget: ContextBudget::local_tight(),
        model_context_window: 32_768,
        thinking: ThinkingConfig::high(),
        custom_instructions: None,
    });

    let mut msgs = Vec::new();
    let mut spill_id = String::new();
    let big_file = (1..=600)
        .map(|i| format!("pub fn line_{i}() -> usize {{ {i} }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let big_terminal = (1..=1200)
        .map(|i| format!("\x1b[32mINFO\x1b[0m build step {i} ok"))
        .collect::<Vec<_>>()
        .join("\n");

    for turn in 0..20usize {
        msgs.push(LlmMessage::text("user", format!("Step {turn}")));
        let cid = format!("call_{turn}");
        let mut asst = LlmMessage::text(
            "assistant",
            format!(
                "<think>{}</think>Running step {turn}.",
                "reasoning ".repeat(220)
            ),
        );
        asst.tool_calls.push(LlmToolCall {
            id: cid.clone(),
            name: if turn % 3 == 0 {
                "read_file".into()
            } else if turn % 3 == 1 {
                "run_shell".into()
            } else {
                "write_file".into()
            },
            arguments: if turn % 3 == 2 {
                json!({ "path": "src/app.rs", "content": "x".repeat(1500) }).to_string()
            } else {
                json!({ "path": format!("src/f{turn}.rs") }).to_string()
            },
        });
        msgs.push(asst);

        let raw_out = if turn % 3 == 0 {
            big_file.clone()
        } else {
            big_terminal.clone()
        };
        let (bounded, saved) = engine
            .budgeter
            .budget_tool_output("read_file", &cid, &raw_out);
        engine.tracker.record_saved(saved);
        if turn == 0 {
            spill_id = cid.clone();
        }
        let mut tool_msg = LlmMessage::tool_result(&cid, bounded);
        if turn % 5 == 0 {
            tool_msg.images.push(LlmImageAttachment {
                mime_type: "image/jpeg".into(),
                base64_data: "QUFB".into(),
            });
        }
        msgs.push(tool_msg);

        let (_tools, active_tok, _reset) = engine.prepare_request(vec![], &mut msgs, None);
        assert!(
            active_tok <= 14_000,
            "turn {turn}: active_tok {active_tok} exceeded local_tight ceiling"
        );
    }

    // Rolling Vision keeps at most 1 image frame
    let img_count: usize = msgs.iter().map(|m| m.images.len()).sum();
    assert!(img_count <= 1, "expected <= 1 image frame, got {img_count}");

    // Lossless disk spill read_spill works
    let spilled = engine.budgeter.read_spill(&spill_id, 550, 600).unwrap();
    let content = spilled["content"].as_str().unwrap_or("");
    assert!(content.contains("pub fn line_600()"));
}

#[test]
fn immutable_prefix_and_tools_json_byte_identical_over_5_turns() {
    let tmp = TempDir::new().unwrap();
    let mut engine = ContextEngine::new(ContextEngineInit {
        session_id: Uuid::new_v4(),
        fero_dir: tmp.path().to_path_buf(),
        workspace_root: "/repo".into(),
        session_kind: SessionKind::MainWorkspace,
        config: ContextConfig::default(),
        budget: ContextBudget::balanced(),
        model_context_window: 65_536,
        thinking: ThinkingConfig::medium(),
        custom_instructions: None,
    });
    let catalog = vec![LlmTool {
        name: "read_file".into(),
        description: "Read file.\nVerbose docs.".into(),
        parameters: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
    }];
    let mut msgs = vec![LlmMessage::text("user", "turn 0")];
    let (tools0, _, _) = engine.prepare_request(catalog.clone(), &mut msgs, None);
    let prefix0 = engine.immutable_prefix.clone();
    let tools_json0 = serde_json::to_string(&tools0).unwrap();

    for t in 1..=5 {
        msgs.push(LlmMessage::text("assistant", format!("ok {t}")));
        msgs.push(LlmMessage::text("user", format!("turn {t}")));
        let (tools_t, _, _) = engine.prepare_request(catalog.clone(), &mut msgs, None);
        assert_eq!(engine.immutable_prefix, prefix0);
        assert_eq!(serde_json::to_string(&tools_t).unwrap(), tools_json0);
    }
}

#[tokio::test]
async fn high_cumulative_tokens_with_low_active_context_never_kills_subagent() {
    let tmp = TempDir::new().unwrap();
    // Simulate 10 turns each reporting 7,000 prompt_tokens -> 70,000 cumulative_tokens (> 60K)
    // while active context stays compact (< 10K).
    let base_url = spawn_sse_mock(move |turn, _body| {
        if turn < 10 {
            sse_tool_call(
                Box::leak(format!("c-{turn}").into_boxed_str()),
                "list_dir",
                json!({ "path": "." }),
                7_000,
            )
        } else {
            sse_tool_call(
                "c-done",
                "finish_subtask",
                json!({
                    "status": "completed",
                    "summary": "Completed 10 turns cleanly despite >60K cumulative tokens.",
                    "files_modified": [],
                    "commands_verified": []
                }),
                7_000,
            )
        }
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    // Set legacy default_subagent_max_tokens low (e.g. 25,000) to prove cumulative spend doesn't kill it
    cfg.swarm.default_subagent_max_tokens = 25_000;
    cfg.swarm.max_swarm_tokens = 500_000;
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
    let res = daemon
        .state_machine
        .invoke_builtin_for_test(
            sid,
            "spawn_subagent",
            json!({
                "role": "coder",
                "task": "Run 10 list_dir steps and finish."
            }),
        )
        .await
        .unwrap();

    assert!(
        res.ok,
        "subagent must complete cleanly without budget_exceeded: {:?}",
        res.value
    );
    assert_eq!(res.value["status"], "completed");
    assert!(
        res.value["tokens_used"].as_u64().unwrap_or(0) > 60_000,
        "expected cumulative tokens > 60,000, got: {:?}",
        res.value["tokens_used"]
    );
}
