//! Automations & Budgets and Logs & Diagnostics (Doctor) settings sections.

import type { Dispatch, SetStateAction } from "react";
import { Activity, Check, Copy, FolderOpen, Loader2 } from "lucide-react";
import type { DoctorReport, LogLevel } from "../../lib/protocol";
import { LOG_LEVELS, type FullConfigWithVoice } from "./types";

export interface AutomationsSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
  onOpenAutomations: () => void;
}

export function AutomationsSection({
  draft,
  setDraft,
  onOpenAutomations,
}: AutomationsSectionProps) {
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
                  <h3 className="settings-card-title">Automations &amp; Budgets</h3>
                  <p className="settings-card-desc">
                    Global trigger controls and default daily token limits for scheduled automations.
                  </p>
                </div>
                <button type="button" className="btn" onClick={onOpenAutomations}>
                  Open Automations View
                </button>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-auto-enabled" className="settings-row-label">
                    Automations Master Toggle
                  </label>
                  <div className="settings-row-help">
                    Pause or resume all scheduled and event-driven workspace automations.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-auto-enabled">
                  <input
                    id="cfg-auto-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.automations.enabled}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        automations: { ...prev.automations, enabled: e.target.checked },
                      }))
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>

              <div className="form-grid-2">
                <div className="form-field">
                  <label htmlFor="cfg-auto-cooldown" className="form-label">
                    Default Cooldown (sec)
                  </label>
                  <input
                    id="cfg-auto-cooldown"
                    type="number"
                    min={0}
                    className="input-field mono"
                    value={draft.automations.default_cooldown_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          automations: {
                            ...prev.automations,
                            default_cooldown_sec: val,
                          },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-auto-budget" className="form-label">
                    Default Daily Token Budget
                  </label>
                  <input
                    id="cfg-auto-budget"
                    type="number"
                    min={1000}
                    step={10_000}
                    className="input-field mono"
                    value={draft.automations.default_daily_token_budget}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          automations: {
                            ...prev.automations,
                            default_daily_token_budget: val,
                          },
                        }));
                      }
                    }}
                  />
                </div>
              </div>
            </section>
  );
}

export interface DiagnosticsSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
  connected: boolean;
  busyAction: string | null;
  doctorReport: DoctorReport | null;
  copiedBundle: boolean;
  onRunDoctor: () => Promise<void>;
  onCopyBundle: () => Promise<void>;
  onOpenLogsFolder: (dir: string) => void;
}

