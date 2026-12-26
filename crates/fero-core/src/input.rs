//! Concurrency-safe Human-in-the-Loop pending request registry.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use fero_protocol::{InputRequest, InputResponse};
use tokio::sync::{oneshot, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{CoreError, Result};

/// One active human-input request.
pub struct PendingInput {
    pub request: InputRequest,
    responder: oneshot::Sender<InputResponse>,
    cancellation: CancellationToken,
    expires_at: DateTime<Utc>,
}

impl PendingInput {
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }

    fn respond(self, response: InputResponse) -> Result<()> {
        self.responder
            .send(response)
            .map_err(|_| CoreError::InputAlreadyResolved(self.request.request_id))
    }
}

/// Thread-safe registry shared by all concurrent agents and transport handlers.
#[derive(Clone, Default)]
pub struct PendingInputRegistry {
    entries: Arc<RwLock<HashMap<Uuid, PendingInput>>>,
}

impl PendingInputRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a request and return its cancellation token plus the answer receiver.
    pub async fn register(
        &self,
        request: InputRequest,
        timeout_seconds: u64,
    ) -> (CancellationToken, oneshot::Receiver<InputResponse>) {
        let (tx, rx) = oneshot::channel();
        let cancellation = CancellationToken::new();
        let expires_at =
            Utc::now() + chrono::Duration::seconds(i64::try_from(timeout_seconds).unwrap_or(1800));

        let entry = PendingInput {
            request: request.clone(),
            responder: tx,
            cancellation: cancellation.clone(),
            expires_at,
        };

        self.entries.write().await.insert(request.request_id, entry);
        (cancellation, rx)
    }

    /// Resolve a request exactly once.
    pub async fn resolve(&self, response: InputResponse) -> Result<InputRequest> {
        let entry = self
            .entries
            .write()
            .await
            .remove(&response.request_id)
            .ok_or(CoreError::InputRequestNotFound(response.request_id))?;

        let request = entry.request.clone();
        entry.respond(response)?;
        Ok(request)
    }

    /// List unresolved requests.
    pub async fn list_pending(&self) -> Vec<InputRequest> {
        let entries = self.entries.read().await;
        let mut requests: Vec<InputRequest> = entries
            .values()
            .map(|entry| entry.request.clone())
            .collect();
        requests.sort_by_key(|request| request.created_at);
        requests
    }

    /// Cancel a request and remove it from the registry.
    pub async fn cancel(&self, request_id: Uuid) -> Result<InputRequest> {
        let entry = self
            .entries
            .write()
            .await
            .remove(&request_id)
            .ok_or(CoreError::InputRequestNotFound(request_id))?;
        entry.cancellation.cancel();
        Ok(entry.request)
    }

    /// Remove expired requests and cancel their waiters.
    pub async fn prune_expired(&self) -> Vec<InputRequest> {
        let now = Utc::now();
        let mut entries = self.entries.write().await;
        let expired_ids: Vec<Uuid> = entries
            .iter()
            .filter_map(|(id, entry)| (entry.expires_at < now).then_some(*id))
            .collect();

        let mut expired = Vec::new();
        for id in expired_ids {
            if let Some(entry) = entries.remove(&id) {
                entry.cancellation.cancel();
                expired.push(entry.request);
            }
        }
        expired
    }

    pub async fn contains(&self, request_id: Uuid) -> bool {
        self.entries.read().await.contains_key(&request_id)
    }

    pub async fn len(&self) -> usize {
        self.entries.read().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.entries.read().await.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::InputKind;

    #[tokio::test]
    async fn registers_resolves_and_rejects_double_submit() {
        let registry = PendingInputRegistry::new();
        let request = InputRequest::new(
            Uuid::new_v4(),
            "agent-a",
            InputKind::ClarificationQuestion {
                prompt: "Which path?".into(),
                options: vec!["A".into(), "B".into()],
                allow_freeform: true,
            },
        );

        let (_cancel, mut receiver) = registry.register(request.clone(), 30).await;
        assert_eq!(registry.len().await, 1);

        let answer = InputResponse::answer(request.request_id, "A");
        let resolved = registry.resolve(answer.clone()).await.unwrap();
        assert_eq!(resolved.request_id, request.request_id);
        assert_eq!(receiver.try_recv().unwrap().answer.as_deref(), Some("A"));

        assert!(matches!(
            registry.resolve(answer).await,
            Err(CoreError::InputRequestNotFound(_))
        ));
        assert_eq!(registry.len().await, 0);
    }

    #[tokio::test]
    async fn supports_two_parallel_pending_requests() {
        let registry = PendingInputRegistry::new();

        let a = InputRequest::new(
            Uuid::new_v4(),
            "agent-a",
            InputKind::ClarificationQuestion {
                prompt: "A?".into(),
                options: vec![],
                allow_freeform: true,
            },
        );
        let b = InputRequest::new(
            Uuid::new_v4(),
            "agent-b",
            InputKind::ClarificationQuestion {
                prompt: "B?".into(),
                options: vec![],
                allow_freeform: true,
            },
        );

        let (_ca, _ra) = registry.register(a.clone(), 30).await;
        let (_cb, _rb) = registry.register(b.clone(), 30).await;

        assert_eq!(registry.len().await, 2);
        let pending = registry.list_pending().await;
        assert_eq!(pending.len(), 2);

        registry
            .resolve(InputResponse::answer(b.request_id, "B answer"))
            .await
            .unwrap();
        registry
            .resolve(InputResponse::answer(a.request_id, "A answer"))
            .await
            .unwrap();
        assert!(registry.is_empty().await);
    }

    #[tokio::test]
    async fn cancellation_removes_request() {
        let registry = PendingInputRegistry::new();
        let request = InputRequest::new(
            Uuid::new_v4(),
            "agent-cancel",
            InputKind::ClarificationQuestion {
                prompt: "Cancel me".into(),
                options: vec![],
                allow_freeform: true,
            },
        );
        let (cancel, _receiver) = registry.register(request.clone(), 30).await;

        let cancelled = registry.cancel(request.request_id).await.unwrap();
        assert_eq!(cancelled.request_id, request.request_id);
        assert!(cancel.is_cancelled());
        assert_eq!(registry.len().await, 0);
    }
}
