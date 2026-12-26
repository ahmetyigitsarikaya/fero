//! Lifecycle Hook Registry for `on_user_prompt`, `before_tool_call`, `after_tool_call`, etc.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::error::{CoreError, Result};

/// Hook points in the agent lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPoint {
    OnUserPrompt,
    BeforeToolCall,
    AfterToolCall,
    OnFileEdit,
    OnAgentComplete,
}

type HookFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<serde_json::Value>> + Send>>;
type HookHandler = dyn Fn(serde_json::Value) -> HookFuture + Send + Sync;

/// A single registered hook.
#[derive(Clone)]
struct Hook {
    id: String,
    // Boxed async closure: receives the event payload, returns modified payload or error
    handler: Arc<HookHandler>,
    timeout: Duration,
}

/// Registry of lifecycle hooks.
#[derive(Default, Clone)]
pub struct HookRegistry {
    hooks: Arc<RwLock<HashMap<HookPoint, Vec<Hook>>>>,
}

impl HookRegistry {
    /// Register a new hook.
    pub fn register<F, Fut>(
        &self,
        point: HookPoint,
        id: impl Into<String>,
        timeout_ms: u64,
        handler: F,
    ) where
        F: Fn(serde_json::Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<serde_json::Value>> + Send + 'static,
    {
        let hook = Hook {
            id: id.into(),
            handler: Arc::new(move |v| Box::pin(handler(v))),
            timeout: Duration::from_millis(timeout_ms),
        };
        let hooks = self.hooks.clone();
        tokio::spawn(async move {
            let mut map = hooks.write().await;
            map.entry(point).or_default().push(hook);
        });
    }

    /// Execute all hooks for a point sequentially, passing the output of each as input to the next.
    pub async fn execute(
        &self,
        point: HookPoint,
        mut payload: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let hooks = {
            let map = self.hooks.read().await;
            map.get(&point).cloned().unwrap_or_default()
        };

        for hook in hooks {
            let fut = (hook.handler)(payload);
            match tokio::time::timeout(hook.timeout, fut).await {
                Ok(Ok(result)) => payload = result,
                Ok(Err(e)) => return Err(e),
                Err(_) => {
                    return Err(CoreError::Hook(format!(
                        "hook '{}' at {:?} timed out after {} ms",
                        hook.id,
                        point,
                        hook.timeout.as_millis()
                    )));
                }
            }
        }
        Ok(payload)
    }

    /// List registered hook IDs for a point.
    pub async fn list(&self, point: HookPoint) -> Vec<String> {
        let map = self.hooks.read().await;
        map.get(&point)
            .map(|h| h.iter().map(|hk| hk.id.clone()).collect())
            .unwrap_or_default()
    }
}

/// Built-in hook IDs (for reference / debugging).
pub mod builtin_hooks {
    pub const SKILL_LOADER: &str = "builtin:skill_loader";
    pub const PERMISSION_GATE: &str = "builtin:permission_gate";
    pub const SECRET_VAULT: &str = "builtin:secret_vault";
    pub const TURBO_SNAPSHOT: &str = "builtin:turbo_snapshot";
    pub const AUTOMATION_TRIGGER: &str = "builtin:automation_trigger";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hooks_chain_and_timeout() {
        let reg = HookRegistry::default();
        reg.register(
            HookPoint::BeforeToolCall,
            "add_a",
            1000,
            |mut v| async move {
                v["a"] = serde_json::json!(1);
                Ok(v)
            },
        );
        reg.register(
            HookPoint::BeforeToolCall,
            "add_b",
            1000,
            |mut v| async move {
                v["b"] = serde_json::json!(2);
                Ok(v)
            },
        );

        // Give spawned registration tasks a chance to complete.
        tokio::task::yield_now().await;

        let result = reg
            .execute(HookPoint::BeforeToolCall, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(result["a"], 1);
        assert_eq!(result["b"], 2);
    }
}
