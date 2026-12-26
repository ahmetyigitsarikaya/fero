//! Layer 4: Entry-Gate Tool Output Budgeting & Lossless Disk Spill (`.fero/spill/`).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::{CoreError, Result};

/// Budget limits for incoming tool outputs before they enter conversation history.
#[derive(Debug, Clone)]
pub struct ToolOutputBudgeter {
    pub spill_root: PathBuf,
    pub max_read_lines: usize,
    pub max_read_bytes: usize,
    pub max_shell_bytes: usize,
    pub max_search_matches: usize,
    pub max_browser_bytes: usize,
    pub enable_disk_spill: bool,
}

impl ToolOutputBudgeter {
    pub fn for_session(
        fero_dir: &Path,
        session_id: uuid::Uuid,
        extended: bool,
        enable_disk_spill: bool,
    ) -> Self {
        Self {
            spill_root: fero_dir.join("spill").join(session_id.to_string()),
            max_read_lines: if extended { 450 } else { 250 },
            max_read_bytes: if extended { 16_384 } else { 8_192 },
            max_shell_bytes: if extended { 10_240 } else { 6_144 },
            max_search_matches: 50,
            max_browser_bytes: 6_144,
            enable_disk_spill,
        }
    }

    /// Persist full unclipped output to `.fero/spill/<session>/<call_id>.txt` and return
    /// a `read_spill` pointer string.
    pub fn spill_text(&self, call_id: &str, full_text: &str) -> Option<String> {
        if !self.enable_disk_spill {
            return None;
        }
        let safe_id: String = call_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if std::fs::create_dir_all(&self.spill_root).is_err() {
            return None;
        }
        let path = self.spill_root.join(format!("{safe_id}.txt"));
        if std::fs::write(&path, full_text).is_ok() {
            Some(safe_id)
        } else {
            None
        }
    }

    /// Read a line slice from a saved spill file (`read_spill` tool).
    pub fn read_spill(&self, spill_id: &str, start_line: usize, end_line: usize) -> Result<Value> {
        let safe_id: String = spill_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = self.spill_root.join(format!("{safe_id}.txt"));
        if !path.is_file() {
            return Err(CoreError::InvalidParams(format!(
                "spill '{safe_id}' not found"
            )));
        }
        let raw = std::fs::read_to_string(&path)?;
        let lines: Vec<&str> = raw.lines().collect();
        let total = lines.len();
        let start = start_line.max(1);
        let end = end_line.max(start).min(start + 300).min(total);
        let slice = if start <= total {
            lines[start - 1..end].join("\n")
        } else {
            String::new()
        };
        Ok(json!({
            "spill_id": safe_id,
            "start_line": start,
            "end_line": end,
            "total_lines": total,
            "content": slice,
        }))
    }

    /// Budget and optionally spill a serialized tool output string, returning
    /// `(bounded_string, saved_tokens_estimate)`.
    pub fn budget_tool_output(&self, tool_name: &str, call_id: &str, raw: &str) -> (String, u64) {
        let cleaned = match tool_name {
            "run_shell" | "run_terminal" | "terminal_output" => strip_ansi_and_progress(raw),
            _ => raw.to_string(),
        };

        let (max_bytes, max_lines) = match tool_name {
            "read_file" => (self.max_read_bytes, self.max_read_lines),
            "run_shell" | "run_terminal" | "terminal_output" => (self.max_shell_bytes, 140),
            "grep_search" | "glob_files" => (self.max_read_bytes, self.max_search_matches + 10),
            n if n.starts_with("browser_") => (self.max_browser_bytes, 160),
            _ => (self.max_read_bytes, 240),
        };

        let lines: Vec<&str> = cleaned.lines().collect();
        if cleaned.len() <= max_bytes && lines.len() <= max_lines {
            return (cleaned, 0);
        }

        let spill_ref = self.spill_text(call_id, &cleaned);
        let spill_note = match spill_ref {
            Some(ref id) => format!(
                "\n[Truncated from {} bytes / {} lines. Full output saved: read_spill(id=\"{id}\", start_line=1, end_line=200)]",
                cleaned.len(),
                lines.len()
            ),
            None => format!(
                "\n[Truncated from {} bytes / {} lines]",
                cleaned.len(),
                lines.len()
            ),
        };

        let bounded = if matches!(tool_name, "run_shell" | "run_terminal" | "terminal_output")
            && lines.len() > 85
        {
            // Keep first 25 + last 60 lines so errors and final exit summary are preserved.
            let head = lines[..25].join("\n");
            let tail = lines[lines.len().saturating_sub(60)..].join("\n");
            let mut combined = format!(
                "{head}\n... ({} lines omitted) ...\n{tail}",
                lines.len() - 85
            );
            if combined.len() > max_bytes {
                combined.truncate(max_bytes);
            }
            format!("{combined}{spill_note}")
        } else {
            let mut acc = String::with_capacity(max_bytes.min(cleaned.len()) + 160);
            for (idx, line) in lines.iter().enumerate() {
                if idx >= max_lines || acc.len() + line.len() + 1 > max_bytes {
                    break;
                }
                if !acc.is_empty() {
                    acc.push('\n');
                }
                acc.push_str(line);
            }
            format!("{acc}{spill_note}")
        };

        let saved_chars = cleaned.len().saturating_sub(bounded.len());
        let saved_tokens = (saved_chars as f64 / 3.7).round() as u64;
        (bounded, saved_tokens)
    }
}

/// Strip ANSI escape sequences and `\r` carriage-return progress bar spam.
pub fn strip_ansi_and_progress(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() || c == 'm' {
                        break;
                    }
                }
                continue;
            }
        } else if ch == '\r' && chars.peek() != Some(&'\n') {
            // Overwrite current line for progress bars
            if let Some(last_nl) = out.rfind('\n') {
                out.truncate(last_nl + 1);
            } else {
                out.clear();
            }
            continue;
        }
        out.push(ch);
    }
    out
}

pub fn read_spill_tool_spec() -> crate::llm::types::LlmTool {
    crate::llm::types::LlmTool {
        name: "read_spill".into(),
        description: "Read a line range from a full tool output saved to disk spill.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "start_line": { "type": "integer", "minimum": 1 },
                "end_line": { "type": "integer", "minimum": 1 }
            },
            "required": ["id"]
        }),
    }
}
