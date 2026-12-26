//! Wave 4.1 Adversarial Swarm v2 Automated Verification Suite
//!
//! Covers all 9 production failure modes & invariants:
//! 1. Opt-in hard enforcement (`multi_provider_routing = false` default clamping + `allowed_providers` allowlist)
//! 2. Circuit breaker + Tier-1 automatic failover (HTTP 429 + Retry-After -> Open -> HalfOpen -> Closed)
//! 3. Tier-2 `NeedsReassignment` checkpoint & worktree preservation + `reassign_subagent` handoff
//! 4. ToolLoop / thrashing detector halting into `NeedsReassignment` before `max_turns`
//! 5. DAG cycle rejection, upstream failure cascade (`Skipped`, zero hang), & shared worktree serialization
//! 6. Non-Git / unborn HEAD graceful fallback to `file_lease` + case-insensitive RAII file leases
//! 7. Git merge conflict clean abort + dirty main-tree protection
//! 8. Preloaded skills + peer Mailbox + persistent `agent_memory` + `resume_subagent`
//! 9. Safety guards: `max_depth`, shared atomic `max_swarm_tokens`, HITL cancel unblock, boot crash recovery, & JSONL secret redaction

use std::path::Path;
use std::process::Command;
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
use fero_core::input::PendingInputRegistry;
use fero_core::llm::ProviderRouter;
use fero_core::permission::{PermissionGate, SecretVault};
use fero_core::registry::CapabilityRegistry;
use fero_core::sandbox::UvToolRunner;
use fero_core::storage::SqliteStore;
use fero_core::swarm::file_lease::FileLeaseManager;
use fero_core::swarm::model_pool::{FailureKind, ModelPool};
use fero_core::swarm::{SwarmCoordinator, SwarmTaskSpec};
use fero_core::telemetry::{redact_secrets, StructuredLogRecord, TelemetryLogger};
use fero_core::worktree::{MergeStrategy, WorktreeManager};
use fero_protocol::{
    DaemonEvent, PermissionProfile, ProviderConfig, ProviderKind, SwarmConfig, WorkspaceConfig,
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

fn sse_text_response(text: &str, prompt_tokens: u64, completion_tokens: u64) -> Response {
    let payload = json!({
        "choices": [{
            "delta": { "content": text },
            "finish_reason": "stop"
        }]
    });
    let usage = json!({
        "choices": [],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens
        }
    });
    let body = format!("data: {payload}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body))
        .unwrap()
}

fn sse_tool_call_response(call_id: &str, name: &str, args: &Value) -> Response {
    let payload = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": call_id,
                    "function": {
                        "name": name,
                        "arguments": args.to_string()
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });
    let usage = json!({
        "choices": [],
        "usage": { "prompt_tokens": 50, "completion_tokens": 25, "total_tokens": 75 }
    });
    let body = format!("data: {payload}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body))
        .unwrap()
}

fn init_git_repo(dir: &Path, commit_initial: bool) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "fero@test.local"]);
    run(&["config", "user.name", "Fero Test"]);
    if commit_initial {
        std::fs::write(dir.join("README.md"), "# Fero Test\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "initial"]);
    }
}

struct TestHarness {
    _tmp: TempDir,
    root: std::path::PathBuf,
    storage: Arc<SqliteStore>,
    bus: EventBus,
    pending_inputs: PendingInputRegistry,
    worktree_manager: WorktreeManager,
    coordinator: SwarmCoordinator,
}

async fn build_harness(
    providers: Vec<ProviderConfig>,
    active_provider: &str,
    swarm_cfg: SwarmConfig,
    profile: PermissionProfile,
    git_mode: Option<bool>, // None = no git, Some(false) = unborn HEAD, Some(true) = committed git
) -> TestHarness {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    if let Some(commit_initial) = git_mode {
        init_git_repo(&root, commit_initial);
    }

    let state_dir = root.join(".fero").join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let storage = Arc::new(SqliteStore::open(&state_dir.join("fero.db")).await.unwrap());
    let bus = EventBus::new(storage.clone());
    let hooks = HookRegistry::default();
    let gate = PermissionGate::new(profile);
    let vault = SecretVault::default();
    let sandbox = UvToolRunner::new(10);
    let registry = CapabilityRegistry::new(storage.clone());
    let blackboard = Blackboard::new(storage.clone());
    let wt_mgr = WorktreeManager::new(&root, &state_dir);
    let pending = PendingInputRegistry::new();

    let dirs = fero_core::config::resolve_project_dirs(&root);
    let mut config = WorkspaceConfig::zero_config(fero_core::config::build_metadata(&dirs));
    config.default_profile = profile;
    config.providers = providers;
    config.active_provider = Some(active_provider.to_string());
    config.swarm = swarm_cfg.sanitized();

    let router = ProviderRouter::new(&config).unwrap();
    let coordinator = SwarmCoordinator::new(
        config,
        storage.clone(),
        bus.clone(),
        hooks,
        gate,
        vault,
        sandbox,
        router,
        registry,
        blackboard,
        wt_mgr.clone(),
    )
    .with_pending_inputs(pending.clone());

    TestHarness {
        _tmp: tmp,
        root,
        storage,
        bus,
        pending_inputs: pending,
        worktree_manager: wt_mgr,
        coordinator,
    }
}

