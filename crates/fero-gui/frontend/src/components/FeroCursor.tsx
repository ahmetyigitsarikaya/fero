import type { CSSProperties } from "react";

export type FeroCursorVariant = "browser" | "desktop" | "emblem";

export interface FeroCursorProps {
  x?: number;
  y?: number;
  accentColor?: string;
  displayName?: string;
  agentLabel?: string;
  clicking?: boolean;
  glowIntensity?: number;
  variant?: FeroCursorVariant;
  style?: CSSProperties;
}

const DEFAULT_ACCENT = "#3b82f6";

export function FeroCursor({
  x,
  y,
  accentColor = DEFAULT_ACCENT,
  displayName,
  agentLabel,
  clicking = false,
  glowIntensity = 1,
  variant = "desktop",
  style,
}: FeroCursorProps) {
  const pillLabel = displayName?.trim() || agentLabel?.trim() || "";
  const clampedGlow = Math.max(0, Math.min(2, glowIntensity));
  const isEmblem = variant === "emblem";
  const isDesktop = variant === "desktop";

  const svgSize = isEmblem ? 18 : isDesktop ? 24 : 22;
  const haloSize = isEmblem ? 38 : isDesktop ? 60 : 56;
  const haloOffset = isEmblem ? -10 : isDesktop ? -26 : -24;

  const containerStyle: CSSProperties = isEmblem
    ? {
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: svgSize,
        height: svgSize,
        pointerEvents: "none",
        ...style,
      }
    : {
        position: isDesktop ? "fixed" : "absolute",
        ...(x !== undefined && style?.left === undefined ? { left: x } : {}),
        ...(y !== undefined && style?.top === undefined ? { top: y } : {}),
        transform: "translate(-3px, -3px)",
        transition: isDesktop
          ? "left 140ms cubic-bezier(0.22, 1, 0.36, 1), top 140ms cubic-bezier(0.22, 1, 0.36, 1)"
          : "left 220ms cubic-bezier(0.22, 1, 0.36, 1), top 220ms cubic-bezier(0.22, 1, 0.36, 1)",
        pointerEvents: "none",
        zIndex: isDesktop ? 40 : 4,
        ...style,
      };

  return (
    <div aria-hidden="true" style={containerStyle}>
      <style>{`
        @keyframes fero-cursor-ripple {
          0% {
            transform: translate(-50%, -50%) scale(0.35);
            opacity: 0.9;
          }
          100% {
            transform: translate(-50%, -50%) scale(2.1);
            opacity: 0;
          }
        }
      `}</style>

      {/* Soft ambient radial halo */}
      <div
        style={{
          position: "absolute",
          left: isEmblem ? "50%" : haloOffset,
          top: isEmblem ? "50%" : haloOffset,
          transform: isEmblem ? "translate(-50%, -50%)" : undefined,
          width: haloSize,
          height: haloSize,
          borderRadius: "9999px",
          background: `radial-gradient(circle, ${accentColor}73 0%, ${accentColor}24 50%, transparent 74%)`,
          opacity: clampedGlow,
          filter: "blur(3px)",
          pointerEvents: "none",
        }}
      />

      {/* Expanding click ripple ring */}
      {clicking && !isEmblem && (
        <div
          style={{
            position: "absolute",
            left: 3,
            top: 3,
            width: 24,
            height: 24,
            borderRadius: "9999px",
            border: `2px solid ${accentColor}`,
            boxShadow: `0 0 12px ${accentColor}88`,
            animation: "fero-cursor-ripple 520ms cubic-bezier(0.16, 1, 0.3, 1) infinite",
            pointerEvents: "none",
          }}
        />
      )}

      {/* Exact Fero white rounded SVG arrow with accent stroke */}
      <svg
        width={svgSize}
        height={svgSize}
        viewBox="0 0 24 24"
        fill="none"
        style={{
          display: "block",
          position: "relative",
          filter: `drop-shadow(0 2px 6px ${accentColor}99) drop-shadow(0 0 10px ${accentColor}73)`,
        }}
      >
        <path
          d="M4.2 3.6L19.4 10.6C20.2 11 20.1 12.1 19.2 12.4L12.7 14.3L10.3 20.4C9.9 21.3 8.7 21.2 8.4 20.3L3.4 4.6C3.1 3.8 3.6 3.3 4.2 3.6Z"
          fill="#ffffff"
          stroke={accentColor}
          strokeWidth="1.7"
          strokeLinejoin="round"
        />
      </svg>

      {/* Compact dark glass displayName / agentLabel pill centered directly underneath */}
      {pillLabel && !isEmblem && (
        <div
          style={{
            position: "absolute",
            top: 26,
            left: "50%",
            transform: "translateX(-50%)",
            display: "inline-flex",
            alignItems: "center",
            gap: 5,
            padding: "2px 8px",
            borderRadius: 9999,
            background: "rgba(10, 14, 24, 0.86)",
            backdropFilter: "blur(8px)",
            border: `1px solid ${accentColor}`,
            boxShadow: `0 4px 12px rgba(0, 0, 0, 0.5), 0 0 10px ${accentColor}33`,
            color: "#f8fafc",
            fontSize: 10.5,
            fontWeight: 600,
            letterSpacing: "0.01em",
            lineHeight: 1.3,
            whiteSpace: "nowrap",
            pointerEvents: "none",
          }}
        >
          <span
            style={{
              width: 6,
              height: 6,
              borderRadius: "50%",
              backgroundColor: accentColor,
              boxShadow: `0 0 6px ${accentColor}`,
              flexShrink: 0,
            }}
          />
          <span>{pillLabel}</span>
        </div>
      )}
    </div>
  );
}
