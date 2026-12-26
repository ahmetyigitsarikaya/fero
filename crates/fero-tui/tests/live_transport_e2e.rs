//! Live WebSocket and daemon.json transport smoke test.

use std::process::Stdio;
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct ChildGuard(std::process::Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn live_websocket_daemon_state_and_hitl_smoke() {
    let temp = TempDir::new().unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"live-smoke\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();

    let fero = env!("CARGO_BIN_EXE_fero");
    let exe = if cfg!(windows) {
        "fero-core.exe"
    } else {
        "fero-core"
    };
    let core = std::env::var("CARGO_MANIFEST_DIR")
        .ok()
        .and_then(|manifest| {
            let crate_dir = std::path::Path::new(&manifest);
            crate_dir
                .parent()
                .and_then(|crates_dir| crates_dir.parent())
                .map(|workspace| {
                    workspace
                        .join("target")
                        .join("debug")
                        .join(exe)
                        .to_string_lossy()
                        .to_string()
                })
        })
        .unwrap_or_else(|| exe.to_string());

    let daemon = std::process::Command::new(fero)
        .args(["daemon", "--port", "0"])
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut guard = ChildGuard(daemon);

    let state_path = temp.path().join(".fero").join("state").join("daemon.json");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut state = None;
    while Instant::now() < deadline {
        if let Ok(bytes) = std::fs::read(&state_path) {
            if let Ok(parsed) = serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes) {
                state = Some(parsed);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let state = state.expect("daemon state file was not created");
    assert!(state.ws_url.starts_with("ws://127.0.0.1:"));
    assert!(state.ws_url.contains("/ws"));
    assert!(state.ipc_endpoint.contains("fero-"));
    assert!(state.pid > 0);

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let client = fero_tui::client::FeroClient::new(state.ws_url.clone());

        let health = client
            .call("daemon.health", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!health.is_error());

        let reindex = client
            .call("registry.reindex", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!reindex.is_error());

        let session = client
            .call("session.create", serde_json::json!({"profile":"safe"}))
            .await
            .unwrap();
        assert!(!session.is_error());
        let session_id = session
            .result
            .and_then(|v| {
                v.get("session_id")
                    .and_then(|v| v.as_str())
                    .map(|v| v.to_string())
            })
            .expect("session.create did not return session_id");

        let profile = client
            .call("profile.set", serde_json::json!({"profile":"dev"}))
            .await
            .unwrap();
        assert!(!profile.is_error());

        let prompt_url = state.ws_url.clone();
        let prompt_client = fero_tui::client::FeroClient::new(prompt_url);
        let prompt_session_id = session_id.clone();
        let prompt_task = tokio::spawn(async move {
            prompt_client
                .call(
                    "tool.invoke_builtin",
                    serde_json::json!({
                        "session_id": prompt_session_id,
                        "agent_id": "test-agent",
                        "tool": "ask_user",
                        "args": { "prompt": "Proceed with smoke test?", "allow_freeform": true }
                    }),
                )
                .await
        });

        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        let pending = client
            .call("input.list_pending", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!pending.is_error());
        let request_id = pending
            .result
            .and_then(|v| {
                v.as_array()
                    .and_then(|items| items.first())
                    .and_then(|item| item.get("request_id"))
                    .and_then(|v| v.as_str())
                    .map(|v| v.to_string())
            })
            .expect("input.list_pending did not return a request_id");

        let respond = client
            .call(
                "input.respond",
                serde_json::json!({"request_id":request_id,"answer":"yes"}),
            )
            .await
            .unwrap();
        assert!(!respond.is_error());

        let prompt = prompt_task.await.unwrap().unwrap();
        assert!(!prompt.is_error());

        let history = client
            .call(
                "session.history",
                serde_json::json!({"session_id":session_id,"limit":100}),
            )
            .await
            .unwrap();
        assert!(!history.is_error());

        let shutdown = client
            .call("daemon.shutdown", serde_json::json!({}))
            .await
            .unwrap();
        assert!(!shutdown.is_error());
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && state_path.exists() {
        std::thread::sleep(Duration::from_millis(100));
    }

    let _ = guard.0.kill();
    let _ = guard.0.wait();
}
