//! Filesystem read, write, edit, diff, and delete tools.

use super::{resolve_workspace_path, ToolOutput};
use crate::error::{CoreError, Result};
use serde_json::Value;
use std::path::Path;

pub fn read_file(
    workspace: &Path,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<ToolOutput> {
    let target = resolve_workspace_path(workspace, path)?;
    let content = std::fs::read_to_string(&target)?;
    let lines: Vec<&str> = content.lines().collect();
    let start = start_line.unwrap_or(1).saturating_sub(1);
    let end = end_line
        .unwrap_or(lines.len())
        .min(lines.len())
        .min(start.saturating_add(400));
    let sliced = lines.get(start..end).unwrap_or(&[]).join("\n");
    let truncated = end < lines.len();
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({ "path": path, "content": sliced, "truncated": truncated, "start_line": start.saturating_add(1), "end_line": end }),
    })
}

pub fn compute_unified_diff(path: &str, before: &str, after: &str) -> (String, usize, usize) {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < old_lines.len().saturating_sub(prefix)
        && suffix < new_lines.len().saturating_sub(prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid_end = old_lines.len().saturating_sub(suffix);
    let new_mid_end = new_lines.len().saturating_sub(suffix);

    let removed = old_mid_end.saturating_sub(prefix);
    let added = new_mid_end.saturating_sub(prefix);

    let ctx = 2usize;
    let hunk_old_start = prefix.saturating_sub(ctx);
    let hunk_old_end = (old_mid_end + ctx).min(old_lines.len());
    let hunk_new_start = prefix.saturating_sub(ctx);
    let hunk_new_end = (new_mid_end + ctx).min(new_lines.len());

    let mut out = String::new();
    out.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
    if removed == 0 && added == 0 {
        return (out, 0, 0);
    }

    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        hunk_old_start + 1,
        hunk_old_end.saturating_sub(hunk_old_start),
        hunk_new_start + 1,
        hunk_new_end.saturating_sub(hunk_new_start),
    ));

    for line in &old_lines[hunk_old_start..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_mid_end] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_mid_end] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_mid_end..hunk_old_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }

    (out, added, removed)
}

fn restore_line_endings(lf_text: &str, uses_crlf: bool) -> String {
    let normalized = lf_text.replace("\r\n", "\n");
    if uses_crlf {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    }
}

fn format_ambiguous_matches_error(content_lf: &str, match_offsets: &[usize]) -> CoreError {
    let mut details = Vec::with_capacity(match_offsets.len());
    for &byte_idx in match_offsets {
        let line_num = content_lf[..byte_idx]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let line_start = content_lf[..byte_idx]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let line_end = content_lf[line_start..]
            .find('\n')
            .map(|p| line_start + p)
            .unwrap_or(content_lf.len());
        let raw_preview = content_lf[line_start..line_end].trim();
        let preview = if raw_preview.chars().count() > 72 {
            let truncated: String = raw_preview.chars().take(69).collect();
            format!("{truncated}...")
        } else {
            raw_preview.to_string()
        };
        details.push(format!("line {line_num} (`{preview}`)"));
    }
    CoreError::Config(format!(
        "old_text is ambiguous ({} matches) at: {}. Provide more surrounding context or pass replace_all=true.",
        match_offsets.len(),
        details.join(", ")
    ))
}

fn line_similarity(a: &str, b: &str) -> f64 {
    let ta = a.trim();
    let tb = b.trim();
    if ta.is_empty() && tb.is_empty() {
        return 1.0;
    }
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    if ta == tb {
        return 1.0;
    }
    let a_chars: Vec<char> = ta.chars().collect();
    let b_chars: Vec<char> = tb.chars().collect();
    if a_chars.len() < 2 || b_chars.len() < 2 {
        return if a_chars == b_chars { 1.0 } else { 0.0 };
    }
    let mut b_bigrams: Vec<(char, char)> = b_chars.windows(2).map(|w| (w[0], w[1])).collect();
    let mut hits = 0usize;
    let a_total = a_chars.len() - 1;
    let b_total = b_bigrams.len();
    for w in a_chars.windows(2) {
        let bg = (w[0], w[1]);
        if let Some(pos) = b_bigrams.iter().position(|&x| x == bg) {
            hits += 1;
            b_bigrams.swap_remove(pos);
        }
    }
    (2.0 * hits as f64) / (a_total + b_total) as f64
}

