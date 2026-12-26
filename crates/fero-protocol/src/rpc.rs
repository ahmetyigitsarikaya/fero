//! Strict JSON-RPC 2.0 wire types for Fero's local IPC and WebSocket transports.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::JSONRPC_VERSION;

/// Standard JSON-RPC 2.0 error codes plus Fero-specific server errors.
pub mod error_codes {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;

    pub const PERMISSION_DENIED: i32 = -32001;
    pub const CAPABILITY_NOT_FOUND: i32 = -32002;
    pub const SANDBOX_TIMEOUT: i32 = -32003;
    pub const AGENT_BUSY: i32 = -32004;
    pub const BUDGET_EXCEEDED: i32 = -32005;
}

fn default_jsonrpc() -> String {
    JSONRPC_VERSION.to_string()
}

/// JSON-RPC request identifier: a string or a signed 64-bit integer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    String(String),
}

impl RpcId {
    /// Allocate a fresh client-side numeric/string id from a counter.
    pub fn from_counter(counter: u64) -> Self {
        Self::String(format!("fero-{counter}"))
    }
}

impl From<i64> for RpcId {
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

impl From<String> for RpcId {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for RpcId {
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl fmt::Display for RpcId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => write!(f, "{s}"),
        }
    }
}

/// A JSON-RPC 2.0 request frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    #[serde(default = "default_jsonrpc")]
    pub jsonrpc: String,
    pub id: RpcId,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl JsonRpcRequest {
    pub fn new(id: impl Into<RpcId>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: default_jsonrpc(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// A JSON-RPC 2.0 response frame. Exactly one of `result` / `error` is populated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    #[serde(default = "default_jsonrpc")]
    pub jsonrpc: String,
    pub id: RpcId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl JsonRpcResponse {
    /// Successful response. `result` may itself be `Value::Null`.
    pub fn ok(id: RpcId, result: Value) -> Self {
        Self {
            jsonrpc: default_jsonrpc(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// Error response.
    pub fn error(id: RpcId, error: RpcError) -> Self {
        Self {
            jsonrpc: default_jsonrpc(),
            id,
            result: None,
            error: Some(error),
        }
    }

    /// True when the frame carries an error.
    pub fn is_error(&self) -> bool {
        self.error.is_some()
    }
}

/// A JSON-RPC 2.0 notification (no `id`, never answered). Used for `DaemonEvent` streaming.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcNotification {
    #[serde(default = "default_jsonrpc")]
    pub jsonrpc: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl JsonRpcNotification {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: default_jsonrpc(),
            method: method.into(),
            params,
        }
    }
}

/// JSON-RPC error object with Fero-specific codes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("JSON-RPC error {code}: {message}")]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(error_codes::PARSE_ERROR, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(error_codes::INVALID_REQUEST, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            error_codes::METHOD_NOT_FOUND,
            format!("Method not found: {method}"),
        )
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(error_codes::INVALID_PARAMS, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(error_codes::INTERNAL_ERROR, message)
    }

    pub fn permission_denied(reason: impl Into<String>) -> Self {
        Self::new(error_codes::PERMISSION_DENIED, reason)
    }

    pub fn capability_not_found(target: &str) -> Self {
        Self::new(
            error_codes::CAPABILITY_NOT_FOUND,
            format!("Capability not found: {target}"),
        )
    }

    pub fn sandbox_timeout(timeout_ms: u64) -> Self {
        Self::new(
            error_codes::SANDBOX_TIMEOUT,
            format!("Sandboxed tool exceeded timeout of {timeout_ms} ms"),
        )
        .with_data(serde_json::json!({ "timeout_ms": timeout_ms }))
    }

    pub fn agent_busy(detail: impl Into<String>) -> Self {
        Self::new(error_codes::AGENT_BUSY, detail)
    }

    pub fn budget_exceeded(detail: impl Into<String>) -> Self {
        Self::new(error_codes::BUDGET_EXCEEDED, detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rpc_id_roundtrips_number_and_string() {
        let n: RpcId = serde_json::from_value(json!(42)).expect("number id");
        assert_eq!(n, RpcId::Number(42));
        let s: RpcId = serde_json::from_value(json!("abc")).expect("string id");
        assert_eq!(s, RpcId::String("abc".into()));
    }

    #[test]
    fn request_omitted_params_default_to_null() {
        let req: JsonRpcRequest =
            serde_json::from_value(json!({"jsonrpc":"2.0","id":1,"method":"daemon.health"}))
                .expect("request");
        assert_eq!(req.params, Value::Null);
        assert_eq!(req.jsonrpc, "2.0");
    }

    #[test]
    fn response_omits_absent_fields() {
        let ok = JsonRpcResponse::ok(RpcId::Number(1), json!({"ok": true}));
        let value = serde_json::to_value(&ok).expect("serialize");
        assert!(value.get("error").is_none());
        assert_eq!(value["result"]["ok"], true);

        let err = JsonRpcResponse::error(RpcId::Number(2), RpcError::permission_denied("nope"));
        let value = serde_json::to_value(&err).expect("serialize");
        assert!(value.get("result").is_none());
        assert_eq!(value["error"]["code"], error_codes::PERMISSION_DENIED);
    }

    #[test]
    fn fero_specific_error_codes_are_stable() {
        assert_eq!(error_codes::PERMISSION_DENIED, -32001);
        assert_eq!(error_codes::CAPABILITY_NOT_FOUND, -32002);
        assert_eq!(error_codes::SANDBOX_TIMEOUT, -32003);
        assert_eq!(error_codes::AGENT_BUSY, -32004);
        assert_eq!(error_codes::BUDGET_EXCEEDED, -32005);
    }
}
