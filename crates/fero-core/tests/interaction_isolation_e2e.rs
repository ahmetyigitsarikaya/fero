//! End-to-end tests for FeroInteraction Companion App session isolation,
//! unconditional DesktopInteraction activation, and sub-agent tool inheritance.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use axum::{extract::State, response::IntoResponse, routing::post, Json, Router};
use fero_core::storage::SqliteStore;
use fero_protocol::{
    DaemonEvent, InputModality, InteractionMode, PermissionProfile, ProviderConfig, ProviderKind,
    SessionKind,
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

fn sse_text_done(text: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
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
        })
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
        json!({
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "tool_calls"
            }]
        })
    )
}

#[tokio::test]
async fn session_kind_isolates_interaction_app_from_main_workspace() {
    let dir = TempDir::new().expect("temp dir");
    let db_path = dir.path().join("fero.db");
    let store = SqliteStore::open(&db_path).await.expect("open sqlite");

    let main_id = Uuid::new_v4();
    let interaction_id = Uuid::new_v4();
    let custom_id = Uuid::new_v4();

    store
        .create_session_with_kind(
            main_id,
            "/repo",
            PermissionProfile::Safe,
            &SessionKind::MainWorkspace,
        )
        .await
        .expect("create main session");

    store
        .create_session_with_kind(
            interaction_id,
            "/repo",
            PermissionProfile::Safe,
            &SessionKind::InteractionApp,
        )
        .await
        .expect("create interaction session");

    store
        .create_session_with_kind(
            custom_id,
            "/repo",
            PermissionProfile::Safe,
            &SessionKind::CustomIntegration("figma".into()),
        )
        .await
        .expect("create custom session");

    let main_list = store
        .list_sessions_filtered(20, Some(&SessionKind::MainWorkspace))
        .await
        .expect("list main");
    assert_eq!(main_list.len(), 1);
    assert_eq!(main_list[0]["id"], main_id.to_string());
    assert_eq!(main_list[0]["session_kind"], "main_workspace");

    let interaction_list = store
        .list_sessions_filtered(20, Some(&SessionKind::InteractionApp))
        .await
        .expect("list interaction");
    assert_eq!(interaction_list.len(), 1);
    assert_eq!(interaction_list[0]["id"], interaction_id.to_string());
    assert_eq!(interaction_list[0]["session_kind"], "interaction_app");

    let all_list = store
        .list_sessions_filtered(20, None)
        .await
        .expect("list all");
    assert_eq!(all_list.len(), 3);
}

#[tokio::test]
async fn interaction_app_auto_enables_desktop_tools_when_config_disabled() {
    let tmp = TempDir::new().unwrap();
    let seen_tools: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let st = seen_tools.clone();

    let base_url = spawn_sse_mock(move |_turn, body| {
        if let Some(arr) = body.get("tools").and_then(Value::as_array) {
            let mut guard = st.lock().unwrap();
            for item in arr {
                if let Some(name) = item
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                {
                    guard.push(name.to_string());
                }
            }
        }
        sse_text_done("Desktop tools verified.")
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    // Explicitly disabled in config
    cfg.interaction.enabled = false;
    cfg.interaction.default_mode = InteractionMode::Off;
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
    daemon
        .storage
        .create_session_with_kind(
            sid,
            tmp.path().to_string_lossy().as_ref(),
            PermissionProfile::Turbo,
            &SessionKind::InteractionApp,
        )
        .await
        .unwrap();

    daemon
        .state_machine
        .submit_prompt_with_modality(sid, "default", "Check desktop windows", InputModality::Text)
        .await
        .unwrap();

    let tools = seen_tools.lock().unwrap().clone();
    for required in [
        "fi_claim_identity",
        "fi_list_windows",
        "fi_inspect_ui",
        "fi_annotate",
    ] {
        assert!(
            tools.iter().any(|t| t == required),
            "expected '{required}' in InteractionApp LlmRequest.tools, got: {tools:?}"
        );
    }
}

#[tokio::test]
async fn interaction_app_subagent_inherits_desktop_tools_and_emits_overlay_events() {
    let tmp = TempDir::new().unwrap();
    let seen_tools: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let st = seen_tools.clone();

    let base_url = spawn_sse_mock(move |turn, body| {
        if let Some(arr) = body.get("tools").and_then(Value::as_array) {
            let mut guard = st.lock().unwrap();
            if guard.is_empty() {
                for item in arr {
                    if let Some(name) = item
                        .get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                    {
                        guard.push(name.to_string());
                    }
                }
            }
        }
        match turn {
            0 => sse_tool_call(
                "call-1",
                "fi_claim_identity",
                json!({ "name": "Scout", "short_role": "Inspector" }),
            ),
            1 => sse_tool_call("call-2", "fi_list_windows", json!({})),
            2 => sse_tool_call(
                "call-3",
                "fi_annotate",
                json!({
                    "x": 20.0,
                    "y": 40.0,
                    "width": 120.0,
                    "height": 48.0,
                    "kind": "highlight",
                    "label": "Target button"
                }),
            ),
            _ => sse_tool_call(
                "call-4",
                "finish_subtask",
                json!({
                    "status": "completed",
                    "summary": "Claimed identity, listed windows, and annotated target.",
                    "files_modified": [],
                    "commands_verified": []
                }),
            ),
        }
    })
    .await;

    let mut cfg = fero_core::config::resolve_zero_config(Some(tmp.path().to_path_buf()))
        .await
        .unwrap();
    // Explicitly disabled in config
    cfg.interaction.enabled = false;
    cfg.interaction.default_mode = InteractionMode::Off;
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
        .create_session_with_kind(
            sid,
            tmp.path().to_string_lossy().as_ref(),
            PermissionProfile::Turbo,
            &SessionKind::InteractionApp,
        )
        .await
        .unwrap();

    // Spawn a restrictive `researcher` role WITHOUT `extra_capabilities`
    let res = daemon
        .state_machine
        .invoke_builtin_for_test(
            sid,
            "spawn_subagent",
            json!({
                "role": "researcher",
                "task": "Claim an identity, list windows, and annotate the target."
            }),
        )
        .await
        .unwrap();
    assert!(res.ok, "subagent should succeed: {:?}", res.value);

    let tools = seen_tools.lock().unwrap().clone();
    for required in [
        "fi_claim_identity",
        "fi_list_windows",
        "fi_inspect_ui",
        "fi_annotate",
    ] {
        assert!(
            tools.iter().any(|t| t == required),
            "expected '{required}' in subagent LlmRequest.tools, got: {tools:?}"
        );
    }

    let mut saw_roster = false;
    let mut saw_cursor = false;
    let mut saw_annotation = false;
    while let Ok(env) = rx.try_recv() {
        match env.event {
            DaemonEvent::InteractionRosterUpdated { .. } => saw_roster = true,
            DaemonEvent::InteractionCursorUpdate { .. } => saw_cursor = true,
            DaemonEvent::InteractionAnnotationUpsert { .. } => saw_annotation = true,
            _ => {}
        }
    }
    assert!(saw_roster, "expected InteractionRosterUpdated event");
    assert!(saw_cursor, "expected InteractionCursorUpdate event");
    assert!(saw_annotation, "expected InteractionAnnotationUpsert event");
}
