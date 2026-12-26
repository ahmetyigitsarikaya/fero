//! End-to-end integration tests for Fero Foundation v4 upgrades:
//! 1. Unified `ToolExecutor` + `ExecutionScope` + `WebBrowseProvider` plugin
//! 2. Crash-safe SQLite `session_runtime_state` persistence across daemon restarts
//! 3. Instant `DiagnosticsEngine` feedback + LSP `publishDiagnostics` bridge
//! 4. `eval` JSONL trace replay & Markdown scorecard generation

use std::sync::Arc;

use axum::{routing::get, Router};
use fero_core::agent::{ExecutionScope, UnifiedToolExecutor};
use fero_core::diagnostics::lsp::{decode_lsp_frame, encode_lsp_frame, parse_publish_diagnostics};
use fero_core::diagnostics::DiagnosticsEngine;
use fero_core::eval::{
    aggregate_report, builtin_benchmark_suite, format_markdown_table, replay_jsonl_trace,
};
use fero_core::storage::{SessionRuntimeStateRow, SqliteStore};
use fero_core::tool_platform::CapabilityToolRegistry;
use fero_core::web_browse::{WebBrowseConfig, WebBrowseProvider};
use fero_protocol::CapabilityTag;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

#[tokio::test]
async fn unified_executor_enforces_scope_and_runs_web_browse_plugin() {
    let dir = TempDir::new().unwrap();

    // Start a local mock HTTP server
    let app = Router::new().route(
        "/doc",
        get(|| async {
            (
                [("content-type", "text/html")],
                "<html><head><style>body{color:red}</style></head><body><h1>Fero Docs</h1><p>Hello &amp; welcome!</p></body></html>",
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Default config blocks loopback (SSRF guard)
    let mut strict_reg = CapabilityToolRegistry::new();
    strict_reg.register_provider(Arc::new(WebBrowseProvider::default()));
    let strict_exec = UnifiedToolExecutor::new(Arc::new(strict_reg));
    let main_scope = ExecutionScope::main_agent(dir.path().to_path_buf(), true);
    let blocked = strict_exec
        .execute(
            &main_scope,
            "web_fetch",
            &json!({ "url": format!("http://{addr}/doc") }),
        )
        .await;
    assert!(
        blocked.is_err(),
        "default WebBrowseProvider must block loopback SSRF"
    );

    // 2. Explicit allow_private_ips fetches and wraps in untrusted boundary
    let mut local_reg = CapabilityToolRegistry::new();
    local_reg.register_provider(Arc::new(WebBrowseProvider::new(WebBrowseConfig {
        allow_private_ips: true,
        ..WebBrowseConfig::default()
    })));
    let local_exec = UnifiedToolExecutor::new(Arc::new(local_reg));

    let res = local_exec
        .execute(
            &main_scope,
            "web_fetch",
            &json!({ "url": format!("http://{addr}/doc") }),
        )
        .await
        .unwrap()
        .expect("web_fetch should be handled by WebBrowseProvider");
    assert!(res.ok);
    let body = res.value["content"].as_str().unwrap_or("");
    assert!(body.contains("<<<UNTRUSTED_WEB_CONTENT"));
    assert!(body.contains("Fero Docs"));
    assert!(body.contains("Hello & welcome!"));
    assert!(!body.contains("color:red"));

    // 3. Worker without WebBrowse capability is denied, worker with extra WebBrowse is allowed
    let backend_scope = ExecutionScope::for_worker(
        dir.path().to_path_buf(),
        "backend",
        vec!["src/".into()],
        vec![],
        false,
    );
    assert!(
        local_exec
            .execute(
                &backend_scope,
                "web_fetch",
                &json!({ "url": format!("http://{addr}/doc") })
            )
            .await
            .is_err(),
        "backend worker without WebBrowse capability must be denied"
    );

    let researcher_scope = ExecutionScope::for_worker(
        dir.path().to_path_buf(),
        "backend",
        vec!["src/".into()],
        vec![CapabilityTag::WebBrowse],
        true,
    );
    let ok = local_exec
        .execute(
            &researcher_scope,
            "web_fetch",
            &json!({ "url": format!("http://{addr}/doc") }),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(ok.ok);
}

#[tokio::test]
async fn instant_diagnostics_and_lsp_bridge_detect_syntax_errors() {
    let dir = TempDir::new().unwrap();
    let broken_path = dir.path().join("broken.json");
    std::fs::write(&broken_path, "{\n  \"name\": \"fero\",\n  \"broken\": \n}").unwrap();

    let report = DiagnosticsEngine::check_file(dir.path(), "broken.json").await;
    assert!(!report.ok);
    assert_eq!(report.checker, "json");
    assert!(!report.diagnostics.is_empty());
    assert!(report.diagnostics[0].line > 0);

    let valid_path = dir.path().join("ok.json");
    std::fs::write(&valid_path, "{\"ok\": true}").unwrap();
    let ok_report = DiagnosticsEngine::check_file(dir.path(), "ok.json").await;
    assert!(ok_report.ok);
    assert!(ok_report.diagnostics.is_empty());

    // LSP frame codec + publishDiagnostics round-trip
    let notif = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": "file:///C:/repo/src/app.ts",
            "diagnostics": [{
                "range": { "start": { "line": 4, "character": 7 }, "end": { "line": 4, "character": 12 } },
                "severity": 1,
                "code": "TS2304",
                "source": "ts",
                "message": "Cannot find name 'foo'."
            }]
        }
    });
    let frame = encode_lsp_frame(&notif);
    let (decoded, consumed) = decode_lsp_frame(&frame).expect("frame should decode");
    assert_eq!(consumed, frame.len());
    let items = parse_publish_diagnostics(&decoded);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].line, 5);
    assert_eq!(items[0].column, 8);
    assert_eq!(items[0].code.as_deref(), Some("TS2304"));
}

