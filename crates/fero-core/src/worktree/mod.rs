//! Isolated Git Worktree lifecycle manager for parallel subagents.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::config::normalize_path_string;
use crate::error::{CoreError, Result};

const GIT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    #[default]
    Merge,
    Squash,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub task_id: String,
    pub branch: String,
    pub path: String,
    pub base_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeDiffSummary {
    pub task_id: String,
    pub branch: String,
    pub status_porcelain: String,
    pub diff: String,
    pub has_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeOutcome {
    pub task_id: String,
    pub branch: String,
    pub merged: bool,
    pub conflicts: Vec<String>,
    pub message: String,
}

/// Manages temporary Git worktrees under `<project_root>/.fero/state/worktrees/<task_id>/`.
#[derive(Debug, Clone)]
pub struct WorktreeManager {
    project_root: PathBuf,
    worktrees_dir: PathBuf,
    merge_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl WorktreeManager {
    pub fn new(project_root: &Path, state_dir: &Path) -> Self {
        Self {
            project_root: project_root.to_path_buf(),
            worktrees_dir: state_dir.join("worktrees"),
            merge_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    pub fn branch_name(task_id: &str) -> String {
        let short: String = task_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(24)
            .collect();
        format!("fero/task/{short}")
    }

    pub fn worktree_path(&self, task_id: &str) -> PathBuf {
        self.worktrees_dir.join(task_id)
    }

    async fn run_git(&self, cwd: &Path, args: &[&str]) -> Result<(bool, String, String)> {
        let clean_cwd = crate::tools::strip_windows_verbatim_prefix(cwd);
        let mut cmd = Command::new("git");
        crate::process_util::configure_hidden_tokio_command(&mut cmd);
        cmd.args(args)
            .current_dir(&clean_cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = cmd.spawn().map_err(|e| {
            CoreError::Transport(format!("failed to spawn git {}: {e}", args.join(" ")))
        })?;

        let output = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| CoreError::Transport(format!("git {} timed out", args.join(" "))))??;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        Ok((output.status.success(), stdout, stderr))
    }

    /// Check whether `project_root` is inside a Git working tree.
    pub async fn is_git_repo(&self) -> bool {
        matches!(
            self.run_git(&self.project_root, &["rev-parse", "--is-inside-work-tree"])
                .await,
            Ok((true, out, _)) if out.trim() == "true"
        )
    }

    /// Check whether the repo has at least one commit (`HEAD`).
    pub async fn has_head_commit(&self) -> bool {
        matches!(
            self.run_git(&self.project_root, &["rev-parse", "--verify", "HEAD"])
                .await,
            Ok((true, _, _))
        )
    }

    /// Explicitly initialize a Git repo with an initial commit (for tests or explicit user opt-in).
    pub async fn ensure_git_repo(&self) -> Result<()> {
        if !self.is_git_repo().await {
            let (ok, _, err) = self.run_git(&self.project_root, &["init"]).await?;
            if !ok {
                return Err(CoreError::Config(format!("git init failed: {err}")));
            }
        }
        let _ = self
            .run_git(
                &self.project_root,
                &["config", "user.email", "fero@localhost"],
            )
            .await;
        let _ = self
            .run_git(&self.project_root, &["config", "user.name", "Fero"])
            .await;
        if !self.has_head_commit().await {
            let _ = self.run_git(&self.project_root, &["add", "-A"]).await;
            let (ok, _, err) = self
                .run_git(
                    &self.project_root,
                    &["commit", "--allow-empty", "-m", "Initial commit"],
                )
                .await?;
            if !ok {
                return Err(CoreError::Config(format!(
                    "git initial commit failed: {err}"
                )));
            }
        }
        Ok(())
    }

    /// Create an isolated worktree under `.fero/state/worktrees/<task_id>/` on branch `fero/task/<short_id>`.
    pub async fn create(&self, task_id: &str, base_ref: Option<&str>) -> Result<WorktreeInfo> {
        let _git_guard = self.merge_lock.lock().await;
        if !self.is_git_repo().await || !self.has_head_commit().await {
            return Err(CoreError::Config(
                "workspace is not a Git repository with an initial HEAD commit".into(),
            ));
        }

        tokio::fs::create_dir_all(&self.worktrees_dir).await?;
        let wt_path = self.worktree_path(task_id);
        let branch = Self::branch_name(task_id);
        let base = base_ref.unwrap_or("HEAD");

        if wt_path.exists() {
            let _ = self.cleanup_unlocked(task_id).await;
        }

        let wt_str = wt_path.to_string_lossy().to_string();
        let (ok, _, err) = self
            .run_git(
                &self.project_root,
                &["worktree", "add", "-b", &branch, &wt_str, base],
            )
            .await?;
        if !ok {
            return Err(CoreError::Config(format!(
                "git worktree add failed: {}",
                err.trim()
            )));
        }

        Ok(WorktreeInfo {
            task_id: task_id.to_string(),
            branch,
            path: normalize_path_string(&wt_path),
            base_ref: base.to_string(),
        })
    }

    /// Commit any uncommitted edits in the worktree (if needed for diff/merge) and return a compact summary.
    pub async fn diff_summary(&self, task_id: &str) -> Result<WorktreeDiffSummary> {
        let wt_path = self.worktree_path(task_id);
        if !wt_path.exists() {
            return Err(CoreError::CapabilityNotFound(format!(
                "worktree '{task_id}'"
            )));
        }
        let branch = Self::branch_name(task_id);
        let (_, status_porcelain, _) = self.run_git(&wt_path, &["status", "--porcelain"]).await?;
        let (_, diff_unstaged, _) = self.run_git(&wt_path, &["diff"]).await?;
        let (_, diff_committed, _) = self
            .run_git(&wt_path, &["diff", &format!("HEAD...{branch}")])
            .await?;

        let combined_diff = if !diff_unstaged.trim().is_empty() {
            diff_unstaged
        } else {
            diff_committed
        };
        let has_changes = !status_porcelain.trim().is_empty() || !combined_diff.trim().is_empty();

        Ok(WorktreeDiffSummary {
            task_id: task_id.to_string(),
            branch,
            status_porcelain,
            diff: combined_diff,
            has_changes,
        })
    }

    /// Stage and commit any dirty files inside the worktree, then merge cleanly into the main repo branch.
    /// On conflict, aborts the merge cleanly and returns conflict paths without corrupting the main tree.
    pub async fn merge_back(&self, task_id: &str, strategy: MergeStrategy) -> Result<MergeOutcome> {
        let wt_path = self.worktree_path(task_id);
        if !wt_path.exists() {
            return Err(CoreError::CapabilityNotFound(format!(
                "worktree '{task_id}'"
            )));
        }
        let branch = Self::branch_name(task_id);

        // Stage & commit any changes inside the isolated worktree
        let (_, status, _) = self.run_git(&wt_path, &["status", "--porcelain"]).await?;
        if !status.trim().is_empty() {
            let _ = self
                .run_git(&wt_path, &["config", "user.email", "fero@localhost"])
                .await;
            let _ = self
                .run_git(&wt_path, &["config", "user.name", "Fero"])
                .await;
            let (add_ok, _, add_err) = self.run_git(&wt_path, &["add", "-A"]).await?;
            if !add_ok {
                return Err(CoreError::Config(format!("git add failed: {add_err}")));
            }
            let msg = format!("fero: task {task_id}");
            let (cm_ok, _, cm_err) = self.run_git(&wt_path, &["commit", "-m", &msg]).await?;
            if !cm_ok {
                return Err(CoreError::Config(format!("git commit failed: {cm_err}")));
            }
        }

        // Serialize merges into the main working tree so concurrent subagents never race on .git/index.lock
        let _merge_guard = self.merge_lock.lock().await;

        // Protect dirty user edits in main working tree before attempting merge
        let (_, wt_files_out, _) = self
            .run_git(
                &self.project_root,
                &["diff", "--name-only", &format!("HEAD...{branch}")],
            )
            .await?;
        let (_, main_dirty_out, _) = self
            .run_git(&self.project_root, &["status", "--porcelain"])
            .await?;
        if !main_dirty_out.trim().is_empty() {
            let wt_files: std::collections::HashSet<&str> = wt_files_out
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            let dirty_conflicts: Vec<String> = main_dirty_out
                .lines()
                .filter_map(|line| line.get(3..).map(str::trim))
                .filter(|p| wt_files.contains(p))
                .map(String::from)
                .collect();
            if !dirty_conflicts.is_empty() {
                return Ok(MergeOutcome {
                    task_id: task_id.to_string(),
                    branch,
                    merged: false,
                    conflicts: dirty_conflicts,
                    message:
                        "aborted merge: main working tree has uncommitted edits on target files"
                            .into(),
                });
            }
        }

        // Check if branch has anything ahead of HEAD
        let (_, rev_out, _) = self
            .run_git(
                &self.project_root,
                &["rev-list", "--count", &format!("HEAD..{branch}")],
            )
            .await?;
        if rev_out.trim() == "0" {
            return Ok(MergeOutcome {
                task_id: task_id.to_string(),
                branch,
                merged: true,
                conflicts: Vec::new(),
                message: "no changes to merge".into(),
            });
        }

        let merge_args: Vec<&str> = match strategy {
            MergeStrategy::Merge => vec!["merge", "--no-ff", "--no-edit", &branch],
            MergeStrategy::Squash => vec!["merge", "--squash", &branch],
        };

        let (ok, out, err) = self.run_git(&self.project_root, &merge_args).await?;
        if ok {
            if matches!(strategy, MergeStrategy::Squash) {
                let msg = format!("fero: squash {task_id}");
                let _ = self
                    .run_git(&self.project_root, &["commit", "-m", &msg])
                    .await;
            }
            return Ok(MergeOutcome {
                task_id: task_id.to_string(),
                branch,
                merged: true,
                conflicts: Vec::new(),
                message: out.trim().to_string(),
            });
        }

        // Collect conflicted files, then abort merge cleanly so main working tree stays clean
        let (_, conflict_out, _) = self
            .run_git(
                &self.project_root,
                &["diff", "--name-only", "--diff-filter=U"],
            )
            .await?;
        let conflicts: Vec<String> = conflict_out
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();

        let _ = self
            .run_git(&self.project_root, &["merge", "--abort"])
            .await;

        Ok(MergeOutcome {
            task_id: task_id.to_string(),
            branch,
            merged: false,
            conflicts,
            message: format!("merge conflict aborted cleanly: {}", err.trim()),
        })
    }

    /// Remove a single worktree and delete its temporary `fero/task/<short_id>` branch.
    /// Retries transient Windows file-handle locks with bounded backoff.
    pub async fn cleanup(&self, task_id: &str) -> Result<()> {
        let _git_guard = self.merge_lock.lock().await;
        self.cleanup_unlocked(task_id).await
    }

    async fn cleanup_unlocked(&self, task_id: &str) -> Result<()> {
        let wt_path = self.worktree_path(task_id);
        let branch = Self::branch_name(task_id);
        let wt_str = wt_path.to_string_lossy().to_string();

        for delay_ms in [0u64, 150, 400, 800] {
            if delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            let (ok, _, _) = self
                .run_git(
                    &self.project_root,
                    &["worktree", "remove", "--force", &wt_str],
                )
                .await?;
            if ok || !wt_path.exists() {
                break;
            }
            let _ = tokio::fs::remove_dir_all(&wt_path).await;
        }
        let _ = self
            .run_git(&self.project_root, &["worktree", "prune"])
            .await;
        let _ = self
            .run_git(&self.project_root, &["branch", "-D", &branch])
            .await;
        Ok(())
    }

    /// List active `fero/task/*` worktrees in `.fero/state/worktrees/`.
    pub async fn list(&self) -> Result<Vec<WorktreeInfo>> {
        let mut out = Vec::new();
        if !self.worktrees_dir.exists() {
            return Ok(out);
        }
        let mut entries = tokio::fs::read_dir(&self.worktrees_dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await?.is_dir() {
                let task_id = entry.file_name().to_string_lossy().to_string();
                out.push(WorktreeInfo {
                    branch: Self::branch_name(&task_id),
                    path: normalize_path_string(&entry.path()),
                    base_ref: "HEAD".into(),
                    task_id,
                });
            }
        }
        out.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        Ok(out)
    }

    /// Prune any orphaned Fero worktrees except those explicitly preserved for crash recovery.
    pub async fn prune_orphans_except(
        &self,
        preserved: &std::collections::HashSet<String>,
    ) -> Result<usize> {
        let active = self.list().await?;
        let mut count = 0usize;
        for wt in active {
            if preserved.contains(&wt.task_id) {
                continue;
            }
            let _ = self.cleanup(&wt.task_id).await;
            count += 1;
        }
        Ok(count)
    }

    /// Prune any orphaned Fero worktrees on daemon startup or shutdown.
    pub async fn prune_orphans(&self) -> Result<usize> {
        self.prune_orphans_except(&std::collections::HashSet::new())
            .await
    }
}
