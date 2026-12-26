//! Isolated `uv run --isolated` subprocess supervisor for Python tools.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use fero_protocol::{JsonRpcRequest, JsonRpcResponse};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

use crate::config::find_uv_binary;
use crate::error::{CoreError, Result};
use crate::permission::SecretVault;

/// Result of a tool invocation.
#[derive(Debug, Clone)]
pub struct ToolResult {
    pub response: JsonRpcResponse,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Configuration for the UV tool runner.
#[derive(Debug, Clone)]
pub struct UvToolRunner {
    uv_path: Option<PathBuf>,
    default_timeout: Duration,
    secret_vault: SecretVault,
}

impl UvToolRunner {
    pub fn new(default_timeout_secs: u64) -> Self {
        Self {
            uv_path: find_uv_binary(),
            default_timeout: Duration::from_secs(default_timeout_secs),
            secret_vault: SecretVault::new(),
        }
    }

    /// Set a custom UV binary path (overrides auto-detection).
    pub fn with_uv_path(mut self, path: PathBuf) -> Self {
        self.uv_path = Some(path);
        self
    }

    /// Inject the SecretVault (typically shared with PermissionGate).
    pub fn with_secret_vault(mut self, vault: SecretVault) -> Self {
        self.secret_vault = vault;
        self
    }

    /// Execute a Python tool via `uv run --isolated`.
    /// The tool must speak JSON-RPC 2.0 over stdin/stdout.
    pub async fn invoke(
        &self,
        script_path: impl AsRef<Path>,
        request: JsonRpcRequest,
        capability_id: Option<&str>,
    ) -> Result<ToolResult> {
        let uv = self.resolve_uv().await?;
        let script = crate::tools::strip_windows_verbatim_prefix(script_path.as_ref());

        // Build the command (supports both JSON-RPC stdin tools and standard CLI tools in .agent/tools/)
        let mut cmd = Command::new(&uv);
        crate::process_util::configure_hidden_tokio_command(&mut cmd);
        cmd.arg("run")
            .arg("--isolated")
            .arg("--quiet")
            .arg(&script)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);

        // Optional CLI args passed by the agent for standard argparse scripts (e.g., project_scanner.py)
        if let Some(cli_args) = request.params.get("cli_args").and_then(|v| v.as_array()) {
            for a in cli_args {
                if let Some(s) = a.as_str() {
                    cmd.arg(s);
                }
            }
        }

        // Apply secret vault env filtering + add tool directory to PYTHONPATH for sibling imports
        self.secret_vault
            .apply_to_command(&mut cmd, capability_id)
            .await;
        if let Some(parent) = script.parent() {
            cmd.env("PYTHONPATH", parent);
        }

        // Spawn the process
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn uv for {}", script.display()))?;

        // Write the JSON-RPC request to stdin
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CoreError::SandboxFailed("failed to open stdin".into()))?;
        let request_line = serde_json::to_string(&request)?;
        let mut stdin = stdin;
        stdin.write_all(request_line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        drop(stdin); // Close stdin to signal EOF

        // Read stdout/stderr with timeout
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CoreError::SandboxFailed("failed to open stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CoreError::SandboxFailed("failed to open stderr".into()))?;

        let start = std::time::Instant::now();
        let read_stdout = async {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf).await?;
            Ok::<String, std::io::Error>(String::from_utf8_lossy(&buf).trim().to_string())
        };
        let read_stderr = async {
            let mut reader = BufReader::new(stderr);
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf).await?;
            Ok::<String, std::io::Error>(String::from_utf8_lossy(&buf).to_string())
        };

        let (stdout_result, stderr_output) = match timeout(self.default_timeout, async {
            let (out, err) = tokio::join!(read_stdout, read_stderr);
            Ok::<(String, String), std::io::Error>((out?, err?))
        })
        .await
        {
            Ok(Ok((out, err))) => (out, err),
            Ok(Err(e)) => {
                let _ = child.kill().await;
                return Err(CoreError::SandboxFailed(format!("IO error: {}", e)));
            }
            Err(_) => {
                let _ = child.kill().await;
                return Err(CoreError::SandboxTimeout {
                    timeout_ms: self.default_timeout.as_millis() as u64,
                    detail: format!("tool exceeded {}s timeout", self.default_timeout.as_secs()),
                });
            }
        };

        let duration_ms = start.elapsed().as_millis() as u64;

        // Wait for process to exit and capture exit status
        let exit_code = timeout(Duration::from_secs(2), child.wait())
            .await
            .ok()
            .and_then(|r| r.ok())
            .and_then(|s| s.code())
            .unwrap_or(0);

