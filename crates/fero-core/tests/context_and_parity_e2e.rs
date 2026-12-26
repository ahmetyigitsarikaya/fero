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

#[tokio::test]
async fn realistic_chitchat_wire_payload_under_12kb_and_browser_preroutes() {
    let tmp = TempDir::new().unwrap();
    // Seed 15 skills + 10 Python tools in .agent/
    for i in 0..15 {
        let sdir = tmp
            .path()
            .join(".agent/skills")
            .join(format!("skill-{i:02}"));
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(
            sdir.join("SKILL.md"),
            format!("---\nname: skill-{i:02}\ndescription: Specialized skill {i} for domain workflows.\n---\n# Skill {i}\nDetailed instructions...\n"),
        )
        .unwrap();
    }
    let tdir = tmp.path().join(".agent/tools");
    std::fs::create_dir_all(&tdir).unwrap();
    for i in 0..10 {
        std::fs::write(
            tdir.join(format!("auditor_{i:02}.py")),
            format!("\"\"\"Static auditor tool {i} for checking code quality, security, and patterns.\"\"\"\n"),
        )
        .unwrap();
    }

    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = captured_bodies.clone();
    let base_url = spawn_sse_mock(move |_turn, body| {
        cb.lock().unwrap().push(body);
        sse_text_done("Hazır.", 1400, 8)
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

    let project_meta = cfg.project.clone();
    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let _ = daemon.registry.full_reindex(&project_meta).await;

    // 1. Chitchat turn: "selam, durum ne?"
    let h1 = daemon
        .agent()
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    h1.prompt("selam, durum ne?").await.unwrap();

    // 2. Browser-intent turn: "tarayıcıyı aç ve test et"
    let h2 = daemon
        .agent()
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    h2.prompt("tarayıcıyı aç ve test et").await.unwrap();

    let bodies = captured_bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2);

    // Check chitchat wire payload
    let body1 = &bodies[0];
    let raw_json1 = serde_json::to_string(body1).unwrap();
    let est = TokenEstimator::default();
    let total_tok1 = est.estimate_str(&raw_json1);
    let sys_tok1 = body1["messages"][0]["content"]
        .as_str()
        .map(|s| est.estimate_str(s))
        .unwrap_or(0);
    let tools1 = body1["tools"].as_array().expect("tools array");

    assert!(
        raw_json1.len() < 12 * 1024,
        "chitchat JSON body must be < 12 KB, got {} bytes",
        raw_json1.len()
    );
    assert!(
        total_tok1 < 3_000,
        "chitchat estimated tokens must be < 3,000, got {total_tok1}"
    );
    assert!(
        sys_tok1 <= 900,
        "system prompt must be <= 900 tokens, got {sys_tok1}"
    );
    assert!(
        tools1.len() <= 10,
        "chitchat first turn must send <= 10 tools, got {}: {:?}",
        tools1.len(),
        tools1
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        !tools1.iter().any(|t| {
            let n = t["function"]["name"].as_str().unwrap_or("");
            n.starts_with("browser_")
                || n.starts_with("fi_")
                || n.starts_with("mcp__")
                || n.starts_with("auditor_")
        }),
        "heavy optional/Python/MCP/browser/fi tools must not be in chitchat turn"
    );

    // Check browser intent auto-activation on turn 2
    let tools2 = bodies[1]["tools"].as_array().expect("tools2 array");
    assert!(
        tools2.iter().any(|t| {
            t["function"]["name"]
                .as_str()
                .unwrap_or("")
                .starts_with("browser_")
        }),
        "browser_* tools must auto-activate for 'tarayıcıyı aç ve test et'"
    );
}

#[tokio::test]
async fn four_hundred_skills_zero_dump_chitchat_under_10kb_and_task_under_12kb() {
    let tmp = TempDir::new().unwrap();
    let long_desc = "Comprehensive domain workflow guidance covering architecture, error boundaries, validation rules, concurrency invariants, and structured verification steps.";
    for i in 0..398 {
        let sdir = tmp
            .path()
            .join(".agent/skills")
            .join(format!("domain-skill-{i:03}"));
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(
            sdir.join("SKILL.md"),
            format!("---\nname: domain-skill-{i:03}\ndescription: {long_desc}\ntags: [general]\n---\n# Skill {i}\nBody\n"),
        )
        .unwrap();
    }
    for (name, desc, tags) in [
        (
            "rust-async-deadlock",
            "Diagnose and fix Tokio async mutex deadlocks across .await boundaries and lock guards in Rust.",
            "[rust, tokio, async, deadlock]",
        ),
        (
            "tokio-concurrency",
            "Tokio task scheduling, bounded channels, and non-blocking async concurrency patterns in Rust.",
            "[rust, tokio, async]",
        ),
    ] {
        let sdir = tmp.path().join(".agent/skills").join(name);
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(
            sdir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\ntags: {tags}\n---\n# {name}\nBody\n"),
        )
        .unwrap();
    }

    let captured_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cb = captured_bodies.clone();
    let base_url = spawn_sse_mock(move |_turn, body| {
        cb.lock().unwrap().push(body);
        sse_text_done("Tamam.", 1100, 8)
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

    let project_meta = cfg.project.clone();
    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let counts = daemon.registry.full_reindex(&project_meta).await.unwrap();
    assert_eq!(counts.skills, 400, "expected 400 indexed skills");

    // 1. Chitchat turn
    let h1 = daemon
        .agent()
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    h1.prompt("selam, durum ne?").await.unwrap();

    // 2. Specific technical task turn
    let h2 = daemon
        .agent()
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    h2.prompt("rust async tokio deadlock çöz").await.unwrap();

    let bodies = captured_bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2);

    let est = TokenEstimator::default();
    let raw1 = serde_json::to_string(&bodies[0]).unwrap();
    let tok1 = est.estimate_str(&raw1);
    println!(
        "400-SKILL CHITCHAT PAYLOAD: bytes={} est_tokens={}",
        raw1.len(),
        tok1
    );
    assert!(
        raw1.len() < 10 * 1024,
        "400-skill chitchat JSON body must be < 10 KB, got {} bytes",
        raw1.len()
    );
    assert!(
        tok1 < 2_500,
        "400-skill chitchat estimated tokens must be < 2,500, got {tok1}"
    );
    assert!(
        !raw1.contains("domain-skill-000") && !raw1.contains("rust-async-deadlock"),
        "400-skill chitchat payload must not dump any skill names or descriptions"
    );

    let raw2 = serde_json::to_string(&bodies[1]).unwrap();
    let tok2 = est.estimate_str(&raw2);
    println!(
        "400-SKILL TASK PAYLOAD: bytes={} est_tokens={}",
        raw2.len(),
        tok2
    );
    assert!(
        raw2.len() < 12 * 1024,
        "400-skill task JSON body must be < 12 KB, got {} bytes",
        raw2.len()
    );
    assert!(
        raw2.contains("rust-async-deadlock") && !raw2.contains("domain-skill-000"),
        "SkillIndex must suggest only relevant top-k skills without dumping unrelated skills"
    );
}

#[tokio::test]
async fn nodejs_prompt_with_tek_tikla_has_zero_fi_tools_and_at_most_14_tools() {
    let tmp = TempDir::new().unwrap();
    let captured_body: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let cb = captured_body.clone();
    let base_url = spawn_sse_mock(move |_turn, body| {
        *cb.lock().unwrap() = Some(body);
        sse_text_done("Tamam.", 1100, 8)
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
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    handle
        .prompt("tek tıkla görev ekleyen saf Node.js HTTP API")
        .await
        .unwrap();

    let body = captured_body.lock().unwrap().clone().expect("body");
    let tools = body["tools"].as_array().expect("tools array");
    let fi_count = tools
        .iter()
        .filter(|t| {
            t["function"]["name"]
                .as_str()
                .unwrap_or("")
                .starts_with("fi_")
        })
        .count();
    assert_eq!(fi_count, 0, "MainWorkspace must have 0 fi_* tools");
    assert!(
        tools.len() <= 14,
        "expected <= 14 tools, got {}: {:?}",
        tools.len(),
        tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn single_line_10kb_json_spills_pretty_and_unspilled_masked_omits_spill_tag() {
    let tmp = TempDir::new().unwrap();
    let budgeter = fero_core::context::ToolOutputBudgeter::for_session(
        tmp.path(),
        Uuid::new_v4(),
        false,
        true,
    );
    let items: Vec<Value> = (0..250)
        .map(|i| json!({ "id": i, "title": format!("TaskPulse item {i}"), "done": i % 2 == 0 }))
        .collect();
    let one_line_json = serde_json::to_string(&json!({ "tasks": items })).unwrap();
    assert!(one_line_json.len() > 10_000);

    let (bounded, _) = budgeter.budget_tool_output("run_shell", "call-json-1", &one_line_json);
    assert!(!bounded.trim().is_empty() && !bounded.starts_with("\n[Truncated"));
    assert!(bounded.contains("TaskPulse item 0"));

    // Spill file is pretty-printed and readable line-by-line via read_spill
    let read_back = budgeter.read_spill("call-json-1", 1, 25).unwrap();
    let content = read_back["content"].as_str().unwrap_or("");
    assert!(content.contains('\n') && content.contains("\"tasks\""));

    // Unspilled tool call masked by window_compiler must NOT emit `(spill: ...)`
    let mut msgs = vec![
        LlmMessage::text("user", "start"),
        LlmMessage {
            role: "assistant".into(),
            content: Some("checking".into()),
            tool_calls: vec![LlmToolCall {
                id: "call-no-spill".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"a.js"}"#.into(),
            }],
            tool_call_id: None,
            images: vec![],
        },
        LlmMessage::tool_result("call-no-spill", "line\n".repeat(40)),
        LlmMessage::text("assistant", "t1"),
        LlmMessage::text("user", "u1"),
        LlmMessage::text("assistant", "t2"),
        LlmMessage::text("user", "u2"),
        LlmMessage::text("assistant", "t3"),
        LlmMessage::text("user", "u3"),
    ];
    fero_core::context::compile_context_window(&mut msgs, 2, true, 1, Some(&budgeter.spill_root));
    let masked_body = msgs[2].content.as_deref().unwrap_or("");
    assert!(masked_body.starts_with("[Masked · read_file"));
    assert!(
        !masked_body.contains("(spill:"),
        "must not emit (spill: ...) when spill file does not exist: {masked_body}"
    );
}

#[test]
fn old_write_file_args_pruned_and_failed_run_shell_preserves_error_line() {
    let big_code = (1..=120)
        .map(|i| format!("const x{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    let write_args = serde_json::to_string(&json!({
        "path": "src/server.js",
        "content": big_code,
    }))
    .unwrap();
    let mut msgs = vec![
        LlmMessage::text("user", "write server"),
        LlmMessage {
            role: "assistant".into(),
            content: None,
            tool_calls: vec![LlmToolCall {
                id: "call-w1".into(),
                name: "write_file".into(),
                arguments: write_args,
            }],
            tool_call_id: None,
            images: vec![],
        },
        LlmMessage::tool_result("call-w1", r#"{"ok":true}"#),
        LlmMessage::text("assistant", "run tests"),
        LlmMessage {
            role: "assistant".into(),
            content: None,
            tool_calls: vec![LlmToolCall {
                id: "call-sh1".into(),
                name: "run_shell".into(),
                arguments: r#"{"command":"node --test"}"#.into(),
            }],
            tool_call_id: None,
            images: vec![],
        },
        LlmMessage::tool_result(
            "call-sh1",
            format!(
                "{{\"ok\":false,\"exit_code\":1,\"stderr_tail\":\"{}\nSyntaxError: Unexpected token '}}' at line 42\"}}",
                "noise line\\n".repeat(30)
            ),
        ),
        LlmMessage::text("assistant", "t1"),
        LlmMessage::text("user", "u1"),
        LlmMessage::text("assistant", "t2"),
        LlmMessage::text("user", "u2"),
    ];
    fero_core::context::compile_context_window(&mut msgs, 2, true, 1, None);

    // 1. Old write_file arguments pruned below 200 bytes while remaining valid JSON
    let pruned_args = &msgs[1].tool_calls[0].arguments;
    assert!(
        pruned_args.len() < 200,
        "expected pruned write_file args < 200B, got {}B: {pruned_args}",
        pruned_args.len()
    );
    assert!(serde_json::from_str::<Value>(pruned_args).is_ok());

    // 2. Recent failed run_shell (within 3 turns) preserves real SyntaxError line
    let sh_body = msgs[5].content.as_deref().unwrap_or("");
    assert!(sh_body.contains("SyntaxError: Unexpected token"));
}

#[test]
fn skill_index_filters_irrelevant_tech_skills_on_nodejs_prompt() {
    use fero_core::registry::SkillIndex;
    use fero_protocol::{CapabilityDescriptor, CapabilityKind, CapabilitySource};
    let make = |name: &str, summary: &str, tags: &[&str]| CapabilityDescriptor {
        id: format!("skill:{name}"),
        name: name.into(),
        kind: CapabilityKind::Skill,
        source: CapabilitySource::ProjectAgent,
        summary: summary.into(),
        entrypoint_path: format!(".agent/skills/{name}/SKILL.md"),
        tags: tags.iter().map(|s| (*s).to_string()).collect(),
        input_schema: None,
        required_env: vec![],
        content_hash: "h".into(),
    };
    let idx = SkillIndex::from_descriptors(&[
        make(
            "php-modern-backend",
            "Engineer strict PHP 8.2+ HTTP API backend servers.",
            &["php", "backend"],
        ),
        make(
            "cpp-modern-systems",
            "Write modern C++20/23 HTTP systems and data servers.",
            &["cpp", "systems"],
        ),
        make(
            "imaging-data-commons",
            "Query imaging data commons store via HTTP API.",
            &["imaging", "data"],
        ),
    ]);
    let hits = idx.top_k("tek tıkla görev ekleyen saf Node.js HTTP API", 5);
    assert!(
        hits.is_empty(),
        "Node.js prompt must not match php/cpp/imaging skills, got: {hits:?}"
    );
}

#[tokio::test]
async fn qa_alias_readonly_architect_finish_task_and_verbatim_strip_work() {
    use fero_core::swarm::plan_bridge::enforce_wave_dependencies;
    use fero_protocol::{ContractSpec, PlanDocument, PlanTaskSpec};
    use std::path::Path;

    // 1. Role alias normalization (`qa` -> `tester`, `api` -> `backend`)
    let mut plan = PlanDocument {
        plan_id: "p1".into(),
        goal: "Build TaskPulse".into(),
        complexity: "auto_plan".into(),
        contract: ContractSpec::default(),
        tasks: vec![
            PlanTaskSpec {
                id: "t1".into(),
                title: "API".into(),
                role: "api".into(),
                owned_paths: vec!["server.js".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                wave: 0,
                tdd_first: false,
            },
            PlanTaskSpec {
                id: "t2".into(),
                title: "QA".into(),
                role: "qa".into(),
                owned_paths: vec!["test.js".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                wave: 0,
                tdd_first: false,
            },
        ],
        verification_commands: vec![],
        updated_at: String::new(),
    };
    enforce_wave_dependencies(&mut plan).unwrap();
    assert_eq!(plan.tasks[0].role, "backend");
    assert_eq!(plan.tasks[1].role, "tester");

    // 2. Verbatim path stripping
    let stripped = fero_core::tools::strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\demo"));
    assert_eq!(stripped.to_string_lossy(), r"C:\Users\demo");

    // 3. Read-only architect calling `finish_task` with 0 modified files succeeds cleanly
    let tmp = TempDir::new().unwrap();
    let base_url = spawn_sse_mock(move |_turn, _body| {
        sse_tool_call(
            "c-arch",
            "finish_task",
            json!({
                "summary": "Architecture verified cleanly with 0 file edits.",
                "verified_commands": []
            }),
            900,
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
    let res = daemon
        .state_machine
        .invoke_builtin_for_test(
            Uuid::new_v4(),
            "spawn_subagent",
            json!({
                "role": "arch",
                "task": "Review architecture without writing files."
            }),
        )
        .await
        .unwrap();
    assert!(
        res.ok,
        "readonly architect finish_task must succeed: {:?}",
        res.value
    );
    assert_eq!(res.value["status"], "completed");
}

#[tokio::test]
async fn architect_survives_20k_cumulative_tokens_and_finishes_without_files_or_commands() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    let base_url = spawn_sse_mock(move |turn, _body| {
        if turn < 5 {
            sse_tool_call(
                Box::leak(format!("c-arch-{turn}").into_boxed_str()),
                "read_file",
                json!({ "path": "Cargo.toml" }),
                5_000,
            )
        } else {
            sse_tool_call(
                "c-arch-done",
                "finish_task",
                json!({ "summary": "Architecture plan verified cleanly." }),
                5_000,
            )
        }
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg.default_profile = PermissionProfile::Turbo;
    cfg.swarm.max_swarm_tokens = 12_000;
    cfg.active_provider = Some("localmock".into());
    let mut p = ProviderConfig::local_llama();
    p.id = "localmock".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(base_url);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let res = daemon
        .state_machine
        .invoke_builtin_for_test(
            Uuid::new_v4(),
            "spawn_subagent",
            json!({
                "role": "architect",
                "task": "Inspect Cargo.toml and produce an architecture summary."
            }),
        )
        .await
        .unwrap();

    assert!(res.ok, "architect must succeed cleanly: {:?}", res.value);
    assert_eq!(res.value["status"], "completed");
    assert!(
        res.value["tokens_used"].as_u64().unwrap_or(0) > 20_000,
        "expected > 20,000 cumulative tokens without budget_exceeded, got: {:?}",
        res.value["tokens_used"]
    );
}

#[tokio::test]
async fn main_workspace_two_subagents_prompt_has_no_fi_claim_identity_and_under_16kb() {
    let tmp = TempDir::new().unwrap();
    let captured_body: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let cb = captured_body.clone();
    let base_url = spawn_sse_mock(move |_turn, body| {
        *cb.lock().unwrap() = Some(body);
        sse_text_done("Tamam.", 1100, 8)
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
        .session_kind(SessionKind::MainWorkspace)
        .spawn()
        .await
        .unwrap();
    handle
        .prompt("spawn_subagent kullanarak 2 paralel sub-agent aç")
        .await
        .unwrap();

    let body = captured_body.lock().unwrap().clone().expect("body");
    let raw_json = serde_json::to_string(&body).unwrap();
    let tools = body["tools"].as_array().expect("tools array");

    assert!(
        raw_json.len() < 16 * 1024,
        "body must be < 16 KB, got {} bytes",
        raw_json.len()
    );
    assert!(
        tools.len() <= 14,
        "expected <= 14 tools, got {}",
        tools.len()
    );
    assert!(
        !raw_json.contains("fi_claim_identity"),
        "MainWorkspace must never expose fi_claim_identity in tools or messages"
    );
}

#[test]
fn glob_files_excludes_fero_spill_by_default() {
    let tmp = TempDir::new().unwrap();
    std::fs::create_dir_all(tmp.path().join(".fero/spill/sess")).unwrap();
    std::fs::write(tmp.path().join(".fero/spill/sess/foo.txt"), "spill data").unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src/app.js"), "console.log(1);").unwrap();

    let res = fero_core::tools::glob_files(tmp.path(), "**/*", None, 100).unwrap();
    let matches = res.value["files"].as_array().expect("files array");
    let paths: Vec<&str> = matches.iter().filter_map(|v| v.as_str()).collect();
    assert!(
        paths
            .iter()
            .any(|p| p.contains("src/app.js") || p.contains("src\\app.js")),
        "expected src/app.js in {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.contains(".fero")),
        "glob_files must exclude .fero/spill by default: {paths:?}"
    );
}
