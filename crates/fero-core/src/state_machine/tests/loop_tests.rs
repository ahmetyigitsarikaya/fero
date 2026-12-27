use super::super::compaction_bridge::prune_rolling_vision_frames;
use super::super::types::builtin_tools;
use super::super::*;
use crate::llm::{LlmChunk, LlmMessage};
use fero_protocol::{InputKind, PermissionProfile};
use futures_util::StreamExt;
use std::time::Duration;
use tempfile::TempDir;

#[tokio::test]
async fn four_turn_live_websocket_agentic_loop() {
    use crate::llm::MockLlmProvider;
    use crate::transport::handler::JsonRpcDispatcher;
    use crate::transport::ws::WsServer;
    use fero_protocol::{EventEnvelope, JsonRpcRequest, JsonRpcResponse};
    use futures_util::SinkExt;
    use tokio_tungstenite::{connect_async, tungstenite::Message};

    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join(".fero").join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::create_dir_all(tmp.path().join(".fero").join("skills").join("guide")).unwrap();
    std::fs::write(
            tmp.path()
                .join(".fero")
                .join("skills")
                .join("guide")
                .join("SKILL.md"),
            "---\nname: guide\ndescription: Project editing guide\n---\n# Guide\nAlways verify edits.\n",
        )
        .unwrap();
    std::fs::write(tmp.path().join("target.txt"), "before edit\n").unwrap();

    let project = fero_protocol::ProjectMetadata {
        name: "ws-4turn".into(),
        root: tmp.path().to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: tmp.path().join(".fero").to_string_lossy().to_string(),
        agent_dir: tmp.path().join(".agent").to_string_lossy().to_string(),
        state_dir: state_dir.to_string_lossy().to_string(),
        db_path: state_dir.join("fero.db").to_string_lossy().to_string(),
        daemon_file: state_dir.join("daemon.json").to_string_lossy().to_string(),
        agent_md_path: tmp
            .path()
            .join(".fero")
            .join("AGENT.md")
            .to_string_lossy()
            .to_string(),
    };
    let config = fero_protocol::WorkspaceConfig::zero_config(project.clone());
    let storage = Arc::new(SqliteStore::open(&project.db_path).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Safe);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let registry = CapabilityRegistry::new(storage.clone());
    registry.full_reindex(&project).await.unwrap();
    let blackboard = Blackboard::new(storage.clone());

    let mock = Arc::new(MockLlmProvider::new());
    // Turn 1: search_capabilities + load_skill (auto-allowed)
    mock.push_turn(vec![
        LlmChunk::ToolCallComplete {
            id: "call_1".into(),
            name: "search_capabilities".into(),
            arguments: r#"{"query":"guide","limit":5}"#.into(),
        },
        LlmChunk::ToolCallComplete {
            id: "call_2".into(),
            name: "load_skill".into(),
            arguments: r#"{"name":"guide"}"#.into(),
        },
        LlmChunk::Done {
            finish_reason: "tool_calls".into(),
        },
    ])
    .await;
    // Turn 2: ask_user -> WaitingForUser -> input.respond -> resume
    mock.push_turn(vec![
            LlmChunk::ToolCallComplete {
                id: "call_3".into(),
                name: "ask_user".into(),
                arguments: r#"{"prompt":"Which replacement word?","options":["after","next"],"allow_freeform":true}"#.into(),
            },
            LlmChunk::Done {
                finish_reason: "tool_calls".into(),
            },
        ])
        .await;
    // Turn 3a: edit_file in Safe mode -> PermissionApproval -> Deny (agent adapts without crashing)
    mock.push_turn(vec![
        LlmChunk::ToolCallComplete {
            id: "call_4".into(),
            name: "edit_file".into(),
            arguments: r#"{"path":"target.txt","old_text":"before","new_text":"denied_attempt"}"#
                .into(),
        },
        LlmChunk::Done {
            finish_reason: "tool_calls".into(),
        },
    ])
    .await;
    // Turn 3b: edit_file retry -> PermissionApproval -> Allow (file edited + snapshot created)
    mock.push_turn(vec![
        LlmChunk::ToolCallComplete {
            id: "call_5".into(),
            name: "edit_file".into(),
            arguments: r#"{"path":"target.txt","old_text":"before","new_text":"after"}"#.into(),
        },
        LlmChunk::Done {
            finish_reason: "tool_calls".into(),
        },
    ])
    .await;
    // Turn 4: final streamed response -> Completed
    mock.push_turn(vec![
        LlmChunk::TextDelta {
            text: "Updated ".into(),
        },
        LlmChunk::TextDelta {
            text: "target.txt safely.".into(),
        },
        LlmChunk::Done {
            finish_reason: "stop".into(),
        },
    ])
    .await;

    let router = ProviderRouter::with_provider(mock);
    let runtime = AgentRuntime::new(
        config,
        storage.clone(),
        bus.clone(),
        hooks,
        permission_gate,
        secret_vault,
        sandbox,
        router,
        registry,
        blackboard,
    );

    let dispatcher = Arc::new(JsonRpcDispatcher::new());
    {
        let rt = runtime.clone();
        dispatcher.register("agent.prompt", move |params| {
            let rt = rt.clone();
            Box::pin(async move {
                let sid = Uuid::parse_str(params["session_id"].as_str().unwrap()).unwrap();
                let prompt = params["prompt"].as_str().unwrap().to_string();
                tokio::spawn(async move {
                    let _ = rt.submit_prompt(sid, "main", &prompt).await;
                });
                Ok(serde_json::json!({ "accepted": true }))
            })
        });
    }
    {
        let rt = runtime.clone();
        dispatcher.register("input.respond", move |params| {
            let rt = rt.clone();
            Box::pin(async move {
                let request_id = Uuid::parse_str(params["request_id"].as_str().unwrap()).unwrap();
                let resp = if let Some(approved) = params.get("approved").and_then(|v| v.as_bool())
                {
                    InputResponse::approval(request_id, approved, false)
                } else {
                    InputResponse::answer(
                        request_id,
                        params.get("answer").and_then(|v| v.as_str()).unwrap_or(""),
                    )
                };
                rt.resolve_input(resp).await?;
                Ok(serde_json::json!({ "resolved": true }))
            })
        });
    }

    let mut ws = WsServer::new(0, dispatcher);
    ws.start().await.unwrap();
    let port = ws.bound_port().unwrap();
    let mut bus_rx = bus.subscribe();
    let ws_tx = ws.broadcaster();
    tokio::spawn(async move {
        while let Ok(env) = bus_rx.recv().await {
            let _ = ws_tx.send(env);
        }
    });

    let (mut client_ws, _) = connect_async(format!("ws://127.0.0.1:{port}/ws"))
        .await
        .unwrap();
    let session_id = Uuid::new_v4();
    let start_req = JsonRpcRequest::new(
        "req-start",
        "agent.prompt",
        serde_json::json!({ "session_id": session_id.to_string(), "prompt": "update target.txt" }),
    );
    client_ws
        .send(Message::Text(
            serde_json::to_string(&start_req).unwrap().into(),
        ))
        .await
        .unwrap();

    let mut approval_count = 0usize;
    let mut saw_completed = false;
    let mut saw_snapshot = false;
    let mut streamed = String::new();
    let mut rpc_seq = 1u32;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && !saw_completed {
        let msg = tokio::time::timeout(Duration::from_secs(3), client_ws.next())
            .await
            .expect("ws event timeout");
        let Some(Ok(Message::Text(text))) = msg else {
            break;
        };
        if serde_json::from_str::<JsonRpcResponse>(&text).is_ok() {
            continue;
        }
        let Ok(env) = serde_json::from_str::<EventEnvelope>(&text) else {
            continue;
        };
        match env.event {
            DaemonEvent::TokenDelta { delta, .. } => streamed.push_str(&delta),
            DaemonEvent::SnapshotCreated { .. } => saw_snapshot = true,
            DaemonEvent::InputRequested { request } => {
                rpc_seq += 1;
                let params = match request.kind {
                    InputKind::ClarificationQuestion { .. } => {
                        serde_json::json!({
                            "request_id": request.request_id.to_string(),
                            "answer": "after"
                        })
                    }
                    InputKind::PermissionApproval { .. } => {
                        approval_count += 1;
                        // First approval: DENY; second approval: ALLOW
                        let approved = approval_count >= 2;
                        serde_json::json!({
                            "request_id": request.request_id.to_string(),
                            "approved": approved
                        })
                    }
                };
                let reply = JsonRpcRequest::new(format!("req-{rpc_seq}"), "input.respond", params);
                client_ws
                    .send(Message::Text(serde_json::to_string(&reply).unwrap().into()))
                    .await
                    .unwrap();
            }
            DaemonEvent::AgentStateChanged {
                current: AgentState::Completed,
                ..
            } => {
                saw_completed = true;
            }
            _ => {}
        }
    }

    assert!(saw_completed, "expected Completed state");
    assert!(saw_snapshot, "expected SnapshotCreated event");
    assert_eq!(approval_count, 2, "expected 1 Deny + 1 Allow approval");
    assert_eq!(streamed, "Updated target.txt safely.");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("target.txt")).unwrap(),
        "after edit\n"
    );

    let persisted = storage.get_messages(session_id, 50, 0).await.unwrap();
    assert!(
        persisted.len() >= 8,
        "expected multi-turn messages persisted in SQLite"
    );
}

