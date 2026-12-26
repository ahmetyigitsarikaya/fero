//! External MCP server bridge (stdio JSON-RPC 2.0).

pub mod client;
pub mod config;
pub mod manager;

pub use client::{McpClient, McpToolInfo};
pub use config::{load_mcp_servers, resolve_declared_env, McpServerConfig};
pub use manager::{McpManager, McpServerStatus};
