//! Bounded peer-to-peer subagent mailbox (64 messages/agent, 4 KB/message)
//! with broadcast & targeted delivery, live `DaemonEvent::SubagentMailboxMessage`,
//! and SQLite persistence.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, RwLock};

use chrono::Utc;
use fero_protocol::DaemonEvent;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::bus::EventBus;
use crate::storage::SqliteStore;

const MAX_MESSAGES_PER_AGENT: usize = 64;
const MAX_BODY_BYTES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailboxMessage {
    pub id: String,
    pub run_id: String,
    pub from_agent: String,
    pub to_agent: String,
    pub subject: String,
    pub body: String,
    pub created_at: String,
}

/// Thread-safe bounded mailbox shared across all subagents in a swarm run.
#[derive(Clone, Default)]
pub struct SwarmMailbox {
    /// `agent_id -> unread queue`
    queues: Arc<RwLock<HashMap<String, VecDeque<MailboxMessage>>>>,
    /// Full run-wide audit log for `swarm.runs.inspect`.
    history: Arc<RwLock<Vec<MailboxMessage>>>,
    /// Registered participants `(agent_id, role)` for broadcast & role addressing.
    participants: Arc<RwLock<Vec<(String, String)>>>,
}

/// Parameters for sending a bounded peer-to-peer mailbox message.
pub struct MailboxSendRequest<'a> {
    pub session_id: Uuid,
    pub run_id: &'a str,
    pub from_agent: &'a str,
    pub to_agent: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
    pub storage: Option<&'a SqliteStore>,
    pub bus: Option<&'a EventBus>,
}

impl SwarmMailbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_participant(&self, agent_id: &str, role: &str) {
        if let Ok(mut g) = self.participants.write() {
            if !g.iter().any(|(a, _)| a == agent_id) {
                g.push((agent_id.to_string(), role.to_string()));
            }
        }
        if let Ok(mut q) = self.queues.write() {
            q.entry(agent_id.to_string()).or_default();
        }
    }

    /// Send a bounded message to a specific `agent_id`, a `role`, or `"broadcast"`.
    pub async fn send(&self, req: MailboxSendRequest<'_>) -> MailboxMessage {
        let MailboxSendRequest {
            session_id,
            run_id,
            from_agent,
            to_agent,
            subject,
            body,
            storage,
            bus,
        } = req;
        let mut clipped_body = body.to_string();
        if clipped_body.len() > MAX_BODY_BYTES {
            let mut end = MAX_BODY_BYTES;
            while end > 0 && !clipped_body.is_char_boundary(end) {
                end -= 1;
            }
            clipped_body.truncate(end);
            clipped_body.push_str("…[truncated]");
        }
        let msg = MailboxMessage {
            id: Uuid::new_v4().to_string(),
            run_id: run_id.to_string(),
            from_agent: from_agent.to_string(),
            to_agent: to_agent.to_string(),
            subject: subject.chars().take(160).collect(),
            body: clipped_body,
            created_at: Utc::now().to_rfc3339(),
        };

        let targets: Vec<String> = {
            let parts = self
                .participants
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            if to_agent.eq_ignore_ascii_case("broadcast") || to_agent == "*" {
                parts
                    .into_iter()
                    .map(|(a, _)| a)
                    .filter(|a| a != from_agent)
                    .collect()
            } else {
                let matched: Vec<String> = parts
                    .into_iter()
                    .filter(|(a, r)| {
                        a.eq_ignore_ascii_case(to_agent) || r.eq_ignore_ascii_case(to_agent)
                    })
                    .map(|(a, _)| a)
                    .collect();
                if matched.is_empty() {
                    vec![to_agent.to_string()]
                } else {
                    matched
                }
            }
        };

        if let Ok(mut q) = self.queues.write() {
            for target in targets {
                let inbox = q.entry(target).or_default();
                if inbox.len() >= MAX_MESSAGES_PER_AGENT {
                    inbox.pop_front();
                }
                inbox.push_back(msg.clone());
            }
        }
        if let Ok(mut h) = self.history.write() {
            if h.len() >= 512 {
                h.remove(0);
            }
            h.push(msg.clone());
        }

        if let Some(st) = storage {
            let _ = st.insert_subagent_mailbox(&msg).await;
        }
        if let Some(b) = bus {
            let _ = b
                .emit(
                    Some(session_id),
                    DaemonEvent::SubagentMailboxMessage {
                        run_id: msg.run_id.clone(),
                        from_agent: msg.from_agent.clone(),
                        to_agent: msg.to_agent.clone(),
                        subject: msg.subject.clone(),
                        body: msg.body.clone(),
                    },
                )
                .await;
        }
        msg
    }

    /// Drain unread messages for `agent_id` (used both by `read_agent_messages` and automatic pre-turn injection).
    pub fn drain_unread(&self, agent_id: &str) -> Vec<MailboxMessage> {
        if let Ok(mut q) = self.queues.write() {
            if let Some(inbox) = q.get_mut(agent_id) {
                return inbox.drain(..).collect();
            }
        }
        Vec::new()
    }

    /// Inspect all messages sent in this mailbox (for `swarm.runs.inspect`).
    pub fn history_for_agent(&self, agent_id: &str) -> Vec<MailboxMessage> {
        self.history
            .read()
            .map(|h| {
                h.iter()
                    .filter(|m| {
                        m.from_agent == agent_id
                            || m.to_agent == agent_id
                            || m.to_agent.eq_ignore_ascii_case("broadcast")
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}
