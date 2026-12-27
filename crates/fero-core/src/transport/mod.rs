//! Transport module: cross-platform IPC + WebSocket + JSON-RPC dispatcher.

mod chat_handlers;
pub mod handler;
pub mod ipc;
mod mcp_browser_handlers;
mod provider_handlers;
mod session_handlers;
mod settings_handlers;
mod swarm_handlers;
mod voice_interaction_handlers;
pub mod ws;

#[cfg(test)]
mod tests;

pub use handler::JsonRpcDispatcher;
pub use ipc::IpcServer;
pub use ws::WsServer;

use std::sync::Arc;
use std::time::Duration;

use fero_protocol::{WorkspaceConfig, DEFAULT_WS_PORT};
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::error::Result;

/// Grouped daemon components passed into transport startup.
#[derive(Clone)]
pub struct TransportComponents {
    pub config: WorkspaceConfig,
    pub storage: Arc<crate::storage::SqliteStore>,
    pub telemetry: Arc<crate::telemetry::TelemetryLogger>,
    pub registry: crate::registry::CapabilityRegistry,
    pub bus: crate::bus::EventBus,
    pub permission_gate: crate::permission::PermissionGate,
    pub sandbox: crate::sandbox::UvToolRunner,
    pub llm_router: crate::llm::ProviderRouter,
    pub state_machine: crate::state_machine::AgentRuntime,
    pub secret_vault: crate::permission::SecretVault,
    pub blackboard: crate::bus::Blackboard,
    pub ast_indexer: crate::ast::AstIndexer,
    pub mcp_manager: crate::mcp::McpManager,
    pub project_registry: crate::projects::ProjectRegistry,
    pub worktree_manager: crate::worktree::WorktreeManager,
    pub terminal_manager: crate::terminal::TerminalManager,
    pub browser_manager: crate::browser::BrowserManager,
    pub checkpoint_manager: crate::checkpoint::CheckpointManager,
    pub voice_manager: crate::voice::VoiceManager,
    pub interaction_manager: crate::interaction::InteractionManager,
    pub swarm_coordinator: crate::swarm::SwarmCoordinator,
    pub automation_engine: crate::automation::AutomationEngine,
}

/// Manages WebSocket and IPC transport servers.
pub struct TransportManager {
    config: WorkspaceConfig,
    dispatcher: Arc<JsonRpcDispatcher>,
    ws_server: Option<WsServer>,
    ipc_server: Option<IpcServer>,
    shutdown: CancellationToken,
    started_at: std::time::Instant,
}

impl TransportManager {
    pub fn new(config: WorkspaceConfig) -> Self {
        Self {
            config,
            dispatcher: Arc::new(JsonRpcDispatcher::new()),
            ws_server: None,
            ipc_server: None,
            shutdown: CancellationToken::new(),
            started_at: std::time::Instant::now(),
        }
    }

    /// Register all daemon JSON-RPC methods and return the dispatcher (useful for direct RPC tests).
    pub fn build_dispatcher(&self, components: &TransportComponents) -> Arc<JsonRpcDispatcher> {
        self.register_methods(components);
        self.dispatcher.clone()
    }

