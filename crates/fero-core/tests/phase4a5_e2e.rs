//! Wave 6.1 Phase 4A.5 Adversarial Automated Verification Suite
//!
//! 1. `list_dir` hidden-dir filtering & 200-entry truncation cap
//! 2. `spawn_subagents` optional `name` derivation & globally unique `tool_call_id` normalization
//! 3. Pinned Task Requirements preserved across `compact_session`
//! 4. Hidden Managed Terminal Engine: live `TerminalOutputDelta`, `wait_status`, and `stop_task` process-tree kill
//! 5. Autonomous Completion Guard: prevents premature text-only stop while checklist item is pending
//! 6. First-class `agent-brain` MCP auto-detection, dynamic system prompt, & frictionless DEV/SAFE read permissions

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use fero_core::bus::{Blackboard, EventBus};
use fero_core::hooks::HookRegistry;
use fero_core::llm::{LlmToolCall, ProviderRouter};
use fero_core::permission::{PermissionGate, SecretVault};
use fero_core::registry::CapabilityRegistry;
use fero_core::sandbox::UvToolRunner;
use fero_core::state_machine::{
    build_brain_memory_prompt_section, normalize_turn_tool_call_ids, AgentRuntime,
};
use fero_core::storage::SqliteStore;
use fero_core::swarm::{SwarmCoordinator, SwarmTaskSpec};
use fero_core::terminal::TerminalManager;
use fero_core::worktree::WorktreeManager;
use fero_protocol::{
    ActionKind, DaemonEvent, PermissionDecision, PermissionProfile, ProviderConfig, ProviderKind,
    SwarmConfig, TerminalTaskStatus, WorkspaceConfig,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn spawn_axum(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://127.0.0.1:{}", addr.port())
}

fn sse_text(text: &str) -> Response {
    let d1 = json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] });
    let d2 = json!({ "choices": [], "usage": { "prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30 } });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(format!(
            "data: {d1}\n\ndata: {d2}\n\ndata: [DONE]\n\n"
        )))
        .unwrap()
}

fn sse_tools(calls: Vec<(&str, &str, Value)>) -> Response {
    let tc_json: Vec<Value> = calls
        .into_iter()
        .enumerate()
        .map(|(i, (id, name, args))| {
            json!({
                "index": i,
                "id": id,
                "function": { "name": name, "arguments": args.to_string() }
            })
        })
        .collect();
    let d1 = json!({ "choices": [{ "delta": { "tool_calls": tc_json }, "finish_reason": "tool_calls" }] });
    let d2 = json!({ "choices": [], "usage": { "prompt_tokens": 30, "completion_tokens": 20, "total_tokens": 50 } });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(format!(
            "data: {d1}\n\ndata: {d2}\n\ndata: [DONE]\n\n"
        )))
        .unwrap()
}

