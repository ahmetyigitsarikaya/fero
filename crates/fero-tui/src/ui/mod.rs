//! Ratatui TUI state, event reducer, slash-command parser, and input handling.

pub mod modal;
pub mod widgets;

use std::collections::VecDeque;

use fero_protocol::{AgentState, DaemonEvent, InputKind, InputRequest};
use serde_json::Value;

/// Execution status of a rendered tool call card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCallStatus {
    Running,
    Ok,
    Denied,
    Err,
}

/// One visual block in the main conversation stream viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamItem {
    UserMessage {
        text: String,
    },
    AssistantMessage {
        text: String,
        reasoning: String,
        streaming: bool,
    },
    SystemNotice {
        level: String,
        text: String,
    },
    ToolCall {
        call_id: String,
        tool: String,
        args_preview: String,
        status: ToolCallStatus,
        duration_ms: Option<u64>,
        error: Option<String>,
    },
}

/// Active HITL modal state (permission approval or clarification question).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalState {
    pub request: InputRequest,
    pub selected_idx: usize,
    pub freeform: String,
    pub deny_feedback_mode: bool,
}

impl ModalState {
    pub fn new(request: InputRequest) -> Self {
        Self {
            request,
            selected_idx: 0,
            freeform: String::new(),
            deny_feedback_mode: false,
        }
    }

    pub fn is_permission(&self) -> bool {
        matches!(self.request.kind, InputKind::PermissionApproval { .. })
    }

    pub fn option_count(&self) -> usize {
        match &self.request.kind {
            InputKind::ClarificationQuestion { options, .. } => options.len(),
            InputKind::PermissionApproval { .. } => 0,
        }
    }

    pub fn allows_freeform(&self) -> bool {
        match &self.request.kind {
            InputKind::ClarificationQuestion { allow_freeform, .. } => *allow_freeform,
            InputKind::PermissionApproval { .. } => false,
        }
    }

    pub fn select_prev(&mut self) {
        let count = self.option_count();
        if count > 0 {
            self.selected_idx = self.selected_idx.saturating_sub(1);
        }
    }

    pub fn select_next(&mut self) {
        let count = self.option_count();
        if count > 0 && self.selected_idx + 1 < count {
            self.selected_idx += 1;
        }
    }
}

/// One selectable row in the interactive `/model` picker modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPickerEntry {
    pub provider: String,
    pub model: String,
    pub kind: String,
    pub active: bool,
    pub has_api_key: bool,
    pub context_window: Option<u32>,
}

/// Interactive searchable `/model` picker modal state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPickerState {
    pub query: String,
    pub items: Vec<ModelPickerEntry>,
    pub selected_idx: usize,
}

impl ModelPickerState {
    pub fn new(items: Vec<ModelPickerEntry>) -> Self {
        let selected_idx = items.iter().position(|i| i.active).unwrap_or(0);
        Self {
            query: String::new(),
            items,
            selected_idx,
        }
    }

