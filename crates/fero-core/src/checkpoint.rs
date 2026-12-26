//! Shadow Turn Checkpoints (Time Machine + Unified Diff + Byte-Exact Restore).
//!
//! Stores crash-safe workspace snapshots under `<state_dir>/checkpoints/<session_id>/`
//! without ever touching the user's `.git` directory or branches.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::error::{CoreError, Result};

/// Maximum individual file size included in a shadow checkpoint (2 MiB).
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Maximum number of retained checkpoints per session before oldest are pruned.
const MAX_CHECKPOINTS_PER_SESSION: usize = 30;

/// Maximum number of lines emitted per file in `CheckpointDiffEntry::unified_diff`.
const MAX_DIFF_LINES_PER_FILE: usize = 200;

/// Number of surrounding context lines in unified diff hunks.
const DIFF_CONTEXT_LINES: usize = 3;

/// Maximum matrix size (`old_len * new_len`) for exact LCS diff before falling back
/// to a bounded hunk to keep memory and CPU strictly capped.
const MAX_LCS_CELLS: usize = 2_000_000;

/// Directories skipped when scanning the workspace for shadow checkpoints.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".fero",
    ".agent",
    "node_modules",
    "target",
    "dist",
    ".next",
    ".venv",
    "__pycache__",
    "build",
];

/// Summary metadata for a single turn checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCheckpointSummary {
    pub id: String,
    pub session_id: String,
    pub turn_index: u32,
    pub label: String,
    pub created_at: String,
    pub file_count: usize,
}

/// Per-file diff between a saved checkpoint and the current workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointDiffEntry {
    pub path: String,
    /// One of `"added"`, `"modified"`, or `"deleted"`.
    pub status: String,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub unified_diff: String,
}

/// Summary report returned after restoring a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRestoreReport {
    pub checkpoint_id: String,
    pub restored_files: Vec<String>,
    pub deleted_files: Vec<String>,
}

/// On-disk manifest written atomically to `<checkpoint_dir>/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointManifest {
    #[serde(flatten)]
    summary: TurnCheckpointSummary,
    files: Vec<String>,
}

/// Manages crash-safe shadow turn checkpoints for a workspace.
#[derive(Debug, Clone)]
pub struct CheckpointManager {
    workspace_root: PathBuf,
    state_dir: PathBuf,
}

impl CheckpointManager {
    /// Create a new `CheckpointManager` rooted at `workspace_root`, storing snapshots
    /// under `<state_dir>/checkpoints/<session_id>/`.
    pub fn new(workspace_root: PathBuf, state_dir: PathBuf) -> Self {
        Self {
            workspace_root,
            state_dir,
        }
    }

    /// Snapshot all tracked workspace files into a new crash-safe checkpoint.
    ///
    /// Copies files into `<state_dir>/checkpoints/<session_id>/<id>/files/<rel_path>`,
    /// atomically writes `manifest.json`, and prunes older checkpoints beyond 30 per session.
    pub fn create_checkpoint(
        &self,
        session_id: Uuid,
        turn_index: u32,
        label: &str,
    ) -> Result<TurnCheckpointSummary> {
        let short_uuid = Uuid::new_v4().simple().to_string();
        let short_prefix: String = short_uuid.chars().take(8).collect();
        let id = format!("cp-{turn_index}-{short_prefix}");

        let session_dir = self.session_dir(session_id);
        let cp_dir = session_dir.join(&id);
        let files_dir = cp_dir.join("files");

        fs::create_dir_all(&files_dir)?;

        let result = (|| -> Result<TurnCheckpointSummary> {
            let workspace_files = self.collect_workspace_files()?;
            let mut recorded_files = Vec::with_capacity(workspace_files.len());

            for (rel_path, abs_path) in &workspace_files {
                let rel_buf = validate_rel_path(rel_path)?;
                let dst = files_dir.join(&rel_buf);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(abs_path, &dst)?;
                recorded_files.push(rel_path.clone());
            }

            let summary = TurnCheckpointSummary {
                id: id.clone(),
                session_id: session_id.to_string(),
                turn_index,
                label: label.to_string(),
                created_at: Utc::now().to_rfc3339(),
                file_count: recorded_files.len(),
            };

            let manifest = CheckpointManifest {
                summary: summary.clone(),
                files: recorded_files,
            };

            let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
            atomic_write(&cp_dir.join("manifest.json"), &manifest_bytes)?;

            Ok(summary)
        })();

        match result {
            Ok(summary) => {
                if let Err(err) = self.prune_old_checkpoints(session_id) {
                    tracing::warn!(
                        session_id = %session_id,
                        error = %err,
                        "failed to prune old checkpoints"
                    );
                }
                Ok(summary)
            }
            Err(err) => {
                // Clean up partial checkpoint directory on failure.
                let _ = fs::remove_dir_all(&cp_dir);
                Err(err)
            }
        }
    }

