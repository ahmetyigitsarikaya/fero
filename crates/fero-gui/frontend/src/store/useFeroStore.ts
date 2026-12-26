//! Deterministic 3-pane AI IDE workbench state with monotonic `connectionEpoch`
//! and strict `activeProjectId` pinning (prevents cross-project races).

import type {
  AgentProfile,
  AgentState,
  AutomationStatusEntry,
  BrainMemoryStatus,
  CapabilityDescriptor,
  ConfigUpdatePatch,
  ConfigUpdateResponse,
  DaemonEvent,
  DaemonHealth,
  DoctorReport,
  EventEnvelope,
  FailoverRecord,
  FeroFullConfig,
  FileTreeNode,
  InputRequest,
  LoopExitReason,
  McpServerStatus,
  ModelListResponse,
  ModelOption,
  ModelPoolEntry,
  ModelPoolResponse,
  ModelSelectResponse,
  PermissionProfile,
  PermissionRule,
  PermissionRuleDeleteResponse,
  PermissionRulesListResponse,
  PlanDocument,
  ProjectEntry,
  ProviderListResponse,
  ProviderModelEntry,
  ProviderModelTogglePayload,
  ProviderModelToggleResponse,
  ProviderPreset,
  ResetBreakerResponse,
  SessionSummary,
  ShellRetryTelemetry,
  SnapshotItem,
  SubAgentPhase,
  SubagentInspectResult,
  SubagentMailboxMessage,
  SubagentMergeResult,
  SubagentReport,
  SubagentRunRow,
  SwarmConfig,
  SwarmTaskStatus,
  TaskChecklistItem,
  TerminalListResponse,
  TerminalOutputLine,
  TerminalOutputResponse,
  TerminalStopResponse,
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
  BrowserDaemonEvent,
  BrowserStatusResponse,
  ConnectionState,
  FeroRpcClient,
  InteractionAnnotationKind,
  InteractionConfig,
  InteractionEvent,
  InteractionMode,
  InteractionRect,
  InteractionState,
  InteractionStatusResponse,
  VoiceConfig,
  VoiceEvent,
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

export function createDefaultBrowserSandboxState(): BrowserSandboxState {
  return {
    active: false,
    url: "",
    title: "",
    pausedByUser: false,
    headless: true,
    consoleErrorCount: 0,
    networkErrorCount: 0,
    viewportWidth: 1280,
    viewportHeight: 800,
    binaryPath: undefined,
    frame: null,
    consoleEvents: [],
    networkEvents: [],
  };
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

export function createDefaultInteractionConfig(): InteractionConfig {
  return {
    enabled: false,
    default_mode: "guide",
    cursor_speed: 1.0,
    prefer_uia_over_vision: true,
    rolling_vision_max_frames: 3,
    vision_max_width: 1280,
    vision_jpeg_quality: 75,
    confirm_destructive_secs: 3,
    max_concurrent_overlay_agents: 4,
  };
}

export function createDefaultInteractionState(): InteractionRuntimeState {
  return {
    enabled: false,
    mode: "off",
    state: "idle",
    holderAgentId: null,
    queuedAgents: [],
    roster: [],
    cursors: {},
    annotations: {},
    confirmRequired: null,
    emergencyReason: null,
  };
}

export function applyInteractionStatus(
  state: FeroWorkbenchState,
  status: InteractionStatusResponse,
): FeroWorkbenchState {
  return {
    ...state,
    interaction: {
      ...state.interaction,
      enabled: status.enabled,
      mode: status.mode,
      state: status.state,
      holderAgentId: status.holder_agent_id ?? null,
      queuedAgents: status.queued_agents ?? [],
    },
  };
}

export function createDefaultBrainMemoryStatus(): BrainMemoryStatus {
  return { connected: false, server_id: null, tools: [] };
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

export function createDefaultVoiceConfig(): VoiceConfig {
  return {
    enabled: false,
    mode: "off",
    language: "tr-TR",
    auto_send: true,
    speak_responses: true,
    barge_in: true,
    barge_in_min_speech_ms: 260,
    barge_in_stop_words: [
      "dur",
      "dur bi",
      "sus",
      "kes",
      "tamam dur",
      "bekle",
      "iptal",
      "stop",
    ],
    vad_silence_ms: 1000,
    vad_threshold: 0.03,
    read_code_blocks: false,
    input_device_id: null,
    stt: {
      provider: "none",
      base_url: "",
      api_key_env: "",
      model: "",
      domain_vocabulary: [],
      filter_hallucinations: true,
      pre_roll_ms: 450,
    },
    tts: {
      provider: "none",
      base_url: "",
      api_key_env: "",
      model: "",
      voice: "",
      speed: 1.0,
      format: "mp3",
    },
  };
}

export function createDefaultVoiceState(): VoiceState {
  return {
    status: null,
    phase: "idle",
    vadLevel: 0,
    lastError: null,
    activeTurnId: null,
    interimTranscript: "",
    lastSpokenText: "",
    lastIgnoreReason: null,
    micOwner: "main",
  };
}

function deriveVoiceStatusFromConfig(
  config: VoiceConfig,
  prev: VoiceStatusSnapshot | null,
): VoiceStatusSnapshot {
  const sttActive = config.enabled && config.mode !== "off" && config.stt.provider !== "none";
  const ttsActive =
    config.enabled &&
    config.mode !== "off" &&
    config.speak_responses &&
    config.tts.provider !== "none";
  return {
    active: sttActive || ttsActive,
    stt_active: sttActive,
    tts_active: ttsActive,
    config,
    stt_has_key: prev?.stt_has_key ?? false,
    tts_has_key: prev?.tts_has_key ?? false,
  };
}

export function applyVoiceStatus(
  state: FeroWorkbenchState,
  status: VoiceStatusSnapshot,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      status,
    },
  };
}

export function setVoicePhase(
  state: FeroWorkbenchState,
  phase: VoicePhase,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      phase,
    },
  };
}

export function setVoiceVadLevel(
  state: FeroWorkbenchState,
  vadLevel: number,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      vadLevel,
    },
  };
}