export function DiagnosticsSection({
  draft,
  setDraft,
  connected,
  busyAction,
  doctorReport,
  copiedBundle,
  onRunDoctor,
  onCopyBundle,
  onOpenLogsFolder,
}: DiagnosticsSectionProps) {
  const handleRunDoctor = onRunDoctor;
  const handleCopyBundle = onCopyBundle;
  return (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Telemetry &amp; Log Retention</h3>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-log-level" className="form-label">
                      Log Level
                    </label>
                    <select
                      id="cfg-log-level"
                      className="input-field mono"
                      value={draft.telemetry.log_level}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          telemetry: {
                            ...prev.telemetry,
                            log_level: e.target.value as LogLevel,
                          },
                        }))
                      }
                    >
                      {LOG_LEVELS.map((lvl) => (
                        <option key={lvl} value={lvl}>
                          {lvl}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-log-mb" className="form-label">
                      Max Log File Size (MB)
                    </label>
                    <input
                      id="cfg-log-mb"
                      type="number"
                      min={1}
                      max={500}
                      className="input-field mono"
                      value={draft.telemetry.max_log_file_mb}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            telemetry: { ...prev.telemetry, max_log_file_mb: val },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-log-days" className="form-label">
                      Retain Days
                    </label>
                    <input
                      id="cfg-log-days"
                      type="number"
                      min={1}
                      max={365}
                      className="input-field mono"
                      value={draft.telemetry.retain_days}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            telemetry: { ...prev.telemetry, retain_days: val },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>

                <div className="form-field">
                  <span className="form-label">Log Directory</span>
                  <div className="settings-path-val mono">
                    {draft.telemetry.log_dir || doctorReport?.logs.log_dir || "—"}
                  </div>
                </div>

                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!connected || busyAction === "doctor"}
                    onClick={() => void handleRunDoctor()}
                  >
                    {busyAction === "doctor" ? (
                      <Loader2 size={13} className="spin" />
                    ) : (
                      <Activity size={13} />
                    )}
                    {busyAction === "doctor" ? "Running Doctor..." : "Run Doctor Check"}
                  </button>

                  <button
                    type="button"
                    className="btn"
                    disabled={!(draft.telemetry.log_dir || doctorReport?.logs.log_dir)}
                    onClick={() =>
                      onOpenLogsFolder(
                        draft.telemetry.log_dir || doctorReport?.logs.log_dir || "",
                      )
                    }
                  >
                    <FolderOpen size={13} />
                    Open Logs Folder
                  </button>

                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleCopyBundle()}
                  >
                    {copiedBundle ? <Check size={13} /> : <Copy size={13} />}
                    {copiedBundle ? "Copied Bundle" : "Copy Diagnostic Bundle"}
                  </button>
                </div>
              </section>

              {doctorReport && (
                <section className="card-surface settings-card" aria-label="Doctor diagnostics report">
                  <h3 className="settings-card-title">System Doctor Matrix</h3>

                  <div className="form-grid-3">
                    <div className="swarm-subcard">
                      <div className="diag-label">Platform</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.os}/{doctorReport.arch} · v{doctorReport.version}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">uv Runtime</div>
                      <div
                        className="mono"
                        style={{
                          fontSize: 12,
                          marginTop: 3,
                          color: doctorReport.uv_available ? "var(--emerald)" : "var(--amber)",
                        }}
                      >
                        {doctorReport.uv_available
                          ? doctorReport.uv_version || "Available"
                          : "Missing"}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Git</div>
                      <div
                        className="mono"
                        style={{
                          fontSize: 12,
                          marginTop: 3,
                          color: doctorReport.git_available ? "var(--emerald)" : "var(--crimson-text)",
                        }}
                      >
                        {doctorReport.git_available
                          ? doctorReport.git_version || "Available"
                          : "Missing"}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Daemon</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.daemon.status} · PID {doctorReport.daemon.pid} ·{" "}
                        {doctorReport.daemon.uptime_secs}s
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Swarm Pool</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.swarm.healthy_models}/{doctorReport.swarm.pool_size} healthy ·
                        max {doctorReport.swarm.max_parallel_agents}
                      </div>
                    </div>
                    <div className="swarm-subcard">
                      <div className="diag-label">Logs</div>
                      <div className="mono" style={{ fontSize: 12, marginTop: 3 }}>
                        {doctorReport.logs.file_count} files
                      </div>
                    </div>
                  </div>

                  {doctorReport.providers.length > 0 && (
                    <table className="data-table">
                      <thead>
                        <tr>
                          <th>Provider</th>
                          <th>Model</th>
                          <th>Status</th>
                          <th>Latency</th>
                          <th>Models</th>
                        </tr>
                      </thead>
                      <tbody>
                        {doctorReport.providers.map((p) => (
                          <tr key={p.provider}>
                            <td className="mono">
                              {p.provider}
                              {p.active && (
                                <span
                                  className="pill mono"
                                  style={{
                                    marginLeft: 6,
                                    fontSize: 10,
                                    color: "var(--accent-cyan)",
                                  }}
                                >
                                  active
                                </span>
                              )}
                            </td>
                            <td className="mono" style={{ color: "var(--text-secondary)" }}>
                              {p.model}
                            </td>
                            <td>
                              <span
                                className={`breaker-badge ${p.ok ? "healthy" : "open"}`}
                                title={p.error ?? undefined}
                              >
                                {p.ok ? "Reachable" : p.error || "Error"}
                              </span>
                            </td>
                            <td className="mono">{p.latency_ms}ms</td>
                            <td className="mono">{p.discovered_models}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                </section>
              )}
            </>
  );
}
