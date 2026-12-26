import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDown,
  Check,
  CheckCircle2,
  Copy,
  Loader2,
  PanelRightClose,
  PanelRightOpen,
  RefreshCw,
  Square,
  Terminal,
  XCircle,
} from "lucide-react";
import type { TerminalOutputLine, TerminalTaskInfo } from "../lib/protocol";

interface TerminalTasksPanelProps {
  tasks: TerminalTaskInfo[];
  selectedTaskId: string | null;
  outputs: Record<string, TerminalOutputLine[]>;
  connected: boolean;
  onSelectTask: (taskId: string) => void;
  onStopTask: (taskId: string) => Promise<void>;
  onRefreshTasks: () => Promise<void>;
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  const totalSec = ms / 1000;
  if (totalSec < 60) return `${totalSec.toFixed(1)}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = Math.floor(totalSec % 60);
  return `${mins}m ${secs}s`;
}

function statusBadgeMeta(task: TerminalTaskInfo): {
  label: string;
  cls: "running" | "ok" | "err" | "warn";
} {
  switch (task.status) {
    case "running":
      return { label: "Running", cls: "running" };
    case "completed":
      return {
        label: task.exit_code !== null && task.exit_code !== undefined ? `Exit ${task.exit_code}` : "Exit 0",
        cls: task.exit_code && task.exit_code !== 0 ? "err" : "ok",
      };
    case "cancelled":
      return { label: "Cancelled", cls: "warn" };
    case "timed_out":
      return { label: "Timed Out", cls: "err" };
    case "failed":
    default:
      return {
        label:
          task.exit_code !== null && task.exit_code !== undefined
            ? `Exit ${task.exit_code}`
            : "Failed",
        cls: "err",
      };
  }
}

export function TerminalTasksPanel({
  tasks,
  selectedTaskId,
  outputs,
  connected,
  onSelectTask,
  onStopTask,
  onRefreshTasks,
}: TerminalTasksPanelProps) {
  const [railOpen, setRailOpen] = useState(true);
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);
  const [copiedOut, setCopiedOut] = useState(false);
  const [autoFollow, setAutoFollow] = useState(true);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const outputRef = useRef<HTMLDivElement | null>(null);

  const selectedTask = useMemo(() => {
    if (selectedTaskId) {
      const found = tasks.find((t) => t.task_id === selectedTaskId);
      if (found) return found;
    }
    return tasks[0] ?? null;
  }, [tasks, selectedTaskId]);

  const activeLines = selectedTask ? outputs[selectedTask.task_id] ?? [] : [];
  const hasRunningTask = tasks.some((t) => t.status === "running");

  useEffect(() => {
    if (!hasRunningTask) return;
    const timer = setInterval(() => setNowMs(Date.now()), 500);
    return () => clearInterval(timer);
  }, [hasRunningTask]);

  useEffect(() => {
    if (!autoFollow) return;
    const el = outputRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [activeLines.length, selectedTask?.task_id, autoFollow]);

  const computeElapsedMs = (task: TerminalTaskInfo): number => {
    if (task.status !== "running") return task.duration_ms;
    const started = Date.parse(task.started_at);
    if (Number.isNaN(started)) return task.duration_ms;
    return Math.max(task.duration_ms, nowMs - started);
  };

  const handleOutputScroll = () => {
    const el = outputRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    setAutoFollow(distance <= 36);
  };

  const handleCopyCommand = async () => {
    if (!selectedTask) return;
    try {
      await navigator.clipboard.writeText(selectedTask.command);
      setCopiedCmd(true);
      setTimeout(() => setCopiedCmd(false), 1500);
    } catch {
      // Ignore clipboard failures
    }
  };

  const handleCopyOutput = async () => {
    if (!selectedTask || activeLines.length === 0) return;
    try {
      await navigator.clipboard.writeText(activeLines.map((l) => l.text).join("\n"));
      setCopiedOut(true);
      setTimeout(() => setCopiedOut(false), 1500);
    } catch {
      // Ignore clipboard failures
    }
  };

  const handleStop = async (taskId: string) => {
    setStoppingId(taskId);
    try {
      await onStopTask(taskId);
    } finally {
      setStoppingId(null);
    }
  };

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshTasks();
    } finally {
      setRefreshing(false);
    }
  };

  return (
    <div className="terminal-workbench" aria-label="Managed terminal tasks">
      {/* Main Output Pane */}
      <div className="terminal-main-pane">
        <div className="terminal-pane-toolbar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <Terminal size={13} style={{ color: "var(--accent-cyan)", flexShrink: 0 }} />
            <span style={{ fontWeight: 600, fontSize: 12 }}>Background Task Output</span>
            {selectedTask && (
              <span className={`tool-badge ${statusBadgeMeta(selectedTask).cls}`}>
                {statusBadgeMeta(selectedTask).label}
              </span>
            )}
            {selectedTask && (
              <span className="mono" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                {formatDuration(computeElapsedMs(selectedTask))}
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {selectedTask && selectedTask.status === "running" && (
              <button
                type="button"
                className="btn btn-danger"
                style={{ padding: "3px 8px", fontSize: 11.5 }}
                disabled={!connected || stoppingId === selectedTask.task_id}
                onClick={() => void handleStop(selectedTask.task_id)}
              >
                {stoppingId === selectedTask.task_id ? (
                  <Loader2 size={11} className="spin" />
                ) : (
                  <Square size={10} fill="currentColor" />
                )}
                Stop
              </button>
            )}

            {selectedTask && activeLines.length > 0 && (
              <button
                type="button"
                className="icon-btn"
                title="Copy output"
                aria-label="Copy task output"
                onClick={() => void handleCopyOutput()}
              >
                {copiedOut ? <Check size={12} style={{ color: "var(--emerald)" }} /> : <Copy size={12} />}
              </button>
            )}

            <button
              type="button"
              className="icon-btn"
              title="Refresh terminal tasks"
              aria-label="Refresh terminal tasks"
              disabled={!connected || refreshing}
              onClick={() => void handleRefresh()}
            >
              <RefreshCw size={12} className={refreshing ? "spin" : undefined} />
            </button>

            <button
              type="button"
              className="icon-btn"
              title={railOpen ? "Hide Background Tasks list" : "Show Background Tasks list"}
              aria-label={railOpen ? "Hide Background Tasks list" : "Show Background Tasks list"}
              aria-pressed={railOpen}
              onClick={() => setRailOpen((v) => !v)}
            >
              {railOpen ? <PanelRightClose size={13} /> : <PanelRightOpen size={13} />}
            </button>
          </div>
        </div>

        {selectedTask ? (
          <>
            <div className="terminal-cmd-strip">
              <div style={{ minWidth: 0, flex: 1 }}>
                <div className="mono terminal-cmd-text" title={selectedTask.command}>
                  $ {selectedTask.command}
                </div>
                <div className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)", marginTop: 2 }}>
                  cwd: {selectedTask.cwd}
                  {selectedTask.pid ? ` · pid ${selectedTask.pid}` : ""}
                  {selectedTask.origin_agent_id ? ` · ${selectedTask.origin_agent_id}` : ""}
                </div>
              </div>
              <button
                type="button"
                className="btn"
                style={{ padding: "3px 8px", fontSize: 11 }}
                title="Copy command"
                onClick={() => void handleCopyCommand()}
              >
                {copiedCmd ? <Check size={11} style={{ color: "var(--emerald)" }} /> : <Copy size={11} />}
                {copiedCmd ? "Copied" : "Copy"}
              </button>
            </div>

            <div
              ref={outputRef}
              className="terminal-output-viewport"
              onScroll={handleOutputScroll}
              role="log"
              aria-live="polite"
            >
              {activeLines.length === 0 ? (
                <div className="terminal-empty-inline">
                  {selectedTask.status === "running"
                    ? "Waiting for command output..."
                    : "Command completed with no output."}
                </div>
              ) : (
                activeLines.map((line) => (
                  <div
                    key={line.line_number}
                    className={`terminal-line-row ${line.stream === "stderr" ? "stderr" : "stdout"}`}
                  >
                    <span className="terminal-line-num mono">{line.line_number}</span>
                    <span className="terminal-line-text mono">{line.text}</span>
                  </div>
                ))
              )}
            </div>

            {!autoFollow && activeLines.length > 0 && (
              <button
                type="button"
                className="terminal-follow-btn"
                onClick={() => {
                  setAutoFollow(true);
                  if (outputRef.current) {
                    outputRef.current.scrollTop = outputRef.current.scrollHeight;
                  }
                }}
              >
                <ArrowDown size={11} />
                Follow output
              </button>
            )}
          </>
        ) : (
          <div className="empty-state" style={{ margin: 16 }}>
            <Terminal size={20} style={{ color: "var(--text-muted)" }} />
            <strong style={{ color: "var(--text-primary)", fontSize: 13 }}>
              No terminal tasks yet
            </strong>
            <span style={{ fontSize: 12, maxWidth: 320, textAlign: "center" }}>
              Commands executed by the agent via run_shell will appear here with live output streaming and stop controls.
            </span>
          </div>
        )}
      </div>

      {/* Right Sub-Rail: Background Tasks */}
      {railOpen && (
        <aside className="terminal-task-rail" aria-label="Background tasks list">
          <div className="terminal-rail-header">
            <span>Background Tasks</span>
            <span className="mono" style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
              {tasks.length}
            </span>
          </div>

          <div className="terminal-rail-list">
            {tasks.length === 0 ? (
              <div style={{ padding: "14px 10px", fontSize: 11.5, color: "var(--text-muted)" }}>
                No commands recorded in this session.
              </div>
            ) : (
              tasks.map((task) => {
                const isSelected = selectedTask?.task_id === task.task_id;
                const isOk =
                  task.status === "completed" &&
                  (task.exit_code === null || task.exit_code === undefined || task.exit_code === 0);
                return (
                  <button
                    key={task.task_id}
                    type="button"
                    className={`terminal-task-item ${isSelected ? "active" : ""}`}
                    onClick={() => onSelectTask(task.task_id)}
                  >
                    <div className="terminal-task-item-top">
                      {task.status === "running" ? (
                        <Loader2
                          size={12}
                          className="spin"
                          style={{ color: "var(--accent-cyan)", flexShrink: 0 }}
                        />
                      ) : isOk ? (
                        <CheckCircle2
                          size={12}
                          style={{ color: "var(--emerald)", flexShrink: 0 }}
                        />
                      ) : (
                        <XCircle
                          size={12}
                          style={{ color: "var(--crimson)", flexShrink: 0 }}
                        />
                      )}
                      <span className="mono terminal-task-cmd" title={task.command}>
                        {task.command}
                      </span>
                    </div>
                    <div className="terminal-task-meta mono">
                      <span>{statusBadgeMeta(task).label}</span>
                      <span>{formatDuration(computeElapsedMs(task))}</span>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </aside>
      )}
    </div>
  );
}
