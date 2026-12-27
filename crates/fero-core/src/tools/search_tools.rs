//! Workspace directory listing, grep, and glob discovery tools.

use super::{resolve_workspace_path, strip_windows_verbatim_prefix, ToolOutput};
use crate::error::{CoreError, Result};
use serde_json::Value;
use std::path::Path;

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

const GREP_V2_IGNORED_DIRS: &[&str] = &[".git", "node_modules", "target", ".fero", ".agent"];
const GLOB_IGNORED_DIRS: &[&str] = &[".git", "node_modules", "target", ".fero", ".agent"];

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
