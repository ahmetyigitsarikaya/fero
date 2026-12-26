//! Supervised MCP server manager: lazy connect, auto-reconnect, FTS5 registration, and clean teardown.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use fero_protocol::{CapabilityCounts, CapabilityDescriptor, CapabilityKind, ProjectMetadata};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::RwLock;

use crate::error::{CoreError, Result};
use crate::mcp::client::{McpClient, McpToolInfo};
use crate::mcp::config::{load_mcp_servers, McpServerConfig};
use crate::permission::SecretVault;
use crate::registry::CapabilityRegistry;
use crate::storage::SqliteStore;

#[derive(Debug, Clone, Serialize)]
pub struct McpServerStatus {
    pub name: String,
    pub command: String,
    pub disabled: bool,
    pub connected: bool,
    pub source: String,
    pub tool_count: usize,
}

#[derive(Clone)]
pub struct McpManager {
    project: ProjectMetadata,
    storage: Arc<SqliteStore>,
    registry: CapabilityRegistry,
    vault: SecretVault,
    clients: Arc<RwLock<HashMap<String, Arc<McpClient>>>>,
    tools_cache: Arc<RwLock<HashMap<String, Vec<McpToolInfo>>>>,
}

impl McpManager {
    pub fn new(
        project: ProjectMetadata,
        storage: Arc<SqliteStore>,
        registry: CapabilityRegistry,
        vault: SecretVault,
    ) -> Self {
        Self {
            project,
            storage,
            registry,
            vault,
            clients: Arc::new(RwLock::new(HashMap::new())),
            tools_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn workspace_root(&self) -> PathBuf {
        PathBuf::from(&self.project.root)
    }

    /// Ensure an enabled server is connected (reconnecting if its child process exited).
    async fn ensure_connected(&self, cfg: &McpServerConfig) -> Result<Arc<McpClient>> {
        if let Some(existing) = self.clients.read().await.get(&cfg.name).cloned() {
            if existing.is_alive().await {
                return Ok(existing);
            }
        }

        let client =
            Arc::new(McpClient::connect(cfg.clone(), &self.workspace_root(), &self.vault).await?);
        self.clients
            .write()
            .await
            .insert(cfg.name.clone(), client.clone());
        Ok(client)
    }

    /// Connect to all enabled MCP servers, discover tools, register them into SQLite + FTS5,
    /// and return updated capability counts.
    pub async fn refresh_all(&self) -> Result<(Vec<McpServerStatus>, CapabilityCounts)> {
        let servers = load_mcp_servers(&self.workspace_root())?;
        let mut statuses = Vec::new();

        // Remove stale McpTool rows before re-registering live discovered tools
        let existing_mcp = self
            .storage
            .list_capabilities(Some(CapabilityKind::McpTool), None)
            .await?;
        for cap in existing_mcp {
            if cap.id.starts_with("mcp:") {
                self.storage.delete_capability(&cap.id).await?;
            }
        }

        let mut names: Vec<String> = servers.keys().cloned().collect();
        names.sort();

        for name in names {
            let cfg = &servers[&name];
            if cfg.disabled {
                statuses.push(McpServerStatus {
                    name: cfg.name.clone(),
                    command: cfg.command.clone(),
                    disabled: true,
                    connected: false,
                    source: cfg.source.label().to_string(),
                    tool_count: 0,
                });
                continue;
            }

            let client = self.ensure_connected(cfg).await?;
            let tools = client.list_tools().await?;
            let tool_count = tools.len();

            for tool in &tools {
                let cap_name = format!("{}:{}", cfg.name, tool.name);
                let canonical_id = format!("mcp:{}:{}", cfg.name, tool.name);
                let descriptor = CapabilityDescriptor {
                    id: canonical_id,
                    name: cap_name,
                    kind: CapabilityKind::McpTool,
                    source: cfg.source,
                    summary: if tool.description.is_empty() {
                        format!("MCP tool {} from {}", tool.name, cfg.name)
                    } else {
                        tool.description.clone()
                    },
                    tags: vec!["mcp".into(), cfg.name.clone()],
                    entrypoint_path: format!("mcp://{}/{}", cfg.name, tool.name),
                    input_schema: tool.input_schema.clone(),
                    required_env: cfg.env.keys().cloned().collect(),
                    content_hash: format!("mcp-{}-{}", cfg.name, tool.name),
                };
                self.storage.upsert_capability(&descriptor).await?;
            }

            self.tools_cache
                .write()
                .await
                .insert(cfg.name.clone(), tools);

            statuses.push(McpServerStatus {
                name: cfg.name.clone(),
                command: cfg.command.clone(),
                disabled: false,
                connected: true,
                source: cfg.source.label().to_string(),
                tool_count,
            });
        }

        // Regenerate AGENT.md with newly discovered MCP tools included
        let all_caps = self.registry.list(None, None).await?;
        crate::registry::indexer::write_agent_md_from_descriptors(
            &self.project.agent_md_path,
            &all_caps,
        )
        .await?;

        let counts = self.storage.capability_count().await?;
        Ok((statuses, counts))
    }

    /// Return current status of all configured MCP servers.
    pub async fn status(&self) -> Result<Vec<McpServerStatus>> {
        let servers = load_mcp_servers(&self.workspace_root())?;
        let mut names: Vec<String> = servers.keys().cloned().collect();
        names.sort();

        // Snapshot clients and tool counts before awaiting `is_alive()` so read locks
        // are NEVER held across `.await`.
        let client_snapshot: Vec<(String, Option<Arc<McpClient>>, usize)> = {
            let clients = self.clients.read().await;
            let cache = self.tools_cache.read().await;
            names
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        clients.get(name).cloned(),
                        cache.get(name).map(Vec::len).unwrap_or(0),
                    )
                })
                .collect()
        };

