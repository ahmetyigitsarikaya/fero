//! Lightweight JSON-RPC 2.0 Content-Length framed LSP protocol codec,
//! `textDocument/publishDiagnostics` parser, and preset language server specs.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{DiagnosticItem, DiagnosticSeverity};

/// Header separator sequence defined by the LSP base protocol.
const HEADER_SEPARATOR: &[u8] = b"\r\n\r\n";

/// Configuration specification for launching a stdio-based LSP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspServerSpec {
    pub name: String,
    pub binary: String,
    pub args: Vec<String>,
    pub language_ids: Vec<String>,
    pub extensions: Vec<String>,
}

impl LspServerSpec {
    /// Preset configuration for `rust-analyzer`.
    pub fn rust_analyzer() -> Self {
        Self {
            name: "rust-analyzer".to_string(),
            binary: "rust-analyzer".to_string(),
            args: Vec::new(),
            language_ids: vec!["rust".to_string()],
            extensions: vec!["rs".to_string()],
        }
    }

    /// Preset configuration for `typescript-language-server`.
    pub fn typescript_language_server() -> Self {
        Self {
            name: "typescript-language-server".to_string(),
            binary: "typescript-language-server".to_string(),
            args: vec!["--stdio".to_string()],
            language_ids: vec![
                "typescript".to_string(),
                "typescriptreact".to_string(),
                "javascript".to_string(),
                "javascriptreact".to_string(),
            ],
            extensions: vec![
                "ts".to_string(),
                "tsx".to_string(),
                "js".to_string(),
                "jsx".to_string(),
                "mjs".to_string(),
                "cjs".to_string(),
            ],
        }
    }

    /// Preset configuration for `pyright-langserver`.
    pub fn pyright_langserver() -> Self {
        Self {
            name: "pyright-langserver".to_string(),
            binary: "pyright-langserver".to_string(),
            args: vec!["--stdio".to_string()],
            language_ids: vec!["python".to_string()],
            extensions: vec!["py".to_string()],
        }
    }

    /// Return all built-in LSP server presets.
    pub fn presets() -> Vec<Self> {
        vec![
            Self::rust_analyzer(),
            Self::typescript_language_server(),
            Self::pyright_langserver(),
        ]
    }

    /// Find the first preset matching a file extension (with or without leading `.`).
    pub fn for_extension(ext: &str) -> Option<Self> {
        let normalized = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        Self::presets()
            .into_iter()
            .find(|spec| spec.extensions.iter().any(|e| e == &normalized))
    }

    /// Check whether the server binary is currently resolvable on `PATH`.
    pub fn is_available(&self) -> bool {
        which::which(&self.binary).is_ok()
    }
}

/// Encode a JSON-RPC 2.0 LSP message with a `Content-Length` header frame.
pub fn encode_lsp_frame(body: &Value) -> Vec<u8> {
    let payload = serde_json::to_vec(body).unwrap_or_default();
    let header = format!("Content-Length: {}\r\n\r\n", payload.len());
    let mut frame = Vec::with_capacity(header.len().saturating_add(payload.len()));
    frame.extend_from_slice(header.as_bytes());
    frame.extend_from_slice(&payload);
    frame
}

/// Decode a single `Content-Length`-framed JSON-RPC 2.0 LSP message from `buf`.
///
/// Returns `Some((message, bytes_consumed))` when a complete, valid frame is present,
/// or `None` when more bytes are required or the frame header/body is invalid.
pub fn decode_lsp_frame(buf: &[u8]) -> Option<(Value, usize)> {
    let sep_pos = find_header_separator(buf)?;
    let header_bytes = &buf[..sep_pos];
    let header_str = std::str::from_utf8(header_bytes).ok()?;

    let mut content_length: Option<usize> = None;
    for line in header_str.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse::<usize>().ok();
        }
    }

    let length = content_length?;
    let body_start = sep_pos.checked_add(HEADER_SEPARATOR.len())?;
    let body_end = body_start.checked_add(length)?;
    if buf.len() < body_end {
        return None;
    }

    let body: Value = serde_json::from_slice(&buf[body_start..body_end]).ok()?;
    Some((body, body_end))
}

fn find_header_separator(buf: &[u8]) -> Option<usize> {
    buf.windows(HEADER_SEPARATOR.len())
        .position(|window| window == HEADER_SEPARATOR)
}

/// Parse a `textDocument/publishDiagnostics` JSON-RPC notification into `DiagnosticItem`s.
///
/// LSP 0-based line and character coordinates are converted to 1-based `line` and `column`.
pub fn parse_publish_diagnostics(notification: &Value) -> Vec<DiagnosticItem> {
    if let Some(method) = notification.get("method").and_then(Value::as_str) {
        if method != "textDocument/publishDiagnostics" {
            return Vec::new();
        }
    } else {
        return Vec::new();
    }

    let Some(params) = notification.get("params") else {
        return Vec::new();
    };
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let file = file_uri_to_path(uri);

    let Some(raw_diags) = params.get("diagnostics").and_then(Value::as_array) else {
        return Vec::new();
    };

    raw_diags
        .iter()
        .filter_map(|diag| {
            let start = diag.get("range")?.get("start")?;
            let line = usize::try_from(start.get("line")?.as_u64()?)
                .ok()?
                .saturating_add(1);
            let column = usize::try_from(start.get("character")?.as_u64()?)
                .ok()?
                .saturating_add(1);

            let severity = match diag.get("severity").and_then(Value::as_u64) {
                Some(1) | None => DiagnosticSeverity::Error,
                Some(2) => DiagnosticSeverity::Warning,
                Some(_) => DiagnosticSeverity::Info,
            };

            let code = match diag.get("code") {
                Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            };

            let message = diag
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();

            Some(DiagnosticItem {
                file: file.clone(),
                line,
                column,
                severity,
                code,
                message,
            })
        })
        .collect()
}