    pub fn filtered(&self) -> Vec<&ModelPickerEntry> {
        let q = self.query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.items.iter().collect();
        }
        self.items
            .iter()
            .filter(|i| {
                i.provider.to_ascii_lowercase().contains(&q)
                    || i.model.to_ascii_lowercase().contains(&q)
                    || i.kind.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn select_prev(&mut self) {
        self.selected_idx = self.selected_idx.saturating_sub(1);
    }

    pub fn select_next(&mut self) {
        let count = self.filtered().len();
        if count > 0 && self.selected_idx + 1 < count {
            self.selected_idx += 1;
        }
    }

    pub fn selected_entry(&self) -> Option<&ModelPickerEntry> {
        let list = self.filtered();
        list.get(self.selected_idx).copied()
    }
}

/// Parsed slash command from the input bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCommand {
    Help,
    Model,
    Provider { sub: Option<String> },
    Think { level: Option<String> },
    Logs { level: Option<String> },
    Skills { query: Option<String> },
    Skill { name: String },
    Map { path: Option<String> },
    Mcp,
    Projects,
    ProjectAdd { name: Option<String> },
    OpenProject { name_or_id: String },
    Agents,
    Swarm { sub: Option<String> },
    Worktrees,
    Automations,
    TriggerAutomation { name: String },
    Profile { profile: String },
    Snapshots,
    Rollback { id: String },
    Compact,
    NewSession,
    Cancel,
    Clear,
    Quit,
    Unknown(String),
}

/// Parse a slash command string (returns `None` for normal prompts).
pub fn parse_slash_command(input: &str) -> Option<SlashCommand> {
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let rest = parts.next().map(str::trim).filter(|s| !s.is_empty());

    Some(match cmd {
        "/help" | "/h" => SlashCommand::Help,
        "/model" | "/models" => SlashCommand::Model,
        "/provider" | "/providers" => SlashCommand::Provider {
            sub: rest.map(str::to_string),
        },
        "/think" => SlashCommand::Think {
            level: rest.map(str::to_lowercase),
        },
        "/logs" => SlashCommand::Logs {
            level: rest.map(str::to_lowercase),
        },
        "/skills" => SlashCommand::Skills {
            query: rest.map(str::to_string),
        },
        "/skill" => match rest {
            Some(name) => SlashCommand::Skill {
                name: name.to_string(),
            },
            None => SlashCommand::Unknown("usage: /skill <name>".into()),
        },
        "/map" => SlashCommand::Map {
            path: rest.map(str::to_string),
        },
        "/mcp" => SlashCommand::Mcp,
        "/projects" => SlashCommand::Projects,
        "/project" => {
            if let Some(arg) = rest {
                if let Some(alias) = arg.strip_prefix("add").map(str::trim) {
                    SlashCommand::ProjectAdd {
                        name: if alias.is_empty() {
                            None
                        } else {
                            Some(alias.to_string())
                        },
                    }
                } else {
                    SlashCommand::Unknown("usage: /project add [name]".into())
                }
            } else {
                SlashCommand::Projects
            }
        }
        "/open" => match rest {
            Some(name_or_id) => SlashCommand::OpenProject {
                name_or_id: name_or_id.to_string(),
            },
            None => SlashCommand::Unknown("usage: /open <name_or_id>".into()),
        },
        "/agents" => SlashCommand::Agents,
        "/swarm" => SlashCommand::Swarm {
            sub: rest.map(str::to_string),
        },
        "/worktrees" => SlashCommand::Worktrees,
        "/automations" => SlashCommand::Automations,
        "/trigger" => match rest {
            Some(name) => SlashCommand::TriggerAutomation {
                name: name.to_string(),
            },
            None => SlashCommand::Unknown("usage: /trigger <name>".into()),
        },
        "/profile" => match rest {
            Some(p) => SlashCommand::Profile {
                profile: p.to_lowercase(),
            },
            None => SlashCommand::Unknown("usage: /profile <safe|dev|turbo>".into()),
        },
        "/snapshots" => SlashCommand::Snapshots,
        "/rollback" => match rest {
            Some(id) => SlashCommand::Rollback { id: id.to_string() },
            None => SlashCommand::Unknown("usage: /rollback <snapshot_id>".into()),
        },
        "/compact" => SlashCommand::Compact,
        "/new" => SlashCommand::NewSession,
        "/cancel" => SlashCommand::Cancel,
        "/clear" => SlashCommand::Clear,
        "/quit" | "/exit" | "/q" => SlashCommand::Quit,
        other => SlashCommand::Unknown(format!("unknown command: {other} (try /help)")),
    })
}

/// Full interactive TUI application state (pure reducer, unit-testable without a TTY).
#[derive(Debug, Clone)]
pub struct App {
    pub running: bool,
    pub connected: bool,
    pub profile: String,
    pub project_name: String,
    pub provider: String,
    pub model: String,
    pub think_level: String,
    pub last_ttft_ms: Option<u64>,
    pub last_tok_per_sec: Option<f64>,
    pub capability_count: usize,
    pub tokens_used: u64,
    pub max_tokens: u64,
    pub session_id: Option<String>,
    pub agent_state: AgentState,
    pub items: Vec<StreamItem>,
    pub scroll_offset: u16,
    pub last_max_scroll: std::cell::Cell<u16>,
    pub auto_follow: bool,
    pub input: String,
    pub cursor: usize,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub modal: Option<ModalState>,
    pub model_picker: Option<ModelPickerState>,
    pub pending_queue: VecDeque<InputRequest>,
    pub spinner_tick: usize,
}

impl Default for App {
    fn default() -> Self {
        Self {
            running: true,
            connected: false,
            profile: "dev".into(),
            project_name: "workspace".into(),
            provider: "mock".into(),
            model: "mock-echo-1".into(),
            think_level: "off".into(),
            last_ttft_ms: None,
            last_tok_per_sec: None,
            capability_count: 0,
            tokens_used: 0,
            max_tokens: 32768,
            session_id: None,
            agent_state: AgentState::Idle,
            items: vec![StreamItem::SystemNotice {
                level: "info".into(),
                text: "Connected to Fero daemon. Type a prompt or /help for commands.".into(),
            }],
            scroll_offset: 0,
            last_max_scroll: std::cell::Cell::new(0),
            auto_follow: true,
            input: String::new(),
            cursor: 0,
            history: Vec::new(),
            history_idx: None,
            modal: None,
            model_picker: None,
            pending_queue: VecDeque::new(),
            spinner_tick: 0,
        }
    }
}

impl App {
    pub fn tick(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
    }

