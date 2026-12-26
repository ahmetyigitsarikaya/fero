//! Layer 5: Zero-Cost Observation Masking, Historical `<think>` Stripping,
//! and Rolling Vision Frame Enforcement (`ContextWindowCompiler`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::compaction::prune_superseded_artifacts;
use crate::llm::types::LlmMessage;

/// Strip `<think>...</think>` blocks from an assistant message body, preserving the
/// non-thinking answer text.
pub fn strip_think_tags(content: &str) -> String {
    if !content.contains("<think>") {
        return content.to_string();
    }
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + "<think>".len()..];
        if let Some(end) = after_start.find("</think>") {
            rest = &after_start[end + "</think>".len()..];
        } else {
            // Unclosed <think> tag — drop trailing thinking tail.
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

/// Compile `messages` in-place before an LLM call with zero extra LLM tokens:
/// 1. Strip `<think>` and `reasoning_content` from all completed historical assistant turns.
/// 2. Enforce Rolling Vision (`rolling_vision_max_frames`, keeping only the newest N frames).
/// 3. Mask tool outputs older than `mask_after_turns` turns from the tail into 1-line summaries.
/// 4. Immediately mask duplicate `read_file` / `write_file` observations for the same path.
/// 5. Prune superseded `write_file` / old failed `edit_file` / `run_shell` payloads.
///
/// Returns estimated tokens saved during this pass.
pub fn compile_context_window(
    messages: &mut [LlmMessage],
    mask_after_turns: usize,
    strip_historical_thinking: bool,
    rolling_vision_max_frames: usize,
    spill_root: Option<&Path>,
) -> u64 {
    let mut saved_chars = 0usize;
    let total = messages.len();

    // Map tool_call_id -> (tool_name, target_hint)
    let mut call_meta: HashMap<String, (String, String)> = HashMap::new();
    for msg in messages.iter() {
        if msg.role != "assistant" {
            continue;
        }
        for tc in &msg.tool_calls {
            let hint = extract_target_hint(&tc.name, &tc.arguments);
            call_meta.insert(tc.id.clone(), (tc.name.clone(), hint));
        }
    }

    // 1. Strip historical <think> blocks from completed turns.
    if strip_historical_thinking {
        for (idx, msg) in messages.iter_mut().enumerate() {
            if msg.role != "assistant" {
                continue;
            }
            if idx + 1 == total && msg.tool_calls.is_empty() {
                continue;
            }
            if let Some(ref mut content) = msg.content {
                if content.contains("<think>") {
                    let before = content.len();
                    *content = strip_think_tags(content);
                    saved_chars += before.saturating_sub(content.len());
                }
            }
        }
    }

    // 2. Enforce Rolling Vision cap (newest `rolling_vision_max_frames` images kept).
    let max_frames = rolling_vision_max_frames.max(1);
    let mut image_msg_indices = Vec::new();
    for (idx, msg) in messages.iter().enumerate() {
        if !msg.images.is_empty() {
            image_msg_indices.push(idx);
        }
    }
    if image_msg_indices.len() > max_frames {
        let drop_count = image_msg_indices.len() - max_frames;
        for &idx in &image_msg_indices[..drop_count] {
            if let Some(msg) = messages.get_mut(idx) {
                let removed = msg.images.len();
                msg.images.clear();
                saved_chars += removed * 2800;
                if !msg
                    .content
                    .as_deref()
                    .map(|c| c.contains("[Masked · vision frame"))
                    .unwrap_or(false)
                {
                    msg.content =
                        Some("[Masked · vision frame cleared by Rolling Vision]".to_string());
                }
            }
        }
    }

    // 3. Track newest read_file per path so older duplicate reads mask immediately.
    let mut latest_read_idx_by_path: HashMap<String, usize> = HashMap::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg.role != "tool" {
            continue;
        }
        if let Some(ref cid) = msg.tool_call_id {
            if let Some((name, hint)) = call_meta.get(cid) {
                if name == "read_file" && !hint.is_empty() {
                    latest_read_idx_by_path.insert(hint.clone(), idx);
                }
            }
        }
    }

    // Count assistant turns from the tail to know which tool results are older than `mask_after_turns`.
    let mut turns_from_end = vec![0usize; total];
    let mut seen_turns = 0usize;
    for idx in (0..total).rev() {
        turns_from_end[idx] = seen_turns;
        if messages[idx].role == "assistant" {
            seen_turns += 1;
        }
    }

    let mut already_masked_marker: HashSet<usize> = HashSet::new();
    for (idx, msg) in messages.iter_mut().enumerate() {
        if msg.role == "assistant" && turns_from_end[idx] >= mask_after_turns {
            // Prune heavy file-writing arguments from old completed assistant turns while keeping valid JSON.
            for tc in &mut msg.tool_calls {
                if matches!(
                    tc.name.as_str(),
                    "write_file" | "append_file" | "edit_file" | "replace_lines"
                ) && tc.arguments.len() > 240
                {
                    if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&tc.arguments) {
                        if let Some(obj) = val.as_object_mut() {
                            let path_hint = obj
                                .get("path")
                                .and_then(|v| v.as_str())
                                .unwrap_or("file")
                                .to_string();
                            let mut changed = false;
                            for key in [
                                "content",
                                "new_content",
                                "new_text",
                                "new_string",
                                "old_text",
                                "old_string",
                                "replacement",
                            ] {
                                if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
                                    if s.len() > 120 {
                                        let line_n = s.lines().count().max(1);
                                        let before_len = tc.arguments.len();
                                        obj.insert(
                                            key.to_string(),
                                            serde_json::Value::String(format!(
                                                "[omitted: {line_n} lines written to {path_hint}]"
                                            )),
                                        );
                                        changed = true;
                                        saved_chars += before_len.saturating_sub(80);
                                    }
                                }
                            }
                            if changed {
                                if let Ok(compact) = serde_json::to_string(&val) {
                                    tc.arguments = compact;
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        if msg.role != "tool" {
            continue;
        }
        let body = msg.content.as_deref().unwrap_or("");
        if body.starts_with("[Masked · ") || body.len() <= 180 {
            already_masked_marker.insert(idx);
            continue;
        }
        let cid = msg.tool_call_id.as_deref().unwrap_or("");
        let (tool_name, hint) = call_meta
            .get(cid)
            .cloned()
            .unwrap_or_else(|| ("tool".to_string(), String::new()));

        let is_shell = matches!(tool_name.as_str(), "run_shell" | "run_terminal");
        let is_error = body.contains("\"ok\":false")
            || body.starts_with("ERR")
            || (is_shell && body.contains("exit_code") && !body.contains("\"exit_code\":0"));

        // Keep failed `run_shell` outputs visible for at least 3 turns so the agent sees stack traces.
        if is_shell && is_error && turns_from_end[idx] < 3 {
            continue;
        }

        let is_duplicate_read = tool_name == "read_file"
            && !hint.is_empty()
            && latest_read_idx_by_path
                .get(&hint)
                .map(|&latest| latest != idx)
                .unwrap_or(false);

        if is_duplicate_read || turns_from_end[idx] >= mask_after_turns {
            let line_count = body.lines().count().max(1);
            let before = body.len();
            let status = if is_error { "ERR" } else { "OK" };
            let target_part = if hint.is_empty() {
                String::new()
            } else {
                format!("(\"{hint}\")")
            };
            let spill_exists = !cid.is_empty()
                && spill_root
                    .map(|root| {
                        let safe_id: String = cid
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                                    c
                                } else {
                                    '_'
                                }
                            })
                            .collect();
                        root.join(format!("{safe_id}.txt")).is_file()
                    })
                    .unwrap_or(false);
            let spill_part = if spill_exists {
                format!(" (spill: {cid})")
            } else {
                String::new()
            };
            let err_summary = if is_error {
                extract_error_line(body)
                    .map(|l| format!(" · {l}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            msg.content = Some(format!(
                "[Masked · {tool_name}{target_part} -> {status}, {line_count} lines{spill_part}{err_summary}]"
            ));
            saved_chars += before.saturating_sub(msg.content.as_deref().map(str::len).unwrap_or(0));
        }
    }

    // 4. Prune superseded write_file bodies & old failed tool results.
    let pruned = prune_superseded_artifacts(messages);
    saved_chars += pruned * 400;

    (saved_chars as f64 / 3.7).round() as u64
}

fn extract_target_hint(tool_name: &str, args: &str) -> String {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(args) else {
        return String::new();
    };
    match tool_name {
        "read_file" | "write_file" | "edit_file" | "replace_lines" | "append_file" => val
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "run_shell" | "run_terminal" => {
            let cmd = val
                .get("command")
                .or_else(|| val.get("cmd"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            cmd.chars().take(48).collect()
        }
        "grep_search" | "glob_files" => val
            .get("pattern")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

fn extract_error_line(body: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "SyntaxError:",
        "AssertionError:",
        "TypeError:",
        "ReferenceError:",
        "Error:",
        "error[E",
        "FAILED",
        "panicked at",
    ];
    for line in body.lines().rev() {
        let trimmed = line.trim();
        if MARKERS.iter().any(|m| trimmed.contains(m)) {
            let clipped: String = trimmed.chars().take(120).collect();
            return Some(clipped);
        }
    }
    None
}