export function setVoiceError(
  state: FeroWorkbenchState,
  lastError: string | null,
): FeroWorkbenchState {
  return {
    ...state,
    voice: {
      ...state.voice,
      lastError,
    },
  };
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

export function createDefaultSwarmConfig(): SwarmConfig {
  return {
    enabled: true,
    multi_provider_routing: false,
    allowed_providers: [],
    max_cost_tier: "high",
    auto_failover: true,
    max_parallel_agents: 4,
    max_depth: 2,
    max_swarm_tokens: 250_000,
    default_subagent_max_turns: 20,
    default_subagent_max_tokens: 48_000,
    subagent_turn_timeout_sec: 180,
    subagent_total_timeout_sec: 900,
    auto_merge_verified: false,
    max_tool_loop_repeats: 3,
  };
}

/** Append streaming text while strictly clamping total length to `maxChars` (keeping the latest tail). */
export function appendBoundedBuffer(
  existing: string,
  delta: string,
  maxChars: number = MAX_SUBAGENT_BUFFER,
): string {
  if (!delta) return existing.length > maxChars ? existing.slice(-maxChars) : existing;
  const combined = existing + delta;
  if (combined.length <= maxChars) return combined;
  return combined.slice(combined.length - maxChars);
}

function createEmptySubagentBuffer(
  agentId: string,
  runId: string,
): SubagentLiveBuffer {
  return {
    agent_id: agentId,
    run_id: runId,
    role: "worker",
    task_name: agentId,
    status: "running",
    provider: "",
    model: "",
    isolation: "worktree",
    depth: 0,
    preloaded_skills: [],
    streamText: "",
    reasoningText: "",
    toolCalls: [],
    failovers: [],
    mailbox: [],
    tokens_used: 0,
    duration_ms: 0,
    summary: "",
    changed_files: [],
    worktree_id: null,
    error: null,
    updated_at: new Date().toISOString(),
  };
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

export function createDefaultUiPrefs(): UiPreferences {
  return {
    followAiEdits: true,
    autoScrollChat: true,
    expandReasoningByDefault: false,
    chatDensity: "comfortable",
  };
}

export function loadUiPrefs(): UiPreferences {
  const defaults = createDefaultUiPrefs();
  try {
    if (typeof window === "undefined" || !window.localStorage) return defaults;
    const raw = window.localStorage.getItem(UI_PREFS_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed = JSON.parse(raw) as Partial<UiPreferences>;
    return {
      followAiEdits:
        typeof parsed.followAiEdits === "boolean"
          ? parsed.followAiEdits
          : defaults.followAiEdits,
      autoScrollChat:
        typeof parsed.autoScrollChat === "boolean"
          ? parsed.autoScrollChat
          : defaults.autoScrollChat,
      expandReasoningByDefault:
        typeof parsed.expandReasoningByDefault === "boolean"
          ? parsed.expandReasoningByDefault
          : defaults.expandReasoningByDefault,
      chatDensity:
        parsed.chatDensity === "compact" || parsed.chatDensity === "comfortable"
          ? parsed.chatDensity
          : defaults.chatDensity,
    };
  } catch {
    return defaults;
  }
}

export function saveUiPrefs(prefs: UiPreferences): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(UI_PREFS_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Ignore storage quota or restricted context errors
  }
}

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

/**
 * Incrementally extract and unescape a JSON string property from a partially-streamed JSON object.
 * Handles `\n`, `\r`, `\t`, `\"`, `\\`, and `\uXXXX` cleanly even before the closing quote arrives.
 */
export function extractPartialJsonStringField(raw: string, key: string): string | null {
  const needle = `"${key}"`;
  const keyIdx = raw.indexOf(needle);
  if (keyIdx < 0) return null;
  let i = keyIdx + needle.length;
  while (i < raw.length && /\s/.test(raw[i])) i++;
  if (raw[i] !== ":") return null;
  i++;
  while (i < raw.length && /\s/.test(raw[i])) i++;
  if (raw[i] !== '"') return null;
  i++;

  let out = "";
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === '"') {
      return out;
    }
    if (ch === "\\") {
      if (i + 1 >= raw.length) break;
      const esc = raw[i + 1];
      switch (esc) {
        case "n":
          out += "\n";
          i += 2;
          break;
        case "r":
          out += "\r";
          i += 2;
          break;
        case "t":
          out += "\t";
          i += 2;
          break;
        case '"':
          out += '"';
          i += 2;
          break;
        case "\\":
          out += "\\";
          i += 2;
          break;
        case "/":
          out += "/";
          i += 2;
          break;
        case "u":
          if (i + 5 < raw.length) {
            const hex = raw.slice(i + 2, i + 6);
            const code = Number.parseInt(hex, 16);
            if (!Number.isNaN(code)) {
              out += String.fromCharCode(code);
            }
            i += 6;
          } else {
            return out;
          }
          break;
        default:
          out += esc;
          i += 2;
          break;
      }
    } else {
      out += ch;
      i++;
    }
  }
  return out;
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

export function createInitialState(): FeroWorkbenchState {
  const uiPrefs = loadUiPrefs();
  return {
    activityTab: "explorer",
    centerMode: "code",
    leftPanelCollapsed: false,
    rightChatCollapsed: false,
    rightDrawerOpen: false,
    rightDrawerTab: "terminal",
    rightDrawerMaximized: false,
    rightDrawerWidth: 520,
    activeModalView: null,
    connectionEpoch: 0,
    connectionState: "disconnected",
    projects: [],
    activeProjectId: null,
    activeProject: null,
    health: null,
    modelOptions: [],
    providerPresets: [],
    thinkLevel: "off",
    lastTelemetry: null,
    contextTelemetry: null,
    contextProfile: "balanced",
    profile: "dev",
    sessions: [],
    activeSessionId: null,
    agentState: "idle",
    tokensUsed: 0,
    maxTokens: 32768,
    stream: [],
    pendingInputs: [],
    snapshots: [],
    worktrees: [],
    swarmTasks: [],
    swarmConfig: createDefaultSwarmConfig(),
    modelPool: [],
    agentProfiles: [],
    subagentRuns: [],
    selectedSubagentId: null,
    subagentInspect: null,
    subagentLive: {},
    blackboardFeed: [],
    capabilities: [],
    mcpServers: [],
    automations: [],
    fileTree: [],
    openFile: null,
    liveCodeStream: null,
    followAiEdits: uiPrefs.followAiEdits,
    fullConfig: null,
    permissionRules: [],
    doctorReport: null,
    uiPrefs,
    configRevision: 0,
    terminalTasks: [],
    selectedTerminalTaskId: null,
    terminalOutputs: {},
    taskChecklist: [],
    activePlan: null,
    verificationGate: null,
    loopBreakerNotice: null,
    completionNudge: null,
    loopExitReason: null,
    taskTimer: null,
    swarmWaves: [],
    brainMemory: createDefaultBrainMemoryStatus(),
    browser: createDefaultBrowserSandboxState(),
    voice: createDefaultVoiceState(),
    interaction: createDefaultInteractionState(),
    errorBanner: null,
  };
}

let entrySeq = 1;
function nextEntryId(prefix: string): string {
  return `${prefix}-${entrySeq++}`;
}

/**
 * Synchronously switch active project: bumps `connectionEpoch`, pins `activeProjectId`,
 * and clears all transient UI state from the previous project so nothing leaks across workspaces.
 */
export function beginProjectSwitch(
  state: FeroWorkbenchState,
  project: ProjectEntry,
): FeroWorkbenchState {
  return {
    ...state,
    connectionEpoch: state.connectionEpoch + 1,
    connectionState: "connecting",
    activeProjectId: project.id,
    activeProject: project,
    health: null,
    modelOptions: [],
    providerPresets: [],
    thinkLevel: "off",
    lastTelemetry: null,
    contextTelemetry: null,
    contextProfile: "balanced",
    sessions: [],
    activeSessionId: null,
    agentState: "idle",
    tokensUsed: 0,
    stream: [],
    pendingInputs: [],
    snapshots: [],
    worktrees: [],
    swarmTasks: [],
    swarmConfig: createDefaultSwarmConfig(),
    modelPool: [],
    agentProfiles: [],
    subagentRuns: [],
    selectedSubagentId: null,
    subagentInspect: null,
    subagentLive: {},
    blackboardFeed: [],
    capabilities: [],
    mcpServers: [],
    automations: [],
    fileTree: [],
    openFile: null,
    liveCodeStream: null,
    fullConfig: null,
    permissionRules: [],
    doctorReport: null,
    terminalTasks: [],
    selectedTerminalTaskId: null,
    terminalOutputs: {},
    taskChecklist: [],
    activePlan: null,
    verificationGate: null,
    loopBreakerNotice: null,
    completionNudge: null,
    loopExitReason: null,
    taskTimer: null,
    swarmWaves: [],
    brainMemory: createDefaultBrainMemoryStatus(),
    browser: createDefaultBrowserSandboxState(),
    voice: createDefaultVoiceState(),
    interaction: createDefaultInteractionState(),
    errorBanner: null,
  };
}

/**
 * Refresh the project list WITHOUT ever jumping `activeProjectId` to `projects[0]`
 * when `activeProjectId` is already pinned and still present in the registry.
 */
export function mergeProjectList(
  state: FeroWorkbenchState,
  projects: ProjectEntry[],
): FeroWorkbenchState {
  if (!state.activeProjectId) {
    return { ...state, projects };
  }
  const pinned = projects.find((p) => p.id === state.activeProjectId) ?? null;
  if (pinned) {
    return {
      ...state,
      projects,
      activeProjectId: pinned.id,
      activeProject: pinned,
    };
  }
  // Pinned project was removed from the registry
  return {
    ...state,
    projects,
    activeProjectId: null,
    activeProject: null,
  };
}

function getActiveProviderAndModel(state: FeroWorkbenchState): {
  provider?: string;
  model?: string;
} {
  const activeOpt = state.modelOptions.find((m) => m.is_active || m.active);
  const provider =
    state.health?.active_provider || state.health?.provider || activeOpt?.id || undefined;
  const model =
    state.health?.active_model || state.health?.model || activeOpt?.model || undefined;
  return { provider, model };
}

export interface ActiveModelCapabilities {
  contextWindow: number;
  maxOutputTokens?: number;
  supportsTools: boolean;
  supportsThinking: boolean;
  supportedThinkLevels: ThinkLevel[];
}

export function resolveActiveModelCapabilities(
  modelOptions: ModelOption[],
  activeProvider?: string | null,
  activeModel?: string | null,
  health?: DaemonHealth | null,
): ActiveModelCapabilities {
  const opt =
    (activeProvider
      ? modelOptions.find((m) => m.id === activeProvider || m.provider === activeProvider)
      : undefined) ?? modelOptions.find((m) => m.is_active || m.active);

  const targetModel = activeModel || opt?.model || health?.active_model || health?.model;
  const entry: ProviderModelEntry | undefined =
    targetModel && opt?.models
      ? opt.models.find((m) => m.id === targetModel)
      : undefined;

  const contextWindow =
    (entry?.context_window && entry.context_window > 0 ? entry.context_window : null) ??
    (opt?.context_window && opt.context_window > 0 ? opt.context_window : null) ??
    (health?.max_context_tokens && health.max_context_tokens > 0
      ? health.max_context_tokens
      : null) ??
    32768;

  const maxOutputTokens =
    entry?.max_output_tokens ?? opt?.max_output_tokens ?? undefined;

  const supportsTools = entry?.supports_tools ?? opt?.supports_tools ?? true;

  const supportsThinking =
    entry?.supports_thinking ?? opt?.supports_thinking ?? health?.supports_thinking ?? false;

  let supportedThinkLevels: ThinkLevel[] = [];
  if (supportsThinking) {
    if (entry?.supported_think_levels && entry.supported_think_levels.length > 0) {
      supportedThinkLevels = entry.supported_think_levels;
    } else if (opt?.supported_think_levels && opt.supported_think_levels.length > 0) {
      supportedThinkLevels = opt.supported_think_levels;
    } else if (health?.supported_think_levels && health.supported_think_levels.length > 0) {
      supportedThinkLevels = health.supported_think_levels;
    } else {
      supportedThinkLevels = ["off", "low", "medium", "high"];
    }
  }

  return {
    contextWindow,
    maxOutputTokens: maxOutputTokens ?? undefined,
    supportsTools,
    supportsThinking,
    supportedThinkLevels,
  };
}

/** Epoch-guarded event application: silently drops late events from superseded project connections. */
export function applyDaemonEventForEpoch(
  state: FeroWorkbenchState,
  eventEpoch: number,
  event: DaemonEvent | BrowserDaemonEvent | VoiceEvent | InteractionEvent,
): FeroWorkbenchState {
  if (eventEpoch !== state.connectionEpoch) {
    return state;
  }
  return applyDaemonEvent(state, event);
}

/** Pure reducer applying live `DaemonEvent` updates to workbench state. */
export function applyDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent | BrowserDaemonEvent | VoiceEvent | InteractionEvent,
): FeroWorkbenchState {
  if (event.type === "interaction_state_changed") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        enabled: event.enabled,
        mode: event.mode,
        state: event.state,
        confirmRequired:
          event.state === "awaiting_confirm"
            ? state.interaction.confirmRequired
            : null,
        emergencyReason:
          event.state === "paused_by_user"
            ? state.interaction.emergencyReason
            : null,
        ...(event.enabled && event.mode !== "off"
          ? {}
          : { cursors: {}, annotations: {} }),
      },
    };
  }
  if (event.type === "interaction_cursor_update") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        cursors: {
          ...state.interaction.cursors,
          [event.agent_id]: {
            agent_id: event.agent_id,
            agent_label: event.display_name || event.agent_label,
            accent_color: event.color_hex || event.accent_color || "#3b82f6",
            x: event.x,
            y: event.y,
            clicking: event.clicking,
            state: event.state,
            updated_at_ms: Date.now(),
          },
        },
      },
    };
  }
  if (event.type === "interaction_annotation_upsert") {
    const ttl = event.ttl_ms > 0 ? event.ttl_ms : 4000;
    return {
      ...state,
      interaction: {
        ...state.interaction,
        annotations: {
          ...state.interaction.annotations,
          [event.id]: {
            id: event.id,
            agent_id: event.agent_id,
            kind: event.kind,
            rect: event.rect,
            label: event.label || event.display_name,
            accent_color: event.color_hex || event.accent_color || "#3b82f6",
            expires_at_ms: Date.now() + ttl,
          },
        },
      },
    };
  }
  if (event.type === "interaction_annotation_clear") {
    if (!event.agent_id) {
      return {
        ...state,
        interaction: {
          ...state.interaction,
          annotations: {},
        },
      };
    }
    const nextAnnotations: Record<string, InteractionAnnotationEntry> = {};
    for (const [id, item] of Object.entries(state.interaction.annotations)) {
      if (item.agent_id !== event.agent_id) {
        nextAnnotations[id] = item;
      }
    }
    return {
      ...state,
      interaction: {
        ...state.interaction,
        annotations: nextAnnotations,
      },
    };
  }
  if (event.type === "interaction_lease_changed") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        holderAgentId: event.holder_agent_id ?? null,
        queuedAgents: event.queued_agents ?? [],
      },
    };
  }
  if (event.type === "interaction_roster_updated") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        roster: event.agents ?? [],
      },
    };
  }
  if (event.type === "interaction_confirm_required") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        state: "awaiting_confirm",
        confirmRequired: {
          action_id: event.action_id,
          agent_id: event.agent_id,
          summary: event.summary,
          countdown_secs: Math.max(1, event.countdown_secs || 3),
          received_at_ms: Date.now(),
        },
      },
    };
  }
  if (event.type === "interaction_emergency_takeover") {
    return {
      ...state,
      interaction: {
        ...state.interaction,
        state: "paused_by_user",
        emergencyReason: event.reason,
        confirmRequired: null,
      },
    };
  }
  if (event.type === "browser_state_changed") {
    const becameActive = !state.browser.active && event.active;
    return {
      ...state,
      ...(becameActive
        ? { rightDrawerOpen: true, rightDrawerTab: "browser" as const }
        : {}),
      browser: {
        ...state.browser,
        active: event.active,
        url: event.url,
        title: event.title,
        pausedByUser: event.paused_by_user,
        headless: event.headless,
        consoleErrorCount: event.console_error_count,
        networkErrorCount: event.network_error_count,
        frame: event.active ? state.browser.frame : null,
      },
    };
  }

  if (event.type === "browser_frame") {
    return {
      ...state,
      browser: {
        ...state.browser,
        active: true,
        url: event.url || state.browser.url,
        title: event.title || state.browser.title,
        viewportWidth: event.width > 0 ? event.width : state.browser.viewportWidth,
        viewportHeight: event.height > 0 ? event.height : state.browser.viewportHeight,
        frame: {
          jpeg_base64: event.jpeg_base64,
          url: event.url,
          title: event.title,
          width: event.width,
          height: event.height,
          cursor_x: event.cursor_x,
          cursor_y: event.cursor_y,
          action_label: event.action_label,
        },
      },
    };
  }

  if (event.type === "browser_console_event") {
    const nextEvents = [
      ...state.browser.consoleEvents,
      {
        id: nextEntryId("bcon"),
        level: event.level,
        text: event.text,
        source: event.source,
        timestamp_ms: event.timestamp_ms,
      },
    ];
    const bounded =
      nextEvents.length > MAX_BROWSER_CONSOLE_EVENTS
        ? nextEvents.slice(nextEvents.length - MAX_BROWSER_CONSOLE_EVENTS)
        : nextEvents;
    return {
      ...state,
      browser: {
        ...state.browser,
        consoleEvents: bounded,
      },
    };
  }

  if (event.type === "browser_network_event") {
    const nextEvents = [
      ...state.browser.networkEvents,
      {
        id: nextEntryId("bnet"),
        method: event.method,
        url: event.url,
        status: event.status,
        failed: event.failed,
        error_text: event.error_text,
        timestamp_ms: event.timestamp_ms,
      },
    ];
    const bounded =
      nextEvents.length > MAX_BROWSER_NETWORK_EVENTS
        ? nextEvents.slice(nextEvents.length - MAX_BROWSER_NETWORK_EVENTS)
        : nextEvents;
    return {
      ...state,
      browser: {
        ...state.browser,
        networkEvents: bounded,
      },
    };
  }

  if (event.type === "voice_speech_started") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "speaking",
        activeTurnId: event.turn_id,
        lastError: null,
      },
    };
  }

  if (event.type === "voice_audio_chunk") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "speaking",
        activeTurnId: event.turn_id,
        lastSpokenText: event.text || state.voice.lastSpokenText,
      },
    };
  }

  if (event.type === "voice_speech_ended") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: state.voice.phase === "speaking" ? "idle" : state.voice.phase,
        activeTurnId:
          state.voice.activeTurnId === event.turn_id ? null : state.voice.activeTurnId,
      },
    };
  }

  if (event.type === "voice_playback_stopped") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: state.voice.phase === "speaking" ? "idle" : state.voice.phase,
        activeTurnId: null,
      },
    };
  }

  if (event.type === "voice_config_changed") {
    return {
      ...state,
      voice: {
        ...state.voice,
        status: deriveVoiceStatusFromConfig(event.config, state.voice.status),
      },
      fullConfig: state.fullConfig
        ? ({
            ...state.fullConfig,
            voice: event.config,
          } as FeroFullConfig)
        : null,
    };
  }

  if (event.type === "voice_error") {
    return {
      ...state,
      voice: {
        ...state.voice,
        lastError: event.message,
        phase:
          state.voice.phase === "transcribing" || state.voice.phase === "speaking"
            ? "idle"
            : state.voice.phase,
      },
    };
  }

  if (event.type === "voice_transcript_ignored") {
    return {
      ...state,
      voice: {
        ...state.voice,
        lastIgnoreReason: event.reason,
        phase: state.voice.phase === "transcribing" ? "idle" : state.voice.phase,
      },
    };
  }

  if (event.type === "voice_mic_focus_changed") {
    return {
      ...state,
      voice: {
        ...state.voice,
        micOwner: event.owner_window,
      },
    };
  }

  if (event.type === "voice_interrupted") {
    return {
      ...state,
      voice: {
        ...state.voice,
        phase: "interrupted",
        activeTurnId: null,
        lastError: null,
      },
    };
  }

  switch (event.type) {
    case "session_created":
      return {
        ...state,
        activeSessionId: event.session_id,
        profile: event.profile,
        activePlan: null,
        verificationGate: null,
        loopBreakerNotice: null,
        completionNudge: null,
        taskTimer: null,
        swarmWaves: [],
      };

    case "agent_state_changed": {
      const isTerminal =
        event.current === "idle" ||
        event.current === "completed" ||
        event.current === "failed" ||
        event.current === "cancelled";
      const nextStream = state.stream.map((item) => {
        if (item.kind === "assistant" && item.streaming && isTerminal) {
          return { ...item, streaming: false };
        }
        if (item.kind === "tool" && item.status === "running" && isTerminal) {
          return {
            ...item,
            status: "err" as const,
            error:
              item.error ??
              (event.reason
                ? `Stopped (${event.current}): ${event.reason}`
                : `Reconciled on agent ${event.current}`),
          };
        }
        return item;
      });
      if (
        event.reason &&
        (event.current === "failed" || event.current === "cancelled")
      ) {
        nextStream.push({
          id: nextEntryId("notice"),
          kind: "notice",
          level: event.current === "failed" ? "error" : "warn",
          text: `${event.current}: ${event.reason}`,
        });
      }
      return {
        ...state,
        agentState: event.current,
        liveCodeStream: isTerminal ? null : state.liveCodeStream,
        stream: nextStream,
      };
    }

    case "token_delta": {
      const addedTokens = Math.max(1, Math.floor(event.delta.length / 4));
      const { provider, model } = getActiveProviderAndModel(state);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          text: last.text + event.delta,
          provider: last.provider ?? provider,
          model: last.model ?? model,
          startedAtMs: last.startedAtMs ?? Date.now(),
        };
        return {
          ...state,
          tokensUsed: state.tokensUsed + addedTokens,
          stream: updated,
        };
      }
      return {
        ...state,
        tokensUsed: state.tokensUsed + addedTokens,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: event.delta,
            streaming: true,
            provider,
            model,
            startedAtMs: Date.now(),
          },
        ],
      };
    }

    case "reasoning_delta": {
      const { provider, model } = getActiveProviderAndModel(state);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          reasoning: (last.reasoning ?? "") + event.delta,
          provider: last.provider ?? provider,
          model: last.model ?? model,
          startedAtMs: last.startedAtMs ?? Date.now(),
        };
        return {
          ...state,
          stream: updated,
        };
      }
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: "",
            reasoning: event.delta,
            streaming: true,
            provider,
            model,
            startedAtMs: Date.now(),
          },
        ],
      };
    }

    case "user_message": {
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "user" && last.text === event.content) {
        return {
          ...state,
          verificationGate: null,
          loopBreakerNotice: null,
          completionNudge: null,
        };
      }
      return {
        ...state,
        verificationGate: null,
        loopBreakerNotice: null,
        completionNudge: null,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("user"),
            kind: "user",
            text: event.content,
          },
        ],
      };
    }

    case "model_changed": {
      const updatedOptions = state.modelOptions.map((opt) => {
        const match = opt.id === event.provider || opt.provider === event.provider;
        return {
          ...opt,
          is_active: match,
          active: match,
          model: match ? event.model : opt.model,
        };
      });
      const caps = resolveActiveModelCapabilities(
        updatedOptions,
        event.provider,
        event.model,
        state.health,
      );
      return {
        ...state,
        thinkLevel: event.think_level,
        modelOptions: updatedOptions,
        maxTokens: caps.contextWindow,
        health: state.health
          ? {
              ...state.health,
              provider: event.provider,
              active_provider: event.provider,
              model: event.model,
              active_model: event.model,
              max_context_tokens: caps.contextWindow,
              think_level: event.think_level,
              supports_thinking: caps.supportsThinking,
              supported_think_levels: caps.supportedThinkLevels,
            }
          : null,
      };
    }

    case "context_telemetry_updated": {
      return {
        ...state,
        contextTelemetry: event.telemetry,
        contextProfile: event.telemetry.profile,
        tokensUsed:
          event.telemetry.active_context_tokens > 0
            ? event.telemetry.active_context_tokens
            : state.tokensUsed,
        maxTokens:
          event.telemetry.context_window > 0
            ? event.telemetry.context_window
            : state.maxTokens,
      };
    }

    case "context_hard_reset": {
      if (event.before_tokens <= 0 && event.after_tokens <= 0) {
        return state;
      }
      const beforeK = (event.before_tokens / 1000).toFixed(1);
      const afterK = (event.after_tokens / 1000).toFixed(1);
      return {
        ...state,
        tokensUsed: event.after_tokens > 0 ? event.after_tokens : state.tokensUsed,
        stream: [
          ...state.stream,
          {
            id: `ctx-reset-${Date.now()}`,
            kind: "notice",
            level: "info",
            text: `⚡ Bağlam temizlendi (${beforeK}K → ${afterK}K token)`,
          },
        ],
      };
    }

    case "turn_telemetry": {
      const totalTokens = event.prompt_tokens + event.completion_tokens;
      let nextStream = state.stream;
      for (let i = state.stream.length - 1; i >= 0; i--) {
        const entry = state.stream[i];
        if (entry.kind === "assistant") {
          nextStream = [...state.stream];
          nextStream[i] = {
            ...entry,
            provider: entry.provider ?? event.provider,
            model: entry.model ?? event.model,
            durationMs: entry.durationMs ?? event.duration_ms,
            promptTokens: entry.promptTokens ?? event.prompt_tokens,
            completionTokens: entry.completionTokens ?? event.completion_tokens,
            totalTokens: entry.totalTokens ?? (totalTokens > 0 ? totalTokens : undefined),
          };
          break;
        }
      }
      return {
        ...state,
        tokensUsed: totalTokens > 0 ? totalTokens : state.tokensUsed,
        stream: nextStream,
        lastTelemetry: {
          agent_id: event.agent_id,
          provider: event.provider,
          model: event.model,
          ttft_ms: event.ttft_ms,
          duration_ms: event.duration_ms,
          prompt_tokens: event.prompt_tokens,
          completion_tokens: event.completion_tokens,
          tokens_per_sec: event.tokens_per_sec,
        },
      };
    }

    case "message_completed": {
      const active = getActiveProviderAndModel(state);
      const computedTotal =
        event.total_tokens ??
        (event.prompt_tokens !== undefined || event.completion_tokens !== undefined
          ? (event.prompt_tokens ?? 0) + (event.completion_tokens ?? 0)
          : undefined);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          text: last.text || event.message,
          streaming: false,
          provider: event.provider ?? last.provider ?? active.provider,
          model: event.model ?? last.model ?? active.model,
          durationMs:
            event.duration_ms ??
            last.durationMs ??
            (last.startedAtMs ? Math.max(0, Date.now() - last.startedAtMs) : undefined),
          promptTokens: event.prompt_tokens ?? last.promptTokens,
          completionTokens: event.completion_tokens ?? last.completionTokens,
          totalTokens: computedTotal ?? last.totalTokens,
        };
        return { ...state, stream: updated };
      }
      if (!event.message) return state;
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: event.message,
            streaming: false,
            provider: event.provider ?? active.provider,
            model: event.model ?? active.model,
            durationMs: event.duration_ms,
            promptTokens: event.prompt_tokens,
            completionTokens: event.completion_tokens,
            totalTokens: computedTotal,
          },
        ],
      };
    }

    case "tool_call_started": {
      const closed = state.stream.map((item, idx) =>
        idx === state.stream.length - 1 &&
        item.kind === "assistant" &&
        item.streaming
          ? { ...item, streaming: false }
          : item,
      );
      const existingIdx = closed.findIndex(
        (item) => item.kind === "tool" && item.call_id === event.call_id,
      );
      if (existingIdx >= 0) {
        const updated = [...closed];
        const existing = updated[existingIdx];
        if (existing.kind === "tool") {
          updated[existingIdx] = {
            ...existing,
            tool: event.tool,
            args: event.args,
            status: "running",
          };
          return { ...state, stream: updated };
        }
      }
      return {
        ...state,
        stream: [
          ...closed,
          {
            id: nextEntryId("tool"),
            kind: "tool",
            call_id: event.call_id,
            tool: event.tool,
            args: event.args,
            status: "running",
          },
        ],
      };
    }

    case "tool_call_args_delta": {
      const prevRaw =
        state.liveCodeStream && state.liveCodeStream.toolCallId === event.tool_call_id
          ? state.liveCodeStream.rawArgs
          : "";
      const rawArgs = prevRaw + event.arguments_delta;
      const filePath =
        extractPartialJsonStringField(rawArgs, "path") ??
        (state.liveCodeStream?.toolCallId === event.tool_call_id
          ? state.liveCodeStream.filePath
          : null);
      const content =
        event.tool_name === "edit_file"
          ? extractPartialJsonStringField(rawArgs, "new_text") ?? ""
          : extractPartialJsonStringField(rawArgs, "content") ?? "";
      const oldText =
        event.tool_name === "edit_file"
          ? extractPartialJsonStringField(rawArgs, "old_text")
          : null;

      return {
        ...state,
        centerMode:
          state.followAiEdits && filePath ? "code" : state.centerMode,
        activityTab:
          state.followAiEdits && filePath ? "explorer" : state.activityTab,
        liveCodeStream: {
          toolCallId: event.tool_call_id,
          toolName: event.tool_name,
          rawArgs,
          filePath,
          content,
          oldText,
          active: true,
        },
      };
    }

    case "tool_call_finished": {
      const nextLiveStream =
        state.liveCodeStream && state.liveCodeStream.toolCallId === event.call_id
          ? null
          : state.liveCodeStream;
      const status: ToolStatus = event.ok
        ? "ok"
        : event.error?.toLowerCase().includes("denied")
          ? "denied"
          : "err";
      // Strictly reconcile by exact call_id (never fuzzy-match by tool name or index)
      const idx = state.stream.findIndex(
        (item) => item.kind === "tool" && item.call_id === event.call_id,
      );
      if (idx >= 0) {
        const existing = state.stream[idx];
        if (existing.kind === "tool") {
          const updated = [...state.stream];
          updated[idx] = {
            ...existing,
            status,
            duration_ms: event.duration_ms,
            output: event.output,
            error: event.error,
          };
          return { ...state, liveCodeStream: nextLiveStream, stream: updated };
        }
      }
      return {
        ...state,
        liveCodeStream: nextLiveStream,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("tool"),
            kind: "tool",
            call_id: event.call_id,
            tool: event.tool,
            args: {},
            status,
            duration_ms: event.duration_ms,
            output: event.output,
            error: event.error,
          },
        ],
      };
    }

    case "input_requested": {
      const exists = state.pendingInputs.some(
        (r) => r.request_id === event.request.request_id,
      );
      return {
        ...state,
        activeSessionId: state.activeSessionId ?? event.request.session_id,
        agentState: "waiting_for_user",
        pendingInputs: exists
          ? state.pendingInputs
          : [...state.pendingInputs, event.request],
      };
    }

    case "input_resolved":
      return {
        ...state,
        pendingInputs: state.pendingInputs.filter(
          (r) => r.request_id !== event.request_id,
        ),
      };

    case "profile_changed":
      return {
        ...state,
        profile: event.current,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "info",
            text: `Permission profile switched to ${event.current.toUpperCase()}.`,
          },
        ],
      };

    case "blackboard_updated":
      return {
        ...state,
        blackboardFeed: [
          {
            key: event.key,
            agent_id: event.agent_id,
            session_id: event.session_id,
            updated_at: new Date().toISOString(),
          },
          ...state.blackboardFeed.slice(0, 49),
        ],
      };

    case "snapshot_created":
      return {
        ...state,
        snapshots: [
          {
            id: event.snapshot_id,
            label: event.label,
            git_ref: event.git_ref ?? null,
            created_at: new Date().toISOString(),
          },
          ...state.snapshots,
        ],
      };

    case "capability_index_updated":
      return {
        ...state,
        health: state.health
          ? {
              ...state.health,
              capabilities: {
                total: event.total,
                skills: event.skills,
                python_tools: event.python_tools,
                mcp_tools: event.mcp_tools,
                slash_commands: event.slash_commands,
                automations: event.automations,
              },
            }
          : null,
      };

    case "automation_triggered":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "info",
            text: `Automation "${event.automation}" triggered (${event.trigger}).`,
          },
        ],
      };

    case "budget_warning":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: "warn",
            text: `Automation "${event.automation}" paused (${event.used_today}/${event.budget} tokens).`,
          },
        ],
      };

    case "subagent_spawned": {
      const now = new Date().toISOString();
      const prevBuf = state.subagentLive[event.agent_id];
      const nextBuf: SubagentLiveBuffer = {
        ...(prevBuf ?? createEmptySubagentBuffer(event.agent_id, event.run_id)),
        agent_id: event.agent_id,
        run_id: event.run_id,
        role: event.role,
        task_name: event.task_name,
        status: "running",
        provider: event.provider,
        model: event.model,
        isolation: event.isolation,
        depth: event.depth,
        preloaded_skills: event.preloaded_skills ?? prevBuf?.preloaded_skills ?? [],
        error: null,
        updated_at: now,
      };
      const existingIdx = state.subagentRuns.findIndex(
        (r) => r.agent_id === event.agent_id,
      );
      const runRow: SubagentRunRow = {
        agent_id: event.agent_id,
        run_id: event.run_id,
        session_id: state.activeSessionId ?? "",
        task_name: event.task_name,
        role: event.role,
        status: "running",
        provider: event.provider,
        model: event.model,
        isolation: event.isolation,
        depth: event.depth,
        worktree_id: null,
        worktree_path: null,
        worktree_preserved: false,
        tokens_used: 0,
        duration_ms: 0,
        summary: "",
        changed_files_json: "[]",
        failover_history_json: "[]",
        messages_checkpoint_json: "[]",
        failure_kind: null,
        error: null,
        created_at: now,
        updated_at: now,
      };
      const nextRuns =
        existingIdx >= 0
          ? state.subagentRuns.map((r, i) =>
              i === existingIdx ? { ...r, ...runRow, created_at: r.created_at } : r,
            )
          : [runRow, ...state.subagentRuns].slice(0, 100);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
        selectedSubagentId: state.selectedSubagentId ?? event.agent_id,
      };
    }

    case "subagent_status_changed": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        status: event.status,
        error:
          event.reason && (event.status === "failed" || event.status === "cancelled")
            ? event.reason
            : prevBuf.error,
        updated_at: now,
      };
      const nextRuns = state.subagentRuns.map((r) =>
        r.agent_id === event.agent_id
          ? {
              ...r,
              status: event.status,
              error:
                event.reason && (event.status === "failed" || event.status === "cancelled")
                  ? event.reason
                  : r.error,
              updated_at: now,
            }
          : r,
      );
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }

    case "subagent_token_delta": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const addedTokens = Math.max(1, Math.floor(event.delta.length / 4));
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            streamText: appendBoundedBuffer(
              prevBuf.streamText,
              event.delta,
              MAX_SUBAGENT_BUFFER,
            ),
            tokens_used: prevBuf.tokens_used + addedTokens,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "subagent_reasoning_delta": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            reasoningText: appendBoundedBuffer(
              prevBuf.reasoningText,
              event.delta,
              MAX_SUBAGENT_BUFFER,
            ),
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "subagent_tool_call_started": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const nextCalls: SubagentToolCallEntry[] = [
        ...prevBuf.toolCalls,
        {
          call_id: event.call_id,
          tool: event.tool,
          args: event.args ?? {},
          status: "running" as const,
        },
      ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "subagent_tool_call_finished": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const status: ToolStatus = event.ok
        ? "ok"
        : event.error?.toLowerCase().includes("denied")
          ? "denied"
          : "err";
      const idx = prevBuf.toolCalls.findIndex((c) => c.call_id === event.call_id);
      const nextCalls: SubagentToolCallEntry[] =
        idx >= 0
          ? prevBuf.toolCalls.map((c, i) =>
              i === idx
                ? {
                    ...c,
                    status,
                    duration_ms: event.duration_ms,
                    error: event.error,
                  }
                : c,
            )
          : [
              ...prevBuf.toolCalls,
              {
                call_id: event.call_id,
                tool: event.tool,
                args: {},
                status,
                duration_ms: event.duration_ms,
                error: event.error,
              },
            ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "subagent_failover": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const record: FailoverRecord = {
        timestamp: now,
        from_provider: event.from_provider,
        from_model: event.from_model,
        to_provider: event.to_provider,
        to_model: event.to_model,
        reason: event.reason,
        tier: event.tier,
      };
      const nextFailovers = [...prevBuf.failovers, record].slice(-32);
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        previousProvider: event.from_provider,
        previousModel: event.from_model,
        provider: event.to_provider,
        model: event.to_model,
        failovers: nextFailovers,
        updated_at: now,
      };
      const nextRuns = state.subagentRuns.map((r) =>
        r.agent_id === event.agent_id
          ? {
              ...r,
              provider: event.to_provider,
              model: event.to_model,
              failover_history_json: JSON.stringify(nextFailovers),
              updated_at: now,
            }
          : r,
      );
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }

    case "subagent_mailbox_message": {
      const now = new Date().toISOString();
      const msg: SubagentMailboxMessage = {
        id: nextEntryId("mbx"),
        run_id: event.run_id,
        from_agent: event.from_agent,
        to_agent: event.to_agent,
        subject: event.subject,
        body: event.body,
        created_at: now,
      };
      const nextLive = { ...state.subagentLive };
      const targets = new Set<string>([event.from_agent]);
      if (event.to_agent === "*" || event.to_agent === "all") {
        for (const id of Object.keys(nextLive)) {
          targets.add(id);
        }
      } else {
        targets.add(event.to_agent);
      }
      for (const agentId of targets) {
        const existing =
          nextLive[agentId] ?? createEmptySubagentBuffer(agentId, event.run_id);
        nextLive[agentId] = {
          ...existing,
          mailbox: [...existing.mailbox, msg].slice(-MAX_SUBAGENT_MAILBOX),
          updated_at: now,
        };
      }
      const nextInspect =
        state.subagentInspect &&
        (state.subagentInspect.run.agent_id === event.from_agent ||
          state.subagentInspect.run.agent_id === event.to_agent ||
          event.to_agent === "*" ||
          event.to_agent === "all")
          ? {
              ...state.subagentInspect,
              mailbox: [...state.subagentInspect.mailbox, msg].slice(-MAX_SUBAGENT_MAILBOX),
            }
          : state.subagentInspect;
      return {
        ...state,
        subagentLive: nextLive,
        subagentInspect: nextInspect,
      };
    }

    case "subagent_completed": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const changedFiles = event.changed_files ?? prevBuf.changed_files;
      const reconciledCalls: SubagentToolCallEntry[] = prevBuf.toolCalls.map((tc) =>
        tc.status === "running"
          ? {
              ...tc,
              status: "aborted" as const,
              error: tc.error ?? `Aborted on subagent ${event.status}`,
            }
          : tc,
      );
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        role: event.role || prevBuf.role,
        status: event.status,
        summary: event.summary,
        tokens_used: event.tokens_used,
        duration_ms: event.duration_ms,
        changed_files: changedFiles,
        toolCalls: reconciledCalls,
        worktree_id: event.worktree_id ?? prevBuf.worktree_id ?? null,
        error: event.error ?? null,
        updated_at: now,
      };
      const existingIdx = state.subagentRuns.findIndex(
        (r) => r.agent_id === event.agent_id,
      );
      const nextRuns =
        existingIdx >= 0
          ? state.subagentRuns.map((r, i) =>
              i === existingIdx
                ? {
                    ...r,
                    role: event.role || r.role,
                    status: event.status,
                    summary: event.summary,
                    tokens_used: event.tokens_used,
                    duration_ms: event.duration_ms,
                    changed_files_json: JSON.stringify(changedFiles),
                    worktree_id: event.worktree_id ?? r.worktree_id ?? null,
                    error: event.error ?? null,
                    updated_at: now,
                  }
                : r,
            )
          : [
              {
                agent_id: event.agent_id,
                run_id: event.run_id,
                session_id: state.activeSessionId ?? "",
                task_name: prevBuf.task_name,
                role: event.role,
                status: event.status,
                provider: prevBuf.provider,
                model: prevBuf.model,
                isolation: prevBuf.isolation,
                depth: prevBuf.depth,
                worktree_id: event.worktree_id ?? null,
                worktree_path: null,
                worktree_preserved: false,
                tokens_used: event.tokens_used,
                duration_ms: event.duration_ms,
                summary: event.summary,
                changed_files_json: JSON.stringify(changedFiles),
                failover_history_json: JSON.stringify(prevBuf.failovers),
                messages_checkpoint_json: "[]",
                failure_kind: null,
                error: event.error ?? null,
                created_at: now,
                updated_at: now,
              },
              ...state.subagentRuns,
            ].slice(0, 100);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }

    case "swarm_config_changed":
      return {
        ...state,
        swarmConfig: event.config,
        fullConfig: state.fullConfig
          ? { ...state.fullConfig, swarm: event.config }
          : null,
      };

    case "config_changed":
      return {
        ...state,
        configRevision: state.configRevision + 1,
      };

    case "terminal_task_started": {
      const existingIdx = state.terminalTasks.findIndex(
        (t) => t.task_id === event.task.task_id,
      );
      const nextTasks =
        existingIdx >= 0
          ? state.terminalTasks.map((t, i) => (i === existingIdx ? event.task : t))
          : [event.task, ...state.terminalTasks].slice(0, 100);
      return {
        ...state,
        terminalTasks: nextTasks,
        selectedTerminalTaskId: state.selectedTerminalTaskId ?? event.task.task_id,
      };
    }

    case "terminal_output_delta": {
      const existing = state.terminalOutputs[event.task_id] ?? [];
      const incoming: TerminalOutputLine[] = event.lines.map((text, idx) => ({
        line_number: event.start_line + idx,
        stream: event.stream,
        text,
      }));
      const mergedMap = new Map<number, TerminalOutputLine>();
      for (const line of existing) {
        mergedMap.set(line.line_number, line);
      }
      for (const line of incoming) {
        mergedMap.set(line.line_number, line);
      }
      const sorted = Array.from(mergedMap.values()).sort(
        (a, b) => a.line_number - b.line_number,
      );
      const bounded =
        sorted.length > MAX_TERMINAL_OUTPUT_LINES
          ? sorted.slice(sorted.length - MAX_TERMINAL_OUTPUT_LINES)
          : sorted;
      const maxLine =
        bounded.length > 0 ? bounded[bounded.length - 1].line_number : 0;
      const nextTasks = state.terminalTasks.map((t) =>
        t.task_id === event.task_id
          ? { ...t, line_count: Math.max(t.line_count, maxLine) }
          : t,
      );
      return {
        ...state,
        terminalTasks: nextTasks,
        terminalOutputs: {
          ...state.terminalOutputs,
          [event.task_id]: bounded,
        },
      };
    }

    case "terminal_task_finished": {
      const now = new Date().toISOString();
      const nextTasks = state.terminalTasks.map((t) =>
        t.task_id === event.task_id
          ? {
              ...t,
              status: event.status,
              exit_code: event.exit_code ?? t.exit_code ?? null,
              duration_ms: event.duration_ms,
              ended_at: t.ended_at ?? now,
            }
          : t,
      );
      return {
        ...state,
        terminalTasks: nextTasks,
      };
    }

    case "task_checklist_updated":
      return {
        ...state,
        taskChecklist: event.items ?? [],
      };

    case "plan_updated":
      return {
        ...state,
        activePlan: event.plan,
      };

    case "verification_gate_evaluated":
      return {
        ...state,
        verificationGate: event.result,
      };

    case "loop_breaker_triggered":
      return {
        ...state,
        loopBreakerNotice: {
          turn: event.turn,
          stream_kind: event.stream_kind,
          reason: event.reason,
          attempt: event.attempt,
          switched_to_provider: event.switched_to_provider ?? null,
          switched_to_model: event.switched_to_model ?? null,
        },
      };

    case "completion_nudge":
      return {
        ...state,
        completionNudge: {
          nudge_count: event.nudge_count,
          max_nudges: event.max_nudges,
          reason: event.reason,
        },
      };

    case "loop_exited":
      return {
        ...state,
        loopExitReason: event.reason,
      };

    case "task_timer_updated":
      return {
        ...state,
        taskTimer: {
          started_at_ms: event.started_at_ms,
          ended_at_ms: event.ended_at_ms ?? null,
          duration_ms: event.duration_ms ?? null,
          budget_secs: event.budget_secs ?? null,
        },
      };

    case "wave_state_changed": {
      const existingIdx = state.swarmWaves.findIndex(
        (w) => w.wave_index === event.wave.wave_index,
      );
      const nextWaves =
        existingIdx >= 0
          ? state.swarmWaves.map((w, i) => (i === existingIdx ? event.wave : w))
          : [...state.swarmWaves, event.wave];
      nextWaves.sort((a, b) => a.wave_index - b.wave_index);
      return {
        ...state,
        swarmWaves: nextWaves,
      };
    }

    case "subagent_phase_changed": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            waveIndex: event.wave_index,
            phase: event.phase,
            startedAtMs: event.started_at_ms,
            llmWaitMs: event.llm_wait_ms,
            toolExecMs: event.tool_exec_ms,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "shell_retry_observed": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, "");
      const nextRetries = [...(prevBuf.shellRetries ?? []), event.telemetry].slice(-20);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            shellRetries: nextRetries,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "worker_tool_aborted": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const idx = prevBuf.toolCalls.findIndex((c) => c.call_id === event.call_id);
      const nextCalls: SubagentToolCallEntry[] =
        idx >= 0
          ? prevBuf.toolCalls.map((c, i) =>
              i === idx
                ? {
                    ...c,
                    status: "aborted" as const,
                    error: event.reason || c.error,
                  }
                : c,
            )
          : [
              ...prevBuf.toolCalls,
              {
                call_id: event.call_id,
                tool: event.tool,
                args: {},
                status: "aborted" as const,
                error: event.reason,
              },
            ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }

    case "log_entry":
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("notice"),
            kind: "notice",
            level: event.level,
            text: event.message,
          },
        ],
      };
  }
}

