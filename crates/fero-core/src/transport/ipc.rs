//! Cross-platform local IPC: Unix Domain Socket (Unix) + Named Pipe (Windows).

#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use fero_protocol::{JsonRpcRequest, JsonRpcResponse};
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use tracing::{debug, info, warn};

use crate::error::Result;
use crate::transport::handler::JsonRpcDispatcher;

/// IPC server abstraction.
pub struct IpcServer {
    dispatcher: Arc<JsonRpcDispatcher>,
    ipc_endpoint: String,
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(windows)]
    pipe_name: String,
}

impl IpcServer {
    pub fn new(
        dispatcher: Arc<JsonRpcDispatcher>,
        workspace_root: &std::path::Path,
        _state_dir: &std::path::Path,
    ) -> Self {
        let hash = crate::config::workspace_hash(workspace_root);
        #[cfg(unix)]
        {
            let socket_path = _state_dir.join(format!("fero-{hash}.sock"));
            let ipc_endpoint = socket_path.to_string_lossy().to_string();
            Self {
                dispatcher,
                ipc_endpoint,
                socket_path,
            }
        }
        #[cfg(windows)]
        {
            let pipe_name = format!("fero-{hash}");
            let ipc_endpoint = format!(r"\\.\pipe\{pipe_name}");
            Self {
                dispatcher,
                ipc_endpoint,
                pipe_name,
            }
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.ipc_endpoint
    }

    /// Start the IPC server.
    pub async fn start(&self) -> Result<()> {
        #[cfg(unix)]
        {
            self.start_unix().await
        }
        #[cfg(windows)]
        {
            self.start_windows().await
        }
    }

    #[cfg(unix)]
    async fn start_unix(&self) -> Result<()> {
        use tokio::net::UnixListener;

        // Remove stale socket
        if self.socket_path.exists() {
            std::fs::remove_file(&self.socket_path).ok();
        }

        let listener = UnixListener::bind(&self.socket_path)
            .with_context(|| format!("bind unix socket {}", self.socket_path.display()))?;

        info!("IPC server listening on {}", self.socket_path.display());

        let dispatcher = self.dispatcher.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let dispatcher = dispatcher.clone();
                        tokio::spawn(async move {
                            handle_unix_connection(stream, dispatcher).await;
                        });
                    }
                    Err(e) => {
                        warn!("Unix socket accept error: {}", e);
                        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
                    }
                }
            }
        });

        Ok(())
    }

    #[cfg(windows)]
    async fn start_windows(&self) -> Result<()> {
        use tokio::net::windows::named_pipe::ServerOptions;

        let pipe_path = format!(r"\\.\pipe\{}", self.pipe_name);

        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_path)
            .with_context(|| format!("create named pipe {}", pipe_path))?;

        info!("IPC server listening on {}", pipe_path);

        let dispatcher = self.dispatcher.clone();
        tokio::spawn(async move {
            let mut server = server;
            loop {
                // NamedPipeServer::connect() returns Result<(), Error> and the server itself becomes the connected stream
                match server.connect().await {
                    Ok(()) => {
                        // Create the next instance BEFORE handing the connected server to a task.
                        let next = match ServerOptions::new()
                            .first_pipe_instance(false)
                            .create(&pipe_path)
                        {
                            Ok(next) => next,
                            Err(e) => {
                                warn!("Failed to create next pipe instance: {}", e);
                                break;
                            }
                        };

                        let dispatcher = dispatcher.clone();
                        tokio::spawn(async move {
                            handle_windows_connection(server, dispatcher).await;
                        });
                        server = next;
                    }
                    Err(e) => {
                        warn!("Named pipe connect error: {}", e);
                        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
                    }
                }
            }
        });

        Ok(())
    }
}