#[test]
fn system_prompt_includes_gentle_skill_guidance_and_catalog() {
    let caps = vec![
        "- frontend-craft: Design tokens and anti-AI-slop UI craft".to_string(),
        "- testing-strategy: Deterministic testing pyramid".to_string(),
    ];
    let prompt = build_system_prompt(&caps);
    assert!(prompt.contains("frontend-craft"));
    assert!(prompt.contains("testing-strategy"));
    assert!(prompt.contains("load_skill"));
    assert!(prompt.contains("search_capabilities"));
    assert!(prompt.contains("Do not force-load unrelated skills"));
}

#[tokio::test]
async fn run_shell_executes_inside_canonical_windows_verbatim_path() {
    let tmp = tempfile::TempDir::new().unwrap();
    // canonicalize() yields `\\?\C:\...` on Windows
    let canonical = tmp.path().canonicalize().unwrap();
    let meta = fero_protocol::ProjectMetadata {
        name: "shell-test".into(),
        root: canonical.to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: canonical.join(".fero").to_string_lossy().to_string(),
        agent_dir: canonical.join(".agent").to_string_lossy().to_string(),
        state_dir: canonical
            .join(".fero")
            .join("state")
            .to_string_lossy()
            .to_string(),
        db_path: ":memory:".into(),
        daemon_file: canonical
            .join(".fero")
            .join("state")
            .join("daemon.json")
            .to_string_lossy()
            .to_string(),
        agent_md_path: canonical
            .join(".fero")
            .join("AGENT.md")
            .to_string_lossy()
            .to_string(),
    };
    let mut config = WorkspaceConfig::zero_config(meta);
    config.default_profile = PermissionProfile::Turbo;

    let storage = Arc::new(SqliteStore::open(":memory:").await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hook_registry = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Turbo);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage,
        bus,
        hook_registry,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();
    let out = runtime
        .execute_builtin_tool(
            session_id,
            "main",
            builtin_tools::RUN_SHELL,
            &serde_json::json!({ "command": "echo fero-utf8-çğıöşü" }),
        )
        .await
        .unwrap();
    assert!(out.ok, "run_shell failed: {:?}", out.value);
    assert_eq!(out.value["exit_code"], 0);
    let stdout = out.value["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("fero-utf8"),
        "unexpected stdout: {stdout:?}"
    );
}

