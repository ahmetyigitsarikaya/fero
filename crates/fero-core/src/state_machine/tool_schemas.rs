//! Built-in tool schema definitions and capability advertisement for AgentRuntime.

use super::types::builtin_tools;
use super::AgentRuntime;
use crate::error::Result;
use crate::llm::LlmTool;
use fero_protocol::CapabilityKind;

impl AgentRuntime {
    pub async fn advertised_tool_names(&self) -> Result<Vec<String>> {
        let caps = self.registry.list(None, None).await?;
        let defs = self.build_tool_definitions(&caps).await?;
        Ok(defs.into_iter().map(|t| t.name).collect())
    }

    /// Return true if `name` is provided by a registered `CapabilityToolRegistry` plugin.
    pub fn is_plugin_tool(&self, name: &str) -> bool {
        self.tool_executor
            .registry()
            .specs_for_role(
                "orchestrator",
                &[
                    fero_protocol::CapabilityTag::WebBrowse,
                    fero_protocol::CapabilityTag::CodeSearch,
                    fero_protocol::CapabilityTag::DesktopInteraction,
                ],
            )
            .iter()
            .any(|s| s.name == name)
    }

    /// Return true if `name` has a concrete registered handler in this runtime.
    pub async fn is_tool_handled(&self, name: &str) -> bool {
        if self.is_builtin_tool(name) || self.is_plugin_tool(name) {
            return true;
        }
        self.registry
            .list(None, None)
            .await
            .map(|caps| caps.iter().any(|c| c.name == name))
            .unwrap_or(false)
    }

    pub(super) fn is_builtin_tool(&self, name: &str) -> bool {
        matches!(
            name,
            builtin_tools::READ_FILE
                | builtin_tools::WRITE_FILE
                | builtin_tools::APPEND_FILE
                | builtin_tools::EDIT_FILE
                | builtin_tools::REPLACE_LINES
                | builtin_tools::LIST_DIR
                | builtin_tools::GREP_SEARCH
                | builtin_tools::GLOB_FILES
                | builtin_tools::DELETE_FILE
                | builtin_tools::HTTP_PROBE
                | builtin_tools::WAIT_FOR_PORT
                | builtin_tools::SLEEP_MS
                | builtin_tools::RUN_SHELL
                | builtin_tools::TERMINAL_STATUS
                | builtin_tools::TERMINAL_STOP
                | builtin_tools::TERMINAL_LIST
                | builtin_tools::UPDATE_TASK_CHECKLIST
                | builtin_tools::FINISH_TASK
                | builtin_tools::CREATE_PLAN
                | builtin_tools::ENABLE_TOOL_GROUP
                | builtin_tools::READ_SPILL
                | builtin_tools::UPDATE_PLAN
                | builtin_tools::ASK_USER
                | builtin_tools::SEARCH_CAPABILITIES
                | builtin_tools::SEARCH_SKILLS
                | builtin_tools::LOAD_SKILL
                | builtin_tools::INVOKE_PYTHON_TOOL
                | builtin_tools::INVOKE_MCP_TOOL
                | builtin_tools::AST_MAP
                | builtin_tools::READ_SYMBOL
                | builtin_tools::SPAWN_SUBAGENT
                | builtin_tools::SPAWN_SUBAGENTS
                | builtin_tools::RESUME_SUBAGENT
                | builtin_tools::REASSIGN_SUBAGENT
                | builtin_tools::STEER_SUBAGENT
                | builtin_tools::CANCEL_SUBAGENT
                | builtin_tools::SWARM_STATUS
                | builtin_tools::BLACKBOARD_PUT
                | builtin_tools::BLACKBOARD_GET
        )
    }

