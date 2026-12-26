use axum::{extract::State, response::IntoResponse, routing::post, Json, Router};
use fero_core::swarm::plan_bridge::enforce_wave_dependencies;
use fero_protocol::{
    ContractSpec, DaemonEvent, PermissionProfile, PlanDocument, PlanTaskSpec, ProviderConfig,
    ProviderKind,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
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
        json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "tool_calls"
            }]
        })
    )
}

#[test]
fn wave_dag_enforces_tester_wave2_and_verify_wave3_without_explicit_depends_on() {
    let mut plan = PlanDocument {
        plan_id: "p-waves".into(),
        goal: "Full-stack app".into(),
        complexity: "auto_plan".into(),
        contract: ContractSpec {
            api_routes: vec!["GET /api/items".into()],
            response_shapes: vec!["{ items: [] }".into()],
            db_schema_notes: vec![],
            dom_ids_and_classes: vec!["#items-list".into()],
        },
        tasks: vec![
            PlanTaskSpec {
                id: "backend".into(),
                title: "Write API".into(),
                role: "backend".into(),
                owned_paths: vec!["src/server.js".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
            PlanTaskSpec {
                id: "frontend".into(),
                title: "Write UI".into(),
                role: "frontend".into(),
                owned_paths: vec!["public/index.html".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
            PlanTaskSpec {
                id: "tester".into(),
                title: "Write tests".into(),
                role: "tester".into(),
                owned_paths: vec!["tests/".into()],
                depends_on: vec![], // intentionally omitted!
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
            PlanTaskSpec {
                id: "verify".into(),
                title: "Final review".into(),
                role: "verify".into(),
                owned_paths: vec![],
                depends_on: vec![], // intentionally omitted!
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
        ],
        verification_commands: vec!["npm test".into()],
        updated_at: String::new(),
    };

    let waves = enforce_wave_dependencies(&mut plan).unwrap();
    assert_eq!(waves.len(), 3);
    assert_eq!(
        waves[0],
        vec!["backend".to_string(), "frontend".to_string()]
    );
    assert_eq!(waves[1], vec!["tester".to_string()]);
    assert_eq!(waves[2], vec!["verify".to_string()]);
}

#[tokio::test]
async fn wave_gated_execution_passes_handoff_to_wave2_and_on_demand_spawn_subagent_works() {
    let tmp = TempDir::new().unwrap();
    let seen_prompts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sp = seen_prompts.clone();

    let base_url = spawn_sse_mock(move |turn, body| {
        let text = body.to_string();
        sp.lock().unwrap().push(text.clone());
        if text.contains("Previous Wave Handoff Packet") {
            return sse_tool_call(
                Box::leak(format!("ft-{turn}").into_boxed_str()),
                "finish_subtask",
                json!({
                    "status": "completed",
                    "summary": "Tester verified Wave 1 files using handoff packet.",
                    "files_modified": [],
                    "commands_verified": ["node --check src/app.js"]
                }),
            );
        }
        sse_tool_call(
            Box::leak(format!("fw-{turn}").into_boxed_str()),
            "finish_subtask",
            json!({
                "status": "completed",
                "summary": "Wave 1 worker finished cleanly.",
                "files_modified": ["src/app.js"],
                "commands_verified": []
            }),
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
    let mut rx = daemon.bus.subscribe();
    let sid = Uuid::new_v4();

    let mut plan = PlanDocument {
        plan_id: "p-gate".into(),
        goal: "Verify wave handoff".into(),
        complexity: "auto_plan".into(),
        contract: ContractSpec {
            api_routes: vec!["GET /api/ping".into()],
            response_shapes: vec!["{ pong: true }".into()],
            db_schema_notes: vec![],
            dom_ids_and_classes: vec![],
        },
        tasks: vec![
            PlanTaskSpec {
                id: "backend".into(),
                title: "Build API".into(),
                role: "backend".into(),
                owned_paths: vec!["src/app.js".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
            PlanTaskSpec {
                id: "tester".into(),
                title: "Test API".into(),
                role: "tester".into(),
                owned_paths: vec!["tests/".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "pending".into(),
                tdd_first: false,
                wave: 0,
            },
        ],
        verification_commands: vec![],
        updated_at: String::new(),
    };

    let results = daemon
        .swarm_coordinator
        .spawn_plan_waves_gated(sid, &mut plan, false, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.ok));

    let prompts = seen_prompts.lock().unwrap().clone();
    assert!(
        prompts
            .iter()
            .any(|p| p.contains("Previous Wave Handoff Packet") && p.contains("GET /api/ping")),
        "expected Wave 2 tester to receive Wave 1 Handoff Packet + Contract"
    );

    let mut wave_events = 0usize;
    while let Ok(env) = rx.try_recv() {
        if matches!(env.event, DaemonEvent::WaveStateChanged { .. }) {
            wave_events += 1;
        }
    }
    assert!(
        wave_events >= 4,
        "expected start+complete WaveStateChanged for 2 waves"
    );

    // On-demand `spawn_subagent` tool call
    let on_demand = daemon
        .state_machine
        .invoke_builtin_for_test(
            sid,
            "spawn_subagent",
            json!({
                "role": "coder",
                "task": "Quick focused check",
                "owned_paths": ["src/app.js"]
            }),
        )
        .await
        .unwrap();
    assert!(on_demand.ok);
    assert_eq!(on_demand.value["status"], "completed");
}

#[tokio::test]
async fn subagent_shell_resilience_recovers_after_two_failures_and_stops_after_five() {
    let tmp = TempDir::new().unwrap();
    let fail_cmd = if cfg!(windows) {
        "Write-Error 'SyntaxError: unexpected token'; exit 1"
    } else {
        "echo 'SyntaxError: unexpected token' >&2; exit 1"
    };
    let ok_cmd = if cfg!(windows) {
        "Write-Output 'tests-passed'"
    } else {
        "echo tests-passed"
    };

    // Scenario A: 2 failing shell commands -> worker receives recovery_hint -> succeeds on 3rd turn!
    let fc = fail_cmd.to_string();
    let oc = ok_cmd.to_string();
    let saw_hint = Arc::new(AtomicUsize::new(0));
    let sh = saw_hint.clone();
    let base_url_recover = spawn_sse_mock(move |turn, body| {
        if body.to_string().contains("recovery_hint") {
            sh.fetch_add(1, Ordering::SeqCst);
        }
        match turn {
            0 => sse_tool_call("s1", "run_shell", json!({ "command": fc })),
            1 => sse_tool_call("s2", "run_shell", json!({ "command": fc })),
            2 => sse_tool_call("s3", "run_shell", json!({ "command": oc })),
            _ => sse_tool_call(
                "s4",
                "finish_subtask",
                json!({ "status": "completed", "summary": "Recovered after 2 shell retries." }),
            ),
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
    p.base_url = Some(base_url_recover);
    p.model = "qwen3.5-9b".into();
    p.supports_thinking = Some(false);
    cfg.providers = vec![p];

    let daemon = fero_core::Daemon::new(cfg).await.unwrap();
    let sid = Uuid::new_v4();
    let res_ok = daemon
        .swarm_coordinator
        .spawn_single_on_demand(
            sid,
            "tester".into(),
            "Run tests and recover".into(),
            vec![],
            vec![],
            Some(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        res_ok.ok,
        "worker should recover after 2 non-zero shell runs: {:?}",
        res_ok
    );
    assert!(saw_hint.load(Ordering::SeqCst) >= 1);

    // Scenario B: 5 consecutive shell failures without any file edit -> ShellRecoveryExhausted
    let fc2 = fail_cmd.to_string();
    let base_url_exhaust = spawn_sse_mock(move |turn, _body| {
        sse_tool_call(
            Box::leak(format!("f{turn}").into_boxed_str()),
            "run_shell",
            json!({ "command": format!("{} # {turn}", fc2) }),
        )
    })
    .await;
    let mut cfg2 = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    cfg2.default_profile = PermissionProfile::Turbo;
    cfg2.active_provider = Some("localmock".into());
    let mut p2 = ProviderConfig::local_llama();
    p2.id = "localmock".into();
    p2.kind = ProviderKind::OpenAiCompat;
    p2.base_url = Some(base_url_exhaust);
    p2.model = "qwen3.5-9b".into();
    p2.supports_thinking = Some(false);
    cfg2.providers = vec![p2];

    let daemon2 = fero_core::Daemon::new(cfg2).await.unwrap();
    let res_fail = daemon2
        .swarm_coordinator
        .spawn_single_on_demand(
            sid,
            "tester".into(),
            "Always failing shell".into(),
            vec![],
            vec![],
            Some(60),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(!res_fail.ok);
    assert_eq!(
        res_fail.failure_kind.as_deref(),
        Some("shell_recovery_exhausted")
    );
}
