//! Streaming daemon events broadcast on the Event Bus and forwarded to all clients.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::config::{SwarmConfig, ThinkLevel};
use crate::permission::PermissionProfile;
use crate::plan::{
    PlanDocument, ShellRetryTelemetry, SubAgentPhase, VerificationGateResult, WaveState,
};
use crate::state::{AgentState, InputRequest};

/// Typed exit reason emitted by the main agent loop so silent early exits are impossible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoopExitReason {
    FinishTaskApproved,
    DirectAnswerComplete,
    MaxStepsReached {
        step: usize,
        limit: usize,
        #[serde(default)]
        remaining_items: Vec<String>,
    },
    MaxNudgesReached {
        nudges: u32,
        #[serde(default)]
        pending_items: Vec<String>,
    },
    EmptyResponseExhausted,
    StreamError {
        message: String,
    },
    StreamStallTimeout {
        timeout_secs: u64,
        #[serde(default)]
        had_active_tool_call: bool,
    },
    SoftCutExhausted {
        attempts: u32,
    },
    BudgetExceeded,
    ToolLoopAborted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    UserCancelled,
}

/// Execution status of a managed background/foreground terminal task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalTaskStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl TerminalTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// Metadata for a managed hidden terminal task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalTaskInfo {
    pub task_id: String,
    pub session_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_agent_id: Option<String>,
    pub command: String,
    pub cwd: String,
    pub status: TerminalTaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub duration_ms: u64,
    pub line_count: usize,
    pub is_background: bool,
}

/// One item in the agent's live session task checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChecklistItem {
    pub id: String,
    pub title: String,
    pub status: String,
}

/// Live `agent-brain` MCP connection status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrainMemoryStatus {
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

/// A single event on the global ordered stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Monotonic, daemon-wide sequence number (never reused, survives in SQLite).
    pub seq: u64,
    pub timestamp: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    pub event: DaemonEvent,
}