#[tokio::test]
async fn crash_safe_session_runtime_state_survives_daemon_reopen() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("fero.db");
    let session_id = Uuid::new_v4();

    {
        let store = SqliteStore::open(&db_path).await.unwrap();
        let row = SessionRuntimeStateRow {
            session_id: session_id.to_string(),
            plan_json: Some(json!({ "goal": "Ship v4" }).to_string()),
            checklist_json: Some(json!([{ "id": "t1", "status": "completed" }]).to_string()),
            ledger_json: None,
            waves_json: None,
            updated_at: String::new(),
        };
        store.upsert_session_runtime_state(&row).await.unwrap();
    }

    // Reopen fresh SQLite connection simulating daemon restart
    let reopened = SqliteStore::open(&db_path).await.unwrap();
    let restored = reopened
        .get_session_runtime_state(session_id)
        .await
        .unwrap()
        .expect("session_runtime_state should persist across restart");
    assert!(restored
        .plan_json
        .as_deref()
        .unwrap_or("")
        .contains("Ship v4"));
    assert!(restored
        .checklist_json
        .as_deref()
        .unwrap_or("")
        .contains("completed"));
}

#[test]
fn eval_trace_replay_and_benchmark_suite_generate_markdown_scorecard() {
    let suite = builtin_benchmark_suite();
    assert!(suite.len() >= 3);

    let dir = TempDir::new().unwrap();
    let trace_path = dir.path().join("fero-demo.jsonl");
    let trace = [
        r#"{"ts":"2026-12-25T20:00:00Z","level":"info","target":"llm::turn","message":"turn ok","extra":{"prompt_tokens":1200,"completion_tokens":300,"duration_ms":2100,"finish_reason":"tool_calls"}}"#,
        r#"{"ts":"2026-12-25T20:00:02Z","level":"info","target":"tool::exec","message":"write_file ok","extra":{"tool":"write_file","ok":true}}"#,
        r#"{"ts":"2026-12-25T20:00:04Z","level":"info","target":"llm::turn","message":"turn ok","extra":{"prompt_tokens":1400,"completion_tokens":100,"duration_ms":900,"finish_reason":"stop"}}"#,
    ]
    .join("\n");
    std::fs::write(&trace_path, trace).unwrap();

    let metrics = replay_jsonl_trace(&trace_path).unwrap();
    assert!(metrics.passed);
    assert_eq!(metrics.turns, 2);
    assert_eq!(metrics.total_tokens, 3000);
    assert_eq!(metrics.duration_ms, 3000);

    let report = aggregate_report(vec![metrics]);
    let md = format_markdown_table(&report);
    assert!(md.contains("| Case | Status |"));
    assert!(md.contains("fero-demo"));
    assert!(md.contains("3000"));
}

#[tokio::test]
async fn agent_runtime_routes_web_search_and_web_fetch_as_plugin_tools_not_python_tools() {
    let dir = TempDir::new().unwrap();
    let daemon = fero_core::bootstrap(Some(dir.path().to_path_buf()))
        .await
        .unwrap();

    assert!(daemon.state_machine.is_plugin_tool("web_search"));
    assert!(daemon.state_machine.is_plugin_tool("web_fetch"));
    assert!(!daemon.state_machine.is_plugin_tool("nonexistent_tool"));

    // Calling web_fetch on a loopback URL via AgentRuntime must hit WebBrowseProvider's SSRF guard
    // (PermissionDenied), NOT CapabilityNotFound from invoke_python_tool.
    let err = daemon
        .state_machine
        .invoke_builtin_for_test(
            Uuid::new_v4(),
            "web_fetch",
            json!({ "url": "http://127.0.0.1:9/secret" }),
        )
        .await
        .expect_err("loopback URL should be blocked by WebBrowseProvider SSRF guard");
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("permission denied") || msg.contains("blocked") || msg.contains("loopback"),
        "expected SSRF permission error from WebBrowseProvider, got: {msg}"
    );
}
