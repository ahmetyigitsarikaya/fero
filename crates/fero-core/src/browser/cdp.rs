//! Asynchronous Chrome DevTools Protocol (CDP) WebSocket client over
//! `tokio-tungstenite`, plus keyboard shortcut parsing for CDP `Input.dispatchKeyEvent`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::error::{CoreError, Result};

const CDP_CALL_TIMEOUT_MS: u64 = 30_000;
const MAX_TRACKED_REQUEST_URLS: usize = 512;

/// Structured CDP events forwarded to `BrowserManager`.
#[derive(Debug, Clone)]
pub enum CdpEvent {
    ScreencastFrame {
        data: String,
        session_id: i64,
        width: u32,
        height: u32,
    },
    ConsoleMessage {
        level: String,
        text: String,
        source: Option<String>,
        timestamp_ms: i64,
    },
    NetworkError {
        url: String,
        status: Option<u16>,
        error_text: String,
        timestamp_ms: i64,
    },
    NetworkActivity {
        method: String,
        url: String,
        status: Option<u16>,
        failed: bool,
        error_text: Option<String>,
        timestamp_ms: i64,
    },
}

/// Resolved CDP keyboard event descriptor for `Input.dispatchKeyEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyComboSpec {
    pub modifiers: i32,
    pub key: String,
    pub code: String,
    pub windows_vk: i32,
    pub text: Option<String>,
}

/// Cloneable async CDP WebSocket client backed by a single background I/O task.
#[derive(Clone)]
pub struct CdpClient {
    outbound_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
}

impl CdpClient {
    /// Connect to a Chromium page WebSocket debugger URL and spawn the background
    /// message pump.
    pub async fn connect(ws_url: &str, event_tx: mpsc::UnboundedSender<CdpEvent>) -> Result<Self> {
        let (ws_stream, _response) =
            tokio_tungstenite::connect_async(ws_url)
                .await
                .map_err(|err| {
                    CoreError::Transport(format!(
                        "failed to connect CDP WebSocket '{ws_url}': {err}"
                    ))
                })?;

        let (mut ws_write, mut ws_read) = ws_stream.split();
        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<String>();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let cancel = CancellationToken::new();

        let pending_bg = pending.clone();
        let cancel_bg = cancel.clone();

        tokio::spawn(async move {
            let mut request_meta: HashMap<String, (String, String)> = HashMap::new();

            loop {
                tokio::select! {
                    biased;
                    _ = cancel_bg.cancelled() => {
                        let _ = ws_write.send(Message::Close(None)).await;
                        break;
                    }
                    outbound = outbound_rx.recv() => {
                        match outbound {
                            Some(payload) => {
                                if ws_write.send(Message::Text(payload.into())).await.is_err() {
                                    break;
                                }
                            }
                            None => {
                                let _ = ws_write.send(Message::Close(None)).await;
                                break;
                            }
                        }
                    }
                    inbound = ws_read.next() => {
                        match inbound {
                            Some(Ok(Message::Text(text))) => {
                                handle_cdp_message(
                                    text.as_str(),
                                    &pending_bg,
                                    &event_tx,
                                    &mut request_meta,
                                );
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                if ws_write.send(Message::Pong(payload)).await.is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                                break;
                            }
                            Some(Ok(_)) => {}
                        }
                    }
                }
            }

            fail_all_pending(&pending_bg, "CDP WebSocket connection closed");
        });

        Ok(Self {
            outbound_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            cancel,
        })
    }

    /// Invoke a CDP method and wait up to 30s for its result payload.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        })
        .to_string();

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut guard = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.insert(id, resp_tx);
        }

        if self.outbound_tx.send(payload).is_err() {
            let mut guard = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.remove(&id);
            return Err(CoreError::Transport(format!(
                "CDP channel closed before sending '{method}'"
            )));
        }

        match tokio::time::timeout(Duration::from_millis(CDP_CALL_TIMEOUT_MS), resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CoreError::Transport(format!(
                "CDP response channel dropped for '{method}'"
            ))),
            Err(_) => {
                let mut guard = self
                    .pending
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.remove(&id);
                Err(CoreError::SandboxTimeout {
                    timeout_ms: CDP_CALL_TIMEOUT_MS,
                    detail: format!("CDP method '{method}' timed out"),
                })
            }
        }
    }

    /// Close the underlying WebSocket connection and terminate the background pump.
    pub fn close(&self) {
        self.cancel.cancel();
    }
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    let drained: Vec<oneshot::Sender<Result<Value>>> = {
        let mut guard = pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.drain().map(|(_, tx)| tx).collect()
    };
    for tx in drained {
        let _ = tx.send(Err(CoreError::Transport(reason.to_string())));
    }
}

