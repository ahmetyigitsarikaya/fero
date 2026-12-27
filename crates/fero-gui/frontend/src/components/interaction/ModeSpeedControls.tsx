//! Mode toggle (Guide/Autopilot), think level selector, cursor speed slider, and clear annotations button.

import { Eraser } from "lucide-react";
import type { InteractionMode } from "../../lib/rpcClient";

export interface ModeSpeedControlsProps {
  mode: InteractionMode;
  hudThinkMode: "off" | "low" | "medium" | "high" | "max";
  cursorSpeed: number;
  onChangeThinkMode: (level: "off" | "low" | "medium" | "high" | "max") => void;
  onModeSwitch: (mode: InteractionMode) => void;
  onSpeedChange: (speed: number) => void;
  onClearAnnotations: () => void;
}

export function ModeSpeedControls({
  mode,
  hudThinkMode,
  cursorSpeed,
  onChangeThinkMode,
  onModeSwitch,
  onSpeedChange,
  onClearAnnotations,
}: ModeSpeedControlsProps) {
  const handleModeSwitch = onModeSwitch;
  const handleSpeedChange = onSpeedChange;
  return (
    <>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
            }}
          >
            <span style={{ fontSize: 11.5, color: "#94a3b8" }}>Mod / Think</span>
            <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <select
                aria-label="Think Modu"
                value={hudThinkMode}
                onChange={(e) => {
                  const val = e.target.value as
                    | "off"
                    | "low"
                    | "medium"
                    | "high"
                    | "max";
                  onChangeThinkMode(val);
                }}
                style={{
                  padding: "3px 6px",
                  borderRadius: 7,
                  fontSize: 11,
                  backgroundColor: "rgba(15, 23, 42, 0.9)",
                  border: "1px solid rgba(148, 163, 184, 0.25)",
                  color: "#e2e8f0",
                }}
              >
                <option value="off">Think: Off</option>
                <option value="low">Think: Low</option>
                <option value="medium">Think: Med</option>
                <option value="high">Think: High</option>
                <option value="max">Think: Max</option>
              </select>
            <div
              role="radiogroup"
              aria-label="Masaüstü kontrol modu"
              style={{
                display: "inline-flex",
                padding: 2,
                borderRadius: 8,
                backgroundColor: "rgba(15, 23, 42, 0.9)",
                border: "1px solid rgba(148, 163, 184, 0.2)",
              }}
            >
              {(
                [
                  { id: "guide", label: "Rehber" },
                  { id: "autopilot", label: "Otopilot" },
                ] as const
              ).map((opt) => {
                const active = mode === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    onClick={() => handleModeSwitch(opt.id)}
                    style={{
                      padding: "4px 10px",
                      borderRadius: 6,
                      fontSize: 11.5,
                      fontWeight: 600,
                      border: "none",
                      backgroundColor: active
                        ? "rgba(59, 130, 246, 0.28)"
                        : "transparent",
                      color: active ? "#93c5fd" : "#94a3b8",
                      cursor: "pointer",
                    }}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
            </div>
          </div>

          {/* cursor_speed slider + Temizle annotations button */}
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
              paddingTop: 4,
              borderTop: "1px solid rgba(148, 163, 184, 0.15)",
            }}
          >
            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontSize: 11,
                color: "#94a3b8",
                flex: 1,
              }}
            >
              <span>Hız</span>
              <input
                type="range"
                min={0.5}
                max={2.5}
                step={0.1}
                value={cursorSpeed}
                onChange={(e) => handleSpeedChange(Number(e.target.value))}
                style={{ flex: 1, accentColor: "#3b82f6" }}
              />
              <span className="mono" style={{ minWidth: 30, textAlign: "right" }}>
                {cursorSpeed.toFixed(1)}x
              </span>
            </label>

            <button
              type="button"
              onClick={onClearAnnotations}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                padding: "4px 9px",
                borderRadius: 7,
                fontSize: 11,
                fontWeight: 600,
                backgroundColor: "rgba(148, 163, 184, 0.14)",
                border: "1px solid rgba(148, 163, 184, 0.25)",
                color: "#e2e8f0",
                cursor: "pointer",
              }}
            >
              <Eraser size={11} />
              Temizle
            </button>
          </div>
    </>
  );
}
