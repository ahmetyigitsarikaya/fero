use serde::{Deserialize, Deserializer, Serialize};

/// Lenient deserializer accepting `Vec<String>`, a single `String`, or `null`/missing.
fn deserialize_string_or_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StringOrVec {
        Vec(Vec<String>),
        One(String),
        Null,
    }

    match Option::<StringOrVec>::deserialize(deserializer)? {
        Some(StringOrVec::Vec(v)) => Ok(v),
        Some(StringOrVec::One(s)) => {
            if s.trim().is_empty() {
                Ok(Vec::new())
            } else {
                Ok(vec![s])
            }
        }
        Some(StringOrVec::Null) | None => Ok(Vec::new()),
    }
}

/// Shared interface contract produced during planning and injected into Swarm workers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractSpec {
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub api_routes: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub response_shapes: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub db_schema_notes: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub dom_ids_and_classes: Vec<String>,
}

/// One DAG task inside a structured `PlanDocument`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTaskSpec {
    pub id: String,
    pub title: String,
    /// Specialist role: `backend`, `frontend`, `tester`, `verify`, `architect`, `coder`, `reviewer`, `explorer`, `researcher`.
    pub role: String,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub owned_paths: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub depends_on: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub acceptance_criteria: Vec<String>,
    #[serde(default = "default_task_status")]
    pub status: String,
    /// When false (default), `tester` tasks automatically depend on all code-producing tasks.
    #[serde(default)]
    pub tdd_first: bool,
    /// 1-indexed wave number assigned by the Wave-Gated DAG normalizer.
    #[serde(default)]
    pub wave: u32,
}

/// Declarative capability tag for modular `ToolProvider` registration and role filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityTag {
    FsRead,
    FsWrite,
    CodeSearch,
    Shell,
    HttpProbe,
    Timing,
    Planning,
    SubAgentControl,
    Memory,
    WebBrowse,
    Mcp,
    DesktopInteraction,
}

impl CapabilityTag {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FsRead => "fs_read",
            Self::FsWrite => "fs_write",
            Self::CodeSearch => "code_search",
            Self::Shell => "shell",
            Self::HttpProbe => "http_probe",
            Self::Timing => "timing",
            Self::Planning => "planning",
            Self::SubAgentControl => "sub_agent_control",
            Self::Memory => "memory",
            Self::WebBrowse => "web_browse",
            Self::Mcp => "mcp",
            Self::DesktopInteraction => "desktop_interaction",
        }
    }
}

/// Live lifecycle phase of a Swarm sub-agent worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubAgentPhase {
    Queued,
    Running,
    WaitingOnTool,
    Verifying,
    Completed,
    Failed,
    TimedOut,
    Cancelled,
}

/// Structured handoff report submitted by a sub-agent via `finish_subtask`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtaskReport {
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub files_modified: Vec<String>,
    #[serde(default)]
    pub commands_verified: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_for_next_wave: Option<String>,
}

/// Live wave execution state broadcast to GUI/TUI for Wave 1 -> Wave 2 -> Wave 3 rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaveState {
    pub wave_index: u32,
    pub status: String,
    #[serde(default)]
    pub task_ids: Vec<String>,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_summary: Option<String>,
}

/// Telemetry emitted when a worker encounters a non-zero shell exit and enters self-repair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellRetryTelemetry {
    pub command: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub consecutive_failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_hint: Option<String>,
    #[serde(default)]
    pub aborted: bool,
}

fn default_task_status() -> String {
    "pending".to_string()
}

/// Structured plan & contract schema bridging Plan Mode and Swarm v2 DAG execution.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDocument {
    #[serde(default)]
    pub plan_id: String,
    #[serde(default)]
    pub goal: String,
    /// `"direct"` or `"auto_plan"`.
    #[serde(default = "default_complexity")]
    pub complexity: String,
    #[serde(default)]
    pub contract: ContractSpec,
    #[serde(default)]
    pub tasks: Vec<PlanTaskSpec>,
    #[serde(default, deserialize_with = "deserialize_string_or_vec")]
    pub verification_commands: Vec<String>,
    #[serde(default)]
    pub updated_at: String,
}

fn default_complexity() -> String {
    "auto_plan".to_string()
}

/// Single check outcome within `VerificationGateResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationCheckItem {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// Outcome of the mandatory verification gate executed by `finish_task`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationGateResult {
    pub passed: bool,
    pub summary: String,
    #[serde(default)]
    pub checks: Vec<VerificationCheckItem>,
}
