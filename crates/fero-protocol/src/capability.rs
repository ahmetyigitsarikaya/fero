//! Unified capability model shared by skills, Python tools, MCP tools, slash commands and automations.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What kind of capability an entry describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    Skill,
    PythonTool,
    McpTool,
    SlashCommand,
    Automation,
}

impl CapabilityKind {
    /// Stable lowercase identifier used in canonical ids and SQLite rows.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::PythonTool => "python_tool",
            Self::McpTool => "mcp_tool",
            Self::SlashCommand => "slash_command",
            Self::Automation => "automation",
        }
    }

    /// Parse the stable identifier back into a kind.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "skill" => Some(Self::Skill),
            "python_tool" => Some(Self::PythonTool),
            "mcp_tool" => Some(Self::McpTool),
            "slash_command" => Some(Self::SlashCommand),
            "automation" => Some(Self::Automation),
            _ => None,
        }
    }

    /// Human-friendly label for tables and TUI output.
    pub fn label(self) -> &'static str {
        match self {
            Self::Skill => "Skill",
            Self::PythonTool => "Python Tool",
            Self::McpTool => "MCP Server",
            Self::SlashCommand => "Slash Command",
            Self::Automation => "Automation",
        }
    }
}

/// Where a capability was discovered. Declaration order encodes conflict precedence:
/// project `.fero/` > project `.agent/` > global `~/.fero/` > global `~/.agent/` > builtin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySource {
    ProjectFero,
    ProjectAgent,
    GlobalFero,
    GlobalAgent,
    Builtin,
}

impl CapabilitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProjectFero => "project_fero",
            Self::ProjectAgent => "project_agent",
            Self::GlobalFero => "global_fero",
            Self::GlobalAgent => "global_agent",
            Self::Builtin => "builtin",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "project_fero" => Some(Self::ProjectFero),
            "project_agent" => Some(Self::ProjectAgent),
            "global_fero" => Some(Self::GlobalFero),
            "global_agent" => Some(Self::GlobalAgent),
            "builtin" => Some(Self::Builtin),
            _ => None,
        }
    }

    /// Lower value wins when two sources declare the same capability name.
    pub fn precedence(self) -> u8 {
        match self {
            Self::ProjectFero => 0,
            Self::ProjectAgent => 1,
            Self::GlobalFero => 2,
            Self::GlobalAgent => 3,
            Self::Builtin => 4,
        }
    }

    /// Short label for `AGENT.md` and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            Self::ProjectFero => ".fero",
            Self::ProjectAgent => ".agent",
            Self::GlobalFero => "~/.fero",
            Self::GlobalAgent => "~/.agent",
            Self::Builtin => "builtin",
        }
    }
}

/// A single discoverable capability. Every capability kind registers with this identical shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    /// Unique canonical key, e.g. `skill:workspace-architect`.
    pub id: String,
    /// Short identifier, e.g. `workspace-architect`.
    pub name: String,
    pub kind: CapabilityKind,
    pub source: CapabilitySource,
    /// One-line description placed in `AGENT.md`.
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Relative or absolute path to `SKILL.md` / `.py` / `.toml` / `mcp.json`.
    #[serde(default)]
    pub entrypoint_path: String,
    /// JSON Schema for tools / MCP servers when known.
    #[serde(default)]
    pub input_schema: Option<Value>,
    /// Explicit secret allowlist for the `SecretVault`.
    #[serde(default)]
    pub required_env: Vec<String>,
    /// SHA-256 hex digest of the entrypoint, used for incremental re-indexing.
    #[serde(default)]
    pub content_hash: String,
}

impl CapabilityDescriptor {
    /// Canonical id for a `(kind, name)` pair.
    pub fn canonical_id(kind: CapabilityKind, name: &str) -> String {
        format!("{}:{}", kind.as_str(), name)
    }
}

/// Aggregate counts returned by `daemon.health` and `registry.reindex`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityCounts {
    pub skills: usize,
    pub python_tools: usize,
    pub mcp_tools: usize,
    pub slash_commands: usize,
    pub automations: usize,
    pub total: usize,
}

impl CapabilityCounts {
    /// Tally a slice of descriptors into per-kind counts.
    pub fn from_descriptors(descriptors: &[CapabilityDescriptor]) -> Self {
        let mut counts = Self::default();
        for descriptor in descriptors {
            match descriptor.kind {
                CapabilityKind::Skill => counts.skills += 1,
                CapabilityKind::PythonTool => counts.python_tools += 1,
                CapabilityKind::McpTool => counts.mcp_tools += 1,
                CapabilityKind::SlashCommand => counts.slash_commands += 1,
                CapabilityKind::Automation => counts.automations += 1,
            }
        }
        counts.total = descriptors.len();
        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_matches_drop_in_order() {
        assert!(
            CapabilitySource::ProjectFero.precedence()
                < CapabilitySource::ProjectAgent.precedence()
        );
        assert!(
            CapabilitySource::ProjectAgent.precedence() < CapabilitySource::GlobalFero.precedence()
        );
        assert!(
            CapabilitySource::GlobalFero.precedence() < CapabilitySource::GlobalAgent.precedence()
        );
        assert!(
            CapabilitySource::GlobalAgent.precedence() < CapabilitySource::Builtin.precedence()
        );
    }

    #[test]
    fn kind_strings_roundtrip() {
        for kind in [
            CapabilityKind::Skill,
            CapabilityKind::PythonTool,
            CapabilityKind::McpTool,
            CapabilityKind::SlashCommand,
            CapabilityKind::Automation,
        ] {
            assert_eq!(CapabilityKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(
            CapabilityDescriptor::canonical_id(CapabilityKind::Skill, "x"),
            "skill:x"
        );
    }
}
