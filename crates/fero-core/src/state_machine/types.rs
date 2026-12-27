//! Shared types, constants, and loop state for `AgentRuntime`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) const INPUT_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub(super) mod builtin_tools {
    pub const READ_FILE: &str = "read_file";
    pub const WRITE_FILE: &str = "write_file";
    pub const APPEND_FILE: &str = "append_file";
    pub const EDIT_FILE: &str = "edit_file";
    pub const REPLACE_LINES: &str = "replace_lines";
    pub const LIST_DIR: &str = "list_dir";
    pub const GREP_SEARCH: &str = "grep_search";
    pub const GLOB_FILES: &str = "glob_files";
    pub const DELETE_FILE: &str = "delete_file";
    pub const HTTP_PROBE: &str = "http_probe";
    pub const WAIT_FOR_PORT: &str = "wait_for_port";
    pub const SLEEP_MS: &str = "sleep_ms";
    pub const RUN_SHELL: &str = "run_shell";
    pub const TERMINAL_STATUS: &str = "terminal_status";
    pub const TERMINAL_STOP: &str = "terminal_stop";
    pub const TERMINAL_LIST: &str = "terminal_list";
    pub const UPDATE_TASK_CHECKLIST: &str = "update_task_checklist";
    pub const FINISH_TASK: &str = "finish_task";
    pub const CREATE_PLAN: &str = "create_plan";
    pub const UPDATE_PLAN: &str = "update_plan";
    pub const ASK_USER: &str = "ask_user";
    pub const SEARCH_CAPABILITIES: &str = "search_capabilities";
    pub const SEARCH_SKILLS: &str = "search_skills";
    pub const LOAD_SKILL: &str = "load_skill";
    pub const INVOKE_PYTHON_TOOL: &str = "invoke_python_tool";
    pub const INVOKE_MCP_TOOL: &str = "invoke_mcp_tool";
    pub const AST_MAP: &str = "ast_map";
    pub const READ_SYMBOL: &str = "read_symbol";
    pub const SPAWN_SUBAGENT: &str = "spawn_subagent";
    pub const SPAWN_SUBAGENTS: &str = "spawn_subagents";
    pub const RESUME_SUBAGENT: &str = "resume_subagent";
    pub const REASSIGN_SUBAGENT: &str = "reassign_subagent";
    pub const STEER_SUBAGENT: &str = "steer_subagent";
    pub const CANCEL_SUBAGENT: &str = "cancel_subagent";
    pub const SWARM_STATUS: &str = "swarm_status";
    pub const BLACKBOARD_PUT: &str = "blackboard_put";
    pub const BLACKBOARD_GET: &str = "blackboard_get";
    pub const ENABLE_TOOL_GROUP: &str = "enable_tool_group";
    pub const READ_SPILL: &str = "read_spill";
}

#[allow(dead_code)]
pub(super) struct LoopState {
    pub step: usize,
    pub total_iterations: usize,
    pub step_warning_sent: bool,
    pub consecutive_nudges_without_progress: u32,
    pub consecutive_empty_or_eof: u32,
    pub saw_any_tool_call_in_run: bool,
    pub last_turn_had_issue: bool,
    pub consecutive_loop_breaks: u32,
    pub consecutive_recovery_failures: u32,
    pub consecutive_stall_retries: u32,
    pub force_think_off_next_turn: bool,
    pub force_tool_choice_next_turn: bool,
    pub suppress_thinking_next_turn: bool,
    pub seen_call_ids: HashSet<String>,
    pub per_file_edit_failures: HashMap<String, u32>,
    pub per_file_read_repeats: HashMap<String, u32>,
    pub strategy_recovery_injected: HashSet<String>,
    pub cancel_token: CancellationToken,
    pub modality: fero_protocol::InputModality,
    pub session_id: Uuid,
    pub agent_id: String,
    pub base_turns: usize,
    pub max_nudges: u32,
}

use crate::llm::{LlmMessage, LlmTool, LlmToolCall};

pub(super) struct TurnPrep {
    pub messages: Vec<LlmMessage>,
    pub projected_tools: Vec<LlmTool>,
    pub completion_max_tokens: u32,
    pub active_provider_id: String,
    pub active_model_id: String,
    pub active_think: fero_protocol::ThinkLevel,
    pub stripped_images_this_turn: bool,
    pub turn_start: std::time::Instant,
    pub turn_tool_choice_required: bool,
    pub turn_suppress_thinking: bool,
    pub est_active_tokens: u64,
    pub turn_idx: usize,
}

pub(super) enum StreamOutcome {
    Done(Box<StreamData>),
    ContinueNextTurn,
    ExitLoop,
}

#[allow(dead_code)]
pub(super) struct StreamData {
    pub accumulated_text: String,
    pub accumulated_reasoning: String,
    pub tool_calls: Vec<LlmToolCall>,
    pub pending_arg_deltas: HashMap<usize, String>,
    pub think_loop_reason: Option<(String, String)>,
    pub finish_reason: Option<String>,
    pub saw_stream_error: Option<String>,
    pub active_provider_id: String,
    pub active_model_id: String,
    pub usage_prompt_tokens: u64,
    pub usage_completion_tokens: u64,
    pub effective_completion_tokens: u64,
    pub duration_ms: u64,
    pub first_token_at: Option<std::time::Instant>,
    pub stream_snapshots: HashMap<String, String>,
}

pub(super) enum RecoveryOutcome {
    ProceedToTools(Vec<LlmToolCall>),
    ContinueNextTurn,
    ExitLoop,
}