    pub(super) async fn build_tool_definitions(
        &self,
        capabilities: &[fero_protocol::CapabilityDescriptor],
    ) -> Result<Vec<LlmTool>> {
        let mut tools = Vec::new();

        // Built-in tools
        tools.push(LlmTool {
            name: builtin_tools::READ_FILE.into(),
            description: "Read a file from the workspace".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::WRITE_FILE.into(),
            description: "Write a file to the workspace (for large files, write the initial part and continue with append_file)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::APPEND_FILE.into(),
            description: "Append additional content to the end of an existing workspace file (use to continue after partial_saved write_file or build large files in chunks)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::EDIT_FILE.into(),
            description: "Edit a file in the workspace (4-stage CRLF/whitespace-aware matcher). Accepts old_text/old_string and new_text/new_string."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "old_text": { "type": "string", "description": "Exact non-empty text to replace (alias: old_string)" },
                    "new_text": { "type": "string", "description": "Replacement text (alias: new_string)" },
                    "old_string": { "type": "string" },
                    "new_string": { "type": "string" },
                    "replace_all": { "type": "boolean" }
                },
                "required": ["path", "old_text", "new_text"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::REPLACE_LINES.into(),
            description: "Replace an exact 1-based inclusive line range in a workspace file (accepts new_content, content, or replacement)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" },
                    "new_content": { "type": "string", "description": "Replacement block (aliases: content, replacement)" },
                    "content": { "type": "string" },
                    "replacement": { "type": "string" },
                    "expected_anchor": { "type": "string" }
                },
                "required": ["path", "start_line", "end_line", "new_content"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::FINISH_TASK.into(),
            description: "Finalize a multi-step or file-mutating task after running the mandatory verification gate (syntax, test freshness, checklist, temp-file cleanup)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string" },
                    "verified_commands": { "type": "array", "items": { "type": "string" } },
                    "remaining_risks": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["summary", "verified_commands"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::GLOB_FILES.into(),
            description:
                "Fast workspace file discovery by glob pattern (skips .git, node_modules, target)"
                    .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string" },
                    "path": { "type": "string" },
                    "max_results": { "type": "integer" }
                },
                "required": ["pattern"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::DELETE_FILE.into(),
            description: "Delete a temporary or obsolete file inside the workspace".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::HTTP_PROBE.into(),
            description: "Native HTTP client probe (localhost/127.0.0.1 by default) returning status, headers, latency_ms, set_cookie, and body_snippet".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "method": { "type": "string" },
                    "url": { "type": "string" },
                    "headers": { "type": "object" },
                    "body": { "type": "string" },
                    "timeout_ms": { "type": "integer" }
                },
                "required": ["method", "url"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::WAIT_FOR_PORT.into(),
            description: "Wait until a local TCP port accepts connections instead of blind sleep"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "timeout_secs": { "type": "integer" }
                },
                "required": ["port"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SLEEP_MS.into(),
            description: "Bounded sleep helper (max 15000 ms)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "ms": { "type": "integer" }
                },
                "required": ["ms"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SPAWN_SUBAGENT.into(),
            description: "Spawn a single on-demand specialist sub-agent (e.g. tester, coder, reviewer) and return its structured report".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "role": { "type": "string" },
                    "task": { "type": "string" },
                    "owned_paths": { "type": "array", "items": { "type": "string" } },
                    "extra_capabilities": { "type": "array", "items": { "type": "string" } },
                    "timeout_secs": { "type": "integer" },
                    "thinking_mode": { "type": "string", "enum": ["off", "low", "medium", "high", "max"] },
                    "context_profile": { "type": "string", "enum": ["local_tight", "balanced", "extended", "max_recall"] },
                    "context_limit_tokens": { "type": "integer" },
                    "max_steps": { "type": "integer" }
                },
                "required": ["role", "task"]
            }),
        });
        tools.push(crate::context::read_spill_tool_spec());
        tools.push(LlmTool {
            name: builtin_tools::CREATE_PLAN.into(),
            description: "Create a structured PlanDocument with shared interface contract, DAG tasks, and verification commands; auto-syncs checklist and dispatches parallel Swarm waves when ready".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "goal": { "type": "string" },
                    "complexity": { "type": "string", "enum": ["direct", "auto_plan"] },
                    "contract": {
                        "type": "object",
                        "properties": {
                            "api_routes": { "type": "array", "items": { "type": "string" } },
                            "response_shapes": { "type": "array", "items": { "type": "string" } },
                            "db_schema_notes": { "type": "array", "items": { "type": "string" } },
                            "dom_ids_and_classes": { "type": "array", "items": { "type": "string" } }
                        }
                    },
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "role": { "type": "string" },
                                "owned_paths": { "type": "array", "items": { "type": "string" } },
                                "depends_on": { "type": "array", "items": { "type": "string" } },
                                "acceptance_criteria": { "type": "array", "items": { "type": "string" } },
                                "status": { "type": "string" }
                            },
                            "required": ["id", "title", "role"]
                        }
                    },
                    "verification_commands": { "type": "array", "items": { "type": "string" } },
                    "auto_dispatch": { "type": "boolean" }
                },
                "required": ["goal", "tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::UPDATE_PLAN.into(),
            description: "Update the active structured PlanDocument and re-sync checklist/DAG"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "plan_id": { "type": "string" },
                    "goal": { "type": "string" },
                    "contract": { "type": "object" },
                    "tasks": { "type": "array", "items": { "type": "object" } },
                    "verification_commands": { "type": "array", "items": { "type": "string" } },
                    "auto_dispatch": { "type": "boolean" }
                },
                "required": ["goal", "tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::LIST_DIR.into(),
            description: "List directory contents".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "depth": { "type": "integer" }
                },
                "required": ["path"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::GREP_SEARCH.into(),
            description: "Search for a pattern in files".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["pattern"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::RUN_SHELL.into(),
            description: "Run a shell command inside the workspace (PowerShell on Windows, sh on Unix) and return exit_code, stdout, stderr".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" },
                    "cwd": { "type": "string", "description": "Optional workspace-relative working directory" },
                    "shell": { "type": "string", "description": "Optional shell override: powershell, pwsh, cmd, or sh" },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (default 30000, max 300000)" }
                },
                "required": ["command"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::ASK_USER.into(),
            description: "Ask the user a clarification question".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "allow_freeform": { "type": "boolean" }
                },
                "required": ["prompt"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SEARCH_SKILLS.into(),
            description:
                "Search indexed local skills by keyword (returns top names and 1-line summaries)"
                    .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 8 }
                },
                "required": ["query"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SEARCH_CAPABILITIES.into(),
            description: "Search for relevant capabilities/skills".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["query"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::LOAD_SKILL.into(),
            description: "Load full skill content on demand".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                },
                "required": ["name"]
            }),
        });
        if capabilities
            .iter()
            .any(|c| c.kind == CapabilityKind::PythonTool)
        {
            tools.push(LlmTool {
                name: builtin_tools::INVOKE_PYTHON_TOOL.into(),
                description: "Invoke a registered Python tool".into(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "args": { "type": "object" }
                    },
                    "required": ["name"]
                }),
            });
        }
        tools.push(LlmTool {
            name: builtin_tools::AST_MAP.into(),
            description: "Generate a compact tree-sitter symbol outline across workspace files"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "max_symbols": { "type": "integer" }
                }
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::READ_SYMBOL.into(),
            description: "Read only the exact line range of a named symbol using tree-sitter"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "symbol": { "type": "string" },
                    "context_lines": { "type": "integer" }
                },
                "required": ["path", "symbol"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::INVOKE_MCP_TOOL.into(),
            description: "Invoke a tool on a configured external MCP server".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "server": { "type": "string" },
                    "tool": { "type": "string" },
                    "arguments": { "type": "object" }
                },
                "required": ["server", "tool"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SPAWN_SUBAGENTS.into(),
            description: "Spawn parallel/DAG isolated subagents (supports optional name/agent_id, role, depends_on, share_worktree_of, isolation, preload_skills, blackboard_keys)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "description": "Optional task name (derived from agent_id or role if omitted)" },
                                "agent_id": { "type": "string", "description": "Optional subagent identifier" },
                                "role": { "type": "string" },
                                "prompt": { "type": "string" },
                                "isolation": { "type": "string" },
                                "depends_on": { "type": "array", "items": { "type": "string" } },
                                "share_worktree_of": { "type": "string" },
                                "preload_skills": { "type": "array", "items": { "type": "string" } },
                                "blackboard_keys": { "type": "array", "items": { "type": "string" } },
                                "provider": { "type": "string" },
                                "model": { "type": "string" }
                            },
                            "required": ["prompt"]
                        }
                    },
                    "auto_merge": { "type": "boolean" }
                },
                "required": ["tasks"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_STATUS.into(),
            description: "Wait for or poll a running/recent background terminal task and read its numbered output lines".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "wait_ms": { "type": "integer" },
                    "tail_lines": { "type": "integer" },
                    "from_line": { "type": "integer" }
                },
                "required": ["task_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_STOP.into(),
            description:
                "Stop a running background terminal task and terminate its entire process tree"
                    .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "required": ["task_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::TERMINAL_LIST.into(),
            description: "List running and recent managed terminal tasks in the current session"
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "active_only": { "type": "boolean" }
                }
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::UPDATE_TASK_CHECKLIST.into(),
            description: "Update the live session task checklist (pending | in_progress | completed | blocked)".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "title": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed", "blocked"] }
                            },
                            "required": ["id", "title", "status"]
                        }
                    }
                },
                "required": ["items"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::RESUME_SUBAGENT.into(),
            description: "Wake a completed or interrupted subagent with its saved checkpoint and worktree intact".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "prompt": { "type": "string" }
                },
                "required": ["agent_id", "prompt"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::REASSIGN_SUBAGENT.into(),
            description: "Reassign a NeedsReassignment/failed subagent to another provider/model preserving its checkpoint and worktree".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "provider": { "type": "string" },
                    "model": { "type": "string" },
                    "think_level": { "type": "string" },
                    "instruction": { "type": "string" }
                },
                "required": ["agent_id", "provider", "model"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::STEER_SUBAGENT.into(),
            description: "Queue live guidance for a running subagent before its next turn".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "message": { "type": "string" }
                },
                "required": ["agent_id", "message"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::CANCEL_SUBAGENT.into(),
            description: "Cancel a specific running subagent cleanly".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": { "agent_id": { "type": "string" } },
                "required": ["agent_id"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::SWARM_STATUS.into(),
            description: "Inspect active and recent subagent runs, models, failovers, and token usage".into(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        });
        tools.push(LlmTool {
            name: builtin_tools::BLACKBOARD_PUT.into(),
            description: "Store a finding in the session blackboard".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "value": { "type": "object" }
                },
                "required": ["key", "value"]
            }),
        });
        tools.push(LlmTool {
            name: builtin_tools::BLACKBOARD_GET.into(),
            description: "Retrieve a finding from the session blackboard".into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" }
                },
                "required": ["key"]
            }),
        });

        // Add registered capability plugin tools (WebBrowse, Sandboxed Chromium Browser, Live LSP, FeroInteraction)
        for spec in self.tool_executor.registry().specs_for_role(
            "orchestrator",
            &[
                fero_protocol::CapabilityTag::WebBrowse,
                fero_protocol::CapabilityTag::CodeSearch,
                fero_protocol::CapabilityTag::DesktopInteraction,
            ],
        ) {
            if !tools.iter().any(|t| t.name == spec.name) {
                tools.push(LlmTool {
                    name: spec.name,
                    description: spec.description,
                    parameters: spec.parameters,
                });
            }
        }

        // Add discovered callable Python tools (skills & workflows are loaded via `load_skill`)
        for cap in capabilities {
            if cap.kind != fero_protocol::CapabilityKind::PythonTool {
                continue;
            }
            tools.push(LlmTool {
                name: cap.name.clone(),
                description: cap.summary.clone(),
                parameters: cap.input_schema.clone().unwrap_or(serde_json::json!({
                    "type": "object",
                    "properties": {
                        "cli_args": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional CLI arguments for standard Python auditor/scanner scripts"
                        }
                    }
                })),
            });
        }

        Ok(tools)
    }
}