    pub fn is_agent_busy(&self) -> bool {
        matches!(
            self.agent_state,
            AgentState::Planning
                | AgentState::Running
                | AgentState::WaitingForUser
                | AgentState::Resumed
        )
    }

    pub fn session_short_id(&self) -> String {
        self.session_id
            .as_deref()
            .map(|s| s.chars().take(8).collect())
            .unwrap_or_else(|| "--------".into())
    }

    pub fn push_user_message(&mut self, text: String) {
        self.tokens_used = self
            .tokens_used
            .saturating_add((text.len() / 4).max(1) as u64);
        self.items.push(StreamItem::UserMessage { text });
        self.auto_follow = true;
    }

    pub fn push_system_notice(&mut self, level: &str, text: String) {
        self.items.push(StreamItem::SystemNotice {
            level: level.to_string(),
            text,
        });
        self.auto_follow = true;
    }

    pub fn clear_stream(&mut self) {
        self.items.clear();
        self.scroll_offset = 0;
        self.auto_follow = true;
    }

    pub fn scroll_up(&mut self, lines: u16) {
        if self.auto_follow {
            self.scroll_offset = self.last_max_scroll.get();
            self.auto_follow = false;
        }
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
    }

    pub fn scroll_down(&mut self, lines: u16) {
        let max_scroll = self.last_max_scroll.get();
        self.scroll_offset = self.scroll_offset.saturating_add(lines).min(max_scroll);
        if self.scroll_offset >= max_scroll {
            self.auto_follow = true;
        }
    }

    pub fn jump_to_bottom(&mut self) {
        self.auto_follow = true;
    }

    /// Enqueue or immediately open a HITL modal for an `InputRequest`.
    pub fn open_or_queue_modal(&mut self, req: InputRequest) {
        if self.modal.is_none() {
            self.modal = Some(ModalState::new(req));
        } else if !self
            .pending_queue
            .iter()
            .any(|r| r.request_id == req.request_id)
        {
            self.pending_queue.push_back(req);
        }
    }

    /// Close the active modal and pop the next queued request if any.
    pub fn close_modal(&mut self) {
        self.modal = self.pending_queue.pop_front().map(ModalState::new);
    }

