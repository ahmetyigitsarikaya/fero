//! Left pane listing unified subagent runs with phase, failover, and timing badges.

import { ArrowRight } from "lucide-react";
import {
  statusDotClass,
  WorkerTimingSummary,
  type UnifiedSubagentRun,
} from "./swarmTypes";

export interface SubAgentCardListProps {
  unifiedRuns: UnifiedSubagentRun[];
  activeAgentId: string | null;
  onInspectSubagent: (agentId: string) => Promise<void>;
}

export function SubAgentCardList({
  unifiedRuns,
  activeAgentId,
  onInspectSubagent,
}: SubAgentCardListProps) {
  return (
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
  );
}
