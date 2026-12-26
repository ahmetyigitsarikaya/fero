//! Layer 3: Smart Tool & MCP Schema Diet (`ScopedToolProjector` + `SchemaCompactor`).
//!
//! Preserves 100% tool access (full parity) while deferring heavy unused tool groups
//! behind a <80-token micro-index + `enable_tool_group` + deterministic intent pre-router.

use std::collections::BTreeSet;

use fero_protocol::SessionKind;
use serde_json::{json, Value};

use crate::llm::types::LlmTool;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ToolGroup {
    Browser,
    DesktopInteraction,
    Swarm,
    Web,
    CodeSearch,
    Mcp,
    Skills,
}

impl ToolGroup {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "browser" | "web_browser" => Some(Self::Browser),
            "desktop" | "desktop_interaction" | "interaction" | "fi" => {
                Some(Self::DesktopInteraction)
            }
            "swarm" | "plan" | "agents" => Some(Self::Swarm),
            "web" | "http" | "search" => Some(Self::Web),
            "code" | "lsp" | "ast" | "code_search" => Some(Self::CodeSearch),
            "mcp" => Some(Self::Mcp),
            "skills" | "capabilities" => Some(Self::Skills),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::DesktopInteraction => "desktop",
            Self::Swarm => "swarm",
            Self::Web => "web",
            Self::CodeSearch => "code",
            Self::Mcp => "mcp",
            Self::Skills => "skills",
        }
    }
}

/// Manages active vs. deferred tool groups for a session without reducing capability parity.
#[derive(Debug, Clone, Default)]
pub struct ScopedToolProjector {
    pub session_kind: SessionKind,
    pub enabled_groups: BTreeSet<ToolGroup>,
    pub deferred_enabled: bool,
    pub schema_compaction: bool,
}

impl ScopedToolProjector {
    pub fn new(
        session_kind: &SessionKind,
        deferred_enabled: bool,
        schema_compaction: bool,
    ) -> Self {
        let mut enabled_groups = BTreeSet::new();
        if *session_kind == SessionKind::InteractionApp {
            enabled_groups.insert(ToolGroup::DesktopInteraction);
        }
        Self {
            session_kind: session_kind.clone(),
            enabled_groups,
            deferred_enabled,
            schema_compaction,
        }
    }

