//! 46px top header bar: sidebar toggle, session title, subagent/plan/gate pills, and stopwatch.

import {
  AlertCircle,
  ArrowRight,
  CheckCircle2,
  Clock,
  Code2,
  GitBranch,
  GitCompare,
  ListChecks,
  Loader2,
  PanelLeftOpen,
  PanelRight,
} from "lucide-react";
import type { Dispatch, SetStateAction } from "react";
import type {
  AgentState,
  LoopExitReason,
  PlanDocument,
  SnapshotItem,
  SwarmConfig,
  TaskChecklistItem,
  TerminalTaskInfo,
  VerificationGateResult,
  WaveState,
} from "../../lib/protocol";
import type { CompletionNudgeNotice, LoopBreakerNotice, TaskTimerState } from "../../store/useFeroStore";
import { formatDuration, formatStopwatch } from "./chatUtils";

export interface ChatHeaderBarProps {
  leftSidebarCollapsed: boolean;
  onExpandLeftSidebar: () => void;
  sessionTitle: string;
  projectName: string | null;
  agentState: AgentState;
  isRunning: boolean;
  taskTimer: TaskTimerState | null;
  swarmConfig?: SwarmConfig;
  runningSubagentsCount: number;
  swarmWaves: WaveState[];
  runningTerminalTasks: TerminalTaskInfo[];
  activePlan: PlanDocument | null;
  planOpen: boolean;
  setPlanOpen: Dispatch<SetStateAction<boolean>>;
  verificationGate: VerificationGateResult | null;
  gateOpen: boolean;
  setGateOpen: Dispatch<SetStateAction<boolean>>;
  taskChecklist: TaskChecklistItem[];
  checklistCompleted: number;
  checklistOpen: boolean;
  setChecklistOpen: Dispatch<SetStateAction<boolean>>;
  loopBreakerNotice: LoopBreakerNotice | null;
  completionNudge: CompletionNudgeNotice | null;
  loopExitReason: LoopExitReason | null;
  displayedTaskMs: number;
  diffSummary: { fileCount: number; added: number; removed: number };
  snapshots: SnapshotItem[];
  rightDrawerOpen: boolean;
  onToggleRightDrawer: () => void;
  onOpenSwarm: () => void;
  onOpenTerminalTask: (taskId?: string) => void;
  onOpenReviewDrawer: () => void;
}

export function ChatHeaderBar({
  leftSidebarCollapsed,
  onExpandLeftSidebar,
  sessionTitle,
  projectName,
  agentState,
  isRunning,
  taskTimer,
  swarmConfig,
  runningSubagentsCount,
  swarmWaves,
  runningTerminalTasks,
  activePlan,
  planOpen,
  setPlanOpen,
  verificationGate,
  gateOpen,
  setGateOpen,
  taskChecklist,
  checklistCompleted,
  checklistOpen,
  setChecklistOpen,
  loopBreakerNotice,
  completionNudge,
  loopExitReason,
  displayedTaskMs,
  diffSummary,
  snapshots,
  rightDrawerOpen,
  onToggleRightDrawer,
  onOpenSwarm,
  onOpenTerminalTask,
  onOpenReviewDrawer,
}: ChatHeaderBarProps) {
  return (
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
              swarmConfig?.enabled && swarmConfig.multi_provider_routing ? "multi" : ""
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

  );
}
