//! Shared props, constants, diff parser, thinking splitter, and stopwatch helpers for ChatPanel.

import { useEffect, useState } from "react";
import type { OrbMicBands } from "../FeroOrb";
import type {
  AgentState,
  ContextProfile,
  InputRequest,
  LoopExitReason,
  ModelOption,
  PermissionProfile,
  PlanDocument,
  SnapshotItem,
  SwarmConfig,
  TaskChecklistItem,
  TerminalTaskInfo,
  ThinkLevel,
  TokenTelemetry,
  VerificationGateResult,
  WaveState,
} from "../../lib/protocol";
import type {
  CompletionNudgeNotice,
  LoopBreakerNotice,
  StreamEntry,
  SubagentLiveBuffer,
  TaskTimerState,
  VoiceState,
} from "../../store/useFeroStore";

export interface ApprovalResponseOptions {
  approved: boolean;
  rememberForSession?: boolean;
  rememberAlways?: boolean;
  reason?: string;
}

export interface ChatPanelProps {
  connected: boolean;
  projectName: string | null;
  sessionTitle: string;
  agentState: AgentState;
  profile: PermissionProfile;
  thinkLevel: ThinkLevel;
  modelLabel: string;
  modelOptions?: ModelOption[];
  activeProvider?: string;
  activeModel?: string;
  swarmConfig: SwarmConfig;
  runningSubagentsCount: number;
  terminalTasks: TerminalTaskInfo[];
  taskChecklist: TaskChecklistItem[];
  activePlan?: PlanDocument | null;
  verificationGate?: VerificationGateResult | null;
  loopBreakerNotice?: LoopBreakerNotice | null;
  completionNudge?: CompletionNudgeNotice | null;
  loopExitReason?: LoopExitReason | null;
  taskTimer?: TaskTimerState | null;
  swarmWaves?: WaveState[];
  stream: StreamEntry[];
  pendingInputs: InputRequest[];
  snapshots: SnapshotItem[];
  subagentLive: Record<string, SubagentLiveBuffer>;
  openFilePath: string | null;
  leftSidebarCollapsed: boolean;
  rightDrawerOpen: boolean;
  onExpandLeftSidebar: () => void;
  onToggleRightDrawer: () => void;
  onSendPrompt: (prompt: string) => void;
  onCancel: () => void;
  onCycleProfile: () => void;
  onChangeThinkLevel: (level: ThinkLevel) => void;
  contextTelemetry?: TokenTelemetry | null;
  contextProfile?: ContextProfile;
  onChangeContextProfile?: (profile: ContextProfile) => void;
  onHardResetContext?: () => void;
  onSelectModel?: (provider: string, model?: string) => Promise<void> | void;
  onOpenModelsModal: () => void;
  onRespondApproval: (requestId: string, opts: ApprovalResponseOptions) => void;
  onRespondAnswer: (requestId: string, answer: string) => void;
  onOpenFileInCode: (relativePath: string) => void;
  onOpenTerminalTask: (taskId?: string) => void;
  onOpenReviewDrawer: () => void;
  onOpenCapabilities: () => void;
  onInspectSubagent: (agentId: string) => void;
  onOpenSwarm: () => void;
  voice?: VoiceState;
  handsFreeActive?: boolean;
  voiceDraftAppend?: { seq: number; text: string } | null;
  voiceDockOpen?: boolean;
  voiceOrbFocused?: boolean;
  voiceKeyboardExpanded?: boolean;
  voiceMicMuted?: boolean;
  voiceMicBands?: OrbMicBands;
  voiceTtsLevel?: number;
  voiceInterimTranscript?: string;
  onOpenVoiceSettings?: () => void;
  onVoicePttStart?: () => void;
  onVoicePttStop?: () => void;
  onVoiceHandsFreeToggle?: () => void;
  onVoiceStopSpeaking?: () => void;
  onVoiceOrbClick?: () => void;
  onVoiceToggleMute?: () => void;
  onVoiceInterrupt?: () => void;
  onVoiceToggleKeyboard?: () => void;
  onVoiceToggleFocus?: () => void;
  onVoiceExitMode?: () => void;
}

