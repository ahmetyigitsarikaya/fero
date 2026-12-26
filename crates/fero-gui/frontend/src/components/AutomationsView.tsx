import { Play, RefreshCw } from "lucide-react";
import type { AutomationStatusEntry } from "../lib/protocol";

interface AutomationsViewProps {
  automations: AutomationStatusEntry[];
  onRefresh: () => void;
  onToggle: (name: string, enabled: boolean) => Promise<void>;
  onTrigger: (name: string) => Promise<void>;
}

export function AutomationsView({
  automations,
  onRefresh,
  onToggle,
  onTrigger,
}: AutomationsViewProps) {
  return (
    <div className="panel-detail">
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <div>
          <h2 style={{ margin: 0, fontSize: 16, fontWeight: 600 }}>Zero-Token Automations</h2>
          <span style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
            Deterministic file-change and cron watchers with cooldown and daily token circuit breakers.
          </span>
        </div>
        <button type="button" className="btn" onClick={onRefresh}>
          <RefreshCw size={13} strokeWidth={1.6} />
          Refresh
        </button>
      </div>

      <section className="card-surface">
        {automations.length === 0 ? (
          <div className="empty-state">
            <span>No automation rules found in .fero/automations/ or .agent/automations/.</span>
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>Rule</th>
                <th>Trigger</th>
                <th>State</th>
                <th>Runs / 0-Tok Skips</th>
                <th>Daily Token Budget</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {automations.map((rule) => {
                const ratio =
                  rule.daily_token_budget > 0
                    ? Math.min(1, rule.daily_tokens_used / rule.daily_token_budget)
                    : 0;
                return (
                  <tr key={rule.name}>
                    <td>
                      <div className="mono" style={{ fontWeight: 600 }}>
                        {rule.name}
                      </div>
                      <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                        profile: {rule.profile}
                      </div>
                    </td>
                    <td className="mono" style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                      {rule.trigger_summary}
                    </td>
                    <td>
                      {rule.paused_reason ? (
                        <span className="tool-badge err">{rule.paused_reason}</span>
                      ) : rule.enabled ? (
                        <span className="tool-badge ok">enabled</span>
                      ) : (
                        <span className="pill mono">disabled</span>
                      )}
                    </td>
                    <td className="mono">
                      {rule.total_runs} / {rule.total_condition_skips}
                    </td>
                    <td>
                      <div className="mono" style={{ fontSize: 11.5, marginBottom: 4 }}>
                        {rule.daily_tokens_used} / {rule.daily_token_budget}
                      </div>
                      <div className="token-bar" style={{ width: 110 }}>
                        <div
                          className="token-bar-fill"
                          style={{ transform: `scaleX(${ratio.toFixed(3)})` }}
                        />
                      </div>
                    </td>
                    <td>
                      <div style={{ display: "flex", gap: 6 }}>
                        <button
                          type="button"
                          className="btn"
                          onClick={() => void onToggle(rule.name, !rule.enabled)}
                        >
                          {rule.enabled ? "Disable" : "Enable"}
                        </button>
                        <button
                          type="button"
                          className="btn btn-primary"
                          onClick={() => void onTrigger(rule.name)}
                        >
                          <Play size={12} />
                          Trigger
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </section>
    </div>
  );
}
