//! Core error types with `thiserror` for library boundaries.

use fero_protocol::RpcError;
use thiserror::Error;

/// Top-level error type for `fero-core` library code.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),

    #[error("TOML serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),

    #[error("UTF-8 conversion error: {0}")]
    Utf8(#[from] std::str::Utf8Error),

    #[error("Path error: {0}")]
    Path(String),

    #[error("Invalid parameters: {0}")]
    InvalidParams(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Capability not found: {0}")]
    CapabilityNotFound(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Sandbox timeout ({timeout_ms} ms): {detail}")]
    SandboxTimeout { timeout_ms: u64, detail: String },

    #[error("Sandbox execution failed: {0}")]
    SandboxFailed(String),

    #[error("Agent busy: {0}")]
    AgentBusy(String),

    #[error("Invalid state transition: {current:?} -> {next:?}")]
    InvalidStateTransition {
        current: fero_protocol::state::AgentState,
        next: fero_protocol::state::AgentState,
    },

    #[error("Input request not found: {0}")]
    InputRequestNotFound(uuid::Uuid),

    #[error("Input already resolved: {0}")]
    InputAlreadyResolved(uuid::Uuid),

    #[error("LLM provider error: {0}")]
    LlmProvider(String),

    #[error("No LLM provider configured")]
    NoProvider,

    #[error("Transport error: {0}")]
    Transport(String),

    #[error("Hook execution error: {0}")]
    Hook(String),

    #[error("Automation error: {0}")]
    Automation(String),

    #[error("MCP error: {0}")]
    Mcp(String),

    #[error("JSON-RPC error: {0}")]
    JsonRpc(#[from] RpcError),

    #[error("UV binary not found (install with `pip install uv` or set UV_BIN)")]
    UvNotFound,

    #[error("UTF-8 path conversion failed: {0}")]
    PathUtf8(#[from] std::string::FromUtf8Error),

    #[error("Anyhow error: {0}")]
    Anyhow(#[from] anyhow::Error),
}

impl CoreError {
    /// Convert to a JSON-RPC error for transport layer.
    pub fn to_rpc_error(&self) -> RpcError {
        match self {
            Self::InvalidParams(m) => RpcError::invalid_params(m),
            Self::CapabilityNotFound(t) => RpcError::capability_not_found(t),
            Self::PermissionDenied(r) => RpcError::permission_denied(r),
            Self::SandboxTimeout { timeout_ms, detail } => RpcError::sandbox_timeout(*timeout_ms)
                .with_data(serde_json::json!({ "detail": detail })),
            Self::AgentBusy(d) => RpcError::agent_busy(d),
            _ => RpcError::internal(self.to_string()),
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
