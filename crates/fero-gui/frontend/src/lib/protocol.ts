//! Strict TypeScript mirrors of `fero-protocol` and `fero-core` RPC contracts.

export type PermissionProfile = "safe" | "dev" | "turbo";

export type ThinkLevel = "off" | "low" | "medium" | "high";

export type AgentState =
  | "idle"
  | "planning"
  | "running"
  | "waiting_for_user"
  | "resumed"
  | "completed"
  | "failed"
  | "cancelled";

export type CapabilityKind =
  | "skill"
  | "python_tool"
  | "mcp_tool"
  | "slash_command"
  | "automation";

export interface CapabilityCounts {
  skills: number;
  python_tools: number;
  mcp_tools: number;
  slash_commands: number;
  automations: number;
  total: number;
}

export interface CapabilityDescriptor {
  id: string;
  name: string;
  kind: CapabilityKind;
  source: string;
  summary: string;
  tags: string[];
  entrypoint_path: string;
  input_schema?: unknown;
  required_env: string[];
  content_hash: string;
}

export interface LoadedSkill {
  descriptor: CapabilityDescriptor;
  full_content: string | null;
  sibling_files: string[];
}

export interface ProjectEntry {
  id: string;
  name: string;
  root_path: string;
  default_profile: PermissionProfile;
  last_session_id?: string | null;
  notes?: string | null;
  created_at: string;
  last_opened_at: string;
  exists: boolean;
  daemon_running: boolean;
  ws_url?: string | null;
}

export interface DaemonConnectionInfo {
  ws_url: string;
  ipc_endpoint: string;
  pid: number;
  workspace_root: string;
}

export interface BrainMemoryStatus {
  connected: boolean;
  server_id?: string | null;
  tools: string[];
}

export type TerminalTaskStatus =
  | "running"
  | "completed"
  | "failed"
  | "cancelled"
  | "timed_out";

export interface TerminalTaskInfo {
  task_id: string;
  session_id: string;
  origin_agent_id?: string | null;
  command: string;
  cwd: string;
  status: TerminalTaskStatus;
  exit_code?: number | null;
  pid?: number | null;
  started_at: string;
  ended_at?: string | null;
  duration_ms: number;
  line_count: number;
  is_background: boolean;
}

export interface TerminalOutputLine {
  line_number: number;
  stream: string;
  text: string;
}

export interface TerminalListResponse {
  tasks: TerminalTaskInfo[];
}

export interface TerminalOutputResponse {
  task: TerminalTaskInfo;
  lines: TerminalOutputLine[];
  total_lines: number;
  truncated_before: number;
}

export interface TerminalStopResponse {
  task: TerminalTaskInfo;
  output_tail: string;
}

export type TaskChecklistStatus =
  | "pending"
  | "in_progress"
  | "completed"
  | "blocked";

export interface TaskChecklistItem {
  id: string;
  title: string;
  status: TaskChecklistStatus;
}

export interface ContractSpec {
  api_routes: string[];
  response_shapes: string[];
  db_schema_notes: string[];
  dom_ids_and_classes: string[];
}

export interface PlanTaskSpec {
  id: string;
  title: string;
  role: string;
  owned_paths: string[];
  depends_on: string[];
  acceptance_criteria: string[];
  status: string;
  tdd_first?: boolean;
  wave?: number;
}

export type CapabilityTag =
  | "fs_read"
  | "fs_write"
  | "code_search"
  | "shell"
  | "http_probe"
  | "timing"
  | "planning"
  | "sub_agent_control"
  | "memory"
  | "web_browse"
  | "mcp";

export type SubAgentPhase =
  | "queued"
  | "running"
  | "waiting_on_tool"
  | "verifying"
  | "completed"
  | "failed"
  | "timed_out"
  | "cancelled";

export interface SubtaskReport {
  status: string;
  summary: string;
  files_modified: string[];
  commands_verified: string[];
  notes_for_next_wave?: string | null;
}