    pub async fn run_with_components(&mut self, components: TransportComponents) -> Result<()> {
        let config = components.config.clone();
        self.register_methods(&components);

        let ws_port = std::env::var("FERO_WS_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(DEFAULT_WS_PORT);

        let mut ws = WsServer::new(ws_port, self.dispatcher.clone());
        ws.start().await?;

        let workspace_root = std::path::Path::new(&config.project.root);
        let state_dir = std::path::Path::new(&config.project.state_dir);
        let ipc = IpcServer::new(self.dispatcher.clone(), workspace_root, state_dir);
        ipc.start().await?;

        let actual_ws_port = ws.bound_port().unwrap_or(ws_port);
        self.write_daemon_descriptor(actual_ws_port, ipc.endpoint())
            .await?;

        let mut event_rx = components.bus.subscribe();
        let ws_broadcast = ws.broadcaster();
        tokio::spawn(async move {
            loop {
                match event_rx.recv().await {
                    Ok(env) => {
                        let _ = ws_broadcast.send(env);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let _watcher = crate::registry::CapabilityWatcher::start_with_bus(
            workspace_root,
            Arc::new(components.registry.clone()),
            config.clone(),
            Some(components.bus.clone()),
        )
        .ok();

        let _ = components.registry.full_reindex(&config.project).await;
        let _ = components.swarm_coordinator.reconcile_on_startup().await;
        let _ = components.automation_engine.reload().await;
        // Auto-connect configured MCP servers (e.g. global agent-brain) in the background
        // so MCP tools are immediately available without blocking daemon startup.
        {
            let mcp_mgr = components.mcp_manager.clone();
            let bus = components.bus.clone();
            let agent_md = config.project.agent_md_path.clone();
            tokio::spawn(async move {
                if let Ok((_, counts)) = mcp_mgr.refresh_all().await {
                    let _ = bus
                        .emit(
                            None,
                            fero_protocol::DaemonEvent::CapabilityIndexUpdated {
                                total: counts.total,
                                skills: counts.skills,
                                python_tools: counts.python_tools,
                                mcp_tools: counts.mcp_tools,
                                slash_commands: counts.slash_commands,
                                automations: counts.automations,
                                agent_md_path: agent_md,
                            },
                        )
                        .await;
                }
            });
        }
        components
            .automation_engine
            .clone()
            .start_background(self.shutdown.clone());

        self.ws_server = Some(ws);
        self.ipc_server = Some(ipc);

        loop {
            tokio::select! {
                _ = sleep(Duration::from_secs(1)) => {}
                _ = self.shutdown.cancelled() => break,
            }
        }
        if let Some(watcher) = _watcher {
            let _ = watcher.stop().await;
        }
        let _ = components.worktree_manager.prune_orphans().await;
        components.terminal_manager.shutdown_all().await;
        components.mcp_manager.shutdown_all().await;
        Ok(())
    }

    fn register_methods(&self, components: &TransportComponents) {
        let dispatcher = self.dispatcher.clone();
        let started_at = self.started_at;
        let live_config = Arc::new(std::sync::RwLock::new(components.config.clone()));
        settings_handlers::register_settings_handlers(
            &dispatcher,
            components,
            &live_config,
            started_at,
        );
        mcp_browser_handlers::register_mcp_browser_handlers(&dispatcher, components, started_at);
        voice_interaction_handlers::register_voice_interaction_handlers(&dispatcher, components);
        provider_handlers::register_provider_handlers(&dispatcher, components, &self.shutdown);
        session_handlers::register_session_handlers(&dispatcher, components);
        chat_handlers::register_chat_handlers(&dispatcher, components);
        swarm_handlers::register_swarm_handlers(&dispatcher, components, &live_config);
        let _ = started_at;
    }

    async fn write_daemon_descriptor(&self, ws_port: u16, ipc_endpoint: &str) -> Result<()> {
        let final_path = std::path::Path::new(&self.config.project.daemon_file);
        if let Some(parent) = final_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
            if let Ok(mut entries) = tokio::fs::read_dir(parent).await {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("daemon.json.tmp.")
                    {
                        tokio::fs::remove_file(entry.path()).await.ok();
                    }
                }
            }
        }

        let descriptor = fero_protocol::DaemonStateFile {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            workspace_root: self.config.project.root.clone(),
            ws_url: format!("ws://127.0.0.1:{ws_port}/ws"),
            ipc_endpoint: ipc_endpoint.to_string(),
            started_at: chrono::Utc::now(),
        };
        let bytes = serde_json::to_vec_pretty(&descriptor)?;
        let temp_path =
            final_path.with_file_name(format!("daemon.json.tmp.{}", std::process::id()));

        tokio::fs::write(&temp_path, &bytes).await?;
        #[cfg(windows)]
        {
            if final_path.exists() {
                tokio::fs::remove_file(final_path).await.ok();
            }
        }
        tokio::fs::rename(&temp_path, final_path).await?;
        Ok(())
    }
}