    /// Apply a live `DaemonEvent` to update the TUI state deterministically.
    pub fn apply_event(&mut self, event: DaemonEvent) {
        match event {
            DaemonEvent::SessionCreated {
                session_id,
                profile,
                ..
            } => {
                self.session_id = Some(session_id.to_string());
                self.profile = profile.as_str().to_string();
            }
            DaemonEvent::AgentStateChanged {
                current, reason, ..
            } => {
                self.agent_state = current;
                if matches!(
                    current,
                    AgentState::Completed | AgentState::Failed | AgentState::Cancelled
                ) {
                    if let Some(StreamItem::AssistantMessage { streaming, .. }) =
                        self.items.last_mut()
                    {
                        *streaming = false;
                    }
                }
                if let Some(reason) = reason {
                    if matches!(current, AgentState::Failed | AgentState::Cancelled) {
                        self.push_system_notice("warn", format!("{current}: {reason}"));
                    }
                }
            }
            DaemonEvent::TokenDelta { delta, .. } => {
                self.tokens_used = self
                    .tokens_used
                    .saturating_add((delta.len() / 4).max(1) as u64);
                if let Some(StreamItem::AssistantMessage {
                    text, streaming, ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        text.push_str(&delta);
                        return;
                    }
                }
                self.items.push(StreamItem::AssistantMessage {
                    text: delta,
                    reasoning: String::new(),
                    streaming: true,
                });
            }
            DaemonEvent::ReasoningDelta { delta, .. } => {
                if let Some(StreamItem::AssistantMessage {
                    reasoning,
                    streaming,
                    ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        reasoning.push_str(&delta);
                        return;
                    }
                }
                self.items.push(StreamItem::AssistantMessage {
                    text: String::new(),
                    reasoning: delta,
                    streaming: true,
                });
            }
            DaemonEvent::MessageCompleted { message, .. } => {
                if let Some(StreamItem::AssistantMessage {
                    text, streaming, ..
                }) = self.items.last_mut()
                {
                    if *streaming {
                        if text.is_empty() {
                            *text = message;
                        }
                        *streaming = false;
                        return;
                    }
                }
                if !message.is_empty() {
                    self.items.push(StreamItem::AssistantMessage {
                        text: message,
                        reasoning: String::new(),
                        streaming: false,
                    });
                }
            }
            DaemonEvent::ModelChanged {
                provider,
                model,
                think_level,
            } => {
                self.provider = provider.clone();
                self.model = model.clone();
                self.think_level = think_level.as_str().to_string();
                self.push_system_notice(
                    "info",
                    format!(
                        "Active model: {provider}/{model} [THINK: {}]",
                        self.think_level.to_uppercase()
                    ),
                );
            }
            DaemonEvent::TurnTelemetry {
                ttft_ms,
                tokens_per_sec,
                prompt_tokens,
                completion_tokens,
                ..
            } => {
                self.last_ttft_ms = Some(ttft_ms);
                self.last_tok_per_sec = Some(tokens_per_sec);
                if prompt_tokens > 0 || completion_tokens > 0 {
                    self.tokens_used = prompt_tokens.saturating_add(completion_tokens);
                }
            }
            DaemonEvent::ToolCallStarted {
                call_id,
                tool,
                args,
            } => {
                if let Some(StreamItem::AssistantMessage { streaming, .. }) = self.items.last_mut()
                {
                    *streaming = false;
                }
                self.items.push(StreamItem::ToolCall {
                    call_id,
                    tool,
                    args_preview: preview_args(&args),
                    status: ToolCallStatus::Running,
                    duration_ms: None,
                    error: None,
                });
            }
            DaemonEvent::ToolCallFinished {
                call_id,
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                let status = if ok {
                    ToolCallStatus::Ok
                } else if error
                    .as_deref()
                    .map(|e| e.to_lowercase().contains("denied"))
                    .unwrap_or(false)
                {
                    ToolCallStatus::Denied
                } else {
                    ToolCallStatus::Err
                };

                if let Some(StreamItem::ToolCall {
                    status: st,
                    duration_ms: dur,
                    error: err,
                    ..
                }) = self.items.iter_mut().rev().find(|item| {
                    matches!(item, StreamItem::ToolCall { call_id: cid, .. } if cid == &call_id)
                }) {
                    *st = status;
                    *dur = Some(duration_ms);
                    *err = error;
                } else {
                    self.items.push(StreamItem::ToolCall {
                        call_id,
                        tool,
                        args_preview: String::new(),
                        status,
                        duration_ms: Some(duration_ms),
                        error,
                    });
                }
            }
            DaemonEvent::InputRequested { request } => {
                self.agent_state = AgentState::WaitingForUser;
                self.open_or_queue_modal(request);
            }
            DaemonEvent::InputResolved { request_id, .. } => {
                if let Some(ref active) = self.modal {
                    if active.request.request_id == request_id {
                        self.close_modal();
                    }
                }
                self.pending_queue.retain(|r| r.request_id != request_id);
            }
            DaemonEvent::CapabilityIndexUpdated { total, .. } => {
                self.capability_count = total;
                self.push_system_notice(
                    "info",
                    format!("Capability index updated ({total} capabilities)."),
                );
            }
            DaemonEvent::ProfileChanged { current, .. } => {
                self.profile = current.as_str().to_string();
                self.push_system_notice(
                    "info",
                    format!(
                        "Permission profile switched to [{}].",
                        self.profile.to_uppercase()
                    ),
                );
            }
            DaemonEvent::SnapshotCreated {
                snapshot_id, label, ..
            } => {
                let short: String = snapshot_id.chars().take(8).collect();
                self.push_system_notice("info", format!("Snapshot {short} created ({label})."));
            }
            DaemonEvent::LogEntry { level, message } => {
                self.push_system_notice(&level, message);
            }
            DaemonEvent::VoiceError { stage, message, .. } => {
                self.push_system_notice("warn", format!("[voice:{stage}] {message}"));
            }
            DaemonEvent::SubagentSpawned {
                agent_id,
                role,
                provider,
                model,
                isolation,
                ..
            } => {
                self.push_system_notice(
                    "info",
                    format!("[{role} · {provider}/{model}] spawned ({agent_id}, {isolation})"),
                );
            }
            DaemonEvent::SubagentFailover {
                agent_id,
                from_provider,
                from_model,
                to_provider,
                to_model,
                reason,
                tier,
                ..
            } => {
                self.push_system_notice(
                    "warn",
                    format!(
                        "[{agent_id}] Tier-{tier} failover {from_provider}/{from_model} → {to_provider}/{to_model} ({reason})"
                    ),
                );
            }
            DaemonEvent::SubagentToolCallStarted { agent_id, tool, .. } => {
                self.push_system_notice("info", format!("[{agent_id}] tool started: {tool}"));
            }
            DaemonEvent::SubagentToolCallFinished {
                agent_id,
                tool,
                ok,
                duration_ms,
                error,
                ..
            } => {
                if ok {
                    self.push_system_notice(
                        "info",
                        format!("[{agent_id}] tool {tool} ok ({duration_ms}ms)"),
                    );
                } else {
                    let err_msg = error.as_deref().unwrap_or("failed");
                    self.push_system_notice(
                        "warn",
                        format!("[{agent_id}] tool {tool} failed ({duration_ms}ms): {err_msg}"),
                    );
                }
            }
            DaemonEvent::WorkerToolAborted {
                agent_id,
                call_id,
                tool,
                reason,
                ..
            } => {
                for item in self.items.iter_mut().rev() {
                    if let StreamItem::ToolCall {
                        call_id: cid,
                        status,
                        error,
                        ..
                    } = item
                    {
                        if cid == &call_id && *status == ToolCallStatus::Running {
                            *status = ToolCallStatus::Err;
                            *error = Some(format!("Aborted: {reason}"));
                            break;
                        }
                    }
                }
                self.push_system_notice(
                    "warn",
                    format!("[{agent_id}] aborted tool {tool}: {reason}"),
                );
            }
            DaemonEvent::SubagentCompleted {
                agent_id,
                role,
                status,
                tokens_used,
                summary,
                ..
            } => {
                let level = if status == "completed" {
                    "info"
                } else {
                    "warn"
                };
                let brief: String = summary.chars().take(120).collect();
                self.push_system_notice(
                    level,
                    format!("[{role} · {agent_id}] {status} ({tokens_used} tok): {brief}"),
                );
            }
            DaemonEvent::TaskChecklistUpdated { items, .. } => {
                let done = items
                    .iter()
                    .filter(|i| i.status.eq_ignore_ascii_case("completed"))
                    .count();
                self.push_system_notice(
                    "info",
                    format!("Checklist updated: {done}/{} completed", items.len()),
                );
            }
            DaemonEvent::PlanUpdated { plan, .. } => {
                let done = plan
                    .tasks
                    .iter()
                    .filter(|t| t.status == "completed")
                    .count();
                let goal_brief: String = plan.goal.chars().take(100).collect();
                self.push_system_notice(
                    "info",
                    format!(
                        "Plan updated ({done}/{} tasks): {goal_brief}",
                        plan.tasks.len()
                    ),
                );
            }
            DaemonEvent::VerificationGateEvaluated { result, .. } => {
                let level = if result.passed { "info" } else { "warn" };
                let label = if result.passed { "PASSED" } else { "FAILED" };
                let failed: Vec<&str> = result
                    .checks
                    .iter()
                    .filter(|c| !c.passed)
                    .map(|c| c.name.as_str())
                    .collect();
                let detail = if failed.is_empty() {
                    result.summary
                } else {
                    format!("{} (failed: {})", result.summary, failed.join(", "))
                };
                self.push_system_notice(level, format!("Verification gate {label}: {detail}"));
            }
            DaemonEvent::LoopBreakerTriggered {
                turn,
                stream_kind,
                reason,
                attempt,
                switched_to_provider,
                switched_to_model,
                ..
            } => {
                let switch_info = match (
                    switched_to_provider.as_deref(),
                    switched_to_model.as_deref(),
                ) {
                    (Some(p), Some(m)) => format!(" → switched to {p}/{m}"),
                    (Some(p), None) => format!(" → switched to {p}"),
                    _ => String::new(),
                };
                self.push_system_notice(
                    "warn",
                    format!(
                        "Loop breaker (turn {turn}, {stream_kind}, attempt {attempt}): {reason}{switch_info}"
                    ),
                );
            }
            DaemonEvent::CompletionNudge {
                nudge_count,
                max_nudges,
                reason,
                ..
            } => {
                self.push_system_notice(
                    "warn",
                    format!("Completion nudge {nudge_count}/{max_nudges}: {reason}"),
                );
            }
            DaemonEvent::LoopExited { reason, .. } => match reason {
                fero_protocol::LoopExitReason::FinishTaskApproved
                | fero_protocol::LoopExitReason::DirectAnswerComplete => {}
                other => {
                    self.push_system_notice("warn", format!("Loop exited early: {other:?}"));
                }
            },
            DaemonEvent::WaveStateChanged { wave, .. } => {
                let dur = wave
                    .duration_ms
                    .map(|ms| format!(" ({:.1}s)", ms as f64 / 1000.0))
                    .unwrap_or_default();
                let level = if wave.status.eq_ignore_ascii_case("failed") {
                    "warn"
                } else {
                    "info"
                };
                self.push_system_notice(
                    level,
                    format!(
                        "Wave W{} {} ({} tasks){dur}",
                        wave.wave_index,
                        wave.status,
                        wave.task_ids.len()
                    ),
                );
            }
            DaemonEvent::SubagentPhaseChanged {
                agent_id,
                wave_index,
                phase,
                llm_wait_ms,
                tool_exec_ms,
                ..
            } => {
                let level = match phase {
                    fero_protocol::SubAgentPhase::Failed
                    | fero_protocol::SubAgentPhase::TimedOut
                    | fero_protocol::SubAgentPhase::Cancelled => "warn",
                    _ => "info",
                };
                self.push_system_notice(
                    level,
                    format!(
                        "[W{wave_index} · {agent_id}] phase {:?} (LLM {:.1}s, tools {:.1}s)",
                        phase,
                        llm_wait_ms as f64 / 1000.0,
                        tool_exec_ms as f64 / 1000.0
                    ),
                );
            }
            DaemonEvent::ShellRetryObserved {
                agent_id,
                telemetry,
                ..
            } => {
                let state = if telemetry.aborted {
                    "aborted"
                } else {
                    "retrying"
                };
                let cmd_brief: String = telemetry.command.chars().take(60).collect();
                self.push_system_notice(
                    "warn",
                    format!(
                        "[{agent_id}] shell {state} (exit {}, fail #{}): {cmd_brief}",
                        telemetry.exit_code, telemetry.consecutive_failures
                    ),
                );
            }
            DaemonEvent::TaskTimerUpdated {
                ended_at_ms,
                duration_ms,
                budget_secs,
                ..
            } => {
                if let (Some(_), Some(ms)) = (ended_at_ms, duration_ms) {
                    let budget_note = budget_secs
                        .map(|b| format!(" / {b}s budget"))
                        .unwrap_or_default();
                    self.push_system_notice(
                        "info",
                        format!("Task finished in {:.1}s{budget_note}", ms as f64 / 1000.0),
                    );
                }
            }
            DaemonEvent::SwarmConfigChanged { config } => {
                let state = if config.multi_provider_routing {
                    "ON"
                } else {
                    "OFF"
                };
                let allow = if config.allowed_providers.is_empty() {
                    "all".to_string()
                } else {
                    config.allowed_providers.join(",")
                };
                self.push_system_notice(
                    "info",
                    format!(
                        "Swarm routing: {state} (allowed: {allow}, max_cost: {})",
                        config.max_cost_tier.as_str()
                    ),
                );
            }
            _ => {}
        }
    }