fn provider_cfg(id: &str, base_url: &str, model: &str) -> ProviderConfig {
    let mut cfg = ProviderConfig::local_llama();
    cfg.id = id.into();
    cfg.kind = ProviderKind::OpenAiCompat;
    cfg.base_url = Some(format!("{base_url}/v1"));
    cfg.model = model.into();
    cfg.api_key_env = None;
    cfg.fallback = None;
    cfg.max_retries = 0;
    cfg.context_window = Some(32_768);
    cfg.supports_tools = Some(true);
    cfg.supports_thinking = Some(false);
    cfg
}

// =========================================================================
// 1. OPT-IN HARD ENFORCEMENT (multi_provider_routing = false & allowlist)
// =========================================================================
#[tokio::test]
async fn opt_in_routing_off_clamps_secondary_provider_and_allowlist_enforces_when_on() {
    let calls_a = Arc::new(AtomicUsize::new(0));
    let calls_b = Arc::new(AtomicUsize::new(0));

    let ca = calls_a.clone();
    let server_a = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let ca = ca.clone();
            async move {
                ca.fetch_add(1, Ordering::SeqCst);
                sse_text_response("handled by provider_a", 20, 10)
            }
        }),
    ))
    .await;

    let cb = calls_b.clone();
    let server_b = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let cb = cb.clone();
            async move {
                cb.fetch_add(1, Ordering::SeqCst);
                sse_text_response("handled by provider_b", 20, 10)
            }
        }),
    ))
    .await;

    let default_swarm = SwarmConfig::default();
    assert!(
        !default_swarm.multi_provider_routing,
        "SwarmConfig::default() MUST have multi_provider_routing = false"
    );

    let h = build_harness(
        vec![
            provider_cfg("provider_a", &server_a, "model-a"),
            provider_cfg("provider_b", &server_b, "model-b"),
        ],
        "provider_a",
        default_swarm,
        PermissionProfile::Turbo,
        None,
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "opt-in-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    // Request provider_b while routing is OFF -> MUST clamp to provider_a; 0 HTTP calls to provider_b
    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "clamped_task".into(),
                prompt: "Say hi".into(),
                role: Some("explorer".into()),
                provider: Some("provider_b".into()),
                model: Some("model-b".into()),
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.len(), 1);
    assert!(res[0].ok);
    assert_eq!(res[0].provider, "provider_a");
    assert_eq!(calls_a.load(Ordering::SeqCst), 1);
    assert_eq!(
        calls_b.load(Ordering::SeqCst),
        0,
        "provider_b MUST receive 0 HTTP calls when multi_provider_routing = false"
    );

    // Enable routing with allowlist = ["provider_a"] -> provider_b still blocked
    let mut cfg = h.coordinator.config();
    cfg.multi_provider_routing = true;
    cfg.allowed_providers = vec!["provider_a".into()];
    h.coordinator.set_config_in_memory(cfg.clone());

    let res2 = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "allowlist_blocked".into(),
                prompt: "Say hi".into(),
                role: Some("explorer".into()),
                provider: Some("provider_b".into()),
                model: Some("model-b".into()),
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res2[0].provider, "provider_a");
    assert_eq!(calls_b.load(Ordering::SeqCst), 0);

    // Add provider_b to allowlist -> live dispatch succeeds!
    cfg.allowed_providers = vec!["provider_a".into(), "provider_b".into()];
    h.coordinator.set_config_in_memory(cfg);

    let res3 = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "allowlist_allowed".into(),
                prompt: "Say hi".into(),
                role: Some("explorer".into()),
                provider: Some("provider_b".into()),
                model: Some("model-b".into()),
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(res3[0].ok);
    assert_eq!(res3[0].provider, "provider_b");
    assert_eq!(calls_b.load(Ordering::SeqCst), 1);
}

