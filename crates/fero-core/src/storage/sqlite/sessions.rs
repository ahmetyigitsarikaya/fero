//! Session, snapshot, and runtime-state persistence.

use fero_protocol::{PermissionProfile, SessionKind};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{CoreError, Result};

use super::{SessionRuntimeStateRow, SqliteStore};

impl SqliteStore {
    pub async fn create_session(
        &self,
        session_id: Uuid,
        project_root: &str,
        profile: PermissionProfile,
    ) -> Result<()> {
        self.create_session_with_kind(
            session_id,
            project_root,
            profile,
            &SessionKind::MainWorkspace,
        )
        .await
    }

    pub async fn create_session_with_kind(
        &self,
        session_id: Uuid,
        project_root: &str,
        profile: PermissionProfile,
        kind: &SessionKind,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        let scope_key = kind.scope_key();
        conn.execute(
            "INSERT INTO sessions (id, project_root, profile, status, created_at, updated_at, session_kind)
             VALUES (?1, ?2, ?3, 'active', ?4, ?4, ?5)",
            params![
                session_id.to_string(),
                project_root,
                profile.as_str(),
                now,
                scope_key
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn list_sessions(&self, limit: usize) -> Result<Vec<serde_json::Value>> {
        self.list_sessions_filtered(limit, None).await
    }

    pub async fn get_session_kind(&self, session_id: Uuid) -> Result<SessionKind> {
        let conn = self.conn.lock().await;
        let raw: Option<String> = conn
            .query_row(
                "SELECT session_kind FROM sessions WHERE id = ?1",
                params![session_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(raw
            .as_deref()
            .map(SessionKind::from_scope_key)
            .unwrap_or_default())
    }

    pub async fn list_sessions_filtered(
        &self,
        limit: usize,
        kind_filter: Option<&SessionKind>,
    ) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().await;
        let mut out = Vec::new();
        if let Some(kind) = kind_filter {
            let scope_key = kind.scope_key();
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_root, profile, status, created_at, updated_at, session_kind
                     FROM sessions WHERE session_kind = ?1 ORDER BY created_at DESC LIMIT ?2",
                )
                .map_err(CoreError::Sqlite)?;
            let rows = stmt
                .query_map(params![scope_key, limit as i64], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, String>(0)?,
                        "project_root": row.get::<_, String>(1)?,
                        "profile": row.get::<_, String>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "created_at": row.get::<_, String>(4)?,
                        "updated_at": row.get::<_, String>(5)?,
                        "session_kind": row.get::<_, String>(6)?,
                    }))
                })
                .map_err(CoreError::Sqlite)?;
            for row in rows {
                out.push(row.map_err(CoreError::Sqlite)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, project_root, profile, status, created_at, updated_at, session_kind
                     FROM sessions ORDER BY created_at DESC LIMIT ?1",
                )
                .map_err(CoreError::Sqlite)?;
            let rows = stmt
                .query_map([limit as i64], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, String>(0)?,
                        "project_root": row.get::<_, String>(1)?,
                        "profile": row.get::<_, String>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "created_at": row.get::<_, String>(4)?,
                        "updated_at": row.get::<_, String>(5)?,
                        "session_kind": row.get::<_, String>(6)?,
                    }))
                })
                .map_err(CoreError::Sqlite)?;
            for row in rows {
                out.push(row.map_err(CoreError::Sqlite)?);
            }
        }
        Ok(out)
    }

    pub async fn create_snapshot(
        &self,
        snapshot_id: &str,
        session_id: Uuid,
        label: &str,
        git_ref: Option<&str>,
        metadata: &serde_json::Value,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO snapshots (id, session_id, label, git_ref, metadata_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                snapshot_id,
                session_id.to_string(),
                label,
                git_ref,
                metadata.to_string(),
                now
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn list_snapshots(&self, session_id: Uuid) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT id, label, git_ref, metadata_json, created_at
                 FROM snapshots WHERE session_id = ?1 ORDER BY created_at DESC",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map([session_id.to_string()], |row| {
                let meta_str: String = row.get(3)?;
                Ok(serde_json::json!({
                    "id": row.get::<_, String>(0)?,
                    "label": row.get::<_, String>(1)?,
                    "git_ref": row.get::<_, Option<String>>(2)?,
                    "metadata": serde_json::from_str::<Value>(&meta_str).unwrap_or(Value::Null),
                    "created_at": row.get::<_, String>(4)?,
                }))
            })
            .map_err(CoreError::Sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(CoreError::Sqlite)?);
        }
        Ok(out)
    }

    pub async fn upsert_session_runtime_state(&self, row: &SessionRuntimeStateRow) -> Result<()> {
        let updated_at = if row.updated_at.is_empty() {
            chrono::Utc::now().to_rfc3339()
        } else {
            row.updated_at.clone()
        };
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO session_runtime_state (
                session_id, plan_json, checklist_json, ledger_json, waves_json, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(session_id) DO UPDATE SET
                plan_json = COALESCE(excluded.plan_json, session_runtime_state.plan_json),
                checklist_json = COALESCE(excluded.checklist_json, session_runtime_state.checklist_json),
                ledger_json = COALESCE(excluded.ledger_json, session_runtime_state.ledger_json),
                waves_json = COALESCE(excluded.waves_json, session_runtime_state.waves_json),
                updated_at = excluded.updated_at",
            params![
                row.session_id,
                row.plan_json,
                row.checklist_json,
                row.ledger_json,
                row.waves_json,
                updated_at,
            ],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn get_session_runtime_state(
        &self,
        session_id: Uuid,
    ) -> Result<Option<SessionRuntimeStateRow>> {
        let session_key = session_id.to_string();
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT session_id, plan_json, checklist_json, ledger_json, waves_json, updated_at
                 FROM session_runtime_state WHERE session_id = ?1",
            )
            .map_err(CoreError::Sqlite)?;
        let row = stmt
            .query_row([session_key], |r| {
                Ok(SessionRuntimeStateRow {
                    session_id: r.get(0)?,
                    plan_json: r.get(1)?,
                    checklist_json: r.get(2)?,
                    ledger_json: r.get(3)?,
                    waves_json: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(row)
    }

    pub async fn delete_session_runtime_state(&self, session_id: Uuid) -> Result<()> {
        let session_key = session_id.to_string();
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM session_runtime_state WHERE session_id = ?1",
            [session_key],
        )
        .map_err(CoreError::Sqlite)?;
        Ok(())
    }
}