/// Every event type emitted by `fero-core`. Internally tagged by `"type"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    SessionCreated {
        session_id: Uuid,
        project_root: String,
        profile: PermissionProfile,
        #[serde(default)]
        session_kind: crate::interaction::SessionKind,
    },
    AgentStateChanged {
        agent_id: String,
        previous: AgentState,
        current: AgentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    TokenDelta {
        agent_id: String,
        delta: String,
    },
    ReasoningDelta {
        agent_id: String,
        delta: String,
    },
    UserMessage {
        agent_id: String,
        content: String,
    },
    MessageCompleted {
        agent_id: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completion_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total_tokens: Option<u64>,
    },
    ToolCallStarted {
        call_id: String,
        tool: String,
        #[serde(default)]
        args: Value,
    },
    ToolCallArgsDelta {
        session_id: Uuid,
        tool_call_id: String,
        tool_name: String,
        arguments_delta: String,
    },
    ToolCallFinished {
        call_id: String,
        tool: String,
        ok: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    InputRequested {
        request: InputRequest,
    },
    InputResolved {
        request_id: Uuid,
        session_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approved: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected_option: Option<String>,
        #[serde(default)]
        cancelled: bool,
    },
    CapabilityIndexUpdated {
        total: usize,
        skills: usize,
        python_tools: usize,
        mcp_tools: usize,
        slash_commands: usize,
        automations: usize,
        agent_md_path: String,
    },
    ProfileChanged {
        previous: PermissionProfile,
        current: PermissionProfile,
    },
    ModelChanged {
        provider: String,
        model: String,
        #[serde(default)]
        think_level: ThinkLevel,
    },
    TurnTelemetry {
        agent_id: String,
        provider: String,
        model: String,
        ttft_ms: u64,
        duration_ms: u64,
        prompt_tokens: u64,
        completion_tokens: u64,
        tokens_per_sec: f64,
    },
    BlackboardUpdated {
        session_id: Uuid,
        key: String,
        agent_id: String,
    },
    SnapshotCreated {
        snapshot_id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
        reason: String,
    },
    AutomationTriggered {
        automation: String,
        trigger: String,
    },
    BudgetWarning {
        automation: String,
        used_today: u64,
        budget: u64,
    },
    SubagentSpawned {
        run_id: String,
        agent_id: String,
        role: String,
        task_name: String,
        provider: String,
        model: String,
        isolation: String,
        depth: u32,
        #[serde(default)]
        preloaded_skills: Vec<String>,
    },
    SubagentStatusChanged {
        run_id: String,
        agent_id: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    SubagentTokenDelta {
        run_id: String,
        agent_id: String,
        delta: String,
    },
    SubagentReasoningDelta {
        run_id: String,
        agent_id: String,
        delta: String,
    },
    SubagentToolCallStarted {
        run_id: String,
        agent_id: String,
        call_id: String,
        tool: String,
        #[serde(default)]
        args: Value,
    },
    SubagentToolCallFinished {
        run_id: String,
        agent_id: String,
        call_id: String,
        tool: String,
        ok: bool,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    SubagentFailover {
        run_id: String,
        agent_id: String,
        from_provider: String,
        from_model: String,
        to_provider: String,
        to_model: String,
        reason: String,
        tier: u8,
    },
    SubagentMailboxMessage {
        run_id: String,
        from_agent: String,
        to_agent: String,
        subject: String,
        body: String,
    },
    SubagentCompleted {
        run_id: String,
        agent_id: String,
        role: String,
        status: String,
        summary: String,
        tokens_used: u64,
        duration_ms: u64,
        #[serde(default)]
        changed_files: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    SwarmConfigChanged {
        config: SwarmConfig,
    },
    ConfigChanged {
        scope: String,
        #[serde(default)]
        sections: Vec<String>,
    },
    TerminalTaskStarted {
        session_id: Uuid,
        task: TerminalTaskInfo,
    },
    TerminalOutputDelta {
        session_id: Uuid,
        task_id: String,
        start_line: usize,
        lines: Vec<String>,
        stream: String,
    },
    TerminalTaskFinished {
        session_id: Uuid,
        task_id: String,
        status: TerminalTaskStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        duration_ms: u64,
    },
    TaskChecklistUpdated {
        session_id: Uuid,
        items: Vec<TaskChecklistItem>,
    },
    PlanUpdated {
        session_id: Uuid,
        plan: PlanDocument,
    },
    VerificationGateEvaluated {
        session_id: Uuid,
        result: VerificationGateResult,
    },
    LoopBreakerTriggered {
        session_id: Uuid,
        turn: usize,
        stream_kind: String,
        reason: String,
        attempt: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switched_to_provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switched_to_model: Option<String>,
    },
    CompletionNudge {
        session_id: Uuid,
        nudge_count: u32,
        max_nudges: u32,
        reason: String,
    },
    WorkerToolAborted {
        session_id: Uuid,
        run_id: String,
        agent_id: String,
        call_id: String,
        tool: String,
        reason: String,
    },
    LoopExited {
        session_id: Uuid,
        reason: LoopExitReason,
    },
    WaveStateChanged {
        session_id: Uuid,
        run_id: String,
        wave: WaveState,
    },
    SubagentPhaseChanged {
        session_id: Uuid,
        run_id: String,
        agent_id: String,
        wave_index: u32,
        phase: SubAgentPhase,
        started_at_ms: i64,
        llm_wait_ms: u64,
        tool_exec_ms: u64,
    },
    ShellRetryObserved {
        session_id: Uuid,
        agent_id: String,
        telemetry: ShellRetryTelemetry,
    },
    TaskTimerUpdated {
        session_id: Uuid,
        started_at_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_secs: Option<u64>,
    },
    BrowserStateChanged {
        active: bool,
        url: String,
        title: String,
        paused_by_user: bool,
        headless: bool,
        console_error_count: usize,
        network_error_count: usize,
    },
    BrowserFrame {
        jpeg_base64: String,
        url: String,
        title: String,
        width: u32,
        height: u32,
        cursor_x: f64,
        cursor_y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_label: Option<String>,
    },
    BrowserConsoleEvent {
        level: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        timestamp_ms: i64,
    },
    BrowserNetworkEvent {
        method: String,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
        failed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_text: Option<String>,
        timestamp_ms: i64,
    },
    VoiceSpeechStarted {
        session_id: Uuid,
        turn_id: String,
    },
    VoiceAudioChunk {
        session_id: Uuid,
        turn_id: String,
        sentence_index: usize,
        text: String,
        mime_type: String,
        audio_base64: String,
    },
    VoiceSpeechEnded {
        session_id: Uuid,
        turn_id: String,
        sentence_count: usize,
    },
    VoicePlaybackStopped {
        session_id: Uuid,
        reason: String,
    },
    VoiceConfigChanged {
        config: crate::voice::VoiceConfig,
    },
    VoiceError {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<Uuid>,
        stage: String,
        message: String,
    },
    VoiceTranscriptIgnored {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<Uuid>,
        reason: String,
    },
    VoiceInterrupted {
        session_id: Uuid,
        reason: String,
        stop_only: bool,
    },
    InteractionCursorUpdate {
        agent_id: String,
        agent_label: String,
        #[serde(default)]
        display_name: String,
        accent_color: String,
        #[serde(default)]
        color_hex: String,
        x: f64,
        y: f64,
        clicking: bool,
        state: crate::interaction::InteractionState,
    },
    InteractionAnnotationUpsert {
        id: String,
        agent_id: String,
        #[serde(default)]
        display_name: String,
        kind: crate::interaction::AnnotationKind,
        rect: crate::interaction::InteractionRect,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        accent_color: String,
        #[serde(default)]
        color_hex: String,
        ttl_ms: u64,
    },
    InteractionAnnotationClear {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
    },
    InteractionLeaseChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder_agent_id: Option<String>,
        #[serde(default)]
        queued_agents: Vec<String>,
    },
    InteractionRosterUpdated {
        agents: Vec<crate::interaction::AgentIdentity>,
    },
    InteractionConfirmRequired {
        action_id: String,
        agent_id: String,
        summary: String,
        countdown_secs: u64,
    },
    InteractionEmergencyTakeover {
        reason: crate::interaction::EmergencyTakeoverReason,
    },
    InteractionStateChanged {
        enabled: bool,
        mode: crate::interaction::InteractionMode,
        state: crate::interaction::InteractionState,
    },
    VoiceMicFocusChanged {
        owner_window: String,
    },
    ContextTelemetryUpdated {
        agent_id: String,
        telemetry: crate::context::TokenTelemetry,
    },
    ContextHardReset {
        agent_id: String,
        before_tokens: u64,
        after_tokens: u64,
    },
    LogEntry {
        level: String,
        message: String,
    },
}

impl DaemonEvent {
    /// Snake-case event type string, matching the serialized `"type"` tag and `events.event_type`.
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::SessionCreated { .. } => "session_created",
            Self::AgentStateChanged { .. } => "agent_state_changed",
            Self::TokenDelta { .. } => "token_delta",
            Self::ReasoningDelta { .. } => "reasoning_delta",
            Self::UserMessage { .. } => "user_message",
            Self::MessageCompleted { .. } => "message_completed",
            Self::ToolCallStarted { .. } => "tool_call_started",
            Self::ToolCallArgsDelta { .. } => "tool_call_args_delta",
            Self::ToolCallFinished { .. } => "tool_call_finished",
            Self::InputRequested { .. } => "input_requested",
            Self::InputResolved { .. } => "input_resolved",
            Self::CapabilityIndexUpdated { .. } => "capability_index_updated",
            Self::ProfileChanged { .. } => "profile_changed",
            Self::ModelChanged { .. } => "model_changed",
            Self::TurnTelemetry { .. } => "turn_telemetry",
            Self::BlackboardUpdated { .. } => "blackboard_updated",
            Self::SnapshotCreated { .. } => "snapshot_created",
            Self::AutomationTriggered { .. } => "automation_triggered",
            Self::BudgetWarning { .. } => "budget_warning",
            Self::SubagentSpawned { .. } => "subagent_spawned",
            Self::SubagentStatusChanged { .. } => "subagent_status_changed",
            Self::SubagentTokenDelta { .. } => "subagent_token_delta",
            Self::SubagentReasoningDelta { .. } => "subagent_reasoning_delta",
            Self::SubagentToolCallStarted { .. } => "subagent_tool_call_started",
            Self::SubagentToolCallFinished { .. } => "subagent_tool_call_finished",
            Self::SubagentFailover { .. } => "subagent_failover",
            Self::SubagentMailboxMessage { .. } => "subagent_mailbox_message",
            Self::SubagentCompleted { .. } => "subagent_completed",
            Self::SwarmConfigChanged { .. } => "swarm_config_changed",
            Self::ConfigChanged { .. } => "config_changed",
            Self::TerminalTaskStarted { .. } => "terminal_task_started",
            Self::TerminalOutputDelta { .. } => "terminal_output_delta",
            Self::TerminalTaskFinished { .. } => "terminal_task_finished",
            Self::TaskChecklistUpdated { .. } => "task_checklist_updated",
            Self::PlanUpdated { .. } => "plan_updated",
            Self::VerificationGateEvaluated { .. } => "verification_gate_evaluated",
            Self::LoopBreakerTriggered { .. } => "loop_breaker_triggered",
            Self::CompletionNudge { .. } => "completion_nudge",
            Self::WorkerToolAborted { .. } => "worker_tool_aborted",
            Self::LoopExited { .. } => "loop_exited",
            Self::WaveStateChanged { .. } => "wave_state_changed",
            Self::SubagentPhaseChanged { .. } => "subagent_phase_changed",
            Self::ShellRetryObserved { .. } => "shell_retry_observed",
            Self::TaskTimerUpdated { .. } => "task_timer_updated",
            Self::BrowserStateChanged { .. } => "browser_state_changed",
            Self::BrowserFrame { .. } => "browser_frame",
            Self::BrowserConsoleEvent { .. } => "browser_console_event",
            Self::BrowserNetworkEvent { .. } => "browser_network_event",
            Self::VoiceSpeechStarted { .. } => "voice_speech_started",
            Self::VoiceAudioChunk { .. } => "voice_audio_chunk",
            Self::VoiceSpeechEnded { .. } => "voice_speech_ended",
            Self::VoicePlaybackStopped { .. } => "voice_playback_stopped",
            Self::VoiceConfigChanged { .. } => "voice_config_changed",
            Self::VoiceError { .. } => "voice_error",
            Self::VoiceTranscriptIgnored { .. } => "voice_transcript_ignored",
            Self::VoiceInterrupted { .. } => "voice_interrupted",
            Self::InteractionCursorUpdate { .. } => "interaction_cursor_update",
            Self::InteractionAnnotationUpsert { .. } => "interaction_annotation_upsert",
            Self::InteractionAnnotationClear { .. } => "interaction_annotation_clear",
            Self::InteractionLeaseChanged { .. } => "interaction_lease_changed",
            Self::InteractionRosterUpdated { .. } => "interaction_roster_updated",
            Self::InteractionConfirmRequired { .. } => "interaction_confirm_required",
            Self::InteractionEmergencyTakeover { .. } => "interaction_emergency_takeover",
            Self::InteractionStateChanged { .. } => "interaction_state_changed",
            Self::VoiceMicFocusChanged { .. } => "voice_mic_focus_changed",
            Self::ContextTelemetryUpdated { .. } => "context_telemetry_updated",
            Self::ContextHardReset { .. } => "context_hard_reset",
            Self::LogEntry { .. } => "log_entry",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_serializes_with_internal_type_tag() {
        let ev = DaemonEvent::ToolCallFinished {
            call_id: "c1".into(),
            tool: "echo_inspector".into(),
            ok: true,
            duration_ms: 12,
            output: Some(serde_json::json!({"echo": 1})),
            error: None,
        };
        let value = serde_json::to_value(&ev).expect("serialize");
        assert_eq!(value["type"], "tool_call_finished");
        let back: DaemonEvent = serde_json::from_value(value).expect("deserialize");
        assert_eq!(back, ev);
    }

    #[test]
    fn envelope_roundtrips() {
        let env = EventEnvelope {
            seq: 7,
            timestamp: Utc::now(),
            session_id: None,
            event: DaemonEvent::LogEntry {
                level: "info".into(),
                message: "hello".into(),
            },
        };
        let json = serde_json::to_string(&env).expect("serialize");
        let back: EventEnvelope = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, env);
    }
}