    /// Returns `true` when the prompt is a short greeting / chitchat with no file, code,
    /// command, or tool intent (< 6 words and no technical/action keywords).
    pub fn is_chitchat_prompt(prompt: &str) -> bool {
        let trimmed = prompt.trim();
        let word_count = trimmed.split_whitespace().count();
        if word_count == 0 || word_count >= 6 {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        const TECH_INDICATORS: &[&str] = &[
            ".",
            "/",
            "\\",
            ":",
            "_",
            "`",
            "file",
            "dosya",
            "kod",
            "code",
            "test",
            "bug",
            "fix",
            "hata",
            "error",
            "panic",
            "build",
            "run",
            "çalıştır",
            "git",
            "cargo",
            "npm",
            "node",
            "python",
            "rust",
            "tokio",
            "async",
            "deadlock",
            "mutex",
            "debug",
            "typescript",
            "react",
            "sql",
            "docker",
            "cargo",
            "npm",
            "node",
            "python",
            "browser",
            "tarayıcı",
            "ekran",
            "pencere",
            "tıkla",
            "masaüstü",
            "imleç",
            "skill",
            "yetenek",
            "mcp",
            "brain",
            "hafıza",
            "memory",
            "swarm",
            "plan",
            "subagent",
            "ajan",
            "proje",
            "ara",
            "search",
            "oku",
            "read",
            "yaz",
            "write",
            "edit",
            "düzenle",
            "sil",
            "delete",
            "lsp",
            "ast",
            "http",
            "api",
            "docs",
            "localhost",
            "sayfa",
            "screenshot",
            "symbol",
            "sembol",
            "definition",
            "refactor",
            "terminal",
        ];
        !TECH_INDICATORS.iter().any(|kw| lower.contains(kw))
    }

    /// Deterministic intent pre-router: activates relevant tool groups automatically
    /// from keywords in the user prompt so zero extra round-trips are wasted.
    pub fn pre_route_prompt(&mut self, prompt: &str) {
        if Self::is_chitchat_prompt(prompt) {
            return;
        }
        let lower = prompt.to_ascii_lowercase();
        if lower.contains("browser")
            || lower.contains("localhost:")
            || lower.contains("http://")
            || lower.contains("https://")
            || lower.contains("tarayıcı")
            || lower.contains("screenshot")
        {
            self.enabled_groups.insert(ToolGroup::Browser);
        }
        if self.session_kind == SessionKind::InteractionApp
            || lower.contains("ferointeraction")
            || lower.contains("masaüstü otomasyon")
            || lower.contains("fi_")
        {
            self.enabled_groups.insert(ToolGroup::DesktopInteraction);
        }
        if lower.contains("brain")
            || lower.contains("hafıza")
            || lower.contains("memory")
            || lower.contains("mcp")
        {
            self.enabled_groups.insert(ToolGroup::Mcp);
        }
        if lower.contains("skill") || lower.contains("yetenek") {
            self.enabled_groups.insert(ToolGroup::Skills);
        }
        if lower.contains("swarm") || lower.contains("create_plan") {
            self.enabled_groups.insert(ToolGroup::Swarm);
        }
        if lower.contains("internette ara")
            || lower.contains("web_search")
            || lower.contains("web_fetch")
            || lower.contains("web araması")
            || lower.contains("fetch https://")
            || lower.contains("fetch http://")
        {
            self.enabled_groups.insert(ToolGroup::Web);
        }
    }

    pub fn enable_group(&mut self, group_name: &str) -> bool {
        if let Some(g) = ToolGroup::parse(group_name) {
            self.enabled_groups.insert(g);
            true
        } else {
            false
        }
    }

    /// Project the full tool catalog into the active `LlmTool` list plus a <80-token
    /// micro-index string describing deferred groups.
    pub fn project(&self, all_tools: Vec<LlmTool>) -> (Vec<LlmTool>, Option<String>) {
        let mut browser_count = 0usize;
        let mut desktop_count = 0usize;
        let mut swarm_count = 0usize;
        let mut web_count = 0usize;
        let mut code_count = 0usize;
        let mut deferred_mcp_count = 0usize;
        let mut skills_count = 0usize;

        let mut active = Vec::with_capacity(all_tools.len().min(16) + 2);
        for mut tool in all_tools {
            let is_core = matches!(
                tool.name.as_str(),
                "read_file"
                    | "write_file"
                    | "edit_file"
                    | "grep_search"
                    | "glob_files"
                    | "run_shell"
                    | "run_terminal"
                    | "spawn_subagent"
                    | "enable_tool_group"
                    | "read_spill"
                    | "finish_task"
            );
            let is_browser = tool.name.starts_with("browser_");
            let is_desktop = tool.name.starts_with("fi_");
            let is_mcp = tool.name.starts_with("mcp__") || tool.name == "invoke_mcp_tool";
            let is_swarm = matches!(
                tool.name.as_str(),
                "spawn_subagents"
                    | "resume_subagent"
                    | "reassign_subagent"
                    | "steer_subagent"
                    | "cancel_subagent"
                    | "swarm_status"
                    | "blackboard_put"
                    | "blackboard_get"
                    | "create_plan"
                    | "update_plan"
                    | "update_task_checklist"
                    | "ask_user"
            );
            let is_web = matches!(
                tool.name.as_str(),
                "web_search" | "web_fetch" | "http_probe" | "wait_for_port" | "sleep_ms"
            );
            let is_code = tool.name.starts_with("lsp_")
                || matches!(
                    tool.name.as_str(),
                    "ast_map"
                        | "read_symbol"
                        | "terminal_list"
                        | "terminal_status"
                        | "terminal_output"
                        | "terminal_stop"
                        | "list_dir"
                        | "replace_lines"
                        | "append_file"
                        | "delete_file"
                );

            let include = if !self.deferred_enabled || is_core {
                true
            } else if is_browser {
                if self.enabled_groups.contains(&ToolGroup::Browser) {
                    true
                } else {
                    browser_count += 1;
                    false
                }
            } else if is_desktop {
                if self.session_kind == SessionKind::MainWorkspace
                    && !self.enabled_groups.contains(&ToolGroup::DesktopInteraction)
                {
                    // Keep `fi_*` completely hidden from MainWorkspace unless explicitly enabled.
                    false
                } else if self.enabled_groups.contains(&ToolGroup::DesktopInteraction) {
                    true
                } else {
                    desktop_count += 1;
                    false
                }
            } else if is_swarm {
                if self.enabled_groups.contains(&ToolGroup::Swarm) {
                    true
                } else {
                    swarm_count += 1;
                    false
                }
            } else if is_web {
                if self.enabled_groups.contains(&ToolGroup::Web) {
                    true
                } else {
                    web_count += 1;
                    false
                }
            } else if is_code {
                if self.enabled_groups.contains(&ToolGroup::CodeSearch) {
                    true
                } else {
                    code_count += 1;
                    false
                }
            } else if is_mcp {
                if self.enabled_groups.contains(&ToolGroup::Mcp) {
                    true
                } else {
                    deferred_mcp_count += 1;
                    false
                }
            } else {
                // Skills & discovered Python tools (`load_skill`, `search_capabilities`, `invoke_python_tool`, `auditor_*`, etc.)
                if self.enabled_groups.contains(&ToolGroup::Skills) {
                    true
                } else {
                    skills_count += 1;
                    false
                }
            };

            if include {
                if self.schema_compaction {
                    compact_tool_schema(&mut tool);
                }
                active.push(tool);
            }
        }

        if self.deferred_enabled
            && (browser_count > 0
                || desktop_count > 0
                || swarm_count > 0
                || web_count > 0
                || code_count > 0
                || deferred_mcp_count > 0
                || skills_count > 0)
            && !active.iter().any(|t| t.name == "enable_tool_group")
        {
            active.push(enable_tool_group_spec());
        }

        // Deterministic alphabetical sort for KV prefix cache stability.
        active.sort_by(|a, b| a.name.cmp(&b.name));

        let mut index_parts = Vec::new();
        if browser_count > 0 {
            index_parts.push(format!("browser({browser_count})"));
        }
        if desktop_count > 0 {
            index_parts.push(format!("desktop({desktop_count})"));
        }
        if swarm_count > 0 {
            index_parts.push(format!("swarm({swarm_count})"));
        }
        if web_count > 0 {
            index_parts.push(format!("web({web_count})"));
        }
        if code_count > 0 {
            index_parts.push(format!("code({code_count})"));
        }
        if deferred_mcp_count > 0 {
            index_parts.push(format!("mcp({deferred_mcp_count})"));
        }
        if skills_count > 0 {
            index_parts.push(format!("skills({skills_count})"));
        }
        let micro_index = if index_parts.is_empty() {
            None
        } else {
            Some(format!(
                "Deferred tool groups [call `enable_tool_group` to activate]: {}",
                index_parts.join(", ")
            ))
        };

        (active, micro_index)
    }
}

pub fn enable_tool_group_spec() -> LlmTool {
    LlmTool {
        name: "enable_tool_group".into(),
        description: "Activate a deferred tool group for immediate use.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "group": {
                    "type": "string",
                    "enum": ["browser", "desktop", "swarm", "web", "code", "mcp", "skills"]
                }
            },
            "required": ["group"]
        }),
    }
}

