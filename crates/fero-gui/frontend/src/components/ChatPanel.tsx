import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertCircle,
  ArrowDown,
  ArrowRight,
  ArrowUp,
  Brain,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Circle,
  Clock,
  Code2,
  Copy,
  Cpu,
  GitBranch,
  GitCompare,
  Keyboard,
  ListChecks,
  Loader2,
  Mic,
  MicOff,
  PanelLeftOpen,
  PanelRight,
  Plus,
  RotateCcw,
  Shield,
  Sparkles,
  Square,
  Terminal,
  VolumeX,
  X,
} from "lucide-react";
import { FeroOrb, type OrbMicBands } from "./FeroOrb";
import type {
  AgentState,
  InputRequest,
  LoopExitReason,
  ModelOption,
  PermissionProfile,
  PlanDocument,
  ProviderModelEntry,
  SnapshotItem,
  SwarmConfig,
  TaskChecklistItem,
  TerminalTaskInfo,
  ContextProfile,
  ThinkLevel,
  TokenTelemetry,
  VerificationGateResult,
  WaveState,
} from "../lib/protocol";
import {
  resolveActiveModelCapabilities,
  type CompletionNudgeNotice,
  type LoopBreakerNotice,
  type StreamEntry,
  type SubagentLiveBuffer,
  type TaskTimerState,
  type VoiceState,
} from "../store/useFeroStore";

export interface ApprovalResponseOptions {
  approved: boolean;
  rememberForSession?: boolean;
  rememberAlways?: boolean;
  reason?: string;
}

interface ChatPanelProps {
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

const SLASH_HINTS = ["/map", "/skills", "/compact", "/worktrees", "/automations", "/new"];
const THINK_LEVELS: { value: ThinkLevel; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "low", label: "Low" },
  { value: "medium", label: "Med" },
  { value: "high", label: "High" },
];

const FILE_TOOLS = new Set([
  "read_file",
  "write_file",
  "edit_file",
  "append_file",
  "delete_file",
  "ast_map",
]);

function extractFilePathFromArgs(args: unknown): string | null {
  if (!args || typeof args !== "object") return null;
  const obj = args as Record<string, unknown>;
  const p = obj.path ?? obj.file_path ?? obj.target;
  return typeof p === "string" && p.trim() ? p.trim() : null;
}