        let mut out = Vec::new();
        for (name, client, tool_count) in client_snapshot {
            let Some(cfg) = servers.get(&name) else {
                continue;
            };
            let connected = match client {
                Some(c) => c.is_alive().await,
                None => false,
            };
            out.push(McpServerStatus {
                name: cfg.name.clone(),
                command: cfg.command.clone(),
                disabled: cfg.disabled,
                connected,
                source: cfg.source.label().to_string(),
                tool_count,
            });
        }
        Ok(out)
    }

    /// Detect whether an `agent-brain` / memory MCP server is connected and return its exact
    /// discovered tool names (never guessed or hardcoded).
    pub async fn brain_status(&self) -> fero_protocol::BrainMemoryStatus {
        let snapshot: Vec<(String, Option<Arc<McpClient>>, Vec<McpToolInfo>)> = {
            let clients = self.clients.read().await;
            let cache = self.tools_cache.read().await;
            cache
                .iter()
                .map(|(name, tools)| (name.clone(), clients.get(name).cloned(), tools.clone()))
                .collect()
        };

        for (server_name, client, tools) in snapshot {
            let name_l = server_name.to_ascii_lowercase();
            let has_brain_tool = tools.iter().any(|t| {
                let tl = t.name.to_ascii_lowercase();
                matches!(
                    tl.as_str(),
                    "search_memory"
                        | "save_memory"
                        | "list_memories"
                        | "get_memory"
                        | "recall_project"
                )
            });
            let looks_like_brain =
                name_l.contains("agent-brain") || name_l.contains("brain") || has_brain_tool;
            if !looks_like_brain {
                continue;
            }
            let alive = match client {
                Some(c) => c.is_alive().await,
                None => false,
            };
            if alive {
                let mut tool_names: Vec<String> = tools.into_iter().map(|t| t.name).collect();
                tool_names.sort();
                return fero_protocol::BrainMemoryStatus {
                    connected: true,
                    server_id: Some(server_name),
                    tools: tool_names,
                };
            }
        }

        fero_protocol::BrainMemoryStatus::default()
    }

    /// Call a tool on a configured MCP server (lazy-connecting if not yet started).
    pub async fn call_tool(&self, server: &str, tool: &str, arguments: Value) -> Result<Value> {
        let servers = load_mcp_servers(&self.workspace_root())?;
        let cfg = servers
            .get(server)
            .ok_or_else(|| CoreError::CapabilityNotFound(format!("MCP server '{server}'")))?;
        if cfg.disabled {
            return Err(CoreError::PermissionDenied(format!(
                "MCP server '{server}' is disabled"
            )));
        }

        let client = self.ensure_connected(cfg).await?;
        client.call_tool(tool, arguments).await
    }

    /// Terminate all live MCP server child processes cleanly.
    pub async fn shutdown_all(&self) {
        let clients: Vec<Arc<McpClient>> =
            self.clients.write().await.drain().map(|(_, c)| c).collect();
        for client in clients {
            client.shutdown().await;
        }
    }
}
