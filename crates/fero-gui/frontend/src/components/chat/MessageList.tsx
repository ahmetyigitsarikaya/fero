//! Scrollable primary conversation stream: empty state, messages, live subagents strip, and auto-scroll anchor.

import type { Dispatch, RefObject, SetStateAction } from "react";
import {
  ArrowRight,
  GitBranch,
} from "lucide-react";
import type { InputRequest, SnapshotItem } from "../../lib/protocol";
import type { StreamEntry, SubagentLiveBuffer } from "../../store/useFeroStore";
import { MessageItem } from "./MessageItem";

export interface MessageListProps {
  streamRef: RefObject<HTMLDivElement>;
  endRef: RefObject<HTMLDivElement>;
  onScroll: () => void;
  rightDrawerOpen: boolean;
  stream: StreamEntry[];
  pendingInputs: InputRequest[];
  connected: boolean;
  projectName: string | null;
  onSelectSuggestion: (prompt: string) => void;
  expandedThinking: Record<string, boolean>;
  setExpandedThinking: Dispatch<SetStateAction<Record<string, boolean>>>;
  expandedTools: Record<string, boolean>;
  setExpandedTools: Dispatch<SetStateAction<Record<string, boolean>>>;
  diffDisplayMode: Record<string, "unified" | "split">;
  setDiffDisplayMode: Dispatch<SetStateAction<Record<string, "unified" | "split">>>;
  copiedMsgId: string | null;
  onCopyAssistant: (id: string, text: string) => void;
  snapshots: SnapshotItem[];
  resolveTaskIdForShellEntry: (cmdStr: string, outObj: Record<string, unknown>) => string | undefined;
  onOpenTerminalTask: (taskId?: string) => void;
  onOpenFileInCode: (path: string) => void;
  onOpenReviewDrawer: () => void;
  liveSubagents: SubagentLiveBuffer[];
  activeSubagentCount: number;
  onInspectSubagent: (agentId: string) => void;
  onOpenSwarm: () => void;
}

export function MessageList({
  streamRef,
  endRef,
  onScroll,
  rightDrawerOpen,
  stream,
  pendingInputs,
  connected,
  projectName,
  onSelectSuggestion,
  expandedThinking,
  setExpandedThinking,
  expandedTools,
  setExpandedTools,
  diffDisplayMode,
  setDiffDisplayMode,
  copiedMsgId,
  onCopyAssistant,
  snapshots,
  resolveTaskIdForShellEntry,
  onOpenTerminalTask,
  onOpenFileInCode,
  onOpenReviewDrawer,
  liveSubagents,
  activeSubagentCount,
  onInspectSubagent,
  onOpenSwarm,
}: MessageListProps) {
  const handleScroll = onScroll;
  void onSelectSuggestion;
  return (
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

          {stream.map((entry) => (
            <MessageItem
              key={entry.id}
              entry={entry}
              expandedThinking={expandedThinking}
              setExpandedThinking={setExpandedThinking}
              expandedTools={expandedTools}
              setExpandedTools={setExpandedTools}
              diffDisplayMode={diffDisplayMode}
              setDiffDisplayMode={setDiffDisplayMode}
              copiedMsgId={copiedMsgId}
              onCopyAssistant={onCopyAssistant}
              snapshots={snapshots}
              resolveTaskIdForShellEntry={resolveTaskIdForShellEntry}
              onOpenTerminalTask={onOpenTerminalTask}
              onOpenFileInCode={onOpenFileInCode}
              onOpenReviewDrawer={onOpenReviewDrawer}
            />
          ))}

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
  );
}