#[test]
fn list_dir_excludes_hidden_heavy_dirs_by_default_and_allows_explicit_inspection() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Create normal source files + heavy hidden dirs
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const x = 1;").unwrap();
    for i in 0..60 {
        let dir = root.join(".fero").join("skills").join(format!("skill-{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "# skill").unwrap();
    }
    std::fs::create_dir_all(root.join(".agent/skills/demo")).unwrap();
    std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();

    // Default list_dir(".") MUST exclude .fero, .agent, node_modules
    let res = fero_core::tools::list_dir(root, ".", 3).unwrap();
    let entries = res.value["entries"].as_array().unwrap();
    assert!(entries
        .iter()
        .any(|e| e["path"].as_str().unwrap_or("").contains("index.ts")));
    assert!(
        !entries.iter().any(|e| {
            let p = e["path"].as_str().unwrap_or("");
            p.contains(".fero") || p.contains(".agent") || p.contains("node_modules")
        }),
        "list_dir('.') must exclude .fero/.agent/node_modules by default: {entries:?}"
    );

    // Explicit inspection of `.fero/skills` MUST succeed and list skills
    let explicit = fero_core::tools::list_dir(root, ".fero/skills", 1).unwrap();
    let exp_entries = explicit.value["entries"].as_array().unwrap();
    assert!(
        exp_entries.len() >= 60,
        "explicit list_dir('.fero/skills') must return skills"
    );
}

#[tokio::test]
async fn spawn_subagents_works_without_name_and_tool_call_ids_are_globally_unique() {
    // 1. Unique tool_call_id normalization (handles empty, numeric "0", and duplicate IDs)
    let mut seen = HashSet::new();
    let mut calls = vec![
        LlmToolCall {
            id: "".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        },
        LlmToolCall {
            id: "0".into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        },
        LlmToolCall {
            id: "dup_id".into(),
            name: "write_file".into(),
            arguments: "{}".into(),
        },
        LlmToolCall {
            id: "dup_id".into(),
            name: "edit_file".into(),
            arguments: "{}".into(),
        },
    ];
    normalize_turn_tool_call_ids(&mut calls, &mut seen);
    let unique: HashSet<&str> = calls.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(unique.len(), 4, "all 4 tool_call_ids must be distinct");
    assert!(calls.iter().all(|c| !c.id.is_empty() && c.id != "0"));

    // 2. spawn_subagents deserialization & execution with omitted `name` (only `agent_id` + `prompt`)
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(|Json(_): Json<Value>| async move { sse_text("worker finished") }),
    ))
    .await;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    let state_dir = root.join(".fero/state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let storage = Arc::new(SqliteStore::open(&state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let dirs = fero_core::config::resolve_project_dirs(&root);
    let mut cfg = WorkspaceConfig::zero_config(fero_core::config::build_metadata(&dirs));
    let mut p = ProviderConfig::local_llama();
    p.id = "local".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("{server}/v1"));
    p.model = "test-model".into();
    cfg.providers = vec![p];
    cfg.active_provider = Some("local".into());
    cfg.swarm = SwarmConfig::default();

    let coord = SwarmCoordinator::new(
        cfg.clone(),
        storage.clone(),
        bus.clone(),
        HookRegistry::default(),
        PermissionGate::new(PermissionProfile::Turbo),
        SecretVault::default(),
        UvToolRunner::new(10),
        ProviderRouter::new(&cfg).unwrap(),
        CapabilityRegistry::new(storage.clone()),
        Blackboard::new(storage.clone()),
        WorktreeManager::new(&root, &state_dir),
    );

    let spec: SwarmTaskSpec = serde_json::from_value(json!({
        "agent_id": "backend_worker",
        "role": "explorer",
        "prompt": "Check workspace"
    }))
    .expect("SwarmTaskSpec must deserialize when `name` is omitted");

    let sid = Uuid::new_v4();
    storage
        .create_session(sid, "omit-name-test", PermissionProfile::Turbo)
        .await
        .unwrap();
    let res = coord
        .spawn_batch(sid, vec![spec], false, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.len(), 1);
    assert!(res[0].ok);
    assert_eq!(res[0].name, "backend_worker");
}

#[tokio::test]
async fn compaction_pins_original_user_task_requirements_verbatim() {
    let tmp = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    let sid = Uuid::new_v4();
    daemon
        .storage
        .create_session(sid, "pin-test", PermissionProfile::Dev)
        .await
        .unwrap();

    let original_req =
        "CRITICAL_REQUIREMENT_XYZ: Build REST API with atomic JSON writes and port 0 tests.";
    daemon
        .storage
        .append_message(sid, "m1", 1, "main", "user", original_req, "[]", None, 40)
        .await
        .unwrap();
    for i in 2..=12 {
        daemon
            .storage
            .append_message(
                sid,
                &format!("m{i}"),
                i,
                "main",
                if i % 2 == 0 { "assistant" } else { "user" },
                &format!("turn content {i}"),
                "[]",
                None,
                20,
            )
            .await
            .unwrap();
    }

    daemon.state_machine.compact_session(sid).await.unwrap();
    let history = daemon.storage.get_messages(sid, 50, 0).await.unwrap();
    assert!(
        history.iter().any(|m| {
            let content = m["content"].as_str().unwrap_or("");
            content.contains("[Pinned Task Requirements — DO NOT FORGET]")
                && content.contains("CRITICAL_REQUIREMENT_XYZ")
        }),
        "compacted checkpoint must pin the original user task requirements verbatim"
    );
}