export interface SwarmStateSnapshot {
  swarmConfig: SwarmConfig;
  modelPool: ModelPoolEntry[];
  agentProfiles: AgentProfile[];
  subagentRuns: SubagentRunRow[];
}

export async function refreshSwarmState(
  client: FeroRpcClient,
  limit = 50,
): Promise<SwarmStateSnapshot> {
  const [cfgRes, poolRes, agentsRes, runsRes] = await Promise.all([
    client
      .call<SwarmConfig>("swarm.config.get")
      .catch(() => createDefaultSwarmConfig()),
    client
      .call<ModelPoolResponse>("swarm.model_pool")
      .catch(() => ({
        multi_provider_routing: false,
        allowed_providers: [],
        max_cost_tier: "high" as const,
        pool: [],
      })),
    client
      .call<{ agents: AgentProfile[] }>("swarm.agents.list")
      .catch(() => ({ agents: [] })),
    client
      .call<{ runs: SubagentRunRow[] }>("swarm.runs.list", { limit })
      .catch(() => ({ runs: [] })),
  ]);
  return {
    swarmConfig: cfgRes,
    modelPool: poolRes.pool ?? [],
    agentProfiles: agentsRes.agents ?? [],
    subagentRuns: runsRes.runs ?? [],
  };
}

export async function updateSwarmConfig(
  client: FeroRpcClient,
  patch: Partial<SwarmConfig>,
): Promise<SwarmConfig> {
  return client.call<SwarmConfig>(
    "swarm.config.set",
    patch as unknown as Record<string, unknown>,
  );
}

