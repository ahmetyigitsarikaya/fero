//! Layer 2: Deterministic Prefix Caching (Immutable System Prefix + Volatile Ephemeral Tail).
//!
//! `messages[0]` / `system` stays byte-for-byte identical across all turns in a session
//! (no timestamps, no random IDs, no turn counters, no changing file lists).
//! Dynamic runtime state (cwd, git summary, interaction mode, WorkingStateCard, tool micro-index)
//! is injected in a single ephemeral volatile block replaced on every request.

use fero_protocol::{InteractionMode, SessionKind};

use crate::llm::types::LlmMessage;

/// Build the immutable, byte-for-byte deterministic system prefix for a session.
/// Excludes unused module instructions (e.g. FeroInteraction rules in `MainWorkspace`).
pub fn build_immutable_system_prefix(
    session_kind: &SessionKind,
    custom_instructions: Option<&str>,
) -> String {
    let mut out = String::with_capacity(1024);
    match session_kind {
        SessionKind::InteractionApp => {
            out.push_str(
                "You are FeroInteraction Desktop Agent. Act directly via `fi_*` desktop tools (`fi_claim_identity`, `fi_list_windows`, `fi_inspect_ui`, `fi_capture_screen`, `fi_annotate`, `fi_click`, `fi_type`, `fi_hotkey`, `fi_scroll`).\n\
                 Rules:\n\
                 1. Claim a short 1-word identity via `fi_claim_identity` first.\n\
                 2. Inspect windows/UI with `fi_list_windows` -> `fi_inspect_ui` before acting.\n\
                 3. Use `enable_tool_group` if you need extra tool groups (browser, mcp, skills).\n\
                 4. Be concise and factual.",
            );
        }
        SessionKind::MainWorkspace | SessionKind::CustomIntegration(_) => {
            out.push_str(
                "You are Fero, a precision local-first engineering agent.\n\
                 Rules:\n\
                 1. Tool-First: inspect files/symbols before editing; verify changes with commands before concluding.\n\
                 2. Never fabricate file paths, symbol names, or command outputs.\n\
                 3. Use `enable_tool_group` when you need optional tool groups (browser, mcp, skills).\n\
                 4. Use `read_spill` to inspect full details of any truncated tool output.\n\
                 5. Call `finish_task` when multi-step edits or plans are verified complete.",
            );
        }
    }
    if let Some(extra) = custom_instructions.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str("\n\n");
        out.push_str(extra);
    }
    out
}

/// Build the single volatile ephemeral tail block replaced in-place before each LLM call.
pub fn build_volatile_tail(
    workspace_root: &str,
    interaction_mode: Option<InteractionMode>,
    working_state_summary: Option<&str>,
    deferred_tools_index: Option<&str>,
    skill_catalog_line: Option<&str>,
    suggested_skills_line: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    lines.push("[Volatile Runtime Context — Ephemeral]".to_string());
    lines.push(format!("Workspace: {workspace_root}"));
    if let Some(mode) = interaction_mode {
        lines.push(format!("Desktop Mode: {mode:?}"));
    }
    if let Some(idx) = deferred_tools_index
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(idx.to_string());
    }
    if let Some(cat) = skill_catalog_line.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(cat.to_string());
    }
    if let Some(sug) = suggested_skills_line
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(sug.to_string());
    }
    if let Some(card) = working_state_summary
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(card.to_string());
    }
    lines.join("\n")
}

/// Replace any prior volatile tail message and attach the fresh one right before the
/// latest user/tool message so KV cache prefix stays intact and volatile blocks never accumulate.
pub fn upsert_volatile_tail(messages: &mut Vec<LlmMessage>, volatile_block: &str) {
    const MARKER: &str = "[Volatile Runtime Context — Ephemeral]";
    messages.retain(|m| {
        !(m.role == "system"
            && m.content
                .as_deref()
                .map(|c| c.starts_with(MARKER))
                .unwrap_or(false))
    });
    if volatile_block.trim().is_empty() {
        return;
    }
    // Insert right before the last message (or at end if empty) so conversation prefix stays stable.
    let insert_pos = messages.len().saturating_sub(1);
    messages.insert(insert_pos, LlmMessage::text("system", volatile_block));
}
