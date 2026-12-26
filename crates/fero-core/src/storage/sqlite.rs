//! SQLite storage layer: connection manager, migrations, FTS5 capability index.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use fero_protocol::{
    CapabilityDescriptor, CapabilityKind, CapabilitySource, DaemonEvent, EventEnvelope,
    PermissionProfile, SessionKind,
};
use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::error::{CoreError, Result};
use serde_json::Value;

/// Thread-safe SQLite connection manager with WAL + FTS5.
#[derive(Clone)]
pub struct SqliteStore {
    /// Single writer connection wrapped in a mutex for serialization.
    /// Read-only operations can use separate read connections if needed.
    conn: Arc<Mutex<Connection>>,
}

impl SqliteStore {
    /// Construct a memory-only store for tests and non-persistent tools.
    pub(crate) fn open_memory_sync() -> Self {
        let conn = rusqlite::Connection::open_in_memory()
            .unwrap_or_else(|_| panic!("failed to open in-memory sqlite"));
        Self {
            conn: Arc::new(Mutex::new(conn)),
        }
    }

    /// Open the database, enable WAL + FK, run migrations, create FTS5 index.
    pub async fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        let path = db_path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create dir for {}", path.display()))?;
        }

        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )
        .with_context(|| format!("open sqlite at {}", path.display()))?;

        // Enable WAL mode and foreign keys
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(CoreError::Sqlite)?;

        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate().await?;
        store.ensure_fts5_sync_triggers().await?;

        Ok(store)
    }

    /// Get a mutable reference to the connection for transactions.
    pub async fn conn(&self) -> tokio::sync::MutexGuard<'_, Connection> {
        self.conn.lock().await
    }

    /// Run idempotent schema migrations.
    async fn migrate(&self) -> Result<()> {
        let conn = self.conn.lock().await;

        // User_version tracks schema version
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;

        if version < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS sessions (
                    id TEXT PRIMARY KEY,
                    project_root TEXT NOT NULL,
                    profile TEXT NOT NULL DEFAULT 'safe',
                    status TEXT NOT NULL DEFAULT 'active',
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS events (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id TEXT,
                    event_type TEXT NOT NULL,
                    payload_json TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_events_session ON events(session_id);
                CREATE INDEX IF NOT EXISTS idx_events_type ON events(event_type);
                CREATE TABLE IF NOT EXISTS blackboard (
                    id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL,
                    agent_id TEXT NOT NULL,
                    key TEXT NOT NULL,
                    value_json TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_blackboard_session ON blackboard(session_id);
                CREATE TABLE IF NOT EXISTS snapshots (
                    id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    git_ref TEXT,
                    metadata_json TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS capabilities (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    source TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    tags_json TEXT NOT NULL DEFAULT '[]',
                    entrypoint_path TEXT NOT NULL,
                    input_schema_json TEXT,
                    required_env_json TEXT NOT NULL DEFAULT '[]',
                    content_hash TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_capabilities_kind ON capabilities(kind);
                CREATE INDEX IF NOT EXISTS idx_capabilities_source ON capabilities(source);
                CREATE INDEX IF NOT EXISTS idx_capabilities_name ON capabilities(name);
                CREATE INDEX IF NOT EXISTS idx_capabilities_hash ON capabilities(content_hash);
                CREATE VIRTUAL TABLE IF NOT EXISTS capabilities_fts USING fts5(
                    id UNINDEXED,
                    name,
                    summary,
                    tags,
                    body_preview,
                    content=capabilities,
                    content_rowid=rowid
                );",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 1", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 2 {
            // Add automation rules table (Phase 3 ready)
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS automation_rules (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    profile TEXT NOT NULL DEFAULT 'dev',
                    trigger_json TEXT NOT NULL,
                    condition_json TEXT,
                    action_json TEXT NOT NULL,
                    limits_json TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 2", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 3 {
            // Message persistence for multi-turn agentic sessions and context compaction.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS messages (
                    id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL,
                    seq INTEGER NOT NULL,
                    role TEXT NOT NULL,
                    content TEXT NOT NULL,
                    tool_calls_json TEXT NOT NULL DEFAULT '[]',
                    tool_call_id TEXT,
                    token_estimate INTEGER NOT NULL DEFAULT 0,
                    compacted INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id);
                CREATE INDEX IF NOT EXISTS idx_messages_session_seq ON messages(session_id, seq);",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 3", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 4 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS automation_state (
                    rule_name TEXT PRIMARY KEY,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    last_triggered_at TEXT,
                    consecutive_failures INTEGER NOT NULL DEFAULT 0,
                    daily_tokens_used INTEGER NOT NULL DEFAULT 0,
                    budget_day TEXT NOT NULL,
                    paused_reason TEXT,
                    total_runs INTEGER NOT NULL DEFAULT 0,
                    total_condition_skips INTEGER NOT NULL DEFAULT 0,
                    updated_at TEXT NOT NULL
                );",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 4", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 5 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS subagent_runs (
                    agent_id TEXT PRIMARY KEY,
                    run_id TEXT NOT NULL,
                    session_id TEXT NOT NULL,
                    task_name TEXT NOT NULL,
                    role TEXT NOT NULL,
                    status TEXT NOT NULL,
                    provider TEXT NOT NULL,
                    model TEXT NOT NULL,
                    isolation TEXT NOT NULL,
                    depth INTEGER NOT NULL DEFAULT 1,
                    worktree_id TEXT,
                    worktree_path TEXT,
                    worktree_preserved INTEGER NOT NULL DEFAULT 0,
                    tokens_used INTEGER NOT NULL DEFAULT 0,
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    summary TEXT NOT NULL DEFAULT '',
                    changed_files_json TEXT NOT NULL DEFAULT '[]',
                    failover_history_json TEXT NOT NULL DEFAULT '[]',
                    messages_checkpoint_json TEXT NOT NULL DEFAULT '[]',
                    failure_kind TEXT,
                    error TEXT,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_subagent_runs_session ON subagent_runs(session_id);
                CREATE INDEX IF NOT EXISTS idx_subagent_runs_status ON subagent_runs(status);
                CREATE TABLE IF NOT EXISTS subagent_mailbox (
                    id TEXT PRIMARY KEY,
                    run_id TEXT NOT NULL,
                    from_agent TEXT NOT NULL,
                    to_agent TEXT NOT NULL,
                    subject TEXT NOT NULL,
                    body TEXT NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_subagent_mailbox_run ON subagent_mailbox(run_id);
                CREATE TABLE IF NOT EXISTS agent_memory (
                    project_id TEXT NOT NULL,
                    role TEXT NOT NULL,
                    key TEXT NOT NULL,
                    note TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    PRIMARY KEY (project_id, role, key)
                );
                CREATE INDEX IF NOT EXISTS idx_agent_memory_proj_role ON agent_memory(project_id, role);",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 5", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 6 {
            let mut has_meta = false;
            {
                let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
                let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in cols.flatten() {
                    if c == "metadata_json" {
                        has_meta = true;
                        break;
                    }
                }
            }
            if !has_meta {
                conn.execute(
                    "ALTER TABLE messages ADD COLUMN metadata_json TEXT NOT NULL DEFAULT '{}'",
                    [],
                )?;
            }
            conn.execute("PRAGMA user_version = 6", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 7 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS session_runtime_state (
                    session_id TEXT PRIMARY KEY,
                    plan_json TEXT,
                    checklist_json TEXT,
                    ledger_json TEXT,
                    waves_json TEXT,
                    updated_at TEXT NOT NULL
                );",
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 7", [])
                .map_err(CoreError::Sqlite)?;
        }

        if version < 8 {
            let mut has_session_kind = false;
            {
                let mut stmt = conn
                    .prepare("PRAGMA table_info(sessions)")
                    .map_err(CoreError::Sqlite)?;
                let cols = stmt
                    .query_map([], |r| r.get::<_, String>(1))
                    .map_err(CoreError::Sqlite)?;
                for col in cols {
                    if col.map_err(CoreError::Sqlite)? == "session_kind" {
                        has_session_kind = true;
                        break;
                    }
                }
            }
            if !has_session_kind {
                conn.execute(
                    "ALTER TABLE sessions ADD COLUMN session_kind TEXT NOT NULL DEFAULT 'main_workspace'",
                    [],
                )
                .map_err(CoreError::Sqlite)?;
            }
            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_sessions_kind_created ON sessions(session_kind, created_at DESC)",
                [],
            )
            .map_err(CoreError::Sqlite)?;

            conn.execute("PRAGMA user_version = 8", [])
                .map_err(CoreError::Sqlite)?;
        }

        Ok(())
    }

    /// Create triggers to keep `capabilities_fts` in sync with `capabilities`.
    async fn ensure_fts5_sync_triggers(&self) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS capabilities_ai AFTER INSERT ON capabilities BEGIN
                INSERT INTO capabilities_fts(rowid, id, name, summary, tags, body_preview)
                VALUES (new.rowid, new.id, new.name, new.summary,
                        json_extract(new.tags_json, '$'),
                        substr(coalesce(new.input_schema_json, ''), 1, 500));
            END;
            CREATE TRIGGER IF NOT EXISTS capabilities_ad AFTER DELETE ON capabilities BEGIN
                INSERT INTO capabilities_fts(capabilities_fts, rowid, id, name, summary, tags, body_preview)
                VALUES ('delete', old.rowid, old.id, old.name, old.summary,
                        json_extract(old.tags_json, '$'),
                        substr(coalesce(old.input_schema_json, ''), 1, 500));
            END;
            CREATE TRIGGER IF NOT EXISTS capabilities_au AFTER UPDATE ON capabilities BEGIN
                INSERT INTO capabilities_fts(capabilities_fts, rowid, id, name, summary, tags, body_preview)
                VALUES ('delete', old.rowid, old.id, old.name, old.summary,
                        json_extract(old.tags_json, '$'),
                        substr(coalesce(old.input_schema_json, ''), 1, 500));
                INSERT INTO capabilities_fts(rowid, id, name, summary, tags, body_preview)
                VALUES (new.rowid, new.id, new.name, new.summary,
                        json_extract(new.tags_json, '$'),
                        substr(coalesce(new.input_schema_json, ''), 1, 500));
            END;"
        ).map_err(CoreError::Sqlite)?;
        Ok(())
    }

    /// Insert or replace a capability row (keeps FTS5 in sync via triggers).
    pub async fn upsert_capability(&self, cap: &CapabilityDescriptor) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO capabilities (id, name, kind, source, summary, tags_json, entrypoint_path,
                input_schema_json, required_env_json, content_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name, kind=excluded.kind, source=excluded.source,
                summary=excluded.summary, tags_json=excluded.tags_json,
                entrypoint_path=excluded.entrypoint_path, input_schema_json=excluded.input_schema_json,
                required_env_json=excluded.required_env_json, content_hash=excluded.content_hash,
                updated_at=excluded.updated_at",
            params![
                cap.id,
                cap.name,
                cap.kind.as_str(),
                cap.source.as_str(),
                cap.summary,
                serde_json::to_string(&cap.tags)?,
                cap.entrypoint_path,
                cap.input_schema.as_ref().map(serde_json::to_string).transpose()?,
                serde_json::to_string(&cap.required_env)?,
                cap.content_hash,
                now,
            ],
        ).map_err(CoreError::Sqlite)?;
        Ok(())
    }

    /// Delete a capability by id.
    pub async fn delete_capability(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        conn.execute("DELETE FROM capabilities WHERE id = ?1", [id])
            .map_err(CoreError::Sqlite)?;
        Ok(())
    }

    /// List capabilities with optional filters.
    pub async fn list_capabilities(
        &self,
        kind: Option<CapabilityKind>,
        source: Option<CapabilitySource>,
    ) -> Result<Vec<CapabilityDescriptor>> {
        let conn = self.conn.lock().await;
        let mut sql = "SELECT id, name, kind, source, summary, tags_json, entrypoint_path,
            input_schema_json, required_env_json, content_hash FROM capabilities WHERE 1=1"
            .to_string();
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        if let Some(k) = kind {
            sql.push_str(" AND kind = ?");
            args.push(Box::new(k.as_str().to_string()));
        }
        if let Some(s) = source {
            sql.push_str(" AND source = ?");
            args.push(Box::new(s.as_str().to_string()));
        }
        sql.push_str(" ORDER BY source ASC, name ASC");

        let mut stmt = conn.prepare(&sql).map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map(params_from_iter(args.iter().map(|b| b.as_ref())), |row| {
                let kind_str: String = row.get(2)?;
                let source_str: String = row.get(3)?;
                let tags_json: String = row.get(5)?;
                let input_schema_json: Option<String> = row.get(7)?;
                let required_env_json: String = row.get(8)?;

                let kind = CapabilityKind::parse(&kind_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        2,
                        format!("unknown capability kind: {kind_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;
                let source = CapabilitySource::parse(&source_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        3,
                        format!("unknown capability source: {source_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;

                Ok(CapabilityDescriptor {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind,
                    source,
                    summary: row.get(4)?,
                    tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                    entrypoint_path: row.get(6)?,
                    input_schema: input_schema_json
                        .map(|s| serde_json::from_str(&s))
                        .transpose()
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    required_env: serde_json::from_str(&required_env_json).unwrap_or_default(),
                    content_hash: row.get(9)?,
                })
            })
            .map_err(CoreError::Sqlite)?;

        let mut caps = Vec::new();
        for row in rows {
            caps.push(row.map_err(CoreError::Sqlite)?);
        }
        Ok(caps)
    }

    /// FTS5 search across capabilities using BM25-ranked OR matching so natural-language
    /// multi-word queries (e.g. "frontend UI design dark theme clean high contrast SaaS patterns")
    /// rank the best partial/multi-term matches first instead of requiring every word to match.
    pub async fn search_capabilities(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CapabilityDescriptor>> {
        // Extract clean alphanumeric tokens (splitting on whitespace and punctuation so
        // FTS5 special operators like `-`, `/`, `:`, `.` never break parsing).
        let mut tokens: Vec<String> = Vec::new();
        for raw in query.split(|c: char| !c.is_alphanumeric() && c != '_') {
            let trimmed = raw.trim();
            if trimmed.len() >= 2 && !tokens.iter().any(|t| t.eq_ignore_ascii_case(trimmed)) {
                tokens.push(trimmed.replace('"', "\"\""));
            }
        }
        if tokens.is_empty() {
            let mut all = self.list_capabilities(None, None).await?;
            all.truncate(limit);
            return Ok(all);
        }

        let fts_query = tokens
            .iter()
            .map(|w| format!("\"{w}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");

        let conn = self.conn.lock().await;

        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.name, c.kind, c.source, c.summary, c.tags_json, c.entrypoint_path,
                    c.input_schema_json, c.required_env_json, c.content_hash
             FROM capabilities c
             JOIN capabilities_fts f ON c.rowid = f.rowid
             WHERE capabilities_fts MATCH ?1
             ORDER BY rank
             LIMIT ?2",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map([fts_query.as_str(), limit.to_string().as_str()], |row| {
                let kind_str: String = row.get(2)?;
                let source_str: String = row.get(3)?;
                let tags_json: String = row.get(5)?;
                let input_schema_json: Option<String> = row.get(7)?;
                let required_env_json: String = row.get(8)?;

                let kind = CapabilityKind::parse(&kind_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        2,
                        format!("unknown capability kind: {kind_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;
                let source = CapabilitySource::parse(&source_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        3,
                        format!("unknown capability source: {source_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;

                Ok(CapabilityDescriptor {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind,
                    source,
                    summary: row.get(4)?,
                    tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                    entrypoint_path: row.get(6)?,
                    input_schema: input_schema_json
                        .map(|s| serde_json::from_str(&s))
                        .transpose()
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    required_env: serde_json::from_str(&required_env_json).unwrap_or_default(),
                    content_hash: row.get(9)?,
                })
            })
            .map_err(CoreError::Sqlite)?;

        let mut caps = Vec::new();
        for row in rows {
            caps.push(row.map_err(CoreError::Sqlite)?);
        }
        Ok(caps)
    }

    /// Get a single capability by id.
    pub async fn get_capability(&self, id: &str) -> Result<Option<CapabilityDescriptor>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, kind, source, summary, tags_json, entrypoint_path,
                    input_schema_json, required_env_json, content_hash
             FROM capabilities WHERE id = ?1",
            )
            .map_err(CoreError::Sqlite)?;
        let cap = stmt
            .query_row([id], |row| {
                let kind_str: String = row.get(2)?;
                let source_str: String = row.get(3)?;
                let tags_json: String = row.get(5)?;
                let input_schema_json: Option<String> = row.get(7)?;
                let required_env_json: String = row.get(8)?;

                let kind = CapabilityKind::parse(&kind_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        2,
                        format!("unknown capability kind: {kind_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;
                let source = CapabilitySource::parse(&source_str).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        3,
                        format!("unknown capability source: {source_str}"),
                        rusqlite::types::Type::Text,
                    )
                })?;

                Ok(CapabilityDescriptor {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind,
                    source,
                    summary: row.get(4)?,
                    tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                    entrypoint_path: row.get(6)?,
                    input_schema: input_schema_json
                        .map(|s| serde_json::from_str(&s))
                        .transpose()
                        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
                    required_env: serde_json::from_str(&required_env_json).unwrap_or_default(),
                    content_hash: row.get(9)?,
                })
            })
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(cap)
    }

    // =================== Sessions & Events ===================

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

    pub async fn append_event(&self, session_id: Option<Uuid>, event: &DaemonEvent) -> Result<u64> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        let payload = serde_json::to_string(event)?;
        let event_type = event.event_type().to_string();
        conn.execute(
            "INSERT INTO events (session_id, event_type, payload_json, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![session_id.map(|u| u.to_string()), event_type, payload, now,],
        )
        .map_err(CoreError::Sqlite)?;
        let seq: i64 = conn.last_insert_rowid();
        Ok(seq as u64)
    }

    pub async fn get_events(
        &self,
        session_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<EventEnvelope>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare(
                "SELECT seq, session_id, event_type, payload_json, created_at
             FROM events WHERE session_id = ?1 ORDER BY seq DESC LIMIT ?2 OFFSET ?3",
            )
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![session_id.to_string(), limit, offset], |row| {
                let payload: String = row.get(3)?;
                let event: DaemonEvent = serde_json::from_str(&payload)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                let timestamp_str: String = row.get(4)?;
                let timestamp = chrono::DateTime::parse_from_rfc3339(&timestamp_str)
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                Ok(EventEnvelope {
                    seq: row.get(0)?,
                    timestamp,
                    session_id: row
                        .get::<_, Option<String>>(1)?
                        .and_then(|s| Uuid::parse_str(&s).ok()),
                    event,
                })
            })
            .map_err(CoreError::Sqlite)?;

        let mut events = Vec::new();
        for row in rows {
            events.push(row.map_err(CoreError::Sqlite)?);
        }
        events.reverse(); // chronological
        Ok(events)
    }

    // =================== Blackboard ===================

    pub async fn blackboard_set(
        &self,
        session_id: Uuid,
        agent_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO blackboard (id, session_id, agent_id, key, value_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET value_json=excluded.value_json, updated_at=excluded.updated_at",
            params![id, session_id.to_string(), agent_id, key, value.to_string(), now],
        ).map_err(CoreError::Sqlite)?;
        Ok(())
    }

    pub async fn blackboard_get(
        &self,
        session_id: Uuid,
        key: &str,
    ) -> Result<Option<serde_json::Value>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT value_json FROM blackboard WHERE session_id = ?1 AND key = ?2 ORDER BY updated_at DESC LIMIT 1"
        ).map_err(CoreError::Sqlite)?;
        let value = stmt
            .query_row([session_id.to_string(), key.to_string()], |row| {
                let s: String = row.get(0)?;
                serde_json::from_str(&s)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
            })
            .optional()
            .map_err(CoreError::Sqlite)?;
        Ok(value)
    }

    // =================== Snapshots ===================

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

    /// Total count of capabilities (for health endpoint).
    pub async fn capability_count(&self) -> Result<fero_protocol::CapabilityCounts> {
        let conn = self.conn.lock().await;
        let mut stmt = conn
            .prepare("SELECT kind, COUNT(*) FROM capabilities GROUP BY kind")
            .map_err(CoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let kind: String = row.get(0)?;
                let count: usize = row.get(1)?;
                Ok((kind, count))
            })
            .map_err(CoreError::Sqlite)?;

        let mut counts = fero_protocol::CapabilityCounts::default();
        for row in rows {
            let (kind, count) = row.map_err(CoreError::Sqlite)?;
            match kind.as_str() {
                "skill" => counts.skills = count,
                "python_tool" => counts.python_tools = count,
                "mcp_tool" => counts.mcp_tools = count,
                "slash_command" => counts.slash_commands = count,
                "automation" => counts.automations = count,
                _ => {}
            }
        }
        counts.total = counts.skills
            + counts.python_tools
            + counts.mcp_tools
            + counts.slash_commands
            + counts.automations;
        Ok(counts)
    }

    /// Append a message to a session's message history.
    #[allow(clippy::too_many_arguments)]
    pub async fn append_message(
        &self,
        session_id: Uuid,
        id: &str,
        seq: i64,
        _agent_id: &str,
        role: &str,
        content: &str,
        tool_calls_json: &str,
        tool_call_id: Option<&str>,
        token_estimate: u64,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO messages (id, session_id, seq, role, content, tool_calls_json, tool_call_id, token_estimate, compacted, metadata_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '{}', ?10)",
            params![
                id,
                session_id.to_string(),
                seq,
                role,
                content,
                tool_calls_json,
                tool_call_id,
                token_estimate,
                0,
                now,
            ],
        )?;
        Ok(())
    }

    /// Append a message with structured JSON metadata (model, provider, duration_ms, token usage).
    #[allow(clippy::too_many_arguments)]
    pub async fn append_message_with_metadata(
        &self,
        session_id: Uuid,
        id: &str,
        seq: i64,
        _agent_id: &str,
        role: &str,
        content: &str,
        tool_calls_json: &str,
        tool_call_id: Option<&str>,
        token_estimate: u64,
        metadata_json: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO messages (id, session_id, seq, role, content, tool_calls_json, tool_call_id, token_estimate, compacted, metadata_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                session_id.to_string(),
                seq,
                role,
                content,
                tool_calls_json,
                tool_call_id,
                token_estimate,
                0,
                metadata_json,
                now,
            ],
        )?;
        Ok(())
    }

    /// List snapshots for a session, newest first.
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

    /// Get uncompacted (active) messages for a session, ordered by sequence.
    pub async fn get_active_messages(&self, session_id: Uuid) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, seq, role, content, tool_calls_json, tool_call_id, token_estimate, compacted, created_at
             FROM messages WHERE session_id = ?1 AND compacted = 0 ORDER BY seq ASC"
        )?;
        let rows = stmt.query_map([session_id.to_string()], |row| {
            Ok(serde_json::json!({
                "id": row.get::<_, String>(0)?,
                "seq": row.get::<_, i64>(1)?,
                "role": row.get::<_, String>(2)?,
                "content": row.get::<_, String>(3)?,
                "tool_calls": serde_json::from_str::<Value>(&row.get::<_, String>(4)?).unwrap_or_default(),
                "tool_call_id": row.get::<_, Option<String>>(5)?,
                "token_estimate": row.get::<_, i64>(6)?,
                "compacted": row.get::<_, i64>(7)?,
                "created_at": row.get::<_, String>(8)?,
            }))
        })?;
        let mut messages = Vec::new();
        for row in rows {
            messages.push(row?);
        }
        Ok(messages)
    }

    /// Get messages for a session, ordered by sequence.
    pub async fn get_messages(
        &self,
        session_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().await;
        let mut stmt = conn.prepare(
            "SELECT id, seq, role, content, tool_calls_json, tool_call_id, token_estimate, compacted, metadata_json, created_at
             FROM messages WHERE session_id = ?1 ORDER BY seq ASC LIMIT ?2 OFFSET ?3"
        )?;
        let rows = stmt.query_map(
            params![session_id.to_string(), limit, offset],
            |row| {
                let meta_str: String = row.get::<_, String>(8).unwrap_or_else(|_| "{}".into());
                Ok(serde_json::json!({
                    "id": row.get::<_, String>(0)?,
                    "seq": row.get::<_, i64>(1)?,
                    "role": row.get::<_, String>(2)?,
                    "content": row.get::<_, String>(3)?,
                    "tool_calls": serde_json::from_str::<Value>(&row.get::<_, String>(4)?).unwrap_or_default(),
                    "tool_call_id": row.get::<_, Option<String>>(5)?,
                    "token_estimate": row.get::<_, i64>(6)?,
                    "compacted": row.get::<_, i64>(7)?,
                    "metadata": serde_json::from_str::<Value>(&meta_str).unwrap_or_else(|_| serde_json::json!({})),
                    "created_at": row.get::<_, String>(9)?,
                }))
            },
        )?;
        let mut messages = Vec::new();
        for row in rows {
            messages.push(row?);
        }
        Ok(messages)
    }

    // =================== Automation State (Phase 3B) ===================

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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionRuntimeStateRow {
    pub session_id: String,
    pub plan_json: Option<String>,
    pub checklist_json: Option<String>,
    pub ledger_json: Option<String>,
    pub waves_json: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SubagentRunRow {
    pub agent_id: String,
    pub run_id: String,
    pub session_id: String,
    pub task_name: String,
    pub role: String,
    pub status: String,
    pub provider: String,
    pub model: String,
    pub isolation: String,
    pub depth: u32,
    pub worktree_id: Option<String>,
    pub worktree_path: Option<String>,
    pub worktree_preserved: bool,
    pub tokens_used: u64,
    pub duration_ms: u64,
    pub summary: String,
    pub changed_files_json: String,
    pub failover_history_json: String,
    pub messages_checkpoint_json: String,
    pub failure_kind: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AgentMemoryRow {
    pub project_id: String,
    pub role: String,
    pub key: String,
    pub note: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutomationStateRow {
    pub rule_name: String,
    pub enabled: bool,
    pub last_triggered_at: Option<String>,
    pub consecutive_failures: u32,
    pub daily_tokens_used: u64,
    pub budget_day: String,
    pub paused_reason: Option<String>,
    pub total_runs: u64,
    pub total_condition_skips: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn session_runtime_state_survives_restart_and_partial_upsert() -> anyhow::Result<()> {
        let dir = TempDir::new()?;
        let db_path = dir.path().join("fero_runtime_state.db");
        let session_id = Uuid::new_v4();

        let initial_row = SessionRuntimeStateRow {
            session_id: session_id.to_string(),
            plan_json: Some(r#"{"steps":["analyze","implement"]}"#.to_string()),
            checklist_json: Some(r#"[{"id":1,"done":false}]"#.to_string()),
            ledger_json: Some(r#"{"tokens":1200}"#.to_string()),
            waves_json: Some(r#"[{"wave":1,"status":"running"}]"#.to_string()),
            updated_at: "2026-12-25T20:00:00Z".to_string(),
        };

        {
            let store = SqliteStore::open(&db_path).await?;
            store.upsert_session_runtime_state(&initial_row).await?;
        }

        // Reopen on the same file to simulate daemon crash/restart.
        let reopened = SqliteStore::open(&db_path).await?;
        let restored = reopened
            .get_session_runtime_state(session_id)
            .await?
            .expect("expected persisted session_runtime_state row after restart");
        assert_eq!(restored, initial_row);

        // Partial upsert updating only checklist_json must preserve plan_json, ledger_json, waves_json.
        let partial_update = SessionRuntimeStateRow {
            session_id: session_id.to_string(),
            plan_json: None,
            checklist_json: Some(r#"[{"id":1,"done":true}]"#.to_string()),
            ledger_json: None,
            waves_json: None,
            updated_at: "2026-12-25T20:05:00Z".to_string(),
        };
        reopened
            .upsert_session_runtime_state(&partial_update)
            .await?;

        let after_partial = reopened
            .get_session_runtime_state(session_id)
            .await?
            .expect("expected session_runtime_state row after partial upsert");
        assert_eq!(after_partial.plan_json, initial_row.plan_json);
        assert_eq!(after_partial.checklist_json, partial_update.checklist_json);
        assert_eq!(after_partial.ledger_json, initial_row.ledger_json);
        assert_eq!(after_partial.waves_json, initial_row.waves_json);
        assert_eq!(after_partial.updated_at, partial_update.updated_at);

        // Delete removes the persisted state cleanly.
        reopened.delete_session_runtime_state(session_id).await?;
        assert!(reopened
            .get_session_runtime_state(session_id)
            .await?
            .is_none());

        Ok(())
    }
}
