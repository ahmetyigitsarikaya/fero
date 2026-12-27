//! Subagent built-in and plugin tool execution.

use super::cache::is_path_owned;
use super::prompts::is_tool_allowed;
use super::{SubagentLaunchParams, SubagentRunContext};
use crate::swarm::IsolationMode;
use fero_protocol::{ActionKind, DaemonEvent, InputKind, InputRequest, PermissionDecision};
use serde_json::Value;
use std::sync::Arc;

pub(super) async fn execute_subagent_tool(
    ctx: &SubagentRunContext,
    params: &SubagentLaunchParams,
    ws: &mut crate::swarm::runner::types::WorkerLoopState,
    project_id: &str,
    tool_name: &str,
    args: &Value,
) -> (bool, Value, Option<String>) {
    let cur_provider = ws.cur_provider.as_str();
    let cur_model = ws.cur_model.as_str();
    let lease_scope = &ws.lease_scope;
    let changed_files = &mut ws.changed_files;
    let exploration_cache = &mut ws.exploration_cache;
    if !is_tool_allowed(
        &params.profile,
        params.isolation,
        tool_name,
        &params.extra_capabilities,
    ) {
        return (
            false,
            Value::Null,
            Some(format!(
                "tool '{tool_name}' is not permitted for role '{}' in '{}' isolation",
                params.profile.name,
                params.isolation.as_str()
            )),
        );
    }

    let ws = &params.workspace_dir;

    // Role-scoped owned_paths enforcement for mutating file tools
    if !params.owned_paths.is_empty()
        && matches!(
            tool_name,
            "write_file" | "edit_file" | "append_file" | "replace_lines"
        )
    {
        let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
        if !is_path_owned(&params.owned_paths, rel) {
            return (
                false,
                serde_json::json!({
                    "error_kind": "OwnedPathViolation",
                    "path": rel,
                    "owned_paths": params.owned_paths,
                }),
                Some(format!(
                    "OwnedPathViolation: '{rel}' is outside this worker's owned_paths ({})",
                    params.owned_paths.join(", ")
                )),
            );
        }
    }

    // Acquire disjoint file lease on mutating file tools when running in `file_lease` mode
    if params.isolation == IsolationMode::FileLease
        && matches!(tool_name, "write_file" | "edit_file" | "append_file")
    {
        if let Some(rel) = args.get("path").and_then(|v| v.as_str()) {
            if let Err(conflict) = lease_scope.acquire(ws, rel) {
                return (
                    false,
                    serde_json::json!({
                        "error_kind": "FileLockedBySibling",
                        "file": conflict.file,
                        "owner_agent_id": conflict.owner_agent_id,
                        "owner_role": conflict.owner_role,
                    }),
                    Some(format!(
                        "FileLockedBySibling: '{}' is currently leased by {} ({})",
                        conflict.file, conflict.owner_agent_id, conflict.owner_role
                    )),
                );
            }
        }
    }

    // Permission check + tagged HITL with cancellation unblocking for gated tools
    let gated_action: Option<(ActionKind, String)> = match tool_name {
        "write_file" | "edit_file" | "append_file" => Some((
            ActionKind::WriteFileWorkspace,
            args.get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        )),
        "run_shell" => Some((
            ActionKind::RunShell,
            args.get("command")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        )),
        "invoke_mcp_tool" => Some((
            ActionKind::McpCall,
            format!(
                "{}:{}",
                args.get("server").and_then(|v| v.as_str()).unwrap_or(""),
                args.get("tool").and_then(|v| v.as_str()).unwrap_or("")
            ),
        )),
        _ => None,
    };

    if let Some((action, target)) = gated_action {
        if !target.is_empty() {
            match ctx.permission_gate.evaluate(action, &target).await {
                Ok(PermissionDecision::Allow) => {}
                Ok(PermissionDecision::Deny { reason }) => {
                    return (false, Value::Null, Some(reason));
                }
                Ok(PermissionDecision::RequireApproval) => {
                    let Some(ref pending) = ctx.pending_inputs else {
                        return (
                            false,
                            Value::Null,
                            Some("approval required but HITL registry unavailable".into()),
                        );
                    };
                    let req = InputRequest::new(
                        params.session_id,
                        &params.agent_id,
                        InputKind::PermissionApproval {
                            action,
                            target: target.clone(),
                            rationale: format!(
                                "[{} · {}/{}] Execute {} on {}",
                                params.profile.name,
                                cur_provider,
                                cur_model,
                                action.as_str(),
                                target
                            ),
                        },
                    )
                    .with_origin(
                        &params.agent_id,
                        &params.profile.name,
                        cur_provider,
                        cur_model,
                    );

                    let req_id = req.request_id;
                    let (_req_cancel, rx) = pending.register(req.clone(), 300).await;
                    let _ = ctx
                        .bus
                        .emit(
                            Some(params.session_id),
                            DaemonEvent::InputRequested { request: req },
                        )
                        .await;

                    let resp = tokio::select! {
                        _ = ctx.cancel_token.cancelled() => {
                            let _ = pending.cancel(req_id).await;
                            let _ = ctx.bus.emit(
                                Some(params.session_id),
                                DaemonEvent::InputResolved {
                                    request_id: req_id,
                                    session_id: params.session_id,
                                    approved: Some(false),
                                    answer: None,
                                    selected_option: None,
                                    cancelled: true,
                                },
                            ).await;
                            return (false, Value::Null, Some("cancelled while awaiting approval".into()));
                        }
                        res = rx => match res {
                            Ok(r) => r,
                            Err(_) => return (false, Value::Null, Some("approval channel closed".into())),
                        }
                    };
                    if !resp.approved.unwrap_or(false) {
                        let reason = resp
                            .reason
                            .or(resp.answer)
                            .unwrap_or_else(|| "permission denied by user".into());
                        return (false, Value::Null, Some(reason));
                    }
                    if resp.remember_always {
                        let _ = ctx.permission_gate.remember_always(action, &target).await;
                    } else if resp.remember_for_session {
                        ctx.permission_gate.remember(action, &target, true).await;
                    }
                }
                Err(e) => return (false, Value::Null, Some(e.to_string())),
            }
        }
    }

    match tool_name {
        "read_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let s = args
                .get("start_line")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let e = args
                .get("end_line")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            if let Some(cached) = exploration_cache.check_read_file(p, s, e) {
                return (
                    true,
                    serde_json::json!({
                        "cached": cached,
                        "notice": "Duplicate read_file call blocked: proceed to editing/implementing.",
                    }),
                    None,
                );
            }
            match crate::tools::read_file(ws, p, s, e) {
                Ok(out) => {
                    if out.ok {
                        exploration_cache.record_read_file(p, s, e, out.value.clone());
                    }
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "write_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let c = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::write_file(ws, p, c) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "edit_file" => match crate::tools::parse_edit_file_args(args) {
            Ok((p, old_t, new_t, all)) => match crate::tools::edit_file(ws, p, old_t, new_t, all) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            },
            Err(err) => (false, Value::Null, Some(err.to_string())),
        },
        "replace_lines" => match crate::tools::parse_replace_lines_args(args) {
            Ok((p, start_line, end_line, new_content, anchor)) => {
                match crate::tools::replace_lines(ws, p, start_line, end_line, new_content, anchor)
                {
                    Ok(val) => {
                        changed_files.insert(p.to_string());
                        exploration_cache.invalidate_file(p);
                        (true, val, None)
                    }
                    Err(err) => (false, Value::Null, Some(err.to_string())),
                }
            }
            Err(err) => (false, Value::Null, Some(err.to_string())),
        },
        "append_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let c = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::append_file(ws, p, c) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "list_dir" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            let d = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
            if let Some(cached) = exploration_cache.check_list_dir(p, d) {
                return (
                    true,
                    serde_json::json!({
                        "cached": cached,
                        "notice": "Duplicate exploration call blocked: reuse the cached listing above and proceed to writing/editing code.",
                    }),
                    None,
                );
            }
            match crate::tools::list_dir(ws, p, d) {
                Ok(out) => {
                    if out.ok {
                        exploration_cache.record_list_dir(p, d, out.value.clone());
                    }
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "grep_search" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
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
            match crate::tools::grep_search_v2(ws, pat, path, glob, max_results, case_insensitive) {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "glob_files" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
            let path = args.get("path").and_then(|v| v.as_str());
            let max_results = args
                .get("max_results")
                .and_then(|v| v.as_u64())
                .unwrap_or(200) as usize;
            match crate::tools::glob_files(ws, pat, path, max_results) {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "delete_file" => {
            let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            match crate::tools::delete_file(ws, p) {
                Ok(out) => {
                    changed_files.insert(p.to_string());
                    exploration_cache.invalidate_file(p);
                    (out.ok, out.value, None)
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "http_probe" => {
            let method = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let headers = args.get("headers").and_then(|v| v.as_object());
            let body = args.get("body").and_then(|v| v.as_str());
            let timeout_ms = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(10_000);
            match crate::tools::http_probe(
                method,
                url,
                headers,
                body,
                timeout_ms,
                ctx.config.http_probe_allow_external,
            )
            .await
            {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "wait_for_port" => {
            let host = args
                .get("host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1");
            let port = args.get("port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(15);
            match crate::tools::wait_for_port(host, port, timeout_secs).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "sleep_ms" => {
            let ms = args.get("ms").and_then(|v| v.as_u64()).unwrap_or(500);
            match crate::tools::sleep_ms(ms).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "run_shell" => {
            let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(reason) = crate::permission::check_dangerous_global_kill(command) {
                return (false, Value::Null, Some(reason));
            }
            let t_ms = args.get("timeout_ms").and_then(|v| v.as_u64()).or(Some(
                ctx.config.tool_default_timeout_secs.saturating_mul(1000),
            ));
            match crate::tools::run_shell(ws, command, None, None, t_ms, &ctx.secret_vault).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "ast_map" => {
            let Some(ref indexer) = ctx.ast_indexer else {
                return (false, Value::Null, Some("AST indexer unavailable".into()));
            };
            let rel = args.get("path").and_then(|v| v.as_str());
            let max_s = args
                .get("max_symbols")
                .and_then(|v| v.as_u64())
                .unwrap_or(80) as usize;
            match indexer.ast_map(ws, rel, max_s).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "read_symbol" => {
            let Some(ref indexer) = ctx.ast_indexer else {
                return (false, Value::Null, Some("AST indexer unavailable".into()));
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let sym = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("");
            match indexer.read_symbol(ws, rel, sym, 2).await {
                Ok(out) => (out.ok, out.value, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "search_capabilities" => {
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let lim = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(6) as usize;
            match ctx.registry.search(q, lim).await {
                Ok(caps) => (true, serde_json::json!({ "capabilities": caps }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "load_skill" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match ctx.registry.load_skill_in(Some(ws), name).await {
                Ok(Some(loaded)) => (
                    true,
                    serde_json::to_value(loaded).unwrap_or(Value::Null),
                    None,
                ),
                Ok(None) => (
                    false,
                    Value::Null,
                    Some(format!("skill '{name}' not found")),
                ),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "invoke_python_tool" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let call_args = args
                .get("args")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            match ctx
                .registry
                .list(Some(fero_protocol::CapabilityKind::PythonTool), None)
                .await
            {
                Ok(list) => {
                    if let Some(cap) = list.into_iter().find(|c| c.name == name) {
                        let script = ws.join(&cap.entrypoint_path);
                        let req =
                            fero_protocol::JsonRpcRequest::new("swarm-py", "invoke", call_args);
                        match ctx.sandbox.invoke(&script, req, Some(&cap.id)).await {
                            Ok(res) => (
                                !res.response.is_error(),
                                res.response.result.unwrap_or(Value::Null),
                                res.response.error.map(|e| e.message),
                            ),
                            Err(err) => (false, Value::Null, Some(err.to_string())),
                        }
                    } else {
                        (
                            false,
                            Value::Null,
                            Some(format!("python tool '{name}' not found")),
                        )
                    }
                }
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "invoke_mcp_tool" => {
            let Some(ref mcp) = ctx.mcp_manager else {
                return (false, Value::Null, Some("MCP manager unavailable".into()));
            };
            let srv = args.get("server").and_then(|v| v.as_str()).unwrap_or("");
            let tl = args.get("tool").and_then(|v| v.as_str()).unwrap_or("");
            let arguments = args
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            match mcp.call_tool(srv, tl, arguments).await {
                Ok(val) => (true, val, None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "blackboard_put" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let val = args.get("value").cloned().unwrap_or(Value::Null);
            match ctx
                .blackboard
                .set(params.session_id, &params.agent_id, key, &val)
                .await
            {
                Ok(()) => (true, serde_json::json!({ "ok": true, "key": key }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "blackboard_get" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            match ctx.blackboard.get(params.session_id, key).await {
                Ok(val) => (true, serde_json::json!({ "key": key, "value": val }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "send_agent_message" => {
            let to = args
                .get("to_agent")
                .and_then(|v| v.as_str())
                .unwrap_or("broadcast");
            let subj = args.get("subject").and_then(|v| v.as_str()).unwrap_or("");
            let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let msg = ctx
                .mailbox
                .send(crate::swarm::mailbox::MailboxSendRequest {
                    session_id: params.session_id,
                    run_id: &params.run_id,
                    from_agent: &params.agent_id,
                    to_agent: to,
                    subject: subj,
                    body,
                    storage: Some(&ctx.storage),
                    bus: Some(&ctx.bus),
                })
                .await;
            (true, serde_json::to_value(msg).unwrap_or(Value::Null), None)
        }
        "read_agent_messages" => {
            let msgs = ctx.mailbox.drain_unread(&params.agent_id);
            (true, serde_json::json!({ "messages": msgs }), None)
        }
        "remember_agent_note" => {
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let note = args.get("note").and_then(|v| v.as_str()).unwrap_or("");
            if key.trim().is_empty() || note.trim().is_empty() {
                return (false, Value::Null, Some("key and note are required".into()));
            }
            match ctx
                .storage
                .upsert_agent_memory(project_id, &params.profile.name, key.trim(), note.trim())
                .await
            {
                Ok(()) => (true, serde_json::json!({ "saved": true, "key": key }), None),
                Err(err) => (false, Value::Null, Some(err.to_string())),
            }
        }
        "ask_user" => {
            let Some(ref pending) = ctx.pending_inputs else {
                return (false, Value::Null, Some("HITL unavailable".into()));
            };
            let q = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let opts: Vec<String> = args
                .get("options")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let req = InputRequest::new(
                params.session_id,
                &params.agent_id,
                InputKind::ClarificationQuestion {
                    prompt: q.to_string(),
                    options: opts,
                    allow_freeform: true,
                },
            )
            .with_origin(
                &params.agent_id,
                &params.profile.name,
                cur_provider,
                cur_model,
            );
            let req_id = req.request_id;
            let (_req_cancel, rx) = pending.register(req.clone(), 300).await;
            let _ = ctx
                .bus
                .emit(
                    Some(params.session_id),
                    DaemonEvent::InputRequested { request: req },
                )
                .await;
            let resp = tokio::select! {
                _ = ctx.cancel_token.cancelled() => {
                    let _ = pending.cancel(req_id).await;
                    let _ = ctx.bus.emit(
                        Some(params.session_id),
                        DaemonEvent::InputResolved {
                            request_id: req_id,
                            session_id: params.session_id,
                            approved: None,
                            answer: None,
                            selected_option: None,
                            cancelled: true,
                        },
                    ).await;
                    return (false, Value::Null, Some("cancelled while awaiting user answer".into()));
                }
                res = rx => match res {
                    Ok(r) => r,
                    Err(_) => return (false, Value::Null, Some("user answer channel closed".into())),
                }
            };
            (
                true,
                serde_json::json!({ "answer": resp.answer.or(resp.selected_option).unwrap_or_default() }),
                None,
            )
        }
        other => {
            let mut reg = crate::tool_platform::CapabilityToolRegistry::new();
            reg.register_provider(Arc::new(crate::web_browse::WebBrowseProvider::default()));
            if let Some(ref bm) = ctx.browser_manager {
                reg.register_provider(Arc::new(crate::browser::provider::BrowserProvider::new(
                    bm.clone(),
                )));
            }
            if let Some(ref im) = ctx.interaction_manager {
                reg.register_provider(Arc::new(
                    crate::interaction::provider::InteractionProvider::new(im.clone()),
                ));
            }
            let executor = crate::agent::UnifiedToolExecutor::new(Arc::new(reg));
            let scope = crate::agent::ExecutionScope::for_worker(
                ws.to_path_buf(),
                &params.profile.name,
                params.owned_paths.clone(),
                vec![
                    fero_protocol::CapabilityTag::WebBrowse,
                    fero_protocol::CapabilityTag::DesktopInteraction,
                ],
                false,
            )
            .with_agent_id(&params.agent_id);
            match executor.execute(&scope, other, args).await {
                Ok(Some(out)) => (out.ok, out.value, None),
                Ok(None) => (
                    false,
                    Value::Null,
                    Some(format!("unknown subagent tool '{other}'")),
                ),
                Err(e) => (false, Value::Null, Some(e.to_string())),
            }
        }
    }
}
