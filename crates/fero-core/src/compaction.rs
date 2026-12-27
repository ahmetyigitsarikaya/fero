//! Artifact-aware context compaction:
//! - Capped dynamic compaction threshold (`compute_compaction_threshold`)
//! - Pruning superseded `write_file` payloads and old failed `edit_file` / `run_shell` outputs
//! - Formatting a pinned context block (`PlanDocument` + `ContractSpec` + `TaskChecklistItem`s + `FileMutationLedger`)

use std::collections::HashMap;
use std::fmt::Write;

use fero_protocol::{PlanDocument, TaskChecklistItem};

use crate::completion_guard::FileMutationLedger;
use crate::llm::types::LlmMessage;

/// Compute the token threshold at which context compaction should trigger,
/// capped by `ceiling` (e.g. 55% of 200K = 110K -> capped at 60,000).
pub fn compute_compaction_threshold(context_window: usize, ratio: f32, ceiling: usize) -> usize {
    if !ratio.is_finite() || ratio <= 0.0 || context_window == 0 || ceiling == 0 {
        return 0;
    }
    let scaled = ((context_window as f64) * (ratio as f64)).floor();
    if scaled <= 0.0 {
        return 0;
    }
    let as_usize = if scaled >= usize::MAX as f64 {
        usize::MAX
    } else {
        scaled as usize
    };
    as_usize.min(ceiling)
}