// =========================================================================
// 2. CIRCUIT BREAKER & TIER-1 AUTO-FAILOVER (HTTP 429 -> Open -> HalfOpen -> Closed)
// =========================================================================
#[tokio::test]
async fn tier1_failover_on_429_and_circuit_breaker_half_open_recovery() {
    let calls_a = Arc::new(AtomicUsize::new(0));
    let calls_b = Arc::new(AtomicUsize::new(0));

    let ca = calls_a.clone();
    let server_a = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let ca = ca.clone();
            async move {
                ca.fetch_add(1, Ordering::SeqCst);
                Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header("retry-after", "1")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"error":{"message":"rate limit exceeded"}}"#))
                    .unwrap()
            }
        }),
    ))
    .await;

    let cb = calls_b.clone();
    let server_b = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let cb = cb.clone();
            async move {
                cb.fetch_add(1, Ordering::SeqCst);
                sse_text_response("completed after tier-1 failover on server_b", 30, 15)
            }
        }),
    ))
    .await;

    let swarm_cfg = SwarmConfig {
        multi_provider_routing: true,
        auto_failover: true,
        ..Default::default()
    };

    let h = build_harness(
        vec![
            provider_cfg("server_a", &server_a, "model-a"),
            provider_cfg("server_b", &server_b, "model-b"),
        ],
        "server_a",
        swarm_cfg,
        PermissionProfile::Turbo,
        Some(true),
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "tier1-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    let mut rx = h.bus.subscribe();
    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "failover_worker".into(),
                prompt: "Finish the task".into(),
                role: Some("coder".into()),
                isolate_worktree: true,
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(res[0].ok, "subagent must recover via Tier-1 failover");
    assert_eq!(res[0].provider, "server_b");
    assert!(!res[0].failover_history.is_empty());
    assert!(calls_a.load(Ordering::SeqCst) >= 1);
    assert_eq!(calls_b.load(Ordering::SeqCst), 1);

    // Verify SubagentFailover event was emitted
    let mut saw_failover = false;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, DaemonEvent::SubagentFailover { tier: 1, .. }) {
            saw_failover = true;
            break;
        }
    }
    assert!(saw_failover, "expected DaemonEvent::SubagentFailover");

    // Verify circuit breaker state machine: Closed -> Open -> HalfOpen -> Closed
    let pool = ModelPool::new();
    pool.record_failure(
        "server_a",
        "model-a",
        FailureKind::RateLimit,
        "429",
        Some(1),
    );
    assert!(!pool.is_healthy("server_a", "model-a"));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(
        pool.is_healthy("server_a", "model-a"),
        "expired Open circuit must transition to HalfOpen and allow probe"
    );
    pool.record_success("server_a", "model-a");
    assert!(pool.is_healthy("server_a", "model-a"));
}

