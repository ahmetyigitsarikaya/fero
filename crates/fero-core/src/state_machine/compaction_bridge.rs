//! Snapshot, message persistence, and compaction bridge for `AgentRuntime`.

use chrono::Utc;
use fero_protocol::DaemonEvent;
use rusqlite::params;
use serde_json::Value;
use uuid::Uuid;

use super::AgentRuntime;
use crate::error::Result;
use crate::llm::{LlmMessage, LlmToolCall};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SnapshotFileEntry {
    path: String,
    existed: bool,
    backup_file: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SnapshotManifest {
    reason: String,
    #[serde(default)]
    files: Vec<SnapshotFileEntry>,
}

impl AgentRuntime {
    fn snapshots_root(&self) -> std::path::PathBuf {
        if !self.config.project.state_dir.is_empty() {
            std::path::PathBuf::from(&self.config.project.state_dir).join("snapshots")
        } else {
            std::path::PathBuf::from(&self.config.project.root)
                .join(".fero")
                .join("state")
                .join("snapshots")
        }
    }

    /// Snapshot a single workspace file before mutating it (`write_file` / `edit_file`).
    pub async fn snapshot_file_before_mutation(
        &self,
        session_id: Uuid,
        rel_path: &str,
        reason: &str,
    ) -> Result<String> {
        let snapshot_id = Uuid::new_v4().to_string();
        let workspace_root = std::path::Path::new(&self.config.project.root);
        let target = workspace_root.join(rel_path);
        let snap_dir = self.snapshots_root().join(&snapshot_id);
        let files_dir = snap_dir.join("files");
        std::fs::create_dir_all(&files_dir)?;

        let entry = if target.exists() && target.is_file() {
            let original_bytes = std::fs::read(&target)?;
            let backup_rel = "files/0.bak".to_string();
            std::fs::write(snap_dir.join(&backup_rel), &original_bytes)?;
            SnapshotFileEntry {
                path: rel_path.to_string(),
                existed: true,
                backup_file: Some(backup_rel),
            }
        } else {
            SnapshotFileEntry {
                path: rel_path.to_string(),
                existed: false,
                backup_file: None,
            }
        };

        let manifest = SnapshotManifest {
            reason: reason.to_string(),
            files: vec![entry],
        };
        let manifest_json = serde_json::to_string_pretty(&manifest)?;
        std::fs::write(snap_dir.join("manifest.json"), manifest_json.as_bytes())?;

        let now = chrono::Utc::now().to_rfc3339();
        let label = format!("{reason}: {rel_path}");
        {
            let conn = self.storage.conn().await;
            conn.execute(
                "INSERT INTO snapshots (id, session_id, label, git_ref, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    snapshot_id,
                    session_id.to_string(),
                    label,
                    Option::<String>::None,
                    manifest_json,
                    now,
                ],
            )?;
        } // conn dropped before bus.emit

        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::SnapshotCreated {
                    snapshot_id: snapshot_id.clone(),
                    label,
                    git_ref: None,
                    reason: reason.to_string(),
                },
            )
            .await?;

        Ok(snapshot_id)
    }

    /// List snapshots for a session.
    pub async fn list_snapshots(&self, session_id: Uuid) -> Result<Vec<Value>> {
        self.storage.list_snapshots(session_id).await
    }

    /// Compute a unified line diff between a snapshot's backed-up files and the current workspace files.
    pub async fn snapshot_diff(&self, session_id: Uuid, snapshot_id: &str) -> Result<Value> {
        let (label, created_at, metadata_json) = {
            let conn = self.storage.conn().await;
            conn.query_row(
                "SELECT label, created_at, metadata_json FROM snapshots WHERE id = ?1 AND session_id = ?2",
                params![snapshot_id, session_id.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )?
        }; // conn dropped before disk I/O

        let snap_dir = self.snapshots_root().join(snapshot_id);
        let manifest: Option<SnapshotManifest> =
            serde_json::from_str(&metadata_json).ok().or_else(|| {
                std::fs::read_to_string(snap_dir.join("manifest.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
            });

        let workspace_root = std::path::Path::new(&self.config.project.root);
        let mut files_out = Vec::new();

        if let Some(manifest) = manifest {
            for file in manifest.files {
                let target = workspace_root.join(&file.path);
                let before_text = if file.existed {
                    file.backup_file
                        .as_ref()
                        .and_then(|rel| std::fs::read_to_string(snap_dir.join(rel)).ok())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let after_text = std::fs::read_to_string(&target).unwrap_or_default();
                let unified = build_simple_unified_diff(&file.path, &before_text, &after_text);
                files_out.push(serde_json::json!({
                    "path": file.path,
                    "existed_before": file.existed,
                    "exists_now": target.exists(),
                    "diff": unified,
                }));
            }
        }

        Ok(serde_json::json!({
            "snapshot_id": snapshot_id,
            "label": label,
            "created_at": created_at,
            "files": files_out,
        }))
    }

    /// Append a message to the session message history.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_message(
        &self,
        session_id: Uuid,
        agent_id: &str,
        role: &str,
        content: &str,
        tool_calls: &[LlmToolCall],
        tool_call_id: Option<&str>,
        token_estimate: u64,
    ) -> Result<()> {
        self.append_message_with_metadata(
            session_id,
            agent_id,
            role,
            content,
            tool_calls,
            tool_call_id,
            token_estimate,
            "{}",
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn append_message_with_metadata(
        &self,
        session_id: Uuid,
        agent_id: &str,
        role: &str,
        content: &str,
        tool_calls: &[LlmToolCall],
        tool_call_id: Option<&str>,
        token_estimate: u64,
        metadata_json: &str,
    ) -> Result<()> {
        let id = Uuid::new_v4().to_string();
        let seq = Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let tool_calls_json = serde_json::to_string(tool_calls)?;
        self.storage
            .append_message_with_metadata(
                session_id,
                id.as_str(),
                seq,
                agent_id,
                role,
                content,
                tool_calls_json.as_str(),
                tool_call_id,
                token_estimate,
                metadata_json,
            )
            .await?;
        Ok(())
    }

    /// Get active (uncompacted) token count for a session.
    pub async fn active_token_count(&self, session_id: Uuid) -> Result<u64> {
        let conn = self.storage.conn().await;
        let sum: i64 = conn.query_row(
            "SELECT COALESCE(SUM(token_estimate), 0) FROM messages WHERE session_id = ?1 AND compacted = 0",
            [session_id.to_string()],
            |r| r.get(0),
        )?;
        Ok(sum as u64)
    }

    /// Check if compaction is needed and trigger it (55% of context or 60K ceiling, whichever is smaller).
    pub async fn maybe_compact(&self, session_id: Uuid) -> Result<bool> {
        let active_cfg = self.llm_router.active_config().await;
        let active_ctx = if active_cfg.id == "mock" {
            self.config.max_context_tokens
        } else {
            active_cfg
                .context_window
                .unwrap_or(self.config.max_context_tokens)
        }
        .max(1) as usize;
        let ratio = if self.config.compaction_threshold_ratio > 0.0
            && self.config.compaction_threshold_ratio <= 1.0
        {
            self.config.compaction_threshold_ratio
        } else {
            0.55
        };
        let ceiling = if self.config.compaction_token_ceiling > 0 {
            self.config.compaction_token_ceiling as usize
        } else {
            60_000
        };
        let threshold =
            crate::compaction::compute_compaction_threshold(active_ctx, ratio, ceiling) as u64;

        let active_tokens = self.active_token_count(session_id).await?;
        if active_tokens > threshold {
            self.compact_session(session_id).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Compact a session by summarizing older messages into a compact checkpoint while pinning
    /// the original task prompt, active PlanDocument + Contract, checklist, and FileMutationLedger.
    pub async fn compact_session(&self, session_id: Uuid) -> Result<()> {
        let recent_limit: i64 = 6; // Keep last 6 messages uncompacted
        let session_id_str = session_id.to_string();
        let active_plan = self.active_plans.read().await.get(&session_id).cloned();
        let checklist = self
            .task_checklists
            .read()
            .await
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        let ledger = self
            .mutation_ledgers
            .read()
            .await
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        let pinned_artifacts = crate::compaction::build_pinned_context_block(
            active_plan.as_ref(),
            &checklist,
            &ledger,
        );

        // Do all synchronous SQLite work inside tight lock scope
        let summary = {
            let conn = self.storage.conn().await;

            // Pin the initiating user prompt so original task requirements are NEVER lost across compaction
            let pinned_user_prompt: Option<String> = conn
                .query_row(
                    "SELECT content FROM messages WHERE session_id = ?1 AND role = 'user' ORDER BY seq ASC LIMIT 1",
                    [session_id_str.clone()],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .filter(|s| !s.trim().is_empty());

            // Mark older messages as compacted
            conn.execute(
                "UPDATE messages SET compacted = 1 WHERE session_id = ?1 AND compacted = 0 AND id NOT IN (
                    SELECT id FROM messages WHERE session_id = ?1 AND compacted = 0 ORDER BY seq DESC LIMIT ?2
                )",
                params![session_id_str, recent_limit],
            )?;

            // Generate compact summary of compacted messages
            let mut stmt = conn.prepare(
                "SELECT role, content FROM messages WHERE session_id = ?1 AND compacted = 1 ORDER BY seq ASC"
            )?;
            let rows = stmt.query_map([session_id_str.clone()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;

            let mut summary_parts = Vec::new();
            let mut total_chars = 0usize;
            for row in rows {
                let (role, content) = row?;
                if !content.is_empty() && total_chars < 400 {
                    let preview: String = content.chars().take(48).collect();
                    let line = format!("[{role}] {preview}");
                    total_chars += line.len();
                    summary_parts.push(line);
                }
            }

            let mut out = String::new();
            if let Some(pinned) = pinned_user_prompt {
                let clipped: String = pinned.chars().take(2000).collect();
                out.push_str(&format!(
                    "[Pinned Task Requirements — DO NOT FORGET]\n{clipped}\n\n"
                ));
            }
            if !pinned_artifacts.is_empty() {
                out.push_str(&pinned_artifacts);
                out.push_str("\n\n");
            }
            if summary_parts.is_empty() {
                out.push_str("Compacted checkpoint.");
            } else {
                out.push_str(&format!(
                    "Compacted checkpoint ({} turns):\n{}",
                    summary_parts.len(),
                    summary_parts.join("\n")
                ));
            }
            out
        }; // conn dropped here

        // Insert summary checkpoint message (async)
        let id = Uuid::new_v4().to_string();
        let seq = Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let token_estimate = (summary.len() / 4).max(1) as u64;
        self.storage
            .append_message(
                session_id,
                id.as_str(),
                seq,
                "system",
                "system",
                &summary,
                "[]",
                None,
                token_estimate,
            )
            .await?;

        // Broadcast compaction event
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::LogEntry {
                    level: "info".into(),
                    message: "Context compacted".into(),
                },
            )
            .await?;

        Ok(())
    }

    /// Create a snapshot of the current session state.
    pub async fn create_snapshot(
        &self,
        session_id: Uuid,
        label: &str,
        reason: &str,
    ) -> Result<String> {
        let snapshot_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let manifest = SnapshotManifest {
            reason: reason.to_string(),
            files: Vec::new(),
        };
        let metadata_json = serde_json::to_string(&manifest)?;

        {
            let conn = self.storage.conn().await;
            conn.execute(
                "INSERT INTO snapshots (id, session_id, label, git_ref, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    snapshot_id,
                    session_id.to_string(),
                    label,
                    Option::<String>::None,
                    metadata_json,
                    now,
                ],
            )?;
        } // conn dropped before bus.emit (prevents re-entrant mutex deadlock)

        // Broadcast snapshot created event
        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::SnapshotCreated {
                    snapshot_id: snapshot_id.clone(),
                    label: label.to_string(),
                    git_ref: None,
                    reason: reason.to_string(),
                },
            )
            .await?;

        Ok(snapshot_id)
    }

    /// Rollback to a snapshot: restores backed-up files byte-for-byte, removes newly created files,
    /// and marks messages created after the snapshot as compacted.
    pub async fn rollback_snapshot(&self, session_id: Uuid, snapshot_id: &str) -> Result<()> {
        let (_snap_time, metadata_json) = {
            let conn = self.storage.conn().await;
            let (snap_time, metadata_json): (String, String) = conn.query_row(
                "SELECT created_at, metadata_json FROM snapshots WHERE id = ?1 AND session_id = ?2",
                params![snapshot_id, session_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;

            conn.execute(
                "UPDATE messages SET compacted = 1 WHERE session_id = ?1 AND created_at > ?2",
                params![session_id.to_string(), snap_time],
            )?;
            (snap_time, metadata_json)
        }; // conn dropped before filesystem/event work

        let snap_dir = self.snapshots_root().join(snapshot_id);
        let manifest: Option<SnapshotManifest> =
            serde_json::from_str(&metadata_json).ok().or_else(|| {
                std::fs::read_to_string(snap_dir.join("manifest.json"))
                    .ok()
                    .and_then(|s| serde_json::from_str(&s).ok())
            });

        if let Some(manifest) = manifest {
            let workspace_root = std::path::Path::new(&self.config.project.root);
            for file in manifest.files {
                let target = workspace_root.join(&file.path);
                if !target.starts_with(workspace_root) {
                    continue;
                }
                if file.existed {
                    if let Some(backup_rel) = file.backup_file {
                        let backup_path = snap_dir.join(backup_rel);
                        if backup_path.exists() {
                            if let Some(parent) = target.parent() {
                                std::fs::create_dir_all(parent)?;
                            }
                            let raw_bytes = std::fs::read(&backup_path)?;
                            std::fs::write(&target, &raw_bytes)?;
                        }
                    }
                } else if target.exists() {
                    std::fs::remove_file(&target)?;
                }
            }
        }

        self.bus
            .emit(
                Some(session_id),
                DaemonEvent::LogEntry {
                    level: "info".into(),
                    message: format!("Rolled back to snapshot {snapshot_id}"),
                },
            )
            .await?;

        Ok(())
    }
}

fn build_simple_unified_diff(path: &str, before: &str, after: &str) -> String {
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let max_len = old_lines.len().max(new_lines.len());
    let mut has_diff = false;
    for i in 0..max_len {
        match (old_lines.get(i), new_lines.get(i)) {
            (Some(a), Some(b)) if a == b => {
                out.push_str(&format!(" {a}\n"));
            }
            (Some(a), Some(b)) => {
                has_diff = true;
                out.push_str(&format!("-{a}\n+{b}\n"));
            }
            (Some(a), None) => {
                has_diff = true;
                out.push_str(&format!("-{a}\n"));
            }
            (None, Some(b)) => {
                has_diff = true;
                out.push_str(&format!("+{b}\n"));
            }
            (None, None) => {}
        }
    }
    if !has_diff {
        out.push_str(" (no changes)\n");
    }
    out
}

/// Rolling Vision pruner: keep at most `keep_existing` recent messages with attached images,
/// replacing older image payloads with a compact text note `[Önceki ekran görüntüsü temizlendi]`.
pub(super) fn prune_rolling_vision_frames(messages: &mut [LlmMessage], keep_existing: usize) {
    let mut seen = 0usize;
    for msg in messages.iter_mut().rev() {
        if !msg.images.is_empty() {
            if seen < keep_existing {
                seen += 1;
            } else {
                msg.images.clear();
                msg.content = Some("[Önceki ekran görüntüsü temizlendi]".to_string());
            }
        }
    }
}

pub(super) fn strip_images_from_messages(messages: &mut [LlmMessage], note: &str) {
    for msg in messages {
        if !msg.images.is_empty() {
            msg.images.clear();
            match msg.content.as_mut() {
                Some(existing) if !existing.is_empty() => {
                    existing.push('\n');
                    existing.push_str(note);
                }
                _ => {
                    msg.content = Some(note.to_string());
                }
            }
        }
    }
}