fn format_no_match_error(content_lf: &str, old_lf: &str) -> CoreError {
    let c_lines: Vec<&str> = content_lf.lines().collect();
    let o_lines: Vec<&str> = old_lf.lines().collect();
    if c_lines.is_empty() || o_lines.is_empty() {
        return CoreError::Config(
            "old_text not found (file or search block is empty). Use replace_lines or write_file if needed.".into(),
        );
    }
    let win = o_lines.len().min(c_lines.len());
    let mut best_start = 0usize;
    let mut best_score = -1.0f64;
    for start in 0..=c_lines.len().saturating_sub(win) {
        let mut sum = 0.0f64;
        for j in 0..win {
            sum += line_similarity(c_lines[start + j], o_lines[j]);
        }
        let avg = sum / win as f64;
        if avg > best_score {
            best_score = avg;
            best_start = start;
        }
    }
    let start_line = best_start + 1;
    let end_line = best_start + win;
    let preview_end = (best_start + win).min(best_start + 6);
    let mut snippet = String::new();
    for (idx, line) in c_lines
        .iter()
        .enumerate()
        .take(preview_end)
        .skip(best_start)
    {
        snippet.push_str(&format!("{:>4} | {}\n", idx + 1, line));
    }
    if best_start + win > preview_end {
        snippet.push_str("  ...\n");
    }
    CoreError::Config(format!(
        "old_text not found. Closest match at lines {start_line}..{end_line} (similarity {:.0}%):\n{snippet}Hint: check exact indentation/content or use replace_lines({start_line}, {end_line}, ...).",
        best_score.max(0.0) * 100.0
    ))
}

fn find_trim_end_line_matches(c_lines: &[&str], o_lines: &[&str]) -> Vec<usize> {
    if o_lines.is_empty() || c_lines.len() < o_lines.len() {
        return Vec::new();
    }
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i <= c_lines.len() - o_lines.len() {
        let matched =
            (0..o_lines.len()).all(|j| c_lines[i + j].trim_end() == o_lines[j].trim_end());
        if matched {
            starts.push(i);
            i += o_lines.len();
        } else {
            i += 1;
        }
    }
    starts
}

fn line_index_to_byte_offset(lines: &[&str], line_idx: usize) -> usize {
    lines[..line_idx].iter().map(|l| l.len() + 1).sum()
}

