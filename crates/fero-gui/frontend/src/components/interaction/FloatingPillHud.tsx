//! Top-center floating Skydive pill HUD showing live status, FeroCursor badge, and emergency stop/resume button.

import type React from "react";
import { ChevronDown, Play, Square } from "lucide-react";
import type { InteractionMode, InteractionState } from "../../lib/rpcClient";
import { FeroCursor } from "../FeroCursor";

export interface FloatingPillHudProps {
  expanded: boolean;
  mode: InteractionMode;
  interactionState: InteractionState;
  meta: { label: string; accent: string; pulse: boolean };
  onToggleExpand: () => void;
  onStopOrResume: (e: React.MouseEvent) => void;
}

export function FloatingPillHud({
  expanded,
  mode,
  interactionState,
  meta,
  onToggleExpand,
  onStopOrResume,
}: FloatingPillHudProps) {
  const handleToggleExpand = onToggleExpand;
  const handleStopOrResume = onStopOrResume;
  return (
      <div
        role="button"
        tabIndex={0}
        aria-expanded={expanded}
        onClick={handleToggleExpand}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            handleToggleExpand();
          }
        }}
        style={{
          pointerEvents: "auto",
          position: "relative",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          width: 316,
          height: 48,
          padding: "0 8px 0 12px",
          borderRadius: 9999,
          backgroundColor: "rgba(9, 13, 24, 0.88)",
          backdropFilter: "blur(16px)",
          border: `1px solid ${meta.accent}55`,
          boxShadow: `0 10px 30px rgba(0, 0, 0, 0.55), 0 0 22px ${meta.accent}2e`,
          cursor: "pointer",
          overflow: "hidden",
        }}
      >
        {/* Top/left glowing blue-cyan aura around FeroCursor emblem */}
        <div
          aria-hidden="true"
          style={{
            position: "absolute",
            left: -18,
            top: -18,
            width: 84,
            height: 84,
            borderRadius: "9999px",
            background: `radial-gradient(circle, ${meta.accent}55 0%, rgba(34, 211, 238, 0.22) 45%, transparent 72%)`,
            filter: "blur(6px)",
            pointerEvents: "none",
            animation: meta.pulse
              ? "fero-hud-aura-breathe 1.8s ease-in-out infinite"
              : undefined,
          }}
        />

        <div
          style={{
            position: "relative",
            display: "flex",
            alignItems: "center",
            gap: 10,
            minWidth: 0,
          }}
        >
          <FeroCursor
            variant="emblem"
            accentColor={meta.accent}
            glowIntensity={meta.pulse ? 1.35 : 0.9}
          />
          <div style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <span
              style={{
                color: "#f8fafc",
                fontSize: 12.5,
                fontWeight: 600,
                letterSpacing: "0.01em",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {meta.label}
            </span>
            <span
              style={{
                color: "rgba(148, 163, 184, 0.9)",
                fontSize: 10.5,
                whiteSpace: "nowrap",
              }}
            >
              {mode === "autopilot"
                ? "Otopilot"
                : mode === "guide"
                  ? "Rehber Modu"
                  : "Beklemede"}
            </span>
          </div>
        </div>

        <div
          style={{
            position: "relative",
            display: "flex",
            alignItems: "center",
            gap: 6,
            flexShrink: 0,
          }}
        >
          <ChevronDown
            size={14}
            style={{
              color: "rgba(148, 163, 184, 0.85)",
              transform: expanded ? "rotate(180deg)" : "rotate(0deg)",
              transition: "transform 160ms ease",
            }}
          />

          {/* Prominent round Durdur (■) / Devam button */}
          <button
            type="button"
            title={
              interactionState === "paused_by_user" ? "Devam Et" : "Durdur"
            }
            aria-label={
              interactionState === "paused_by_user" ? "Devam Et" : "Durdur"
            }
            onClick={handleStopOrResume}
            style={{
              width: 34,
              height: 34,
              borderRadius: "9999px",
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              border:
                interactionState === "paused_by_user"
                  ? "1px solid rgba(34, 197, 94, 0.6)"
                  : "1px solid rgba(239, 68, 68, 0.65)",
              backgroundColor:
                interactionState === "paused_by_user"
                  ? "rgba(22, 163, 74, 0.24)"
                  : "rgba(220, 38, 38, 0.26)",
              color:
                interactionState === "paused_by_user" ? "#86efac" : "#fca5a5",
              boxShadow:
                interactionState === "paused_by_user"
                  ? "0 0 12px rgba(34, 197, 94, 0.3)"
                  : "0 0 14px rgba(239, 68, 68, 0.35)",
              cursor: "pointer",
            }}
          >
            {interactionState === "paused_by_user" ? (
              <Play size={13} fill="currentColor" />
            ) : (
              <Square size={12} fill="currentColor" />
            )}
          </button>
        </div>
      </div>

  );
}