/// Prune superseded artifact payloads from conversation history:
/// 1. When the same file path has multiple `write_file` calls, replace all older `write_file`
///    `content` payloads with `"[superseded by write_file at turn N]"`.
/// 2. For failed `edit_file` or failed `run_shell` tool results older than 3 turns from the end,
///    compress long bodies (`> 300` chars) to a 1-line summary.
///
/// Returns the total number of pruned/compressed entries.
pub fn prune_superseded_artifacts(messages: &mut [LlmMessage]) -> usize {
    let mut pruned = 0usize;

    // 1. Track latest write_file per normalized path and map tool_call_id -> tool_name
    let mut latest_write_by_path: HashMap<String, (usize, usize)> = HashMap::new();
    let mut write_locations: Vec<(usize, usize, String)> = Vec::new();
    let mut call_names_by_id: HashMap<String, String> = HashMap::new();

    for (msg_idx, msg) in messages.iter().enumerate() {
        if msg.role != "assistant" {
            continue;
        }
        for (tc_idx, tc) in msg.tool_calls.iter().enumerate() {
            call_names_by_id.insert(tc.id.clone(), tc.name.clone());
            if tc.name == "write_file" {
                if let Some(path) = extract_write_file_path(&tc.arguments) {
                    latest_write_by_path.insert(path.clone(), (msg_idx, tc_idx));
                    write_locations.push((msg_idx, tc_idx, path));
                }
            }
        }
    }

    for (msg_idx, tc_idx, path) in write_locations {
        let Some(&(latest_msg_idx, latest_tc_idx)) = latest_write_by_path.get(&path) else {
            continue;
        };
        if (msg_idx, tc_idx) == (latest_msg_idx, latest_tc_idx) {
            continue;
        }
        if let Some(tc) = messages
            .get_mut(msg_idx)
            .and_then(|m| m.tool_calls.get_mut(tc_idx))
        {
            if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&tc.arguments) {
                if let Some(obj) = val.as_object_mut() {
                    let placeholder =
                        format!("[superseded by write_file at turn {latest_msg_idx}]");
                    let key = if obj.contains_key("content") {
                        Some("content")
                    } else if obj.contains_key("Content") {
                        Some("Content")
                    } else {
                        None
                    };
                    if let Some(k) = key {
                        let already_pruned = obj
                            .get(k)
                            .and_then(|v| v.as_str())
                            .map(|s| s == placeholder)
                            .unwrap_or(false);
                        if !already_pruned {
                            obj.insert(k.to_string(), serde_json::Value::String(placeholder));
                            if let Ok(serialized) = serde_json::to_string(&val) {
                                tc.arguments = serialized;
                                pruned += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Compress old (> 3 full turns / ~6 messages from end) failed edit_file / run_shell tool results (> 300 chars)
    let total_msgs = messages.len();
    for (msg_idx, msg) in messages.iter_mut().enumerate() {
        if msg_idx + 6 >= total_msgs {
            continue;
        }
        if msg.role != "tool" {
            continue;
        }
        let Some(ref call_id) = msg.tool_call_id else {
            continue;
        };
        let Some(tool_name) = call_names_by_id.get(call_id) else {
            continue;
        };
        if tool_name != "edit_file" && tool_name != "run_shell" {
            continue;
        }
        let Some(ref body) = msg.content else {
            continue;
        };
        if body.len() <= 300 || !looks_like_failed_tool_output(body) {
            continue;
        }

        let summary = summarize_failed_tool_output(tool_name, body);
        msg.content = Some(summary);
        pruned += 1;
    }

    pruned
}

fn extract_write_file_path(arguments: &str) -> Option<String> {
    let val = serde_json::from_str::<serde_json::Value>(arguments).ok()?;
    let raw = val
        .get("path")
        .or_else(|| val.get("file_path"))
        .or_else(|| val.get("TargetFile"))
        .and_then(|v| v.as_str())?;
    let norm = raw.trim().replace('\\', "/");
    Some(norm.strip_prefix("./").unwrap_or(&norm).to_string())
}

fn looks_like_failed_tool_output(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    if lower.contains("\"ok\":false")
        || lower.contains("\"ok\": false")
        || lower.contains("\"success\":false")
        || lower.contains("\"success\": false")
        || lower.contains("error:")
        || lower.contains("failed")
        || lower.contains("traceback")
        || lower.contains("panic")
    {
        return true;
    }

    // Check non-zero exit_code markers
    for marker in ["\"exit_code\":", "exit code:", "exit_code="] {
        if let Some(pos) = lower.find(marker) {
            let rest = lower[pos + marker.len()..].trim_start();
            let digits: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(code) = digits.parse::<i32>() {
                if code != 0 {
                    return true;
                }
            }
        }
    }

    false
}

fn summarize_failed_tool_output(tool_name: &str, body: &str) -> String {
    let first_line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed");
    let clipped: String = first_line.chars().take(120).collect();
    format!(
        "[compressed failed {tool_name} output ({} chars): {clipped}]",
        body.len()
    )
}

/// Format a pinned context block preserving the active `PlanDocument`, `ContractSpec`,
/// `TaskChecklistItem`s, and `FileMutationLedger` summary across context compaction.
pub fn build_pinned_context_block(
    plan: Option<&PlanDocument>,
    checklist: &[TaskChecklistItem],
    ledger: &FileMutationLedger,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## Pinned Execution Context");

    if let Some(plan) = plan {
        let _ = writeln!(
            out,
            "\n### Active Plan (`{}` | `{}`)\nGoal: {}",
            plan.plan_id, plan.complexity, plan.goal
        );

        let contract = &plan.contract;
        if !contract.api_routes.is_empty()
            || !contract.response_shapes.is_empty()
            || !contract.db_schema_notes.is_empty()
            || !contract.dom_ids_and_classes.is_empty()
        {
            let _ = writeln!(out, "\n### Contract");
            if !contract.api_routes.is_empty() {
                let _ = writeln!(out, "- API Routes: {}", contract.api_routes.join(", "));
            }
            if !contract.response_shapes.is_empty() {
                let _ = writeln!(
                    out,
                    "- Response Shapes: {}",
                    contract.response_shapes.join(", ")
                );
            }
            if !contract.db_schema_notes.is_empty() {
                let _ = writeln!(out, "- DB Schema: {}", contract.db_schema_notes.join(", "));
            }
            if !contract.dom_ids_and_classes.is_empty() {
                let _ = writeln!(
                    out,
                    "- DOM IDs/Classes: {}",
                    contract.dom_ids_and_classes.join(", ")
                );
            }
        }

        if !plan.tasks.is_empty() {
            let _ = writeln!(out, "\n### Plan Tasks");
            for task in &plan.tasks {
                let _ = writeln!(
                    out,
                    "- [{}] `{}` ({}): {}",
                    task.status, task.id, task.role, task.title
                );
            }
        }
    }

    if !checklist.is_empty() {
        let _ = writeln!(out, "\n### Checklist");
        for item in checklist {
            let _ = writeln!(out, "- [{}] `{}`: {}", item.status, item.id, item.title);
        }
    }

    let _ = writeln!(out, "\n### File Mutation Ledger");
    let mutated = ledger.mutated_files();
    if mutated.is_empty() {
        let _ = writeln!(out, "- Mutated files: (none)");
    } else {
        let _ = writeln!(out, "- Mutated files: {}", mutated.join(", "));
    }
    let temps = ledger.temp_files();
    if !temps.is_empty() {
        let _ = writeln!(out, "- Temp/helper files: {}", temps.join(", "));
    }
    match &ledger.last_test_run {
        Some(run) => {
            let _ = writeln!(
                out,
                "- Last test run: `{}` (exit_code={}, mutated_after_last_test={})",
                run.command, run.exit_code, ledger.mutated_after_last_test
            );
        }
        None => {
            let _ = writeln!(out, "- Last test run: (none)");
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::types::LlmToolCall;
    use fero_protocol::{ContractSpec, PlanTaskSpec};

    #[test]
    fn compaction_threshold_respects_ratio_and_ceiling() {
        assert_eq!(compute_compaction_threshold(200_000, 0.55, 60_000), 60_000);
        assert_eq!(compute_compaction_threshold(64_000, 0.55, 60_000), 35_200);
        assert_eq!(compute_compaction_threshold(200_000, 0.0, 60_000), 0);
    }

    #[test]
    fn prune_superseded_artifacts_keeps_latest_write_and_compresses_old_failures() {
        let make_write = |id: &str, path: &str, content: &str| LlmMessage {
            role: "assistant".into(),
            content: None,
            tool_calls: vec![LlmToolCall {
                id: id.into(),
                name: "write_file".into(),
                arguments: serde_json::json!({
                    "path": path,
                    "content": content,
                })
                .to_string(),
            }],
            tool_call_id: None,
            images: vec![],
        };

        let long_err = format!("Error: build failed with exit_code=1\n{}", "x".repeat(400));

        let mut messages = vec![
            make_write("c1", "src/app.rs", "version 1"),
            LlmMessage {
                role: "assistant".into(),
                content: None,
                tool_calls: vec![LlmToolCall {
                    id: "sh1".into(),
                    name: "run_shell".into(),
                    arguments: "{\"command\":\"cargo test\"}".into(),
                }],
                tool_call_id: None,
                images: vec![],
            },
            LlmMessage {
                role: "tool".into(),
                content: Some(long_err),
                tool_calls: vec![],
                tool_call_id: Some("sh1".into()),
                images: vec![],
            },
            make_write("c2", "src/app.rs", "version 2"),
            make_write("c3", "src/app.rs", "version 3"),
            LlmMessage {
                role: "user".into(),
                content: Some("recent turn 1".into()),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            },
            LlmMessage {
                role: "assistant".into(),
                content: Some("recent turn 2".into()),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            },
            LlmMessage {
                role: "user".into(),
                content: Some("recent turn 3".into()),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            },
            LlmMessage {
                role: "assistant".into(),
                content: Some("recent turn 4".into()),
                tool_calls: vec![],
                tool_call_id: None,
                images: vec![],
            },
        ];

        let pruned = prune_superseded_artifacts(&mut messages);
        assert_eq!(pruned, 3); // 2 superseded write_file calls + 1 old failed run_shell (outside last 6 msgs)

        let arg0: serde_json::Value =
            serde_json::from_str(&messages[0].tool_calls[0].arguments).unwrap();
        assert_eq!(arg0["content"], "[superseded by write_file at turn 4]");

        let arg3: serde_json::Value =
            serde_json::from_str(&messages[3].tool_calls[0].arguments).unwrap();
        assert_eq!(arg3["content"], "[superseded by write_file at turn 4]");

        let arg4: serde_json::Value =
            serde_json::from_str(&messages[4].tool_calls[0].arguments).unwrap();
        assert_eq!(arg4["content"], "version 3");

        let shell_out = messages[2].content.as_deref().unwrap();
        assert!(shell_out.starts_with("[compressed failed run_shell output"));
        assert!(!shell_out.contains('\n'));
    }

    #[test]
    fn build_pinned_context_block_includes_plan_contract_checklist_and_ledger() {
        let plan = PlanDocument {
            plan_id: "plan_1".into(),
            goal: "Ship Track D".into(),
            complexity: "auto_plan".into(),
            contract: ContractSpec {
                api_routes: vec!["GET /health".into()],
                response_shapes: vec!["{ ok: boolean }".into()],
                db_schema_notes: vec![],
                dom_ids_and_classes: vec![],
            },
            tasks: vec![PlanTaskSpec {
                id: "t1".into(),
                title: "Implement guard".into(),
                role: "coder".into(),
                owned_paths: vec!["src/completion_guard.rs".into()],
                depends_on: vec![],
                acceptance_criteria: vec![],
                status: "completed".into(),
                tdd_first: false,
                wave: 1,
            }],
            verification_commands: vec!["cargo test".into()],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let checklist = vec![TaskChecklistItem {
            id: "1".into(),
            title: "Verify".into(),
            status: "completed".into(),
        }];
        let mut ledger = FileMutationLedger::new();
        ledger.record_mutation("src/completion_guard.rs");
        ledger.record_test_run("cargo test", 0);

        let block = build_pinned_context_block(Some(&plan), &checklist, &ledger);
        assert!(block.contains("Ship Track D"));
        assert!(block.contains("GET /health"));
        assert!(block.contains("Implement guard"));
        assert!(block.contains("src/completion_guard.rs"));
        assert!(block.contains("exit_code=0"));
    }
}