export interface WaveState {
  wave_index: number;
  status: string;
  task_ids: string[];
  started_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms?: number | null;
  handoff_summary?: string | null;
}

export interface ShellRetryTelemetry {
  command: string;
  exit_code: number;
  duration_ms: number;
  consecutive_failures: number;
  recovery_hint?: string | null;
  aborted: boolean;
}

export interface PlanDocument {
  plan_id: string;
  goal: string;
  complexity: string;
  contract: ContractSpec;
  tasks: PlanTaskSpec[];
  verification_commands: string[];
  updated_at: string;
}

export interface VerificationCheckItem {
  name: string;
  passed: boolean;
  detail: string;
}

export interface VerificationGateResult {
  passed: boolean;
  summary: string;
  checks: VerificationCheckItem[];
}

export interface DaemonHealth {
  status: string;
  version: string;
  project_root: string;
  project_name: string;
  profile: PermissionProfile;
  provider: string;
  active_provider: string;
  model: string;
  active_model: string;
  max_context_tokens: number;
  capabilities: CapabilityCounts;
  uv_available: boolean;
  pid?: number;
  think_level?: ThinkLevel;
  supports_thinking?: boolean;
  supported_think_levels?: ThinkLevel[];
  log_dir?: string;
  uptime_secs?: number;
  brain_memory?: BrainMemoryStatus;
}

export interface SessionSummary {
  id: string;
  project_root: string;
  profile: PermissionProfile;
  status: string;
  created_at: string;
  updated_at: string;
}

export type InputKind =
  | {
      kind: "clarification_question";
      prompt: string;
      options: string[];
      allow_freeform: boolean;
    }
  | {
      kind: "permission_approval";
      action: string;
      target: string;
      rationale: string;
    };

export interface InputRequest {
  request_id: string;
  session_id: string;
  agent_id: string;
  kind: InputKind;
  created_at: string;
  origin_agent_id?: string | null;
  origin_role?: string | null;
  origin_provider?: string | null;
  origin_model?: string | null;
}

export type CostTier = "free" | "low" | "mid" | "high";

export type CircuitState = "closed" | "open" | "half_open";

export type IsolationMode =
  | "readonly"
  | "worktree"
  | "shared_worktree"
  | "file_lease";

export interface SwarmConfig {
  enabled: boolean;
  multi_provider_routing: boolean;
  allowed_providers: string[];
  max_cost_tier: CostTier;
  auto_failover: boolean;
  max_parallel_agents: number;
  max_depth: number;
  max_swarm_tokens: number;
  default_subagent_max_turns: number;
  default_subagent_max_tokens: number;
  subagent_turn_timeout_sec: number;
  subagent_total_timeout_sec: number;
  auto_merge_verified: boolean;
  max_tool_loop_repeats: number;
}

export interface ModelPoolEntry {
  provider: string;
  model: string;
  dialect: string;
  context_window: number;
  supports_tools: boolean;
  supports_thinking: boolean;
  cost_tier: CostTier;
  tags: string[];
  configured: boolean;
  circuit_state: CircuitState;
  cooldown_remaining_sec: number;
  last_failure_kind?: string | null;
  last_error?: string | null;
}

export interface ModelPoolResponse {
  multi_provider_routing: boolean;
  allowed_providers: string[];
  max_cost_tier: CostTier;
  pool: ModelPoolEntry[];
}

export interface AgentProfile {
  name: string;
  description: string;
  isolation: IsolationMode;
  preferred_provider?: string | null;
  preferred_model?: string | null;
  fallback_models: string[];
  think_level?: ThinkLevel;
  preload_skills: string[];
  allow_tools: string[];
  deny_tools: string[];
  allow_mcp: boolean;
  max_turns?: number | null;
  max_tokens?: number | null;
  system_instructions: string;
  /** Optional alias supported for compatibility with external payloads. */
  instructions?: string;
  source:
    | "builtin"
    | "project_fero"
    | "project_agent"
    | "global_fero"
    | "global_agent"
    | string;
}

