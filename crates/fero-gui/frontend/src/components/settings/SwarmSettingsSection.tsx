//! Swarm & Multi-Agent configuration section.

import type { SwarmConfig } from "../../lib/protocol";
import { COST_TIERS, type FullConfigWithVoice } from "./types";

export interface SwarmSettingsSectionProps {
  draft: FullConfigWithVoice;
  availableProviders: string[];
  updateSwarmDraft: (patch: Partial<SwarmConfig>) => void;
  toggleAllowedProvider: (provider: string) => void;
  onOpenSwarmTab?: (tab: import("../SwarmWorktreeView").SwarmSubTab) => void;
}

export function SwarmSettingsSection({
  draft,
  availableProviders,
  updateSwarmDraft,
  toggleAllowedProvider,
  onOpenSwarmTab,
}: SwarmSettingsSectionProps) {
  void COST_TIERS;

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
                  <h3 className="settings-card-title">Swarm &amp; Multi-Agent</h3>
                  <p className="settings-card-desc">
                    Configure parallel subagent budgets, timeouts, routing, and automatic failover.
                  </p>
                </div>
                <div style={{ display: "flex", gap: 6 }}>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => onOpenSwarmTab?.("profiles")}
                  >
                    Agent Profiles
                  </button>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => onOpenSwarmTab?.("routing")}
                  >
                    Circuit Breaker Pool
                  </button>
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-enabled" className="settings-row-label">
                    Swarm Enabled
                  </label>
                  <div className="settings-row-help">
                    Master switch allowing the orchestrator to spawn parallel specialist subagents.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-enabled">
                  <input
                    id="cfg-swarm-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.enabled}
                    onChange={(e) => updateSwarmDraft({ enabled: e.target.checked })}
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-multi" className="settings-row-label">
                    Multi-Provider Routing (Opt-In)
                  </label>
                  <div className="settings-row-help">
                    Off by default. When enabled, subagents can be routed to different providers from the allowed list.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-multi">
                  <input
                    id="cfg-swarm-multi"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.multi_provider_routing}
                    onChange={(e) =>
                      updateSwarmDraft({ multi_provider_routing: e.target.checked })
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="form-field">
                <span className="form-label">
                  Allowed Providers (empty = all healthy configured providers)
                </span>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                  {availableProviders.length === 0 ? (
                    <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
                      No providers discovered in model pool yet.
                    </span>
                  ) : (
                    availableProviders.map((prov) => {
                      const checked = draft.swarm.allowed_providers.includes(prov);
                      return (
                        <label
                          key={prov}
                          className={`swarm-chip mono ${checked ? "active" : ""}`}
                          style={{ cursor: "pointer" }}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => toggleAllowedProvider(prov)}
                          />
                          {prov}
                        </label>
                      );
                    })
                  )}
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-failover" className="settings-row-label">
                    Auto-Failover
                  </label>
                  <div className="settings-row-help">
                    Automatically move a subagent to a healthy fallback model on rate-limit or server errors.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-failover">
                  <input
                    id="cfg-swarm-failover"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.auto_failover}
                    onChange={(e) => updateSwarmDraft({ auto_failover: e.target.checked })}
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="settings-row">
                <div>
                  <div className="settings-row-label">Max Cost Tier</div>
                  <div className="settings-row-help">
                    Upper cost bound for automatic multi-model selection.
                  </div>
                </div>
                <div className="segmented-track" role="radiogroup" aria-label="Swarm max cost tier">
                  {COST_TIERS.map((tier) => (
                    <button
                      key={tier.value}
                      type="button"
                      role="radio"
                      aria-checked={draft.swarm.max_cost_tier === tier.value}
                      className={`segmented-btn ${
                        draft.swarm.max_cost_tier === tier.value ? "active" : ""
                      }`}
                      onClick={() => updateSwarmDraft({ max_cost_tier: tier.value })}
                    >
                      {tier.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="form-grid-3">
                <div className="form-field">
                  <label htmlFor="cfg-swarm-parallel" className="form-label">
                    Max Parallel Agents
                  </label>
                  <input
                    id="cfg-swarm-parallel"
                    type="number"
                    min={1}
                    max={16}
                    className="input-field mono"
                    value={draft.swarm.max_parallel_agents}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_parallel_agents: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-depth" className="form-label">
                    Max Depth
                  </label>
                  <input
                    id="cfg-swarm-depth"
                    type="number"
                    min={1}
                    max={4}
                    className="input-field mono"
                    value={draft.swarm.max_depth}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_depth: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-budget" className="form-label">
                    Max Swarm Tokens
                  </label>
                  <input
                    id="cfg-swarm-budget"
                    type="number"
                    min={10_000}
                    step={10_000}
                    className="input-field mono"
                    value={draft.swarm.max_swarm_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) updateSwarmDraft({ max_swarm_tokens: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-turns" className="form-label">
                    Default Subagent Max Turns
                  </label>
                  <input
                    id="cfg-swarm-turns"
                    type="number"
                    min={1}
                    max={100}
                    className="input-field mono"
                    value={draft.swarm.default_subagent_max_turns}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ default_subagent_max_turns: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-sub-tokens" className="form-label">
                    Default Subagent Max Tokens
                  </label>
                  <input
                    id="cfg-swarm-sub-tokens"
                    type="number"
                    min={4000}
                    step={4000}
                    className="input-field mono"
                    value={draft.swarm.default_subagent_max_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ default_subagent_max_tokens: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-turn-timeout" className="form-label">
                    Subagent Turn Timeout (sec)
                  </label>
                  <input
                    id="cfg-swarm-turn-timeout"
                    type="number"
                    min={15}
                    max={1800}
                    className="input-field mono"
                    value={draft.swarm.subagent_turn_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ subagent_turn_timeout_sec: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-total-timeout" className="form-label">
                    Subagent Total Timeout (sec)
                  </label>
                  <input
                    id="cfg-swarm-total-timeout"
                    type="number"
                    min={60}
                    max={7200}
                    className="input-field mono"
                    value={draft.swarm.subagent_total_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ subagent_total_timeout_sec: val });
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-swarm-loop-repeats" className="form-label">
                    Max Tool Loop Repeats
                  </label>
                  <input
                    id="cfg-swarm-loop-repeats"
                    type="number"
                    min={1}
                    max={10}
                    className="input-field mono"
                    value={draft.swarm.max_tool_loop_repeats}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val))
                        updateSwarmDraft({ max_tool_loop_repeats: val });
                    }}
                  />
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-swarm-automerge" className="settings-row-label">
                    Auto-Merge Verified Worktrees
                  </label>
                  <div className="settings-row-help">
                    Automatically merge isolated subagent branches when verification checks pass.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-swarm-automerge">
                  <input
                    id="cfg-swarm-automerge"
                    type="checkbox"
                    role="switch"
                    checked={draft.swarm.auto_merge_verified}
                    onChange={(e) =>
                      updateSwarmDraft({ auto_merge_verified: e.target.checked })
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>
            </section>
  );
}
