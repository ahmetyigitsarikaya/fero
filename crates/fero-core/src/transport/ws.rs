//! WebSocket server for TUI/GUI/Voice clients.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::Context;
use axum::{
    extract::{ws::WebSocket, ws::WebSocketUpgrade, State},
    response::IntoResponse,
    routing::get,
    Router,
};
use fero_protocol::{EventEnvelope, JsonRpcRequest};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};
use tokio::time::{interval, Duration};
use tracing::{debug, info, warn};

use crate::error::Result;
use crate::transport::handler::JsonRpcDispatcher;

/// Shared state for WebSocket connections.
#[derive(Clone)]
struct WsState {
    dispatcher: Arc<JsonRpcDispatcher>,
    event_tx: broadcast::Sender<EventEnvelope>,
    connections: Arc<RwLock<HashMap<usize, mpsc::UnboundedSender<EventEnvelope>>>>,
}

/// WebSocket server.
pub struct WsServer {
    port: u16,
    bound_port: Option<u16>,
    dispatcher: Arc<JsonRpcDispatcher>,
    event_tx: broadcast::Sender<EventEnvelope>,
    connections: Arc<RwLock<HashMap<usize, mpsc::UnboundedSender<EventEnvelope>>>>,
}

impl WsServer {
    pub fn new(port: u16, dispatcher: Arc<JsonRpcDispatcher>) -> Self {
        let (event_tx, _) = broadcast::channel(4096);
        Self {
            port,
            bound_port: None,
            dispatcher,
            event_tx,
            connections: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Get a broadcaster for forwarding daemon events to all WS clients.
    pub fn broadcaster(&self) -> broadcast::Sender<EventEnvelope> {
        self.event_tx.clone()
    }

    pub fn bound_port(&self) -> Option<u16> {
        self.bound_port
    }

    /// Start the WebSocket server.
    pub async fn start(&mut self) -> Result<()> {
        let state = WsState {
            dispatcher: self.dispatcher.clone(),
            event_tx: self.event_tx.clone(),
            connections: self.connections.clone(),
        };

        let app = Router::new()
            .route("/ws", get(ws_handler))
            .with_state(state);

        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .with_context(|| format!("bind ws to {}", addr))?;
        let actual = listener
            .local_addr()
            .with_context(|| "read bound websocket address")?;
        self.bound_port = Some(actual.port());

        info!("WebSocket server listening on {}", actual);

        tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, app).await {
                warn!("WebSocket server exited with error: {err}");
            }
        });

        // Cleanup stale connections periodically
        let conns = self.connections.clone();
        tokio::spawn(async move {
            let mut interval = interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                let mut guard = conns.write().await;
                guard.retain(|_, tx| !tx.is_closed());
            }
        });

        Ok(())
    }
}

async fn ws_handler(
    headers: axum::http::HeaderMap,
    ws: WebSocketUpgrade,
    State(state): State<WsState>,
) -> impl IntoResponse {
    if let Some(origin) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        if !is_allowed_local_origin(origin) {
            return axum::http::StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.on_upgrade(move |socket| handle_socket(socket, state))
        .into_response()
}

fn is_allowed_local_origin(origin: &str) -> bool {
    let lower = origin.to_ascii_lowercase();
    lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
        || lower == "tauri://localhost"
        || lower.starts_with("http://localhost:")
        || lower == "http://localhost"
        || lower.starts_with("http://127.0.0.1:")
        || lower == "http://127.0.0.1"
        || lower.starts_with("http://[::1]:")
}

async fn handle_socket(socket: WebSocket, state: WsState) {
    // Generate connection ID without rand crate
    static CONN_COUNTER: AtomicUsize = AtomicUsize::new(0);
    let conn_id = CONN_COUNTER.fetch_add(1, Ordering::Relaxed);
    debug!("WS client connected: {}", conn_id);

    // Split the socket into sender and receiver
    let (ws_sender, ws_receiver) = socket.split();
    let ws_sender = Arc::new(Mutex::new(ws_sender));

    // Channel for forwarding events to this client
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<EventEnvelope>();

    // Register connection
    state
        .connections
        .write()
        .await
        .insert(conn_id, event_tx.clone());

    // Subscribe to daemon events
    let mut event_sub = state.event_tx.subscribe();

    // Spawn task to forward daemon events to this client (tolerate broadcast lag without dropping WS)
    let forward_task = tokio::spawn(async move {
        loop {
            match event_sub.recv().await {
                Ok(env) => {
                    if event_tx.send(env).is_err() {
                        break; // Client disconnected
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Handle incoming messages from client
    let ws_sender_recv = ws_sender.clone();
    let dispatcher = state.dispatcher.clone();
    let recv_task = tokio::spawn(async move {
        let mut ws_receiver = ws_receiver;
        while let Some(msg) = ws_receiver.next().await {
            match msg {
                Ok(axum::extract::ws::Message::Text(text)) => {
                    if let Ok(req) = serde_json::from_str::<JsonRpcRequest>(&text) {
                        let dispatcher = dispatcher.clone();
                        let ws_sender_task = ws_sender_recv.clone();
                        tokio::spawn(async move {
                            let resp = dispatcher.dispatch(req).await;
                            if let Ok(json) = serde_json::to_string(&resp) {
                                let mut sender = ws_sender_task.lock().await;
                                let _ = sender
                                    .send(axum::extract::ws::Message::Text(json.into()))
                                    .await;
                            }
                        });
                    }
                }
                Ok(axum::extract::ws::Message::Close(_)) => break,
                Ok(_) => {} // Ignore binary/ping/pong
                Err(e) => {
                    warn!("WS error: {}", e);
                    break;
                }
            }
        }
    });

    // Handle outgoing events to client
    let ws_sender_send = ws_sender.clone();
    let send_task = tokio::spawn(async move {
        while let Some(env) = event_rx.recv().await {
            if let Ok(json) = serde_json::to_string(&env) {
                let mut sender = ws_sender_send.lock().await;
                if sender
                    .send(axum::extract::ws::Message::Text(json.into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });

    // Wait for any task to finish (client disconnect), then abort siblings to avoid task leaks
    let mut forward_task = forward_task;
    let mut recv_task = recv_task;
    let mut send_task = send_task;
    tokio::select! {
        _ = &mut forward_task => {
            recv_task.abort();
            send_task.abort();
        }
        _ = &mut recv_task => {
            forward_task.abort();
            send_task.abort();
        }
        _ = &mut send_task => {
            forward_task.abort();
            recv_task.abort();
        }
    }

    // Cleanup
    state.connections.write().await.remove(&conn_id);
    debug!("WS client disconnected: {}", conn_id);
}
