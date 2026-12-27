//! FeroInteraction desktop control & overlay settings section.

import type { Dispatch, SetStateAction } from "react";
import type { InteractionConfig, InteractionMode } from "../../lib/rpcClient";
import { cloneInteractionConfig, type FullConfigWithVoice } from "./types";

export interface InteractionSettingsSectionProps {
  draft: FullConfigWithVoice;
  setDraft: Dispatch<SetStateAction<FullConfigWithVoice>>;
}

export function InteractionSettingsSection({
  draft,
  setDraft,
}: InteractionSettingsSectionProps) {
  const interactionDraft = cloneInteractionConfig(draft.interaction);
  const updateInteraction = (patch: Partial<InteractionConfig>) => {
    setDraft((prev) => ({
      ...prev,
      interaction: { ...cloneInteractionConfig(prev.interaction), ...patch },
    }));
  };
  void updateInteraction;

  return (
            <>
              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Masaüstü Kontrolü</h3>
                <p className="settings-card-desc">
                  Şeffaf masaüstü katmanı, yüzen Skydive HUD ve çoklu ajan imleç/otopilot davranışları.
                </p>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-interaction-enabled" className="settings-row-label">
                      Masaüstü Kontrolünü Etkinleştir
                    </label>
                    <div className="settings-row-help">
                      Açıldığında şeffaf overlay katmanı ve üst-orta Skydive HUD penceresi otomatik başlatılır.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-interaction-enabled">
                    <input
                      id="cfg-interaction-enabled"
                      type="checkbox"
                      role="switch"
                      checked={interactionDraft.enabled}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          interaction: {
                            ...prev.interaction,
                            enabled: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="settings-row">
                  <div>
                    <div className="settings-row-label">Varsayılan Mod</div>
                    <div className="settings-row-help">
                      Rehber yalnızca ekranda işaret eder; Otopilot fare ve klavye eylemlerini yürütür.
                    </div>
                  </div>
                  <div className="segmented-track" role="radiogroup" aria-label="Varsayılan masaüstü kontrol modu">
                    {(
                      [
                        { id: "off", label: "Kapalı" },
                        { id: "guide", label: "Rehber" },
                        { id: "autopilot", label: "Otopilot" },
                      ] as { id: InteractionMode; label: string }[]
                    ).map((m) => (
                      <button
                        key={m.id}
                        type="button"
                        role="radio"
                        aria-checked={interactionDraft.default_mode === m.id}
                        className={`segmented-btn ${
                          interactionDraft.default_mode === m.id ? "active" : ""
                        }`}
                        onClick={() =>
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              default_mode: m.id,
                            },
                          }))
                        }
                      >
                        {m.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="settings-row">
                  <div>
                    <label htmlFor="cfg-interaction-uia" className="settings-row-label">
                      UIA Erişilebilirlik Ağacını Görünüm Yerine Tercih Et
                    </label>
                    <div className="settings-row-help">
                      Mümkün olduğunda ekran görüntüsü yerine yerel Windows UI Automation koordinatlarını kullanır.
                    </div>
                  </div>
                  <label className="switch-control" htmlFor="cfg-interaction-uia">
                    <input
                      id="cfg-interaction-uia"
                      type="checkbox"
                      role="switch"
                      checked={interactionDraft.prefer_uia_over_vision}
                      onChange={(e) =>
                        setDraft((prev) => ({
                          ...prev,
                          interaction: {
                            ...prev.interaction,
                            prefer_uia_over_vision: e.target.checked,
                          },
                        }))
                      }
                    />
                    <span className="switch-track" aria-hidden="true" />
                  </label>
                </div>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-cursor-speed" className="form-label">
                      İmleç Hızı (0.25–3.0x)
                    </label>
                    <input
                      id="cfg-cursor-speed"
                      type="number"
                      min={0.25}
                      max={3.0}
                      step={0.1}
                      className="input-field mono"
                      value={interactionDraft.cursor_speed}
                      onChange={(e) => {
                        const val = Number.parseFloat(e.target.value);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(0.25, Math.min(3.0, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              cursor_speed: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-confirm-secs" className="form-label">
                      Yıkıcı Eylem Onay Süresi (sn)
                    </label>
                    <input
                      id="cfg-confirm-secs"
                      type="number"
                      min={1}
                      max={30}
                      className="input-field mono"
                      value={interactionDraft.confirm_destructive_secs}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(30, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              confirm_destructive_secs: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-max-overlay-agents" className="form-label">
                      Maks. Eşzamanlı İmleç
                    </label>
                    <input
                      id="cfg-max-overlay-agents"
                      type="number"
                      min={1}
                      max={12}
                      className="input-field mono"
                      value={interactionDraft.max_concurrent_overlay_agents}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(12, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              max_concurrent_overlay_agents: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>

              <section className="card-surface settings-card">
                <h3 className="settings-card-title">Ekran Yakalama &amp; Görsel Bellek</h3>
                <p className="settings-card-desc">
                  Otopilot sırasında LLM&apos;e gönderilen rolling vision kare boyutlarını ve kalitesini ayarlar.
                </p>

                <div className="form-grid-3">
                  <div className="form-field">
                    <label htmlFor="cfg-vision-frames" className="form-label">
                      Rolling Vision Kare Sayısı
                    </label>
                    <input
                      id="cfg-vision-frames"
                      type="number"
                      min={1}
                      max={10}
                      className="input-field mono"
                      value={interactionDraft.rolling_vision_max_frames}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(1, Math.min(10, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              rolling_vision_max_frames: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-vision-width" className="form-label">
                      Maks. Genişlik (px)
                    </label>
                    <input
                      id="cfg-vision-width"
                      type="number"
                      min={640}
                      max={3840}
                      step={64}
                      className="input-field mono"
                      value={interactionDraft.vision_max_width}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(640, Math.min(3840, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              vision_max_width: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>

                  <div className="form-field">
                    <label htmlFor="cfg-vision-quality" className="form-label">
                      JPEG Kalitesi (30–100)
                    </label>
                    <input
                      id="cfg-vision-quality"
                      type="number"
                      min={30}
                      max={100}
                      className="input-field mono"
                      value={interactionDraft.vision_jpeg_quality}
                      onChange={(e) => {
                        const val = Number.parseInt(e.target.value, 10);
                        if (Number.isFinite(val)) {
                          const clamped = Math.max(30, Math.min(100, val));
                          setDraft((prev) => ({
                            ...prev,
                            interaction: {
                              ...prev.interaction,
                              vision_jpeg_quality: clamped,
                            },
                          }));
                        }
                      }}
                    />
                  </div>
                </div>
              </section>
            </>
  );
}
