import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  Clock,
  GitBranch,
  GitMerge,
  Loader2,
  Play,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Send,
  ShieldCheck,
  Square,
  Trash2,
} from "lucide-react";
import type {
  AgentProfile,
  CapabilityDescriptor,
  CostTier,
  FailoverRecord,
  ModelPoolEntry,
  ShellRetryTelemetry,
  SubAgentPhase,
  SubagentInspectResult,
  SubagentMailboxMessage,
  SubagentMergeResult,
  SubagentRunRow,
  SwarmConfig,
  SwarmTaskStatus,
  WorktreeInfo,
} from "../lib/protocol";
import type { BlackboardNotice, SubagentLiveBuffer } from "../store/useFeroStore";
import { AgentsConfigView } from "./AgentsConfigView";

export type SwarmSubTab = "runs" | "routing" | "profiles" | "worktrees" | "blackboard";
type InspectorTab = "stream" | "tools" | "diff" | "mailbox" | "failovers";

const COST_TIERS: { value: CostTier; label: string }[] = [
  { value: "free", label: "Free" },
  { value: "low", label: "Low" },
  { value: "mid", label: "Mid" },
  { value: "high", label: "High" },
];

interface SwarmWorktreeViewProps {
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

function parseJsonArray<T>(raw?: string | null): T[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as T[]) : [];
  } catch {
    return [];
  }
}

function statusDotClass(status: string): string {
  const s = status.toLowerCase();
  if (s === "running" || s === "planning" || s === "spawning") return "running";
  if (s === "completed" || s === "ok") return "ok";
  if (s === "failed" || s === "error") return "err";
  if (s === "cancelled" || s === "waiting_for_user") return "warn";
  return "idle";
}

