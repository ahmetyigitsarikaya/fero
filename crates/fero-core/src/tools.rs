//! Native built-in Rust tools for the Phase 2 agent loop.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::error::{CoreError, Result};

/// Lexically normalize an arbitrary path (resolving `.` and `..` without touching the filesystem).
fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

/// Resolve `path` strictly within `workspace`, accepting workspace-internal absolute paths
/// while blocking `..` traversal, external absolute escapes, and symlink escapes.
pub fn resolve_workspace_path(workspace: &Path, path: &str) -> Result<PathBuf> {
    let ws_canon_raw = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let ws_canon = strip_windows_verbatim_prefix(&ws_canon_raw);

    let input_path = strip_windows_verbatim_prefix(Path::new(path));
    let candidate = if input_path.is_absolute() || input_path.has_root() {
        lexically_normalize(&input_path)
    } else {
        let mut rel_norm = PathBuf::new();
        for comp in input_path.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(seg) => rel_norm.push(seg),
                Component::ParentDir => {
                    if !rel_norm.pop() {
                        return Err(CoreError::PermissionDenied("path escapes workspace".into()));
                    }
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(CoreError::PermissionDenied("path escapes workspace".into()));
                }
            }
        }
        ws_canon.join(rel_norm)
    };

    if candidate.exists() {
        let target_canon_raw = candidate
            .canonicalize()
            .unwrap_or_else(|_| candidate.clone());
        let target_canon = strip_windows_verbatim_prefix(&target_canon_raw);
        if !target_canon.starts_with(&ws_canon) {
            return Err(CoreError::PermissionDenied("path escapes workspace".into()));
        }
        return Ok(target_canon);
    }

    // Canonicalize the deepest existing ancestor so symlinks and Windows case differences are resolved.
    let mut tail = Vec::new();
    let mut cur = candidate.as_path();
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        } else {
            break;
        }
        match cur.parent() {
            Some(parent) => cur = parent,
            None => break,
        }
    }
    let base = if cur.exists() {
        let canon_raw = cur.canonicalize().unwrap_or_else(|_| cur.to_path_buf());
        strip_windows_verbatim_prefix(&canon_raw)
    } else {
        cur.to_path_buf()
    };
    let mut resolved = base;
    for seg in tail.into_iter().rev() {
        resolved.push(seg);
    }

    if !resolved.starts_with(&ws_canon) {
        return Err(CoreError::PermissionDenied("path escapes workspace".into()));
    }
    Ok(resolved)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolOutput {
    pub ok: bool,
    pub value: Value,
}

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

/// Maximum number of entries returned by a single `list_dir` call to prevent token explosion.
const MAX_LIST_DIR_ENTRIES: usize = 200;

/// Directories hidden from `list_dir` by default unless `include_hidden` is true or the
/// caller explicitly inspects inside that directory.
const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".fero",
    ".agent",
    ".git",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
    "dist",
    ".next",
];

pub fn list_dir(workspace: &Path, path: &str, depth: usize) -> Result<ToolOutput> {
    list_dir_with_options(workspace, path, depth, false)
}

pub fn list_dir_with_options(
    workspace: &Path,
    path: &str,
    depth: usize,
    include_hidden: bool,
) -> Result<ToolOutput> {
    let target = resolve_workspace_path(workspace, path)?;
    let ws_canon = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let norm_path = path.replace('\\', "/");
    let explicit_hidden = include_hidden
        || norm_path
            .split('/')
            .any(|seg| DEFAULT_IGNORED_DIRS.contains(&seg));
    let mut entries = Vec::new();
    let mut total_entries = 0usize;
    let mut truncated = false;
    list_dir_inner(
        &target,
        &ws_canon,
        0,
        depth,
        explicit_hidden,
        &mut entries,
        &mut total_entries,
        &mut truncated,
    )?;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "entries": entries,
            "total_entries": total_entries,
            "truncated": truncated,
        }),
    })
}

#[allow(clippy::too_many_arguments)]
fn list_dir_inner(
    root: &Path,
    workspace: &Path,
    current_depth: usize,
    max_depth: usize,
    include_hidden: bool,
    entries: &mut Vec<Value>,
    total_entries: &mut usize,
    truncated: &mut bool,
) -> Result<()> {
    if current_depth > max_depth {
        return Ok(());
    }
    let mut read_dir = std::fs::read_dir(root)?;
    while let Some(entry) = read_dir.next().transpose()? {
        let path = entry.path();
        let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
        if !include_hidden && DEFAULT_IGNORED_DIRS.contains(&name) {
            continue;
        }
        *total_entries = total_entries.saturating_add(1);
        if entries.len() < MAX_LIST_DIR_ENTRIES {
            let rel = path
                .strip_prefix(workspace)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            entries.push(serde_json::json!({
                "path": rel,
                "is_dir": path.is_dir(),
                "depth": current_depth
            }));
        } else {
            *truncated = true;
        }
        if path.is_dir() && current_depth < max_depth {
            list_dir_inner(
                &path,
                workspace,
                current_depth.saturating_add(1),
                max_depth,
                include_hidden,
                entries,
                total_entries,
                truncated,
            )?;
        }
    }
    Ok(())
}