function extractDiffSnippets(args: unknown): { before?: string; after?: string } {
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
function splitThinking(raw: string): { thinking: string | null; visible: string } {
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

interface ParsedDiffRow {
  kind: "hdr" | "add" | "del" | "ctx";
  oldLine: string;
  newLine: string;
  text: string;
}

function parseUnifiedDiff(diffText: string): ParsedDiffRow[] {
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

function formatDuration(ms: number): string {
  if (ms >= 1000) {
    return `${(ms / 1000).toFixed(1)}s`;
  }
  return `${ms}ms`;
}

function formatStopwatch(ms: number): string {
  const clamped = Math.max(0, ms);
  const totalTenths = Math.floor(clamped / 100);
  const tenths = totalTenths % 10;
  const totalSecs = Math.floor(totalTenths / 10);
  const secs = totalSecs % 60;
  const mins = Math.floor(totalSecs / 60);
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}.${tenths}`;
}

function useElapsedMs(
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

function formatContextShort(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m.toFixed(0) : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}k`;
  return `${tokens}`;
}

export function ChatPanel({
  connected,
  projectName,
  sessionTitle,
  agentState,
  profile,
  thinkLevel,
  modelLabel,
  modelOptions = [],
  activeProvider,
  activeModel,
  swarmConfig,
  runningSubagentsCount,
  terminalTasks,
  taskChecklist,
  activePlan = null,
  verificationGate = null,
  loopBreakerNotice = null,
  completionNudge = null,
  loopExitReason = null,
  taskTimer = null,
  swarmWaves = [],
  stream,
  pendingInputs,
  snapshots,
  subagentLive,
  openFilePath,
  leftSidebarCollapsed,
  rightDrawerOpen,
  onExpandLeftSidebar,
  onToggleRightDrawer,
  onSendPrompt,
  onCancel,
  onCycleProfile,
  onChangeThinkLevel,
  contextTelemetry = null,
  contextProfile = "balanced",
  onChangeContextProfile,
  onHardResetContext,
  onSelectModel,
  onOpenModelsModal,
  onRespondApproval,
  onRespondAnswer,
  onOpenFileInCode,
  onOpenTerminalTask,
  onOpenReviewDrawer,
  onOpenCapabilities,
  onInspectSubagent,
  onOpenSwarm,
  voice,
  handsFreeActive = false,
  voiceDraftAppend = null,
  voiceDockOpen = false,
  voiceOrbFocused = false,
  voiceKeyboardExpanded = true,
  voiceMicMuted = false,
  voiceMicBands = { rms: 0, bass: 0, mid: 0, high: 0 },
  voiceTtsLevel = 0,
  voiceInterimTranscript = "",
  onOpenVoiceSettings,
  onVoicePttStart,
  onVoicePttStop,
  onVoiceHandsFreeToggle,
  onVoiceStopSpeaking,
  onVoiceOrbClick,
  onVoiceToggleMute,
  onVoiceInterrupt,
  onVoiceToggleKeyboard,
  onVoiceToggleFocus,
  onVoiceExitMode,
}: ChatPanelProps) {
  const [draft, setDraft] = useState("");
  const [expandedTools, setExpandedTools] = useState<Record<string, boolean>>({});
  const [expandedThinking, setExpandedThinking] = useState<Record<string, boolean>>({});
  const [diffDisplayMode, setDiffDisplayMode] = useState<Record<string, "unified" | "split">>({});
  const [clarificationText, setClarificationText] = useState<Record<string, string>>({});
  const [approvalReasons, setApprovalReasons] = useState<Record<string, string>>({});
  const [checklistOpen, setChecklistOpen] = useState(false);
  const [planOpen, setPlanOpen] = useState(false);
  const [gateOpen, setGateOpen] = useState(false);
  const [isAtBottom, setIsAtBottom] = useState(true);
  const [copiedMsgId, setCopiedMsgId] = useState<string | null>(null);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const [contextPopoverOpen, setContextPopoverOpen] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const streamRef = useRef<HTMLDivElement | null>(null);
  const endRef = useRef<HTMLDivElement | null>(null);
  const modelPickerRef = useRef<HTMLDivElement | null>(null);
  const prevPendingCountRef = useRef(0);
  const lastVoiceDraftSeqRef = useRef(0);
  const pttPointerDownRef = useRef(false);

  useEffect(() => {
    if (
      voiceDraftAppend &&
      voiceDraftAppend.seq > lastVoiceDraftSeqRef.current &&
      voiceDraftAppend.text.trim()
    ) {
      lastVoiceDraftSeqRef.current = voiceDraftAppend.seq;
      const snippet = voiceDraftAppend.text.trim();
      setDraft((prev) => `${prev}${prev && !prev.endsWith(" ") ? " " : ""}${snippet}`);
    }
  }, [voiceDraftAppend]);

  const isRunning =
    agentState === "running" ||
    agentState === "planning" ||
    agentState === "waiting_for_user";

  const taskElapsedMs = useElapsedMs(
    taskTimer?.started_at_ms ?? null,
    taskTimer?.ended_at_ms ?? null,
  );
  const displayedTaskMs =
    taskTimer?.ended_at_ms != null && taskTimer.duration_ms != null
      ? taskTimer.duration_ms
      : taskElapsedMs;

  const activeCaps = useMemo(
    () => resolveActiveModelCapabilities(modelOptions, activeProvider, activeModel),
    [modelOptions, activeProvider, activeModel],
  );

  const visibleThinkLevels = useMemo(
    () =>
      activeCaps.supportsThinking
        ? THINK_LEVELS.filter((lvl) => activeCaps.supportedThinkLevels.includes(lvl.value))
        : [],
    [activeCaps.supportsThinking, activeCaps.supportedThinkLevels],
  );

  const groupedEnabledModels = useMemo(() => {
    const groups: { provider: ModelOption; models: ProviderModelEntry[] }[] = [];
    for (const opt of modelOptions) {
      const enabled =
        opt.models && opt.models.length > 0
          ? opt.models.filter((m) => m.enabled)
          : opt.model
            ? [
                {
                  id: opt.model,
                  enabled: true,
                  context_window: opt.context_window,
                  max_output_tokens: opt.max_output_tokens,
                  supports_tools: opt.supports_tools,
                  supports_thinking: opt.supports_thinking,
                  supported_think_levels: opt.supported_think_levels,
                },
              ]
            : [];
      if (enabled.length > 0) {
        groups.push({ provider: opt, models: enabled });
      }
    }
    return groups;
  }, [modelOptions]);

  useEffect(() => {
    if (!modelPickerOpen) return;
    const onDocClick = (e: MouseEvent) => {
      if (modelPickerRef.current && !modelPickerRef.current.contains(e.target as Node)) {
        setModelPickerOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, [modelPickerOpen]);

  useEffect(() => {
    if (!isRunning) return;
    setNowMs(Date.now());
    const id = setInterval(() => setNowMs(Date.now()), 500);
    return () => clearInterval(id);
  }, [isRunning]);

  const handleCopyAssistant = (id: string, text: string) => {
    void navigator.clipboard?.writeText(text);
    setCopiedMsgId(id);
    setTimeout(() => {
      setCopiedMsgId((curr) => (curr === id ? null : curr));
    }, 1500);
  };

  const runningTerminalTasks = useMemo(
    () => terminalTasks.filter((t) => t.status === "running"),
    [terminalTasks],
  );

  // Compute real turn/session diff summary from completed file-mutating tool calls
  const diffSummary = useMemo(() => {
    const files = new Set<string>();
    let added = 0;
    let removed = 0;
    for (const entry of stream) {
      if (
        entry.kind === "tool" &&
        entry.status === "ok" &&
        (entry.tool === "write_file" ||
          entry.tool === "edit_file" ||
          entry.tool === "append_file")
      ) {
        const out =
          entry.output && typeof entry.output === "object"
            ? (entry.output as Record<string, unknown>)
            : {};
        const p =
          (typeof out.file_path === "string" && out.file_path) ||
          (typeof out.path === "string" && out.path) ||
          extractFilePathFromArgs(entry.args);
        if (p) files.add(p);
        if (typeof out.added_lines === "number") added += out.added_lines;
        if (typeof out.removed_lines === "number") removed += out.removed_lines;
      }
    }
    return { fileCount: files.size, added, removed };
  }, [stream]);

  const checklistCompleted = useMemo(
    () => taskChecklist.filter((i) => i.status === "completed").length,
    [taskChecklist],
  );

  const lastEntry = stream[stream.length - 1];
  const lastTextLen =
    lastEntry && lastEntry.kind === "assistant"
      ? lastEntry.text.length + (lastEntry.reasoning?.length ?? 0)
      : lastEntry && lastEntry.kind === "user"
        ? lastEntry.text.length
        : 0;

  const handleScroll = () => {
    const el = streamRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    setIsAtBottom(distance <= 48);
  };

  const scrollToBottom = (behavior: ScrollBehavior = "smooth") => {
    endRef.current?.scrollIntoView({ behavior, block: "end" });
    setIsAtBottom(true);
  };

  useEffect(() => {
    const newHitlArrived = pendingInputs.length > prevPendingCountRef.current;
    prevPendingCountRef.current = pendingInputs.length;

    if (newHitlArrived) {
      endRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
      setIsAtBottom(true);
      return;
    }
    if (isAtBottom) {
      const el = streamRef.current;
      if (el) {
        el.scrollTop = el.scrollHeight;
      }
    }
  }, [stream.length, lastTextLen, pendingInputs.length, isAtBottom]);

  const submitDraft = () => {
    const trimmed = draft.trim();
    if (!trimmed || !connected) return;
    onSendPrompt(trimmed);
    setDraft("");
    setIsAtBottom(true);
    if (voiceDockOpen && voiceKeyboardExpanded) {
      onVoiceToggleKeyboard?.();
    }
  };

  const slashMatches = draft.startsWith("/")
    ? SLASH_HINTS.filter((cmd) => cmd.startsWith(draft.toLowerCase()))
    : [];

  const liveSubagents = Object.values(subagentLive).sort((a, b) =>
    b.updated_at.localeCompare(a.updated_at),
  );
  const activeSubagentCount = liveSubagents.filter(
    (s) => s.status === "running" || s.status === "planning" || s.status === "spawning",
  ).length;

  const formatOriginBadge = (req: InputRequest): string | null => {
    if (!req.origin_agent_id) return null;
    const role = req.origin_role || req.origin_agent_id;
    const modelPart =
      req.origin_provider && req.origin_model
        ? `${req.origin_provider}/${req.origin_model}`
        : req.origin_model || req.origin_provider || "";
    return modelPart ? `${role} · ${modelPart}` : role;
  };

  const resolveTaskIdForShellEntry = (
    cmdStr: string,
    outObj: Record<string, unknown>,
  ): string | undefined => {
    if (typeof outObj.task_id === "string" && outObj.task_id) {
      return outObj.task_id;
    }
    const matched = terminalTasks.find((t) => t.command === cmdStr);
    return matched?.task_id;
  };

  const shortModelLabel = modelLabel.includes("/")
    ? modelLabel
    : modelLabel || "offline";

  return (
    <main className="conversation-stage" aria-label="Primary conversation stage">
      {/* Clean 46px Top Header */}
      <header className="conversation-header">
        <div className="conversation-header-left">
          {leftSidebarCollapsed && (
            <button
              type="button"
              className="icon-btn"
              title="Expand sidebar"
              aria-label="Expand sidebar"
              onClick={onExpandLeftSidebar}
            >
              <PanelLeftOpen size={15} strokeWidth={1.7} />
            </button>
          )}
          <div className="breadcrumb-wrap">
            <span className="breadcrumb-project">{projectName ?? "No workspace"}</span>
            <span className="breadcrumb-sep">/</span>
            <span className="breadcrumb-session" title={sessionTitle}>
              {sessionTitle}
            </span>
          </div>
          {isRunning && (
            <span className="pill mono running-state-pill">
              <Loader2 size={11} className="spin" />
              {agentState === "waiting_for_user" ? "Waiting" : "Running"}
            </span>
          )}
          {taskTimer && (
            <span
              className="pill mono"
              title={
                taskTimer.budget_secs
                  ? `Task elapsed time (budget: ${taskTimer.budget_secs}s)`
                  : "Task elapsed time"
              }
              style={{
                borderColor:
                  taskTimer.ended_at_ms == null
                    ? "rgba(56, 189, 248, 0.35)"
                    : "var(--border-hairline)",
                color:
                  taskTimer.ended_at_ms == null
                    ? "var(--accent-cyan)"
                    : "var(--text-secondary)",
              }}
            >
              <Clock size={11} strokeWidth={1.7} />
              <span>{formatStopwatch(displayedTaskMs)}</span>
            </span>
          )}
          {swarmWaves.length > 0 && (
            <div
              style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
              aria-label="Swarm wave progress"
            >
              {swarmWaves.map((wave, idx) => {
                const st = wave.status.toLowerCase();
                const isDone = st === "completed" || st === "ok";
                const isErr = st === "failed" || st === "error";
                const isWaveRunning = st === "running" || st === "active";
                const color = isDone
                  ? "var(--emerald)"
                  : isErr
                    ? "var(--crimson-text)"
                    : isWaveRunning
                      ? "var(--accent-cyan)"
                      : "var(--text-muted)";
                const borderColor = isDone
                  ? "var(--emerald-border)"
                  : isErr
                    ? "rgba(239, 68, 68, 0.35)"
                    : isWaveRunning
                      ? "rgba(56, 189, 248, 0.35)"
                      : "var(--border-hairline)";
                const durLabel =
                  wave.duration_ms != null
                    ? ` ${formatDuration(wave.duration_ms)}`
                    : "";
                return (
                  <span
                    key={wave.wave_index}
                    style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
                  >
                    {idx > 0 && (
                      <ArrowRight size={10} style={{ color: "var(--text-muted)" }} />
                    )}
                    <span
                      className="pill mono"
                      title={
                        wave.handoff_summary
                          ? `Wave ${wave.wave_index} (${wave.status}): ${wave.handoff_summary}`
                          : `Wave ${wave.wave_index}: ${wave.status} (${wave.task_ids.length} tasks)`
                      }
                      style={{
                        fontSize: 10.5,
                        padding: "2px 6px",
                        color,
                        borderColor,
                      }}
                    >
                      W{wave.wave_index}
                      {durLabel}
                    </span>
                  </span>
                );
              })}
            </div>
          )}
        </div>

        <div className="conversation-header-right">
          {loopBreakerNotice && (
            <span
              className="pill mono"
              title={`Loop breaker triggered (turn ${loopBreakerNotice.turn}, attempt ${loopBreakerNotice.attempt}): ${loopBreakerNotice.reason}`}
              style={{
                backgroundColor: "var(--amber-bg)",
                color: "var(--amber)",
                borderColor: "rgba(245, 158, 11, 0.3)",
                maxWidth: 260,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              <AlertCircle size={12} style={{ flexShrink: 0 }} />
              <span>
                Loop breaker: {loopBreakerNotice.reason}
                {loopBreakerNotice.switched_to_provider
                  ? ` → ${loopBreakerNotice.switched_to_provider}${
                      loopBreakerNotice.switched_to_model
                        ? `/${loopBreakerNotice.switched_to_model}`
                        : ""
                    }`
                  : ""}
              </span>
            </span>
          )}

          {completionNudge && (
            <span
              className="pill mono"
              title={completionNudge.reason}
              style={{
                backgroundColor: "var(--amber-bg)",
                color: "var(--amber)",
                borderColor: "rgba(245, 158, 11, 0.25)",
              }}
            >
              <span>
                Nudge {completionNudge.nudge_count}/{completionNudge.max_nudges}
              </span>
            </span>
          )}

          {loopExitReason &&
            loopExitReason.kind !== "finish_task_approved" &&
            loopExitReason.kind !== "direct_answer_complete" && (
              <span
                className="pill mono"
                title={JSON.stringify(loopExitReason)}
                style={{
                  backgroundColor: "var(--crimson-bg)",
                  color: "var(--crimson-text)",
                  borderColor: "rgba(239, 68, 68, 0.3)",
                }}
              >
                <span>Exit: {loopExitReason.kind}</span>
              </span>
            )}

          {activePlan && (
            <button
              type="button"
              className={`pill mono checklist-pill ${planOpen ? "active" : ""}`}
              onClick={() => setPlanOpen((v) => !v)}
              aria-expanded={planOpen}
              title={`Plan & Contract: ${activePlan.goal}`}
            >
              <Code2 size={12} style={{ color: "var(--accent-cyan)" }} />
              <span>
                Plan {activePlan.tasks.filter((t) => t.status === "completed").length}/
                {activePlan.tasks.length}
              </span>
            </button>
          )}

          {verificationGate && (
            <button
              type="button"
              className={`pill mono ${gateOpen ? "active" : ""}`}
              onClick={() => {
                if (!verificationGate.passed) setGateOpen((v) => !v);
              }}
              aria-expanded={verificationGate.passed ? undefined : gateOpen}
              title={verificationGate.summary}
              style={
                verificationGate.passed
                  ? {
                      backgroundColor: "var(--emerald-bg)",
                      color: "var(--emerald)",
                      borderColor: "var(--emerald-border)",
                    }
                  : {
                      backgroundColor: "var(--crimson-bg)",
                      color: "var(--crimson-text)",
                      borderColor: "rgba(239, 68, 68, 0.32)",
                      cursor: "pointer",
                    }
              }
            >
              {verificationGate.passed ? (
                <CheckCircle2 size={12} />
              ) : (
                <AlertCircle size={12} />
              )}
              <span>{verificationGate.passed ? "Verified" : "Gate Failed"}</span>
            </button>
          )}

          {taskChecklist.length > 0 && (
            <button
              type="button"
              className={`pill mono checklist-pill ${checklistOpen ? "active" : ""}`}
              onClick={() => setChecklistOpen((v) => !v)}
              aria-expanded={checklistOpen}
              title="Toggle live task checklist"
            >
              <ListChecks size={12} style={{ color: "var(--accent-cyan)" }} />
              <span>
                {checklistCompleted}/{taskChecklist.length} completed
              </span>
            </button>
          )}

          {runningTerminalTasks.length > 0 && (
            <button
              type="button"
              className="pill mono running-terminal-pill"
              onClick={() => onOpenTerminalTask(runningTerminalTasks[0].task_id)}
              title="Inspect running background terminal tasks"
            >
              <Loader2 size={11} className="spin" />
              <span>{runningTerminalTasks.length} running</span>
            </button>
          )}

          <button
            type="button"
            className={`pill swarm-topbar-pill ${
              swarmConfig.enabled && swarmConfig.multi_provider_routing ? "multi" : ""
            }`}
            onClick={onOpenSwarm}
            title="Open Swarm & Agents in Workbench Drawer"
          >
            <GitBranch size={12} strokeWidth={1.7} />
            <span>Swarm</span>
            {runningSubagentsCount > 0 && (
              <span className="topbar-count-badge mono">{runningSubagentsCount}</span>
            )}
          </button>

          {(diffSummary.fileCount > 0 || snapshots.length > 0) && (
            <button
              type="button"
              className="btn"
              style={{ padding: "4px 9px", fontSize: 11.5 }}
              onClick={onOpenReviewDrawer}
            >
              <GitCompare size={12} strokeWidth={1.7} />
              Review Changes
            </button>
          )}

          <button
            type="button"
            className={`icon-btn ${rightDrawerOpen ? "active" : ""}`}
            title={rightDrawerOpen ? "Close Workbench Drawer" : "Open Workbench Drawer"}
            aria-label="Toggle Workbench Drawer"
            aria-pressed={rightDrawerOpen}
            onClick={onToggleRightDrawer}
          >
            <PanelRight size={15} strokeWidth={1.7} />
          </button>
        </div>
      </header>

      {/* Expandable Plan & Contract Card */}
      {activePlan && planOpen && (
        <div className="checklist-drawer" aria-label="Plan and contract">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <span style={{ fontSize: 12.5, fontWeight: 600, color: "var(--text-primary)" }}>
                  {activePlan.goal}
                </span>
                <span className="pill mono" style={{ fontSize: 10.5 }}>
                  {activePlan.complexity}
                </span>
              </div>

              {activePlan.tasks.length > 0 && (
                <div className="checklist-items">
                  {activePlan.tasks.map((t) => (
                    <div key={t.id} className={`checklist-item status-${t.status}`}>
                      {t.status === "completed" ? (
                        <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                      ) : t.status === "in_progress" ? (
                        <Loader2 size={13} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      ) : t.status === "blocked" || t.status === "failed" ? (
                        <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                      ) : (
                        <Circle size={13} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                      )}
                      <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        [{t.role}]
                      </span>
                      <span className="checklist-item-title">{t.title}</span>
                      <span className="mono checklist-item-status">{t.status.replace("_", " ")}</span>
                    </div>
                  ))}
                </div>
              )}

              {(activePlan.contract.api_routes.length > 0 ||
                activePlan.contract.dom_ids_and_classes.length > 0) && (
                <div
                  className="mono"
                  style={{
                    fontSize: 11,
                    color: "var(--text-secondary)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 4,
                    paddingTop: 4,
                    borderTop: "1px solid var(--border-subtle)",
                  }}
                >
                  {activePlan.contract.api_routes.length > 0 && (
                    <div>
                      <span style={{ color: "var(--text-muted)" }}>Routes: </span>
                      {activePlan.contract.api_routes.join(", ")}
                    </div>
                  )}
                  {activePlan.contract.dom_ids_and_classes.length > 0 && (
                    <div>
                      <span style={{ color: "var(--text-muted)" }}>DOM IDs: </span>
                      {activePlan.contract.dom_ids_and_classes.join(", ")}
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Expandable Verification Gate Check List */}
      {verificationGate && !verificationGate.passed && gateOpen && (
        <div className="checklist-drawer" aria-label="Verification gate checks">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={{ fontSize: 12, fontWeight: 600, color: "var(--crimson-text)" }}>
                {verificationGate.summary}
              </div>
              <div className="checklist-items">
                {verificationGate.checks.map((chk, idx) => (
                  <div key={`${chk.name}-${idx}`} className="checklist-item">
                    {chk.passed ? (
                      <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                    ) : (
                      <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                    )}
                    <span className="mono" style={{ fontSize: 11.5, fontWeight: 600 }}>
                      {chk.name}
                    </span>
                    <span className="checklist-item-title" style={{ color: "var(--text-secondary)" }}>
                      {chk.detail}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Expandable Live Task Checklist Strip */}
      {taskChecklist.length > 0 && checklistOpen && (
        <div className="checklist-drawer" aria-label="Task checklist">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div className="checklist-items">
              {taskChecklist.map((item) => (
                <div key={item.id} className={`checklist-item status-${item.status}`}>
                  {item.status === "completed" ? (
                    <CheckCircle2 size={13} style={{ color: "var(--emerald)", flexShrink: 0 }} />
                  ) : item.status === "in_progress" ? (
                    <Loader2 size={13} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                  ) : item.status === "blocked" ? (
                    <AlertCircle size={13} style={{ color: "var(--crimson)", flexShrink: 0 }} />
                  ) : (
                    <Circle size={13} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                  )}
                  <span className="checklist-item-title">{item.title}</span>
                  <span className="mono checklist-item-status">{item.status.replace("_", " ")}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}

      {/* Scrollable Primary Conversation Stream */}
      <div ref={streamRef} className="conversation-stream" onScroll={handleScroll}>
        <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
          {stream.length === 0 && pendingInputs.length === 0 && (
            <div className="empty-conversation-hero">
              <h2 className="empty-conversation-title">
                {connected
                  ? projectName
                    ? `Work on ${projectName}`
                    : "Ready to build"
                  : "Connect a workspace"}
              </h2>
              <p className="empty-conversation-sub">
                {connected
                  ? "Ask Fero to inspect the codebase, edit files, run commands, or coordinate subagents. Tools and diffs open on demand in the right workbench."
                  : "Select or add a project folder from the sidebar to start a local workspace daemon."}
              </p>
            </div>
          )}

          {stream.map((entry) => {
            if (entry.kind === "user") {
              return (
                <div key={entry.id} className="user-bubble">
                  {entry.text}
                </div>
              );
            }

            if (entry.kind === "assistant") {
              const { thinking: inlineThinking, visible } = splitThinking(entry.text);
              const combinedParts = [
                entry.reasoning?.trim() || "",
                inlineThinking?.trim() || "",
              ].filter(Boolean);
              const reasoning = combinedParts.length > 0 ? combinedParts.join("\n\n") : null;
              const thinkOpen = !!expandedThinking[entry.id];
              const isActivelyThinking = entry.streaming && !!reasoning && !visible;
              const lastThinkLine = reasoning
                ? reasoning
                    .split("\n")
                    .map((l) => l.trim())
                    .filter(Boolean)
                    .slice(-1)[0] ?? ""
                : "";
              return (
                <div key={entry.id} className="assistant-bubble">
                  {reasoning && (
                    <div className="thinking-accordion">
                      <button
                        type="button"
                        className="thinking-header"
                        aria-expanded={thinkOpen}
                        onClick={() =>
                          setExpandedThinking((prev) => ({
                            ...prev,
                            [entry.id]: !prev[entry.id],
                          }))
                        }
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 6,
                            minWidth: 0,
                            flex: 1,
                          }}
                        >
                          {isActivelyThinking ? (
                            <Loader2
                              size={12}
                              className="spin"
                              style={{ color: "var(--accent-cyan)", flexShrink: 0 }}
                            />
                          ) : (
                            <Brain
                              size={12}
                              style={{ color: "var(--text-muted)", flexShrink: 0 }}
                            />
                          )}
                          <span style={{ fontWeight: 500, flexShrink: 0 }}>
                            {isActivelyThinking ? "Reasoning · live" : "Reasoning"}
                          </span>
                          {!thinkOpen && lastThinkLine && (
                            <span className="thinking-preview">— {lastThinkLine}</span>
                          )}
                        </span>
                        {thinkOpen ? (
                          <ChevronDown size={12} style={{ flexShrink: 0 }} />
                        ) : (
                          <ChevronRight size={12} style={{ flexShrink: 0 }} />
                        )}
                      </button>
                      {thinkOpen && <div className="thinking-body">{reasoning}</div>}
                    </div>
                  )}
                  {visible}
                  {entry.streaming && !isActivelyThinking && (
                    <span style={{ color: "var(--accent-cyan)", marginLeft: 3 }}>▍</span>
                  )}
                  {entry.streaming ? (
                    <div className="assistant-streaming-pill">
                      <Loader2 size={11} className="spin" style={{ color: "var(--accent-cyan)" }} />
                      <span>
                        Generating with{" "}
                        <span className="mono" style={{ color: "var(--text-primary)" }}>
                          {entry.model || activeModel || shortModelLabel}
                        </span>
                        ...
                      </span>
                      {entry.startedAtMs && nowMs >= entry.startedAtMs && (
                        <span className="mono" style={{ color: "var(--text-muted)" }}>
                          {formatDuration(nowMs - entry.startedAtMs)}
                        </span>
                      )}
                    </div>
                  ) : (
                    <div className="assistant-msg-footer">
                      <button
                        type="button"
                        className={`assistant-copy-btn ${
                          copiedMsgId === entry.id ? "copied" : ""
                        }`}
                        onClick={() => handleCopyAssistant(entry.id, visible || entry.text)}
                        title="Copy response"
                        aria-label="Copy response"
                      >
                        {copiedMsgId === entry.id ? (
                          <>
                            <Check size={11} />
                            <span>Copied</span>
                          </>
                        ) : (
                          <>
                            <Copy size={11} />
                            <span>Copy</span>
                          </>
                        )}
                      </button>

                      {entry.model && (
                        <span className="assistant-meta-item mono">{entry.model}</span>
                      )}
                      {entry.durationMs !== undefined && (
                        <span className="assistant-meta-item mono">
                          {formatDuration(entry.durationMs)}
                        </span>
                      )}
                      {entry.totalTokens !== undefined && entry.totalTokens > 0 && (
                        <span className="assistant-meta-item mono">
                          {entry.totalTokens.toLocaleString()} tok
                        </span>
                      )}
                    </div>
                  )}
                </div>
              );
            }

            if (entry.kind === "notice") {
              return (
                <div key={entry.id} className={`notice-line ${entry.level}`}>
                  {entry.text}
                </div>
              );
            }

            // Rich `run_shell` mini-terminal card -> clicks open Right Drawer Terminal tab on that task
            if (entry.tool === "run_shell") {
              const argsObj =
                entry.args && typeof entry.args === "object"
                  ? (entry.args as Record<string, unknown>)
                  : {};
              const cmdStr =
                typeof argsObj.command === "string"
                  ? argsObj.command
                  : typeof argsObj.cmd === "string"
                    ? argsObj.cmd
                    : "";
              const outObj =
                entry.output && typeof entry.output === "object"
                  ? (entry.output as Record<string, unknown>)
                  : {};
              const exitCode =
                typeof outObj.exit_code === "number" ? outObj.exit_code : null;
              const stdout = typeof outObj.stdout === "string" ? outObj.stdout : "";
              const stderr = typeof outObj.stderr === "string" ? outObj.stderr : "";
              const expanded = expandedTools[entry.id] ?? false;
              const linkedTaskId = resolveTaskIdForShellEntry(cmdStr, outObj);

              return (
                <div key={entry.id} className="terminal-card">
                  <div className="terminal-cmd-bar">
                    <button
                      type="button"
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        minWidth: 0,
                        flex: 1,
                        textAlign: "left",
                      }}
                      onClick={() =>
                        setExpandedTools((prev) => ({ ...prev, [entry.id]: !expanded }))
                      }
                    >
                      {entry.status === "running" ? (
                        <Loader2 size={12} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      ) : (
                        <Terminal size={12} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                      )}
                      <span
                        className="mono"
                        style={{
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        $ {cmdStr || "run_shell"}
                      </span>
                    </button>

                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                      <button
                        type="button"
                        className="pill mono"
                        style={{ fontSize: 10, padding: "1px 6px" }}
                        onClick={() => onOpenTerminalTask(linkedTaskId)}
                        title="Open in Workbench Terminal"
                      >
                        Terminal
                      </button>
                      <span
                        className={`tool-badge ${
                          entry.status === "running"
                            ? "running"
                            : exitCode === 0
                              ? "ok"
                              : entry.status === "denied"
                                ? "denied"
                                : "err"
                        }`}
                      >
                        {entry.status === "running"
                          ? "RUNNING"
                          : exitCode !== null
                            ? `exit ${exitCode}${entry.duration_ms !== undefined ? ` · ${entry.duration_ms}ms` : ""}`
                            : entry.status.toUpperCase()}
                      </span>
                    </div>
                  </div>
                  {expanded && (stdout || stderr || entry.error) && (
                    <pre className="terminal-output">
                      {stdout}
                      {stderr ? (
                        <span style={{ color: "var(--crimson-text)" }}>
                          {stdout ? "\n" : ""}
                          {stderr}
                        </span>
                      ) : null}
                      {!stdout && !stderr && entry.error ? (
                        <span style={{ color: "var(--crimson-text)" }}>{entry.error}</span>
                      ) : null}
                    </pre>
                  )}
                </div>
              );
            }

            // Rich line-by-line diff card for edit_file / write_file / append_file
            const isFileEdit =
              entry.tool === "edit_file" ||
              entry.tool === "write_file" ||
              entry.tool === "append_file";
            const targetPath = extractFilePathFromArgs(entry.args);
            const snippets = isFileEdit ? extractDiffSnippets(entry.args) : {};
            const outObj =
              entry.output && typeof entry.output === "object"
                ? (entry.output as Record<string, unknown>)
                : {};
            const diffText = typeof outObj.diff === "string" ? outObj.diff : null;
            const addedLines =
              typeof outObj.added_lines === "number" ? outObj.added_lines : null;
            const removedLines =
              typeof outObj.removed_lines === "number" ? outObj.removed_lines : null;
            const mode = diffDisplayMode[entry.id] ?? (diffText ? "unified" : "split");
            const expanded = !!expandedTools[entry.id];

            if (isFileEdit && (diffText || snippets.before || snippets.after)) {
              const parsedRows = diffText ? parseUnifiedDiff(diffText) : [];
              return (
                <div key={entry.id} className="inline-diff-card">
                  <div className="diff-section-head">
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                      <span className="mono" style={{ color: "var(--text-primary)", fontWeight: 500 }}>
                        {entry.tool}
                      </span>
                      {targetPath && (
                        <button
                          type="button"
                          className="mono"
                          style={{ color: "var(--accent-cyan)", fontSize: 11.5 }}
                          onClick={() => onOpenFileInCode(targetPath)}
                        >
                          {targetPath}
                        </button>
                      )}
                      {addedLines !== null && removedLines !== null && (
                        <span className="mono" style={{ fontSize: 11 }}>
                          <span style={{ color: "var(--emerald)" }}>+{addedLines}</span>{" "}
                          <span style={{ color: "var(--crimson)" }}>-{removedLines}</span>
                        </span>
                      )}
                    </div>
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                      {diffText && (snippets.before || snippets.after) && (
                        <button
                          type="button"
                          className="pill"
                          style={{ padding: "1px 6px", fontSize: 10 }}
                          onClick={() =>
                            setDiffDisplayMode((prev) => ({
                              ...prev,
                              [entry.id]: mode === "unified" ? "split" : "unified",
                            }))
                          }
                        >
                          {mode === "unified" ? "Before/After" : "Unified"}
                        </button>
                      )}
                      <span className={`tool-badge ${entry.status}`}>
                        {entry.status === "running"
                          ? "RUNNING"
                          : `${entry.status.toUpperCase()}${entry.duration_ms !== undefined ? ` ${entry.duration_ms}ms` : ""}`}
                      </span>
                    </div>
                  </div>

                  {mode === "unified" && parsedRows.length > 0 ? (
                    <div className="unified-diff-rows">
                      {parsedRows.map((row, idx) => (
                        <div key={idx} className={`udiff-row ${row.kind}`}>
                          <span className="udiff-ln">{row.oldLine}</span>
                          <span className="udiff-ln">{row.newLine}</span>
                          <span>{row.text}</span>
                        </div>
                      ))}
                    </div>
                  ) : (
                    <>
                      {snippets.before && (
                        <>
                          <div className="diff-section-head">
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              <span
                                className="status-dot"
                                style={{ backgroundColor: "var(--crimson)" }}
                              />
                              Before
                            </span>
                            <button
                              type="button"
                              className="icon-btn"
                              title="Copy Before snippet"
                              onClick={() =>
                                void navigator.clipboard?.writeText(snippets.before ?? "")
                              }
                            >
                              <Copy size={11} />
                            </button>
                          </div>
                          <pre className="diff-snippet">{snippets.before}</pre>
                        </>
                      )}

                      {snippets.after && (
                        <>
                          <div className="diff-section-head">
                            <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                              <span
                                className="status-dot"
                                style={{ backgroundColor: "var(--emerald)" }}
                              />
                              After
                            </span>
                            <button
                              type="button"
                              className="icon-btn"
                              title="Copy After snippet"
                              onClick={() =>
                                void navigator.clipboard?.writeText(snippets.after ?? "")
                              }
                            >
                              <Copy size={11} />
                            </button>
                          </div>
                          <pre className="diff-snippet">{snippets.after}</pre>
                        </>
                      )}
                    </>
                  )}

                  <div className="inline-diff-footer">
                    {diffText && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => void navigator.clipboard?.writeText(diffText)}
                      >
                        <Copy size={12} />
                        Copy Diff
                      </button>
                    )}
                    {targetPath && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => onOpenFileInCode(targetPath)}
                      >
                        <Code2 size={12} />
                        Open in Code
                      </button>
                    )}
                    {snapshots.length > 0 && (
                      <button type="button" className="btn" onClick={onOpenReviewDrawer}>
                        <RotateCcw size={12} />
                        Review
                      </button>
                    )}
                  </div>
                </div>
              );
            }

            const isClickableFileTool = FILE_TOOLS.has(entry.tool) && !!targetPath;
            return (
              <div key={entry.id} className="tool-card">
                <div className="tool-card-header">
                  <button
                    type="button"
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      minWidth: 0,
                      flex: 1,
                      textAlign: "left",
                    }}
                    onClick={() =>
                      setExpandedTools((prev) => ({ ...prev, [entry.id]: !prev[entry.id] }))
                    }
                  >
                    {entry.status === "running" ? (
                      <Loader2 size={12} className="spin" style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                    ) : expanded ? (
                      <ChevronDown size={12} style={{ flexShrink: 0 }} />
                    ) : (
                      <ChevronRight size={12} style={{ flexShrink: 0 }} />
                    )}
                    <span className="mono" style={{ fontSize: 12 }}>
                      {entry.tool}
                    </span>
                    {targetPath && (
                      <span
                        className="mono"
                        style={{
                          fontSize: 11,
                          color: "var(--text-muted)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {targetPath}
                      </span>
                    )}
                  </button>
                  <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                    {isClickableFileTool && targetPath && (
                      <button
                        type="button"
                        className="pill mono"
                        style={{ fontSize: 10, padding: "1px 6px" }}
                        onClick={() => onOpenFileInCode(targetPath)}
                      >
                        Code
                      </button>
                    )}
                    <span className={`tool-badge ${entry.status}`}>
                      {entry.status === "running"
                        ? "RUN"
                        : `${entry.status.toUpperCase()}${entry.duration_ms !== undefined ? ` ${entry.duration_ms}ms` : ""}`}
                    </span>
                  </div>
                </div>
                {expanded && (
                  <div className="tool-card-body">
                    {JSON.stringify(
                      { args: entry.args, output: entry.output, error: entry.error },
                      null,
                      2,
                    )}
                  </div>
                )}
              </div>
            );
          })}

          {liveSubagents.length > 0 && (
            <section className="swarm-chat-group-card" aria-label="Live swarm subagents">
              <div className="swarm-chat-group-head">
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <GitBranch size={12} style={{ color: "var(--accent-cyan)" }} />
                  <span style={{ fontWeight: 600, fontSize: 12 }}>
                    Swarm · {activeSubagentCount} active / {liveSubagents.length} total
                  </span>
                </span>
                <button
                  type="button"
                  className="pill mono"
                  style={{ fontSize: 10, padding: "1px 6px" }}
                  onClick={onOpenSwarm}
                >
                  Open Swarm
                </button>
              </div>
              <div className="swarm-chat-rows">
                {liveSubagents.slice(0, 6).map((sub) => {
                  const lastTool = sub.toolCalls[sub.toolCalls.length - 1];
                  const lastFo = sub.failovers[sub.failovers.length - 1];
                  const hasFailover =
                    !!sub.previousProvider &&
                    (sub.previousProvider !== sub.provider ||
                      sub.previousModel !== sub.model);
                  const dotCls =
                    sub.status === "running" || sub.status === "planning"
                      ? "running"
                      : sub.status === "completed" || sub.status === "ok"
                        ? "ok"
                        : sub.status === "failed" || sub.status === "error"
                          ? "err"
                          : "warn";
                  return (
                    <button
                      key={sub.agent_id}
                      type="button"
                      className="swarm-chat-row"
                      onClick={() => onInspectSubagent(sub.agent_id)}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 6,
                          width: "100%",
                        }}
                      >
                        <span
                          style={{
                            display: "inline-flex",
                            alignItems: "center",
                            gap: 6,
                            minWidth: 0,
                          }}
                        >
                          <span className={`swarm-status-dot ${dotCls}`} />
                          <span className="pill mono" style={{ fontSize: 10, padding: "0 5px" }}>
                            {sub.role}
                          </span>
                          <span
                            style={{
                              fontSize: 12,
                              fontWeight: 500,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {sub.task_name}
                          </span>
                        </span>
                        <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)", flexShrink: 0 }}>
                          {sub.tokens_used > 0
                            ? `Top: ${sub.tokens_used >= 1000 ? `${(sub.tokens_used / 1000).toFixed(1)}K` : sub.tokens_used}`
                            : sub.status}
                        </span>
                      </div>

                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 6,
                          width: "100%",
                          flexWrap: "wrap",
                        }}
                      >
                        <span className="mono" style={{ fontSize: 10.5, color: "var(--text-secondary)" }}>
                          {hasFailover ? (
                            <span
                              className="failover-pill"
                              title={
                                lastFo
                                  ? `Failover (Tier ${lastFo.tier}): ${lastFo.reason}`
                                  : "Model failover occurred"
                              }
                            >
                              {sub.previousModel?.toLowerCase().startsWith(`${(sub.previousProvider ?? "").toLowerCase()}/`)
                                ? sub.previousModel
                                : `${sub.previousProvider}/${sub.previousModel}`}
                              <ArrowRight size={9} />
                              {sub.model?.toLowerCase().startsWith(`${(sub.provider ?? "").toLowerCase()}/`)
                                ? sub.model
                                : `${sub.provider}/${sub.model}`}
                            </span>
                          ) : sub.model?.toLowerCase().startsWith(`${(sub.provider || "active").toLowerCase()}/`) ? (
                            sub.model
                          ) : (
                            `${sub.provider || "active"}/${sub.model || "model"}`
                          )}
                        </span>

                        {lastTool && (
                          <span
                            className="mono"
                            style={{ fontSize: 10, color: lastTool.status === "err" || lastTool.status === "aborted" ? "var(--accent-rose, #f87171)" : "var(--accent-cyan)" }}
                            title={sub.error ?? undefined}
                          >
                            {lastTool.tool} ({lastTool.status})
                            {(lastTool.status === "err" || lastTool.status === "aborted") && sub.error
                              ? ` · ${sub.error.slice(0, 36)}`
                              : ""}
                          </span>
                        )}
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          )}

          <div ref={endRef} />
        </div>
      </div>

      {/* Pinned Live HITL Dock */}
      {pendingInputs.length > 0 && (
        <div className="hitl-dock">
          <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {pendingInputs.map((req) => {
                if (req.kind.kind === "permission_approval") {
                  const reasonVal = approvalReasons[req.request_id] ?? "";
                  const sendDecision = (opts: ApprovalResponseOptions) => {
                    onRespondApproval(req.request_id, {
                      ...opts,
                      reason: reasonVal.trim() || undefined,
                    });
                    setApprovalReasons((prev) => {
                      const next = { ...prev };
                      delete next[req.request_id];
                      return next;
                    });
                  };
                  return (
                    <div
                      key={req.request_id}
                      className="inline-diff-card"
                      style={{ borderColor: "var(--border-accent)" }}
                    >
                      <div className="diff-section-head" style={{ color: "var(--accent-cyan)" }}>
                        <span>Approval Required · {req.kind.action}</span>
                        {formatOriginBadge(req) ? (
                          <span className="hitl-origin-pill mono">[{formatOriginBadge(req)}]</span>
                        ) : (
                          <span className="mono">{req.agent_id}</span>
                        )}
                      </div>
                      <div
                        style={{
                          padding: "8px 10px",
                          fontSize: 12.5,
                          display: "flex",
                          flexDirection: "column",
                          gap: 6,
                        }}
                      >
                        <div className="mono" style={{ color: "var(--text-primary)" }}>
                          {req.kind.target}
                        </div>
                        <div style={{ color: "var(--text-secondary)", fontSize: 12 }}>
                          {req.kind.rationale}
                        </div>
                        <label htmlFor={`approval-reason-${req.request_id}`} className="sr-only">
                          Optional feedback or deny reason
                        </label>
                        <input
                          id={`approval-reason-${req.request_id}`}
                          type="text"
                          className="input-field"
                          style={{ padding: "4px 8px", fontSize: 11.5 }}
                          value={reasonVal}
                          onChange={(e) =>
                            setApprovalReasons((prev) => ({
                              ...prev,
                              [req.request_id]: e.target.value,
                            }))
                          }
                          placeholder="Optional feedback or deny reason..."
                          onKeyDown={(e) => {
                            if (e.key === "Enter" && reasonVal.trim()) {
                              sendDecision({ approved: false });
                            }
                          }}
                        />
                      </div>
                      <div className="inline-diff-footer" style={{ flexWrap: "wrap" }}>
                        <button
                          type="button"
                          className="btn btn-danger"
                          onClick={() => sendDecision({ approved: false })}
                        >
                          <X size={12} />
                          Deny
                        </button>
                        <button
                          type="button"
                          className="btn"
                          onClick={() =>
                            sendDecision({ approved: true, rememberAlways: true })
                          }
                        >
                          Allow Always
                        </button>
                        <button
                          type="button"
                          className="btn"
                          onClick={() =>
                            sendDecision({ approved: true, rememberForSession: true })
                          }
                        >
                          Allow Session
                        </button>
                        <button
                          type="button"
                          className="btn btn-emerald"
                          onClick={() => sendDecision({ approved: true })}
                        >
                          <Check size={12} />
                          Allow Once
                        </button>
                      </div>
                    </div>
                  );
                }

                const freeform = clarificationText[req.request_id] ?? "";
                return (
                  <div
                    key={req.request_id}
                    className="inline-diff-card"
                    style={{ borderColor: "var(--border-accent)" }}
                  >
                    <div className="diff-section-head" style={{ color: "var(--accent-cyan)" }}>
                      <span>Clarification Requested</span>
                      {formatOriginBadge(req) ? (
                        <span className="hitl-origin-pill mono">[{formatOriginBadge(req)}]</span>
                      ) : (
                        <span className="mono">{req.agent_id}</span>
                      )}
                    </div>
                    <div style={{ padding: "8px 10px", display: "flex", flexDirection: "column", gap: 8 }}>
                      <div style={{ fontSize: 12.5 }}>{req.kind.prompt}</div>
                      {req.kind.options.length > 0 && (
                        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                          {req.kind.options.map((opt) => (
                            <button
                              key={opt}
                              type="button"
                              className="btn"
                              onClick={() => onRespondAnswer(req.request_id, opt)}
                            >
                              {opt}
                            </button>
                          ))}
                        </div>
                      )}
                      {req.kind.allow_freeform && (
                        <div style={{ display: "flex", gap: 6 }}>
                          <input
                            type="text"
                            className="input-field"
                            value={freeform}
                            onChange={(e) =>
                              setClarificationText((prev) => ({
                                ...prev,
                                [req.request_id]: e.target.value,
                              }))
                            }
                            placeholder="Type your reply..."
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && freeform.trim()) {
                                onRespondAnswer(req.request_id, freeform.trim());
                              }
                            }}
                          />
                          <button
                            type="button"
                            className="btn btn-primary"
                            disabled={!freeform.trim()}
                            onClick={() => onRespondAnswer(req.request_id, freeform.trim())}
                          >
                            Send
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      )}

      {/* Floating Jump to Latest Pill */}
      {!isAtBottom && (
        <button
          type="button"
          className="jump-latest-btn"
          onClick={() => scrollToBottom("smooth")}
        >
          <ArrowDown size={12} strokeWidth={2.2} />
          Jump to latest
        </button>
      )}

      {/* Bottom Turn Diff Summary Bar + Floating Composer */}
      <div className="conversation-composer-wrap">
        <div className={`conversation-inner ${rightDrawerOpen ? "fluid" : ""}`}>
          {diffSummary.fileCount > 0 && (
            <div className="turn-diff-summary-bar">
              <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <GitCompare size={13} style={{ color: "var(--accent-cyan)" }} />
                <span className="mono" style={{ fontSize: 12 }}>
                  {diffSummary.fileCount} {diffSummary.fileCount === 1 ? "file" : "files"} changed
                </span>
                <span className="mono" style={{ fontSize: 11.5 }}>
                  <span style={{ color: "var(--emerald)" }}>+{diffSummary.added}</span>{" "}
                  <span style={{ color: "var(--crimson)" }}>-{diffSummary.removed}</span>
                </span>
              </div>
              <button
                type="button"
                className="btn"
                style={{ padding: "3px 9px", fontSize: 11.5 }}
                onClick={onOpenReviewDrawer}
              >
                Review
              </button>
            </div>
          )}

          {slashMatches.length > 0 && (
            <div style={{ display: "flex", gap: 4, flexWrap: "wrap", marginBottom: 6 }}>
              {slashMatches.map((cmd) => (
                <button
                  key={cmd}
                  type="button"
                  className="pill mono"
                  onClick={() => setDraft(`${cmd} `)}
                >
                  {cmd}
                </button>
              ))}
            </div>
          )}

          {voiceDockOpen && voice?.status?.active && (
            <FeroOrb
              phase={
                isRunning && voice.phase === "idle"
                  ? "thinking"
                  : voice.phase
              }
              micBands={voiceMicBands}
              ttsLevel={voiceTtsLevel}
              hasActiveTools={
                runningSubagentsCount > 0 || runningTerminalTasks.length > 0
              }
              interimTranscript={voiceInterimTranscript || voice.interimTranscript}
              lastSpokenText={voice.lastSpokenText}
              lastError={voice.lastError}
              micMuted={voiceMicMuted}
              focused={voiceOrbFocused}
              keyboardOpen={voiceKeyboardExpanded}
              onOrbClick={() => onVoiceOrbClick?.()}
              onToggleMute={() => onVoiceToggleMute?.()}
              onInterrupt={() => onVoiceInterrupt?.()}
              onToggleKeyboard={() => onVoiceToggleKeyboard?.()}
              onToggleFocus={() => onVoiceToggleFocus?.()}
              onExitVoiceMode={() => onVoiceExitMode?.()}
            />
          )}

          {voiceDockOpen && voice?.status?.active && !voiceKeyboardExpanded ? (
            <div style={{ display: "flex", justifyContent: "center" }}>
              <button
                type="button"
                className="pill"
                onClick={() => onVoiceToggleKeyboard?.()}
                style={{
                  padding: "7px 16px",
                  borderRadius: 999,
                  background: "var(--bg-composer)",
                  border: "1px solid var(--border-hairline)",
                  color: "var(--text-secondary)",
                  fontSize: 12.5,
                  gap: 8,
                }}
              >
                <Keyboard size={13} />
                <span>Klavye ile yaz...</span>
              </button>
            </div>
          ) : (
            <div className="chat-composer-box">
            <textarea
              className="chat-textarea"
              value={draft}
              disabled={!connected}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  submitDraft();
                }
              }}
              placeholder={
                connected
                  ? "Ask anything, @ to mention files, / for commands"
                  : "Connect a project to start chatting"
              }
              aria-label="Chat prompt composer"
            />

            <div className="chat-composer-bar">
              <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap", minWidth: 0 }}>
                <button
                  type="button"
                  className="icon-btn"
                  title={openFilePath ? `Attach @${openFilePath}` : "Open a file to attach"}
                  aria-label="Attach active file path"
                  disabled={!openFilePath}
                  onClick={() => {
                    if (openFilePath) {
                      setDraft(
                        (prev) =>
                          `${prev}${prev && !prev.endsWith(" ") ? " " : ""}@${openFilePath} `,
                      );
                    }
                  }}
                >
                  <Plus size={14} strokeWidth={1.8} />
                </button>

                <div className="composer-model-picker-wrap" ref={modelPickerRef}>
                  <button
                    type="button"
                    className="pill mono composer-model-pill"
                    disabled={!connected}
                    onClick={() => {
                      if (groupedEnabledModels.length > 0 && onSelectModel) {
                        setModelPickerOpen((v) => !v);
                      } else {
                        onOpenModelsModal();
                      }
                    }}
                    title="Switch provider or model"
                    aria-haspopup="menu"
                    aria-expanded={modelPickerOpen}
                  >
                    <Cpu size={12} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
                    <span style={{ overflow: "hidden", textOverflow: "ellipsis", maxWidth: 220 }}>
                      {shortModelLabel}
                      {visibleThinkLevels.length > 0 ? ` · ${thinkLevel}` : ""}
                    </span>
                    <ChevronDown size={11} style={{ flexShrink: 0, opacity: 0.7 }} />
                  </button>

                  {modelPickerOpen && (
                    <div className="composer-model-popover" role="menu">
                      <div className="composer-model-popover-list">
                        {groupedEnabledModels.map(({ provider, models }) => (
                          <div key={provider.id} className="composer-model-group">
                            <div className="composer-model-group-head mono">
                              <span>{provider.id}</span>
                              <span style={{ color: "var(--text-muted)", fontSize: 10 }}>
                                {provider.kind}
                              </span>
                            </div>
                            {models.map((m) => {
                              const isCurrent =
                                (activeProvider === provider.id ||
                                  activeProvider === provider.provider) &&
                                activeModel === m.id;
                              const ctx = formatContextShort(m.context_window);
                              return (
                                <button
                                  key={`${provider.id}:${m.id}`}
                                  type="button"
                                  role="menuitem"
                                  className={`composer-model-option ${isCurrent ? "active" : ""}`}
                                  onClick={() => {
                                    setModelPickerOpen(false);
                                    void onSelectModel?.(provider.id, m.id);
                                  }}
                                >
                                  <span
                                    className="mono"
                                    style={{
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                      flex: 1,
                                      textAlign: "left",
                                    }}
                                  >
                                    {m.id}
                                  </span>
                                  <span
                                    style={{
                                      display: "inline-flex",
                                      alignItems: "center",
                                      gap: 5,
                                      flexShrink: 0,
                                    }}
                                  >
                                    {ctx && (
                                      <span className="mono" style={{ fontSize: 10, color: "var(--text-muted)" }}>
                                        {ctx}
                                      </span>
                                    )}
                                    {m.supports_thinking && (
                                      <Brain size={11} style={{ color: "var(--accent-cyan)" }} />
                                    )}
                                    {isCurrent && (
                                      <Check size={12} style={{ color: "var(--accent-cyan)" }} />
                                    )}
                                  </span>
                                </button>
                              );
                            })}
                          </div>
                        ))}
                      </div>
                      <div className="composer-model-popover-foot">
                        <button
                          type="button"
                          className="btn"
                          style={{ width: "100%", fontSize: 11.5 }}
                          onClick={() => {
                            setModelPickerOpen(false);
                            onOpenModelsModal();
                          }}
                        >
                          Manage Providers &amp; Models...
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                {visibleThinkLevels.length > 0 && (
                  <div
                    className="segmented-track think-toggle"
                    role="radiogroup"
                    aria-label="Thinking depth"
                    title="Control model reasoning effort"
                  >
                    <span className="think-toggle-label">Think</span>
                    {visibleThinkLevels.map((lvl) => (
                      <button
                        key={lvl.value}
                        type="button"
                        role="radio"
                        aria-checked={thinkLevel === lvl.value}
                        disabled={!connected}
                        className={`think-toggle-btn ${thinkLevel === lvl.value ? "active" : ""}`}
                        onClick={() => onChangeThinkLevel(lvl.value)}
                      >
                        {lvl.label}
                      </button>
                    ))}
                  </div>
                )}

                <button
                  type="button"
                  className={`pill mono profile-chip profile-${profile}`}
                  onClick={onCycleProfile}
                  title="Click to cycle permission profile (SAFE / DEV / TURBO)"
                >
                  <Shield size={11} />
                  {profile.toUpperCase()}
                </button>

                {/* 7-Layer Context Telemetry Pill & Popover */}
                <div style={{ position: "relative" }}>
                  <button
                    type="button"
                    className="pill mono"
                    style={{ fontSize: 10.5, gap: 5 }}
                    title="Aktif bağlam, prefix cache, tasarruf ve profil ayarları"
                    onClick={() => setContextPopoverOpen((v) => !v)}
                  >
                    <span>
                      Aktif:{" "}
                      {contextTelemetry
                        ? `${(contextTelemetry.active_context_tokens / 1000).toFixed(1)}K / ${Math.round(contextTelemetry.context_window / 1000)}K`
                        : "—"}
                    </span>
                    {contextTelemetry && (
                      <>
                        <span>
                          · Cache: %
                          {contextTelemetry.active_context_tokens > 0
                            ? Math.min(
                                100,
                                Math.round(
                                  (contextTelemetry.cached_prefix_tokens /
                                    contextTelemetry.active_context_tokens) *
                                    100,
                                ),
                              )
                            : 0}
                        </span>
                        <span>
                          · Tasarruf:{" "}
                          {(
                            contextTelemetry.saved_by_optimization_tokens / 1000
                          ).toFixed(1)}
                          K
                        </span>
                      </>
                    )}
                    <span>· Think: {thinkLevel}</span>
                  </button>

                  {contextPopoverOpen && (
                    <div
                      className="model-popover"
                      style={{
                        left: 0,
                        bottom: "calc(100% + 8px)",
                        width: 280,
                        padding: 12,
                        zIndex: 60,
                      }}
                    >
                      <div
                        style={{
                          fontSize: 11.5,
                          fontWeight: 600,
                          marginBottom: 8,
                          color: "var(--text-primary)",
                        }}
                      >
                        Bağlam &amp; Optimizasyon Özeti
                      </div>
                      {contextTelemetry && (
                        <div
                          className="mono"
                          style={{
                            display: "grid",
                            gridTemplateColumns: "1fr 1fr",
                            gap: "4px 8px",
                            fontSize: 10.5,
                            color: "var(--text-secondary)",
                            marginBottom: 10,
                          }}
                        >
                          <span>System: {contextTelemetry.active_breakdown.system}</span>
                          <span>Tools: {contextTelemetry.active_breakdown.tools}</span>
                          <span>History: {contextTelemetry.active_breakdown.history}</span>
                          <span>Outputs: {contextTelemetry.active_breakdown.tool_outputs}</span>
                          <span>Vision: {contextTelemetry.active_breakdown.vision}</span>
                          <span>
                            Toplam:{" "}
                            {(
                              contextTelemetry.cumulative_session_tokens / 1000
                            ).toFixed(1)}
                            K
                          </span>
                        </div>
                      )}
                      {onChangeContextProfile && (
                        <div style={{ marginBottom: 10 }}>
                          <div
                            style={{
                              fontSize: 10.5,
                              color: "var(--text-muted)",
                              marginBottom: 4,
                            }}
                          >
                            Bağlam Profili
                          </div>
                          <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                            {(
                              [
                                { id: "local_tight", label: "Local Tight" },
                                { id: "balanced", label: "Balanced" },
                                { id: "extended", label: "Extended" },
                                { id: "max_recall", label: "Max Recall" },
                              ] as const
                            ).map((p) => (
                              <button
                                key={p.id}
                                type="button"
                                className={`think-toggle-btn ${
                                  contextProfile === p.id ? "active" : ""
                                }`}
                                onClick={() => onChangeContextProfile(p.id)}
                              >
                                {p.label}
                              </button>
                            ))}
                          </div>
                        </div>
                      )}
                      {onHardResetContext && (
                        <button
                          type="button"
                          className="btn"
                          style={{ width: "100%", fontSize: 11 }}
                          onClick={() => {
                            setContextPopoverOpen(false);
                            onHardResetContext();
                          }}
                        >
                          Bağlamı Temizle (Hard Reset)
                        </button>
                      )}
                    </div>
                  )}
                </div>

                <button
                  type="button"
                  className="icon-btn"
                  title="Browse skills and capabilities"
                  aria-label="Browse skills and capabilities"
                  onClick={onOpenCapabilities}
                >
                  <Sparkles size={13} strokeWidth={1.7} />
                </button>

                {!voice?.status?.active ? (
                  <button
                    type="button"
                    className="icon-btn"
                    style={{ opacity: 0.55 }}
                    title="Ayarlar -> Sesli Sohbet'ten bir konuşma modeli ekleyin"
                    aria-label="Sesli sohbet kapalı. Ayarlar Sesli Sohbet sekmesini aç"
                    onClick={() => onOpenVoiceSettings?.()}
                  >
                    <MicOff size={13} strokeWidth={1.7} />
                  </button>
                ) : (
                  <div
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 5,
                    }}
                  >
                    {voice.status.config.mode === "hands_free" ? (
                      <button
                        type="button"
                        className={`pill mono ${handsFreeActive ? "active" : ""}`}
                        disabled={!connected}
                        style={{
                          borderColor: handsFreeActive
                            ? "var(--emerald-border)"
                            : "var(--border-hairline)",
                          color: handsFreeActive
                            ? "var(--emerald-text)"
                            : "var(--text-secondary)",
                        }}
                        title={
                          handsFreeActive
                            ? "Eller serbest dinlemeyi durdur"
                            : "Eller serbest dinlemeyi başlat"
                        }
                        aria-pressed={handsFreeActive}
                        aria-label={
                          handsFreeActive
                            ? "Eller serbest dinlemeyi durdur"
                            : "Eller serbest dinlemeyi başlat"
                        }
                        onClick={() => onVoiceHandsFreeToggle?.()}
                      >
                        <Mic size={11} />
                        {handsFreeActive ? "VAD Açık" : "Dinle"}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className={`pill mono ${voice.phase === "listening" ? "active" : ""}`}
                        disabled={!connected}
                        style={{
                          borderColor:
                            voice.phase === "listening"
                              ? "var(--emerald-border)"
                              : "var(--border-hairline)",
                          color:
                            voice.phase === "listening"
                              ? "var(--emerald-text)"
                              : "var(--text-secondary)",
                        }}
                        title="Basılı tutarak konuşun (Alt+V)"
                        aria-label="Basılı tutarak konuşun (Alt+V)"
                        onPointerDown={() => {
                          if (!connected || pttPointerDownRef.current) return;
                          pttPointerDownRef.current = true;
                          onVoicePttStart?.();
                        }}
                        onPointerUp={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                        onPointerLeave={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                        onPointerCancel={() => {
                          if (!pttPointerDownRef.current) return;
                          pttPointerDownRef.current = false;
                          onVoicePttStop?.();
                        }}
                      >
                        <Mic size={11} />
                        {voice.phase === "listening" ? "Dinliyor..." : "Konuş"}
                      </button>
                    )}

                    {voice.phase === "speaking" && (
                      <button
                        type="button"
                        className="pill mono"
                        style={{
                          borderColor: "var(--crimson)",
                          color: "var(--crimson-text)",
                        }}
                        title="Sustur (Esc)"
                        aria-label="Konuşmayı sustur (Esc)"
                        onClick={() => onVoiceStopSpeaking?.()}
                      >
                        <VolumeX size={11} />
                        Sustur
                      </button>
                    )}

                    {(voice.phase === "transcribing" ||
                      voice.phase === "listening" ||
                      voice.lastError) && (
                      <span
                        className="mono"
                        aria-live="polite"
                        style={{
                          fontSize: 10.5,
                          color: voice.lastError
                            ? "var(--crimson-text)"
                            : "var(--text-muted)",
                          maxWidth: 180,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={voice.lastError ?? undefined}
                      >
                        {voice.lastError
                          ? voice.lastError
                          : voice.phase === "transcribing"
                            ? "Yazıya çevriliyor..."
                            : `RMS ${(voice.vadLevel * 100).toFixed(0)}%`}
                      </span>
                    )}
                  </div>
                )}
              </div>

              {isRunning ? (
                <button
                  type="button"
                  className="circle-stop-btn"
                  title="Cancel running agent"
                  aria-label="Cancel running agent"
                  onClick={onCancel}
                >
                  <Square size={11} fill="currentColor" />
                </button>
              ) : (
                <button
                  type="button"
                  className="circle-send-btn"
                  title="Send prompt"
                  aria-label="Send prompt"
                  disabled={!connected || !draft.trim()}
                  onClick={submitDraft}
                >
                  <ArrowUp size={14} strokeWidth={2.2} />
                </button>
              )}
            </div>
          </div>
          )}
        </div>
      </div>
    </main>
  );
}