export interface FailoverRecord {
  timestamp: string;
  from_provider: string;
  from_model: string;
  to_provider: string;
  to_model: string;
  reason: string;
  tier: number;
}

export interface SubagentRunRow {
  agent_id: string;
  run_id: string;
  session_id: string;
  task_name: string;
  role: string;
  status: string;
  provider: string;
  model: string;
  isolation: string;
  depth: number;
  worktree_id?: string | null;
  worktree_path?: string | null;
  worktree_preserved: boolean;
  tokens_used: number;
  duration_ms: number;
  summary: string;
  changed_files_json: string;
  failover_history_json: string;
  messages_checkpoint_json: string;
  failure_kind?: string | null;
  error?: string | null;
  created_at: string;
  updated_at: string;
}

export interface SubagentMailboxMessage {
  id: string;
  run_id: string;
  from_agent: string;
  to_agent: string;
  subject: string;
  body: string;
  created_at: string;
}

export interface SubagentWorktreeDiffObject {
  task_id?: string;
  branch?: string;
  files_changed?: string[];
  diff_text?: string;
}

export interface SubagentInspectResult {
  run: SubagentRunRow;
  mailbox: SubagentMailboxMessage[];
  worktree_diff?: string | SubagentWorktreeDiffObject | null;
}

export interface SubagentMergeResult {
  task_id?: string;
  branch?: string;
  merged: boolean;
  conflict?: boolean;
  conflicts?: string[];
  conflict_files?: string[];
  message: string;
}

export interface SubagentReport {
  run_id: string;
  agent_id: string;
  task_name: string;
  role: string;
  status: string;
  provider: string;
  model: string;
  isolation: string;
  summary: string;
  tokens_used: number;
  duration_ms: number;
  changed_files: string[];
  worktree_id?: string | null;
  worktree_path?: string | null;
  failover_history: FailoverRecord[];
  failure_kind?: string | null;
  error?: string | null;
}

export type LoopExitReason =
  | { kind: "finish_task_approved" }
  | { kind: "direct_answer_complete" }
  | { kind: "max_steps_reached"; step: number; limit: number; remaining_items: string[] }
  | { kind: "max_nudges_reached"; nudges: number; pending_items: string[] }
  | { kind: "empty_response_exhausted" }
  | { kind: "stream_error"; message: string }
  | { kind: "stream_stall_timeout"; timeout_secs: number; had_active_tool_call: boolean }
  | { kind: "soft_cut_exhausted"; attempts: number }
  | { kind: "budget_exceeded" }
  | { kind: "tool_loop_aborted"; file?: string | null }
  | { kind: "user_cancelled" };

