//! Right pane inspecting selected subagent stream, tools, worktree diff, mailbox, failovers, and operator bar.

import type { Dispatch, SetStateAction } from "react";
import { AlertTriangle, ArrowRight } from "lucide-react";
import type {
  FailoverRecord,
  ModelPoolEntry,
  SubagentInspectResult,
  SubagentMailboxMessage,
  SwarmConfig,
} from "../../lib/protocol";
import type { SubagentLiveBuffer } from "../../store/useFeroStore";
import { SwarmOperatorBar } from "./SwarmOperatorBar";
import {
  statusDotClass,
  WorkerTimingSummary,
  type InspectorTab,
  type UnifiedSubagentRun,
} from "./swarmTypes";

export interface SwarmInspectorProps {
  swarmConfig: SwarmConfig;
  activeRun: UnifiedSubagentRun | null;
  activeLive: SubagentLiveBuffer | null;
  activeInspect: SubagentInspectResult | null;
  inspectorTab: InspectorTab;
  setInspectorTab: Dispatch<SetStateAction<InspectorTab>>;
  activeMailbox: SubagentMailboxMessage[];
  activeFailovers: FailoverRecord[];
  worktreeDiffText: string;
  healthyPoolChoices: ModelPoolEntry[];
  steerInput: string;
  setSteerInput: Dispatch<SetStateAction<string>>;
  reassignTarget: string;
  setReassignTarget: Dispatch<SetStateAction<string>>;
  operatorBusy: string | null;
  operatorFeedback: {
    kind: "ok" | "err" | "warn";
    text: string;
    conflicts?: string[];
  } | null;
  onSteer: () => Promise<void>;
  onReassign: () => Promise<void>;
  onResume: () => Promise<void>;
  onMerge: (strategy: "merge" | "squash") => Promise<void>;
  onCancel: () => Promise<void>;
}

export function SwarmInspector({
  swarmConfig,
  activeRun,
  activeLive,
  activeInspect,
  inspectorTab,
  setInspectorTab,
  activeMailbox,
  activeFailovers,
  worktreeDiffText,
  healthyPoolChoices,
  steerInput,
  setSteerInput,
  reassignTarget,
  setReassignTarget,
  operatorBusy,
  operatorFeedback,
  onSteer,
  onReassign,
  onResume,
  onMerge,
  onCancel,
}: SwarmInspectorProps) {
  const handleSteer = onSteer;
  const handleReassign = onReassign;
  const handleResume = onResume;
  const handleMerge = onMerge;
  const handleCancel = onCancel;
  return (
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

                  <SwarmOperatorBar
                    swarmConfig={swarmConfig}
                    activeRun={activeRun}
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
                </>
              )}
            </section>
  );
}
