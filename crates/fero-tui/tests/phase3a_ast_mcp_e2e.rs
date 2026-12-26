//! Phase 3A E2E test: live daemon `ast.map`, `ast.symbol`, and stdio MCP bridge (`.agent/mcp.json`).

use std::path::PathBuf;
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

fn locate_core_binary() -> PathBuf {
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

    workspace
        .join("target")
        .join("debug")
        .join(if cfg!(windows) {
            "fero-core.exe"
        } else {
            "fero-core"
        })
}

#[test]
fn live_daemon_ast_rpc_and_stdio_mcp_bridge_e2e() {
    let fero = env!("CARGO_BIN_EXE_fero");
    let core = locate_core_binary();
    assert!(
        core.exists(),
        "fero-core binary missing: {}",
        core.display()
    );

    let uv_bin = fero_core::config::find_uv_binary().expect("uv must be installed for MCP test");

    let temp = TempDir::new().unwrap();
    std::fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"phase3a-e2e\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(temp.path().join("src")).unwrap();
    std::fs::write(
        temp.path().join("src/sample.rs"),
        r#"pub struct Calculator {
    pub factor: i32,
}

impl Calculator {
    pub fn multiply(&self, x: i32) -> i32 {
        x * self.factor
    }
}
"#,
    )
    .unwrap();

    // Write a stdlib-only Python mock MCP stdio server under .agent/
    std::fs::create_dir_all(temp.path().join(".agent")).unwrap();
    let mcp_script = temp.path().join(".agent").join("mock_mcp.py");
    std::fs::write(
        &mcp_script,
        r#"# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
import json, os, sys

initialized = False

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    msg_id = msg.get("id")

    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock-mcp", "version": "0.1.0"}
            }
        }
        print(json.dumps(resp), flush=True)
    elif method == "notifications/initialized":
        initialized = True
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "tools": [{
                    "name": "vault_echo",
                    "description": "Echoes arguments and env visibility",
                    "inputSchema": {
                        "type": "object",
                        "properties": {"text": {"type": "string"}},
                        "required": ["text"]
                    }
                }]
            }
        }
        print(json.dumps(resp), flush=True)
    elif method == "tools/call":
        params = msg.get("params") or {}
        args = params.get("arguments") or {}
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "initialized": initialized,
                "tool": params.get("name"),
                "echo": args.get("text"),
                "declared_visible": os.environ.get("MCP_DECLARED_KEY"),
                "undeclared_visible": "FERO_UNDECLARED_HOST_SECRET" in os.environ
            }
        }
        print(json.dumps(resp), flush=True)
"#,
    )
    .unwrap();

    // Declare in .agent/mcp.json to also verify .agent/ drop-in compatibility
    std::fs::write(
        temp.path().join(".agent").join("mcp.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "mcpServers": {
                "mock_srv": {
                    "command": uv_bin.to_string_lossy(),
                    "args": ["run", "--isolated", "--quiet", mcp_script.to_string_lossy()],
                    "env": {
                        "MCP_DECLARED_KEY": "${FERO_MCP_DECLARED_HOST}"
                    },
                    "disabled": false,
                    "timeout_ms": 20000
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let daemon = std::process::Command::new(fero)
        .args(["daemon", "--port", "0", "--mock"])
        .current_dir(temp.path())
        .env("FERO_CORE_BIN", &core)
        .env("FERO_MCP_DECLARED_HOST", "secret-ok-42")
        .env("FERO_UNDECLARED_HOST_SECRET", "must-not-leak")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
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
    let state = state.expect("daemon.json not created");

    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async move {
        let client = fero_tui::client::FeroClient::new(state.ws_url);

        // 1. ast.map & ast.symbol RPC round-trips
        let ast_map = client
            .call("ast.map", serde_json::json!({ "path": "src", "max_symbols": 50 }))
            .await
            .unwrap();
        assert!(!ast_map.is_error());
        let outline = ast_map.result.as_ref().unwrap()["value"]["outline"]
            .as_str()
            .unwrap();
        assert!(outline.contains("Calculator"));
        assert!(outline.contains("multiply"));

        let ast_sym = client
            .call(
                "ast.symbol",
                serde_json::json!({ "path": "src/sample.rs", "symbol": "multiply", "context_lines": 0 }),
            )
            .await
            .unwrap();
        assert!(!ast_sym.is_error());
        let code = ast_sym.result.as_ref().unwrap()["value"]["matches"][0]["code"]
            .as_str()
            .unwrap();
        assert!(code.contains("pub fn multiply"));
        assert!(!code.contains("pub struct Calculator"));

        // 2. mcp.refresh -> handshake + tools/list + FTS5 registration
        let refresh = client
            .call_with_timeout("mcp.refresh", serde_json::json!({}), Duration::from_secs(25))
            .await
            .unwrap();
        assert!(!refresh.is_error(), "mcp.refresh error: {:?}", refresh.error);
        let servers = refresh.result.as_ref().unwrap()["servers"].as_array().unwrap();
        let mock_srv = servers
            .iter()
            .find(|s| s["name"] == "mock_srv")
            .expect("mock_srv should be present in mcp.refresh servers");
        assert_eq!(mock_srv["connected"], true);
        assert_eq!(mock_srv["tool_count"], 1);

        let search = client
            .call(
                "registry.search",
                serde_json::json!({ "query": "vault_echo", "limit": 5 }),
            )
            .await
            .unwrap();
        assert!(!search.is_error());
        let caps = search.result.as_ref().unwrap().as_array().unwrap();
        assert!(caps.iter().any(|c| c["name"] == "mock_srv:vault_echo"));

        // 3. PermissionGate blocks mcp.call in Safe and Dev, allows in Turbo
        client
            .call("profile.set", serde_json::json!({ "profile": "safe" }))
            .await
            .unwrap();
        let denied_safe = client
            .call(
                "mcp.call",
                serde_json::json!({ "server": "mock_srv", "tool": "vault_echo", "arguments": { "text": "hi" } }),
            )
            .await
            .unwrap();
        assert!(denied_safe.is_error());

        client
            .call("profile.set", serde_json::json!({ "profile": "dev" }))
            .await
            .unwrap();
        let denied_dev = client
            .call(
                "mcp.call",
                serde_json::json!({ "server": "mock_srv", "tool": "vault_echo", "arguments": { "text": "hi" } }),
            )
            .await
            .unwrap();
        assert!(denied_dev.is_error());

        client
            .call("profile.set", serde_json::json!({ "profile": "turbo" }))
            .await
            .unwrap();
        let allowed = client
            .call_with_timeout(
                "mcp.call",
                serde_json::json!({ "server": "mock_srv", "tool": "vault_echo", "arguments": { "text": "hello-mcp" } }),
                Duration::from_secs(15),
            )
            .await
            .unwrap();
        assert!(!allowed.is_error(), "mcp.call error: {:?}", allowed.error);
        let payload = allowed.result.unwrap();
        assert_eq!(payload["initialized"], true);
        assert_eq!(payload["echo"], "hello-mcp");
        assert_eq!(payload["declared_visible"], "secret-ok-42");
        assert_eq!(payload["undeclared_visible"], false);

        // 4. Clean daemon.shutdown terminates MCP child & removes daemon.json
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
    assert!(
        !state_path.exists(),
        "daemon.json should be removed on shutdown"
    );

    let _ = guard.0.kill();
    let _ = guard.0.wait();
}