#[tokio::test]
async fn partial_write_file_eof_saves_to_disk_with_snapshot_and_continues_via_append_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    let meta = fero_protocol::ProjectMetadata {
        name: "partial-save-test".into(),
        root: root.to_string_lossy().to_string(),
        markers: vec![],
        fero_dir: root.join(".fero").to_string_lossy().to_string(),
        agent_dir: root.join(".agent").to_string_lossy().to_string(),
        state_dir: root
            .join(".fero")
            .join("state")
            .to_string_lossy()
            .to_string(),
        db_path: ":memory:".into(),
        daemon_file: root
            .join(".fero")
            .join("state")
            .join("daemon.json")
            .to_string_lossy()
            .to_string(),
        agent_md_path: root
            .join(".fero")
            .join("AGENT.md")
            .to_string_lossy()
            .to_string(),
    };
    let mut config = WorkspaceConfig::zero_config(meta);
    config.default_profile = PermissionProfile::Dev;

    // Verify partial JSON extraction + append_file continuation + rollback
    let truncated_json =
        r#"{"path":"landing.html","content":"<!doctype html>\n<html>\n<body><h1>Hello"#;
    let p = crate::tools::extract_partial_json_string_field(truncated_json, "path").unwrap();
    let c = crate::tools::extract_partial_json_string_field(truncated_json, "content").unwrap();
    assert_eq!(p, "landing.html");
    assert_eq!(c, "<!doctype html>\n<html>\n<body><h1>Hello");

    let storage = Arc::new(SqliteStore::open(":memory:").await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hook_registry = HookRegistry::default();
    let permission_gate = PermissionGate::new(PermissionProfile::Dev);
    let secret_vault = SecretVault::new();
    let sandbox = UvToolRunner::new(30);
    let llm_router = ProviderRouter::new(&config).unwrap();
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());

    let runtime = AgentRuntime::new(
        config,
        storage,
        bus,
        hook_registry,
        permission_gate,
        secret_vault,
        sandbox,
        llm_router,
        registry,
        blackboard,
    );

    let session_id = Uuid::new_v4();
    let snap_id = runtime
        .snapshot_file_before_mutation(session_id, &p, "pre-partial-write")
        .await
        .unwrap();
    let out1 = crate::tools::write_file(root, &p, &c).unwrap();
    assert!(out1.ok);

    let out2 = runtime
        .execute_builtin_tool(
            session_id,
            "main",
            builtin_tools::APPEND_FILE,
            &serde_json::json!({
                "path": "landing.html",
                "content": " World</h1></body></html>"
            }),
        )
        .await
        .unwrap();
    assert!(out2.ok);
    assert_eq!(
        std::fs::read_to_string(root.join("landing.html")).unwrap(),
        "<!doctype html>\n<html>\n<body><h1>Hello World</h1></body></html>"
    );

    // Rollback removes newly created file cleanly
    runtime
        .rollback_snapshot(session_id, &snap_id)
        .await
        .unwrap();
    assert!(!root.join("landing.html").exists());
}