    // ---- Single-line input editor helpers ----

    pub fn input_insert_char(&mut self, c: char) {
        let byte_idx = self.char_to_byte_idx(self.cursor);
        self.input.insert(byte_idx, c);
        self.cursor += 1;
    }

    pub fn input_backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            let byte_idx = self.char_to_byte_idx(self.cursor);
            self.input.remove(byte_idx);
        }
    }

    pub fn input_delete(&mut self) {
        let len = self.input.chars().count();
        if self.cursor < len {
            let byte_idx = self.char_to_byte_idx(self.cursor);
            self.input.remove(byte_idx);
        }
    }

    pub fn input_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn input_right(&mut self) {
        let len = self.input.chars().count();
        if self.cursor < len {
            self.cursor += 1;
        }
    }

    pub fn input_home(&mut self) {
        self.cursor = 0;
    }

    pub fn input_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        self.input = self.history[next_idx].clone();
        self.cursor = self.input.chars().count();
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 >= self.history.len() {
            self.history_idx = None;
            self.input.clear();
            self.cursor = 0;
        } else {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            self.input = self.history[next_idx].clone();
            self.cursor = self.input.chars().count();
        }
    }

    pub fn take_input(&mut self) -> Option<String> {
        let trimmed = self.input.trim().to_string();
        self.input.clear();
        self.cursor = 0;
        self.history_idx = None;
        if trimmed.is_empty() {
            return None;
        }
        if self.history.last().map(String::as_str) != Some(trimmed.as_str()) {
            self.history.push(trimmed.clone());
        }
        Some(trimmed)
    }

    fn char_to_byte_idx(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map(|(i, _)| i)
            .unwrap_or(self.input.len())
    }
}