    /// List all valid checkpoints for a session, sorted newest-first
    /// (`turn_index` desc, `created_at` desc).
    pub fn list_checkpoints(&self, session_id: Uuid) -> Result<Vec<TurnCheckpointSummary>> {
        let session_dir = self.session_dir(session_id);
        if !session_dir.exists() {
            return Ok(Vec::new());
        }

        let mut summaries = Vec::new();
        for entry in fs::read_dir(&session_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest_path = path.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            match read_manifest(&manifest_path) {
                Ok(manifest) => summaries.push(manifest.summary),
                Err(err) => {
                    tracing::warn!(
                        path = %manifest_path.display(),
                        error = %err,
                        "skipping unreadable checkpoint manifest"
                    );
                }
            }
        }

        sort_summaries_newest_first(&mut summaries);
        Ok(summaries)
    }

    /// Compare a saved checkpoint against the current workspace files.
    pub fn diff_checkpoint(
        &self,
        session_id: Uuid,
        checkpoint_id: &str,
    ) -> Result<Vec<CheckpointDiffEntry>> {
        validate_checkpoint_id(checkpoint_id)?;
        let cp_dir = self.session_dir(session_id).join(checkpoint_id);
        let manifest = read_manifest(&cp_dir.join("manifest.json"))?;
        let files_dir = cp_dir.join("files");

        let checkpoint_set: BTreeSet<String> = manifest.files.into_iter().collect();
        let current_map = self.collect_workspace_files()?;

        let mut all_paths: BTreeSet<String> = checkpoint_set.clone();
        all_paths.extend(current_map.keys().cloned());

        let mut diffs = Vec::new();

        for rel_path in all_paths {
            let in_cp = checkpoint_set.contains(&rel_path);
            let current_abs = current_map.get(&rel_path);

            match (in_cp, current_abs) {
                (false, Some(curr_path)) => {
                    let new_bytes = fs::read(curr_path)?;
                    let (added_lines, removed_lines, unified_diff) =
                        build_diff(&rel_path, Some(&[]), Some(&new_bytes));
                    diffs.push(CheckpointDiffEntry {
                        path: rel_path,
                        status: "added".to_string(),
                        added_lines,
                        removed_lines,
                        unified_diff,
                    });
                }
                (true, None) => {
                    let rel_buf = validate_rel_path(&rel_path)?;
                    let old_bytes = fs::read(files_dir.join(&rel_buf))?;
                    let (added_lines, removed_lines, unified_diff) =
                        build_diff(&rel_path, Some(&old_bytes), Some(&[]));
                    diffs.push(CheckpointDiffEntry {
                        path: rel_path,
                        status: "deleted".to_string(),
                        added_lines,
                        removed_lines,
                        unified_diff,
                    });
                }
                (true, Some(curr_path)) => {
                    let rel_buf = validate_rel_path(&rel_path)?;
                    let old_bytes = fs::read(files_dir.join(&rel_buf))?;
                    let new_bytes = fs::read(curr_path)?;
                    if old_bytes == new_bytes {
                        continue;
                    }
                    let (added_lines, removed_lines, unified_diff) =
                        build_diff(&rel_path, Some(&old_bytes), Some(&new_bytes));
                    diffs.push(CheckpointDiffEntry {
                        path: rel_path,
                        status: "modified".to_string(),
                        added_lines,
                        removed_lines,
                        unified_diff,
                    });
                }
                (false, None) => {}
            }
        }

        Ok(diffs)
    }

