//! TUI application state, modals, model picker, slash-command parser, and input buffer.

use std::collections::VecDeque;

use fero_protocol::{AgentState, InputKind, InputRequest};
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

pub(super) fn preview_args(args: &Value) -> String {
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