fn handle_cdp_message(
    raw: &str,
    pending: &PendingMap,
    event_tx: &mpsc::UnboundedSender<CdpEvent>,
    request_meta: &mut HashMap<String, (String, String)>,
) {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(_) => return,
    };

    if let Some(id) = parsed.get("id").and_then(Value::as_u64) {
        let responder = {
            let mut guard = pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.remove(&id)
        };
        if let Some(tx) = responder {
            if let Some(err_obj) = parsed.get("error") {
                let code = err_obj.get("code").and_then(Value::as_i64).unwrap_or(-1);
                let message = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown CDP error");
                let _ = tx.send(Err(CoreError::SandboxFailed(format!(
                    "CDP error ({code}): {message}"
                ))));
            } else {
                let result = parsed.get("result").cloned().unwrap_or(Value::Null);
                let _ = tx.send(Ok(result));
            }
        }
        return;
    }

    let Some(method) = parsed.get("method").and_then(Value::as_str) else {
        return;
    };
    let params = parsed.get("params").unwrap_or(&Value::Null);
    let now_ms = Utc::now().timestamp_millis();

    match method {
        "Page.screencastFrame" => {
            let data = params
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let session_id = params
                .get("sessionId")
                .and_then(Value::as_i64)
                .unwrap_or_default();
            let meta = params.get("metadata").unwrap_or(&Value::Null);
            let width = meta
                .get("deviceWidth")
                .and_then(Value::as_u64)
                .unwrap_or(1280) as u32;
            let height = meta
                .get("deviceHeight")
                .and_then(Value::as_u64)
                .unwrap_or(800) as u32;
            if !data.is_empty() && session_id > 0 {
                let _ = event_tx.send(CdpEvent::ScreencastFrame {
                    data,
                    session_id,
                    width,
                    height,
                });
            }
        }
        "Runtime.consoleAPICalled" => {
            let raw_level = params.get("type").and_then(Value::as_str).unwrap_or("log");
            let level = match raw_level {
                "warning" => "warn",
                other => other,
            }
            .to_string();

            let text = params
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .map(format_remote_object)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();

            let source = params
                .get("stackTrace")
                .and_then(|st| st.get("callFrames"))
                .and_then(Value::as_array)
                .and_then(|frames| frames.first())
                .and_then(|frame| frame.get("url"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            let _ = event_tx.send(CdpEvent::ConsoleMessage {
                level,
                text,
                source,
                timestamp_ms: now_ms,
            });
        }
        "Runtime.exceptionThrown" => {
            let details = params.get("exceptionDetails").unwrap_or(&Value::Null);
            let desc = details
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str);
            let text = desc
                .or_else(|| details.get("text").and_then(Value::as_str))
                .unwrap_or("Uncaught exception")
                .to_string();
            let source = details
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            let _ = event_tx.send(CdpEvent::ConsoleMessage {
                level: "error".to_string(),
                text,
                source,
                timestamp_ms: now_ms,
            });
        }
        "Log.entryAdded" => {
            let entry = params.get("entry").unwrap_or(&Value::Null);
            let level = entry
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_string();
            let text = entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let source = entry
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if !text.is_empty() {
                let _ = event_tx.send(CdpEvent::ConsoleMessage {
                    level,
                    text,
                    source,
                    timestamp_ms: now_ms,
                });
            }
        }
        "Network.requestWillBeSent" => {
            if let (Some(req_id), Some(url)) = (
                params.get("requestId").and_then(Value::as_str),
                params
                    .get("request")
                    .and_then(|r| r.get("url"))
                    .and_then(Value::as_str),
            ) {
                let http_method = params
                    .get("request")
                    .and_then(|r| r.get("method"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("GET");
                if request_meta.len() >= MAX_TRACKED_REQUEST_URLS {
                    request_meta.clear();
                }
                request_meta.insert(
                    req_id.to_string(),
                    (http_method.to_string(), url.to_string()),
                );
            }
        }
        "Network.loadingFailed" => {
            let req_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let (http_method, url) = request_meta
                .remove(req_id)
                .unwrap_or_else(|| ("GET".to_string(), "unknown".to_string()));
            let error_text = params
                .get("errorText")
                .and_then(Value::as_str)
                .unwrap_or("Network loading failed")
                .to_string();
            let _ = event_tx.send(CdpEvent::NetworkActivity {
                method: http_method,
                url,
                status: None,
                failed: true,
                error_text: Some(error_text),
                timestamp_ms: now_ms,
            });
        }
        "Network.responseReceived" => {
            let req_id = params
                .get("requestId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let tracked = request_meta.remove(req_id);
            let resp = params.get("response").unwrap_or(&Value::Null);
            let http_method = tracked
                .as_ref()
                .map(|(m, _)| m.clone())
                .unwrap_or_else(|| "GET".to_string());
            let url = resp
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .or_else(|| tracked.map(|(_, u)| u))
                .unwrap_or_else(|| "unknown".to_string());
            let status = resp
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|s| u16::try_from(s).ok());
            let failed = status.is_some_and(|s| s >= 400);
            let error_text = if failed {
                let status_text = resp
                    .get("statusText")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| {
                        status
                            .map(|s| format!("HTTP {s}"))
                            .unwrap_or_else(|| "HTTP error".to_string())
                    });
                Some(status_text)
            } else {
                None
            };
            let _ = event_tx.send(CdpEvent::NetworkActivity {
                method: http_method,
                url,
                status,
                failed,
                error_text,
                timestamp_ms: now_ms,
            });
        }
        _ => {}
    }
}

fn format_remote_object(obj: &Value) -> String {
    if let Some(val) = obj.get("value") {
        if let Some(s) = val.as_str() {
            return s.to_string();
        }
        return val.to_string();
    }
    if let Some(desc) = obj.get("description").and_then(Value::as_str) {
        return desc.to_string();
    }
    obj.get("type")
        .and_then(Value::as_str)
        .unwrap_or("undefined")
        .to_string()
}

/// Parse a human-readable key or chord such as `"Control+Shift+R"`, `"Alt+Left"`,
/// `"Enter"`, `"Escape"`, `"F5"`, or `"a"` into a CDP `KeyComboSpec`.
///
/// CDP modifier bitmask: Alt = 1, Control = 2, Meta = 4, Shift = 8.
pub fn parse_key_combo(combo: &str) -> KeyComboSpec {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return KeyComboSpec {
            modifiers: 0,
            key: String::new(),
            code: String::new(),
            windows_vk: 0,
            text: None,
        };
    }

    let mut modifiers = 0_i32;
    let mut main_token: Option<&str> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "alt" | "option" => modifiers |= 1,
            "control" | "ctrl" => modifiers |= 2,
            "meta" | "cmd" | "command" | "win" | "super" => modifiers |= 4,
            "shift" => modifiers |= 8,
            _ => main_token = Some(part),
        }
    }

    let token = main_token.unwrap_or(trimmed);
    let has_non_shift_mod = (modifiers & (1 | 2 | 4)) != 0;

    let (key, code, vk, printable_text) = match token.to_ascii_lowercase().as_str() {
        "enter" | "return" => (
            "Enter".to_string(),
            "Enter".to_string(),
            13,
            if modifiers == 0 {
                Some("\r".to_string())
            } else {
                None
            },
        ),
        "tab" => ("Tab".to_string(), "Tab".to_string(), 9, None),
        "escape" | "esc" => ("Escape".to_string(), "Escape".to_string(), 27, None),
        "backspace" => ("Backspace".to_string(), "Backspace".to_string(), 8, None),
        "delete" | "del" => ("Delete".to_string(), "Delete".to_string(), 46, None),
        "insert" | "ins" => ("Insert".to_string(), "Insert".to_string(), 45, None),
        "space" | "spacebar" => (
            " ".to_string(),
            "Space".to_string(),
            32,
            if has_non_shift_mod {
                None
            } else {
                Some(" ".to_string())
            },
        ),
        "arrowup" | "up" => ("ArrowUp".to_string(), "ArrowUp".to_string(), 38, None),
        "arrowdown" | "down" => ("ArrowDown".to_string(), "ArrowDown".to_string(), 40, None),
        "arrowleft" | "left" => ("ArrowLeft".to_string(), "ArrowLeft".to_string(), 37, None),
        "arrowright" | "right" => ("ArrowRight".to_string(), "ArrowRight".to_string(), 39, None),
        "home" => ("Home".to_string(), "Home".to_string(), 36, None),
        "end" => ("End".to_string(), "End".to_string(), 35, None),
        "pageup" => ("PageUp".to_string(), "PageUp".to_string(), 33, None),
        "pagedown" => ("PageDown".to_string(), "PageDown".to_string(), 34, None),
        "f1" => ("F1".to_string(), "F1".to_string(), 112, None),
        "f2" => ("F2".to_string(), "F2".to_string(), 113, None),
        "f3" => ("F3".to_string(), "F3".to_string(), 114, None),
        "f4" => ("F4".to_string(), "F4".to_string(), 115, None),
        "f5" => ("F5".to_string(), "F5".to_string(), 116, None),
        "f6" => ("F6".to_string(), "F6".to_string(), 117, None),
        "f7" => ("F7".to_string(), "F7".to_string(), 118, None),
        "f8" => ("F8".to_string(), "F8".to_string(), 119, None),
        "f9" => ("F9".to_string(), "F9".to_string(), 120, None),
        "f10" => ("F10".to_string(), "F10".to_string(), 121, None),
        "f11" => ("F11".to_string(), "F11".to_string(), 122, None),
        "f12" => ("F12".to_string(), "F12".to_string(), 123, None),
        _ => resolve_single_or_custom_key(token, modifiers, has_non_shift_mod),
    };

    KeyComboSpec {
        modifiers,
        key,
        code,
        windows_vk: vk,
        text: printable_text,
    }
}