/// Compact a tool's description and JSON schema while preserving 100% of
/// `required`, `enum`, and parameter types.
pub fn compact_tool_schema(tool: &mut LlmTool) {
    // Keep only the concise first sentence (max 96 chars).
    let first_sentence = tool
        .description
        .split('\n')
        .next()
        .unwrap_or(&tool.description)
        .trim();
    if first_sentence.len() > 96 {
        let mut clipped: String = first_sentence.chars().take(93).collect();
        clipped.push_str("...");
        tool.description = clipped;
    } else if tool.description != first_sentence {
        tool.description = first_sentence.to_string();
    }
    strip_decorative_schema_fields(&mut tool.parameters);
}

fn strip_decorative_schema_fields(val: &mut Value) {
    if let Some(obj) = val.as_object_mut() {
        obj.remove("examples");
        obj.remove("example");
        obj.remove("$schema");
        if let Some(desc) = obj.get("description").and_then(Value::as_str) {
            if desc.len() > 64 {
                let mut clipped: String = desc.chars().take(61).collect();
                clipped.push_str("...");
                obj.insert("description".into(), Value::String(clipped));
            }
        }
        for v in obj.values_mut() {
            strip_decorative_schema_fields(v);
        }
    } else if let Some(arr) = val.as_array_mut() {
        for item in arr {
            strip_decorative_schema_fields(item);
        }
    }
}
