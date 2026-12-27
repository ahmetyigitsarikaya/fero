//! Permissions, shell timeout, and allow_always rules section.

import type { Dispatch, SetStateAction } from "react";
import { Plus, Trash2 } from "lucide-react";
import type { DoctorReport, PermissionRule } from "../../lib/protocol";
import { PROFILES, RULE_ACTIONS, type FullConfigWithVoice } from "./types";

export interface PermissionsSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
  connected: boolean;
  busyAction: string | null;
  uvAvailable: boolean;
  doctorReport: DoctorReport | null;
  permissionRules: PermissionRule[];
  newRuleAction: string;
  setNewRuleAction: Dispatch<SetStateAction<string>>;
  newRuleTarget: string;
  setNewRuleTarget: Dispatch<SetStateAction<string>>;
  onAddRule: () => Promise<void>;
  onDeleteRule: (rule: PermissionRule) => Promise<void>;
}

export function PermissionsSection({
  draft,
  setDraft,
  connected,
  busyAction,
  uvAvailable,
  doctorReport,
  permissionRules,
  newRuleAction,
  setNewRuleAction,
  newRuleTarget,
  setNewRuleTarget,
  onAddRule,
  onDeleteRule,
}: PermissionsSectionProps) {
  const handleAddRule = onAddRule;
  const handleDeleteRule = onDeleteRule;
  return (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Permissions &amp; Shell Limits</h3>
                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Active Permission Profile</div>
                    <div className="settings-row-help">
                      SAFE requires approval for edits and commands. DEV auto-approves reads/edits. TURBO allows shell commands.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Active permission profile">
                    {PROFILES.map((p) => (
                      <button
                        key={p}
                        type="button"
                        role="radio"
                        aria-checked={draft.permissions.active_profile === p}
                        className={`profile-btn ${
                          draft.permissions.active_profile === p ? `active-${p}` : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            permissions: { ...prev.permissions, active_profile: p },
                          }))
                        }
                      >
                        {p.toUpperCase()}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="form-grid-2">
                  <div className="form-field">
                    <label htmlFor="cfg-shell-default-ms" className="form-label">
                      run_shell Default Timeout (ms)
                    </label>
                    <input
                      id="cfg-shell-default-ms"
                      type="number"
                      min={1000}
                      step={1000}
                      className="input-field mono"
                      value={draft.permissions.shell_default_timeout_ms}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            permissions: {
                              ...prev.permissions,
                              shell_default_timeout_ms: val,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                  <div className="form-field">
                    <label htmlFor="cfg-shell-max-ms" className="form-label">
                      run_shell Max Timeout (ms)
                    </label>
                    <input
                      id="cfg-shell-max-ms"
                      type="number"
                      min={5000}
                      step={5000}
                      className="input-field mono"
                      value={draft.permissions.shell_max_timeout_ms}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          setDraft((prev) => ({
                            ...prev,
                            permissions: {
                              ...prev.permissions,
                              shell_max_timeout_ms: val,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">
                  Persisted AllowAlways Rules ({permissionRules.length})
                </h3>
                <p className="settings-card-desc">
                  Pre-approved action and target patterns stored in workspace permissions.
                </p>

                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <select
                    aria-label="Rule action"
                    className="input-field mono"
                    style={{ width: 170 }}
                    value={newRuleAction}
                    onChange={(e) => setNewRuleAction(e.target.value)}
                  >
                    {RULE_ACTIONS.map((act) => (
                      <option key={act} value={act}>
                        {act}
                      </option>
                    ))}
                  </select>
                  <input
                    type="text"
                    aria-label="Rule target pattern"
                    className="input-field mono"
                    style={{ flex: 1, minWidth: 200 }}
                    value={newRuleTarget}
                    onChange={(e) => setNewRuleTarget(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handleAddRule();
                      }
                    }}
                    placeholder="Target pattern, e.g. cargo test or src/**"
                  />
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!connected || !newRuleTarget.trim() || busyAction === "add-rule"}
                    onClick={() => void handleAddRule()}
                  >
                    <Plus size={12} />
                    Add Rule
                  </button>
                </div>

                {permissionRules.length === 0 ? (
                  <div className="empty-state" style={{ margin: 0 }}>
                    <span>No persisted AllowAlways rules yet.</span>
                  </div>
                ) : (
                  <table className="data-table">
                    <thead>
                      <tr>
                        <th>Action</th>
                        <th>Target Pattern</th>
                        <th style={{ width: 90 }}>Remove</th>
                      </tr>
                    </thead>
                    <tbody>
                      {permissionRules.map((rule) => (
                        <tr key={`${rule.action}:${rule.target}`}>
                          <td className="mono">{rule.action}</td>
                          <td className="mono" style={{ color: "var(--text-secondary)" }}>
                            {rule.target}
                          </td>
                          <td>
                            <button
                              type="button"
                              className="btn btn-danger"
                              disabled={
                                busyAction === `del-${rule.action}-${rule.target}`
                              }
                              onClick={() => void handleDeleteRule(rule)}
                            >
                              <Trash2 size={12} />
                              Delete
                            </button>
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Security Guardrails</h3>
                <div className="form-grid-3">
                  <div className="swarm-subcard">
                    <div className="diag-label">Path Traversal Lock</div>
                    <div className="mono" style={{ color: "var(--emerald)", fontWeight: 600, marginTop: 4 }}>
                      Active
                    </div>
                  </div>
                  <div className="swarm-subcard">
                    <div className="diag-label">SecretVault Redaction</div>
                    <div className="mono" style={{ color: "var(--emerald)", fontWeight: 600, marginTop: 4 }}>
                      Active
                    </div>
                  </div>
                  <div className="swarm-subcard">
                    <div className="diag-label">uv Python Sandbox</div>
                    <div
                      className="mono"
                      style={{
                        color: uvAvailable ? "var(--emerald)" : "var(--amber)",
                        fontWeight: 600,
                        marginTop: 4,
                      }}
                    >
                      {uvAvailable
                        ? doctorReport?.uv_version
                          ? `Available (${doctorReport.uv_version})`
                          : "Available"
                        : "Not detected"}
                    </div>
                  </div>
                </div>
              </section>
            </>
  );
}
