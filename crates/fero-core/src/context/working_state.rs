//! Layer 6: Externalized Disk State (`WorkingStateCard`), Compact Symbolic `RepoMap`,
//! and Hard Context Reset (`perform_hard_reset`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::llm::types::LlmMessage;

/// Compact (<600 token) deterministic working memory persisted at `.fero/sessions/<id>/state.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkingStateCard {
    pub active_goal: String,
    pub plan_status: String,
    pub modified_files: Vec<String>,
    pub latest_verification: String,
    pub active_decisions: Vec<String>,
}

impl WorkingStateCard {
    pub fn state_path(fero_dir: &Path, session_id: Uuid) -> PathBuf {
        fero_dir
            .join("sessions")
            .join(session_id.to_string())
            .join("state.json")
    }

    pub fn save(&self, fero_dir: &Path, session_id: Uuid) {
        let path = Self::state_path(fero_dir, session_id);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn load(fero_dir: &Path, session_id: Uuid) -> Option<Self> {
        let path = Self::state_path(fero_dir, session_id);
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn format_compact(&self) -> String {
        let mut lines = Vec::new();
        lines.push("[WorkingStateCard]".to_string());
        if !self.active_goal.is_empty() {
            lines.push(format!("Goal: {}", self.active_goal));
        }
        if !self.plan_status.is_empty() {
            lines.push(format!("Plan: {}", self.plan_status));
        }
        if !self.modified_files.is_empty() {
            let files: Vec<&str> = self
                .modified_files
                .iter()
                .take(15)
                .map(String::as_str)
                .collect();
            lines.push(format!("Modified: {}", files.join(", ")));
        }
        if !self.latest_verification.is_empty() {
            lines.push(format!("Verification: {}", self.latest_verification));
        }
        if !self.active_decisions.is_empty() {
            for d in self.active_decisions.iter().take(5) {
                lines.push(format!("- {d}"));
            }
        }
        let joined = lines.join("\n");
        if joined.len() > 2100 {
            let mut clipped: String = joined.chars().take(2097).collect();
            clipped.push_str("...");
            clipped
        } else {
            joined
        }
    }
}

/// Build a compact (<1200 token) symbolic RepoMap summary from workspace source files.
pub fn build_compact_repo_map(workspace_root: &Path, max_chars: usize) -> String {
    let mut entries = Vec::new();
    collect_source_files(workspace_root, workspace_root, &mut entries, 0, 4);
    entries.sort();
    let mut out = String::from("[RepoMap]\n");
    for rel in entries.into_iter().take(60) {
        if out.len() + rel.len() + 2 > max_chars.min(4400) {
            break;
        }
        out.push_str("- ");
        out.push_str(&rel);
        out.push('\n');
    }
    out
}

fn collect_source_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<String>,
    depth: usize,
    max_depth: usize,
) {
    if depth > max_depth || out.len() >= 120 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            ".git" | ".fero" | ".agent" | "target" | "node_modules" | "dist" | ".venv"
        ) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_source_files(root, &path, out, depth + 1, max_depth);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// Perform a clean Hard Context Reset:
/// Persist `WorkingStateCard` to disk, keep only `[WorkingStateCard]` + last `keep_recent_msgs`
/// messages (starting cleanly on a non-orphan message boundary), and return `(kept_messages, true)`.
pub fn perform_hard_reset(
    messages: Vec<LlmMessage>,
    card: &WorkingStateCard,
    fero_dir: &Path,
    session_id: Uuid,
    keep_recent_turns: usize,
) -> Vec<LlmMessage> {
    card.save(fero_dir, session_id);

    // Find start index covering the last `keep_recent_turns` user/assistant exchanges.
    let keep_count = keep_recent_turns.clamp(2, 6);
    let mut assistant_seen = 0usize;
    let mut cut_idx = 0usize;
    for (idx, msg) in messages.iter().enumerate().rev() {
        if msg.role == "assistant" {
            assistant_seen += 1;
            if assistant_seen >= keep_count {
                cut_idx = idx;
                break;
            }
        }
    }
    // Never start directly on a `tool` role message (would orphan its tool_call_id).
    while cut_idx < messages.len() && messages[cut_idx].role == "tool" {
        cut_idx += 1;
    }

    let mut reset = Vec::with_capacity(messages.len().saturating_sub(cut_idx) + 2);
    reset.push(LlmMessage::text("system", card.format_compact()));
    if cut_idx < messages.len() {
        reset.extend_from_slice(&messages[cut_idx..]);
    }
    reset
}
