//! SQLite schema migrations and FTS5 capability index triggers.

use super::SqliteStore;
use crate::error::{CoreError, Result};

impl SqliteStore {
    pub(super) async fn migrate(&self) -> Result<()> {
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
    pub(super) async fn ensure_fts5_sync_triggers(&self) -> Result<()> {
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
}