export type DaemonEvent =
  | {
      type: "session_created";
      session_id: string;
      project_root: string;
      profile: PermissionProfile;
    }
  | {
      type: "agent_state_changed";
      agent_id: string;
      previous: AgentState;
      current: AgentState;
      reason?: string;
    }
  | { type: "token_delta"; agent_id: string; delta: string }
  | { type: "reasoning_delta"; agent_id: string; delta: string }
  | { type: "user_message"; agent_id: string; content: string }
  | {
      type: "model_changed";
      provider: string;
      model: string;
      think_level: ThinkLevel;
    }
  | {
      type: "turn_telemetry";
      agent_id: string;
      provider: string;
      model: string;
      ttft_ms: number;
      duration_ms: number;
      prompt_tokens: number;
      completion_tokens: number;
      tokens_per_sec: number;
    }
  | {
      type: "message_completed";
      agent_id: string;
      message: string;
      finish_reason?: string;
      provider?: string;
      model?: string;
      duration_ms?: number;
      prompt_tokens?: number;
      completion_tokens?: number;
      total_tokens?: number;
    }
  | {
      type: "tool_call_started";
      call_id: string;
      tool: string;
      args: unknown;
    }
  | {
      type: "tool_call_args_delta";
      session_id: string;
      tool_call_id: string;
      tool_name: string;
      arguments_delta: string;
    }
  | {
      type: "tool_call_finished";
      call_id: string;
      tool: string;
      ok: boolean;
      duration_ms: number;
      output?: unknown;
      error?: string;
    }
  | { type: "input_requested"; request: InputRequest }
  | {
      type: "input_resolved";
      request_id: string;
      session_id: string;
      approved?: boolean;
      answer?: string;
      selected_option?: string;
    }
  | {
      type: "capability_index_updated";
      total: number;
      skills: number;
      python_tools: number;
      mcp_tools: number;
      slash_commands: number;
      automations: number;
      agent_md_path: string;
    }
  | {
      type: "profile_changed";
      previous: PermissionProfile;
      current: PermissionProfile;
    }
  | {
      type: "blackboard_updated";
      session_id: string;
      key: string;
      agent_id: string;
    }
  | {
      type: "snapshot_created";
      snapshot_id: string;
      label: string;
      git_ref?: string;
      reason: string;
    }
  | { type: "automation_triggered"; automation: string; trigger: string }
  | {
      type: "budget_warning";
      automation: string;
      used_today: number;
      budget: number;
    }
  | {
      type: "subagent_spawned";
      run_id: string;
      agent_id: string;
      role: string;
      task_name: string;
      provider: string;
      model: string;
      isolation: string;
      depth: number;
      preloaded_skills?: string[];
    }
  | {
      type: "subagent_status_changed";
      run_id: string;
      agent_id: string;
      status: string;
      reason?: string;
    }
  | {
      type: "subagent_token_delta";
      run_id: string;
      agent_id: string;
      delta: string;
    }
  | {
      type: "subagent_reasoning_delta";
      run_id: string;
      agent_id: string;
      delta: string;
    }
  | {
      type: "subagent_tool_call_started";
      run_id: string;
      agent_id: string;
      call_id: string;
      tool: string;
      args?: unknown;
    }
  | {
      type: "subagent_tool_call_finished";
      run_id: string;
      agent_id: string;
      call_id: string;
      tool: string;
      ok: boolean;
      duration_ms: number;
      error?: string;
    }
  | {
      type: "subagent_failover";
      run_id: string;
      agent_id: string;
      from_provider: string;
      from_model: string;
      to_provider: string;
      to_model: string;
      reason: string;
      tier: number;
    }
  | {
      type: "subagent_mailbox_message";
      run_id: string;
      from_agent: string;
      to_agent: string;
      subject: string;
      body: string;
    }
  | {
      type: "subagent_completed";
      run_id: string;
      agent_id: string;
      role: string;
      status: string;
      summary: string;
      tokens_used: number;
      duration_ms: number;
      changed_files?: string[];
      worktree_id?: string | null;
      error?: string | null;
    }
  | {
      type: "swarm_config_changed";
      config: SwarmConfig;
    }
  | {
      type: "config_changed";
      scope: string;
      sections: string[];
    }
  | {
      type: "terminal_task_started";
      session_id: string;
      task: TerminalTaskInfo;
    }
  | {
      type: "terminal_output_delta";
      session_id: string;
      task_id: string;
      start_line: number;
      lines: string[];
      stream: "stdout" | "stderr" | string;
    }
  | {
      type: "terminal_task_finished";
      session_id: string;
      task_id: string;
      status: TerminalTaskStatus;
      exit_code?: number | null;
      duration_ms: number;
    }
  | {
      type: "task_checklist_updated";
      session_id: string;
      items: TaskChecklistItem[];
    }
  | {
      type: "plan_updated";
      session_id: string;
      plan: PlanDocument;
    }
  | {
      type: "verification_gate_evaluated";
      session_id: string;
      result: VerificationGateResult;
    }
  | {
      type: "loop_breaker_triggered";
      session_id: string;
      turn: number;
      stream_kind: string;
      reason: string;
      attempt: number;
      switched_to_provider?: string | null;
      switched_to_model?: string | null;
    }
  | {
      type: "completion_nudge";
      session_id: string;
      nudge_count: number;
      max_nudges: number;
      reason: string;
    }
  | {
      type: "worker_tool_aborted";
      session_id: string;
      run_id: string;
      agent_id: string;
      call_id: string;
      tool: string;
      reason: string;
    }
  | {
      type: "loop_exited";
      session_id: string;
      reason: LoopExitReason;
    }
  | {
      type: "wave_state_changed";
      session_id: string;
      run_id: string;
      wave: WaveState;
    }
  | {
      type: "subagent_phase_changed";
      session_id: string;
      run_id: string;
      agent_id: string;
      wave_index: number;
      phase: SubAgentPhase;
      started_at_ms: number;
      llm_wait_ms: number;
      tool_exec_ms: number;
    }
  | {
      type: "shell_retry_observed";
      session_id: string;
      agent_id: string;
      telemetry: ShellRetryTelemetry;
    }
  | {
      type: "task_timer_updated";
      session_id: string;
      started_at_ms: number;
      ended_at_ms?: number | null;
      duration_ms?: number | null;
      budget_secs?: number | null;
    }
  | { type: "context_telemetry_updated"; agent_id: string; telemetry: TokenTelemetry }
  | { type: "context_hard_reset"; agent_id: string; before_tokens: number; after_tokens: number }
  | { type: "log_entry"; level: string; message: string };

