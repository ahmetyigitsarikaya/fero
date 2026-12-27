//! Automation state, subagent runs, mailbox, and agent memory persistence.

use rusqlite::{params, OptionalExtension};
use std::path::Path;

use crate::error::{CoreError, Result};

use super::{AgentMemoryRow, AutomationStateRow, SqliteStore, SubagentRunRow};

impl SqliteStore {
    pub async fn get_automation_state(
        &self,
        rule_name: &str,
    ) -> Result<Option<AutomationStateRow>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT rule_name, enabled, last_triggered_at, consecutive_failures,
                        daily_tokens_used, budget_day, paused_reason, total_runs,
                        total_condition_skips
                 FROM automation_state WHERE rule_name = ?1",
            )
            .map_err(CoreError::Sqlite)?;
        let row = stmt
            .query_row([rule_name], |r| {
                Ok(AutomationStateRow {
                    rule_name: r.get(0)?,
                    enabled: r.get::<_, i64>(1)? != 0,
                    last_triggered_at: r.get(2)?,
                    consecutive_failures: r.get::<_, u32>(3)?,
                    daily_tokens_used: r.get::<_, u64>(4)?,
                    budget_day: r.get(5)?,
                    paused_reason: r.get(6)?,
                    total_runs: r.get::<_, u64>(7)?,
                    total_condition_skips: r.get::<_, u64>(8)?,
                })
            })
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(row)
    }

    pub async fn upsert_automation_state(&self, row: &AutomationStateRow) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO automation_state (
                rule_name, enabled, last_triggered_at, consecutive_failures,
                daily_tokens_used, budget_day, paused_reason, total_runs,
                total_condition_skips, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(rule_name) DO UPDATE SET
                enabled = excluded.enabled,
                last_triggered_at = excluded.last_triggered_at,
                consecutive_failures = excluded.consecutive_failures,
                daily_tokens_used = excluded.daily_tokens_used,
                budget_day = excluded.budget_day,
                paused_reason = excluded.paused_reason,
                total_runs = excluded.total_runs,
                total_condition_skips = excluded.total_condition_skips,
                updated_at = excluded.updated_at",
            params![
                row.rule_name,
                if row.enabled { 1 } else { 0 },
                row.last_triggered_at,
                row.consecutive_failures,
                row.daily_tokens_used,
                row.budget_day,
                row.paused_reason,
                row.total_runs,
                row.total_condition_skips,
                now,
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    // ---- Swarm v2 Persistence (subagent_runs, subagent_mailbox, agent_memory) ----

    pub async fn upsert_subagent_run(&self, row: &SubagentRunRow) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO subagent_runs (
                agent_id, run_id, session_id, task_name, role, status, provider, model,
                isolation, depth, worktree_id, worktree_path, worktree_preserved,
                tokens_used, duration_ms, summary, changed_files_json, failover_history_json,
                messages_checkpoint_json, failure_kind, error, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
             ON CONFLICT(agent_id) DO UPDATE SET
                status = excluded.status,
                provider = excluded.provider,
                model = excluded.model,
                isolation = excluded.isolation,
                worktree_id = excluded.worktree_id,
                worktree_path = excluded.worktree_path,
                worktree_preserved = excluded.worktree_preserved,
                tokens_used = excluded.tokens_used,
                duration_ms = excluded.duration_ms,
                summary = excluded.summary,
                changed_files_json = excluded.changed_files_json,
                failover_history_json = excluded.failover_history_json,
                messages_checkpoint_json = excluded.messages_checkpoint_json,
                failure_kind = excluded.failure_kind,
                error = excluded.error,
                updated_at = excluded.updated_at",
            params![
                row.agent_id,
                row.run_id,
                row.session_id,
                row.task_name,
                row.role,
                row.status,
                row.provider,
                row.model,
                row.isolation,
                row.depth,
                row.worktree_id,
                row.worktree_path,
                if row.worktree_preserved { 1 } else { 0 },
                row.tokens_used,
                row.duration_ms,
                row.summary,
                row.changed_files_json,
                row.failover_history_json,
                row.messages_checkpoint_json,
                row.failure_kind,
                row.error,
                row.created_at,
                now,
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn get_subagent_run(&self, agent_id: &str) -> Result<Option<SubagentRunRow>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, run_id, session_id, task_name, role, status, provider, model,
                        isolation, depth, worktree_id, worktree_path, worktree_preserved,
                        tokens_used, duration_ms, summary, changed_files_json, failover_history_json,
                        messages_checkpoint_json, failure_kind, error, created_at, updated_at
                 FROM subagent_runs WHERE agent_id = ?1",
            )
            .map_err(CoreError::Sqlite)?;
        let row = stmt
            .query_row([agent_id], Self::map_subagent_run_row)
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(row)
    }

    pub async fn list_subagent_runs(&self, limit: usize) -> Result<Vec<SubagentRunRow>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, run_id, session_id, task_name, role, status, provider, model,
                        isolation, depth, worktree_id, worktree_path, worktree_preserved,
                        tokens_used, duration_ms, summary, changed_files_json, failover_history_json,
                        messages_checkpoint_json, failure_kind, error, created_at, updated_at
                 FROM subagent_runs ORDER BY updated_at DESC LIMIT ?1",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map([limit as i64], Self::map_subagent_run_row)
            .map_err(CoreError::Sqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(CoreError::Sqlite)?);
        }
        Ok(out)
    }

    /// Boot-time crash recovery: mark stale `running`/`waiting_for_user`/`queued` runs as `interrupted`
    /// and return preserved worktree IDs.
    pub async fn reconcile_interrupted_subagents(
        &self,
    ) -> Result<(usize, std::collections::HashSet<String>)> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, worktree_id, worktree_path FROM subagent_runs
                 WHERE status IN ('running', 'waiting_for_user', 'queued')",
            )
            .map_err(CoreError::Sqlite)?;
        let stale: Vec<(String, Option<String>, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(CoreError::Sqlite)?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);

        let mut preserved = std::collections::HashSet::new();
        for (agent_id, wt_id, wt_path) in &stale {
            let exists = wt_path
                .as_deref()
                .map(|p| Path::new(p).is_dir())
                .unwrap_or(false);
            if exists {
                if let Some(id) = wt_id {
                    preserved.insert(id.clone());
                }
            }
            conn.execute(
                "UPDATE subagent_runs
                 SET status = 'interrupted',
                     worktree_preserved = ?1,
                     error = 'Daemon restarted before completion',
                     updated_at = ?2
                 WHERE agent_id = ?3",
                params![if exists { 1 } else { 0 }, now, agent_id],
            )
            .map_err(CoreError::Sqlite)?;
        }

        // Also preserve worktrees of runs in `needs_reassignment`
        let mut stmt2 = conn
            .prepare("SELECT worktree_id FROM subagent_runs WHERE status = 'needs_reassignment' AND worktree_id IS NOT NULL")
            .map_err(CoreError::Sqlite)?;
        let keep: Vec<String> = stmt2
            .query_map([], |r| r.get(0))
            .map_err(CoreError::Sqlite)?
            .filter_map(|r| r.ok())
            .collect();
        for id in keep {
            preserved.insert(id);
        }

        Ok((stale.len(), preserved))
    }

    fn map_subagent_run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SubagentRunRow> {
        Ok(SubagentRunRow {
            agent_id: r.get(0)?,
            run_id: r.get(1)?,
            session_id: r.get(2)?,
            task_name: r.get(3)?,
            role: r.get(4)?,
            status: r.get(5)?,
            provider: r.get(6)?,
            model: r.get(7)?,
            isolation: r.get(8)?,
            depth: r.get(9)?,
            worktree_id: r.get(10)?,
            worktree_path: r.get(11)?,
            worktree_preserved: r.get::<_, i64>(12)? != 0,
            tokens_used: r.get(13)?,
            duration_ms: r.get(14)?,
            summary: r.get(15)?,
            changed_files_json: r.get(16)?,
            failover_history_json: r.get(17)?,
            messages_checkpoint_json: r.get(18)?,
            failure_kind: r.get(19)?,
            error: r.get(20)?,
            created_at: r.get(21)?,
            updated_at: r.get(22)?,
        })
    }

    pub async fn insert_subagent_mailbox(
        &self,
        msg: &crate::swarm::mailbox::MailboxMessage,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT OR REPLACE INTO subagent_mailbox (id, run_id, from_agent, to_agent, subject, body, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                msg.id,
                msg.run_id,
                msg.from_agent,
                msg.to_agent,
                msg.subject,
                msg.body,
                msg.created_at,
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn list_subagent_mailbox(
        &self,
        run_id: &str,
        limit: usize,
    ) -> Result<Vec<crate::swarm::mailbox::MailboxMessage>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT id, run_id, from_agent, to_agent, subject, body, created_at
                 FROM subagent_mailbox WHERE run_id = ?1 ORDER BY created_at ASC LIMIT ?2",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![run_id, limit as i64], |r| {
                Ok(crate::swarm::mailbox::MailboxMessage {
                    id: r.get(0)?,
                    run_id: r.get(1)?,
                    from_agent: r.get(2)?,
                    to_agent: r.get(3)?,
                    subject: r.get(4)?,
                    body: r.get(5)?,
                    created_at: r.get(6)?,
                })
            })
            .map_err(CoreError::Sqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(CoreError::Sqlite)?);
        }
        Ok(out)
    }

    pub async fn upsert_agent_memory(
        &self,
        project_id: &str,
        role: &str,
        key: &str,
        note: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO agent_memory (project_id, role, key, note, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project_id, role, key) DO UPDATE SET
                note = excluded.note,
                updated_at = excluded.updated_at",
            params![project_id, role, key, note, now],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn list_agent_memory(
        &self,
        project_id: &str,
        role: &str,
        limit: usize,
    ) -> Result<Vec<AgentMemoryRow>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT project_id, role, key, note, updated_at
                 FROM agent_memory
                 WHERE project_id = ?1 AND role = ?2
                 ORDER BY updated_at DESC LIMIT ?3",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![project_id, role, limit as i64], |r| {
                Ok(AgentMemoryRow {
                    project_id: r.get(0)?,
                    role: r.get(1)?,
                    key: r.get(2)?,
                    note: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })
            .map_err(CoreError::Sqlite)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(CoreError::Sqlite)?);
        }
        Ok(out)
    }

    // ---- Session Runtime State Persistence (crash-safe plan/checklist/ledger/waves) ----
}