export async function upsertAgentProfile(
  client: FeroRpcClient,
  profile: AgentProfile,
): Promise<AgentProfile[]> {
  const payload = {
    ...profile,
    system_instructions: profile.system_instructions || profile.instructions || "",
  };
  const res = await client.call<{ agents: AgentProfile[] }>(
    "swarm.agents.upsert",
    payload as unknown as Record<string, unknown>,
  );
  return res.agents ?? [];
}

export async function deleteAgentProfile(
  client: FeroRpcClient,
  name: string,
): Promise<{ deleted: boolean; agents: AgentProfile[] }> {
  return client.call<{ deleted: boolean; agents: AgentProfile[] }>(
    "swarm.agents.delete",
    { name },
  );
}

export async function inspectSubagent(
  client: FeroRpcClient,
  agentId: string,
): Promise<SubagentInspectResult> {
  return client.call<SubagentInspectResult>("swarm.runs.inspect", {
    agent_id: agentId,
  });
}

export async function steerSubagent(
  client: FeroRpcClient,
  agentId: string,
  message: string,
): Promise<{ delivered: boolean }> {
  return client.call<{ delivered: boolean }>("swarm.runs.steer", {
    agent_id: agentId,
    message,
  });
}

export async function reassignSubagent(
  client: FeroRpcClient,
  params: {
    agent_id: string;
    provider: string;
    model: string;
    think_level?: ThinkLevel;
    instruction?: string;
  },
): Promise<SubagentReport> {
  return client.call<SubagentReport>(
    "swarm.runs.reassign",
    params as unknown as Record<string, unknown>,
    120_000,
  );
}

