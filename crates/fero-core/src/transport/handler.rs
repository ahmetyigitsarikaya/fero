//! JSON-RPC method dispatcher.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use fero_protocol::{JsonRpcRequest, JsonRpcResponse, RpcError};
use serde_json::Value;

use crate::error::Result;

/// Type-erased async handler function.
type HandlerFn = Arc<
    dyn Fn(Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value>> + Send>>
        + Send
        + Sync,
>;

/// JSON-RPC method dispatcher.
#[derive(Default)]
pub struct JsonRpcDispatcher {
    handlers: Arc<RwLock<HashMap<String, HandlerFn>>>,
}

impl JsonRpcDispatcher {
    pub fn new() -> Self {
        Self {
            handlers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Register a handler for a method name synchronously (race-free before binding transports).
    pub fn register<F, Fut>(&self, method: &str, handler: F)
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<Value>> + Send + 'static,
    {
        let h: HandlerFn = Arc::new(move |params| Box::pin(handler(params)));
        if let Ok(mut guard) = self.handlers.write() {
            guard.insert(method.to_string(), h);
        }
    }

    /// Dispatch a JSON-RPC request and return a response.
    pub async fn dispatch(&self, request: JsonRpcRequest) -> JsonRpcResponse {
        // Validate JSON-RPC version
        if request.jsonrpc != "2.0" {
            return JsonRpcResponse::error(
                request.id,
                RpcError::invalid_request("jsonrpc must be \"2.0\""),
            );
        }

        // Look up handler (sync read lock dropped immediately before `.await`)
        let handler = self
            .handlers
            .read()
            .ok()
            .and_then(|guard| guard.get(&request.method).cloned());

        let Some(handler) = handler else {
            return JsonRpcResponse::error(request.id, RpcError::method_not_found(&request.method));
        };

        // Execute handler
        let result = handler(request.params).await;

        match result {
            Ok(value) => JsonRpcResponse::ok(request.id, value),
            Err(e) => JsonRpcResponse::error(request.id, e.to_rpc_error()),
        }
    }

    /// Dispatch a batch of requests (not used in Phase 1, but here for completeness).
    pub async fn dispatch_batch(&self, requests: Vec<JsonRpcRequest>) -> Vec<JsonRpcResponse> {
        let mut responses = Vec::new();
        for req in requests {
            responses.push(self.dispatch(req).await);
        }
        responses
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::JsonRpcRequest;
    use serde_json::json;

    #[tokio::test]
    async fn dispatches_registered_method() {
        let dispatcher = JsonRpcDispatcher::new();
        dispatcher.register("test.add", |params| async move {
            let a = params.get("a").and_then(|v| v.as_i64()).unwrap_or(0);
            let b = params.get("b").and_then(|v| v.as_i64()).unwrap_or(0);
            Ok(json!({ "sum": a + b }))
        });

        tokio::task::yield_now().await;

        let req = JsonRpcRequest::new(1, "test.add", json!({ "a": 2, "b": 3 }));
        let resp = dispatcher.dispatch(req).await;

        assert!(!resp.is_error());
        assert_eq!(resp.result.unwrap()["sum"], 5);
    }

    #[tokio::test]
    async fn returns_method_not_found_for_unknown() {
        let dispatcher = JsonRpcDispatcher::new();
        let req = JsonRpcRequest::new(1, "unknown.method", json!({}));
        let resp = dispatcher.dispatch(req).await;

        assert!(resp.is_error());
        assert_eq!(resp.error.unwrap().code, -32601);
    }

    #[tokio::test]
    async fn validates_jsonrpc_version() {
        let dispatcher = JsonRpcDispatcher::new();
        let mut req = JsonRpcRequest::new(1, "test", json!({}));
        req.jsonrpc = "1.0".into();
        let resp = dispatcher.dispatch(req).await;

        assert!(resp.is_error());
        assert_eq!(resp.error.unwrap().code, -32600);
    }
}
