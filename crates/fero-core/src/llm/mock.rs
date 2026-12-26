//! Deterministic offline mock LLM provider for CI, tests, and `--mock` sessions.

use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::Stream;
use tokio::sync::Mutex;

use super::types::{LlmChunk, LlmProvider, LlmRequest};
use crate::error::Result;

type ScriptQueue = Arc<Mutex<Vec<(String, Vec<LlmChunk>)>>>;

/// Deterministic mock provider for offline testing and CI.
#[derive(Clone)]
pub struct MockLlmProvider {
    pub responses: Arc<Mutex<Vec<Vec<LlmChunk>>>>,
    scripts: ScriptQueue,
}

impl Default for MockLlmProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl MockLlmProvider {
    pub fn new() -> Self {
        Self {
            responses: Arc::new(Mutex::new(Vec::new())),
            scripts: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Queue a scripted sequence of chunks for the next call.
    pub async fn enqueue_response(&self, chunks: Vec<LlmChunk>) {
        self.responses.lock().await.push(chunks);
    }

    /// Alias for `enqueue_response` used by multi-turn state machine tests.
    pub async fn push_turn(&self, chunks: Vec<LlmChunk>) {
        self.enqueue_response(chunks).await;
    }

    /// Register a one-shot scripted response triggered when the latest user message contains `needle`.
    pub async fn add_script(&self, needle: impl Into<String>, chunks: Vec<LlmChunk>) {
        self.scripts.lock().await.push((needle.into(), chunks));
    }
}

#[async_trait]
impl LlmProvider for MockLlmProvider {
    fn name(&self) -> &str {
        "mock"
    }

    async fn complete_stream(
        &self,
        request: LlmRequest,
    ) -> Result<Pin<Box<dyn Stream<Item = Result<LlmChunk>> + Send>>> {
        let last_user = request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .and_then(|m| m.content.as_deref())
            .unwrap_or("hello");

        // 1. Check keyword-matched one-shot scripts first (for parallel swarm tests)
        {
            let mut scripts = self.scripts.lock().await;
            if let Some(pos) = scripts
                .iter()
                .position(|(needle, _)| last_user.contains(needle.as_str()))
            {
                let (_, chunks) = scripts.remove(pos);
                return Ok(Box::pin(futures_util::stream::iter(
                    chunks.into_iter().map(Ok),
                )));
            }
        }

        // 2. Otherwise pop FIFO queued turn or synthesize a deterministic echo
        let mut queue = self.responses.lock().await;
        let chunks = if !queue.is_empty() {
            queue.remove(0)
        } else {
            vec![
                LlmChunk::TextDelta {
                    text: format!("Mock response to: {}", last_user),
                },
                LlmChunk::Usage {
                    prompt_tokens: 12,
                    completion_tokens: 8,
                    total_tokens: 20,
                },
                LlmChunk::Done {
                    finish_reason: "stop".into(),
                },
            ]
        };

        let stream = futures_util::stream::iter(chunks.into_iter().map(Ok));
        Ok(Box::pin(stream))
    }
}
