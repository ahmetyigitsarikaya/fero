//! Active agent roster bar showing live UIA tool count and per-agent color pills with release buttons.

import { XCircle } from "lucide-react";
import type { AgentIdentity } from "../../lib/rpcClient";

export interface AgentRosterBarProps {
  toolCount: number;
  effectiveRoster: AgentIdentity[];
  onReleaseAgent: (agentId: string) => void;
}

export function AgentRosterBar({
  toolCount,
  effectiveRoster,
  onReleaseAgent,
}: AgentRosterBarProps) {
  return (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 5,
              paddingTop: 6,
              borderTop: "1px solid rgba(148, 163, 184, 0.14)",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                fontSize: 10.5,
                fontWeight: 600,
                color: "#94a3b8",
                textTransform: "uppercase",
                letterSpacing: "0.04em",
              }}
            >
              <span>Aktif Ajan Kadrosu</span>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <span
                  className="mono"
                  style={{
                    fontSize: 9.5,
                    padding: "1px 6px",
                    borderRadius: 9999,
                    backgroundColor:
                      toolCount > 0
                        ? "rgba(34, 211, 238, 0.14)"
                        : "rgba(239, 68, 68, 0.18)",
                    border:
                      toolCount > 0
                        ? "1px solid rgba(34, 211, 238, 0.35)"
                        : "1px solid rgba(239, 68, 68, 0.4)",
                    color: toolCount > 0 ? "#67e8f9" : "#fca5a5",
                    textTransform: "none",
                    letterSpacing: 0,
                  }}
                >
                  UIA · {toolCount} araç hazır
                </span>
                <span className="mono">{effectiveRoster.length}</span>
              </span>
            </div>
            {effectiveRoster.length === 0 ? (
              <div style={{ fontSize: 11, color: "rgba(148, 163, 184, 0.72)" }}>
                Henüz aktif ajan yok — aşağıdan görev verin.
              </div>
            ) : (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {effectiveRoster.map((agent) => (
                  <div
                    key={agent.agent_id}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      padding: "3px 8px",
                      borderRadius: 9999,
                      backgroundColor: "rgba(15, 23, 42, 0.85)",
                      border: `1px solid ${agent.color_hex}55`,
                      fontSize: 11,
                    }}
                  >
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: "50%",
                        backgroundColor: agent.color_hex,
                        boxShadow: `0 0 7px ${agent.color_hex}`,
                      }}
                    />
                    <span style={{ fontWeight: 600, color: "#f8fafc" }}>
                      {agent.display_name}
                    </span>
                    <span style={{ color: "#94a3b8", fontSize: 10 }}>
                      {agent.queued ? "Sırada" : agent.state}
                    </span>
                    <button
                      type="button"
                      title="Ajanı serbest bırak"
                      onClick={() =>
                        onReleaseAgent(agent.agent_id)
                      }
                      style={{
                        background: "none",
                        border: "none",
                        padding: 0,
                        color: "#94a3b8",
                        cursor: "pointer",
                        display: "inline-flex",
                      }}
                    >
                      <XCircle size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
  );
}