pub fn edit_file(
    workspace: &Path,
    path: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<ToolOutput> {
    if path.trim().is_empty() {
        return Err(CoreError::Config(
            "edit_file: 'path' cannot be empty".into(),
        ));
    }
    if old_text.is_empty() {
        return Err(CoreError::Config(
            "edit_file: 'old_text' cannot be empty".into(),
        ));
    }
    let target = resolve_workspace_path(workspace, path)?;
    if target.is_dir() {
        return Err(CoreError::Config(format!(
            "edit_file: '{path}' is a directory, not a file"
        )));
    }
    let content = std::fs::read_to_string(&target)?;
    let uses_crlf = content.contains("\r\n");

    // Stage 1: Exact string match
    let exact_offsets: Vec<usize> = content
        .match_indices(old_text)
        .map(|(idx, _)| idx)
        .collect();
    if !exact_offsets.is_empty() {
        if exact_offsets.len() > 1 && !replace_all {
            let content_lf = content.replace("\r\n", "\n");
            let lf_offsets: Vec<usize> = exact_offsets
                .iter()
                .map(|&off| content[..off].replace("\r\n", "\n").len())
                .collect();
            return Err(format_ambiguous_matches_error(&content_lf, &lf_offsets));
        }
        let adapted_new = restore_line_endings(new_text, uses_crlf);
        let updated = if replace_all {
            content.replace(old_text, &adapted_new)
        } else {
            content.replacen(old_text, &adapted_new, 1)
        };
        let (diff, added_lines, removed_lines) = compute_unified_diff(path, &content, &updated);
        crate::config::atomic_write_string(&target, &updated)?;
        return Ok(ToolOutput {
            ok: true,
            value: serde_json::json!({
                "path": path,
                "file_path": path,
                "replacements": if replace_all { exact_offsets.len() } else { 1 },
                "added_lines": added_lines,
                "removed_lines": removed_lines,
                "diff": diff,
            }),
        });
    }

    // Stage 2: Line-ending normalized match (\r\n -> \n)
    let content_lf = content.replace("\r\n", "\n");
    let old_lf = old_text.replace("\r\n", "\n");
    let new_lf = new_text.replace("\r\n", "\n");
    let lf_offsets: Vec<usize> = content_lf
        .match_indices(&old_lf)
        .map(|(idx, _)| idx)
        .collect();
    if !lf_offsets.is_empty() {
        if lf_offsets.len() > 1 && !replace_all {
            return Err(format_ambiguous_matches_error(&content_lf, &lf_offsets));
        }
        let updated_lf = if replace_all {
            content_lf.replace(&old_lf, &new_lf)
        } else {
            content_lf.replacen(&old_lf, &new_lf, 1)
        };
        let updated = restore_line_endings(&updated_lf, uses_crlf);
        let (diff, added_lines, removed_lines) = compute_unified_diff(path, &content, &updated);
        crate::config::atomic_write_string(&target, &updated)?;
        return Ok(ToolOutput {
            ok: true,
            value: serde_json::json!({
                "path": path,
                "file_path": path,
                "replacements": if replace_all { lf_offsets.len() } else { 1 },
                "added_lines": added_lines,
                "removed_lines": removed_lines,
                "diff": diff,
            }),
        });
    }

    // Stage 3: Line-ending normalized + trim_end() per-line match
    let c_lines: Vec<&str> = content_lf.split('\n').collect();
    let old_had_trailing_nl = old_lf.ends_with('\n');
    let old_for_lines = old_lf.strip_suffix('\n').unwrap_or(&old_lf);
    let o_lines: Vec<&str> = old_for_lines.split('\n').collect();
    let trim_starts = find_trim_end_line_matches(&c_lines, &o_lines);
    if !trim_starts.is_empty() {
        if trim_starts.len() > 1 && !replace_all {
            let byte_offsets: Vec<usize> = trim_starts
                .iter()
                .map(|&line_idx| line_index_to_byte_offset(&c_lines, line_idx))
                .collect();
            return Err(format_ambiguous_matches_error(&content_lf, &byte_offsets));
        }
        let new_for_lines = if old_had_trailing_nl {
            new_lf.strip_suffix('\n').unwrap_or(&new_lf)
        } else {
            new_lf.as_str()
        };
        let replacement_lines: Vec<&str> = if old_had_trailing_nl && new_lf.is_empty() {
            Vec::new()
        } else {
            new_for_lines.split('\n').collect()
        };

        let mut result_lines: Vec<String> = Vec::with_capacity(c_lines.len());
        let mut cursor = 0usize;
        let to_apply = if replace_all {
            trim_starts.as_slice()
        } else {
            &trim_starts[..1]
        };
        for &match_start in to_apply {
            while cursor < match_start {
                result_lines.push(c_lines[cursor].to_string());
                cursor += 1;
            }
            for &rep in &replacement_lines {
                result_lines.push(rep.to_string());
            }
            cursor += o_lines.len();
        }
        while cursor < c_lines.len() {
            result_lines.push(c_lines[cursor].to_string());
            cursor += 1;
        }
        let updated_lf = result_lines.join("\n");
        let updated = restore_line_endings(&updated_lf, uses_crlf);
        let (diff, added_lines, removed_lines) = compute_unified_diff(path, &content, &updated);
        crate::config::atomic_write_string(&target, &updated)?;
        return Ok(ToolOutput {
            ok: true,
            value: serde_json::json!({
                "path": path,
                "file_path": path,
                "replacements": to_apply.len(),
                "added_lines": added_lines,
                "removed_lines": removed_lines,
                "diff": diff,
            }),
        });
    }

    // Stage 4: Actionable 0-match diagnostic
    Err(format_no_match_error(&content_lf, &old_lf))
}

/// Replace an inclusive 1-based line range (`start_line..=end_line`) in `path`, optionally verifying
/// that the target slice contains `expected_anchor`, while preserving original line endings.
pub fn replace_lines(
    workspace: &Path,
    path: &str,
    start_line: usize,
    end_line: usize,
    new_content: &str,
    expected_anchor: Option<&str>,
) -> Result<Value> {
    if path.trim().is_empty() {
        return Err(CoreError::Config(
            "replace_lines: 'path' cannot be empty".into(),
        ));
    }
    let target = resolve_workspace_path(workspace, path)?;
    if target.is_dir() {
        return Err(CoreError::Config(format!(
            "replace_lines: '{path}' is a directory, not a file"
        )));
    }
    let content = std::fs::read_to_string(&target)?;
    let uses_crlf = content.contains("\r\n");
    let content_lf = content.replace("\r\n", "\n");
    let had_trailing_newline = content_lf.ends_with('\n');
    let mut lines: Vec<String> = content_lf.lines().map(ToString::to_string).collect();
    let total_lines = lines.len();

    if start_line == 0 || start_line > end_line || end_line > total_lines {
        return Err(CoreError::InvalidParams(format!(
            "replace_lines: invalid line range {start_line}..={end_line} for file with {total_lines} lines"
        )));
    }

    let target_slice = lines[start_line - 1..end_line].join("\n");
    if let Some(anchor) = expected_anchor {
        if !anchor.is_empty() {
            let anchor_lf = anchor.replace("\r\n", "\n").replace('\r', "");
            if !target_slice.contains(&anchor_lf) {
                return Err(CoreError::Config(format!(
                    "replace_lines: expected_anchor mismatch in lines {start_line}..={end_line}.\nExpected anchor:\n{anchor_lf}\nActual lines:\n{target_slice}"
                )));
            }
        }
    }

    let new_lf = new_content.replace("\r\n", "\n");
    let replacement_lines: Vec<String> = if new_lf.is_empty() {
        Vec::new()
    } else {
        let trimmed = new_lf.strip_suffix('\n').unwrap_or(&new_lf);
        trimmed.split('\n').map(ToString::to_string).collect()
    };

    let lines_replaced = end_line - start_line + 1;
    lines.splice((start_line - 1)..end_line, replacement_lines);

    let mut updated_lf = lines.join("\n");
    if had_trailing_newline && !updated_lf.is_empty() {
        updated_lf.push('\n');
    }
    let updated = restore_line_endings(&updated_lf, uses_crlf);
    let (diff, _, _) = compute_unified_diff(path, &content, &updated);
    crate::config::atomic_write_string(&target, &updated)?;

    Ok(serde_json::json!({
        "ok": true,
        "path": path,
        "diff": diff,
        "start_line": start_line,
        "end_line": end_line,
        "lines_replaced": lines_replaced,
    }))
}

pub fn write_file(workspace: &Path, path: &str, content: &str) -> Result<ToolOutput> {
    if path.trim().is_empty() {
        return Err(CoreError::Config(
            "write_file: 'path' cannot be empty".into(),
        ));
    }
    let target = resolve_workspace_path(workspace, path)?;
    if target.is_dir() {
        return Err(CoreError::Config(format!(
            "write_file: '{path}' is a directory, not a file"
        )));
    }
    let before = std::fs::read_to_string(&target).unwrap_or_default();
    let (diff, added_lines, removed_lines) = compute_unified_diff(path, &before, content);
    crate::config::atomic_write_string(&target, content)?;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "path": path,
            "file_path": path,
            "bytes": content.len(),
            "added_lines": added_lines,
            "removed_lines": removed_lines,
            "diff": diff,
        }),
    })
}