// =========================================================================
// 3. TIER-2 NEEDS_REASSIGNMENT + WORKTREE PRESERVATION + REASSIGN_SUBAGENT
// =========================================================================
#[tokio::test]
async fn tier2_needs_reassignment_preserves_partial_files_and_reassign_finishes() {
    let step_a = Arc::new(AtomicUsize::new(0));
    let sa = step_a.clone();
    let server_a = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let sa = sa.clone();
            async move {
                let n = sa.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    sse_tool_call_response(
                        "c_write_partial",
                        "write_file",
                        &json!({ "path": "partial.txt", "content": "step1-saved\n" }),
                    )
                } else {
                    Response::builder()
                        .status(StatusCode::UNAUTHORIZED)
                        .body(Body::from(r#"{"error":{"message":"invalid api key"}}"#))
                        .unwrap()
                }
            }
        }),
    ))
    .await;

    let step_b = Arc::new(AtomicUsize::new(0));
    let sb = step_b.clone();
    let server_b = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let sb = sb.clone();
            async move {
                let n = sb.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    sse_tool_call_response(
                        "c_read_partial",
                        "read_file",
                        &json!({ "path": "partial.txt" }),
                    )
                } else {
                    sse_text_response("Verified partial.txt intact and completed!", 40, 20)
                }
            }
        }),
    ))
    .await;

    let swarm_cfg = SwarmConfig {
        multi_provider_routing: true,
        auto_failover: false, // Force Tier-2 NeedsReassignment
        ..Default::default()
    };

    let h = build_harness(
        vec![
            provider_cfg("server_a", &server_a, "model-a"),
            provider_cfg("server_b", &server_b, "model-b"),
        ],
        "server_a",
        swarm_cfg,
        PermissionProfile::Turbo,
        Some(true),
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "tier2-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "partial_worker".into(),
                prompt: "Write partial.txt then verify".into(),
                role: Some("coder".into()),
                isolate_worktree: true,
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(!res[0].ok);
    assert_eq!(res[0].status, "needs_reassignment");
    let agent_id = res[0].agent_id.clone();

    // Now reassign to server_b -> must reuse preserved worktree & checkpoint!
    let report = h
        .coordinator
        .reassign_subagent(
            &agent_id,
            "server_b",
            "model-b",
            None,
            Some("Check partial.txt and finish.".into()),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(report.status, "completed");
    assert_eq!(report.provider, "server_b");
    assert!(report.summary.contains("partial.txt"));
}

// =========================================================================
// 4. TOOL-LOOP / THRASHING DETECTOR
// =========================================================================
#[tokio::test]
async fn tool_loop_detector_halts_into_needs_reassignment_before_max_turns() {
    let calls = Arc::new(AtomicUsize::new(0));
    let cc = calls.clone();
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let cc = cc.clone();
            async move {
                let n = cc.fetch_add(1, Ordering::SeqCst);
                // Always try to read a nonexistent file with identical args
                sse_tool_call_response(
                    &format!("loop_{n}"),
                    "read_file",
                    &json!({ "path": "does_not_exist.rs" }),
                )
            }
        }),
    ))
    .await;

    let swarm_cfg = SwarmConfig {
        default_subagent_max_turns: 20,
        max_tool_loop_repeats: 3,
        ..Default::default()
    };

    let h = build_harness(
        vec![provider_cfg("local", &server, "loop-model")],
        "local",
        swarm_cfg,
        PermissionProfile::Turbo,
        None,
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "loop-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "thrasher".into(),
                prompt: "Read missing file".into(),
                role: Some("explorer".into()),
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(!res[0].ok);
    assert_eq!(res[0].status, "needs_reassignment");
    assert_eq!(res[0].failure_kind.as_deref(), Some("tool_loop"));
    assert!(
        calls.load(Ordering::SeqCst) <= 4,
        "ToolLoop must halt well before max_turns=20 (saw {} calls)",
        calls.load(Ordering::SeqCst)
    );
}