export async function resumeSubagent(
  client: FeroRpcClient,
  agentId: string,
  prompt?: string,
): Promise<SubagentReport> {
  return client.call<SubagentReport>(
    "swarm.runs.resume",
    {
      agent_id: agentId,
      ...(prompt ? { prompt } : {}),
    },
    120_000,
  );
}

export async function cancelSubagent(
  client: FeroRpcClient,
  agentId: string,
): Promise<{ cancelled: boolean }> {
  return client.call<{ cancelled: boolean }>("swarm.runs.cancel", {
    agent_id: agentId,
  });
}

export async function mergeSubagent(
  client: FeroRpcClient,
  agentId: string,
  strategy: "merge" | "squash" = "merge",
): Promise<SubagentMergeResult> {
  return client.call<SubagentMergeResult>("swarm.runs.merge", {
    agent_id: agentId,
    strategy,
  });
}

export function applyFullConfig(
  state: FeroWorkbenchState,
  config: FeroFullConfig & { interaction?: InteractionConfig },
): FeroWorkbenchState {
  return {
    ...state,
    fullConfig: config,
    swarmConfig: config.swarm,
    profile: config.permissions.active_profile,
    thinkLevel: config.llm.think_level,
    maxTokens:
      config.llm.max_context_tokens > 0
        ? config.llm.max_context_tokens
        : state.maxTokens,
    permissionRules: config.permissions.allow_always_rules ?? [],
    ...(config.interaction
      ? {
          interaction: {
            ...state.interaction,
            enabled: config.interaction.enabled,
          },
        }
      : {}),
  };
}

