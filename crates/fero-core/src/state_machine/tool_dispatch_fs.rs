//! Built-in filesystem, search, AST, and HTTP probe tool dispatch.

use fero_protocol::{ActionKind, PermissionDecision};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

use super::types::builtin_tools;
use super::AgentRuntime;
use crate::error::{CoreError, Result};
use crate::tools::ToolOutput;

impl AgentRuntime {
    pub async fn execute_builtin_tool(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
    ) -> Result<ToolOutput> {
        self.execute_builtin_tool_inner(session_id, agent_id, tool_name, args, false)
            .await
    }

    pub(super) async fn execute_builtin_tool_inner(
        &self,
        session_id: Uuid,
        agent_id: &str,
        tool_name: &str,
        args: &Value,
        already_approved: bool,
    ) -> Result<ToolOutput> {
        let workspace_root = std::path::Path::new(&self.config.project.root);
        match tool_name {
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
            | builtin_tools::AST_MAP
            | builtin_tools::READ_SYMBOL
            | builtin_tools::INVOKE_MCP_TOOL => {
                self.execute_fs_and_search_tool(
                    session_id,
                    agent_id,
                    tool_name,
                    args,
                    workspace_root,
                    already_approved,
                )
                .await
            }
            builtin_tools::SPAWN_SUBAGENT
            | builtin_tools::SPAWN_SUBAGENTS
            | builtin_tools::RESUME_SUBAGENT
            | builtin_tools::REASSIGN_SUBAGENT
            | builtin_tools::STEER_SUBAGENT
            | builtin_tools::CANCEL_SUBAGENT
            | builtin_tools::SWARM_STATUS
            | builtin_tools::BLACKBOARD_PUT
            | builtin_tools::BLACKBOARD_GET => {
                self.execute_swarm_and_blackboard_tool(session_id, agent_id, tool_name, args)
                    .await
            }
            _ => {
                self.execute_shell_plan_and_skill_tool(
                    session_id,
                    agent_id,
                    tool_name,
                    args,
                    workspace_root,
                    already_approved,
                )
                .await
            }
        }
    }

