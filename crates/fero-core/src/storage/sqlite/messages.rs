//! Capabilities, events, blackboard, and message persistence.

use fero_protocol::{
    CapabilityDescriptor, CapabilityKind, CapabilitySource, DaemonEvent, EventEnvelope,
};
use rusqlite::{params, params_from_iter, OptionalExtension};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{CoreError, Result};

use super::SqliteStore;

impl SqliteStore {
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
}