/// Convert a `file://` URI into a readable filesystem path string.
fn file_uri_to_path(uri: &str) -> String {
    let Some(stripped) = uri.strip_prefix("file://") else {
        return uri.to_string();
    };

    let decoded = percent_decode(stripped);
    // Strip the leading `/` before a Windows drive letter (e.g. `/C:/foo` -> `C:/foo`).
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        decoded[1..].to_string()
    } else {
        decoded
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lsp_frame_roundtrip_single_and_concatenated() {
        let msg1 = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "rootUri": "file:///workspace/proj", "note": "café" }
        });
        let msg2 = json!({
            "jsonrpc": "2.0",
            "method": "initialized",
            "params": {}
        });

        let mut stream = encode_lsp_frame(&msg1);
        let frame1_len = stream.len();
        stream.extend_from_slice(&encode_lsp_frame(&msg2));

        let (decoded1, consumed1) = decode_lsp_frame(&stream).expect("decode first frame");
        assert_eq!(decoded1, msg1);
        assert_eq!(consumed1, frame1_len);

        let (decoded2, consumed2) =
            decode_lsp_frame(&stream[consumed1..]).expect("decode second frame");
        assert_eq!(decoded2, msg2);
        assert_eq!(consumed1 + consumed2, stream.len());
    }

    #[test]
    fn decode_lsp_frame_returns_none_on_incomplete_buffer() {
        let msg = json!({"jsonrpc": "2.0", "id": 7});
        let frame = encode_lsp_frame(&msg);
        assert!(decode_lsp_frame(&frame[..frame.len() - 1]).is_none());
        assert!(decode_lsp_frame(b"Content-Length: 10\r\n").is_none());
    }

    #[test]
    fn decode_lsp_frame_accepts_content_type_header() {
        let body = r#"{"jsonrpc":"2.0","id":2}"#;
        let raw = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (decoded, consumed) =
            decode_lsp_frame(raw.as_bytes()).expect("decode with extra header");
        assert_eq!(decoded["id"], 2);
        assert_eq!(consumed, raw.len());
    }

    #[test]
    fn parse_publish_diagnostics_converts_lsp_notification() {
        let notification = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///C%3A/Users/dev/project/src/main.rs",
                "diagnostics": [
                    {
                        "range": {
                            "start": { "line": 9, "character": 4 },
                            "end": { "line": 9, "character": 12 }
                        },
                        "severity": 1,
                        "code": "E0308",
                        "message": "mismatched types"
                    },
                    {
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 5 }
                        },
                        "severity": 2,
                        "code": 6133,
                        "message": "unused variable"
                    },
                    {
                        "range": {
                            "start": { "line": 4, "character": 2 },
                            "end": { "line": 4, "character": 6 }
                        },
                        "severity": 4,
                        "message": "consider simplifying"
                    }
                ]
            }
        });

        let items = parse_publish_diagnostics(&notification);
        assert_eq!(items.len(), 3);

        assert_eq!(items[0].file, "C:/Users/dev/project/src/main.rs");
        assert_eq!(items[0].line, 10);
        assert_eq!(items[0].column, 5);
        assert_eq!(items[0].severity, DiagnosticSeverity::Error);
        assert_eq!(items[0].code.as_deref(), Some("E0308"));
        assert_eq!(items[0].message, "mismatched types");

        assert_eq!(items[1].line, 1);
        assert_eq!(items[1].column, 1);
        assert_eq!(items[1].severity, DiagnosticSeverity::Warning);
        assert_eq!(items[1].code.as_deref(), Some("6133"));

        assert_eq!(items[2].line, 5);
        assert_eq!(items[2].column, 3);
        assert_eq!(items[2].severity, DiagnosticSeverity::Info);
        assert_eq!(items[2].code, None);
    }

    #[test]
    fn parse_publish_diagnostics_ignores_other_methods() {
        let other = json!({
            "jsonrpc": "2.0",
            "method": "window/logMessage",
            "params": { "message": "hello" }
        });
        assert!(parse_publish_diagnostics(&other).is_empty());
    }

    #[test]
    fn lsp_server_spec_presets_match_extensions() {
        let presets = LspServerSpec::presets();
        assert_eq!(presets.len(), 3);
        assert_eq!(
            LspServerSpec::for_extension(".rs").map(|s| s.binary),
            Some("rust-analyzer".to_string())
        );
        assert_eq!(
            LspServerSpec::for_extension("tsx").map(|s| s.binary),
            Some("typescript-language-server".to_string())
        );
        assert_eq!(
            LspServerSpec::for_extension("py").map(|s| s.binary),
            Some("pyright-langserver".to_string())
        );
        assert!(LspServerSpec::for_extension("unknown").is_none());
    }
}