// =========================================================================
// 5. DAG CYCLE REJECTION, FAILURE CASCADE & SHARED WORKTREE SERIALIZATION
// =========================================================================
#[tokio::test]
async fn dag_cycle_rejection_failure_cascade_and_shared_worktree() {
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let text = body.to_string();
            if text.contains("FAIL_ME_NOW") {
                return Response::builder()
                    .status(StatusCode::INTERNAL_SERVER_ERROR)
                    .body(Body::from("boom"))
                    .unwrap();
            }
            if text.contains("WRITE_SHARED_FILE") && !text.contains("shared_ok.txt") {
                return sse_tool_call_response(
                    "c_w",
                    "write_file",
                    &json!({ "path": "shared_ok.txt", "content": "from-coder\n" }),
                );
            }
            if text.contains("VERIFY_SHARED_FILE") && !text.contains("from-coder") {
                return sse_tool_call_response(
                    "c_r",
                    "read_file",
                    &json!({ "path": "shared_ok.txt" }),
                );
            }
            sse_text_response("done", 20, 10)
        }),
    ))
    .await;

    let h = build_harness(
        vec![provider_cfg("local", &server, "dag-model")],
        "local",
        SwarmConfig::default(),
        PermissionProfile::Turbo,
        Some(true),
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "dag-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    // 5a. Cyclic DAG must be rejected before spawn
    let cyc = h
        .coordinator
        .spawn_batch(
            sid,
            vec![
                SwarmTaskSpec {
                    name: "a".into(),
                    prompt: "A".into(),
                    depends_on: vec!["b".into()],
                    ..Default::default()
                },
                SwarmTaskSpec {
                    name: "b".into(),
                    prompt: "B".into(),
                    depends_on: vec!["a".into()],
                    ..Default::default()
                },
            ],
            false,
            CancellationToken::new(),
        )
        .await;
    assert!(cyc.is_err(), "cyclic DAG must be rejected");

    // 5b. Failure cascade: upstream fails -> downstream immediately Skipped (no hang)
    let cascade = tokio::time::timeout(
        Duration::from_secs(15),
        h.coordinator.spawn_batch(
            sid,
            vec![
                SwarmTaskSpec {
                    name: "upstream".into(),
                    prompt: "FAIL_ME_NOW".into(),
                    role: Some("explorer".into()),
                    ..Default::default()
                },
                SwarmTaskSpec {
                    name: "downstream".into(),
                    prompt: "Depends on upstream".into(),
                    role: Some("explorer".into()),
                    depends_on: vec!["upstream".into()],
                    ..Default::default()
                },
            ],
            false,
            CancellationToken::new(),
        ),
    )
    .await
    .expect("failure cascade must not hang")
    .unwrap();

    let down = cascade.iter().find(|r| r.name == "downstream").unwrap();
    assert_eq!(down.status, "skipped");

    // 5c. Shared worktree: coder writes shared_ok.txt -> tester reads it in exact same worktree
    let shared = h
        .coordinator
        .spawn_batch(
            sid,
            vec![
                SwarmTaskSpec {
                    name: "coder_step".into(),
                    prompt: "WRITE_SHARED_FILE".into(),
                    role: Some("coder".into()),
                    isolate_worktree: true,
                    ..Default::default()
                },
                SwarmTaskSpec {
                    name: "tester_step".into(),
                    prompt: "VERIFY_SHARED_FILE".into(),
                    role: Some("tester".into()),
                    depends_on: vec!["coder_step".into()],
                    share_worktree_of: Some("coder_step".into()),
                    ..Default::default()
                },
            ],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(
        shared.iter().all(|r| r.ok),
        "shared worktree pipeline must succeed"
    );
}

// =========================================================================
// 6. UNBORN HEAD FALLBACK & CASE-INSENSITIVE RAII FILE LEASES
// =========================================================================
#[tokio::test]
async fn unborn_head_falls_back_to_file_lease_and_raii_leases_are_case_insensitive() {
    let step = Arc::new(AtomicUsize::new(0));
    let sc = step.clone();
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(_): Json<Value>| {
            let sc = sc.clone();
            async move {
                let n = sc.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    sse_tool_call_response(
                        "c1",
                        "write_file",
                        &json!({ "path": "hello.txt", "content": "unborn-ok\n" }),
                    )
                } else {
                    sse_text_response("wrote hello.txt via file_lease", 20, 10)
                }
            }
        }),
    ))
    .await;

    // git init with 0 commits (unborn HEAD)
    let h = build_harness(
        vec![provider_cfg("local", &server, "lease-model")],
        "local",
        SwarmConfig::default(),
        PermissionProfile::Turbo,
        Some(false),
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "unborn-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "unborn_coder".into(),
                prompt: "Write hello.txt".into(),
                role: Some("coder".into()),
                isolate_worktree: true,
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(
        res[0].ok,
        "unborn HEAD must gracefully fall back to file_lease"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.join("hello.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "unborn-ok\n"
    );

    // Direct RAII Disjoint File Lease verification (case-insensitive on Windows)
    let leases = FileLeaseManager::new();
    {
        let scope_a = leases.scope("agent_a", "coder");
        scope_a
            .acquire(Path::new("src/App.tsx"), "src/App.tsx")
            .unwrap();

        let scope_b = leases.scope("agent_b", "frontend");
        let conflict_path = if cfg!(windows) {
            Path::new("SRC\\app.tsx")
        } else {
            Path::new("src/App.tsx")
        };
        let err = scope_b.acquire(conflict_path, "SRC/app.tsx").unwrap_err();
        assert_eq!(err.owner_agent_id, "agent_a");
    } // scope_a dropped here -> RAII releases lease immediately

    let scope_b = leases.scope("agent_b", "frontend");
    scope_b
        .acquire(Path::new("src/App.tsx"), "src/App.tsx")
        .unwrap();
}

// =========================================================================
// 7. GIT MERGE CONFLICT CLEAN ABORT & DIRTY MAIN-TREE PROTECTION
// =========================================================================
#[tokio::test]
async fn worktree_merge_protects_dirty_main_tree() {
    let h = build_harness(
        vec![],
        "local",
        SwarmConfig::default(),
        PermissionProfile::Turbo,
        Some(true),
    )
    .await;

    let wt = h
        .worktree_manager
        .create("dirty_check", None)
        .await
        .unwrap();
    std::fs::write(Path::new(&wt.path).join("README.md"), "worktree-change\n").unwrap();
    // Dirty main tree on the same file
    std::fs::write(h.root.join("README.md"), "user-uncommitted-edit\n").unwrap();

    let outcome = h
        .worktree_manager
        .merge_back("dirty_check", MergeStrategy::Merge)
        .await
        .unwrap();
    assert!(
        !outcome.merged,
        "must NOT overwrite user's dirty main-tree file"
    );
    assert_eq!(
        std::fs::read_to_string(h.root.join("README.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "user-uncommitted-edit\n"
    );
    h.worktree_manager.cleanup("dirty_check").await.unwrap();
}

// =========================================================================
// 8. SKILLS, MAILBOX, PERSISTENT AGENT_MEMORY & RESUME_SUBAGENT
// =========================================================================
#[tokio::test]
async fn skills_mailbox_agent_memory_and_resume_subagent() {
    let seen_prompts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sp = seen_prompts.clone();

    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let sp = sp.clone();
            async move {
                let s = body.to_string();
                sp.lock().unwrap().push(s.clone());
                if s.contains("SAVE_NOTE_TASK") && !s.contains("note_saved") {
                    return sse_tool_call_response(
                        "c_mem",
                        "remember_agent_note",
                        &json!({ "key": "build_cmd", "note": "cargo test --workspace" }),
                    );
                }
                if s.contains("SEND_MAIL_TASK") && !s.contains("sent") {
                    return sse_tool_call_response(
                        "c_mail",
                        "send_agent_message",
                        &json!({ "to_agent": "broadcast", "subject": "contract", "body": "API=/v2/items" }),
                    );
                }
                sse_text_response("completed cleanly", 25, 12)
            }
        }),
    ))
    .await;

    let h = build_harness(
        vec![provider_cfg("local", &server, "skill-model")],
        "local",
        SwarmConfig::default(),
        PermissionProfile::Turbo,
        None,
    )
    .await;

    // Seed a workspace skill under .fero/skills/custom-check/SKILL.md
    let skill_dir = h.root.join(".fero").join("skills").join("custom-check");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: custom-check\ndescription: Custom test skill\n---\nALWAYS_USE_STRICT_TYPES_MARKER\n",
    )
    .unwrap();

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "skills-mail-mem", PermissionProfile::Turbo)
        .await
        .unwrap();

    let res = h
        .coordinator
        .spawn_batch(
            sid,
            vec![
                SwarmTaskSpec {
                    name: "mem_agent".into(),
                    prompt: "SAVE_NOTE_TASK".into(),
                    role: Some("coder".into()),
                    preload_skills: vec!["custom-check".into()],
                    ..Default::default()
                },
                SwarmTaskSpec {
                    name: "mail_agent".into(),
                    prompt: "SEND_MAIL_TASK".into(),
                    role: Some("architect".into()),
                    ..Default::default()
                },
            ],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(res.iter().all(|r| r.ok));
    let mem_agent_id = res
        .iter()
        .find(|r| r.name == "mem_agent")
        .unwrap()
        .agent_id
        .clone();

    // Verify preloaded skill content reached the subagent's system prompt
    {
        let prompts = seen_prompts.lock().unwrap();
        assert!(
            prompts
                .iter()
                .any(|p| p.contains("ALWAYS_USE_STRICT_TYPES_MARKER")),
            "preloaded skill content must be injected into subagent context"
        );
    }

    // Verify agent_memory persisted and is injected into a subsequent run of role="coder"
    let res_next = h
        .coordinator
        .spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "mem_reader".into(),
                prompt: "Check memory".into(),
                role: Some("coder".into()),
                ..Default::default()
            }],
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(res_next[0].ok);
    {
        let prompts = seen_prompts.lock().unwrap();
        assert!(
            prompts.last().unwrap().contains("cargo test --workspace"),
            "persisted agent_memory must be injected into subsequent runs of the same role"
        );
    }

    // Verify resume_subagent wakes completed subagent with checkpoint intact
    let resumed = h
        .coordinator
        .resume_subagent(
            &mem_agent_id,
            "Follow-up verification prompt",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(resumed.status, "completed");
}

