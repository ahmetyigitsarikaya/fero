//! 7-Layer Context Telemetry pill, profile selector, and hard-reset popover.

import type { Dispatch, SetStateAction } from "react";
import type { ContextProfile, ThinkLevel, TokenTelemetry } from "../../lib/protocol";

export interface ContextTelemetryPillProps {
  contextTelemetry: TokenTelemetry | null;
  contextProfile: ContextProfile;
  thinkLevel: ThinkLevel;
  contextPopoverOpen: boolean;
  setContextPopoverOpen: Dispatch<SetStateAction<boolean>>;
  onChangeContextProfile?: (profile: ContextProfile) => void;
  onHardResetContext?: () => void;
}

export function ContextTelemetryPill({
  contextTelemetry,
  contextProfile,
  thinkLevel,
  contextPopoverOpen,
  setContextPopoverOpen,
  onChangeContextProfile,
  onHardResetContext,
}: ContextTelemetryPillProps) {
  return (
    <>
                {/* 7-Layer Context Telemetry Pill & Popover */}
                <div style={{ position: "relative" }}>
                  <button
                    type="button"
                    className="pill mono"
                    style={{ fontSize: 10.5, gap: 5 }}
                    title="Aktif bağlam, prefix cache, tasarruf ve profil ayarları"
                    onClick={() => setContextPopoverOpen((v) => !v)}
                  >
                    <span>
                      Aktif:{" "}
                      {contextTelemetry
                        ? `${(contextTelemetry.active_context_tokens / 1000).toFixed(1)}K / ${Math.round(contextTelemetry.context_window / 1000)}K`
                        : "—"}
                    </span>
                    {contextTelemetry && (
                      <>
                        <span>
                          · Cache: %
                          {contextTelemetry.active_context_tokens > 0
                            ? Math.min(
                                100,
                                Math.round(
                                  (contextTelemetry.cached_prefix_tokens /
                                    contextTelemetry.active_context_tokens) *
                                    100,
                                ),
                              )
                            : 0}
                        </span>
                        <span>
                          · Tasarruf:{" "}
                          {(
                            contextTelemetry.saved_by_optimization_tokens / 1000
                          ).toFixed(1)}
                          K
                        </span>
                      </>
                    )}
                    <span>· Think: {thinkLevel}</span>
                  </button>

                  {contextPopoverOpen && (
                    <div
                      className="model-popover"
                      style={{
                        left: 0,
                        bottom: "calc(100% + 8px)",
                        width: 280,
                        padding: 12,
                        zIndex: 60,
                      }}
                    >
                      <div
                        style={{
                          fontSize: 11.5,
                          fontWeight: 600,
                          marginBottom: 8,
                          color: "var(--text-primary)",
                        }}
                      >
                        Bağlam &amp; Optimizasyon Özeti
                      </div>
                      {contextTelemetry && (
                        <div
                          className="mono"
                          style={{
                            display: "grid",
                            gridTemplateColumns: "1fr 1fr",
                            gap: "4px 8px",
                            fontSize: 10.5,
                            color: "var(--text-secondary)",
                            marginBottom: 10,
                          }}
                        >
                          <span>System: {contextTelemetry.active_breakdown.system}</span>
                          <span>Tools: {contextTelemetry.active_breakdown.tools}</span>
                          <span>History: {contextTelemetry.active_breakdown.history}</span>
                          <span>Outputs: {contextTelemetry.active_breakdown.tool_outputs}</span>
                          <span>Vision: {contextTelemetry.active_breakdown.vision}</span>
                          <span>
                            Toplam:{" "}
                            {(
                              contextTelemetry.cumulative_session_tokens / 1000
                            ).toFixed(1)}
                            K
                          </span>
                        </div>
                      )}
                      {onChangeContextProfile && (
                        <div style={{ marginBottom: 10 }}>
                          <div
                            style={{
                              fontSize: 10.5,
                              color: "var(--text-muted)",
                              marginBottom: 4,
                            }}
                          >
                            Bağlam Profili
                          </div>
                          <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                            {(
                              [
                                { id: "local_tight", label: "Local Tight" },
                                { id: "balanced", label: "Balanced" },
                                { id: "extended", label: "Extended" },
                                { id: "max_recall", label: "Max Recall" },
                              ] as const
                            ).map((p) => (
                              <button
                                key={p.id}
                                type="button"
                                className={`think-toggle-btn ${
                                  contextProfile === p.id ? "active" : ""
                                }`}
                                onClick={() => onChangeContextProfile(p.id)}
                              >
                                {p.label}
                              </button>
                            ))}
                          </div>
                        </div>
                      )}
                      {onHardResetContext && (
                        <button
                          type="button"
                          className="btn"
                          style={{ width: "100%", fontSize: 11 }}
                          onClick={() => {
                            setContextPopoverOpen(false);
                            onHardResetContext();
                          }}
                        >
                          Bağlamı Temizle (Hard Reset)
                        </button>
                      )}
                    </div>
                  )}
                </div>

    </>
  );
}