export type ContextProfile =
  | "local_tight"
  | "balanced"
  | "extended"
  | "max_recall"
  | "custom";

export type ThinkingMode =
  | "inherit"
  | "off"
  | "low"
  | "medium"
  | "high"
  | "max";

export interface TokenBreakdown {
  system: number;
  tools: number;
  history: number;
  tool_outputs: number;
  vision: number;
}

export interface TokenTelemetry {
  active_context_tokens: number;
  active_breakdown: TokenBreakdown;
  cached_prefix_tokens: number;
  saved_by_optimization_tokens: number;
  cumulative_session_tokens: number;
  context_window: number;
  profile: ContextProfile;
  thinking_mode: ThinkingMode;
}

export interface MessageMetadata {
  provider?: string;
  model?: string;
  duration_ms?: number;
  prompt_tokens?: number;
  completion_tokens?: number;
  total_tokens?: number;
}

export interface EventEnvelope {
  seq: number;
  timestamp: string;
  session_id?: string | null;
  event: DaemonEvent;
  metadata?: MessageMetadata;
}

export interface JsonRpcRequest {
  jsonrpc: "2.0";
  id: string;
  method: string;
  params: Record<string, unknown>;
}

export interface JsonRpcError {
  code: number;
  message: string;
  data?: unknown;
}

export interface JsonRpcResponse {
  jsonrpc: "2.0";
  id: string | number;
  result?: unknown;
  error?: JsonRpcError;
}

export interface SnapshotItem {
  id: string;
  label: string;
  git_ref?: string | null;
  metadata?: unknown;
  created_at: string;
}

export interface SnapshotDiffFile {
  path: string;
  existed_before: boolean;
  exists_now: boolean;
  diff: string;
}

export interface SnapshotDiffResponse {
  snapshot_id: string;
  label: string;
  created_at: string;
  files: SnapshotDiffFile[];
}

export interface WorktreeInfo {
  task_id: string;
  branch: string;
  path: string;
  base_ref: string;
}

export interface SwarmTaskStatus {
  task_id: string;
  name: string;
  agent_id: string;
  state: string;
  isolate_worktree: boolean;
}

export interface McpServerStatus {
  name: string;
  command: string;
  disabled: boolean;
  connected: boolean;
  source: string;
  tool_count: number;
}

export interface McpStatusResponse {
  servers: McpServerStatus[];
  brain_memory?: BrainMemoryStatus;
}