fn preview_args(args: &Value) -> String {
    let raw = match args {
        Value::Null => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        other => other.to_string(),
    };
    if raw.chars().count() > 72 {
        let truncated: String = raw.chars().take(69).collect();
        format!("{truncated}...")
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fero_protocol::{ActionKind, PermissionProfile};
    use uuid::Uuid;

    #[test]
    fn reducer_handles_streaming_tokens_and_tool_calls() {
        let mut app = App::default();
        app.clear_stream();

        app.apply_event(DaemonEvent::TokenDelta {
            agent_id: "main".into(),
            delta: "Hello ".into(),
        });
        app.apply_event(DaemonEvent::TokenDelta {
            agent_id: "main".into(),
            delta: "world!".into(),
        });
        assert_eq!(app.items.len(), 1);
        assert_eq!(
            app.items[0],
            StreamItem::AssistantMessage {
                text: "Hello world!".into(),
                reasoning: String::new(),
                streaming: true,
            }
        );

        app.apply_event(DaemonEvent::ReasoningDelta {
            agent_id: "main".into(),
            delta: "step 1".into(),
        });
        assert_eq!(
            app.items[0],
            StreamItem::AssistantMessage {
                text: "Hello world!".into(),
                reasoning: "step 1".into(),
                streaming: true,
            }
        );

        app.apply_event(DaemonEvent::ModelChanged {
            provider: "anthropic".into(),
            model: "claude-sonnet-4".into(),
            think_level: fero_protocol::ThinkLevel::High,
        });
        assert_eq!(app.provider, "anthropic");
        assert_eq!(app.model, "claude-sonnet-4");
        assert_eq!(app.think_level, "high");

        app.apply_event(DaemonEvent::TurnTelemetry {
            agent_id: "main".into(),
            provider: "anthropic".into(),
            model: "claude-sonnet-4".into(),
            ttft_ms: 45,
            duration_ms: 420,
            prompt_tokens: 100,
            completion_tokens: 50,
            tokens_per_sec: 133.3,
        });
        assert_eq!(app.last_ttft_ms, Some(45));
        assert_eq!(app.tokens_used, 150);

        // Reset to test tool call card right after assistant message
        app.items.truncate(1);

        app.apply_event(DaemonEvent::ToolCallStarted {
            call_id: "c1".into(),
            tool: "edit_file".into(),
            args: serde_json::json!({ "path": "src/main.rs" }),
        });
        assert_eq!(app.items.len(), 2);
        assert!(matches!(
            &app.items[1],
            StreamItem::ToolCall {
                status: ToolCallStatus::Running,
                ..
            }
        ));

        app.apply_event(DaemonEvent::ToolCallFinished {
            call_id: "c1".into(),
            tool: "edit_file".into(),
            ok: false,
            duration_ms: 42,
            output: None,
            error: Some("permission denied by user".into()),
        });
        assert!(matches!(
            &app.items[1],
            StreamItem::ToolCall {
                status: ToolCallStatus::Denied,
                duration_ms: Some(42),
                ..
            }
        ));
    }

    #[test]
    fn reducer_opens_and_closes_input_modal() {
        let mut app = App::default();
        let req = InputRequest::new(
            Uuid::new_v4(),
            "main",
            InputKind::PermissionApproval {
                action: ActionKind::WriteFileWorkspace,
                target: "src/lib.rs".into(),
                rationale: "Edit file".into(),
            },
        );
        let req_id = req.request_id;
        let sid = req.session_id;

        app.apply_event(DaemonEvent::InputRequested { request: req });
        assert!(app.modal.is_some());
        assert_eq!(app.agent_state, AgentState::WaitingForUser);

        app.apply_event(DaemonEvent::InputResolved {
            request_id: req_id,
            session_id: sid,
            approved: Some(true),
            answer: None,
            selected_option: None,
            cancelled: false,
        });
        assert!(app.modal.is_none());
    }

    #[test]
    fn slash_command_parser_covers_core_commands() {
        assert_eq!(parse_slash_command("/help"), Some(SlashCommand::Help));
        assert_eq!(
            parse_slash_command("/profile turbo"),
            Some(SlashCommand::Profile {
                profile: "turbo".into()
            })
        );
        assert_eq!(
            parse_slash_command("/skills rust"),
            Some(SlashCommand::Skills {
                query: Some("rust".into())
            })
        );
        assert_eq!(parse_slash_command("/agents"), Some(SlashCommand::Agents));
        assert_eq!(
            parse_slash_command("/swarm routing on"),
            Some(SlashCommand::Swarm {
                sub: Some("routing on".into())
            })
        );
        assert_eq!(
            parse_slash_command("/skill rust-demo"),
            Some(SlashCommand::Skill {
                name: "rust-demo".into()
            })
        );
        assert_eq!(
            parse_slash_command("/map src"),
            Some(SlashCommand::Map {
                path: Some("src".into())
            })
        );
        assert_eq!(parse_slash_command("/mcp"), Some(SlashCommand::Mcp));
        assert_eq!(
            parse_slash_command("/projects"),
            Some(SlashCommand::Projects)
        );
        assert_eq!(
            parse_slash_command("/project add my-app"),
            Some(SlashCommand::ProjectAdd {
                name: Some("my-app".into())
            })
        );
        assert_eq!(
            parse_slash_command("/open my-app"),
            Some(SlashCommand::OpenProject {
                name_or_id: "my-app".into()
            })
        );
        assert_eq!(
            parse_slash_command("/worktrees"),
            Some(SlashCommand::Worktrees)
        );
        assert_eq!(
            parse_slash_command("/automations"),
            Some(SlashCommand::Automations)
        );
        assert_eq!(
            parse_slash_command("/trigger watch-tests"),
            Some(SlashCommand::TriggerAutomation {
                name: "watch-tests".into()
            })
        );
        assert_eq!(parse_slash_command("/clear"), Some(SlashCommand::Clear));
        assert_eq!(parse_slash_command("/compact"), Some(SlashCommand::Compact));
        assert_eq!(
            parse_slash_command("/rollback abc123"),
            Some(SlashCommand::Rollback {
                id: "abc123".into()
            })
        );
        assert_eq!(parse_slash_command("normal prompt"), None);
    }

    #[test]
    fn profile_event_updates_state() {
        let mut app = App::default();
        app.apply_event(DaemonEvent::ProfileChanged {
            previous: PermissionProfile::Safe,
            current: PermissionProfile::Turbo,
        });
        assert_eq!(app.profile, "turbo");
    }
}