/// Handle a single Unix domain socket connection.
#[cfg(unix)]
async fn handle_unix_connection(
    stream: tokio::net::UnixStream,
    dispatcher: Arc<JsonRpcDispatcher>,
) {
    let (rd, mut wr) = stream.into_split();
    let mut reader = BufReader::new(rd);
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break, // EOF
            Ok(_) => {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }

                match serde_json::from_str::<JsonRpcRequest>(line) {
                    Ok(req) => {
                        let resp = dispatcher.dispatch(req).await;
                        if let Ok(json) = serde_json::to_string(&resp) {
                            if wr
                                .write_all(format!("{}\n", json).as_bytes())
                                .await
                                .is_err()
                            {
                                break;
                            }
                            if wr.flush().await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        debug!("Invalid JSON-RPC: {}", e);
                        let err = JsonRpcResponse::error(
                            fero_protocol::RpcId::String("parse-error".into()),
                            fero_protocol::RpcError::parse_error(e.to_string()),
                        );
                        if let Ok(json) = serde_json::to_string(&err) {
                            let _ = wr.write_all(format!("{}\n", json).as_bytes()).await;
                        }
                        break;
                    }
                }
            }
            Err(e) => {
                debug!("Unix socket read error: {}", e);
                break;
            }
        }
    }
}

/// Handle a single Windows named pipe connection.
#[cfg(windows)]
async fn handle_windows_connection(
    stream: tokio::net::windows::named_pipe::NamedPipeServer,
    dispatcher: Arc<JsonRpcDispatcher>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(_) => {
                let frame = line.trim();
                if frame.is_empty() {
                    continue;
                }
                match serde_json::from_str::<JsonRpcRequest>(frame) {
                    Ok(req) => {
                        let resp = dispatcher.dispatch(req).await;
                        if let Ok(json) = serde_json::to_string(&resp) {
                            if reader
                                .get_mut()
                                .write_all(format!("{}\n", json).as_bytes())
                                .await
                                .is_err()
                            {
                                break;
                            }
                            if reader.get_mut().flush().await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        debug!("Invalid JSON-RPC: {}", e);
                        let err = JsonRpcResponse::error(
                            fero_protocol::RpcId::String("parse-error".into()),
                            fero_protocol::RpcError::parse_error(e.to_string()),
                        );
                        if let Ok(json) = serde_json::to_string(&err) {
                            let _ = reader
                                .get_mut()
                                .write_all(format!("{}\n", json).as_bytes())
                                .await;
                        }
                        break;
                    }
                }
            }
            Err(e) => {
                debug!("Named pipe read error: {}", e);
                break;
            }
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use fero_protocol::{JsonRpcRequest, JsonRpcResponse, RpcId};
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn unique_pipe() -> String {
        format!(r"\\.\pipe\fero-test-{}", uuid::Uuid::new_v4())
    }

    #[tokio::test]
    async fn named_pipe_reconnect_and_profile_get() {
        let dispatcher = Arc::new(JsonRpcDispatcher::new());
        dispatcher.register("daemon.health", |_params| async move {
            Ok(json!({"status":"healthy"}))
        });
        dispatcher.register("profile.get", |_params| async move {
            Ok(json!({"profile":"safe"}))
        });

        let pipe = unique_pipe();
        let pipe_for_server = pipe.clone();
        let server_dispatcher = dispatcher.clone();

        tokio::spawn(async move {
            use tokio::net::windows::named_pipe::ServerOptions;
            let mut server = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&pipe_for_server)
                .unwrap();

            for _ in 0..2 {
                server.connect().await.unwrap();
                let next = ServerOptions::new()
                    .first_pipe_instance(false)
                    .create(&pipe_for_server)
                    .unwrap();
                let dispatcher = server_dispatcher.clone();
                tokio::spawn(async move {
                    handle_windows_connection(server, dispatcher).await;
                });
                server = next;
            }
        });

        for request_method in ["daemon.health", "profile.get"] {
            let mut connected = None;
            for _ in 0..20 {
                if let Ok(stream) =
                    tokio::net::windows::named_pipe::ClientOptions::new().open(&pipe)
                {
                    connected = Some(stream);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }

            let mut client = connected.unwrap();
            let req = JsonRpcRequest::new(
                RpcId::String(uuid::Uuid::new_v4().to_string()),
                request_method,
                json!({}),
            );
            client
                .write_all(format!("{}\n", serde_json::to_string(&req).unwrap()).as_bytes())
                .await
                .unwrap();
            client.flush().await.unwrap();

            let mut reader = BufReader::new(client);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let response: JsonRpcResponse = serde_json::from_str(line.trim()).unwrap();
            assert!(!response.is_error());
        }
    }
}