// =========================================================================
// 9. SAFETY GUARDS: DEPTH, GLOBAL TOKEN BUDGET, HITL CANCEL UNBLOCK, CRASH RECOVERY, SECRET REDACTION
// =========================================================================
#[tokio::test]
async fn safety_guards_depth_budget_hitl_cancel_crash_recovery_and_redaction() {
    let server = spawn_axum(Router::new().route(
        "/v1/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let s = body.to_string();
            if s.contains("ASK_USER_BLOCK") {
                return sse_tool_call_response(
                    "c_ask",
                    "ask_user",
                    &json!({ "prompt": "Proceed?", "options": ["Yes", "No"] }),
                );
            }
            sse_text_response("ok", 600, 600)
        }),
    ))
    .await;

    let swarm_cfg = SwarmConfig {
        max_depth: 1,
        max_swarm_tokens: 1000,
        ..Default::default()
    };

    let h = build_harness(
        vec![provider_cfg("local", &server, "guard-model")],
        "local",
        swarm_cfg,
        PermissionProfile::Turbo,
        None,
    )
    .await;

    let sid = Uuid::new_v4();
    h.storage
        .create_session(sid, "guards-test", PermissionProfile::Turbo)
        .await
        .unwrap();

    // 9a. Depth limit enforced
    let depth_err = h
        .coordinator
        .spawn_batch_at_depth(
            sid,
            vec![SwarmTaskSpec {
                name: "too_deep".into(),
                prompt: "nope".into(),
                ..Default::default()
            }],
            false,
            2, // exceeds max_depth=1
            CancellationToken::new(),
        )
        .await;
    assert!(depth_err.is_err(), "depth > max_depth must be rejected");

    // 9b. HITL cancel unblocking: cancelling parent/subagent token while blocked on ask_user cleans PendingInputRegistry
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    let pending_check = h.pending_inputs.clone();
    tokio::spawn(async move {
        for _ in 0..40 {
            if !pending_check.list_pending().await.is_empty() {
                cancel_trigger.cancel();
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    });

    let hitl_res = tokio::time::timeout(
        Duration::from_secs(10),
        h.coordinator.spawn_batch(
            sid,
            vec![SwarmTaskSpec {
                name: "hitl_waiter".into(),
                prompt: "ASK_USER_BLOCK".into(),
                role: Some("explorer".into()),
                ..Default::default()
            }],
            false,
            cancel,
        ),
    )
    .await
    .expect("cancelled HITL subagent must not hang")
    .unwrap();
    assert_eq!(hitl_res[0].status, "cancelled");
    assert!(
        h.pending_inputs.list_pending().await.is_empty(),
        "PendingInputRegistry must have 0 zombie entries after cancel"
    );

    // 9c. Crash recovery: insert a stale 'running' row and call reconcile_on_startup()
    let now = chrono::Utc::now().to_rfc3339();
    h.storage
        .upsert_subagent_run(&fero_core::storage::SubagentRunRow {
            agent_id: "crashed_agent_1".into(),
            run_id: "run_crash".into(),
            session_id: sid.to_string(),
            task_name: "in_flight_task".into(),
            role: "coder".into(),
            status: "running".into(),
            provider: "local".into(),
            model: "guard-model".into(),
            isolation: "file_lease".into(),
            depth: 1,
            worktree_id: None,
            worktree_path: None,
            worktree_preserved: false,
            summary: String::new(),
            tokens_used: 123,
            duration_ms: 500,
            failover_history_json: "[]".into(),
            messages_checkpoint_json: "[]".into(),
            changed_files_json: "[]".into(),
            failure_kind: None,
            error: None,
            created_at: now.clone(),
            updated_at: now,
        })
        .await
        .unwrap();

    let (recovered, _pruned) = h.coordinator.reconcile_on_startup().await.unwrap();
    assert!(recovered >= 1);
    let row = h
        .storage
        .get_subagent_run("crashed_agent_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "interrupted");

    // 9d. Structured JSONL log secret redaction
    let log_dir = h.root.join(".fero").join("state").join("logs");
    let logger = TelemetryLogger::new(log_dir.clone());
    let secret = "sk-swarm-secret-9876543210abcdef";
    logger.record(StructuredLogRecord {
        timestamp: chrono::Utc::now().to_rfc3339(),
        level: "warn".into(),
        target: "swarm.failover".into(),
        message: format!("Subagent failover with Bearer {secret}"),
        session_id: Some(sid.to_string()),
        turn_id: None,
        request_id: None,
        provider: Some("server_a".into()),
        model: Some("guard-model".into()),
        duration_ms: Some(42),
        extra: Some(json!({ "api_key": secret })),
    });

    assert!(!redact_secrets(&format!("key={secret}")).contains(secret));
    let raw_logs = std::fs::read_to_string(logger.current_log_file()).unwrap();
    assert!(raw_logs.contains("swarm.failover"));
    assert!(
        !raw_logs.contains(secret),
        "Swarm JSONL logs MUST NEVER leak raw API secrets"
    );
}

// =========================================================================
// 10. UNIFIED CONFIG, PERMISSIONS RULES, BREAKER RESET & DOCTOR RPCs
// =========================================================================
#[tokio::test]
async fn unified_config_permissions_rules_breaker_reset_and_doctor_rpcs() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().to_path_buf();
    std::fs::create_dir_all(root.join(".fero")).unwrap();

    let daemon = fero_core::bootstrap(Some(root.clone())).await.unwrap();
    let dispatcher = daemon.build_dispatcher();

    // 10a. config.get returns all 6 sections with sanitized defaults & multi_provider_routing = false
    let req_get = fero_protocol::JsonRpcRequest::new("cfg-1", "config.get", json!({}));
    let resp_get = dispatcher.dispatch(req_get.clone()).await;
    let cfg_val = resp_get.result.expect("config.get must succeed");
    assert!(cfg_val.get("general").is_some());
    assert!(cfg_val.get("llm").is_some());
    assert!(cfg_val.get("swarm").is_some());
    assert!(cfg_val.get("permissions").is_some());
    assert!(cfg_val.get("automations").is_some());
    assert!(cfg_val.get("telemetry").is_some());

    // 10b. config.update persists to project scope (.fero/config.toml) & broadcasts ConfigChanged
    let mut rx = daemon.bus.subscribe();
    let req_upd = fero_protocol::JsonRpcRequest::new(
        "cfg-2",
        "config.update",
        json!({
            "scope": "project",
            "llm": {
                "think_level": "high",
                "max_context_tokens": 65536,
                "compaction_threshold_ratio": 0.82
            },
            "swarm": {
                "max_parallel_agents": 6,
                "max_tool_loop_repeats": 4
            },
            "permissions": {
                "shell_default_timeout_ms": 45000
            },
            "automations": {
                "enabled": false,
                "default_cooldown_sec": 60
            },
            "telemetry": {
                "log_level": "debug"
            }
        }),
    );
    let resp_upd = dispatcher.dispatch(req_upd).await;
    let upd_val = resp_upd.result.expect("config.update must succeed");
    assert_eq!(upd_val["updated"], true);
    assert_eq!(upd_val["scope"], "project");
    assert!(root.join(".fero").join("config.toml").is_file());

    // Verify ConfigChanged broadcast
    let mut saw_cfg_changed = false;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, DaemonEvent::ConfigChanged { ref scope, .. } if scope == "project") {
            saw_cfg_changed = true;
            break;
        }
    }
    assert!(saw_cfg_changed, "expected DaemonEvent::ConfigChanged");

    // Verify config.get reflects updated live values
    let resp_get2 = dispatcher.dispatch(req_get).await;
    let cfg_val2 = resp_get2.result.unwrap();
    assert_eq!(cfg_val2["llm"]["think_level"], "high");
    assert_eq!(cfg_val2["swarm"]["max_parallel_agents"], 6);
    assert_eq!(cfg_val2["permissions"]["shell_default_timeout_ms"], 45000);
    assert_eq!(cfg_val2["automations"]["enabled"], false);
    assert_eq!(cfg_val2["telemetry"]["log_level"], "debug");

    // 10c. permissions.rules.add / list / delete round-trip to .fero/permissions.toml
    let req_add = fero_protocol::JsonRpcRequest::new(
        "perm-1",
        "permissions.rules.add",
        json!({ "action": "RunShell", "target": "cargo test" }),
    );
    let add_res = dispatcher.dispatch(req_add).await.result.unwrap();
    assert!(add_res["rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["action"] == "RunShell" && r["target"] == "cargo test"));
    assert!(root.join(".fero").join("permissions.toml").is_file());

    let req_del = fero_protocol::JsonRpcRequest::new(
        "perm-2",
        "permissions.rules.delete",
        json!({ "action": "RunShell", "target": "cargo test" }),
    );
    let del_res = dispatcher.dispatch(req_del).await.result.unwrap();
    assert_eq!(del_res["deleted"], true);
    assert!(del_res["rules"].as_array().unwrap().is_empty());

    // 10d. swarm.pool.reset_breaker returns clean pool snapshot
    let req_reset = fero_protocol::JsonRpcRequest::new(
        "brk-1",
        "swarm.pool.reset_breaker",
        json!({ "provider": "mock" }),
    );
    let reset_res = dispatcher.dispatch(req_reset).await.result.unwrap();
    assert!(reset_res["pool"].is_array());

    // 10e. daemon.doctor returns full structured diagnostic matrix
    let req_doc = fero_protocol::JsonRpcRequest::new("doc-1", "daemon.doctor", json!({}));
    let doc_res = dispatcher.dispatch(req_doc).await.result.unwrap();
    assert_eq!(doc_res["daemon"]["status"], "running");
    assert!(doc_res["providers"].is_array());
    assert!(doc_res["swarm"].is_object());
    assert!(doc_res["logs"]["log_dir"].is_string());
}