export const SLASH_HINTS = ["/map", "/skills", "/compact", "/worktrees", "/automations", "/new"];
export const THINK_LEVELS: { value: ThinkLevel; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "low", label: "Low" },
  { value: "medium", label: "Med" },
  { value: "high", label: "High" },
];

export const FILE_TOOLS = new Set([
  "read_file",
  "write_file",
  "edit_file",
  "append_file",
  "delete_file",
  "ast_map",
]);

export function extractFilePathFromArgs(args: unknown): string | null {
  if (!args || typeof args !== "object") return null;
  const obj = args as Record<string, unknown>;
  const p = obj.path ?? obj.file_path ?? obj.target;
  return typeof p === "string" && p.trim() ? p.trim() : null;
}

export function extractDiffSnippets(args: unknown): { before?: string; after?: string } {
  if (!args || typeof args !== "object") return {};
  const obj = args as Record<string, unknown>;
  const before =
    typeof obj.old_text === "string"
      ? obj.old_text
      : typeof obj.search === "string"
        ? obj.search
        : undefined;
  const after =
    typeof obj.new_text === "string"
      ? obj.new_text
      : typeof obj.replace === "string"
        ? obj.replace
        : typeof obj.content === "string"
          ? obj.content.slice(0, 800)
          : undefined;
  return { before, after };
}

/** Parse `<think>...</think>` blocks (including still-streaming unclosed tags) cleanly out of assistant text. */
export function splitThinking(raw: string): { thinking: string | null; visible: string } {
  const start = raw.indexOf("<think>");
  if (start < 0) return { thinking: null, visible: raw };
  const afterStart = start + "<think>".length;
  const end = raw.indexOf("</think>", afterStart);
  if (end < 0) {
    return {
      thinking: raw.slice(afterStart).trim(),
      visible: raw.slice(0, start).trim(),
    };
  }
  const thinking = raw.slice(afterStart, end).trim();
  const visible = (raw.slice(0, start) + raw.slice(end + "</think>".length)).trim();
  return { thinking: thinking || null, visible };
}

export interface ParsedDiffRow {
  kind: "hdr" | "add" | "del" | "ctx";
  oldLine: string;
  newLine: string;
  text: string;
}

export function parseUnifiedDiff(diffText: string): ParsedDiffRow[] {
  const rows: ParsedDiffRow[] = [];
  let oldLn = 0;
  let newLn = 0;

  for (const line of diffText.split("\n")) {
    if (line.startsWith("--- ") || line.startsWith("+++ ")) continue;
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) {
      oldLn = Number.parseInt(hunk[1], 10);
      newLn = Number.parseInt(hunk[2], 10);
      rows.push({ kind: "hdr", oldLine: "", newLine: "", text: line });
      continue;
    }
    if (line.startsWith("+")) {
      rows.push({ kind: "add", oldLine: "", newLine: String(newLn++), text: line });
    } else if (line.startsWith("-")) {
      rows.push({ kind: "del", oldLine: String(oldLn++), newLine: "", text: line });
    } else if (line.startsWith(" ")) {
      rows.push({
        kind: "ctx",
        oldLine: String(oldLn++),
        newLine: String(newLn++),
        text: line,
      });
    }
  }
  return rows;
}

export function formatDuration(ms: number): string {
  if (ms >= 1000) {
    return `${(ms / 1000).toFixed(1)}s`;
  }
  return `${ms}ms`;
}

export function formatStopwatch(ms: number): string {
  const clamped = Math.max(0, ms);
  const totalTenths = Math.floor(clamped / 100);
  const tenths = totalTenths % 10;
  const totalSecs = Math.floor(totalTenths / 10);
  const secs = totalSecs % 60;
  const mins = Math.floor(totalSecs / 60);
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}.${tenths}`;
}

export function useElapsedMs(
  startedAtMs?: number | null,
  endedAtMs?: number | null,
): number {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (startedAtMs == null || endedAtMs != null) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(id);
  }, [startedAtMs, endedAtMs]);

  if (startedAtMs == null) return 0;
  const end = endedAtMs ?? now;
  return Math.max(0, end - startedAtMs);
}

export function formatContextShort(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m.toFixed(0) : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}k`;
  return `${tokens}`;
}


