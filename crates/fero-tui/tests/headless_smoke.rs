//! Real OS-process smoke test for the Fero CLI and headless daemon.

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

fn run_with_timeout(
    mut command: std::process::Command,
    timeout: Duration,
) -> std::io::Result<std::process::Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut pipe) = child.stdout.take() {
                use std::io::Read;
                let _ = pipe.read_to_end(&mut stdout);
            }
            if let Some(mut pipe) = child.stderr.take() {
                use std::io::Read;
                let _ = pipe.read_to_end(&mut stderr);
            }
            return Ok(std::process::Output {
                status,
                stdout,
                stderr,
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "subprocess exceeded timeout",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn headless_daemon_status_profile_test_tool_and_shutdown_smoke() {
    let workspace = std::env::var("CARGO_MANIFEST_DIR")
        .ok()
        .and_then(|manifest| {
            let crate_dir = std::path::Path::new(&manifest);
            crate_dir
                .parent()
                .and_then(|crates_dir| crates_dir.parent())
                .map(|p| p.to_path_buf())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap());

    let core = workspace
        .join("target")
        .join("debug")
        .join(if cfg!(windows) {
            "fero-core.exe"
        } else {
            "fero-core"
        });
    assert!(
        core.exists(),
        "fero-core binary not found: {}",
        core.display()
    );

    let temp = TempDir::new().unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"smoke\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(temp.path().join(".fero").join("tools")).unwrap();
    std::fs::write(
        temp.path().join(".fero").join("tools").join("echo_inspector.py"),
        r#"# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
import json, sys, os
req = json.loads(sys.stdin.readline())
print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"echo":req["params"],"undeclared_secret_visible":"FERO_TEST_HOST_SECRET" in os.environ}}))
"#,
    )
    .unwrap();

    let fero = env!("CARGO_BIN_EXE_fero");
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
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Ok(bytes) = std::fs::read(&state_path) {
            if let Ok(state) = serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes) {
                if state.pid > 0 && state.ws_url.contains(":") {
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(state_path.exists(), "daemon.json was not created");

    let mut status_command = std::process::Command::new(fero);
    status_command
        .arg("status")
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let status = run_with_timeout(status_command, Duration::from_secs(10)).unwrap();
    assert!(status.status.success());

    let mut profile_command = std::process::Command::new(fero);
    profile_command
        .args(["profile", "turbo"])
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let profile = run_with_timeout(profile_command, Duration::from_secs(10)).unwrap();
    assert!(profile.status.success());

    let mut tool_command = std::process::Command::new(fero);
    tool_command
        .args(["test-tool", ".fero/tools/echo_inspector.py", "--args"])
        .arg(r#"{"message":"headless-smoke"}"#)
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core);
    let tool = run_with_timeout(tool_command, Duration::from_secs(20)).unwrap();
    assert!(tool.status.success());
    let tool_stdout = String::from_utf8_lossy(&tool.stdout);
    assert!(tool_stdout.contains("headless-smoke"));
    assert!(tool_stdout.contains("undeclared_secret_visible"));

    if let Ok(bytes) = std::fs::read(&state_path) {
        if let Ok(state) = serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes) {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let client = fero_tui::client::FeroClient::new(state.ws_url);
                let _ = client.call("daemon.shutdown", serde_json::json!({})).await;
            });
        }
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && state_path.exists() {
        std::thread::sleep(Duration::from_millis(100));
    }

    let _ = guard.0.kill();
    let _ = guard.0.wait();
}
