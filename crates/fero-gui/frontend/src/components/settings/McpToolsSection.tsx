//! Capabilities, Skills, MCP & Brain Memory settings section.

import type { Dispatch, SetStateAction } from "react";
import { RefreshCw } from "lucide-react";
import type { BrainMemoryStatus, McpServerStatus } from "../../lib/protocol";

export interface McpToolsSectionProps {
  capCounts: {
    total: number;
    skills: number;
    python_tools: number;
    mcp_tools: number;
    slash_commands: number;
    automations: number;
  };
  effectiveBrain?: BrainMemoryStatus | null;
  mcpServers: McpServerStatus[];
  connected: boolean;
  busyAction: string | null;
  setBusyAction: Dispatch<SetStateAction<string | null>>;
  setStatusMsg: Dispatch<SetStateAction<{ kind: "ok" | "err"; text: string } | null>>;
  onReindexCapabilities: () => Promise<void>;
  onRefreshMcp: () => Promise<void>;
  onOpenCapabilities: () => void;
}

export function McpToolsSection({
  capCounts,
  effectiveBrain,
  mcpServers,
  connected,
  busyAction,
  setBusyAction,
  setStatusMsg,
  onReindexCapabilities,
  onRefreshMcp,
  onOpenCapabilities,
}: McpToolsSectionProps) {
  return (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Capabilities, Skills &amp; MCP</h3>
                  <p className="settings-card-desc">
                    Indexed definitions discovered across .fero/ and .agent/ directories.
                  </p>
                </div>
                <button
                  type="button"
                  className="btn"
                  onClick={onOpenCapabilities}
                >
                  Open Capabilities Browser
                </button>
              </div>

              <div className="form-grid-3">
                <div className="swarm-subcard">
                  <div className="diag-label">Total Capabilities</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.total}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Skills</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.skills}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Python Tools</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.python_tools}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">MCP Tools</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.mcp_tools}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Slash Commands</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {capCounts.slash_commands}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">MCP Servers Connected</div>
                  <div className="mono" style={{ fontSize: 18, fontWeight: 600, marginTop: 2 }}>
                    {mcpServers.filter((s) => s.connected).length} / {mcpServers.length}
                  </div>
                </div>
                <div className="swarm-subcard">
                  <div className="diag-label">Brain Memory</div>
                  <div
                    className="mono"
                    style={{
                      fontSize: 16,
                      fontWeight: 600,
                      marginTop: 4,
                      color: effectiveBrain?.connected ? "var(--emerald)" : "var(--text-muted)",
                    }}
                  >
                    {effectiveBrain?.connected
                      ? `Active (${effectiveBrain.server_id || "mcp"})`
                      : "Offline"}
                  </div>
                </div>
              </div>

              <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={!connected || busyAction === "reindex"}
                  onClick={async () => {
                    setBusyAction("reindex");
                    try {
                      await onReindexCapabilities();
                      setStatusMsg({ kind: "ok", text: "Reindexed all workspace capabilities." });
                    } finally {
                      setBusyAction(null);
                    }
                  }}
                >
                  <RefreshCw
                    size={13}
                    className={busyAction === "reindex" ? "spin" : undefined}
                  />
                  Reindex All Capabilities
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={!connected || busyAction === "mcp"}
                  onClick={async () => {
                    setBusyAction("mcp");
                    try {
                      await onRefreshMcp();
                      setStatusMsg({ kind: "ok", text: "Refreshed MCP server connections." });
                    } finally {
                      setBusyAction(null);
                    }
                  }}
                >
                  <RefreshCw
                    size={13}
                    className={busyAction === "mcp" ? "spin" : undefined}
                  />
                  Refresh MCP Servers
                </button>
              </div>
            </section>
  );
}
