//! Providers, models, context budget, and active model capability inspection section.

import type { Dispatch, SetStateAction } from "react";
import { Cpu } from "lucide-react";
import type { ThinkLevel } from "../../lib/protocol";
import type { FullConfigWithVoice } from "./types";

export interface ProvidersSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
  visibleThinkLevels: { value: ThinkLevel; label: string }[];
  compactionPercent: number;
  onOpenModelsModal: () => void;
}

export function ProvidersSection({
  draft,
  setDraft,
  visibleThinkLevels,
  compactionPercent,
  onOpenModelsModal,
}: ProvidersSectionProps) {
  return (
            <section className="card-surface settings-card">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div>
                  <h3 className="settings-card-title">Providers &amp; Models</h3>
                  <p className="settings-card-desc">
                    Active model:{" "}
                    <span className="mono" style={{ color: "var(--accent-cyan)" }}>
                      {draft.llm.active_provider || "none"}/{draft.llm.active_model || "none"}
                    </span>
                  </p>
                </div>
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={onOpenModelsModal}
                >
                  <Cpu size={13} />
                  Open Provider &amp; Model Manager
                </button>
              </div>

              {visibleThinkLevels.length > 0 && (
                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Default Think Level</div>
                    <div className="settings-row-help">
                      Reasoning depth requested for models that support extended thinking.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Default think level">
                    {visibleThinkLevels.map((lvl) => (
                      <button
                        key={lvl.value}
                        type="button"
                        role="radio"
                        aria-checked={draft.llm.think_level === lvl.value}
                        className={`segmented-btn ${
                          draft.llm.think_level === lvl.value ? "active" : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            llm: { ...prev.llm, think_level: lvl.value },
                          }))
                        }
                      >
                        {lvl.label}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              <div className="form-grid-3">
                <div className="form-field">
                  <label htmlFor="cfg-max-ctx" className="form-label">
                    Max Context Tokens
                  </label>
                  <input
                    id="cfg-max-ctx"
                    type="number"
                    min={2048}
                    step={1024}
                    className="input-field mono"
                    value={draft.llm.max_context_tokens}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_context_tokens: val },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-compact-pct" className="form-label">
                    Auto-Compaction Threshold (%)
                  </label>
                  <input
                    id="cfg-compact-pct"
                    type="number"
                    min={20}
                    max={98}
                    className="input-field mono"
                    value={compactionPercent}
                    onChange={(e) => {
                      const pct = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(pct)) {
                        const clamped = Math.max(20, Math.min(98, pct));
                        setDraft((prev) => ({
                          ...prev,
                          llm: {
                            ...prev.llm,
                            compaction_threshold_ratio: clamped / 100,
                          },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-req-timeout" className="form-label">
                    LLM Request Timeout (sec)
                  </label>
                  <input
                    id="cfg-req-timeout"
                    type="number"
                    min={10}
                    max={1200}
                    className="input-field mono"
                    value={draft.llm.request_timeout_sec}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, request_timeout_sec: val },
                        }));
                      }
                    }}
                  />
                </div>
              </div>

              <div className="form-grid-2">
                <div className="form-field">
                  <label htmlFor="cfg-max-agent-turns" className="form-label">
                    Max Agent Turns (10–150)
                  </label>
                  <input
                    id="cfg-max-agent-turns"
                    type="number"
                    min={10}
                    max={150}
                    className="input-field mono"
                    value={draft.llm.max_agent_turns ?? 40}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        const clamped = Math.max(10, Math.min(150, val));
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_agent_turns: clamped },
                        }));
                      }
                    }}
                  />
                </div>

                <div className="form-field">
                  <label htmlFor="cfg-max-auto-continues" className="form-label">
                    Max Auto-Continues (0–15)
                  </label>
                  <input
                    id="cfg-max-auto-continues"
                    type="number"
                    min={0}
                    max={15}
                    className="input-field mono"
                    value={draft.llm.max_auto_continues ?? 3}
                    onChange={(e) => {
                      const val = Number.parseInt(e.target.value, 10);
                      if (Number.isFinite(val)) {
                        const clamped = Math.max(0, Math.min(15, val));
                        setDraft((prev) => ({
                          ...prev,
                          llm: { ...prev.llm, max_auto_continues: clamped },
                        }));
                      }
                    }}
                  />
                </div>
              </div>

              <div className="settings-row">
                <div>
                  <label htmlFor="cfg-stream-enabled" className="settings-row-label">
                    Stream Responses
                  </label>
                  <div className="settings-row-help">
                    Deliver tokens incrementally over WebSocket instead of waiting for full completion.
                  </div>
                </div>
                <label className="switch-control" htmlFor="cfg-stream-enabled">
                  <input
                    id="cfg-stream-enabled"
                    type="checkbox"
                    role="switch"
                    checked={draft.llm.stream_enabled}
                    onChange={(e) =>
                      setDraft((prev) => ({
                        ...prev,
                        llm: { ...prev.llm, stream_enabled: e.target.checked },
                      }))
                    }
                  />
                  <span className="switch-track" aria-hidden="true" />
                </label>
              </div>
            </section>
  );
}
