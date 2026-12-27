//! Native built-in workspace tools (file operations, search, shell, HTTP probe).

mod fs_tools;
mod schema;
mod search_tools;
mod terminal_tools;

#[cfg(test)]
mod tests;

pub use fs_tools::{
    append_file, compute_unified_diff, delete_file, edit_file, read_file, replace_lines, write_file,
};
pub use schema::{
    extract_partial_json_string_field, parse_edit_file_args, parse_replace_lines_args,
};
pub use search_tools::{glob_files, grep_search, grep_search_v2, list_dir, list_dir_with_options};
pub use terminal_tools::{http_probe, run_shell, sleep_ms, wait_for_port};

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