    async fn execute_fs_and_search_tool(
        &self,
        session_id: Uuid,
        _agent_id: &str,
        tool_name: &str,
        args: &Value,
        workspace_root: &Path,
        already_approved: bool,
    ) -> Result<ToolOutput> {
        match tool_name {
            builtin_tools::READ_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let start_line = args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                let end_line = args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
                crate::tools::read_file(workspace_root, path, start_line, end_line)
            }
            builtin_tools::WRITE_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "write_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-write_file")
                    .await?;
                let mut out = crate::tools::write_file(workspace_root, path, content)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::APPEND_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "append_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-append_file")
                    .await?;
                let mut out = crate::tools::append_file(workspace_root, path, content)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::EDIT_FILE => {
                let (path, old_text, new_text, replace_all) =
                    crate::tools::parse_edit_file_args(args)?;
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-edit_file")
                    .await?;
                let mut out =
                    crate::tools::edit_file(workspace_root, path, old_text, new_text, replace_all)?;
                if out.ok {
                    {
                        let mut ledgers = self.mutation_ledgers.write().await;
                        ledgers.entry(session_id).or_default().record_mutation(path);
                    }
                    self.persist_session_runtime_state(session_id).await;
                    let diag =
                        crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path)
                            .await;
                    if let Some(obj) = out.value.as_object_mut() {
                        obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                        obj.insert(
                            "diagnostics_checker".into(),
                            Value::String(diag.checker.clone()),
                        );
                        obj.insert(
                            "diagnostics".into(),
                            serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                        );
                    }
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::REPLACE_LINES => {
                let (path, start_line, end_line, new_content, expected_anchor) =
                    crate::tools::parse_replace_lines_args(args)?;
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-replace_lines")
                    .await?;
                let mut val = crate::tools::replace_lines(
                    workspace_root,
                    path,
                    start_line,
                    end_line,
                    new_content,
                    expected_anchor,
                )?;
                {
                    let mut ledgers = self.mutation_ledgers.write().await;
                    ledgers.entry(session_id).or_default().record_mutation(path);
                }
                self.persist_session_runtime_state(session_id).await;
                let diag =
                    crate::diagnostics::DiagnosticsEngine::check_file(workspace_root, path).await;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("diagnostics_ok".into(), Value::Bool(diag.ok));
                    obj.insert(
                        "diagnostics_checker".into(),
                        Value::String(diag.checker.clone()),
                    );
                    obj.insert(
                        "diagnostics".into(),
                        serde_json::to_value(&diag.diagnostics).unwrap_or(Value::Array(vec![])),
                    );
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(ToolOutput {
                    ok: true,
                    value: val,
                })
            }
            builtin_tools::LIST_DIR => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
                let include_hidden = args
                    .get("include_hidden")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::list_dir_with_options(workspace_root, path, depth, include_hidden)
            }
            builtin_tools::GREP_SEARCH => {
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                let path = args.get("path").and_then(|v| v.as_str());
                let glob = args.get("glob").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .or_else(|| args.get("limit"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50) as usize;
                let case_insensitive = args
                    .get("case_insensitive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                crate::tools::grep_search_v2(
                    workspace_root,
                    pattern,
                    path,
                    glob,
                    max_results,
                    case_insensitive,
                )
            }
            builtin_tools::GLOB_FILES => {
                let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
                let path = args.get("path").and_then(|v| v.as_str());
                let max_results = args
                    .get("max_results")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(200) as usize;
                crate::tools::glob_files(workspace_root, pattern, path, max_results)
            }
            builtin_tools::DELETE_FILE => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.trim().is_empty() {
                    return Err(CoreError::Config(
                        "delete_file requires a non-empty 'path' argument".into(),
                    ));
                }
                let snap_id = self
                    .snapshot_file_before_mutation(session_id, path, "pre-delete_file")
                    .await?;
                let mut out = crate::tools::delete_file(workspace_root, path)?;
                if out.ok {
                    let mut ledgers = self.mutation_ledgers.write().await;
                    ledgers.entry(session_id).or_default().record_mutation(path);
                }
                if let Some(obj) = out.value.as_object_mut() {
                    obj.insert("snapshot_id".into(), Value::String(snap_id));
                }
                Ok(out)
            }
            builtin_tools::HTTP_PROBE => {
                let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
                let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let headers = args.get("headers").and_then(|v| v.as_object());
                let body = args.get("body").and_then(|v| v.as_str());
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(10_000);
                crate::tools::http_probe(
                    method,
                    url,
                    headers,
                    body,
                    timeout_ms,
                    self.config.http_probe_allow_external,
                )
                .await
            }
            builtin_tools::WAIT_FOR_PORT => {
                let host = args
                    .get("host")
                    .and_then(|v| v.as_str())
                    .unwrap_or("127.0.0.1");
                let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
                let timeout_secs = args
                    .get("timeout_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15);
                crate::tools::wait_for_port(host, port, timeout_secs).await
            }
            builtin_tools::SLEEP_MS => {
                let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(500);
                crate::tools::sleep_ms(ms).await
            }

            builtin_tools::AST_MAP => {
                let path = args.get("path").and_then(|v| v.as_str());
                let max_symbols = crate::ast::parse_max_symbols(args);
                self.ast_indexer
                    .ast_map(workspace_root, path, max_symbols)
                    .await
            }
            builtin_tools::READ_SYMBOL => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let symbol = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
                let context_lines = args
                    .get("context_lines")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2) as usize;
                self.ast_indexer
                    .read_symbol(workspace_root, path, symbol, context_lines)
                    .await
            }
            builtin_tools::INVOKE_MCP_TOOL => {
                let server = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
                let tool = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
                let arguments = args
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                if !already_approved {
                    let target = format!("{server}:{tool}");
                    match self
                        .permission_gate
                        .evaluate(ActionKind::McpCall, &target)
                        .await?
                    {
                        PermissionDecision::Allow => {}
                        PermissionDecision::RequireApproval => {
                            return Err(CoreError::PermissionDenied("approval required".into()))
                        }
                        PermissionDecision::Deny { reason } => {
                            return Err(CoreError::PermissionDenied(reason))
                        }
                    }
                }
                let manager = self
                    .mcp_manager
                    .as_ref()
                    .ok_or_else(|| CoreError::Mcp("MCP manager not configured".into()))?;
                let value = manager.call_tool(server, tool, arguments).await?;
                Ok(ToolOutput { ok: true, value })
            }

            _ => Err(CoreError::InvalidParams(format!(
                "unknown fs tool: {tool_name}"
            ))),
        }
    }
}
