//! Subagent system prompt builder, tool filtering, and skill loading.

use super::super::profiles::AgentProfile;
use super::{SubagentLaunchParams, SubagentRunContext};
use crate::llm::types::LlmTool;
use crate::swarm::IsolationMode;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) fn load_skill_from_disk(workspace_dir: &Path, skill_name: &str) -> Option<String> {
    let mut roots = vec![
        workspace_dir.join(".fero").join("skills"),
        workspace_dir.join(".agent").join("skills"),
    ];
    if let Ok(fero_home) = std::env::var("FERO_HOME") {
        roots.push(PathBuf::from(fero_home).join("skills"));
    }
    if let Ok(user_home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        let uh = PathBuf::from(user_home);
        roots.push(uh.join(".fero").join("skills"));
        roots.push(uh.join(".agent").join("skills"));
    }
    for root in roots {
        let dir_candidate = root.join(skill_name).join("SKILL.md");
        if dir_candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dir_candidate) {
                return Some(content);
            }
        }
        let file_candidate = root.join(format!("{skill_name}.md"));
        if file_candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&file_candidate) {
                return Some(content);
            }
        }
    }
    None
}

pub(super) async fn build_subagent_system_prompt(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    project_id: &str,
    preloaded_skill_bodies: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "You are Fero subagent `{}` with role `{}` (isolation: `{}`).\n",
        params.agent_id,
        params.profile.name,
        params.isolation.as_str()
    ));
    if !params.profile.system_instructions.is_empty() {
        out.push_str(&params.profile.system_instructions);
        out.push_str("\n\n");
    }

    // Requested blackboard keys
    if !params.blackboard_keys.is_empty() {
        out.push_str("## Shared Blackboard Context\n");
        for key in &params.blackboard_keys {
            if let Ok(Some(val)) = ctx.blackboard.get(params.session_id, key).await {
                out.push_str(&format!("- `{key}`: {val}\n"));
            }
        }
        out.push('\n');
    }

    // Persistent per-role agent_memory learnings (max 12 entries / 2000 chars)
    if let Ok(memories) = ctx
        .storage
        .list_agent_memory(project_id, &params.profile.name, 12)
        .await
    {
        if !memories.is_empty() {
            out.push_str("## Role Memory (Durable Learnings)\n");
            let mut chars = 0usize;
            for m in memories {
                let line = format!("- `{}`: {}\n", m.key, m.note);
                if chars + line.len() > 2000 {
                    break;
                }
                chars += line.len();
                out.push_str(&line);
            }
            out.push('\n');
        }
    }

    // Preloaded skills
    for body in preloaded_skill_bodies {
        out.push_str(body);
        out.push_str("\n\n");
    }

    // Zero-dump SkillIndex: 1-line catalog count + at most top-5 relevant skill names (0 descriptions)
    if let Ok(all_skills) = ctx
        .registry
        .list(Some(fero_protocol::CapabilityKind::Skill), None)
        .await
    {
        if !all_skills.is_empty() {
            let idx = crate::registry::SkillIndex::from_descriptors(&all_skills);
            out.push_str(&format!(
                "Yerel skill kataloğu: {} skill indekslendi. İhtiyaç halinde search_skills(query) ile ara ve load_skill(name) ile yükle.\n",
                idx.len()
            ));
            let hits = idx.top_k(&params.prompt, 5);
            if !hits.is_empty() {
                let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
                out.push_str(&format!("İlgili skill önerileri: {}\n", names.join(", ")));
            }
            out.push('\n');
        }
    }

    // First-class `agent-brain` MCP memory protocol (when connected)
    if let Some(ref mcp) = ctx.mcp_manager {
        let brain = mcp.brain_status().await;
        if brain.connected {
            out.push_str(&crate::state_machine::build_brain_memory_prompt_section(
                &brain,
            ));
        }
    }

    // FeroInteraction Desktop Sub-Agent instructions when DesktopInteraction is inherited
    if params
        .extra_capabilities
        .contains(&fero_protocol::CapabilityTag::DesktopInteraction)
    {
        let mode_str = ctx
            .interaction_manager
            .as_ref()
            .map(|im| format!("{:?}", im.config().default_mode))
            .unwrap_or_else(|| "Guide".into());
        out.push_str(&format!(
            "\n## FeroInteraction Desktop Agent\n\
             You have active desktop interaction tools (`fi_claim_identity`, `fi_list_windows`, `fi_inspect_ui`, `fi_capture_screen`, `fi_annotate`, `fi_clear_annotations`, `fi_click`, `fi_type`, `fi_hotkey`, `fi_scroll`). Current mode: `{mode_str}`.\n\
             1. First call `fi_claim_identity({{ name, short_role? }})` with a short, memorable 1-word name.\n\
             2. Then inspect windows/UI using `fi_list_windows` -> `fi_inspect_ui` -> `fi_annotate` (or `fi_click`/`fi_type` in `Autopilot`).\n\
             Do NOT claim you lack desktop tools; your `fi_*` tools are directly available in your tool list.\n\n"
        ));
    }

    out.push_str("Be concise, factual, and verify your edits before concluding.");
    out
}

