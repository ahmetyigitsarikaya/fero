//! Permission profiles, gated action kinds and policy decisions.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Session-wide permission posture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionProfile {
    /// Read/AST only. Everything else requires explicit approval.
    #[default]
    Safe,
    /// Workspace writes + allowlisted read-only shell are automatic; risky actions ask.
    Dev,
    /// Fully autonomous; every action is allowed and a pre-action snapshot is recorded.
    Turbo,
}

impl PermissionProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Dev => "dev",
            Self::Turbo => "turbo",
        }
    }

    /// Uppercase badge used by the TUI header.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Safe => "[SAFE]",
            Self::Dev => "[DEV]",
            Self::Turbo => "[TURBO]",
        }
    }

    pub fn all() -> [Self; 3] {
        [Self::Safe, Self::Dev, Self::Turbo]
    }
}

impl fmt::Display for PermissionProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PermissionProfile {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "safe" => Ok(Self::Safe),
            "dev" => Ok(Self::Dev),
            "turbo" => Ok(Self::Turbo),
            other => Err(format!(
                "unknown permission profile '{other}' (expected safe | dev | turbo)"
            )),
        }
    }
}

/// Every externally visible action the permission gate evaluates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    ReadFile,
    AstQuery,
    WriteFileWorkspace,
    WriteFileExternal,
    RunShell,
    RunPythonTool,
    NetworkRequest,
    McpCall,
}

impl ActionKind {
    pub fn all() -> [Self; 8] {
        [
            Self::ReadFile,
            Self::AstQuery,
            Self::WriteFileWorkspace,
            Self::WriteFileExternal,
            Self::RunShell,
            Self::RunPythonTool,
            Self::NetworkRequest,
            Self::McpCall,
        ]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadFile => "read_file",
            Self::AstQuery => "ast_query",
            Self::WriteFileWorkspace => "write_file_workspace",
            Self::WriteFileExternal => "write_file_external",
            Self::RunShell => "run_shell",
            Self::RunPythonTool => "run_python_tool",
            Self::NetworkRequest => "network_request",
            Self::McpCall => "mcp_call",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read_file" => Some(Self::ReadFile),
            "ast_query" => Some(Self::AstQuery),
            "write_file_workspace" => Some(Self::WriteFileWorkspace),
            "write_file_external" => Some(Self::WriteFileExternal),
            "run_shell" => Some(Self::RunShell),
            "run_python_tool" => Some(Self::RunPythonTool),
            "network_request" => Some(Self::NetworkRequest),
            "mcp_call" => Some(Self::McpCall),
            _ => None,
        }
    }
}

/// Result of evaluating the permission matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PermissionDecision {
    Allow,
    RequireApproval,
    Deny { reason: String },
}

impl PermissionDecision {
    pub fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            reason: reason.into(),
        }
    }

    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_parsing_is_case_insensitive() {
        assert_eq!(
            "Safe".parse::<PermissionProfile>(),
            Ok(PermissionProfile::Safe)
        );
        assert_eq!(
            "DEV".parse::<PermissionProfile>(),
            Ok(PermissionProfile::Dev)
        );
        assert_eq!(
            "turbo".parse::<PermissionProfile>(),
            Ok(PermissionProfile::Turbo)
        );
        assert!("yolo".parse::<PermissionProfile>().is_err());
        assert_eq!(PermissionProfile::default(), PermissionProfile::Safe);
    }
}