export function applyPermissionRules(
  state: FeroWorkbenchState,
  rules: PermissionRule[],
): FeroWorkbenchState {
  return {
    ...state,
    permissionRules: rules,
    fullConfig: state.fullConfig
      ? {
          ...state.fullConfig,
          permissions: {
            ...state.fullConfig.permissions,
            allow_always_rules: rules,
          },
        }
      : null,
  };
}

export function applyModelPool(
  state: FeroWorkbenchState,
  pool: ModelPoolEntry[],
): FeroWorkbenchState {
  return {
    ...state,
    modelPool: pool,
  };
}

export function setUiPrefs(
  state: FeroWorkbenchState,
  patch: Partial<UiPreferences>,
): FeroWorkbenchState {
  const nextPrefs: UiPreferences = { ...state.uiPrefs, ...patch };
  saveUiPrefs(nextPrefs);
  return {
    ...state,
    uiPrefs: nextPrefs,
    followAiEdits: nextPrefs.followAiEdits,
  };
}

export async function refreshFullConfig(
  client: FeroRpcClient,
): Promise<{ config: FeroFullConfig; rules: PermissionRule[] }> {
  const [config, rulesRes] = await Promise.all([
    client.call<FeroFullConfig>("config.get"),
    client
      .call<PermissionRulesListResponse>("permissions.rules.list")
      .catch(() => null),
  ]);
  const rules = rulesRes?.rules ?? config.permissions?.allow_always_rules ?? [];
  return { config, rules };
}