fn resolve_single_or_custom_key(
    token: &str,
    modifiers: i32,
    has_non_shift_mod: bool,
) -> (String, String, i32, Option<String>) {
    let mut chars = token.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            let shift_active = (modifiers & 8) != 0;
            let key_char = if shift_active || ch.is_ascii_uppercase() {
                upper
            } else {
                ch.to_ascii_lowercase()
            };
            let key = key_char.to_string();
            let code = format!("Key{upper}");
            let vk = upper as i32;
            let text = if has_non_shift_mod {
                None
            } else {
                Some(key.clone())
            };
            return (key, code, vk, text);
        }
        if ch.is_ascii_digit() {
            let key = ch.to_string();
            let code = format!("Digit{ch}");
            let vk = ch as i32;
            let text = if has_non_shift_mod {
                None
            } else {
                Some(key.clone())
            };
            return (key, code, vk, text);
        }
        let (code, vk) = match ch {
            '-' => ("Minus", 189),
            '=' => ("Equal", 187),
            '[' => ("BracketLeft", 219),
            ']' => ("BracketRight", 221),
            '\\' => ("Backslash", 220),
            ';' => ("Semicolon", 186),
            '\'' => ("Quote", 222),
            ',' => ("Comma", 188),
            '.' => ("Period", 190),
            '/' => ("Slash", 191),
            '`' => ("Backquote", 192),
            _ => ("", ch as i32),
        };
        let key = ch.to_string();
        let text = if has_non_shift_mod {
            None
        } else {
            Some(key.clone())
        };
        return (key, code.to_string(), vk, text);
    }

    (token.to_string(), token.to_string(), 0, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_character_and_digit_keys() {
        let a = parse_key_combo("a");
        assert_eq!(a.modifiers, 0);
        assert_eq!(a.key, "a");
        assert_eq!(a.code, "KeyA");
        assert_eq!(a.windows_vk, 65);
        assert_eq!(a.text.as_deref(), Some("a"));

        let five = parse_key_combo("5");
        assert_eq!(five.modifiers, 0);
        assert_eq!(five.key, "5");
        assert_eq!(five.code, "Digit5");
        assert_eq!(five.windows_vk, 53);
        assert_eq!(five.text.as_deref(), Some("5"));
    }

    #[test]
    fn parse_modifier_combos() {
        let ctrl_shift_k = parse_key_combo("Control+Shift+K");
        assert_eq!(ctrl_shift_k.modifiers, 2 | 8);
        assert_eq!(ctrl_shift_k.key, "K");
        assert_eq!(ctrl_shift_k.code, "KeyK");
        assert_eq!(ctrl_shift_k.windows_vk, 75);
        assert_eq!(ctrl_shift_k.text, None);

        let alt_left = parse_key_combo("Alt+Left");
        assert_eq!(alt_left.modifiers, 1);
        assert_eq!(alt_left.key, "ArrowLeft");
        assert_eq!(alt_left.code, "ArrowLeft");
        assert_eq!(alt_left.windows_vk, 37);
        assert_eq!(alt_left.text, None);

        let ctrl_a = parse_key_combo("Ctrl+A");
        assert_eq!(ctrl_a.modifiers, 2);
        assert_eq!(ctrl_a.code, "KeyA");
        assert_eq!(ctrl_a.windows_vk, 65);
        assert_eq!(ctrl_a.text, None);
    }

    #[test]
    fn parse_special_keys() {
        let enter = parse_key_combo("Enter");
        assert_eq!(enter.modifiers, 0);
        assert_eq!(enter.key, "Enter");
        assert_eq!(enter.code, "Enter");
        assert_eq!(enter.windows_vk, 13);
        assert_eq!(enter.text.as_deref(), Some("\r"));

        let esc = parse_key_combo("Escape");
        assert_eq!(esc.key, "Escape");
        assert_eq!(esc.code, "Escape");
        assert_eq!(esc.windows_vk, 27);
        assert_eq!(esc.text, None);

        let bs = parse_key_combo("Backspace");
        assert_eq!(bs.key, "Backspace");
        assert_eq!(bs.code, "Backspace");
        assert_eq!(bs.windows_vk, 8);
        assert_eq!(bs.text, None);

        let f5 = parse_key_combo("F5");
        assert_eq!(f5.key, "F5");
        assert_eq!(f5.code, "F5");
        assert_eq!(f5.windows_vk, 116);
    }

    #[test]
    fn network_activity_tracks_method_response_and_failure() {
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut request_meta: HashMap<String, (String, String)> = HashMap::new();

        handle_cdp_message(
            r#"{"method":"Network.requestWillBeSent","params":{"requestId":"r1","request":{"method":"POST","url":"https://example.test/api"}}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        handle_cdp_message(
            r#"{"method":"Network.responseReceived","params":{"requestId":"r1","response":{"url":"https://example.test/api","status":201,"statusText":"Created"}}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        let ev1 = rx.try_recv().unwrap();
        match ev1 {
            CdpEvent::NetworkActivity {
                method,
                url,
                status,
                failed,
                error_text,
                ..
            } => {
                assert_eq!(method, "POST");
                assert_eq!(url, "https://example.test/api");
                assert_eq!(status, Some(201));
                assert!(!failed);
                assert_eq!(error_text, None);
            }
            other => panic!("expected NetworkActivity, got {other:?}"),
        }

        handle_cdp_message(
            r#"{"method":"Network.requestWillBeSent","params":{"requestId":"r2","request":{"method":"GET","url":"https://example.test/missing"}}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        handle_cdp_message(
            r#"{"method":"Network.responseReceived","params":{"requestId":"r2","response":{"url":"https://example.test/missing","status":404,"statusText":"Not Found"}}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        let ev2 = rx.try_recv().unwrap();
        match ev2 {
            CdpEvent::NetworkActivity {
                method,
                url,
                status,
                failed,
                error_text,
                ..
            } => {
                assert_eq!(method, "GET");
                assert_eq!(url, "https://example.test/missing");
                assert_eq!(status, Some(404));
                assert!(failed);
                assert_eq!(error_text.as_deref(), Some("Not Found"));
            }
            other => panic!("expected NetworkActivity, got {other:?}"),
        }

        handle_cdp_message(
            r#"{"method":"Network.requestWillBeSent","params":{"requestId":"r3","request":{"method":"DELETE","url":"https://example.test/down"}}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        handle_cdp_message(
            r#"{"method":"Network.loadingFailed","params":{"requestId":"r3","errorText":"net::ERR_CONNECTION_REFUSED"}}"#,
            &pending,
            &tx,
            &mut request_meta,
        );
        let ev3 = rx.try_recv().unwrap();
        match ev3 {
            CdpEvent::NetworkActivity {
                method,
                url,
                status,
                failed,
                error_text,
                ..
            } => {
                assert_eq!(method, "DELETE");
                assert_eq!(url, "https://example.test/down");
                assert_eq!(status, None);
                assert!(failed);
                assert_eq!(error_text.as_deref(), Some("net::ERR_CONNECTION_REFUSED"));
            }
            other => panic!("expected NetworkActivity, got {other:?}"),
        }
    }
}