    /// Restore a saved checkpoint byte-for-byte into the workspace, removing any
    /// non-ignored tracked files created after the checkpoint and pruning empty dirs.
    pub fn restore_checkpoint(
        &self,
        session_id: Uuid,
        checkpoint_id: &str,
    ) -> Result<CheckpointRestoreReport> {
        validate_checkpoint_id(checkpoint_id)?;
        let cp_dir = self.session_dir(session_id).join(checkpoint_id);
        let manifest = read_manifest(&cp_dir.join("manifest.json"))?;
        let files_dir = cp_dir.join("files");

        // Pre-validate every relative path in the manifest before mutating the workspace.
        let mut checkpoint_paths = BTreeMap::new();
        for rel_path in &manifest.files {
            let rel_buf = validate_rel_path(rel_path)?;
            let src = files_dir.join(&rel_buf);
            if !src.is_file() {
                return Err(CoreError::Path(format!(
                    "checkpoint snapshot missing file: {rel_path}"
                )));
            }
            checkpoint_paths.insert(rel_path.clone(), (rel_buf, src));
        }

        // Snapshot current workspace files before restoring so we know which ones to remove.
        let current_files = self.collect_workspace_files()?;

        let mut restored_files = Vec::with_capacity(checkpoint_paths.len());
        for (rel_path, (rel_buf, src)) in &checkpoint_paths {
            let dst = self.workspace_root.join(rel_buf);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let bytes = fs::read(src)?;
            fs::write(&dst, bytes)?;
            restored_files.push(rel_path.clone());
        }

        let mut deleted_files = Vec::new();
        for (rel_path, abs_path) in &current_files {
            if checkpoint_paths.contains_key(rel_path) {
                continue;
            }
            let rel_buf = validate_rel_path(rel_path)?;
            let expected_abs = self.workspace_root.join(&rel_buf);
            if expected_abs.is_file() {
                fs::remove_file(&expected_abs)?;
                deleted_files.push(rel_path.clone());
                if let Some(parent) = expected_abs.parent() {
                    prune_empty_ancestors(parent, &self.workspace_root);
                }
            } else if abs_path.is_file() {
                // Fallback if path representation differed; still validated above.
                fs::remove_file(abs_path)?;
                deleted_files.push(rel_path.clone());
                if let Some(parent) = abs_path.parent() {
                    prune_empty_ancestors(parent, &self.workspace_root);
                }
            }
        }

        restored_files.sort();
        deleted_files.sort();

        Ok(CheckpointRestoreReport {
            checkpoint_id: checkpoint_id.to_string(),
            restored_files,
            deleted_files,
        })
    }

    /// Directory containing all checkpoints for `session_id`.
    fn session_dir(&self, session_id: Uuid) -> PathBuf {
        self.state_dir
            .join("checkpoints")
            .join(session_id.to_string())
    }

    /// Walk `workspace_root` skipping ignored directories, symlinks, and files > 2 MiB.
    /// Returns a deterministic `BTreeMap` of forward-slash relative path -> absolute path.
    fn collect_workspace_files(&self) -> Result<BTreeMap<String, PathBuf>> {
        let mut files = BTreeMap::new();
        if !self.workspace_root.exists() {
            return Ok(files);
        }

        let walker = WalkDir::new(&self.workspace_root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_dir() {
                    if let Some(name) = entry.file_name().to_str() {
                        return !IGNORED_DIRS.contains(&name);
                    }
                }
                true
            });

        for entry_res in walker {
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    tracing::warn!(error = %err, "skipping unreadable workspace entry");
                    continue;
                }
            };

            if !entry.file_type().is_file() {
                continue;
            }

            let metadata = match entry.metadata() {
                Ok(m) => m,
                Err(err) => {
                    tracing::warn!(
                        path = %entry.path().display(),
                        error = %err,
                        "skipping file with unreadable metadata"
                    );
                    continue;
                }
            };

            if metadata.len() > MAX_FILE_BYTES {
                continue;
            }

            let rel = match entry.path().strip_prefix(&self.workspace_root) {
                Ok(r) => r,
                Err(_) => continue,
            };

            let rel_str = path_to_forward_slash(rel)?;
            if validate_rel_path(&rel_str).is_err() {
                continue;
            }

            files.insert(rel_str, entry.into_path());
        }

        Ok(files)
    }

    /// Retain at most `MAX_CHECKPOINTS_PER_SESSION` newest checkpoints for a session.
    fn prune_old_checkpoints(&self, session_id: Uuid) -> Result<()> {
        let summaries = self.list_checkpoints(session_id)?;
        if summaries.len() <= MAX_CHECKPOINTS_PER_SESSION {
            return Ok(());
        }

        let session_dir = self.session_dir(session_id);
        for old in summaries.iter().skip(MAX_CHECKPOINTS_PER_SESSION) {
            if validate_checkpoint_id(&old.id).is_ok() {
                let old_dir = session_dir.join(&old.id);
                if old_dir.exists() {
                    fs::remove_dir_all(&old_dir)?;
                }
            }
        }
        Ok(())
    }
}

