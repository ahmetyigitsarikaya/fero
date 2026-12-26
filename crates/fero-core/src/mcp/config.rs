//! MCP server configuration loader with 4-tier precedence and safe `${ENV_VAR}` resolution.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fero_protocol::CapabilitySource;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const DEFAULT_MCP_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    pub source: CapabilitySource,
}

fn default_timeout_ms() -> u64 {
    DEFAULT_MCP_TIMEOUT_MS
}

#[derive(Debug, Deserialize)]
struct RawMcpFile {
    #[serde(rename = "mcpServers", default)]
    mcp_servers: HashMap<String, RawMcpEntry>,
}

#[derive(Debug, Deserialize)]
struct RawMcpEntry {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
    #[serde(default)]
    disabled: bool,
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
}

/// Load `mcpServers` from `.fero/mcp.json`, `.agent/mcp.json`, `~/.fero/mcp.json`, `~/.agent/mcp.json`
/// in precedence order (`ProjectFero` > `ProjectAgent` > `GlobalFero` > `GlobalAgent`).
pub fn load_mcp_servers(project_root: &Path) -> Result<HashMap<String, McpServerConfig>> {
    let mut roots: Vec<(PathBuf, CapabilitySource)> = vec![
        (
            project_root.join(".fero").join("mcp.json"),
            CapabilitySource::ProjectFero,
        ),
        (
            project_root.join(".agent").join("mcp.json"),
            CapabilitySource::ProjectAgent,
        ),
    ];

    if let Some(home) = crate::config::resolve_fero_home() {
        roots.push((
            home.join(".fero").join("mcp.json"),
            CapabilitySource::GlobalFero,
        ));
        roots.push((
            home.join(".agent").join("mcp.json"),
            CapabilitySource::GlobalAgent,
        ));
    }

    let mut merged: HashMap<String, McpServerConfig> = HashMap::new();
    for (path, source) in roots {
        if !path.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&path)?;
        let parsed: RawMcpFile = serde_json::from_str(&raw)
            .map_err(|e| CoreError::Config(format!("invalid {}: {e}", path.display())))?;

        for (name, entry) in parsed.mcp_servers {
            // Higher-precedence root wins if already present
            if merged.contains_key(&name) {
                continue;
            }
            merged.insert(
                name.clone(),
                McpServerConfig {
                    name,
                    command: entry.command,
                    args: entry.args,
                    env: entry.env,
                    disabled: entry.disabled,
                    timeout_ms: entry.timeout_ms.max(100),
                    source,
                },
            );
        }
    }

    Ok(merged)
}

/// Resolve `${ENV_VAR}` placeholders in a server's explicit `env` map safely
/// without leaking any undeclared host environment variables.
pub fn resolve_declared_env(raw_env: &HashMap<String, String>) -> HashMap<String, String> {
    let mut resolved = HashMap::new();
    for (key, val) in raw_env {
        if let Some(var_name) = val.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
            if let Ok(host_val) = std::env::var(var_name.trim()) {
                resolved.insert(key.clone(), host_val);
            }
        } else {
            resolved.insert(key.clone(), val.clone());
        }
    }
    resolved
}
