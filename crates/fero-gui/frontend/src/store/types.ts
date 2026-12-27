//! Core state, UI, voice, browser, and swarm types for `FeroWorkbenchState`.

import type {
  AgentProfile,
  AgentState,
  AutomationStatusEntry,
  BrainMemoryStatus,
  CapabilityDescriptor,
  DaemonHealth,
  DoctorReport,
  FailoverRecord,
  FeroFullConfig,
  FileTreeNode,
  InputRequest,
  LoopExitReason,
  McpServerStatus,
  ModelOption,
  ModelPoolEntry,
  PermissionProfile,
  PermissionRule,
  PlanDocument,
  ProjectEntry,
  ProviderPreset,
  SessionSummary,
  ShellRetryTelemetry,
  SnapshotItem,
  SubAgentPhase,
  SubagentInspectResult,
  SubagentMailboxMessage,
  SubagentRunRow,
  SwarmConfig,
  SwarmTaskStatus,
  TaskChecklistItem,
  TerminalOutputLine,
  TerminalTaskInfo,
  ThinkLevel,
  TurnTelemetry,
  UiPreferences,
  VerificationGateResult,
  WaveState,
  WorktreeInfo,
} from "../lib/protocol";
import type {
  AgentIdentity,
  ConnectionState,
  InteractionAnnotationKind,
  InteractionMode,
  InteractionRect,
  InteractionState,
  VoiceStatusSnapshot,
} from "../lib/rpcClient";

export const MAX_SUBAGENT_BUFFER = 8000;

export const MAX_SUBAGENT_TOOL_CALLS = 100;

export const MAX_SUBAGENT_MAILBOX = 64;

export const MAX_TERMINAL_OUTPUT_LINES = 2000;

export const MAX_BROWSER_CONSOLE_EVENTS = 250;

export const MAX_BROWSER_NETWORK_EVENTS = 250;

export type RightDrawerTab =
  | "terminal"
  | "review"
  | "code"
  | "preview"
  | "swarm"
  | "browser"
  | "history";

export type ActiveModalView =
  | null
  | "settings"
  | "automations"
  | "capabilities"
  | "logs";

export interface BrowserFrameState {
  jpeg_base64: string;
  url: string;
  title: string;
  width: number;
  height: number;
  cursor_x: number;
  cursor_y: number;
  action_label?: string;
}

export interface BrowserConsoleLogEntry {
  id: string;
  level: string;
  text: string;
  source?: string;
  timestamp_ms: number;
}

export interface BrowserNetworkLogEntry {
  id: string;
  method: string;
  url: string;
  status?: number;
  failed: boolean;
  error_text?: string;
  timestamp_ms: number;
}

export interface BrowserSandboxState {
  active: boolean;
  url: string;
  title: string;
  pausedByUser: boolean;
  headless: boolean;
  consoleErrorCount: number;
  networkErrorCount: number;
  viewportWidth: number;
  viewportHeight: number;
  binaryPath?: string;
  frame: BrowserFrameState | null;
  consoleEvents: BrowserConsoleLogEntry[];
  networkEvents: BrowserNetworkLogEntry[];
}

export interface InteractionCursorEntry {
  agent_id: string;
  agent_label: string;
  accent_color: string;
  x: number;
  y: number;
  clicking: boolean;
  state: InteractionState;
  updated_at_ms: number;
}

export interface InteractionAnnotationEntry {
  id: string;
  agent_id: string;
  kind: InteractionAnnotationKind;
  rect: InteractionRect;
  label?: string;
  accent_color: string;
  expires_at_ms: number;
}

export interface InteractionConfirmRequest {
  action_id: string;
  agent_id: string;
  summary: string;
  countdown_secs: number;
  received_at_ms: number;
}

export interface InteractionRuntimeState {
  enabled: boolean;
  mode: InteractionMode;
  state: InteractionState;
  holderAgentId: string | null;
  queuedAgents: string[];
  roster: AgentIdentity[];
  cursors: Record<string, InteractionCursorEntry>;
  annotations: Record<string, InteractionAnnotationEntry>;
  confirmRequired: InteractionConfirmRequest | null;
  emergencyReason: string | null;
}

export type VoicePhase =
  | "idle"
  | "listening"
  | "transcribing"
  | "thinking"
  | "speaking"
  | "interrupted"
  | "muted";

export interface VoiceState {
  status: VoiceStatusSnapshot | null;
  phase: VoicePhase;
  vadLevel: number;
  lastError: string | null;
  activeTurnId: string | null;
  interimTranscript: string;
  lastSpokenText: string;
  lastIgnoreReason: string | null;
  micOwner: string;
}

export interface SubagentToolCallEntry {
  call_id: string;
  tool: string;
  args: unknown;
  status: ToolStatus;
  duration_ms?: number;
  error?: string;
}

export interface TaskTimerState {
  started_at_ms: number;
  ended_at_ms?: number | null;
  duration_ms?: number | null;
  budget_secs?: number | null;
}

export interface SubagentLiveBuffer {
  agent_id: string;
  run_id: string;
  role: string;
  task_name: string;
  status: string;
  provider: string;
  model: string;
  previousProvider?: string;
  previousModel?: string;
  isolation: string;
  depth: number;
  preloaded_skills: string[];
  streamText: string;
  reasoningText: string;
  toolCalls: SubagentToolCallEntry[];
  failovers: FailoverRecord[];
  mailbox: SubagentMailboxMessage[];
  tokens_used: number;
  duration_ms: number;
  summary: string;
  changed_files: string[];
  worktree_id?: string | null;
  error?: string | null;
  waveIndex?: number;
  phase?: SubAgentPhase;
  startedAtMs?: number;
  llmWaitMs?: number;
  toolExecMs?: number;
  shellRetries?: ShellRetryTelemetry[];
  updated_at: string;
}

