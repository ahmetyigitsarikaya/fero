//! Persistent Swarm Mission Control header: master/multi-provider switches, pool chips, and sub-tab bar.

import type { Dispatch, SetStateAction } from "react";
import { RefreshCw, ShieldCheck } from "lucide-react";
import type { AgentProfile, ModelPoolEntry, SwarmConfig, WorktreeInfo } from "../../lib/protocol";
import type { SwarmSubTab } from "./swarmTypes";

export interface SwarmControlHeaderProps {
  swarmConfig: SwarmConfig;
  poolHealthStats: { healthy: number; cooldown: number; halfOpen: number; total: number };
  subTab: SwarmSubTab;
  setSubTab: Dispatch<SetStateAction<SwarmSubTab>>;
  unifiedRunsCount: number;
  modelPool: ModelPoolEntry[];
  agentProfiles: AgentProfile[];
  worktrees: WorktreeInfo[];
  mailboxAndFeedCount: number;
  onRefresh: () => void;
  onUpdateSwarmConfig: (patch: Partial<SwarmConfig>) => Promise<void>;
}

export function SwarmControlHeader({
  swarmConfig,
  poolHealthStats,
  subTab,
  setSubTab,
  unifiedRunsCount,
  modelPool,
  agentProfiles,
  worktrees,
  mailboxAndFeedCount,
  onRefresh,
  onUpdateSwarmConfig,
}: SwarmControlHeaderProps) {
  return (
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
      <div
        className="segmented-track"
        role="tablist"
        aria-label="Swarm views"
        style={{ width: "fit-content", maxWidth: "100%", flexWrap: "wrap" }}
      >
        <button
          type="button"
          role="tab"
          aria-selected={subTab === "runs"}
          className={`segmented-btn ${subTab === "runs" ? "active" : ""}`}
          onClick={() => setSubTab("runs")}
        >
          Runs &amp; Inspector ({unifiedRunsCount})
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
          Blackboard &amp; Mailbox ({mailboxAndFeedCount})
        </button>
      </div>
    </section>
  );
}
