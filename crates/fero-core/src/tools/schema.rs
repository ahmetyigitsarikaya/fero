//! Tool argument parsing and partial-JSON extraction helpers.

use crate::error::{CoreError, Result};
use serde_json::Value;

pub fn extract_partial_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let key_idx = raw.find(&needle)?;
    let bytes = raw.as_bytes();
    let mut i = key_idx + needle.len();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b':' {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'"' {
        return None;
    }
    i += 1;

    let mut out = String::new();
    let slice = &raw[i..];
    let mut chars = slice.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('u') => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        if let Some(h) = chars.next() {
                            hex.push(h);
                        } else {
                            return Some(out);
                        }
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(decoded) = char::from_u32(code) {
                            out.push(decoded);
                        }
                    }
                }
                Some(other) => out.push(other),
                None => return Some(out),
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

pub(super) const MAX_SHELL_OUTPUT_BYTES: usize = 24 * 1024;
pub(super) const DEFAULT_SHELL_TIMEOUT_MS: u64 = 30_000;
pub(super) const MAX_SHELL_TIMEOUT_MS: u64 = 300_000;

pub fn parse_edit_file_args(args: &Value) -> Result<(&str, &str, &str, bool)> {
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::Config("edit_file requires a non-empty 'path' argument".into())
        })?;

    let old_val = args
        .get("old_text")
        .or_else(|| args.get("old_string"))
        .ok_or_else(|| {
            CoreError::Config(
                "edit_file missing required 'old_text' (or 'old_string') parameter".into(),
            )
        })?;
    let old_text = old_val.as_str().ok_or_else(|| {
        CoreError::Config("edit_file 'old_text' parameter must be a string".into())
    })?;
    if old_text.is_empty() {
        return Err(CoreError::Config(
            "edit_file 'old_text' was provided as an empty string; provide non-empty text to match"
                .into(),
        ));
    }

    let new_val = args
        .get("new_text")
        .or_else(|| args.get("new_string"))
        .ok_or_else(|| {
            CoreError::Config(
                "edit_file missing required 'new_text' (or 'new_string') parameter".into(),
            )
        })?;
    let new_text = new_val.as_str().ok_or_else(|| {
        CoreError::Config("edit_file 'new_text' parameter must be a string".into())
    })?;

    let replace_all = args
        .get("replace_all")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    Ok((path, old_text, new_text, replace_all))
}

/// Parse `replace_lines` parameters accepting `new_content`/`content`/`replacement`,
/// refusing to delete lines if the content parameter is missing or `null`.
pub fn parse_replace_lines_args(args: &Value) -> Result<(&str, usize, usize, &str, Option<&str>)> {
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::Config("replace_lines requires a non-empty 'path' argument".into())
        })?;

    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CoreError::Config("replace_lines requires 'start_line' (1-based)".into()))?
        as usize;
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CoreError::Config("replace_lines requires 'end_line' (1-based)".into()))?
        as usize;

    let content_val = args
        .get("new_content")
        .or_else(|| args.get("content"))
        .or_else(|| args.get("replacement"))
        .ok_or_else(|| {
            CoreError::Config(
                "replace_lines missing required 'new_content' (or 'content'/'replacement') parameter — refusing to delete lines"
                    .into(),
            )
        })?;
    let new_content = content_val.as_str().ok_or_else(|| {
        CoreError::Config(
            "replace_lines 'new_content' parameter must be a non-null string — refusing to delete lines"
                .into(),
        )
    })?;
    let expected_anchor = args.get("expected_anchor").and_then(|v| v.as_str());
    Ok((path, start_line, end_line, new_content, expected_anchor))
}
