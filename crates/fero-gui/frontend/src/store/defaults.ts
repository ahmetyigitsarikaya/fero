//! Default state factories, UI preference persistence, and bounded buffer helpers.

import type {
  BrainMemoryStatus,
  SwarmConfig,
  UiPreferences,
} from "../lib/protocol";
import type { InteractionConfig, VoiceConfig } from "../lib/rpcClient";
import {
  MAX_SUBAGENT_BUFFER,
  UI_PREFS_STORAGE_KEY,
  type BrowserSandboxState,
  type FeroWorkbenchState,
  type InteractionRuntimeState,
  type SubagentLiveBuffer,
  type VoiceState,
} from "./types";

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

export function createDefaultBrainMemoryStatus(): BrainMemoryStatus {
  return { connected: false, server_id: null, tools: [] };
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

export function createEmptySubagentBuffer(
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

let entrySeq = 0;

export function nextEntryId(prefix: string): string {
  return `${prefix}-${entrySeq++}`;
}

/**
 * Synchronously switch active project: bumps `connectionEpoch`, pins `activeProjectId`,
 * and clears all transient UI state from the previous project so nothing leaks across workspaces.
 */