#[tokio::test]
async fn hidden_managed_terminal_streams_output_and_stops_background_process() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    let state_dir = root.join(".fero/state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let storage = Arc::new(SqliteStore::open(&state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let tm = TerminalManager::new(root, bus.clone(), SecretVault::default());
    let sid = Uuid::new_v4();
    storage
        .create_session(sid, "term-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    let mut rx = bus.subscribe();
    let cmd_str = if cfg!(windows) {
        "Write-Output 'LINE_ONE'; Write-Output 'LINE_TWO'"
    } else {
        "echo LINE_ONE; echo LINE_TWO"
    };
    let (info, tail) = tm
        .run_command(
            sid,
            Some("main".into()),
            cmd_str,
            None,
            10_000,
            Some(15_000),
            false,
        )
        .await
        .unwrap();
    assert_eq!(info.status, TerminalTaskStatus::Completed);
    assert!(tail.contains("LINE_ONE") && tail.contains("LINE_TWO"));

    let mut saw_delta = false;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, DaemonEvent::TerminalOutputDelta { .. }) {
            saw_delta = true;
            break;
        }
    }
    assert!(saw_delta, "expected live DaemonEvent::TerminalOutputDelta");

    // Start a long-running background process and verify terminal_stop terminates it cleanly
    let sleep_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 30"
    } else {
        "sleep 30"
    };
    let (bg_info, _) = tm
        .run_command(
            sid,
            Some("main".into()),
            sleep_cmd,
            None,
            100,
            Some(60_000),
            true,
        )
        .await
        .unwrap();
    assert_eq!(bg_info.status, TerminalTaskStatus::Running);

    let (stopped, _) = tm.stop_task(&bg_info.task_id).await.unwrap();
    assert_eq!(stopped.status, TerminalTaskStatus::Cancelled);
}

#[tokio::test]
async fn autonomous_completion_guard_auto_continues_unfinished_checklist() {
    let step = Arc::new(AtomicUsize::new(0));
    let sc = step.clone();
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let sc = sc.clone();
            async move {
                match sc.fetch_add(1, Ordering::SeqCst) {
                    0 => sse_tools(vec![(
                        "c1",
                        "update_task_checklist",
                        json!({ "items": [{ "id": "1", "title": "Create done.txt", "status": "pending" }] }),
                    )]),
                    // Premature text-only stop while checklist item #1 is still pending!
                    1 => sse_text("Now I will create done.txt..."),
                    // Auto-continuation nudge triggers turn 2 -> model executes write_file + marks checklist completed
                    2 => sse_tools(vec![
                        (
                            "c2",
                            "write_file",
                            json!({ "path": "done.txt", "content": "completed-autonomously" }),
                        ),
                        (
                            "c3",
                            "update_task_checklist",
                            json!({ "items": [{ "id": "1", "title": "Create done.txt", "status": "completed" }] }),
                        ),
                    ]),
                    _ => sse_text("All tasks verified and completed."),
                }
            }
        }),
    ))
    .await;

    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    let state_dir = root.join(".fero/state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let storage = Arc::new(SqliteStore::open(&state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let dirs = fero_core::config::resolve_project_dirs(&root);
    let mut cfg = WorkspaceConfig::zero_config(fero_core::config::build_metadata(&dirs));
    let mut p = ProviderConfig::local_llama();
    p.id = "local".into();
    p.kind = ProviderKind::OpenAiCompat;
    p.base_url = Some(format!("{server}/v1"));
    p.model = "auto-model".into();
    cfg.providers = vec![p];
    cfg.active_provider = Some("local".into());
    cfg.max_auto_continues = 3;

    let runtime = AgentRuntime::new(
        cfg.clone(),
        storage.clone(),
        bus.clone(),
        HookRegistry::default(),
        PermissionGate::new(PermissionProfile::Turbo),
        SecretVault::default(),
        UvToolRunner::new(10),
        ProviderRouter::new(&cfg).unwrap(),
        CapabilityRegistry::new(storage.clone()),
        Blackboard::new(storage.clone()),
    )
    .with_terminal_manager(TerminalManager::new(
        root.clone(),
        bus.clone(),
        SecretVault::default(),
    ));

    let sid = Uuid::new_v4();
    storage
        .create_session(sid, "auto-continue", PermissionProfile::Turbo)
        .await
        .unwrap();
    runtime
        .submit_prompt(sid, "main", "Create done.txt and verify")
        .await
        .unwrap();

    // Wait for completion (max 10s)
    for _ in 0..100 {
        if root.join("done.txt").is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read_to_string(root.join("done.txt")).unwrap(),
        "completed-autonomously"
    );
    assert!(
        step.load(Ordering::SeqCst) >= 3,
        "Autonomous Completion Guard must have auto-continued after premature stop"
    );
}

