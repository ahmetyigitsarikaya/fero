//! Modular SwarmWorktreeView orchestrating control header, runs/inspector, routing pool, profiles, worktrees, and mailbox.

import { useEffect, useMemo, useState } from "react";
import type {
  FailoverRecord,
  ModelPoolEntry,
  ShellRetryTelemetry,
  SubAgentPhase,
  SubagentMailboxMessage,
} from "../../lib/protocol";
import { AgentsConfigView } from "../AgentsConfigView";
import { BlackboardMailboxTab } from "./BlackboardMailboxTab";
import { RoutingPoolTab } from "./RoutingPoolTab";
import { SpawnSubagentForm } from "./SpawnSubagentForm";
import { SubAgentCardList } from "./SubAgentCard";
import { SwarmControlHeader } from "./SwarmControlHeader";
import { SwarmInspector } from "./SwarmInspector";
import {
  parseJsonArray,
  type InspectorTab,
  type SwarmSubTab,
  type SwarmWorktreeViewProps,
} from "./swarmTypes";
import { WorktreeDiffViewer } from "./WorktreeDiffViewer";

export type { SwarmSubTab } from "./swarmTypes";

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
      <SwarmControlHeader
        swarmConfig={swarmConfig}
        poolHealthStats={poolHealthStats}
        subTab={subTab}
        setSubTab={setSubTab}
        unifiedRunsCount={unifiedRuns.length}
        modelPool={modelPool}
        agentProfiles={agentProfiles}
        worktrees={worktrees}
        mailboxAndFeedCount={allMailboxMessages.length + blackboardFeed.length}
        onRefresh={onRefresh}
        onUpdateSwarmConfig={onUpdateSwarmConfig}
      />

      {/* Sub-Tab 1: Runs & Inspector */}
      {subTab === "runs" && (
        <>
          {onSpawnSubagent && (
            <SpawnSubagentForm
              agentProfiles={agentProfiles}
              spawnName={spawnName}
              setSpawnName={setSpawnName}
              spawnRole={spawnRole}
              setSpawnRole={setSpawnRole}
              spawnPrompt={spawnPrompt}
              setSpawnPrompt={setSpawnPrompt}
              spawning={spawning}
              setSpawning={setSpawning}
              onSpawnSubagent={onSpawnSubagent}
            />
          )}


          <div className="swarm-split-grid">
            <SubAgentCardList
              unifiedRuns={unifiedRuns}
              activeAgentId={activeAgentId}
              onInspectSubagent={onInspectSubagent}
            />

            <SwarmInspector
              swarmConfig={swarmConfig}
              activeRun={activeRun}
              activeLive={activeLive}
              activeInspect={activeInspect}
              inspectorTab={inspectorTab}
              setInspectorTab={setInspectorTab}
              activeMailbox={activeMailbox}
              activeFailovers={activeFailovers}
              worktreeDiffText={worktreeDiffText}
              healthyPoolChoices={healthyPoolChoices}
              steerInput={steerInput}
              setSteerInput={setSteerInput}
              reassignTarget={reassignTarget}
              setReassignTarget={setReassignTarget}
              operatorBusy={operatorBusy}
              operatorFeedback={operatorFeedback}
              onSteer={handleSteer}
              onReassign={handleReassign}
              onResume={handleResume}
              onMerge={handleMerge}
              onCancel={handleCancel}
            />
          </div>
        </>
      )}

      {/* Sub-Tab 2: Routing & Pool */}
      {subTab === "routing" && (
        <RoutingPoolTab
          swarmConfig={swarmConfig}
          modelPool={modelPool}
          providerHealth={providerHealth}
          resettingKey={resettingKey}
          onUpdateSwarmConfig={onUpdateSwarmConfig}
          onToggleAllowedProvider={toggleAllowedProvider}
          onResetBreaker={handleResetBreaker}
        />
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
        <WorktreeDiffViewer
          worktrees={worktrees}
          selectedTaskId={selectedTaskId}
          diffText={diffText}
          onInspectDiff={inspectDiff}
          onMergeWorktree={onMergeWorktree}
          onCleanupWorktree={onCleanupWorktree}
        />
      )}

      {/* Sub-Tab 5: Blackboard & Mailbox */}
      {subTab === "blackboard" && (
        <BlackboardMailboxTab
          allMailboxMessages={allMailboxMessages}
          blackboardFeed={blackboardFeed}
        />
      )}
    </div>
  );
}
