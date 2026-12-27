//! Shared types, status helpers, and live stopwatch components for SwarmWorktreeView.

import { useEffect, useState } from "react";
import { Clock } from "lucide-react";
import type {
  AgentProfile,
  CapabilityDescriptor,
  CostTier,
  FailoverRecord,
  ModelPoolEntry,
  ShellRetryTelemetry,
  SubAgentPhase,
  SubagentInspectResult,
  SubagentMergeResult,
  SubagentRunRow,
  SwarmConfig,
  SwarmTaskStatus,
  WorktreeInfo,
} from "../../lib/protocol";
import type { BlackboardNotice, SubagentLiveBuffer } from "../../store/useFeroStore";

export type SwarmSubTab = "runs" | "routing" | "profiles" | "worktrees" | "blackboard";
export type InspectorTab = "stream" | "tools" | "diff" | "mailbox" | "failovers";

export const COST_TIERS: { value: CostTier; label: string }[] = [
  { value: "free", label: "Free" },
  { value: "low", label: "Low" },
  { value: "mid", label: "Mid" },
  { value: "high", label: "High" },
];

export interface UnifiedSubagentRun {
  agent_id: string;
  run_id: string;
  task_name: string;
  role: string;
  status: string;
  provider: string;
  model: string;
  previousProvider?: string;
  previousModel?: string;
  isolation: string;
  tokens_used: number;
  duration_ms: number;
  preloaded_skills: string[];
  failovers: FailoverRecord[];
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

export interface SwarmWorktreeViewProps {
  swarmTasks: SwarmTaskStatus[];
  worktrees: WorktreeInfo[];
  blackboardFeed: BlackboardNotice[];
  swarmConfig: SwarmConfig;
  modelPool: ModelPoolEntry[];
  agentProfiles: AgentProfile[];
  capabilities: CapabilityDescriptor[];
  subagentRuns: SubagentRunRow[];
  subagentLive: Record<string, SubagentLiveBuffer>;
  selectedSubagentId: string | null;
  subagentInspect: SubagentInspectResult | null;
  requestedSubTab?: { tab: SwarmSubTab; seq: number } | null;
  onRefresh: () => void;
  onUpdateSwarmConfig: (patch: Partial<SwarmConfig>) => Promise<void>;
  onResetModelBreaker: (provider: string, model?: string) => Promise<void>;
  onUpsertAgentProfile: (profile: AgentProfile) => Promise<void>;
  onDeleteAgentProfile: (name: string) => Promise<void>;
  onInspectSubagent: (agentId: string) => Promise<void>;
  onSteerSubagent: (agentId: string, message: string) => Promise<void>;
  onReassignSubagent: (agentId: string, provider: string, model: string) => Promise<void>;
  onResumeSubagent: (agentId: string, prompt?: string) => Promise<void>;
  onCancelSubagent: (agentId: string) => Promise<void>;
  onMergeSubagent: (
    agentId: string,
    strategy?: "merge" | "squash",
  ) => Promise<SubagentMergeResult>;
  onSpawnSubagent?: (
    name: string,
    prompt: string,
    isolateWorktree: boolean,
    role?: string,
  ) => Promise<void>;
  onDiffWorktree: (taskId: string) => Promise<string>;
  onMergeWorktree: (taskId: string) => Promise<void>;
  onCleanupWorktree: (taskId: string) => Promise<void>;
}

export function parseJsonArray<T>(raw?: string | null): T[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as T[]) : [];
  } catch {
    return [];
  }
}

export function statusDotClass(status: string): string {
  const s = status.toLowerCase();
  if (s === "running" || s === "planning" || s === "spawning") return "running";
  if (s === "completed" || s === "ok") return "ok";
  if (s === "failed" || s === "error") return "err";
  if (s === "cancelled" || s === "waiting_for_user") return "warn";
  return "idle";
}

export function circuitDotColor(state: ModelPoolEntry["circuit_state"]): string {
  if (state === "open") return "var(--crimson)";
  if (state === "half_open") return "var(--amber)";
  return "var(--emerald)";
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

export function formatTokensShort(tokens: number): string {
  if (tokens >= 1000) {
    return `${(tokens / 1000).toFixed(1)}k tok`;
  }
  return `${tokens} tok`;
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

export function WorkerTimingSummary({
  status,
  startedAtMs,
  durationMs,
  tokensUsed,
}: {
  status: string;
  startedAtMs?: number;
  durationMs: number;
  tokensUsed: number;
}) {
  const isActive =
    status === "running" ||
    status === "planning" ||
    status === "spawning" ||
    status === "waiting_on_tool" ||
    status === "verifying";
  const elapsedMs = useElapsedMs(
    isActive ? startedAtMs ?? null : null,
    isActive ? null : Date.now(),
  );

  if (isActive && startedAtMs != null) {
    return (
      <span
        className="mono"
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 4,
          color: "var(--accent-cyan)",
        }}
      >
        <Clock size={10} />
        {formatStopwatch(elapsedMs)}
        {tokensUsed > 0 ? ` · ${formatTokensShort(tokensUsed)}` : ""}
      </span>
    );
  }

  if (durationMs > 0 || tokensUsed > 0) {
    const parts: string[] = [];
    if (durationMs > 0) parts.push(`${(durationMs / 1000).toFixed(1)}s`);
    if (tokensUsed > 0) parts.push(formatTokensShort(tokensUsed));
    return (
      <span className="mono" style={{ color: "var(--text-muted)" }}>
        {parts.join(" · ")}
      </span>
    );
  }

  return (
    <span className="mono" style={{ color: "var(--text-muted)" }}>
      {status}
    </span>
  );
}
