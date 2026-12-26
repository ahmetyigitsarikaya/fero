//! Event Bus (broadcast) and Blackboard (shared KV) for inter-agent coordination.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use fero_protocol::{DaemonEvent, EventEnvelope};
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

use crate::error::Result;
use crate::storage::SqliteStore;

/// Maximum capacity of the broadcast channel.
const EVENT_BUS_CAPACITY: usize = 4096;

/// EventBus wraps a tokio broadcast channel + atomic sequence counter + SQLite persistence hook.
#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<EventEnvelope>,
    seq: Arc<tokio::sync::Mutex<u64>>,
    storage: Arc<SqliteStore>,
}

impl EventBus {
    pub fn new(storage: Arc<SqliteStore>) -> Self {
        let (tx, _rx) = broadcast::channel(EVENT_BUS_CAPACITY);
        Self {
            tx,
            seq: Arc::new(tokio::sync::Mutex::new(0)),
            storage,
        }
    }

    /// Create an EventBus without persistence (used in tests).
    pub fn memory_only() -> Self {
        let (tx, _rx) = broadcast::channel(EVENT_BUS_CAPACITY);
        // Memory-only mode cannot async-open SQLite in this sync constructor.
        let storage = Arc::new(SqliteStore::open_memory_sync());
        Self {
            tx,
            seq: Arc::new(tokio::sync::Mutex::new(0)),
            storage,
        }
    }

    /// Subscribe to the event stream.
    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.tx.subscribe()
    }

    /// Emit an event: assign sequence, persist to SQLite, broadcast.
    pub async fn emit(&self, session_id: Option<Uuid>, event: DaemonEvent) -> Result<u64> {
        let mut seq_guard = self.seq.lock().await;
        let seq = *seq_guard;
        *seq_guard += 1;
        drop(seq_guard);

        let envelope = EventEnvelope {
            seq,
            timestamp: Utc::now(),
            session_id,
            event,
        };

        // Persist to SQLite
        self.storage
            .append_event(session_id, &envelope.event)
            .await?;

        // Broadcast (ignore "no receivers" error)
        let _ = self.tx.send(envelope);

        Ok(seq)
    }

    /// Broadcast a high-frequency live event (e.g., `ToolCallArgsDelta`) without persisting to SQLite.
    pub async fn broadcast_live(&self, session_id: Option<Uuid>, event: DaemonEvent) -> u64 {
        let mut seq_guard = self.seq.lock().await;
        let seq = *seq_guard;
        *seq_guard += 1;
        drop(seq_guard);

        let envelope = EventEnvelope {
            seq,
            timestamp: Utc::now(),
            session_id,
            event,
        };
        let _ = self.tx.send(envelope);
        seq
    }

    /// Emit a pre-built envelope (used for replay).
    pub async fn emit_envelope(&self, envelope: EventEnvelope) -> Result<()> {
        self.storage
            .append_event(envelope.session_id, &envelope.event)
            .await?;
        let _ = self.tx.send(envelope);
        Ok(())
    }
}

/// Blackboard: thread-safe shared key/value store mirrored to SQLite.
/// Allows concurrent agents to publish and subscribe to structured findings.
#[derive(Clone)]
pub struct Blackboard {
    storage: Arc<SqliteStore>,
    // Local cache for hot reads (optional optimization)
    cache: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

impl Blackboard {
    pub fn new(storage: Arc<SqliteStore>) -> Self {
        Self {
            storage,
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Set a value for a (session, key) pair. Notifies via EventBus externally.
    pub async fn set(
        &self,
        session_id: Uuid,
        agent_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        self.storage
            .blackboard_set(session_id, agent_id, key, value)
            .await?;
        // Update local cache
        let cache_key = format!("{}:{}", session_id, key);
        self.cache.write().await.insert(cache_key, value.clone());
        Ok(())
    }

    /// Get a value for a (session, key) pair.
    pub async fn get(&self, session_id: Uuid, key: &str) -> Result<Option<serde_json::Value>> {
        // Try cache first
        let cache_key = format!("{}:{}", session_id, key);
        if let Some(v) = self.cache.read().await.get(&cache_key) {
            return Ok(Some(v.clone()));
        }
        let value = self.storage.blackboard_get(session_id, key).await?;
        if let Some(ref v) = value {
            self.cache.write().await.insert(cache_key, v.clone());
        }
        Ok(value)
    }

    /// Get all keys for a session.
    pub async fn keys(&self, session_id: Uuid) -> Result<Vec<String>> {
        let conn = self.storage.conn().await;
        let mut stmt =
            conn.prepare("SELECT DISTINCT key FROM blackboard WHERE session_id = ?1 ORDER BY key")?;
        let rows = stmt.query_map([session_id.to_string()], |row| row.get(0))?;
        let mut keys = Vec::new();
        for row in rows {
            keys.push(row?);
        }
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::DaemonEvent;
    use tempfile::TempDir;

    #[tokio::test]
    async fn eventbus_broadcast_and_persist() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let bus = EventBus::new(storage.clone());

        let mut rx = bus.subscribe();
        bus.emit(
            None,
            DaemonEvent::LogEntry {
                level: "info".into(),
                message: "hello".into(),
            },
        )
        .await
        .unwrap();

        let env = rx.recv().await.unwrap();
        assert_eq!(env.event.event_type(), "log_entry");
        assert_eq!(env.seq, 0);

        // Verify persistence with a real session id (events should be session-specific).
        let session = Uuid::new_v4();
        bus.emit(
            Some(session),
            DaemonEvent::LogEntry {
                level: "info".into(),
                message: "persisted".into(),
            },
        )
        .await
        .unwrap();
        let events = storage.get_events(session, 10, 0).await.unwrap();
        assert_eq!(events.len(), 1);
    }

    #[tokio::test]
    async fn blackboard_set_get() {
        let tmp = TempDir::new().unwrap();
        let storage = Arc::new(SqliteStore::open(tmp.path().join("test.db")).await.unwrap());
        let bb = Blackboard::new(storage);

        let session = Uuid::new_v4();
        bb.set(
            session,
            "agent1",
            "finding",
            &serde_json::json!({"bug": "fixed"}),
        )
        .await
        .unwrap();

        let val = bb.get(session, "finding").await.unwrap();
        assert_eq!(val, Some(serde_json::json!({"bug": "fixed"})));
    }
}