export interface AutomationStatusEntry {
  name: string;
  enabled: boolean;
  profile: string;
  trigger_summary: string;
  paused_reason?: string | null;
  consecutive_failures: number;
  daily_tokens_used: number;
  daily_token_budget: number;
  total_runs: number;
  total_condition_skips: number;
  last_triggered_at?: string | null;
}

export interface FileTreeNode {
  name: string;
  path: string;
  is_dir: boolean;
  extension?: string | null;
  children: FileTreeNode[];
}

export interface FileContentResponse {
  path: string;
  language: string;
  content: string;
  size_bytes: number;
}

export interface AstSymbolEntry {
  file_path: string;
  language: string;
  kind: string;
  name: string;
  signature: string;
  start_line: number;
  end_line: number;
}

export interface ProviderModelEntry {
  id: string;
  display_name?: string | null;
  enabled: boolean;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_tools?: boolean | null;
  supports_thinking?: boolean | null;
  supported_think_levels?: ThinkLevel[];
}

export interface ModelOption {
  id: string;
  provider?: string;
  kind: string;
  model: string;
  base_url?: string | null;
  is_active: boolean;
  active?: boolean;
  preset?: string | null;
  api_key_env?: string | null;
  has_api_key?: boolean;
  fallback?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_tools?: boolean;
  supports_thinking?: boolean;
  supported_think_levels?: ThinkLevel[];
  models?: ProviderModelEntry[];
}

export interface ProviderPreset {
  id: string;
  label: string;
  kind: string;
  default_base_url: string;
  default_model: string;
  default_api_key_env?: string | null;
  is_local: boolean;
  default_context_window: number;
  supports_tools: boolean;
  supports_thinking: boolean;
}

export interface DiscoveredModel {
  id: string;
  display_name?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_tools: boolean;
  supports_thinking: boolean;
  supported_think_levels?: ThinkLevel[];
}

export interface ProviderTestResult {
  ok: boolean;
  latency_ms: number;
  discovered_models: DiscoveredModel[];
  error?: string | null;
}

export interface ModelListResponse {
  active_provider: string;
  active_model: string;
  think_level?: ThinkLevel;
  providers: ModelOption[];
  presets?: ProviderPreset[];
}

export interface ProviderListResponse {
  active_provider: string;
  active_model: string;
  think_level: ThinkLevel;
  providers: ModelOption[];
  presets: ProviderPreset[];
}

export interface ProviderUpsertPayload {
  name: string;
  kind: string;
  base_url?: string | null;
  model: string;
  api_key?: string | null;
  api_key_env?: string | null;
  fallback?: string | null;
  preset?: string | null;
  context_window?: number | null;
  supports_tools?: boolean;
  supports_thinking?: boolean;
  models?: ProviderModelEntry[];
  extra_headers?: Record<string, string>;
}

export interface ProviderUpsertResponse {
  provider: ModelOption;
  providers: ModelOption[];
}

export interface ProviderDeleteResponse {
  deleted: boolean;
  providers: ModelOption[];
}

export interface ProviderModelsResponse {
  provider: string;
  models: DiscoveredModel[];
}

export interface ProviderModelTogglePayload {
  provider: string;
  model: string;
  enabled?: boolean;
  remove?: boolean;
  display_name?: string | null;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_tools?: boolean | null;
  supports_thinking?: boolean | null;
  supported_think_levels?: ThinkLevel[];
}

export interface ProviderModelToggleResponse {
  provider: string;
  models: ProviderModelEntry[];
  providers: ModelOption[];
}

export interface ModelSelectResponse {
  active_provider: string;
  active_model: string;
  think_level: ThinkLevel;
  providers: ModelOption[];
}

export interface ThinkingSetResponse {
  think_level: ThinkLevel;
  active_provider: string;
  active_model: string;
}