#[test]
fn swarm_playbook_prompt_enforces_opt_in_routing_off_and_exposes_pool_when_on() {
    let profiles = crate::swarm::profiles::builtin_profiles();
    let pool = vec![
        crate::swarm::model_pool::ModelPoolEntry {
            provider: "anthropic".into(),
            model: "claude-sonnet-4".into(),
            dialect: "anthropic".into(),
            context_window: 200_000,
            supports_tools: true,
            supports_thinking: true,
            cost_tier: fero_protocol::CostTier::High,
            tags: vec!["coding".into(), "frontend".into()],
            configured: true,
            circuit_state: "closed".into(),
            cooldown_remaining_sec: 0,
            last_failure_kind: None,
            last_error: None,
        },
        crate::swarm::model_pool::ModelPoolEntry {
            provider: "openrouter".into(),
            model: "broken-model".into(),
            dialect: "openai_compat".into(),
            context_window: 32_768,
            supports_tools: true,
            supports_thinking: false,
            cost_tier: fero_protocol::CostTier::Mid,
            tags: vec!["general".into()],
            configured: true,
            circuit_state: "open".into(),
            cooldown_remaining_sec: 60,
            last_failure_kind: Some("ratelimit".into()),
            last_error: Some("429".into()),
        },
    ];

    // 1. Default OFF: playbook + roles + DAG/Mailbox rules present, secondary providers ABSENT
    let off_cfg = fero_protocol::SwarmConfig::default();
    let prompt_off = build_swarm_playbook_section(&off_cfg, &profiles, &pool);
    assert!(prompt_off.contains("## Swarm & Multi-Agent Operating Playbook"));
    assert!(prompt_off.contains("`coder`"));
    assert!(prompt_off.contains("`frontend`"));
    assert!(prompt_off.contains("`tester`"));
    assert!(prompt_off.contains("`reviewer`"));
    assert!(prompt_off.contains("depends_on"));
    assert!(prompt_off.contains("share_worktree_of"));
    assert!(prompt_off.contains("send_agent_message"));
    assert!(prompt_off.contains("Multi-provider subagent routing is currently OFF"));
    assert!(!prompt_off.contains("anthropic/claude-sonnet-4"));
    assert!(!prompt_off.contains("broken-model"));

    // 2. Opt-In ON: healthy permitted ModelPool + reassign_subagent recovery present, Open breaker excluded
    let on_cfg = fero_protocol::SwarmConfig {
        multi_provider_routing: true,
        ..Default::default()
    };
    let prompt_on = build_swarm_playbook_section(&on_cfg, &profiles, &pool);
    assert!(prompt_on.contains("Multi-Provider Subagent Routing (Opt-In Enabled)"));
    assert!(prompt_on.contains("anthropic/claude-sonnet-4"));
    assert!(prompt_on.contains("reassign_subagent"));
    assert!(!prompt_on.contains("broken-model"));
}

#[test]
fn rolling_vision_keeps_only_latest_frame_and_clears_older_images() {
    let mk_img = |tag: &str| LlmMessage {
        role: "user".into(),
        content: Some(format!("frame {tag}")),
        tool_calls: vec![],
        tool_call_id: None,
        images: vec![crate::llm::types::LlmImageAttachment {
            mime_type: "image/jpeg".into(),
            base64_data: format!("b64-{tag}"),
        }],
    };
    let mut msgs = vec![mk_img("1"), mk_img("2"), mk_img("3")];
    // Keep 0 existing before pushing a 4th, or keep 1 when inspecting directly:
    prune_rolling_vision_frames(&mut msgs, 1);
    assert!(msgs[0].images.is_empty());
    assert_eq!(
        msgs[0].content.as_deref(),
        Some("[Önceki ekran görüntüsü temizlendi]")
    );
    assert!(msgs[1].images.is_empty());
    assert_eq!(
        msgs[1].content.as_deref(),
        Some("[Önceki ekran görüntüsü temizlendi]")
    );
    assert_eq!(msgs[2].images.len(), 1);
    assert_eq!(msgs[2].images[0].base64_data, "b64-3");
}
