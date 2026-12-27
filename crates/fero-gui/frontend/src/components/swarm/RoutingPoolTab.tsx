//! Routing policy controls and live Model Pool circuit breaker / cooldown table.

import { Loader2, RotateCcw } from "lucide-react";
import type { ModelPoolEntry, SwarmConfig } from "../../lib/protocol";
import { circuitDotColor, COST_TIERS } from "./swarmTypes";

export interface RoutingPoolTabProps {
  swarmConfig: SwarmConfig;
  modelPool: ModelPoolEntry[];
  providerHealth: {
    provider: string;
    circuit_state: ModelPoolEntry["circuit_state"];
    cooldown: number;
    modelCount: number;
    lastError?: string | null;
  }[];
  resettingKey: string | null;
  onUpdateSwarmConfig: (patch: Partial<SwarmConfig>) => Promise<void>;
  onToggleAllowedProvider: (provider: string) => void;
  onResetBreaker: (provider: string, model?: string) => Promise<void>;
}

export function RoutingPoolTab({
  swarmConfig,
  modelPool,
  providerHealth,
  resettingKey,
  onUpdateSwarmConfig,
  onToggleAllowedProvider,
  onResetBreaker,
}: RoutingPoolTabProps) {
  const toggleAllowedProvider = onToggleAllowedProvider;
  const handleResetBreaker = onResetBreaker;
  return (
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
  );
}