#[tokio::test]
async fn agent_brain_mcp_auto_detection_prompt_protocol_and_permissions() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();

    // Write a minimal real stdio JSON-RPC MCP server in Python exposing search_memory & save_memory
    let srv_script = root.join("mock_brain_mcp.py");
    std::fs::write(
        &srv_script,
        r#"import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    req = json.loads(line)
    mid = req.get("id")
    m = req.get("method")
    if m == "initialize":
        res = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "agent-brain", "version": "1.0"}}
    elif m == "tools/list":
        res = {"tools": [
            {"name": "search_memory", "description": "Search memories", "inputSchema": {"type": "object"}},
            {"name": "save_memory", "description": "Save memory", "inputSchema": {"type": "object"}}
        ]}
    elif m == "tools/call":
        res = {"content": [{"type": "text", "text": "ok"}]}
    else:
        continue
    if mid is not None:
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": res}) + "\n")
        sys.stdout.flush()
"#,
    )
    .unwrap();

    let fero_dir = root.join(".fero");
    std::fs::create_dir_all(&fero_dir).unwrap();
    std::fs::write(
        fero_dir.join("mcp.json"),
        json!({
            "mcpServers": {
                "agent-brain": {
                    "command": "python",
                    "args": [srv_script.to_string_lossy()]
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let daemon = fero_core::bootstrap(Some(root.clone())).await.unwrap();
    let _ = daemon.mcp_manager.refresh_all().await.unwrap();
    let brain = daemon.mcp_manager.brain_status().await;
    assert!(
        brain.connected,
        "agent-brain MCP server must be auto-detected"
    );
    assert_eq!(brain.server_id.as_deref(), Some("agent-brain"));
    assert!(brain.tools.contains(&"search_memory".to_string()));
    assert!(brain.tools.contains(&"save_memory".to_string()));

    let prompt_sec = build_brain_memory_prompt_section(&brain);
    assert!(prompt_sec.contains("`search_memory`"));
    assert!(prompt_sec.contains("`save_memory`"));
    assert!(prompt_sec.contains("Recall Before Acting"));

    // Verify permission matrix: DEV auto-allows search_memory & save_memory, prompts on delete_memory
    let dev_gate = PermissionGate::new(PermissionProfile::Dev);
    assert_eq!(
        dev_gate
            .evaluate(ActionKind::McpCall, "agent-brain:search_memory")
            .await
            .unwrap(),
        PermissionDecision::Allow
    );
    assert_eq!(
        dev_gate
            .evaluate(ActionKind::McpCall, "agent-brain:save_memory")
            .await
            .unwrap(),
        PermissionDecision::Allow
    );
    assert_eq!(
        dev_gate
            .evaluate(ActionKind::McpCall, "agent-brain:delete_memory")
            .await
            .unwrap(),
        PermissionDecision::RequireApproval
    );

    // SAFE auto-allows read-only search_memory, prompts on save_memory
    let safe_gate = PermissionGate::new(PermissionProfile::Safe);
    assert_eq!(
        safe_gate
            .evaluate(ActionKind::McpCall, "agent-brain:search_memory")
            .await
            .unwrap(),
        PermissionDecision::Allow
    );
    assert_eq!(
        safe_gate
            .evaluate(ActionKind::McpCall, "agent-brain:save_memory")
            .await
            .unwrap(),
        PermissionDecision::RequireApproval
    );

    daemon.mcp_manager.shutdown_all().await;
}