export interface StructuredLogRecord {
  timestamp: string;
  level: string;
  target: string;
  message: string;
  session_id?: string | null;
  turn_id?: string | null;
  request_id?: string | null;
  provider?: string | null;
  model?: string | null;
  duration_ms?: number | null;
  extra?: Record<string, unknown> | null;
}

export interface LogsTailResponse {
  log_dir: string;
  log_file: string;
  entries: StructuredLogRecord[];
}

export interface LogsExportResponse {
  log_dir: string;
  jsonl: string;
}

export interface TurnTelemetry {
  agent_id?: string;
  provider?: string;
  model?: string;
  ttft_ms: number;
  duration_ms: number;
  prompt_tokens: number;
  completion_tokens: number;
  tokens_per_sec: number;
}

export interface PermissionRule {
  action: string;
  target: string;
}

export interface PermissionRulesListResponse {
  rules: PermissionRule[];
}

export interface PermissionRuleDeleteResponse {
  deleted: boolean;
  rules: PermissionRule[];
}

export type LogLevel = "debug" | "info" | "warn" | "error";

export interface FeroFullConfig {
  general: {
    default_profile: PermissionProfile;
    auto_seed_skills_on_project_add: boolean;
    workspace_root: string;
    global_config_path: string;
    project_config_path: string;
  };
  llm: {
    active_provider: string;
    active_model: string;
    has_api_key: boolean;
    api_key_env?: string | null;
    think_level: ThinkLevel;
    max_context_tokens: number;
    compaction_threshold_ratio: number;
    stream_enabled: boolean;
    request_timeout_sec: number;
    max_agent_turns?: number;
    max_auto_continues?: number;
  };
  swarm: SwarmConfig;
  permissions: {
    active_profile: PermissionProfile;
    shell_default_timeout_ms: number;
    shell_max_timeout_ms: number;
    allow_always_rules: PermissionRule[];
  };
  automations: {
    enabled: boolean;
    default_cooldown_sec: number;
    default_daily_token_budget: number;
  };
  telemetry: {
    log_level: LogLevel;
    log_dir: string;
    max_log_file_mb: number;
    retain_days: number;
  };
}

export interface ConfigUpdatePatch {
  scope: "project" | "global";
  general?: Partial<FeroFullConfig["general"]>;
  llm?: Partial<FeroFullConfig["llm"]>;
  swarm?: Partial<SwarmConfig>;
  permissions?: Partial<FeroFullConfig["permissions"]>;
  automations?: Partial<FeroFullConfig["automations"]>;
  telemetry?: Partial<FeroFullConfig["telemetry"]>;
}

export interface ConfigUpdateResponse {
  updated: boolean;
  scope: string;
  sections: string[];
  saved_path: string;
}

export interface ResetBreakerResponse {
  reset_count: number;
  pool: ModelPoolEntry[];
}

export interface DoctorProviderCheck {
  provider: string;
  kind: string;
  model: string;
  active: boolean;
  has_api_key: boolean;
  ok: boolean;
  latency_ms: number;
  discovered_models: number;
  error?: string | null;
}

export interface DoctorReport {
  os: string;
  arch: string;
  version: string;
  workspace_root: string;
  profile: PermissionProfile;
  think_level: ThinkLevel;
  uv_available: boolean;
  uv_version?: string | null;
  git_available: boolean;
  git_version?: string | null;
  daemon: {
    status: string;
    pid: number;
    uptime_secs: number;
    daemon_file: string;
  };
  capabilities: CapabilityCounts;
  providers: DoctorProviderCheck[];
  mcp: unknown;
  brain_memory?: BrainMemoryStatus;
  swarm: {
    enabled: boolean;
    multi_provider_routing: boolean;
    max_parallel_agents: number;
    pool_size: number;
    healthy_models: number;
  };
  logs: {
    log_dir: string;
    file_count: number;
  };
}

export interface UiPreferences {
  followAiEdits: boolean;
  autoScrollChat: boolean;
  expandReasoningByDefault: boolean;
  chatDensity: "comfortable" | "compact";
}