/// Sort checkpoint summaries newest-first (`turn_index` desc, `created_at` desc, `id` desc).
fn sort_summaries_newest_first(summaries: &mut [TurnCheckpointSummary]) {
    summaries.sort_by(|a, b| {
        b.turn_index
            .cmp(&a.turn_index)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.id.cmp(&a.id))
    });
}

/// Read and parse a `manifest.json` file.
fn read_manifest(path: &Path) -> Result<CheckpointManifest> {
    if !path.is_file() {
        return Err(CoreError::Path(format!(
            "checkpoint manifest not found: {}",
            path.display()
        )));
    }
    let bytes = fs::read(path)?;
    let manifest: CheckpointManifest = serde_json::from_slice(&bytes)?;
    Ok(manifest)
}

/// Atomically write `bytes` to `target` using a sibling temp file + `rename`.
fn atomic_write(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().ok_or_else(|| {
        CoreError::Path(format!("target has no parent dir: {}", target.display()))
    })?;
    fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("manifest.json");
    let tmp_name = format!("{file_name}.tmp.{}", Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(err));
    }

    Ok(())
}

/// Validate a checkpoint ID to prevent any path traversal.
fn validate_checkpoint_id(checkpoint_id: &str) -> Result<()> {
    if checkpoint_id.is_empty()
        || !checkpoint_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CoreError::InvalidParams(format!(
            "invalid checkpoint id: {checkpoint_id}"
        )));
    }
    Ok(())
}

/// Validate that a relative path uses only normal path segments (no `..`, root, or drive prefix).
fn validate_rel_path(rel_path: &str) -> Result<PathBuf> {
    if rel_path.is_empty() || rel_path.contains('\0') || rel_path.contains('\\') {
        return Err(CoreError::Path(format!(
            "invalid relative checkpoint path: {rel_path}"
        )));
    }

    let mut clean = PathBuf::new();
    let mut segment_count = 0usize;

    for component in Path::new(rel_path).components() {
        match component {
            Component::Normal(seg) => {
                clean.push(seg);
                segment_count += 1;
            }
            _ => {
                return Err(CoreError::Path(format!(
                    "unsafe relative checkpoint path (traversal or absolute): {rel_path}"
                )));
            }
        }
    }

    if segment_count == 0 {
        return Err(CoreError::Path(format!(
            "empty relative checkpoint path: {rel_path}"
        )));
    }

    Ok(clean)
}

/// Convert a relative `Path` to a forward-slash UTF-8 string.
fn path_to_forward_slash(rel: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| {
                    CoreError::Path(format!("non-UTF-8 path segment in {}", rel.display()))
                })?;
                parts.push(s);
            }
            _ => {
                return Err(CoreError::Path(format!(
                    "unexpected path component in {}",
                    rel.display()
                )));
            }
        }
    }
    Ok(parts.join("/"))
}

/// Walk upward from `start_dir` removing empty directories, stopping strictly before `stop_at`.
fn prune_empty_ancestors(start_dir: &Path, stop_at: &Path) {
    let mut current = start_dir.to_path_buf();
    while current != stop_at && current.starts_with(stop_at) {
        let is_empty = match fs::read_dir(&current) {
            Ok(mut entries) => entries.next().is_none(),
            Err(_) => false,
        };
        if !is_empty {
            break;
        }
        if fs::remove_dir(&current).is_err() {
            break;
        }
        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => break,
        }
    }
}

