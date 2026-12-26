//! Layer 7: Clean Sub-Agent Input/Output Isolation (`HandoffPacket` <-> `SubAgentReport`).

use fero_protocol::{ContextProfile, HandoffPacket, SubAgentReport, ThinkingMode};

/// Build a bounded `HandoffPacket` (<= 1500 tokens default, <= 4000 tokens in Extended/MaxRecall)
/// without copying raw parent conversation history.
pub fn build_handoff_packet(
    goal: &str,
    contract_summary: Option<String>,
    relevant_files: Vec<String>,
    constraints: Vec<String>,
    thinking_mode: ThinkingMode,
    context_profile: ContextProfile,
    spill_refs: Vec<String>,
) -> HandoffPacket {
    let max_chars = match context_profile {
        ContextProfile::Extended | ContextProfile::MaxRecall => 14_000,
        _ => 5_200,
    };
    let clipped_goal = if goal.len() > max_chars / 2 {
        goal.chars().take(max_chars / 2).collect()
    } else {
        goal.to_string()
    };
    let clipped_contract = contract_summary.map(|c| {
        if c.len() > max_chars / 3 {
            c.chars().take(max_chars / 3).collect()
        } else {
            c
        }
    });

    HandoffPacket {
        goal: clipped_goal,
        contract_summary: clipped_contract,
        relevant_files: relevant_files.into_iter().take(24).collect(),
        constraints: constraints.into_iter().take(12).collect(),
        thinking_mode,
        context_profile,
        spill_refs: spill_refs.into_iter().take(10).collect(),
    }
}

pub fn format_handoff_section(packet: &HandoffPacket) -> String {
    let mut out = String::from("## Task Handoff Packet\n");
    out.push_str(&format!("Goal: {}\n", packet.goal));
    if let Some(ref c) = packet.contract_summary {
        out.push_str(&format!("Contract: {c}\n"));
    }
    if !packet.relevant_files.is_empty() {
        out.push_str(&format!(
            "Relevant Files: {}\n",
            packet.relevant_files.join(", ")
        ));
    }
    if !packet.constraints.is_empty() {
        out.push_str(&format!("Constraints: {}\n", packet.constraints.join("; ")));
    }
    if !packet.spill_refs.is_empty() {
        out.push_str(&format!(
            "Spill References (use `read_spill`): {}\n",
            packet.spill_refs.join(", ")
        ));
    }
    out
}

pub struct SubAgentReportInput {
    pub status: String,
    pub summary: String,
    pub changed_files: Vec<String>,
    pub verification_status: String,
    pub open_issues: Vec<String>,
    pub spill_refs: Vec<String>,
    pub active_context_tokens: u64,
    pub cumulative_tokens: u64,
    pub thinking_mode: ThinkingMode,
    pub exit_reason: Option<String>,
}

pub fn build_subagent_report(input: SubAgentReportInput) -> SubAgentReport {
    SubAgentReport {
        status: input.status,
        summary: input.summary,
        changed_files: input.changed_files,
        verification_status: input.verification_status,
        open_issues: input.open_issues,
        spill_refs: input.spill_refs,
        active_context_tokens: input.active_context_tokens,
        cumulative_tokens: input.cumulative_tokens,
        thinking_mode: input.thinking_mode,
        exit_reason: input.exit_reason,
    }
}
