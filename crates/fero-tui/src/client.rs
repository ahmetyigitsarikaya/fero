//! Thin async client for communicating with `fero-core` over WebSocket or local IPC.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fero_protocol::{EventEnvelope, JsonRpcRequest, JsonRpcResponse, RpcId};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// Thin WebSocket client for `fero-core` (one-shot RPC calls + discovery).
#[derive(Clone, Debug)]
pub struct FeroClient {
    url: String,
}

impl FeroClient {
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn default_url(port: u16) -> String {
        format!("ws://127.0.0.1:{}/ws", port)
    }

    /// Discover a running daemon from the workspace state file.
    pub async fn discover_state(
        workspace_root: &std::path::Path,
    ) -> anyhow::Result<Option<fero_protocol::DaemonStateFile>> {
        let state_path = workspace_root
            .join(".fero")
            .join("state")
            .join("daemon.json");
        if !state_path.exists() {
            return Ok(None);
        }
        let bytes = tokio::fs::read(&state_path).await?;
        let state = match serde_json::from_slice::<fero_protocol::DaemonStateFile>(&bytes) {
            Ok(state) => state,
            Err(_) => {
                tokio::fs::remove_file(&state_path).await.ok();
                return Ok(None);
            }
        };
        Ok(Some(state))
    }

    /// Connect and call a JSON-RPC method once with a bounded timeout.
    pub async fn call(&self, method: &str, params: Value) -> anyhow::Result<JsonRpcResponse> {
        self.call_with_timeout(method, params, Duration::from_secs(10))
            .await
    }

    /// Connect and call a JSON-RPC method with a custom timeout.
    pub async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<JsonRpcResponse> {
        let connect = tokio::time::timeout(
            timeout.min(Duration::from_secs(5)),
            connect_async(&self.url),
        )
        .await
        .map_err(|_| anyhow::anyhow!("WebSocket connect timeout"))?;
        let (mut ws, _) = connect?;

        let request = JsonRpcRequest::new(RpcId::String("tui-1".into()), method, params);
        let json = serde_json::to_string(&request)?;
        ws.send(Message::Text(json.into())).await?;

        let receive = tokio::time::timeout(timeout, async {
            while let Some(msg) = ws.next().await {
                if let Ok(Message::Text(text)) = msg {
                    if let Ok(response) = serde_json::from_str::<JsonRpcResponse>(&text) {
                        return Ok::<JsonRpcResponse, anyhow::Error>(response);
                    }
                }
            }
            Err(anyhow::anyhow!("connection closed without response"))
        })
        .await
        .map_err(|_| anyhow::anyhow!("WebSocket response timeout"))?;

        receive
    }

    /// Open a persistent full-duplex WebSocket session for concurrent RPCs and live event streaming.
    pub async fn connect_session(
        &self,
    ) -> anyhow::Result<(FeroSessionClient, mpsc::UnboundedReceiver<EventEnvelope>)> {
        FeroSessionClient::connect(&self.url).await
    }

    /// Send a JSON-RPC request on a dedicated WebSocket and collect event notifications until a response id arrives.
    pub async fn call_collect_events(
        &self,
        method: &str,
        params: Value,
    ) -> anyhow::Result<(JsonRpcResponse, Vec<EventEnvelope>)> {
        let (mut ws, _) = connect_async(&self.url).await?;
        let request = JsonRpcRequest::new(RpcId::String("tui-events-1".into()), method, params);
        ws.send(Message::Text(serde_json::to_string(&request)?.into()))
            .await?;

        let mut events = Vec::new();
        while let Some(message) = ws.next().await {
            if let Ok(Message::Text(text)) = message {
                if let Ok(response) = serde_json::from_str::<JsonRpcResponse>(&text) {
                    return Ok((response, events));
                }
                if let Ok(envelope) = serde_json::from_str::<EventEnvelope>(&text) {
                    events.push(envelope);
                }
            }
        }
        Err(anyhow::anyhow!("connection closed before response"))
    }

    /// Connect to the native Windows named pipe endpoint with brief retry/backoff.
    #[cfg(windows)]
    pub async fn call_named_pipe(
        endpoint: &str,
        method: &str,
        params: Value,
    ) -> anyhow::Result<JsonRpcResponse> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::windows::named_pipe::ClientOptions;

        let mut last_error = None;
        let mut client = None;
        for delay_ms in [50, 100, 200, 400] {
            match ClientOptions::new().open(endpoint) {
                Ok(stream) => {
                    client = Some(stream);
                    break;
                }
                Err(error) => {
                    last_error = Some(error);
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
        }

        let mut stream = client.ok_or_else(|| {
            anyhow::anyhow!(
                "named pipe unavailable: {}",
                last_error
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "unknown error".into())
            )
        })?;

        let request = JsonRpcRequest::new(RpcId::String("tui-pipe-1".into()), method, params);
        let line = serde_json::to_string(&request)?;
        stream.write_all(format!("{line}\n").as_bytes()).await?;
        stream.flush().await?;

        let mut reader = BufReader::new(stream);
        let mut response_line = String::new();
        reader.read_line(&mut response_line).await?;
        Ok(serde_json::from_str::<JsonRpcResponse>(
            response_line.trim(),
        )?)
    }
}

/// Persistent full-duplex WebSocket client for live TUI and streaming CLI execution.
#[derive(Clone)]
pub struct FeroSessionClient {
    outbound_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>>,
    seq: Arc<AtomicU64>,
}

impl FeroSessionClient {
    pub async fn connect(
        url: &str,
    ) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<EventEnvelope>)> {
        let (ws, _) = tokio::time::timeout(Duration::from_secs(5), connect_async(url))
            .await
            .map_err(|_| anyhow::anyhow!("WebSocket connect timeout"))??;
        let (mut writer, mut reader) = ws.split();

        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<String>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<EventEnvelope>();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<JsonRpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        tokio::spawn(async move {
            while let Some(text) = outbound_rx.recv().await {
                if writer.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
        });

        let pending_reader = pending.clone();
        tokio::spawn(async move {
            while let Some(msg) = reader.next().await {
                match msg {
                    Ok(Message::Text(text)) => {
                        if let Ok(resp) = serde_json::from_str::<JsonRpcResponse>(&text) {
                            let key = resp.id.to_string();
                            if let Some(tx) = pending_reader.lock().await.remove(&key) {
                                let _ = tx.send(resp);
                            }
                        } else if let Ok(env) = serde_json::from_str::<EventEnvelope>(&text) {
                            let _ = event_tx.send(env);
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
        });

        Ok((
            Self {
                outbound_tx,
                pending,
                seq: Arc::new(AtomicU64::new(1)),
            },
            event_rx,
        ))
    }

    pub async fn call(&self, method: &str, params: Value) -> anyhow::Result<JsonRpcResponse> {
        let id_num = self.seq.fetch_add(1, Ordering::Relaxed);
        let id = RpcId::from_counter(id_num);
        let key = id.to_string();
        let request = JsonRpcRequest::new(id, method, params);
        let json = serde_json::to_string(&request)?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(key.clone(), tx);

        if self.outbound_tx.send(json).is_err() {
            self.pending.lock().await.remove(&key);
            anyhow::bail!("WebSocket connection closed");
        }

        match tokio::time::timeout(Duration::from_secs(15), rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => anyhow::bail!("WebSocket connection dropped while awaiting {method}"),
            Err(_) => {
                self.pending.lock().await.remove(&key);
                anyhow::bail!("RPC timeout waiting for {method}")
            }
        }
    }
}