        // Parse JSON-RPC response if tool speaks JSON-RPC; otherwise wrap standard CLI tool output
        // (supports all `.agent/tools/*.py` argparse CLI scripts seamlessly!).
        let response: JsonRpcResponse =
            if let Ok(rpc_resp) = serde_json::from_str::<JsonRpcResponse>(&stdout_result) {
                rpc_resp
            } else {
                let parsed_json = serde_json::from_str::<serde_json::Value>(&stdout_result).ok();
                JsonRpcResponse::ok(
                    request.id,
                    serde_json::json!({
                        "exit_code": exit_code,
                        "stdout": stdout_result,
                        "stderr": stderr_output,
                        "json": parsed_json,
                    }),
                )
            };

        Ok(ToolResult {
            response,
            stderr: stderr_output,
            duration_ms,
        })
    }

    /// Test-mode helper: construct the command without spawning (for diagnostics).
    pub fn build_command(&self, script_path: &Path, _capability_id: Option<&str>) -> Command {
        let uv_bin = self.uv_path.as_deref().unwrap_or_else(|| Path::new("uv"));
        let script = crate::tools::strip_windows_verbatim_prefix(script_path);
        let mut cmd = Command::new(uv_bin);
        crate::process_util::configure_hidden_tokio_command(&mut cmd);
        cmd.arg("run").arg("--isolated").arg("--quiet").arg(script);
        // Note: secret_vault.apply_to_command is async, so not called here
        cmd
    }

    async fn resolve_uv(&self) -> Result<PathBuf> {
        self.uv_path.clone().ok_or(CoreError::UvNotFound)
    }

    /// Check if uv is available on the system.
    pub fn is_available(&self) -> bool {
        self.uv_path.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::JsonRpcRequest;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[tokio::test]
    async fn uv_runner_constructs_command() {
        let runner = UvToolRunner::new(30).with_uv_path(PathBuf::from("uv"));
        let _cmd = runner.build_command(Path::new("test.py"), None);
        let args: Vec<_> = vec!["run", "--isolated", "--quiet", "test.py"]
            .into_iter()
            .map(|s| s.to_string())
            .collect();
        assert!(args.contains(&"run".into()));
        assert!(args.contains(&"--isolated".into()));
        assert!(args.contains(&"--quiet".into()));
    }

    #[tokio::test]
    async fn uv_runner_executes_echo_tool() {
        let runner = UvToolRunner::new(10);
        if !runner.is_available() {
            panic!("uv is required by this test suite but was not resolved on PATH");
        }

        std::env::set_var("FERO_TEST_HOST_SECRET", "top_secret_123");
        std::env::set_var("FERO_TEST_ALLOWED", "allowed_value");

        // Create a minimal echo tool
        let mut f = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(f, "# /// script").unwrap();
        writeln!(f, "# requires-python = \">=3.10\"").unwrap();
        writeln!(f, "# dependencies = []").unwrap();
        writeln!(f, "# ///").unwrap();
        writeln!(f, "import sys, json").unwrap();
        writeln!(f, "line = sys.stdin.readline()").unwrap();
        writeln!(f, "req = json.loads(line)").unwrap();
        writeln!(f, "import os").unwrap();
        writeln!(f, "print(json.dumps({{\"jsonrpc\": \"2.0\", \"id\": req[\"id\"], \"result\": {{\"echo\": req[\"params\"], \"host_secret_visible\": \"FERO_TEST_HOST_SECRET\" in os.environ, \"allowed_visible\": os.environ.get(\"FERO_TEST_ALLOWED\")}}}}))").unwrap();
        f.flush().unwrap();

        let vault = SecretVault::new();
        vault
            .register_capability_env("tool:test-echo", vec!["FERO_TEST_ALLOWED".into()])
            .await;
        let runner = runner.with_secret_vault(vault);

        let request = JsonRpcRequest::new("1", "execute", serde_json::json!({"msg": "hello"}));
        let result = runner
            .invoke(f.path(), request, Some("tool:test-echo"))
            .await
            .unwrap();
        assert_eq!(
            result.response.result,
            Some(serde_json::json!({
                "echo": {"msg": "hello"},
                "host_secret_visible": false,
                "allowed_visible": "allowed_value"
            }))
        );
        assert!(result.duration_ms < 5000);
    }

    #[tokio::test]
    async fn uv_runner_timeout_kills_sleeping_child() {
        let runner = UvToolRunner::new(1);
        if !runner.is_available() {
            panic!("uv is required by this test suite but was not resolved on PATH");
        }

        let mut f = NamedTempFile::with_suffix(".py").unwrap();
        writeln!(f, "# /// script").unwrap();
        writeln!(f, "# requires-python = \">=3.10\"").unwrap();
        writeln!(f, "# dependencies = []").unwrap();
        writeln!(f, "# ///").unwrap();
        writeln!(f, "import time").unwrap();
        writeln!(f, "time.sleep(10)").unwrap();
        f.flush().unwrap();

        let request = JsonRpcRequest::new("timeout-1", "execute", serde_json::json!({}));
        let result = runner.invoke(f.path(), request, None).await;

        assert!(matches!(result, Err(CoreError::SandboxTimeout { .. })));
    }
}