/// Append `content` to an existing file (or create it if missing) atomically, returning unified diff stats.
pub fn append_file(workspace: &Path, path: &str, content: &str) -> Result<ToolOutput> {
    if path.trim().is_empty() {
        return Err(CoreError::Config(
            "append_file: 'path' cannot be empty".into(),
        ));
    }
    let target = resolve_workspace_path(workspace, path)?;
    if target.is_dir() {
        return Err(CoreError::Config(format!(
            "append_file: '{path}' is a directory, not a file"
        )));
    }
    let before = std::fs::read_to_string(&target).unwrap_or_default();
    let mut updated = before.clone();
    updated.push_str(content);
    let (diff, added_lines, removed_lines) = compute_unified_diff(path, &before, &updated);
    crate::config::atomic_write_string(&target, &updated)?;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "path": path,
            "file_path": path,
            "appended_bytes": content.len(),
            "bytes": updated.len(),
            "added_lines": added_lines,
            "removed_lines": removed_lines,
            "diff": diff,
        }),
    })
}

pub fn delete_file(workspace: &Path, path: &str) -> Result<ToolOutput> {
    if path.trim().is_empty() {
        return Err(CoreError::InvalidParams(
            "delete_file: 'path' cannot be empty".into(),
        ));
    }
    let target = resolve_workspace_path(workspace, path)?;
    if target.is_dir() {
        return Err(CoreError::InvalidParams(format!(
            "delete_file: '{path}' is a directory, not a file"
        )));
    }
    std::fs::remove_file(&target)?;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "ok": true,
            "deleted": path,
        }),
    })
}