/// Edit operation produced by line-level diffing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Context(&'a str),
    Remove(&'a str),
    Add(&'a str),
}

/// Build `(added_lines, removed_lines, unified_diff)` for a file.
/// Returns `<binary file>` if either side is not valid UTF-8.
fn build_diff(
    rel_path: &str,
    old_bytes: Option<&[u8]>,
    new_bytes: Option<&[u8]>,
) -> (usize, usize, String) {
    let old_raw = old_bytes.unwrap_or(&[]);
    let new_raw = new_bytes.unwrap_or(&[]);

    let (old_text, new_text) = match (std::str::from_utf8(old_raw), std::str::from_utf8(new_raw)) {
        (Ok(o), Ok(n)) => (o, n),
        _ => return (0, 0, "<binary file>".to_string()),
    };

    let old_lines: Vec<&str> = split_lines(old_text);
    let new_lines: Vec<&str> = split_lines(new_text);

    let ops = compute_line_diff(&old_lines, &new_lines);
    let mut added = 0usize;
    let mut removed = 0usize;
    for op in &ops {
        match op {
            DiffOp::Add(_) => added += 1,
            DiffOp::Remove(_) => removed += 1,
            DiffOp::Context(_) => {}
        }
    }

    let unified = format_unified_diff(rel_path, &ops);
    (added, removed, unified)
}

/// Split text into lines without trailing `\r`.
fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.lines().collect()
}

/// Compute a line-by-line diff sequence between `old` and `new`.
fn compute_line_diff<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<DiffOp<'a>> {
    // Strip common prefix and suffix first for fast O(N) handling of localized edits.
    let mut prefix = 0usize;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < old.len()
        && suffix + prefix < new.len()
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for line in &old[..prefix] {
        ops.push(DiffOp::Context(line));
    }

    if old_mid.is_empty() {
        for line in new_mid {
            ops.push(DiffOp::Add(line));
        }
    } else if new_mid.is_empty() {
        for line in old_mid {
            ops.push(DiffOp::Remove(line));
        }
    } else if old_mid.len().saturating_mul(new_mid.len()) <= MAX_LCS_CELLS {
        lcs_diff(old_mid, new_mid, &mut ops);
    } else {
        // Bounded fallback for very large differing blocks.
        for line in old_mid {
            ops.push(DiffOp::Remove(line));
        }
        for line in new_mid {
            ops.push(DiffOp::Add(line));
        }
    }

    for line in &old[old.len() - suffix..] {
        ops.push(DiffOp::Context(line));
    }

    ops
}