export async function updateFullConfig(
  client: FeroRpcClient,
  patch: ConfigUpdatePatch,
): Promise<ConfigUpdateResponse> {
  return client.call<ConfigUpdateResponse>(
    "config.update",
    patch as unknown as Record<string, unknown>,
  );
}

export async function addPermissionRule(
  client: FeroRpcClient,
  action: string,
  target: string,
): Promise<PermissionRule[]> {
  const res = await client.call<PermissionRulesListResponse>(
    "permissions.rules.add",
    { action, target },
  );
  return res.rules ?? [];
}

export async function deletePermissionRule(
  client: FeroRpcClient,
  action: string,
  target: string,
): Promise<PermissionRuleDeleteResponse> {
  return client.call<PermissionRuleDeleteResponse>("permissions.rules.delete", {
    action,
    target,
  });
}

export async function resetModelBreaker(
  client: FeroRpcClient,
  provider: string,
  model?: string,
): Promise<ResetBreakerResponse> {
  return client.call<ResetBreakerResponse>("swarm.pool.reset_breaker", {
    provider,
    ...(model ? { model } : {}),
  });
}

export async function runDoctorCheck(
  client: FeroRpcClient,
): Promise<DoctorReport> {
  return client.call<DoctorReport>("daemon.doctor", {}, 30_000);
}

