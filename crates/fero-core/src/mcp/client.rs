//! Stdio JSON-RPC 2.0 MCP client with handshake, concurrent ID matching, and clean teardown.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fero_protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, RpcId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::debug;

use crate::error::{CoreError, Result};
use crate::mcp::config::{resolve_declared_env, McpServerConfig};
use crate::permission::SecretVault;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "inputSchema", default)]
    pub input_schema: Option<Value>,
}

/// Live stdio JSON-RPC 2.0 connection to a single MCP server process.
pub struct McpClient {
    config: McpServerConfig,
    child: Arc<Mutex<Child>>,
    stdin_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>>,
    seq: AtomicU64,
}

impl McpClient {
    /// Spawn the MCP server process, filter env via `SecretVault`, and run the MCP handshake.
    pub async fn connect(
        config: McpServerConfig,
        workspace_root: &Path,
        vault: &SecretVault,
    ) -> Result<Self> {
        let clean_cwd = crate::tools::strip_windows_verbatim_prefix(workspace_root);
        let mut cmd = Command::new(&config.command);
        crate::process_util::configure_hidden_tokio_command(&mut cmd);
        cmd.args(&config.args)
            .current_dir(&clean_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        // SecretVault hygiene: clear env, add essential runtime vars, then ONLY explicitly declared server env
        vault.apply_to_command(&mut cmd, None).await;
        for (k, v) in resolve_declared_env(&config.env) {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|e| {
            CoreError::Mcp(format!(
                "failed to spawn MCP server '{}' ({}): {e}",
                config.name, config.command
            ))
        })?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| CoreError::Mcp("MCP stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CoreError::Mcp("MCP stdout unavailable".into()))?;
        let stderr = child.stderr.take();

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        // Background stdin writer
        tokio::spawn(async move {
            while let Some(line) = stdin_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        // Background stdout reader -> matches response IDs to pending oneshot channels
        let pending_reader = pending.clone();
        let server_name_out = config.name.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(trimmed) {
                            let key = resp.id.to_string();
                            if let Some(tx) = pending_reader.lock().await.remove(&key) {
                                let _ = tx.send(resp);
                            }
                        } else {
                            debug!("MCP [{}] non-response stdout: {}", server_name_out, trimmed);
                        }
                    }
                }
            }
            // Connection closed: drop all pending waiters so they fail fast
            pending_reader.lock().await.clear();
        });

        // Background stderr forwarder -> tracing::debug!
        if let Some(stderr_pipe) = stderr {
            let server_name_err = config.name.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr_pipe);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                debug!("MCP [{} stderr]: {}", server_name_err, trimmed);
                            }
                        }
                    }
                }
            });
        }

        let client = Self {
            config,
            child: Arc::new(Mutex::new(child)),
            stdin_tx,
            pending,
            seq: AtomicU64::new(1),
        };

        client.initialize().await?;
        Ok(client)
    }

    async fn initialize(&self) -> Result<()> {
        let init_params = serde_json::json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {
                "name": "fero",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        let _ = self.request("initialize", init_params).await?;

        let notif = JsonRpcNotification::new("notifications/initialized", serde_json::json!({}));
        let json = serde_json::to_string(&notif)?;
        self.stdin_tx
            .send(json)
            .map_err(|_| CoreError::Mcp("MCP stdin closed during initialized".into()))?;
        Ok(())
    }

    /// Check whether the underlying child process is still alive.
    pub async fn is_alive(&self) -> bool {
        let mut child = self.child.lock().await;
        matches!(child.try_wait(), Ok(None))
    }

    /// Discover all tools offered by this MCP server (`tools/list`).
    pub async fn list_tools(&self) -> Result<Vec<McpToolInfo>> {
        let val = self.request("tools/list", serde_json::json!({})).await?;
        let tools_val = val
            .get("tools")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let tools: Vec<McpToolInfo> = serde_json::from_value(tools_val)
            .map_err(|e| CoreError::Mcp(format!("invalid tools/list response: {e}")))?;
        Ok(tools)
    }

    /// Invoke a tool on this MCP server (`tools/call`).
    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<Value> {
        self.request(
            "tools/call",
            serde_json::json!({
                "name": name,
                "arguments": arguments,
            }),
        )
        .await
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id_num = self.seq.fetch_add(1, Ordering::Relaxed);
        let id = RpcId::from_counter(id_num);
        let key = id.to_string();
        let req = JsonRpcRequest::new(id, method, params);
        let json = serde_json::to_string(&req)?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(key.clone(), tx);

        if self.stdin_tx.send(json).is_err() {
            self.pending.lock().await.remove(&key);
            return Err(CoreError::Mcp(format!(
                "MCP server '{}' stdin closed",
                self.config.name
            )));
        }

        let timeout = Duration::from_millis(self.config.timeout_ms);
        let resp = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => {
                return Err(CoreError::Mcp(format!(
                    "MCP server '{}' closed connection during '{method}'",
                    self.config.name
                )))
            }
            Err(_) => {
                self.pending.lock().await.remove(&key);
                return Err(CoreError::Mcp(format!(
                    "MCP server '{}' timed out on '{method}' after {} ms",
                    self.config.name, self.config.timeout_ms
                )));
            }
        };

        if let Some(err) = resp.error {
            return Err(CoreError::Mcp(format!(
                "MCP '{}' error {}: {}",
                self.config.name, err.code, err.message
            )));
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }

    /// Forcefully terminate the MCP server child process cleanly.
    pub async fn shutdown(&self) {
        let mut child = self.child.lock().await;
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}