export type ActivityTab =
  | "explorer"
  | "capabilities"
  | "swarm"
  | "automations"
  | "logs"
  | "settings";

export type CenterMode = "preview" | "code" | "diff";

export const UI_PREFS_STORAGE_KEY = "fero.uiPrefs.v1";

export type ToolStatus = "running" | "ok" | "denied" | "err" | "aborted";

export interface LoopBreakerNotice {
  turn: number;
  stream_kind: string;
  reason: string;
  attempt: number;
  switched_to_provider?: string | null;
  switched_to_model?: string | null;
}

export interface CompletionNudgeNotice {
  nudge_count: number;
  max_nudges: number;
  reason: string;
}

export type StreamEntry =
  | { id: string; kind: "user"; text: string }
  | {
      id: string;
      kind: "assistant";
      text: string;
      reasoning?: string;
      streaming: boolean;
      provider?: string;
      model?: string;
      durationMs?: number;
      promptTokens?: number;
      completionTokens?: number;
      totalTokens?: number;
      startedAtMs?: number;
    }
  | { id: string; kind: "notice"; level: string; text: string }
  | {
      id: string;
      kind: "tool";
      call_id: string;
      tool: string;
      args: unknown;
      status: ToolStatus;
      duration_ms?: number;
      output?: unknown;
      error?: string;
    };

export interface BlackboardNotice {
  key: string;
  agent_id: string;
  session_id: string;
  updated_at: string;
}

export interface OpenFileState {
  path: string;
  language: string;
  content: string;
  savedContent: string;
}

export interface LiveCodeStreamState {
  toolCallId: string;
  toolName: string;
  rawArgs: string;
  filePath: string | null;
  content: string;
  oldText: string | null;
  active: boolean;
}

export interface FeroWorkbenchState {
  activityTab: ActivityTab;
  centerMode: CenterMode;
  leftPanelCollapsed: boolean;
  rightChatCollapsed: boolean;
  rightDrawerOpen: boolean;
  rightDrawerTab: RightDrawerTab;
  rightDrawerMaximized: boolean;
  rightDrawerWidth: number;
  activeModalView: ActiveModalView;
  connectionEpoch: number;
  connectionState: ConnectionState;
  projects: ProjectEntry[];
  activeProjectId: string | null;
  activeProject: ProjectEntry | null;
  health: DaemonHealth | null;
  modelOptions: ModelOption[];
  providerPresets: ProviderPreset[];
  thinkLevel: ThinkLevel;
  lastTelemetry: TurnTelemetry | null;
  contextTelemetry: import("../lib/protocol").TokenTelemetry | null;
  contextProfile: import("../lib/protocol").ContextProfile;
  profile: PermissionProfile;
  sessions: SessionSummary[];
  activeSessionId: string | null;
  agentState: AgentState;
  tokensUsed: number;
  maxTokens: number;
  stream: StreamEntry[];
  pendingInputs: InputRequest[];
  snapshots: SnapshotItem[];
  worktrees: WorktreeInfo[];
  swarmTasks: SwarmTaskStatus[];
  swarmConfig: SwarmConfig;
  modelPool: ModelPoolEntry[];
  agentProfiles: AgentProfile[];
  subagentRuns: SubagentRunRow[];
  selectedSubagentId: string | null;
  subagentInspect: SubagentInspectResult | null;
  subagentLive: Record<string, SubagentLiveBuffer>;
  blackboardFeed: BlackboardNotice[];
  capabilities: CapabilityDescriptor[];
  mcpServers: McpServerStatus[];
  automations: AutomationStatusEntry[];
  fileTree: FileTreeNode[];
  openFile: OpenFileState | null;
  liveCodeStream: LiveCodeStreamState | null;
  followAiEdits: boolean;
  fullConfig: FeroFullConfig | null;
  permissionRules: PermissionRule[];
  doctorReport: DoctorReport | null;
  uiPrefs: UiPreferences;
  configRevision: number;
  terminalTasks: TerminalTaskInfo[];
  selectedTerminalTaskId: string | null;
  terminalOutputs: Record<string, TerminalOutputLine[]>;
  taskChecklist: TaskChecklistItem[];
  activePlan: PlanDocument | null;
  verificationGate: VerificationGateResult | null;
  loopBreakerNotice: LoopBreakerNotice | null;
  completionNudge: CompletionNudgeNotice | null;
  loopExitReason: LoopExitReason | null;
  taskTimer: TaskTimerState | null;
  swarmWaves: WaveState[];
  brainMemory: BrainMemoryStatus;
  browser: BrowserSandboxState;
  voice: VoiceState;
  interaction: InteractionRuntimeState;
  errorBanner: string | null;
}

export type FeroStoreState = FeroWorkbenchState;

export interface ActiveModelCapabilities {
  contextWindow: number;
  maxOutputTokens?: number;
  supportsTools: boolean;
  supportsThinking: boolean;
  supportedThinkLevels: ThinkLevel[];
}


export interface SwarmStateSnapshot {
  swarmConfig: SwarmConfig;
  modelPool: ModelPoolEntry[];
  agentProfiles: AgentProfile[];
  subagentRuns: SubagentRunRow[];
}