pub(super) fn is_tool_allowed(
    profile: &AgentProfile,
    isolation: IsolationMode,
    tool_name: &str,
    extra_capabilities: &[fero_protocol::CapabilityTag],
) -> bool {
    if isolation == IsolationMode::Readonly
        && matches!(
            tool_name,
            "write_file" | "edit_file" | "append_file" | "run_shell"
        )
    {
        return false;
    }
    if tool_name == "invoke_mcp_tool" && !profile.allow_mcp {
        return false;
    }
    if profile
        .deny_tools
        .iter()
        .any(|d| d.eq_ignore_ascii_case(tool_name))
    {
        return false;
    }
    if tool_name.starts_with("fi_")
        && extra_capabilities.contains(&fero_protocol::CapabilityTag::DesktopInteraction)
    {
        return true;
    }
    if !profile.allow_tools.is_empty()
        && !profile
            .allow_tools
            .iter()
            .any(|a| a.eq_ignore_ascii_case(tool_name))
    {
        return false;
    }
    true
}

pub(super) fn build_filtered_tools(
    profile: &AgentProfile,
    isolation: IsolationMode,
    extra_capabilities: &[fero_protocol::CapabilityTag],
) -> Vec<LlmTool> {
    let all = vec![
        LlmTool {
            name: "read_file".into(),
            description: "Read a file from the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"}},"required":["path"]}),
        },
        LlmTool {
            name: "write_file".into(),
            description: "Create or overwrite a file in the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        LlmTool {
            name: "edit_file".into(),
            description: "Replace exact text in a file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_text","new_text"]}),
        },
        LlmTool {
            name: "append_file".into(),
            description: "Append content to a workspace file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        },
        LlmTool {
            name: "list_dir".into(),
            description: "List directory contents".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"depth":{"type":"integer"}}}),
        },
        LlmTool {
            name: "grep_search".into(),
            description: "Search regex/text across workspace files".into(),
            parameters: serde_json::json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"glob":{"type":"string"},"max_results":{"type":"integer"},"case_insensitive":{"type":"boolean"}},"required":["pattern"]}),
        },
        LlmTool {
            name: "glob_files".into(),
            description: "Fast workspace file discovery by glob pattern".into(),
            parameters: serde_json::json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"max_results":{"type":"integer"}},"required":["pattern"]}),
        },
        LlmTool {
            name: "replace_lines".into(),
            description: "Replace an exact 1-based inclusive line range in a file".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"},"new_content":{"type":"string"},"expected_anchor":{"type":"string"}},"required":["path","start_line","end_line","new_content"]}),
        },
        LlmTool {
            name: "delete_file".into(),
            description: "Delete a temporary or obsolete file inside the workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        LlmTool {
            name: "http_probe".into(),
            description: "Native HTTP probe (defaults to localhost/127.0.0.1 only) returning status, headers, latency_ms, set_cookie, and body_snippet".into(),
            parameters: serde_json::json!({"type":"object","properties":{"method":{"type":"string"},"url":{"type":"string"},"headers":{"type":"object"},"body":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["method","url"]}),
        },
        LlmTool {
            name: "wait_for_port".into(),
            description: "Wait until a local TCP port accepts connections instead of blind sleep".into(),
            parameters: serde_json::json!({"type":"object","properties":{"host":{"type":"string"},"port":{"type":"integer"},"timeout_secs":{"type":"integer"}},"required":["port"]}),
        },
        LlmTool {
            name: "sleep_ms".into(),
            description: "Bounded sleep helper (max 15000 ms)".into(),
            parameters: serde_json::json!({"type":"object","properties":{"ms":{"type":"integer"}},"required":["ms"]}),
        },
        LlmTool {
            name: "finish_subtask".into(),
            description: "Submit structured handoff report and complete this subtask cleanly".into(),
            parameters: serde_json::json!({"type":"object","properties":{"status":{"type":"string"},"summary":{"type":"string"},"files_modified":{"type":"array","items":{"type":"string"}},"commands_verified":{"type":"array","items":{"type":"string"}},"notes_for_next_wave":{"type":"string"}},"required":["status","summary"]}),
        },
        LlmTool {
            name: "run_shell".into(),
            description: "Run a shell command in the subagent workspace".into(),
            parameters: serde_json::json!({"type":"object","properties":{"command":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["command"]}),
        },
        LlmTool {
            name: "ast_map".into(),
            description: "Get compact tree-sitter AST symbol map".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"max_symbols":{"type":"integer"}}}),
        },
        LlmTool {
            name: "read_symbol".into(),
            description: "Read exact line range of a named symbol".into(),
            parameters: serde_json::json!({"type":"object","properties":{"path":{"type":"string"},"symbol":{"type":"string"}},"required":["path","symbol"]}),
        },
        LlmTool {
            name: "search_capabilities".into(),
            description: "Search indexed skills, tools, and workflows".into(),
            parameters: serde_json::json!({"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}),
        },
        LlmTool {
            name: "load_skill".into(),
            description: "Load full markdown content of a skill or workflow".into(),
            parameters: serde_json::json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
        },
        LlmTool {
            name: "invoke_python_tool".into(),
            description: "Execute an indexed Python tool via uv sandbox".into(),
            parameters: serde_json::json!({"type":"object","properties":{"name":{"type":"string"},"args":{"type":"object"}},"required":["name"]}),
        },
        LlmTool {
            name: "invoke_mcp_tool".into(),
            description: "Invoke a tool on a connected MCP server".into(),
            parameters: serde_json::json!({"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool"]}),
        },
        LlmTool {
            name: "blackboard_put".into(),
            description: "Write a shared JSON finding to the session blackboard".into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"},"value":{}},"required":["key","value"]}),
        },
        LlmTool {
            name: "blackboard_get".into(),
            description: "Read a shared JSON finding from the session blackboard".into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}),
        },
        LlmTool {
            name: "send_agent_message".into(),
            description: "Send a peer message to another subagent (agent_id, role, or 'broadcast')"
                .into(),
            parameters: serde_json::json!({"type":"object","properties":{"to_agent":{"type":"string"},"subject":{"type":"string"},"body":{"type":"string"}},"required":["to_agent","subject","body"]}),
        },
        LlmTool {
            name: "read_agent_messages".into(),
            description: "Read unread peer messages from your subagent mailbox".into(),
            parameters: serde_json::json!({"type":"object","properties":{}}),
        },
        LlmTool {
            name: "remember_agent_note".into(),
            description: "Persist a durable project insight for your role across future runs"
                .into(),
            parameters: serde_json::json!({"type":"object","properties":{"key":{"type":"string"},"note":{"type":"string"}},"required":["key","note"]}),
        },
        LlmTool {
            name: "ask_user".into(),
            description: "Ask the user a clarifying question (tagged with your role/model)".into(),
            parameters: serde_json::json!({"type":"object","properties":{"prompt":{"type":"string"},"options":{"type":"array","items":{"type":"string"}}},"required":["prompt"]}),
        },
    ];

    let mut all = all;
    let mut plugin_reg = crate::tool_platform::CapabilityToolRegistry::new();
    plugin_reg.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
    for spec in crate::browser::provider::BrowserProvider::tool_specs() {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }
    for spec in crate::interaction::provider::InteractionProvider::tool_specs() {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }
    for spec in plugin_reg.specs_for_role("researcher", &[fero_protocol::CapabilityTag::WebBrowse])
    {
        if !all.iter().any(|t| t.name == spec.name) {
            all.push(LlmTool {
                name: spec.name,
                description: spec.description,
                parameters: spec.parameters,
            });
        }
    }

    all.into_iter()
        .filter(|t| is_tool_allowed(profile, isolation, &t.name, extra_capabilities))
        .collect()
}
