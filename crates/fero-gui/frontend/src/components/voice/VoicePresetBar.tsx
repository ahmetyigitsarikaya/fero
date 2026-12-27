//! One-click voice preset cards (Zero Cost, Free Cloud, Local Offline, OpenAI, Custom).

import type { Dispatch, SetStateAction } from "react";
import type { VoiceConfig, VoiceStatusSnapshot } from "../../lib/rpcClient";
import { VOICE_PRESETS, type PresetId } from "./voicePresets";

export interface VoicePresetBarProps {
  voiceConfig: VoiceConfig;
  voiceStatus: VoiceStatusSnapshot | null;
  activePresetId: PresetId;
  setCustomSelected: Dispatch<SetStateAction<boolean>>;
  onChange: (next: VoiceConfig) => void;
}

export function VoicePresetBar({
  voiceConfig,
  voiceStatus,
  activePresetId,
  setCustomSelected,
  onChange,
}: VoicePresetBarProps) {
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
            <h3 className="settings-card-title">Sesli Sohbet (Opt-In)</h3>
            <p className="settings-card-desc">
              Varsayılan olarak kapalıdır. Bir preset seçip kaydettiğinizde mikrofon ve sesli yanıt özellikleri açılır.
            </p>
          </div>
          <span
            className="pill mono"
            style={{
              borderColor: voiceStatus?.active
                ? "var(--emerald-border)"
                : "var(--border-hairline)",
              color: voiceStatus?.active
                ? "var(--emerald-text)"
                : "var(--text-muted)",
            }}
          >
            {voiceStatus?.active ? "Aktif" : "Kapalı"}
          </span>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-enabled-toggle" className="settings-row-label">
              Sesli sohbeti etkinleştir
            </label>
            <div className="settings-row-help">
              Kapalıyken mikrofon izni istenmez ve sohbet çubuğunda kilitli simge gösterilir.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-enabled-toggle">
            <input
              id="voice-enabled-toggle"
              type="checkbox"
              role="switch"
              checked={voiceConfig.enabled}
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  enabled: e.target.checked,
                  mode:
                    e.target.checked && voiceConfig.mode === "off"
                      ? "push_to_talk"
                      : voiceConfig.mode,
                })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div style={{ marginTop: 12 }}>
          <div className="form-label" style={{ marginBottom: 8 }}>
            Tek Tıkla Hazır Profiller
          </div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))",
              gap: 8,
            }}
            role="radiogroup"
            aria-label="Sesli sohbet hazır profilleri"
          >
            {VOICE_PRESETS.map((preset) => {
              const selected = activePresetId === preset.id;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  className={`btn ${selected ? "btn-primary" : ""}`}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "flex-start",
                    textAlign: "left",
                    padding: "10px 12px",
                    height: "auto",
                    gap: 4,
                  }}
                  onClick={() => {
                    setCustomSelected(preset.id === "custom");
                    onChange(preset.apply(voiceConfig));
                  }}
                >
                  <span style={{ fontWeight: 600, fontSize: 12.5 }}>{preset.label}</span>
                  <span
                    style={{
                      fontSize: 11,
                      opacity: selected ? 0.9 : 0.72,
                      fontWeight: 400,
                      lineHeight: 1.35,
                    }}
                  >
                    {preset.summary}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      </section>

  );
}
