//! SQLite storage layer: connection manager, migrations, FTS5 capability index.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use rusqlite::{Connection, OpenFlags};
use tokio::sync::Mutex;

use crate::error::{CoreError, Result};

mod messages;
mod migrations;
mod sessions;
mod telemetry;

#[cfg(test)]
mod tests;

/// Thread-safe SQLite connection manager with WAL + FTS5.
#[derive(Clone)]
pub struct SqliteStore {
    /// Single writer connection wrapped in a mutex for serialization.
    /// Read-only operations can use separate read connections if needed.
    pub(super) conn: Arc<Mutex<Connection>>,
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