/// Exact LCS dynamic-programming diff for bounded middle slices.
fn lcs_diff<'a>(old: &[&'a str], new: &[&'a str], out: &mut Vec<DiffOp<'a>>) {
    let m = old.len();
    let n = new.len();
    let stride = n + 1;
    let mut dp = vec![0u32; (m + 1) * stride];

    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * stride + j] = if old[i] == new[j] {
                dp[(i + 1) * stride + (j + 1)] + 1
            } else {
                dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
            };
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < m && j < n {
        if old[i] == new[j] {
            out.push(DiffOp::Context(old[i]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
            out.push(DiffOp::Remove(old[i]));
            i += 1;
        } else {
            out.push(DiffOp::Add(new[j]));
            j += 1;
        }
    }

    while i < m {
        out.push(DiffOp::Remove(old[i]));
        i += 1;
    }
    while j < n {
        out.push(DiffOp::Add(new[j]));
        j += 1;
    }
}

/// Format diff operations into a unified diff with context hunks, capped at
/// `MAX_DIFF_LINES_PER_FILE` lines.
fn format_unified_diff(rel_path: &str, ops: &[DiffOp<'_>]) -> String {
    let changed_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| match op {
            DiffOp::Context(_) => None,
            DiffOp::Add(_) | DiffOp::Remove(_) => Some(idx),
        })
        .collect();

    if changed_indices.is_empty() {
        return String::new();
    }

    // Group changed indices into hunks with `DIFF_CONTEXT_LINES` context.
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for idx in changed_indices {
        let start = idx.saturating_sub(DIFF_CONTEXT_LINES);
        let end = (idx + DIFF_CONTEXT_LINES + 1).min(ops.len());
        if let Some(last) = hunks.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        hunks.push((start, end));
    }

    // Precompute 1-based (old_line, new_line) cursor before each op index.
    let mut old_pos = Vec::with_capacity(ops.len() + 1);
    let mut new_pos = Vec::with_capacity(ops.len() + 1);
    let mut o_cur = 1usize;
    let mut n_cur = 1usize;
    for op in ops {
        old_pos.push(o_cur);
        new_pos.push(n_cur);
        match op {
            DiffOp::Context(_) => {
                o_cur += 1;
                n_cur += 1;
            }
            DiffOp::Remove(_) => o_cur += 1,
            DiffOp::Add(_) => n_cur += 1,
        }
    }
    old_pos.push(o_cur);
    new_pos.push(n_cur);

    let mut lines = Vec::new();
    lines.push(format!("--- a/{rel_path}"));
    lines.push(format!("+++ b/{rel_path}"));

    let mut truncated = false;
    'outer: for (start, end) in hunks {
        let old_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Context(_) | DiffOp::Remove(_)))
            .count();
        let new_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Context(_) | DiffOp::Add(_)))
            .count();
        let old_start = if old_count == 0 {
            old_pos[start].saturating_sub(1)
        } else {
            old_pos[start]
        };
        let new_start = if new_count == 0 {
            new_pos[start].saturating_sub(1)
        } else {
            new_pos[start]
        };

        if lines.len() >= MAX_DIFF_LINES_PER_FILE {
            truncated = true;
            break;
        }
        lines.push(format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));

        for op in &ops[start..end] {
            if lines.len() >= MAX_DIFF_LINES_PER_FILE {
                truncated = true;
                break 'outer;
            }
            match op {
                DiffOp::Context(s) => lines.push(format!(" {s}")),
                DiffOp::Remove(s) => lines.push(format!("-{s}")),
                DiffOp::Add(s) => lines.push(format!("+{s}")),
            }
        }
    }

    if truncated {
        lines.push("... (truncated)".to_string());
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup_workspace() -> (TempDir, CheckpointManager) {
        let tmp = TempDir::new().expect("create temp workspace");
        let workspace_root = tmp.path().to_path_buf();
        let state_dir = workspace_root.join(".fero").join("state");
        let mgr = CheckpointManager::new(workspace_root, state_dir);
        (tmp, mgr)
    }

    #[test]
    fn checkpoint_diff_and_byte_exact_restore_roundtrip() {
        let (tmp, mgr) = setup_workspace();
        let root = tmp.path();
        let session_id = Uuid::new_v4();

        // Seed workspace files including nested directory and an ignored dir.
        fs::create_dir_all(root.join("src")).expect("create src");
        fs::create_dir_all(root.join(".git")).expect("create .git");
        fs::write(
            root.join("src/main.rs"),
            "fn main() {\n    println!(\"v1\");\n}\n",
        )
        .expect("write main.rs");
        fs::write(root.join("README.md"), "# Fero\nInitial line\n").expect("write README.md");
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").expect("write .git/HEAD");

        // 1. Create checkpoint
        let summary = mgr
            .create_checkpoint(session_id, 1, "before refactor")
            .expect("create checkpoint");
        assert_eq!(summary.turn_index, 1);
        assert_eq!(summary.file_count, 2);
        assert!(summary.id.starts_with("cp-1-"));

        // Verify list_checkpoints returns it
        let list = mgr.list_checkpoints(session_id).expect("list checkpoints");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, summary.id);

        // 2. Modify existing file + create new nested file + delete existing file
        fs::write(
            root.join("src/main.rs"),
            "fn main() {\n    println!(\"v2\");\n    println!(\"extra\");\n}\n",
        )
        .expect("modify main.rs");
        fs::create_dir_all(root.join("new_dir/sub")).expect("create new_dir/sub");
        fs::write(root.join("new_dir/sub/added.txt"), "hello\nworld\n").expect("write added.txt");
        fs::remove_file(root.join("README.md")).expect("delete README.md");

        // 3. Diff reports all 3 (deleted, added, modified) with accurate line counts
        let diffs = mgr
            .diff_checkpoint(session_id, &summary.id)
            .expect("diff checkpoint");
        assert_eq!(diffs.len(), 3);

        let by_path: BTreeMap<&str, &CheckpointDiffEntry> =
            diffs.iter().map(|d| (d.path.as_str(), d)).collect();

        let readme = by_path.get("README.md").expect("README.md diff");
        assert_eq!(readme.status, "deleted");
        assert_eq!(readme.added_lines, 0);
        assert_eq!(readme.removed_lines, 2);
        assert!(readme.unified_diff.contains("--- a/README.md"));
        assert!(readme.unified_diff.contains("-# Fero"));

        let added = by_path
            .get("new_dir/sub/added.txt")
            .expect("added.txt diff");
        assert_eq!(added.status, "added");
        assert_eq!(added.added_lines, 2);
        assert_eq!(added.removed_lines, 0);
        assert!(added.unified_diff.contains("+++ b/new_dir/sub/added.txt"));
        assert!(added.unified_diff.contains("+hello"));

        let main_rs = by_path.get("src/main.rs").expect("src/main.rs diff");
        assert_eq!(main_rs.status, "modified");
        assert_eq!(main_rs.added_lines, 2);
        assert_eq!(main_rs.removed_lines, 1);
        assert!(main_rs.unified_diff.contains("-    println!(\"v1\");"));
        assert!(main_rs.unified_diff.contains("+    println!(\"v2\");"));
        assert!(main_rs.unified_diff.contains("+    println!(\"extra\");"));

        // 4. Restore checkpoint
        let report = mgr
            .restore_checkpoint(session_id, &summary.id)
            .expect("restore checkpoint");
        assert_eq!(report.checkpoint_id, summary.id);
        assert_eq!(report.restored_files, vec!["README.md", "src/main.rs"]);
        assert_eq!(report.deleted_files, vec!["new_dir/sub/added.txt"]);

        // Exact original bytes restored, added file & empty dirs removed, .git untouched
        assert_eq!(
            fs::read(root.join("src/main.rs")).expect("read main.rs"),
            b"fn main() {\n    println!(\"v1\");\n}\n"
        );
        assert_eq!(
            fs::read(root.join("README.md")).expect("read README.md"),
            b"# Fero\nInitial line\n"
        );
        assert!(!root.join("new_dir/sub/added.txt").exists());
        assert!(!root.join("new_dir").exists());
        assert!(root.join(".git/HEAD").is_file());

        // 5. Diff is now empty
        let post_diffs = mgr
            .diff_checkpoint(session_id, &summary.id)
            .expect("post-restore diff");
        assert!(post_diffs.is_empty());
    }

    #[test]
    fn binary_diff_and_truncation_and_retention_pruning() {
        let (tmp, mgr) = setup_workspace();
        let root = tmp.path();
        let session_id = Uuid::new_v4();

        // Binary file
        fs::write(root.join("blob.bin"), [0xFF, 0xFE, 0x00, 0x01]).expect("write bin");
        // Large text file (> 200 lines)
        let original_lines: String = (0..250).map(|i| format!("line-{i}\n")).collect();
        fs::write(root.join("big.txt"), &original_lines).expect("write big.txt");

        let cp = mgr
            .create_checkpoint(session_id, 0, "init")
            .expect("create init cp");

        fs::write(root.join("blob.bin"), [0xFF, 0xFE, 0x00, 0x02]).expect("modify bin");
        let modified_lines: String = (0..250).map(|i| format!("changed-{i}\n")).collect();
        fs::write(root.join("big.txt"), &modified_lines).expect("modify big.txt");

        let diffs = mgr
            .diff_checkpoint(session_id, &cp.id)
            .expect("diff binary and big");
        let bin_diff = diffs
            .iter()
            .find(|d| d.path == "blob.bin")
            .expect("bin diff");
        assert_eq!(bin_diff.unified_diff, "<binary file>");

        let big_diff = diffs
            .iter()
            .find(|d| d.path == "big.txt")
            .expect("big diff");
        assert_eq!(big_diff.added_lines, 250);
        assert_eq!(big_diff.removed_lines, 250);
        assert!(big_diff.unified_diff.ends_with("... (truncated)"));

        // Create 32 more checkpoints -> retention cap keeps latest 30
        for turn in 1..=32 {
            mgr.create_checkpoint(session_id, turn, &format!("turn-{turn}"))
                .expect("create turn cp");
        }
        let listed = mgr.list_checkpoints(session_id).expect("list pruned");
        assert_eq!(listed.len(), MAX_CHECKPOINTS_PER_SESSION);
        assert_eq!(listed[0].turn_index, 32);
        assert_eq!(listed[listed.len() - 1].turn_index, 3);
    }

    #[test]
    fn path_traversal_is_rejected() {
        assert!(validate_rel_path("../escape.txt").is_err());
        assert!(validate_rel_path("a/../../escape.txt").is_err());
        assert!(validate_rel_path("/etc/passwd").is_err());
        assert!(validate_rel_path("a\\b.txt").is_err());
        assert!(validate_rel_path("").is_err());
        assert!(validate_rel_path("src/lib.rs").is_ok());

        assert!(validate_checkpoint_id("../bad").is_err());
        assert!(validate_checkpoint_id("cp-1-abcd1234").is_ok());
    }
}