function circuitDotColor(state: ModelPoolEntry["circuit_state"]): string {
  if (state === "open") return "var(--crimson)";
  if (state === "half_open") return "var(--amber)";
  return "var(--emerald)";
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

function formatTokensShort(tokens: number): string {
  if (tokens >= 1000) {
    return `${(tokens / 1000).toFixed(1)}k tok`;
  }
  return `${tokens} tok`;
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

function WorkerTimingSummary({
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

export function SwarmWorktreeView({
  worktrees,
  blackboardFeed,
  swarmConfig,
  modelPool,
  agentProfiles,
  capabilities,
  subagentRuns,
  subagentLive,
  selectedSubagentId,
  subagentInspect,
  requestedSubTab,
  onRefresh,
  onUpdateSwarmConfig,
  onResetModelBreaker,
  onUpsertAgentProfile,
  onDeleteAgentProfile,
  onInspectSubagent,
  onSteerSubagent,
  onReassignSubagent,
  onResumeSubagent,
  onCancelSubagent,
  onMergeSubagent,
  onSpawnSubagent,
  onDiffWorktree,
  onMergeWorktree,
  onCleanupWorktree,
}: SwarmWorktreeViewProps) {
  const [subTab, setSubTab] = useState<SwarmSubTab>(requestedSubTab?.tab ?? "runs");
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>("stream");
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [diffText, setDiffText] = useState<string>("");
  const [spawnName, setSpawnName] = useState("");
  const [spawnRole, setSpawnRole] = useState("");
  const [spawnPrompt, setSpawnPrompt] = useState("");
  const [spawning, setSpawning] = useState(false);
  const [resettingKey, setResettingKey] = useState<string | null>(null);

  useEffect(() => {
    if (requestedSubTab?.tab) {
      setSubTab(requestedSubTab.tab);
    }
  }, [requestedSubTab]);

  const [steerInput, setSteerInput] = useState("");
  const [reassignTarget, setReassignTarget] = useState("");
  const [operatorBusy, setOperatorBusy] = useState<string | null>(null);
  const [operatorFeedback, setOperatorFeedback] = useState<{
    kind: "ok" | "err" | "warn";
    text: string;
    conflicts?: string[];
  } | null>(null);

  // Deduplicate providers from modelPool with worst circuit state for health dots
  const providerHealth = useMemo(() => {
    const map = new Map<
      string,
      {
        provider: string;
        circuit_state: ModelPoolEntry["circuit_state"];
        cooldown: number;
        modelCount: number;
        lastError?: string | null;
      }
    >();
    for (const entry of modelPool) {
      const existing = map.get(entry.provider);
      if (!existing) {
        map.set(entry.provider, {
          provider: entry.provider,
          circuit_state: entry.circuit_state,
          cooldown: entry.cooldown_remaining_sec,
          modelCount: 1,
          lastError: entry.last_error,
        });
      } else {
        existing.modelCount += 1;
        if (entry.circuit_state === "open") {
          existing.circuit_state = "open";
          existing.cooldown = Math.max(existing.cooldown, entry.cooldown_remaining_sec);
          existing.lastError = entry.last_error ?? existing.lastError;
        } else if (entry.circuit_state === "half_open" && existing.circuit_state === "closed") {
          existing.circuit_state = "half_open";
        }
      }
    }
    return Array.from(map.values());
  }, [modelPool]);

  // Merge live buffers + persisted runs into one unified sorted list
  const unifiedRuns = useMemo(() => {
    const byId = new Map<
      string,
      {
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
    >();

    for (const r of subagentRuns) {
      const failovers = parseJsonArray<FailoverRecord>(r.failover_history_json);
      const lastFo = failovers[failovers.length - 1];
      byId.set(r.agent_id, {
        agent_id: r.agent_id,
        run_id: r.run_id,
        task_name: r.task_name,
        role: r.role,
        status: r.status,
        provider: r.provider,
        model: r.model,
        previousProvider: lastFo?.from_provider,
        previousModel: lastFo?.from_model,
        isolation: r.isolation,
        tokens_used: r.tokens_used,
        duration_ms: r.duration_ms,
        preloaded_skills: [],
        failovers,
        worktree_id: r.worktree_id,
        error: r.error,
        updated_at: r.updated_at,
      });
    }

    for (const live of Object.values(subagentLive)) {
      const existing = byId.get(live.agent_id);
      byId.set(live.agent_id, {
        agent_id: live.agent_id,
        run_id: live.run_id,
        task_name: live.task_name || existing?.task_name || live.agent_id,
        role: live.role || existing?.role || "worker",
        status: live.status || existing?.status || "running",
        provider: live.provider || existing?.provider || "",
        model: live.model || existing?.model || "",
        previousProvider: live.previousProvider ?? existing?.previousProvider,
        previousModel: live.previousModel ?? existing?.previousModel,
        isolation: live.isolation || existing?.isolation || "worktree",
        tokens_used: Math.max(live.tokens_used, existing?.tokens_used ?? 0),
        duration_ms: Math.max(live.duration_ms, existing?.duration_ms ?? 0),
        preloaded_skills: live.preloaded_skills,
        failovers:
          live.failovers.length > 0 ? live.failovers : existing?.failovers ?? [],
        worktree_id: live.worktree_id ?? existing?.worktree_id ?? null,
        error: live.error ?? existing?.error ?? null,
        waveIndex: live.waveIndex ?? existing?.waveIndex,
        phase: live.phase ?? existing?.phase,
        startedAtMs: live.startedAtMs ?? existing?.startedAtMs,
        llmWaitMs: live.llmWaitMs ?? existing?.llmWaitMs,
        toolExecMs: live.toolExecMs ?? existing?.toolExecMs,
        shellRetries: live.shellRetries ?? existing?.shellRetries,
        updated_at: live.updated_at || existing?.updated_at || "",
      });
    }

    return Array.from(byId.values()).sort((a, b) =>
      b.updated_at.localeCompare(a.updated_at),
    );
  }, [subagentRuns, subagentLive]);

  const activeAgentId = selectedSubagentId ?? unifiedRuns[0]?.agent_id ?? null;
  const activeRun = unifiedRuns.find((r) => r.agent_id === activeAgentId) ?? null;
  const activeLive = activeAgentId ? subagentLive[activeAgentId] ?? null : null;
  const activeInspect =
    subagentInspect && subagentInspect.run.agent_id === activeAgentId
      ? subagentInspect
      : null;

  const toggleAllowedProvider = (prov: string) => {
    const current = swarmConfig.allowed_providers;
    const next = current.includes(prov)
      ? current.filter((p) => p !== prov)
      : [...current, prov];
    void onUpdateSwarmConfig({ allowed_providers: next });
  };

  const inspectDiff = async (taskId: string) => {
    setSelectedTaskId(taskId);
    const out = await onDiffWorktree(taskId);
    setDiffText(out);
  };

  const worktreeDiffText = useMemo(() => {
    const raw = activeInspect?.worktree_diff;
    if (!raw) return "";
    if (typeof raw === "string") return raw;
    return raw.diff_text ?? "";
  }, [activeInspect]);

  const activeMailbox = useMemo(() => {
    if (activeInspect && activeInspect.mailbox.length > 0) {
      return activeInspect.mailbox;
    }
    return activeLive?.mailbox ?? [];
  }, [activeInspect, activeLive]);

  const activeFailovers = useMemo(() => {
    if (activeLive && activeLive.failovers.length > 0) return activeLive.failovers;
    if (activeInspect) {
      return parseJsonArray<FailoverRecord>(activeInspect.run.failover_history_json);
    }
    return activeRun?.failovers ?? [];
  }, [activeLive, activeInspect, activeRun]);

  const healthyPoolChoices = useMemo(
    () => modelPool.filter((e) => e.configured && e.circuit_state !== "open"),
    [modelPool],
  );

  const poolHealthStats = useMemo(() => {
    let healthy = 0;
    let cooldown = 0;
    let halfOpen = 0;
    for (const entry of modelPool) {
      if (entry.circuit_state === "open") cooldown += 1;
      else if (entry.circuit_state === "half_open") halfOpen += 1;
      else healthy += 1;
    }
    return { healthy, cooldown, halfOpen, total: modelPool.length };
  }, [modelPool]);

  const allMailboxMessages = useMemo(() => {
    const seen = new Map<string, SubagentMailboxMessage>();
    for (const live of Object.values(subagentLive)) {
      for (const m of live.mailbox) {
        seen.set(m.id, m);
      }
    }
    if (subagentInspect) {
      for (const m of subagentInspect.mailbox) {
        seen.set(m.id, m);
      }
    }
    return Array.from(seen.values()).sort((a, b) =>
      b.created_at.localeCompare(a.created_at),
    );
  }, [subagentLive, subagentInspect]);

  const handleResetBreaker = async (provider: string, model?: string) => {
    const key = model ? `${provider}/${model}` : provider;
    setResettingKey(key);
    try {
      await onResetModelBreaker(provider, model);
    } finally {
      setResettingKey(null);
    }
  };

  const handleSteer = async () => {
    if (!activeAgentId || !steerInput.trim()) return;
    setOperatorBusy("steer");
    setOperatorFeedback(null);
    try {
      await onSteerSubagent(activeAgentId, steerInput.trim());
      setSteerInput("");
      setOperatorFeedback({ kind: "ok", text: "Steering instruction queued." });
    } catch (err) {
      setOperatorFeedback({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOperatorBusy(null);
    }
  };

  const handleReassign = async () => {
    if (!activeAgentId || !reassignTarget) return;
    const sep = reassignTarget.indexOf("/");
    if (sep <= 0) return;
    const provider = reassignTarget.slice(0, sep);
    const model = reassignTarget.slice(sep + 1);
    setOperatorBusy("reassign");
    setOperatorFeedback(null);
    try {
      await onReassignSubagent(activeAgentId, provider, model);
      setOperatorFeedback({
        kind: "ok",
        text: `Reassigned ${activeAgentId} to ${provider}/${model}.`,
      });
    } catch (err) {
      setOperatorFeedback({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOperatorBusy(null);
    }
  };

  const handleResume = async () => {
    if (!activeAgentId) return;
    setOperatorBusy("resume");
    setOperatorFeedback(null);
    try {
      await onResumeSubagent(activeAgentId);
      setOperatorFeedback({ kind: "ok", text: `Resumed ${activeAgentId}.` });
    } catch (err) {
      setOperatorFeedback({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOperatorBusy(null);
    }
  };

  const handleMerge = async () => {
    if (!activeAgentId) return;
    setOperatorBusy("merge");
    setOperatorFeedback(null);
    try {
      const res = await onMergeSubagent(activeAgentId, "merge");
      const conflictFiles = res.conflict_files ?? res.conflicts ?? [];
      if (res.merged) {
        setOperatorFeedback({
          kind: "ok",
          text: res.message || `Merged ${activeAgentId} worktree cleanly.`,
        });
      } else {
        setOperatorFeedback({
          kind: "warn",
          text: res.message || "Merge conflict detected.",
          conflicts: conflictFiles,
        });
      }
    } catch (err) {
      setOperatorFeedback({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOperatorBusy(null);
    }
  };

  const handleCancel = async () => {
    if (!activeAgentId) return;
    setOperatorBusy("cancel");
    setOperatorFeedback(null);
    try {
      await onCancelSubagent(activeAgentId);
      setOperatorFeedback({ kind: "warn", text: `Cancellation requested for ${activeAgentId}.` });
    } catch (err) {
      setOperatorFeedback({
        kind: "err",
        text: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setOperatorBusy(null);
    }
  };

  return (
    <div className="panel-detail">
      {/* Persistent Swarm Control Header */}
      <section className="card-surface swarm-routing-card" aria-label="Swarm control header">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <ShieldCheck
                size={16}
                style={{
                  color: swarmConfig.enabled ? "var(--accent-cyan)" : "var(--text-muted)",
                }}
              />
              <h2 style={{ margin: 0, fontSize: 15.5, fontWeight: 600 }}>
                Swarm Mission Control
              </h2>
            </div>
            <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
              Run parallel specialist subagents, inspect model routing health, and merge isolated worktrees.
            </span>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 14, flexWrap: "wrap" }}>
            <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <span style={{ fontSize: 12, fontWeight: 600 }}>Swarm</span>
              <label className="switch-control" htmlFor="swarm-master-enabled-toggle">
                <input
                  id="swarm-master-enabled-toggle"
                  type="checkbox"
                  role="switch"
                  checked={swarmConfig.enabled}
                  onChange={(e) =>
                    void onUpdateSwarmConfig({ enabled: e.target.checked })
                  }
                />
                <span className="switch-track" aria-hidden="true" />
                <span className="sr-only">Enable Swarm</span>
              </label>
              <span
                className="mono"
                style={{
                  fontSize: 11,
                  color: swarmConfig.enabled ? "var(--emerald)" : "var(--text-muted)",
                }}
              >
                {swarmConfig.enabled ? "ON" : "OFF"}
              </span>
            </div>

            <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <span style={{ fontSize: 12, fontWeight: 600 }}>Multi-Provider Routing</span>
              <label className="switch-control" htmlFor="swarm-multi-provider-toggle">
                <input
                  id="swarm-multi-provider-toggle"
                  type="checkbox"
                  role="switch"
                  checked={swarmConfig.multi_provider_routing}
                  onChange={(e) =>
                    void onUpdateSwarmConfig({ multi_provider_routing: e.target.checked })
                  }
                />
                <span className="switch-track" aria-hidden="true" />
                <span className="sr-only">Toggle Multi-Provider Routing</span>
              </label>
              <span
                className="mono"
                style={{
                  fontSize: 11,
                  color: swarmConfig.multi_provider_routing
                    ? "var(--accent-cyan)"
                    : "var(--text-muted)",
                }}
              >
                {swarmConfig.multi_provider_routing ? "ON" : "OFF"}
              </span>
            </div>

            <button type="button" className="btn" onClick={onRefresh}>
              <RefreshCw size={13} strokeWidth={1.6} />
              Refresh
            </button>
          </div>
        </div>

        {/* Quick Status Chips */}
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <span className="pill mono">Max Parallel: {swarmConfig.max_parallel_agents}</span>
          <span className="pill mono">Max Depth: {swarmConfig.max_depth}</span>
          <span className="pill mono">
            Auto-Failover: {swarmConfig.auto_failover ? "ON" : "OFF"}
          </span>
          <span className="pill mono">
            Budget:{" "}
            {swarmConfig.max_swarm_tokens >= 1000
              ? `${Math.round(swarmConfig.max_swarm_tokens / 1000)}K`
              : swarmConfig.max_swarm_tokens}{" "}
            tok
          </span>
          <span
            className="pill mono"
            style={{
              borderColor:
                poolHealthStats.cooldown > 0
                  ? "rgba(245, 158, 11, 0.4)"
                  : "var(--emerald-border)",
              color:
                poolHealthStats.cooldown > 0
                  ? "var(--amber)"
                  : "var(--emerald)",
            }}
          >
            Model Pool: {poolHealthStats.healthy} healthy / {poolHealthStats.cooldown} cooldown
          </span>
        </div>

        {/* 5 Clean Sub-Tabs */}
        <div className="segmented-track" role="tablist" aria-label="Swarm views" style={{ width: "fit-content", maxWidth: "100%", flexWrap: "wrap" }}>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "runs"}
            className={`segmented-btn ${subTab === "runs" ? "active" : ""}`}
            onClick={() => setSubTab("runs")}
          >
            Runs &amp; Inspector ({unifiedRuns.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "routing"}
            className={`segmented-btn ${subTab === "routing" ? "active" : ""}`}
            onClick={() => setSubTab("routing")}
          >
            Routing &amp; Pool ({modelPool.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "profiles"}
            className={`segmented-btn ${subTab === "profiles" ? "active" : ""}`}
            onClick={() => setSubTab("profiles")}
          >
            Agent Profiles ({agentProfiles.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "worktrees"}
            className={`segmented-btn ${subTab === "worktrees" ? "active" : ""}`}
            onClick={() => setSubTab("worktrees")}
          >
            Worktrees &amp; Diff ({worktrees.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === "blackboard"}
            className={`segmented-btn ${subTab === "blackboard" ? "active" : ""}`}
            onClick={() => setSubTab("blackboard")}
          >
            Blackboard &amp; Mailbox ({allMailboxMessages.length + blackboardFeed.length})
          </button>
        </div>
      </section>

      {/* Sub-Tab 1: Runs & Inspector */}
      {subTab === "runs" && (
        <>
          {onSpawnSubagent && (
            <form
              className="card-surface"
              style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}
              onSubmit={async (e) => {
                e.preventDefault();
                if (!spawnPrompt.trim()) return;
                setSpawning(true);
                try {
                  await onSpawnSubagent(
                    spawnName.trim() || `worker-${Date.now().toString().slice(-4)}`,
                    spawnPrompt.trim(),
                    true,
                    spawnRole || undefined,
                  );
                  setSpawnName("");
                  setSpawnPrompt("");
                } finally {
                  setSpawning(false);
                }
              }}
            >
              <select
                className="input-field mono"
                style={{ width: 140 }}
                aria-label="Specialist profile"
                value={spawnRole}
                onChange={(e) => setSpawnRole(e.target.value)}
              >
                <option value="">Default role</option>
                {agentProfiles.map((p) => (
                  <option key={p.name} value={p.name}>
                    {p.name}
                  </option>
                ))}
              </select>
              <input
                className="input-field"
                style={{ width: 145 }}
                placeholder="Subagent name"
                aria-label="Subagent name"
                value={spawnName}
                onChange={(e) => setSpawnName(e.target.value)}
              />
              <input
                className="input-field"
                style={{ flex: 1, minWidth: 200 }}
                placeholder="Task prompt for isolated subagent..."
                aria-label="Subagent task prompt"
                value={spawnPrompt}
                onChange={(e) => setSpawnPrompt(e.target.value)}
              />
              <button
                type="submit"
                className="btn btn-primary"
                disabled={spawning || !spawnPrompt.trim()}
              >
                <Play size={13} strokeWidth={1.6} />
                {spawning ? "Spawning..." : "Spawn Subagent"}
              </button>
            </form>
          )}

          <div className="swarm-split-grid">
            {/* Left: Subagent Runs List */}
            <section className="card-surface swarm-list-pane" aria-label="Subagent runs">
              <div className="rail-section-header" style={{ padding: 0, marginBottom: 8 }}>
                <span>Subagent Runs ({unifiedRuns.length})</span>
              </div>
              {unifiedRuns.length === 0 ? (
                <div className="empty-state">
                  <span>No subagents spawned yet.</span>
                </div>
              ) : (
                <div className="swarm-run-list">
                  {unifiedRuns.map((run) => {
                    const isSelected = activeAgentId === run.agent_id;
                    const dotCls = statusDotClass(run.status);
                    const hasFailover =
                      !!run.previousProvider &&
                      (run.previousProvider !== run.provider ||
                        run.previousModel !== run.model);
                    return (
                      <button
                        key={run.agent_id}
                        type="button"
                        className={`swarm-run-item ${isSelected ? "active" : ""}`}
                        onClick={() => void onInspectSubagent(run.agent_id)}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            width: "100%",
                            gap: 6,
                          }}
                        >
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                            <span className={`swarm-status-dot ${dotCls}`} />
                            <span
                              style={{
                                fontWeight: 600,
                                fontSize: 12.5,
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {run.task_name}
                            </span>
                          </span>
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                            {run.waveIndex != null && run.waveIndex > 0 && (
                              <span
                                className="pill mono"
                                style={{
                                  fontSize: 9.5,
                                  padding: "1px 5px",
                                  color: "var(--accent-cyan)",
                                  borderColor: "rgba(56, 189, 248, 0.3)",
                                }}
                              >
                                W{run.waveIndex}
                              </span>
                            )}
                            <span className="pill mono" style={{ fontSize: 10 }}>
                              {run.role}
                            </span>
                          </span>
                        </div>

                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            width: "100%",
                            gap: 6,
                            fontSize: 11,
                          }}
                        >
                          <span className="mono" style={{ color: "var(--text-secondary)" }}>
                            {hasFailover ? (
                              <span className="failover-pill">
                                {run.previousModel?.toLowerCase().startsWith(`${(run.previousProvider ?? "").toLowerCase()}/`)
                                  ? run.previousModel
                                  : `${run.previousProvider}/${run.previousModel}`}
                                <ArrowRight size={10} />
                                {run.model?.toLowerCase().startsWith(`${(run.provider ?? "").toLowerCase()}/`)
                                  ? run.model
                                  : `${run.provider}/${run.model}`}
                              </span>
                            ) : run.model?.toLowerCase().startsWith(`${(run.provider || "active").toLowerCase()}/`) ? (
                              run.model
                            ) : (
                              `${run.provider || "active"}/${run.model || "model"}`
                            )}
                          </span>
                          <WorkerTimingSummary
                            status={run.status}
                            startedAtMs={run.startedAtMs}
                            durationMs={run.duration_ms}
                            tokensUsed={run.tokens_used}
                          />
                        </div>

                        {((run.llmWaitMs ?? 0) > 0 || (run.toolExecMs ?? 0) > 0) && (
                          <div
                            className="mono"
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 8,
                              width: "100%",
                              fontSize: 10,
                              color: "var(--text-muted)",
                            }}
                          >
                            <span>LLM {((run.llmWaitMs ?? 0) / 1000).toFixed(1)}s</span>
                            <span>Tools {((run.toolExecMs ?? 0) / 1000).toFixed(1)}s</span>
                            {run.phase && <span>· {run.phase.replace("_", " ")}</span>}
                          </div>
                        )}
                      </button>
                    );
                  })}
                </div>
              )}
            </section>

            {/* Right: Subagent Inspector */}
            <section className="card-surface swarm-inspector-pane" aria-label="Subagent inspector">
              {!activeRun ? (
                <div className="empty-state">
                  <span>Select a subagent run to inspect live stream, tools, diffs, and mailbox.</span>
                </div>
              ) : (
                <>
                  {/* Inspector Header */}
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      flexWrap: "wrap",
                      paddingBottom: 8,
                      borderBottom: "1px solid var(--border-hairline)",
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                      <span className={`swarm-status-dot ${statusDotClass(activeRun.status)}`} />
                      <strong style={{ fontSize: 13.5 }}>{activeRun.task_name}</strong>
                      {activeRun.waveIndex != null && activeRun.waveIndex > 0 && (
                        <span
                          className="pill mono"
                          style={{
                            fontSize: 10.5,
                            color: "var(--accent-cyan)",
                            borderColor: "rgba(56, 189, 248, 0.3)",
                          }}
                        >
                          W{activeRun.waveIndex}
                        </span>
                      )}
                      <span className="pill mono" style={{ fontSize: 10.5 }}>
                        {activeRun.role}
                      </span>
                      <span className="pill mono" style={{ fontSize: 10.5 }}>
                        {activeRun.isolation}
                      </span>
                      <span className="pill mono" style={{ fontSize: 10.5, color: "var(--accent-cyan)" }}>
                        {activeRun.provider}/{activeRun.model}
                      </span>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 10, fontSize: 11 }}>
                      {((activeRun.llmWaitMs ?? 0) > 0 || (activeRun.toolExecMs ?? 0) > 0) && (
                        <span className="mono" style={{ color: "var(--text-muted)" }}>
                          LLM {((activeRun.llmWaitMs ?? 0) / 1000).toFixed(1)}s · Tools{" "}
                          {((activeRun.toolExecMs ?? 0) / 1000).toFixed(1)}s
                        </span>
                      )}
                      <WorkerTimingSummary
                        status={activeRun.status}
                        startedAtMs={activeRun.startedAtMs}
                        durationMs={activeRun.duration_ms}
                        tokensUsed={activeRun.tokens_used}
                      />
                    </div>
                  </div>

                  {/* Inspector Tabs */}
                  <div className="segmented-track" role="tablist" aria-label="Inspector sections">
                    <button
                      type="button"
                      role="tab"
                      aria-selected={inspectorTab === "stream"}
                      className={`segmented-btn ${inspectorTab === "stream" ? "active" : ""}`}
                      onClick={() => setInspectorTab("stream")}
                    >
                      Live Stream &amp; Reasoning
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={inspectorTab === "tools"}
                      className={`segmented-btn ${inspectorTab === "tools" ? "active" : ""}`}
                      onClick={() => setInspectorTab("tools")}
                    >
                      Tool Calls ({activeLive?.toolCalls.length ?? 0})
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={inspectorTab === "diff"}
                      className={`segmented-btn ${inspectorTab === "diff" ? "active" : ""}`}
                      onClick={() => setInspectorTab("diff")}
                    >
                      Worktree Diff
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={inspectorTab === "mailbox"}
                      className={`segmented-btn ${inspectorTab === "mailbox" ? "active" : ""}`}
                      onClick={() => setInspectorTab("mailbox")}
                    >
                      Mailbox ({activeMailbox.length})
                    </button>
                    <button
                      type="button"
                      role="tab"
                      aria-selected={inspectorTab === "failovers"}
                      className={`segmented-btn ${inspectorTab === "failovers" ? "active" : ""}`}
                      onClick={() => setInspectorTab("failovers")}
                    >
                      Failovers ({activeFailovers.length})
                    </button>
                  </div>

                  {/* Inspector Body */}
                  <div className="swarm-inspector-body">
                    {inspectorTab === "stream" && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                        {activeRun.error && (
                          <div className="notice-line error">{activeRun.error}</div>
                        )}
                        {activeRun.shellRetries && activeRun.shellRetries.length > 0 && (
                          <div className="swarm-subcard" aria-label="Shell retry and self-repair notices">
                            <div
                              className="form-label"
                              style={{
                                marginBottom: 6,
                                display: "flex",
                                alignItems: "center",
                                gap: 6,
                                color: "var(--amber)",
                              }}
                            >
                              <AlertTriangle size={12} />
                              Shell Self-Repair ({activeRun.shellRetries.length})
                            </div>
                            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                              {activeRun.shellRetries.slice(-5).map((retry, idx) => (
                                <div
                                  key={`${retry.command}-${idx}`}
                                  style={{
                                    fontSize: 11.5,
                                    padding: "6px 8px",
                                    borderRadius: 6,
                                    backgroundColor: retry.aborted
                                      ? "var(--crimson-bg)"
                                      : "var(--amber-bg)",
                                    border: retry.aborted
                                      ? "1px solid rgba(239, 68, 68, 0.3)"
                                      : "1px solid rgba(245, 158, 11, 0.28)",
                                  }}
                                >
                                  <div
                                    className="mono"
                                    style={{
                                      display: "flex",
                                      alignItems: "center",
                                      justifyContent: "space-between",
                                      gap: 8,
                                      fontSize: 11,
                                    }}
                                  >
                                    <span
                                      style={{
                                        overflow: "hidden",
                                        textOverflow: "ellipsis",
                                        whiteSpace: "nowrap",
                                      }}
                                      title={retry.command}
                                    >
                                      {retry.command}
                                    </span>
                                    <span style={{ flexShrink: 0 }}>
                                      exit {retry.exit_code} · fail #{retry.consecutive_failures}
                                      {retry.aborted ? " · ABORTED" : ""}
                                    </span>
                                  </div>
                                  {retry.recovery_hint && (
                                    <div
                                      style={{
                                        marginTop: 3,
                                        fontSize: 11,
                                        color: "var(--text-secondary)",
                                      }}
                                    >
                                      {retry.recovery_hint}
                                    </div>
                                  )}
                                </div>
                              ))}
                            </div>
                          </div>
                        )}
                        {activeLive?.reasoningText && (
                          <div className="swarm-subcard">
                            <div className="form-label" style={{ marginBottom: 4 }}>
                              Reasoning
                            </div>
                            <pre className="swarm-pre">{activeLive.reasoningText}</pre>
                          </div>
                        )}
                        <div className="swarm-subcard">
                          <div className="form-label" style={{ marginBottom: 4 }}>
                            Output Stream
                          </div>
                          <pre className="swarm-pre">
                            {activeLive?.streamText ||
                              activeInspect?.run.summary ||
                              "(no output streamed yet)"}
                          </pre>
                        </div>
                      </div>
                    )}

                    {inspectorTab === "tools" && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                        {(activeLive?.toolCalls ?? []).length === 0 ? (
                          <div className="empty-state">
                            <span>No live tool calls recorded for this subagent.</span>
                          </div>
                        ) : (
                          activeLive!.toolCalls.map((tc) => (
                            <div key={tc.call_id} className="swarm-subcard">
                              <div
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                }}
                              >
                                <span className="mono" style={{ fontWeight: 600, fontSize: 12 }}>
                                  {tc.tool}
                                </span>
                                <span
                                  className={`tool-badge ${tc.status}`}
                                  style={
                                    tc.status === "aborted"
                                      ? {
                                          backgroundColor: "var(--amber-bg)",
                                          color: "var(--amber)",
                                          border: "1px solid rgba(245, 158, 11, 0.28)",
                                        }
                                      : undefined
                                  }
                                >
                                  {tc.status === "running"
                                    ? "RUNNING"
                                    : tc.status === "aborted"
                                      ? "ABORTED"
                                      : `${tc.status.toUpperCase()}${tc.duration_ms !== undefined ? ` ${tc.duration_ms}ms` : ""}`}
                                </span>
                              </div>
                              {tc.error && (
                                <div style={{ color: "var(--crimson-text)", fontSize: 11.5, marginTop: 4 }}>
                                  {tc.error}
                                </div>
                              )}
                            </div>
                          ))
                        )}
                      </div>
                    )}

                    {inspectorTab === "diff" && (
                      <div className="diff-view">
                        {(worktreeDiffText || "(no worktree diff available)").split("\n").map((line, idx) => (
                          <div
                            key={idx}
                            className={`diff-line ${
                              line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : ""
                            }`}
                          >
                            {line || " "}
                          </div>
                        ))}
                      </div>
                    )}

                    {inspectorTab === "mailbox" && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                        {activeMailbox.length === 0 ? (
                          <div className="empty-state">
                            <span>No peer-to-peer mailbox messages yet.</span>
                          </div>
                        ) : (
                          activeMailbox.map((m) => (
                            <div key={m.id} className="swarm-subcard">
                              <div
                                style={{
                                  display: "flex",
                                  justifyContent: "space-between",
                                  fontSize: 11.5,
                                  marginBottom: 4,
                                }}
                              >
                                <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                                  {m.from_agent} -&gt; {m.to_agent}
                                </span>
                                <span style={{ fontWeight: 600 }}>{m.subject}</span>
                              </div>
                              <div style={{ fontSize: 12, color: "var(--text-secondary)", whiteSpace: "pre-wrap" }}>
                                {m.body}
                              </div>
                            </div>
                          ))
                        )}
                      </div>
                    )}

                    {inspectorTab === "failovers" && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                        {activeFailovers.length === 0 ? (
                          <div className="empty-state">
                            <span>No model failovers triggered on this subagent.</span>
                          </div>
                        ) : (
                          activeFailovers.map((fo, idx) => (
                            <div key={`${fo.timestamp}-${idx}`} className="swarm-subcard">
                              <div
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                  gap: 8,
                                }}
                              >
                                <span className="failover-pill mono">
                                  {fo.from_provider}/{fo.from_model}
                                  <ArrowRight size={11} />
                                  {fo.to_provider}/{fo.to_model}
                                </span>
                                <span className="pill mono" style={{ fontSize: 10 }}>
                                  Tier {fo.tier}
                                </span>
                              </div>
                              <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 4 }}>
                                {fo.reason}
                              </div>
                            </div>
                          ))
                        )}
                      </div>
                    )}
                  </div>

                  {/* Operator Feedback */}
                  {operatorFeedback && (
                    <div
                      role="status"
                      className={`notice-line ${
                        operatorFeedback.kind === "err"
                          ? "error"
                          : operatorFeedback.kind === "warn"
                            ? "warn"
                            : ""
                      }`}
                    >
                      <div>{operatorFeedback.text}</div>
                      {operatorFeedback.conflicts && operatorFeedback.conflicts.length > 0 && (
                        <div className="mono" style={{ fontSize: 11, marginTop: 4 }}>
                          <AlertTriangle
                            size={11}
                            style={{ marginRight: 4, verticalAlign: "middle" }}
                          />
                          Conflict files: {operatorFeedback.conflicts.join(", ")}
                        </div>
                      )}
                    </div>
                  )}

                  {/* Live Operator Bar */}
                  <div className="swarm-operator-bar">
                    <div style={{ display: "flex", gap: 6, flex: 1, minWidth: 220 }}>
                      <input
                        type="text"
                        className="input-field"
                        style={{ flex: 1 }}
                        aria-label="Steer subagent instruction"
                        value={steerInput}
                        onChange={(e) => setSteerInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            e.preventDefault();
                            void handleSteer();
                          }
                        }}
                        placeholder="Send live steering guidance to this subagent..."
                      />
                      <button
                        type="button"
                        className="btn btn-primary"
                        disabled={operatorBusy !== null || !steerInput.trim()}
                        onClick={() => void handleSteer()}
                      >
                        <Send size={12} />
                        Steer
                      </button>
                    </div>

                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                      <select
                        className="input-field mono"
                        style={{ width: 190 }}
                        aria-label="Reassign model"
                        disabled={!swarmConfig.multi_provider_routing || operatorBusy !== null}
                        title={
                          swarmConfig.multi_provider_routing
                            ? "Pick a healthy provider/model to reassign this subagent"
                            : "Enable Multi-Provider Subagent Routing to reassign models"
                        }
                        value={reassignTarget}
                        onChange={(e) => setReassignTarget(e.target.value)}
                      >
                        <option value="">Reassign model...</option>
                        {healthyPoolChoices.map((e) => (
                          <option
                            key={`${e.provider}/${e.model}`}
                            value={`${e.provider}/${e.model}`}
                          >
                            {e.provider}/{e.model} ({e.cost_tier})
                          </option>
                        ))}
                      </select>
                      <button
                        type="button"
                        className="btn"
                        disabled={
                          !swarmConfig.multi_provider_routing ||
                          !reassignTarget ||
                          operatorBusy !== null
                        }
                        onClick={() => void handleReassign()}
                      >
                        {operatorBusy === "reassign" ? (
                          <Loader2 size={12} className="spin" />
                        ) : (
                          <RotateCw size={12} />
                        )}
                        Reassign
                      </button>

                      <button
                        type="button"
                        className="btn"
                        disabled={operatorBusy !== null}
                        onClick={() => void handleResume()}
                      >
                        <Play size={12} />
                        Resume
                      </button>

                      <button
                        type="button"
                        className="btn btn-emerald"
                        disabled={operatorBusy !== null || !activeRun.worktree_id}
                        onClick={() => void handleMerge()}
                      >
                        <GitMerge size={12} />
                        Merge Diff
                      </button>

                      <button
                        type="button"
                        className="btn btn-danger"
                        disabled={operatorBusy !== null}
                        onClick={() => void handleCancel()}
                      >
                        <Square size={11} />
                        Cancel
                      </button>
                    </div>
                  </div>
                </>
              )}
            </section>
          </div>
        </>
      )}

      {/* Sub-Tab 2: Routing & Pool */}
      {subTab === "routing" && (
        <>
          <section className="card-surface swarm-routing-card" aria-label="Routing policy">
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <span style={{ fontWeight: 600, fontSize: 13.5 }}>Routing Policy</span>
              <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                Off: every subagent inherits your active session model. On: the router picks
                models from allowed providers below and fails over automatically on errors.
              </span>
            </div>

            <div className="swarm-routing-controls-row">
              <label
                htmlFor="swarm-auto-failover"
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  fontSize: 12,
                  cursor: "pointer",
                }}
              >
                <input
                  id="swarm-auto-failover"
                  type="checkbox"
                  checked={swarmConfig.auto_failover}
                  onChange={(e) =>
                    void onUpdateSwarmConfig({ auto_failover: e.target.checked })
                  }
                />
                Auto-Failover
              </label>

              <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <span className="form-label" style={{ margin: 0 }}>
                  Max Cost
                </span>
                <div className="segmented-track" role="radiogroup" aria-label="Max cost tier">
                  {COST_TIERS.map((tier) => (
                    <button
                      key={tier.value}
                      type="button"
                      role="radio"
                      aria-checked={swarmConfig.max_cost_tier === tier.value}
                      className={`segmented-btn ${
                        swarmConfig.max_cost_tier === tier.value ? "active" : ""
                      }`}
                      style={{ padding: "2px 8px", fontSize: 11 }}
                      onClick={() =>
                        void onUpdateSwarmConfig({ max_cost_tier: tier.value })
                      }
                    >
                      {tier.label}
                    </button>
                  ))}
                </div>
              </div>

              <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <label htmlFor="swarm-max-parallel" className="form-label" style={{ margin: 0 }}>
                  Max Parallel
                </label>
                <div className="stepper-control">
                  <button
                    type="button"
                    aria-label="Decrease max parallel agents"
                    disabled={swarmConfig.max_parallel_agents <= 1}
                    onClick={() =>
                      void onUpdateSwarmConfig({
                        max_parallel_agents: Math.max(1, swarmConfig.max_parallel_agents - 1),
                      })
                    }
                  >
                    -
                  </button>
                  <span id="swarm-max-parallel" className="mono">
                    {swarmConfig.max_parallel_agents}
                  </span>
                  <button
                    type="button"
                    aria-label="Increase max parallel agents"
                    disabled={swarmConfig.max_parallel_agents >= 16}
                    onClick={() =>
                      void onUpdateSwarmConfig({
                        max_parallel_agents: Math.min(16, swarmConfig.max_parallel_agents + 1),
                      })
                    }
                  >
                    +
                  </button>
                </div>
              </div>

              <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <label htmlFor="swarm-max-depth" className="form-label" style={{ margin: 0 }}>
                  Max Depth
                </label>
                <div className="stepper-control">
                  <button
                    type="button"
                    aria-label="Decrease max depth"
                    disabled={swarmConfig.max_depth <= 1}
                    onClick={() =>
                      void onUpdateSwarmConfig({
                        max_depth: Math.max(1, swarmConfig.max_depth - 1),
                      })
                    }
                  >
                    -
                  </button>
                  <span id="swarm-max-depth" className="mono">
                    {swarmConfig.max_depth}
                  </span>
                  <button
                    type="button"
                    aria-label="Increase max depth"
                    disabled={swarmConfig.max_depth >= 4}
                    onClick={() =>
                      void onUpdateSwarmConfig({
                        max_depth: Math.min(4, swarmConfig.max_depth + 1),
                      })
                    }
                  >
                    +
                  </button>
                </div>
              </div>
            </div>

            <div className="form-field">
              <span className="form-label">
                Allowed Providers (empty = all healthy configured providers)
              </span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {providerHealth.map((ph) => {
                  const selected = swarmConfig.allowed_providers.includes(ph.provider);
                  return (
                    <button
                      key={ph.provider}
                      type="button"
                      aria-pressed={selected}
                      className={`swarm-chip mono ${selected ? "active" : ""}`}
                      onClick={() => toggleAllowedProvider(ph.provider)}
                    >
                      <span
                        className="status-dot"
                        style={{ backgroundColor: circuitDotColor(ph.circuit_state) }}
                      />
                      <span>{ph.provider}</span>
                      {ph.circuit_state === "open" && (
                        <span style={{ fontSize: 10, color: "var(--amber)" }}>
                          {ph.cooldown}s
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          </section>

          <section className="card-surface" aria-label="Model pool and circuit breakers">
            <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
              <span>Model Pool &amp; Circuit Breakers ({modelPool.length})</span>
            </div>
            {modelPool.length === 0 ? (
              <div className="empty-state">
                <span>No models configured in the routing pool yet.</span>
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>Allowed</th>
                    <th>Provider / Model</th>
                    <th>Cost Tier</th>
                    <th>Tags</th>
                    <th>Circuit Breaker</th>
                    <th>Action</th>
                  </tr>
                </thead>
                <tbody>
                  {modelPool.map((entry) => {
                    const rowKey = `${entry.provider}/${entry.model}`;
                    const isAllowed = swarmConfig.allowed_providers.includes(entry.provider);
                    const isResetting = resettingKey === rowKey;
                    const breakerLabel =
                      entry.circuit_state === "open"
                        ? `Cooldown ${entry.cooldown_remaining_sec}s`
                        : entry.circuit_state === "half_open"
                          ? "Half-Open"
                          : "Healthy";
                    const breakerCls =
                      entry.circuit_state === "open"
                        ? "breaker-badge open"
                        : entry.circuit_state === "half_open"
                          ? "breaker-badge half-open"
                          : "breaker-badge healthy";
                    return (
                      <tr key={rowKey}>
                        <td>
                          <input
                            type="checkbox"
                            aria-label={`Allow provider ${entry.provider}`}
                            checked={isAllowed}
                            onChange={() => toggleAllowedProvider(entry.provider)}
                          />
                        </td>
                        <td>
                          <div className="mono" style={{ fontWeight: 600, fontSize: 12 }}>
                            {entry.provider}/{entry.model}
                          </div>
                          {entry.last_error && (
                            <div style={{ fontSize: 11, color: "var(--crimson-text)", marginTop: 2 }}>
                              {entry.last_error}
                            </div>
                          )}
                        </td>
                        <td>
                          <span className="pill mono" style={{ fontSize: 10.5 }}>
                            {entry.cost_tier}
                          </span>
                        </td>
                        <td>
                          <div style={{ display: "flex", gap: 4, flexWrap: "wrap" }}>
                            {(entry.tags ?? []).map((t) => (
                              <span key={t} className="pill mono" style={{ fontSize: 10 }}>
                                {t}
                              </span>
                            ))}
                            {entry.supports_thinking && (
                              <span className="pill mono" style={{ fontSize: 10, color: "var(--accent-cyan)" }}>
                                thinking
                              </span>
                            )}
                          </div>
                        </td>
                        <td>
                          <span className={breakerCls}>{breakerLabel}</span>
                        </td>
                        <td>
                          <button
                            type="button"
                            className="btn"
                            disabled={entry.circuit_state === "closed" || isResetting}
                            onClick={() => void handleResetBreaker(entry.provider, entry.model)}
                          >
                            {isResetting ? (
                              <Loader2 size={12} className="spin" />
                            ) : (
                              <RotateCcw size={12} />
                            )}
                            Reset Cooldown
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </section>
        </>
      )}

      {/* Sub-Tab 3: Agent Profiles */}
      {subTab === "profiles" && (
        <AgentsConfigView
          profiles={agentProfiles}
          capabilities={capabilities}
          modelPool={modelPool}
          swarmConfig={swarmConfig}
          onUpsertProfile={onUpsertAgentProfile}
          onDeleteProfile={onDeleteAgentProfile}
        />
      )}

      {/* Sub-Tab 4: Worktrees & Diff */}
      {subTab === "worktrees" && (
        <section className="card-surface">
          <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
            <span>Isolated Git worktrees ({worktrees.length})</span>
          </div>
          {worktrees.length === 0 ? (
            <div className="empty-state">
              <span>No active temporary worktrees under .fero/state/worktrees/.</span>
            </div>
          ) : (
            <table className="data-table">
              <thead>
                <tr>
                  <th>Task</th>
                  <th>Branch</th>
                  <th>Path</th>
                  <th>Actions</th>
                </tr>
              </thead>
              <tbody>
                {worktrees.map((wt) => (
                  <tr key={wt.task_id}>
                    <td className="mono">{wt.task_id}</td>
                    <td className="mono">
                      <GitBranch
                        size={12}
                        style={{ marginRight: 6, verticalAlign: "middle" }}
                      />
                      {wt.branch}
                    </td>
                    <td className="mono" style={{ color: "var(--text-secondary)", fontSize: 12 }}>
                      {wt.path}
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn"
                          onClick={() => void inspectDiff(wt.task_id)}
                        >
                          Diff
                        </button>
                        <button
                          type="button"
                          className="btn btn-primary"
                          onClick={() => void onMergeWorktree(wt.task_id)}
                        >
                          <GitMerge size={12} />
                          Merge
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger"
                          onClick={() => void onCleanupWorktree(wt.task_id)}
                        >
                          <Trash2 size={12} />
                          Cleanup
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          {selectedTaskId && (
            <div style={{ marginTop: 14 }}>
              <div
                className="mono"
                style={{ fontSize: 12, color: "var(--text-muted)", marginBottom: 6 }}
              >
                Diff preview: {selectedTaskId}
              </div>
              <div className="diff-view">
                {(diffText || "(no diff output)").split("\n").map((line, idx) => (
                  <div
                    key={idx}
                    className={`diff-line ${
                      line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : ""
                    }`}
                  >
                    {line || " "}
                  </div>
                ))}
              </div>
            </div>
          )}
        </section>
      )}

      {/* Sub-Tab 5: Blackboard & Mailbox */}
      {subTab === "blackboard" && (
        <>
          <section className="card-surface" aria-label="Recent subagent mailbox messages">
            <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
              <span>Subagent Mailbox ({allMailboxMessages.length})</span>
            </div>
            {allMailboxMessages.length === 0 ? (
              <div className="empty-state">
                <span>No subagent mailbox messages recorded across runs yet.</span>
              </div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {allMailboxMessages.map((m) => (
                  <div key={m.id} className="swarm-subcard">
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                        marginBottom: 4,
                        fontSize: 11.5,
                      }}
                    >
                      <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                        {m.from_agent} -&gt; {m.to_agent}
                      </span>
                      <span style={{ fontWeight: 600 }}>{m.subject}</span>
                      <span className="mono" style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                        {m.created_at}
                      </span>
                    </div>
                    <div style={{ fontSize: 12, color: "var(--text-secondary)", whiteSpace: "pre-wrap" }}>
                      {m.body}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>

          <section className="card-surface" aria-label="Live blackboard feed">
            <div className="rail-section-header" style={{ padding: 0, marginBottom: 10 }}>
              <span>Live Blackboard Feed ({blackboardFeed.length})</span>
            </div>
            {blackboardFeed.length === 0 ? (
              <div className="empty-state">
                <span>No blackboard updates in this session yet.</span>
              </div>
            ) : (
              <div className="rail-list">
                {blackboardFeed.map((item, idx) => (
                  <div
                    key={`${item.key}-${idx}`}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      padding: "6px 8px",
                      borderBottom: "1px solid var(--border-hairline)",
                      fontSize: 12.5,
                    }}
                  >
                    <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                      {item.key}
                    </span>
                    <span className="mono" style={{ color: "var(--text-muted)" }}>
                      {item.agent_id}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}