export function openRightDrawer(
  state: FeroWorkbenchState,
  tab?: RightDrawerTab,
): FeroWorkbenchState {
  return {
    ...state,
    rightDrawerOpen: true,
    rightDrawerTab: tab ?? state.rightDrawerTab,
  };
}

export function closeRightDrawer(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    rightDrawerOpen: false,
    rightDrawerMaximized: false,
  };
}

export function toggleRightDrawer(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return state.rightDrawerOpen
    ? closeRightDrawer(state)
    : openRightDrawer(state);
}

export function applyTerminalTasks(
  state: FeroWorkbenchState,
  tasks: TerminalTaskInfo[],
): FeroWorkbenchState {
  const selectedExists =
    state.selectedTerminalTaskId !== null &&
    tasks.some((t) => t.task_id === state.selectedTerminalTaskId);
  return {
    ...state,
    terminalTasks: tasks,
    selectedTerminalTaskId: selectedExists
      ? state.selectedTerminalTaskId
      : tasks[0]?.task_id ?? null,
  };
}

export function applyTerminalOutput(
  state: FeroWorkbenchState,
  taskId: string,
  lines: TerminalOutputLine[],
  task?: TerminalTaskInfo,
): FeroWorkbenchState {
  const bounded =
    lines.length > MAX_TERMINAL_OUTPUT_LINES
      ? lines.slice(lines.length - MAX_TERMINAL_OUTPUT_LINES)
      : lines;
  const nextTasks = task
    ? state.terminalTasks.some((t) => t.task_id === task.task_id)
      ? state.terminalTasks.map((t) => (t.task_id === task.task_id ? task : t))
      : [task, ...state.terminalTasks]
    : state.terminalTasks;
  return {
    ...state,
    terminalTasks: nextTasks,
    selectedTerminalTaskId: taskId,
    terminalOutputs: {
      ...state.terminalOutputs,
      [taskId]: bounded,
    },
  };
}

export async function refreshTerminalTasks(
  client: FeroRpcClient,
  sessionId?: string | null,
  activeOnly = false,
): Promise<TerminalTaskInfo[]> {
  const res = await client.call<TerminalListResponse>("terminal.list", {
    ...(sessionId ? { session_id: sessionId } : {}),
    ...(activeOnly ? { active_only: true } : {}),
  });
  return res.tasks ?? [];
}

export async function selectTerminalTask(
  client: FeroRpcClient,
  taskId: string,
  fromLine?: number,
  limit = MAX_TERMINAL_OUTPUT_LINES,
): Promise<TerminalOutputResponse> {
  return client.call<TerminalOutputResponse>("terminal.output", {
    task_id: taskId,
    ...(fromLine !== undefined ? { from_line: fromLine } : {}),
    limit,
  });
}

export async function stopTerminalTask(
  client: FeroRpcClient,
  taskId: string,
): Promise<TerminalStopResponse> {
  return client.call<TerminalStopResponse>("terminal.stop", {
    task_id: taskId,
  });
}

/** Replay a historical `session.history` envelope, merging optional `metadata` onto assistant messages. */
export function applyHistoryEnvelope(
  state: FeroWorkbenchState,
  env: EventEnvelope,
): FeroWorkbenchState {
  const next = applyDaemonEvent(state, env.event);
  if (!env.metadata || next.stream.length === 0) return next;
  const lastIdx = next.stream.length - 1;
  const last = next.stream[lastIdx];
  if (last.kind !== "assistant") return next;
  const meta = env.metadata;
  const computedTotal =
    meta.total_tokens ??
    (meta.prompt_tokens !== undefined || meta.completion_tokens !== undefined
      ? (meta.prompt_tokens ?? 0) + (meta.completion_tokens ?? 0)
      : undefined);
  const updated = [...next.stream];
  updated[lastIdx] = {
    ...last,
    provider: meta.provider ?? last.provider,
    model: meta.model ?? last.model,
    durationMs: meta.duration_ms ?? last.durationMs,
    promptTokens: meta.prompt_tokens ?? last.promptTokens,
    completionTokens: meta.completion_tokens ?? last.completionTokens,
    totalTokens: computedTotal ?? last.totalTokens,
  };
  return { ...next, stream: updated };
}

export function applyModelListResponse(
  state: FeroWorkbenchState,
  res: ProviderListResponse | ModelListResponse,
): FeroWorkbenchState {
  const providers = res.providers ?? state.modelOptions;
  const caps = resolveActiveModelCapabilities(
    providers,
    res.active_provider,
    res.active_model,
    state.health,
  );
  return {
    ...state,
    modelOptions: providers,
    providerPresets:
      "presets" in res && res.presets ? res.presets : state.providerPresets,
    thinkLevel: res.think_level ?? state.thinkLevel,
    maxTokens: caps.contextWindow,
    health: state.health
      ? {
          ...state.health,
          provider: res.active_provider || state.health.provider,
          active_provider: res.active_provider || state.health.active_provider,
          model: res.active_model || state.health.model,
          active_model: res.active_model || state.health.active_model,
          max_context_tokens: caps.contextWindow,
          think_level: res.think_level ?? state.health.think_level,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export function applyModelSelectResponse(
  state: FeroWorkbenchState,
  res: ModelSelectResponse,
): FeroWorkbenchState {
  const nextOpts = res.providers ?? state.modelOptions;
  const caps = resolveActiveModelCapabilities(
    nextOpts,
    res.active_provider,
    res.active_model,
    state.health,
  );
  return {
    ...state,
    modelOptions: nextOpts,
    maxTokens: caps.contextWindow,
    thinkLevel: res.think_level ?? state.thinkLevel,
    health: state.health
      ? {
          ...state.health,
          provider: res.active_provider,
          active_provider: res.active_provider,
          model: res.active_model,
          active_model: res.active_model,
          max_context_tokens: caps.contextWindow,
          think_level: res.think_level ?? state.health.think_level,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export function applyProviderModelsToggle(
  state: FeroWorkbenchState,
  res: ProviderModelToggleResponse,
): FeroWorkbenchState {
  const nextOpts =
    res.providers && res.providers.length > 0
      ? res.providers
      : state.modelOptions.map((opt) =>
          opt.id === res.provider || opt.provider === res.provider
            ? { ...opt, models: res.models }
            : opt,
        );
  const activeProvider =
    state.health?.active_provider || state.health?.provider || undefined;
  const activeModel =
    state.health?.active_model || state.health?.model || undefined;
  const caps = resolveActiveModelCapabilities(
    nextOpts,
    activeProvider,
    activeModel,
    state.health,
  );
  return {
    ...state,
    modelOptions: nextOpts,
    maxTokens: caps.contextWindow,
    health: state.health
      ? {
          ...state.health,
          max_context_tokens: caps.contextWindow,
          supports_thinking: caps.supportsThinking,
          supported_think_levels: caps.supportedThinkLevels,
        }
      : null,
  };
}

export async function toggleProviderModel(
  client: FeroRpcClient,
  payload: ProviderModelTogglePayload,
): Promise<ProviderModelToggleResponse> {
  return client.call<ProviderModelToggleResponse>(
    "provider.models.toggle",
    payload as unknown as Record<string, unknown>,
  );
}

export function applyBrowserStatus(
  state: FeroWorkbenchState,
  status: BrowserStatusResponse,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      active: status.active,
      url: status.url,
      title: status.title,
      pausedByUser: status.paused_by_user,
      headless: status.headless,
      consoleErrorCount: status.console_error_count,
      networkErrorCount: status.network_error_count,
      viewportWidth:
        status.viewport_width > 0 ? status.viewport_width : state.browser.viewportWidth,
      viewportHeight:
        status.viewport_height > 0 ? status.viewport_height : state.browser.viewportHeight,
      binaryPath: status.binary_path ?? state.browser.binaryPath,
      frame: status.active ? state.browser.frame : null,
    },
  };
}

export function clearBrowserConsoleEvents(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      consoleEvents: [],
    },
  };
}

export function clearBrowserNetworkEvents(
  state: FeroWorkbenchState,
): FeroWorkbenchState {
  return {
    ...state,
    browser: {
      ...state.browser,
      networkEvents: [],
    },
  };
}