pub fn grep_search(workspace: &Path, pattern: &str, limit: usize) -> Result<ToolOutput> {
    let re = regex::Regex::new(pattern)
        .map_err(|error| CoreError::Config(format!("invalid regex: {error}")))?;
    let mut matches = Vec::new();
    grep_dir(workspace, workspace, &re, limit, &mut matches)?;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({ "matches": matches, "limit": limit }),
    })
}

fn grep_dir(
    root: &Path,
    workspace: &Path,
    re: &regex::Regex,
    limit: usize,
    matches: &mut Vec<Value>,
) -> Result<()> {
    if matches.len() >= limit {
        return Ok(());
    }
    let mut read_dir = std::fs::read_dir(root)?;
    while let Some(entry) = read_dir.next().transpose()? {
        if matches.len() >= limit {
            break;
        }
        let path = entry.path();
        let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
        if matches!(
            name,
            ".git" | "target" | "node_modules" | ".venv" | "__pycache__"
        ) {
            continue;
        }
        if path.is_dir() {
            grep_dir(&path, workspace, re, limit, matches)?;
        } else if path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&path) {
                for (line_index, line) in content.lines().enumerate() {
                    if re.is_match(line) {
                        let rel = path
                            .strip_prefix(workspace)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .to_string();
                        matches.push(serde_json::json!({ "path": rel, "line": line_index.saturating_add(1), "excerpt": line }));
                        if matches.len() >= limit {
                            break;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Strip Windows verbatim path prefixes (`\\?\UNC\` or `\\?\`) before passing a directory
/// to `Command::current_dir(...)` so PowerShell and Windows CLIs never fail on verbatim paths.
pub fn strip_windows_verbatim_prefix(path: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return std::path::PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return std::path::PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

/// Compute a compact line-by-line unified diff and `(added_lines, removed_lines)` counts.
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

/// Incrementally extract and unescape a JSON string field from a partially-streamed or truncated JSON object.
pub fn extract_partial_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_idx = raw.find(&needle)?;
    let bytes = raw.as_bytes();
    let mut i = key_idx + needle.len();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b':' {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'"' {
        return None;
    }
    i += 1;

    let mut out = String::new();
    let slice = &raw[i..];
    let mut chars = slice.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('u') => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        if let Some(h) = chars.next() {
                            hex.push(h);
                        } else {
                            return Some(out);
                        }
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(decoded) = char::from_u32(code) {
                            out.push(decoded);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => return Some(out),
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

const MAX_SHELL_OUTPUT_BYTES: usize = 24 * 1024;
const DEFAULT_SHELL_TIMEOUT_MS: u64 = 30_000;
const MAX_SHELL_TIMEOUT_MS: u64 = 300_000;

fn truncate_utf8(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !std::str::from_utf8(&bytes[..end]).is_ok() {
        end -= 1;
    }
    let mut s = String::from_utf8_lossy(&bytes[..end]).to_string();
    s.push_str("\n...[truncated]");
    (s, true)
}

/// Execute a shell command inside `workspace` with `SecretVault` env filtering,
/// configurable timeout (default 30s, max 300s), and 24 KB stdout/stderr truncation.
pub async fn run_shell(
    workspace: &Path,
    command: &str,
    cwd: Option<&str>,
    shell: Option<&str>,
    timeout_ms: Option<u64>,
    vault: &crate::permission::SecretVault,
) -> Result<ToolOutput> {
    if command.trim().is_empty() {
        return Err(CoreError::Config(
            "run_shell: command cannot be empty".into(),
        ));
    }

    let workdir_raw = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(rel) => {
            let candidate = workspace.join(rel);
            let canon_ws = workspace
                .canonicalize()
                .unwrap_or_else(|_| workspace.to_path_buf());
            let canon_cand = candidate
                .canonicalize()
                .map_err(|e| CoreError::Config(format!("invalid cwd '{rel}': {e}")))?;
            if !canon_cand.starts_with(&canon_ws) {
                return Err(CoreError::PermissionDenied("cwd escapes workspace".into()));
            }
            canon_cand
        }
        None => workspace.to_path_buf(),
    };
    let workdir = strip_windows_verbatim_prefix(&workdir_raw);

    let timeout = Duration::from_millis(
        timeout_ms
            .unwrap_or(DEFAULT_SHELL_TIMEOUT_MS)
            .clamp(100, MAX_SHELL_TIMEOUT_MS),
    );

    let mut cmd = if cfg!(windows) {
        if shell
            .map(|s| s.eq_ignore_ascii_case("cmd"))
            .unwrap_or(false)
        {
            let mut c = tokio::process::Command::new("cmd");
            c.args(["/C", command]);
            c
        } else {
            let ps_bin = if shell
                .map(|s| s.eq_ignore_ascii_case("pwsh"))
                .unwrap_or(false)
            {
                "pwsh"
            } else {
                "powershell.exe"
            };
            let utf8_command = format!(
                "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [System.Text.UTF8Encoding]::new($false); {command}"
            );
            let mut c = tokio::process::Command::new(ps_bin);
            c.args(["-NoProfile", "-NonInteractive", "-Command", &utf8_command]);
            c
        }
    } else {
        let bin = shell.unwrap_or("sh");
        let mut c = tokio::process::Command::new(bin);
        c.args(["-c", command]);
        c
    };

    crate::process_util::configure_hidden_tokio_command(&mut cmd);
    cmd.current_dir(&workdir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    vault.apply_to_command(&mut cmd, None).await;

    let start = std::time::Instant::now();
    let mut child = cmd.spawn()?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let stdout_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            use tokio::io::AsyncReadExt;
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            use tokio::io::AsyncReadExt;
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });

    let wait_res = tokio::time::timeout(timeout, child.wait()).await;
    let duration_ms = start.elapsed().as_millis() as u64;

    match wait_res {
        Ok(Ok(status)) => {
            let raw_out = stdout_task.await.unwrap_or_default();
            let raw_err = stderr_task.await.unwrap_or_default();
            let (stdout, stdout_truncated) = truncate_utf8(&raw_out, MAX_SHELL_OUTPUT_BYTES);
            let (stderr, stderr_truncated) = truncate_utf8(&raw_err, MAX_SHELL_OUTPUT_BYTES);
            let exit_code = status.code().unwrap_or(-1);
            let ok = status.success();

            Ok(ToolOutput {
                ok,
                value: serde_json::json!({
                    "exit_code": exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "truncated": stdout_truncated || stderr_truncated,
                    "duration_ms": duration_ms,
                    "timed_out": false,
                }),
            })
        }
        Ok(Err(err)) => Err(CoreError::Io(err)),
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            Ok(ToolOutput {
                ok: false,
                value: serde_json::json!({
                    "exit_code": -1,
                    "stdout": "",
                    "stderr": format!("command timed out after {} ms", timeout.as_millis()),
                    "truncated": false,
                    "duration_ms": duration_ms,
                    "timed_out": true,
                    "error": format!("command timed out after {} ms", timeout.as_millis()),
                }),
            })
        }
    }
}

use std::time::Duration;

/// Parse `edit_file` parameters accepting `old_text`/`old_string` and `new_text`/`new_string`,
/// distinguishing missing keys from empty strings.
pub fn parse_edit_file_args(args: &Value) -> Result<(&str, &str, &str, bool)> {
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::Config("edit_file requires a non-empty 'path' argument".into())
        })?;

    let old_val = args
        .get("old_text")
        .or_else(|| args.get("old_string"))
        .ok_or_else(|| {
            CoreError::Config(
                "edit_file missing required 'old_text' (or 'old_string') parameter".into(),
            )
        })?;
    let old_text = old_val.as_str().ok_or_else(|| {
        CoreError::Config("edit_file 'old_text' parameter must be a string".into())
    })?;
    if old_text.is_empty() {
        return Err(CoreError::Config(
            "edit_file 'old_text' was provided as an empty string; provide non-empty text to match"
                .into(),
        ));
    }

    let new_val = args
        .get("new_text")
        .or_else(|| args.get("new_string"))
        .ok_or_else(|| {
            CoreError::Config(
                "edit_file missing required 'new_text' (or 'new_string') parameter".into(),
            )
        })?;
    let new_text = new_val.as_str().ok_or_else(|| {
        CoreError::Config("edit_file 'new_text' parameter must be a string".into())
    })?;

    let replace_all = args
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok((path, old_text, new_text, replace_all))
}

/// Parse `replace_lines` parameters accepting `new_content`/`content`/`replacement`,
/// refusing to delete lines if the content parameter is missing or `null`.
pub fn parse_replace_lines_args(args: &Value) -> Result<(&str, usize, usize, &str, Option<&str>)> {
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::Config("replace_lines requires a non-empty 'path' argument".into())
        })?;

    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CoreError::Config("replace_lines requires 'start_line' (1-based)".into()))?
        as usize;
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CoreError::Config("replace_lines requires 'end_line' (1-based)".into()))?
        as usize;

    let content_val = args
        .get("new_content")
        .or_else(|| args.get("content"))
        .or_else(|| args.get("replacement"))
        .ok_or_else(|| {
            CoreError::Config(
                "replace_lines missing required 'new_content' (or 'content'/'replacement') parameter — refusing to delete lines"
                    .into(),
            )
        })?;
    let new_content = content_val.as_str().ok_or_else(|| {
        CoreError::Config(
            "replace_lines 'new_content' parameter must be a non-null string — refusing to delete lines"
                .into(),
        )
    })?;
    let expected_anchor = args.get("expected_anchor").and_then(|v| v.as_str());
    Ok((path, start_line, end_line, new_content, expected_anchor))
}

const GREP_V2_IGNORED_DIRS: &[&str] = &[".git", "node_modules", "target", ".fero", ".agent"];
const GLOB_IGNORED_DIRS: &[&str] = &[".git", "node_modules", "target", ".fero", ".agent"];
const MAX_HTTP_PROBE_BODY_BYTES: usize = 4096;

/// Native Rust regex search across workspace files with optional path scoping, glob filtering,
/// result cap, and case-insensitivity.
pub fn grep_search_v2(
    workspace: &Path,
    pattern: &str,
    path: Option<&str>,
    glob: Option<&str>,
    max_results: usize,
    case_insensitive: bool,
) -> Result<ToolOutput> {
    if pattern.is_empty() {
        return Err(CoreError::InvalidParams(
            "grep_search_v2: 'pattern' cannot be empty".into(),
        ));
    }
    let re = regex::RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .build()
        .map_err(|error| CoreError::Config(format!("invalid regex: {error}")))?;

    let glob_matcher = match glob.map(str::trim).filter(|g| !g.is_empty()) {
        Some(g) => Some(
            globset::Glob::new(g)
                .map_err(|error| CoreError::Config(format!("invalid glob '{g}': {error}")))?
                .compile_matcher(),
        ),
        None => None,
    };

    let ws_canon_raw = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let ws_canon = strip_windows_verbatim_prefix(&ws_canon_raw);

    let search_root = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(rel) => resolve_workspace_path(workspace, rel)?,
        None => ws_canon.clone(),
    };

    let limit = if max_results == 0 {
        100
    } else {
        max_results.min(1000)
    };

    let mut matches = Vec::new();
    let mut truncated = false;

    let walker = walkdir::WalkDir::new(&search_root)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_dir() {
                let name = entry.file_name().to_str().unwrap_or("");
                return !GREP_V2_IGNORED_DIRS.contains(&name);
            }
            true
        });

    'walk: for entry_res in walker {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let file_path = strip_windows_verbatim_prefix(entry.path());
        let rel = file_path
            .strip_prefix(&ws_canon)
            .unwrap_or(&file_path)
            .to_string_lossy()
            .replace('\\', "/");

        if let Some(ref matcher) = glob_matcher {
            let file_name = entry.file_name().to_str().unwrap_or("");
            if !matcher.is_match(&rel) && !matcher.is_match(file_name) {
                continue;
            }
        }

        let content = match std::fs::read_to_string(entry.path()) {
            Ok(c) => c,
            Err(_) => continue,
        };

        for (line_idx, line) in content.lines().enumerate() {
            if re.is_match(line) {
                if matches.len() >= limit {
                    truncated = true;
                    break 'walk;
                }
                matches.push(serde_json::json!({
                    "file": rel,
                    "line": line_idx.saturating_add(1),
                    "text": line,
                }));
            }
        }
    }

    let total = matches.len();
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "matches": matches,
            "total": total,
            "truncated": truncated,
        }),
    })
}

/// Native `globset` + `walkdir` file discovery skipping `.git`, `node_modules`, and `target`.
pub fn glob_files(
    workspace: &Path,
    pattern: &str,
    path: Option<&str>,
    max_results: usize,
) -> Result<ToolOutput> {
    let trimmed_pattern = pattern.trim();
    if trimmed_pattern.is_empty() {
        return Err(CoreError::InvalidParams(
            "glob_files: 'pattern' cannot be empty".into(),
        ));
    }
    let matcher = globset::Glob::new(trimmed_pattern)
        .map_err(|error| CoreError::Config(format!("invalid glob '{trimmed_pattern}': {error}")))?
        .compile_matcher();

    let ws_canon_raw = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let ws_canon = strip_windows_verbatim_prefix(&ws_canon_raw);

    let search_root = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(rel) => resolve_workspace_path(workspace, rel)?,
        None => ws_canon.clone(),
    };

    let limit = if max_results == 0 {
        200
    } else {
        max_results.min(2000)
    };

    let mut files = Vec::new();
    let mut truncated = false;

    let walker = walkdir::WalkDir::new(&search_root)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_dir() {
                let name = entry.file_name().to_str().unwrap_or("");
                return !GLOB_IGNORED_DIRS.contains(&name);
            }
            true
        });

    for entry_res in walker {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let file_path = strip_windows_verbatim_prefix(entry.path());
        let rel = file_path
            .strip_prefix(&ws_canon)
            .unwrap_or(&file_path)
            .to_string_lossy()
            .replace('\\', "/");
        let file_name = entry.file_name().to_str().unwrap_or("");

        if matcher.is_match(&rel) || (!trimmed_pattern.contains('/') && matcher.is_match(file_name))
        {
            if files.len() >= limit {
                truncated = true;
                break;
            }
            files.push(rel);
        }
    }

    files.sort();
    let total = files.len();
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "files": files,
            "total": total,
            "truncated": truncated,
        }),
    })
}

/// Delete a single file strictly inside `workspace` (rejecting directories and workspace escapes).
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

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]" | "::1"
    )
}

/// Native HTTP probe for local server/API verification (blocks external hosts unless `allow_external`).
pub async fn http_probe(
    method: &str,
    url: &str,
    headers: Option<&serde_json::Map<String, Value>>,
    body: Option<&str>,
    timeout_ms: u64,
    allow_external: bool,
) -> Result<ToolOutput> {
    let parsed_url = reqwest::Url::parse(url.trim())
        .map_err(|error| CoreError::InvalidParams(format!("http_probe: invalid URL: {error}")))?;
    if !matches!(parsed_url.scheme(), "http" | "https") {
        return Err(CoreError::PermissionDenied(format!(
            "http_probe: unsupported URL scheme '{}'",
            parsed_url.scheme()
        )));
    }
    let host = parsed_url
        .host_str()
        .ok_or_else(|| CoreError::InvalidParams("http_probe: URL must include a host".into()))?;
    if !allow_external && !is_loopback_host(host) {
        return Err(CoreError::PermissionDenied(format!(
            "http_probe: external host '{host}' is blocked (only localhost/127.0.0.1/::1 allowed)"
        )));
    }

    let http_method = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .map_err(|error| {
            CoreError::InvalidParams(format!(
                "http_probe: invalid HTTP method '{method}': {error}"
            ))
        })?;

    let effective_timeout = if timeout_ms == 0 {
        10_000
    } else {
        timeout_ms.clamp(100, 60_000)
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(effective_timeout))
        .build()
        .map_err(|error| CoreError::Transport(format!("http_probe client error: {error}")))?;

    let mut req = client.request(http_method, parsed_url);
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|error| {
                CoreError::InvalidParams(format!("http_probe: invalid header name '{k}': {error}"))
            })?;
            let raw_val = match v.as_str() {
                Some(s) => s.to_string(),
                None => v.to_string(),
            };
            let val = reqwest::header::HeaderValue::from_str(&raw_val).map_err(|error| {
                CoreError::InvalidParams(format!(
                    "http_probe: invalid header value for '{k}': {error}"
                ))
            })?;
            req = req.header(name, val);
        }
    }
    if let Some(payload) = body {
        req = req.body(payload.to_string());
    }

    let start = std::time::Instant::now();
    let resp = req
        .send()
        .await
        .map_err(|error| CoreError::Transport(format!("http_probe request failed: {error}")))?;
    let latency_ms = start.elapsed().as_millis() as u64;

    let status = resp.status().as_u16();
    let ok = resp.status().is_success();

    let mut resp_headers = serde_json::Map::new();
    let mut set_cookie = Vec::new();
    for (name, value) in resp.headers() {
        let key = name.as_str().to_string();
        let val_str = value.to_str().unwrap_or("").to_string();
        if key.eq_ignore_ascii_case("set-cookie") {
            set_cookie.push(val_str.clone());
        }
        resp_headers.insert(key, Value::String(val_str));
    }

    let bytes = resp.bytes().await.map_err(|error| {
        CoreError::Transport(format!("http_probe failed reading response body: {error}"))
    })?;
    let (body_snippet, _) = truncate_utf8(&bytes, MAX_HTTP_PROBE_BODY_BYTES);

    Ok(ToolOutput {
        ok,
        value: serde_json::json!({
            "status": status,
            "ok": ok,
            "latency_ms": latency_ms,
            "headers": Value::Object(resp_headers),
            "set_cookie": set_cookie,
            "body_snippet": body_snippet,
        }),
    })
}

/// Poll `TcpStream::connect((host, port))` every 100ms until connected or `timeout_secs` (1..=60) elapses.
pub async fn wait_for_port(host: &str, port: u16, timeout_secs: u64) -> Result<ToolOutput> {
    let host_trimmed = host.trim();
    if host_trimmed.is_empty() {
        return Err(CoreError::InvalidParams(
            "wait_for_port: 'host' cannot be empty".into(),
        ));
    }
    let deadline = Duration::from_secs(timeout_secs.clamp(1, 60));
    let start = std::time::Instant::now();

    loop {
        let remaining = deadline.saturating_sub(start.elapsed());
        let attempt_timeout = remaining
            .min(Duration::from_millis(500))
            .max(Duration::from_millis(1));
        if let Ok(Ok(_stream)) = tokio::time::timeout(
            attempt_timeout,
            tokio::net::TcpStream::connect((host_trimmed, port)),
        )
        .await
        {
            return Ok(ToolOutput {
                ok: true,
                value: serde_json::json!({
                    "ok": true,
                    "host": host_trimmed,
                    "port": port,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            });
        }

        if start.elapsed() >= deadline {
            return Ok(ToolOutput {
                ok: false,
                value: serde_json::json!({
                    "ok": false,
                    "host": host_trimmed,
                    "port": port,
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                }),
            });
        }

        let sleep_dur = Duration::from_millis(100).min(deadline.saturating_sub(start.elapsed()));
        tokio::time::sleep(sleep_dur).await;
    }
}

/// Sleep for up to 15,000 ms (clamped).
pub async fn sleep_ms(ms: u64) -> Result<ToolOutput> {
    let clamped = ms.min(15_000);
    tokio::time::sleep(Duration::from_millis(clamped)).await;
    Ok(ToolOutput {
        ok: true,
        value: serde_json::json!({
            "ok": true,
            "slept_ms": clamped,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::SecretVault;
    use tempfile::TempDir;

    #[tokio::test]
    async fn run_shell_captures_stdout_stderr_and_timeout() {
        let tmp = TempDir::new().unwrap();
        let vault = SecretVault::new();

        // 1. Success stdout
        let ok_cmd = if cfg!(windows) {
            "Write-Output 'hello-shell'"
        } else {
            "echo hello-shell"
        };
        let out = run_shell(tmp.path(), ok_cmd, None, None, Some(10_000), &vault)
            .await
            .unwrap();
        assert!(out.ok);
        assert_eq!(out.value["exit_code"], 0);
        assert_eq!(out.value["timed_out"], false);
        assert!(out.value["stdout"]
            .as_str()
            .unwrap()
            .contains("hello-shell"));

        // 2. Non-zero exit + stderr
        let err_cmd = if cfg!(windows) {
            "[Console]::Error.WriteLine('boom-err'); exit 7"
        } else {
            "echo boom-err >&2; exit 7"
        };
        let err_out = run_shell(tmp.path(), err_cmd, None, None, Some(10_000), &vault)
            .await
            .unwrap();
        assert!(!err_out.ok);
        assert_eq!(err_out.value["exit_code"], 7);
        assert!(err_out.value["stderr"]
            .as_str()
            .unwrap()
            .contains("boom-err"));

        // 3. Timeout kills sleeping process cleanly
        let sleep_cmd = if cfg!(windows) {
            "Start-Sleep -Seconds 30"
        } else {
            "sleep 30"
        };
        let timeout_out = run_shell(tmp.path(), sleep_cmd, None, None, Some(300), &vault)
            .await
            .unwrap();
        assert!(!timeout_out.ok);
        assert_eq!(timeout_out.value["timed_out"], true);
    }

    #[test]
    fn write_and_edit_reject_empty_or_directory_paths() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("subdir")).unwrap();

        assert!(write_file(tmp.path(), "", "x").is_err());
        assert!(write_file(tmp.path(), "subdir", "x").is_err());
        assert!(edit_file(tmp.path(), "", "a", "b", false).is_err());
        assert!(edit_file(tmp.path(), "subdir", "a", "b", false).is_err());
    }

    #[test]
    fn edit_file_lf_and_crlf_preservation() {
        let tmp = TempDir::new().unwrap();
        // 1. LF match
        let lf_path = tmp.path().join("lf.txt");
        std::fs::write(&lf_path, "alpha\nbeta\ngamma\n").unwrap();
        let out = edit_file(tmp.path(), "lf.txt", "beta", "BETA", false).unwrap();
        assert!(out.ok);
        let after_lf = std::fs::read_to_string(&lf_path).unwrap();
        assert_eq!(after_lf, "alpha\nBETA\ngamma\n");
        assert!(!after_lf.contains("\r\n"));

        // 2. CRLF file edited with LF old_text & LF new_text -> preserves CRLF
        let crlf_path = tmp.path().join("crlf.txt");
        std::fs::write(&crlf_path, "line1\r\nline2\r\nline3\r\n").unwrap();
        let out2 = edit_file(
            tmp.path(),
            "crlf.txt",
            "line1\nline2",
            "LINE_ONE\nLINE_TWO",
            false,
        )
        .unwrap();
        assert!(out2.ok);
        let after_crlf = std::fs::read_to_string(&crlf_path).unwrap();
        assert_eq!(after_crlf, "LINE_ONE\r\nLINE_TWO\r\nline3\r\n");
    }

    #[test]
    fn edit_file_stage3_trim_end_match_and_preserves_crlf() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("trailing.txt");
        std::fs::write(
            &path,
            "fn a() {   \r\n    let x = 1;\t\r\n}\r\nother   \r\n",
        )
        .unwrap();

        let out = edit_file(
            tmp.path(),
            "trailing.txt",
            "fn a() {\n    let x = 1;\n}",
            "fn a() {\n    let x = 2;\n}",
            false,
        )
        .unwrap();
        assert!(out.ok);
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after, "fn a() {\r\n    let x = 2;\r\n}\r\nother   \r\n");
    }

    #[test]
    fn edit_file_zero_and_multiple_match_errors_are_actionable() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("diag.rs");
        std::fs::write(
            &path,
            "fn alpha() {\n    println!(\"hello\");\n}\n\nfn beta() {\n    let x = 1;\n    let y = 2;\n}\n\nfn gamma() {\n    println!(\"hello\");\n}\n",
        )
        .unwrap();

        // 0 matches -> closest block + line numbers + replace_lines hint
        let err_zero = edit_file(
            tmp.path(),
            "diag.rs",
            "fn beta() {\n    let x = 999;\n    let y = 2;\n}",
            "replaced",
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err_zero.contains("lines 5..8"), "got: {err_zero}");
        assert!(err_zero.contains("replace_lines"), "got: {err_zero}");
        assert!(err_zero.contains("let y = 2;"), "got: {err_zero}");

        // N > 1 matches -> all matching line numbers + previews
        let err_multi = edit_file(
            tmp.path(),
            "diag.rs",
            "println!(\"hello\");",
            "println!(\"world\");",
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err_multi.contains("2 matches"), "got: {err_multi}");
        assert!(err_multi.contains("line 2"), "got: {err_multi}");
        assert!(err_multi.contains("line 11"), "got: {err_multi}");
    }

    #[test]
    fn replace_lines_happy_path_anchor_mismatch_and_crlf_preservation() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("lines.txt");
        std::fs::write(&path, "one\r\ntwo\r\nthree\r\nfour\r\n").unwrap();

        // Anchor mismatch fails cleanly with actual lines
        let mismatch = replace_lines(
            tmp.path(),
            "lines.txt",
            2,
            3,
            "TWO\nTHREE",
            Some("not_present"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            mismatch.contains("expected_anchor mismatch"),
            "got: {mismatch}"
        );
        assert!(mismatch.contains("two"), "got: {mismatch}");

        // Happy path with matching anchor preserves CRLF and trailing newline
        let res = replace_lines(
            tmp.path(),
            "lines.txt",
            2,
            3,
            "TWO\nTHREE",
            Some("two\r\nthree"),
        )
        .unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["start_line"], 2);
        assert_eq!(res["end_line"], 3);
        assert_eq!(res["lines_replaced"], 2);
        assert!(res["diff"].as_str().unwrap().contains("-two"));
        assert!(res["diff"].as_str().unwrap().contains("+TWO"));

        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after, "one\r\nTWO\r\nTHREE\r\nfour\r\n");
    }

    #[test]
    fn resolve_workspace_path_accepts_internal_absolute_and_rejects_escapes() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let existing = ws.join("src").join("lib.rs");
        std::fs::write(&existing, "// ok\n").unwrap();

        // Existing workspace-internal absolute path
        let abs_str = existing.to_string_lossy().to_string();
        let resolved = resolve_workspace_path(ws, &abs_str).unwrap();
        assert!(resolved.ends_with(Path::new("src").join("lib.rs")));
        assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));

        // Workspace-internal absolute path with '..' that stays inside workspace
        let dotdot_inside = ws
            .join("src")
            .join("..")
            .join("src")
            .join("new_file.rs")
            .to_string_lossy()
            .to_string();
        let resolved_new = resolve_workspace_path(ws, &dotdot_inside).unwrap();
        assert!(resolved_new.ends_with(Path::new("src").join("new_file.rs")));

        // Verbatim prefix on Windows (or noop on POSIX)
        #[cfg(windows)]
        {
            let verbatim = format!(
                r"\\?\{}",
                strip_windows_verbatim_prefix(&existing).display()
            );
            let resolved_verb = resolve_workspace_path(ws, &verbatim).unwrap();
            assert!(!resolved_verb.to_string_lossy().starts_with(r"\\?\"));

            // Other drive escape
            assert!(resolve_workspace_path(ws, r"Z:\outside\secret.txt").is_err());
            // Rooted POSIX-style escape on Windows
            assert!(resolve_workspace_path(ws, "/etc/passwd").is_err());
        }

        #[cfg(not(windows))]
        {
            assert!(resolve_workspace_path(ws, "/etc/passwd").is_err());
        }

        // Escape via ..
        assert!(resolve_workspace_path(ws, "../outside.txt").is_err());
        let abs_escape = ws
            .join("..")
            .join("outside.txt")
            .to_string_lossy()
            .to_string();
        assert!(resolve_workspace_path(ws, &abs_escape).is_err());
    }

    #[test]
    fn grep_search_v2_filters_glob_case_ignored_dirs_and_truncates() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(ws.join(".fero")).unwrap();
        std::fs::create_dir_all(ws.join(".agent")).unwrap();
        std::fs::create_dir_all(ws.join("target/debug")).unwrap();

        std::fs::write(
            ws.join("src/lib.rs"),
            "pub fn HelloWorld() {}\nlet x = 1;\nhello_world();\n",
        )
        .unwrap();
        std::fs::write(ws.join("src/notes.txt"), "HelloWorld in text\n").unwrap();
        std::fs::write(ws.join("node_modules/pkg/index.js"), "HelloWorld\n").unwrap();
        std::fs::write(ws.join(".fero/state.json"), "HelloWorld\n").unwrap();
        std::fs::write(ws.join(".agent/memo.md"), "HelloWorld\n").unwrap();
        std::fs::write(ws.join("target/debug/out.rs"), "HelloWorld\n").unwrap();

        // Case-insensitive + glob *.rs skips ignored dirs and .txt
        let out = grep_search_v2(ws, "hello_?world", Some("src"), Some("*.rs"), 10, true).unwrap();
        assert!(out.ok);
        assert_eq!(out.value["total"], 2);
        assert_eq!(out.value["truncated"], false);
        let matches = out.value["matches"].as_array().unwrap();
        assert_eq!(matches[0]["file"], "src/lib.rs");
        assert_eq!(matches[0]["line"], 1);
        assert!(matches[0]["text"].as_str().unwrap().contains("HelloWorld"));

        // Truncation when max_results = 1
        let trunc = grep_search_v2(ws, "hello_?world", None, None, 1, true).unwrap();
        assert!(trunc.ok);
        assert_eq!(trunc.value["total"], 1);
        assert_eq!(trunc.value["truncated"], true);

        // Ignored dirs are never returned even when searching whole workspace
        let all = grep_search_v2(ws, "HelloWorld", None, None, 50, false).unwrap();
        assert_eq!(all.value["total"], 2); // src/lib.rs + src/notes.txt only
        assert_eq!(all.value["truncated"], false);
    }

    #[test]
    fn glob_files_discovers_matches_and_skips_ignored_dirs() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join("src/api")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules/lib")).unwrap();
        std::fs::create_dir_all(ws.join("target/build")).unwrap();
        std::fs::create_dir_all(ws.join(".git/objects")).unwrap();

        std::fs::write(ws.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(ws.join("src/api/routes.rs"), "pub fn r() {}").unwrap();
        std::fs::write(ws.join("src/readme.md"), "# hi").unwrap();
        std::fs::write(ws.join("node_modules/lib/a.rs"), "// ignored").unwrap();
        std::fs::write(ws.join("target/build/b.rs"), "// ignored").unwrap();
        std::fs::write(ws.join(".git/objects/c.rs"), "// ignored").unwrap();

        let out = glob_files(ws, "*.rs", None, 20).unwrap();
        assert!(out.ok);
        assert_eq!(out.value["total"], 2);
        assert_eq!(out.value["truncated"], false);
        let files: Vec<&str> = out.value["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(files, vec!["src/api/routes.rs", "src/main.rs"]);

        // Truncation check
        let trunc = glob_files(ws, "**/*.rs", Some("src"), 1).unwrap();
        assert!(trunc.ok);
        assert_eq!(trunc.value["total"], 1);
        assert_eq!(trunc.value["truncated"], true);
    }

    #[test]
    fn delete_file_removes_file_and_rejects_dirs_and_escapes() {
        let tmp = TempDir::new().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join("subdir")).unwrap();
        let target = ws.join("subdir/temp.txt");
        std::fs::write(&target, "bye").unwrap();

        // Rejects directory
        assert!(delete_file(ws, "subdir").is_err());

        // Rejects workspace escape
        let escape_err = delete_file(ws, "../outside.txt").unwrap_err();
        assert!(matches!(escape_err, CoreError::PermissionDenied(_)));

        // Deletes valid workspace file
        let out = delete_file(ws, "subdir/temp.txt").unwrap();
        assert!(out.ok);
        assert_eq!(out.value["ok"], true);
        assert_eq!(out.value["deleted"], "subdir/temp.txt");
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn http_probe_local_axum_get_post_and_blocks_external() {
        use axum::{
            http::{header, HeaderMap, StatusCode},
            routing::{get, post},
            Router,
        };

        // External host blocked when allow_external = false
        let ext_err = http_probe("GET", "https://example.com/health", None, None, 2000, false)
            .await
            .unwrap_err();
        assert!(matches!(ext_err, CoreError::PermissionDenied(_)));

        // Spin up ephemeral local axum server
        let app = Router::new()
            .route(
                "/ping",
                get(|| async {
                    let mut headers = HeaderMap::new();
                    headers.insert(
                        header::SET_COOKIE,
                        header::HeaderValue::from_static("sid=abc123; HttpOnly"),
                    );
                    (StatusCode::OK, headers, "pong-ok")
                }),
            )
            .route(
                "/echo",
                post(|headers: HeaderMap, body: String| async move {
                    let custom = headers
                        .get("x-test")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("none");
                    (StatusCode::CREATED, format!("{custom}:{body}"))
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        // GET /ping
        let get_res = http_probe(
            "GET",
            &format!("http://127.0.0.1:{}/ping", addr.port()),
            None,
            None,
            5000,
            false,
        )
        .await
        .unwrap();
        assert!(get_res.ok);
        assert_eq!(get_res.value["status"], 200);
        assert_eq!(get_res.value["ok"], true);
        assert_eq!(get_res.value["body_snippet"], "pong-ok");
        let cookies = get_res.value["set_cookie"].as_array().unwrap();
        assert_eq!(cookies.len(), 1);
        assert!(cookies[0].as_str().unwrap().contains("sid=abc123"));

        // POST /echo with header + body
        let mut req_headers = serde_json::Map::new();
        req_headers.insert("x-test".into(), Value::String("fero".into()));
        let post_res = http_probe(
            "POST",
            &format!("http://localhost:{}/echo", addr.port()),
            Some(&req_headers),
            Some("hello-body"),
            5000,
            false,
        )
        .await
        .unwrap();
        assert!(post_res.ok);
        assert_eq!(post_res.value["status"], 201);
        assert_eq!(post_res.value["body_snippet"], "fero:hello-body");

        server.abort();
    }

    #[tokio::test]
    async fn wait_for_port_detects_ephemeral_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_task = tokio::spawn(async move {
            let _ = listener.accept().await;
        });

        let out = wait_for_port("127.0.0.1", port, 3).await.unwrap();
        assert!(out.ok);
        assert_eq!(out.value["ok"], true);
        assert_eq!(out.value["host"], "127.0.0.1");
        assert_eq!(out.value["port"], port);

        accept_task.abort();
    }

    #[tokio::test]
    async fn sleep_ms_sleeps_and_reports_clamped_ms() {
        let out = sleep_ms(25).await.unwrap();
        assert!(out.ok);
        assert_eq!(out.value["ok"], true);
        assert_eq!(out.value["slept_ms"], 25);
    }
}
