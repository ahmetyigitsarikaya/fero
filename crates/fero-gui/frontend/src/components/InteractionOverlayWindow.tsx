import { useEffect, useMemo, useState } from "react";
import {
  FeroRpcClient,
  type InteractionAnnotationKind,
  type InteractionEvent,
  type InteractionMode,
  type InteractionRect,
  type InteractionState,
} from "../lib/rpcClient";
import { FeroCursor } from "./FeroCursor";

interface OverlayCursor {
  agent_id: string;
  agent_label: string;
  display_name?: string;
  accent_color: string;
  color_hex?: string;
  x: number;
  y: number;
  clicking: boolean;
  state: InteractionState;
  updated_at_ms: number;
}

interface OverlayAnnotation {
  id: string;
  agent_id: string;
  display_name?: string;
  kind: InteractionAnnotationKind;
  rect: InteractionRect;
  label?: string;
  accent_color: string;
  color_hex?: string;
  expires_at_ms: number;
}

function readWsUrlFromQuery(): string | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(window.location.search);
  const ws = params.get("ws")?.trim();
  return ws || null;
}

function AnnotationLayerItem({ ann }: { ann: OverlayAnnotation }) {
  const { kind, rect, label } = ann;
  const accent_color = ann.color_hex || ann.accent_color || "#3b82f6";
  const displayLabel = label || ann.display_name;
  const safeW = Math.max(8, rect.width);
  const safeH = Math.max(8, rect.height);

  if (kind === "highlight") {
    return (
      <div
        style={{
          position: "fixed",
          left: rect.x,
          top: rect.y,
          width: safeW,
          height: safeH,
          borderRadius: 8,
          border: `2px solid ${accent_color}`,
          backgroundColor: `${accent_color}14`,
          boxShadow: `0 0 20px ${accent_color}55, inset 0 0 14px ${accent_color}24`,
          pointerEvents: "none",
          transition: "all 180ms cubic-bezier(0.22, 1, 0.36, 1)",
        }}
      >
        {displayLabel && (
          <div
            style={{
              position: "absolute",
              left: 0,
              top: -24,
              padding: "2px 8px",
              borderRadius: 6,
              backgroundColor: "rgba(9, 13, 22, 0.88)",
              backdropFilter: "blur(8px)",
              border: `1px solid ${accent_color}66`,
              color: "#f8fafc",
              fontSize: 11,
              fontWeight: 600,
              whiteSpace: "nowrap",
              boxShadow: `0 4px 12px rgba(0, 0, 0, 0.45)`,
            }}
          >
            {displayLabel}
          </div>
        )}
      </div>
    );
  }

  if (kind === "circle") {
    const pad = 6;
    const svgW = safeW + pad * 2;
    const svgH = safeH + pad * 2;
    return (
      <div
        style={{
          position: "fixed",
          left: rect.x - pad,
          top: rect.y - pad,
          width: svgW,
          height: svgH,
          pointerEvents: "none",
        }}
      >
        <svg
          width={svgW}
          height={svgH}
          viewBox={`0 0 ${svgW} ${svgH}`}
          style={{
            display: "block",
            overflow: "visible",
            filter: `drop-shadow(0 0 10px ${accent_color}88)`,
          }}
        >
          <ellipse
            cx={svgW / 2}
            cy={svgH / 2}
            rx={safeW / 2}
            ry={safeH / 2}
            fill={`${accent_color}12`}
            stroke={accent_color}
            strokeWidth={2.2}
          />
        </svg>
        {displayLabel && (
          <div
            style={{
              position: "absolute",
              left: "50%",
              top: -22,
              transform: "translateX(-50%)",
              padding: "2px 8px",
              borderRadius: 6,
              backgroundColor: "rgba(9, 13, 22, 0.88)",
              backdropFilter: "blur(8px)",
              border: `1px solid ${accent_color}66`,
              color: "#f8fafc",
              fontSize: 11,
              fontWeight: 600,
              whiteSpace: "nowrap",
            }}
          >
            {displayLabel}
          </div>
        )}
      </div>
    );
  }

  if (kind === "arrow") {
    const targetX = rect.x + safeW / 2;
    const targetY = rect.y + safeH / 2;
    return (
      <div
        style={{
          position: "fixed",
          left: targetX - 18,
          top: targetY - 40,
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          pointerEvents: "none",
          animation: "fero-overlay-arrow-bob 1.2s ease-in-out infinite",
        }}
      >
        {displayLabel && (
          <div
            style={{
              marginBottom: 4,
              padding: "3px 9px",
              borderRadius: 9999,
              backgroundColor: "rgba(9, 13, 22, 0.9)",
              backdropFilter: "blur(10px)",
              border: `1px solid ${accent_color}77`,
              color: "#f8fafc",
              fontSize: 11,
              fontWeight: 600,
              whiteSpace: "nowrap",
              boxShadow: `0 4px 14px rgba(0, 0, 0, 0.48)`,
            }}
          >
            {displayLabel}
          </div>
        )}
        <svg
          width="32"
          height="32"
          viewBox="0 0 24 24"
          fill="none"
          style={{
            filter: `drop-shadow(0 0 10px ${accent_color}aa)`,
          }}
        >
          <path
            d="M12 3V19M12 19L5.5 12.5M12 19L18.5 12.5"
            stroke={accent_color}
            strokeWidth="2.4"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      </div>
    );
  }

  // callout
  return (
    <div
      style={{
        position: "fixed",
        left: rect.x,
        top: rect.y,
        minWidth: 140,
        maxWidth: Math.max(260, safeW),
        padding: "8px 12px",
        borderRadius: 10,
        backgroundColor: "rgba(10, 15, 28, 0.88)",
        backdropFilter: "blur(12px)",
        border: `1px solid ${accent_color}66`,
        boxShadow: `0 10px 28px rgba(0, 0, 0, 0.52), 0 0 16px ${accent_color}28`,
        color: "#f8fafc",
        fontSize: 12,
        lineHeight: 1.4,
        pointerEvents: "none",
      }}
    >
      <div style={{ display: "flex", alignItems: "flex-start", gap: 8 }}>
        <span
          style={{
            width: 8,
            height: 8,
            marginTop: 4,
            borderRadius: "50%",
            backgroundColor: accent_color,
            boxShadow: `0 0 8px ${accent_color}`,
            flexShrink: 0,
          }}
        />
        <span>{displayLabel || "Fero rehber notu"}</span>
      </div>
    </div>
  );
}

export function InteractionOverlayWindow() {
  const wsUrl = useMemo(() => readWsUrlFromQuery(), []);
  const [enabled, setEnabled] = useState(true);
  const [mode, setMode] = useState<InteractionMode>("guide");
  const [interactionState, setInteractionState] = useState<InteractionState>("idle");
  const [cursors, setCursors] = useState<Record<string, OverlayCursor>>({});
  const [annotations, setAnnotations] = useState<Record<string, OverlayAnnotation>>({});

  // Ensure completely transparent, click-through viewport
  useEffect(() => {
    const html = document.documentElement;
    const body = document.body;
    const root = document.getElementById("root");
    const prevHtmlBg = html.style.background;
    const prevBodyBg = body.style.background;
    const prevBodyOverflow = body.style.overflow;
    const prevRootBg = root?.style.background ?? "";

    html.style.background = "transparent";
    body.style.background = "transparent";
    body.style.overflow = "hidden";
    if (root) root.style.background = "transparent";

    return () => {
      html.style.background = prevHtmlBg;
      body.style.background = prevBodyBg;
      body.style.overflow = prevBodyOverflow;
      if (root) root.style.background = prevRootBg;
    };
  }, []);

  // Connect to daemon WebSocket
  useEffect(() => {
    if (!wsUrl) return;
    const client = new FeroRpcClient(
      (env) => {
        const ev = env.event as unknown as InteractionEvent;
        if (!ev || typeof ev.type !== "string") return;

        switch (ev.type) {
          case "interaction_state_changed":
            setEnabled(ev.enabled);
            setMode(ev.mode);
            setInteractionState(ev.state);
            if (!ev.enabled || ev.mode === "off") {
              setCursors({});
              setAnnotations({});
            }
            break;
          case "interaction_cursor_update": {
            const dpr =
              typeof window !== "undefined" && window.devicePixelRatio > 0
                ? window.devicePixelRatio
                : 1;
            setCursors((prev) => ({
              ...prev,
              [ev.agent_id]: {
                agent_id: ev.agent_id,
                agent_label: ev.agent_label,
                display_name: ev.display_name || ev.agent_label,
                accent_color: ev.color_hex || ev.accent_color || "#3b82f6",
                color_hex: ev.color_hex || ev.accent_color || "#3b82f6",
                x: ev.x / dpr,
                y: ev.y / dpr,
                clicking: ev.clicking,
                state: ev.state,
                updated_at_ms: Date.now(),
              },
            }));
            break;
          }
          case "interaction_annotation_upsert": {
            const dpr =
              typeof window !== "undefined" && window.devicePixelRatio > 0
                ? window.devicePixelRatio
                : 1;
            const ttl = ev.ttl_ms > 0 ? ev.ttl_ms : 4000;
            const resolvedColor = ev.color_hex || ev.accent_color || "#3b82f6";
            setAnnotations((prev) => ({
              ...prev,
              [ev.id]: {
                id: ev.id,
                agent_id: ev.agent_id,
                display_name: ev.display_name,
                kind: ev.kind,
                rect: {
                  x: ev.rect.x / dpr,
                  y: ev.rect.y / dpr,
                  width: ev.rect.width / dpr,
                  height: ev.rect.height / dpr,
                },
                label: ev.label,
                accent_color: resolvedColor,
                color_hex: resolvedColor,
                expires_at_ms: Date.now() + ttl,
              },
            }));
            break;
          }
          case "interaction_annotation_clear":
            setAnnotations((prev) => {
              if (!ev.agent_id) return {};
              const next: Record<string, OverlayAnnotation> = {};
              for (const [id, item] of Object.entries(prev)) {
                if (item.agent_id !== ev.agent_id) {
                  next[id] = item;
                }
              }
              return next;
            });
            break;
          case "interaction_emergency_takeover":
            setInteractionState("paused_by_user");
            break;
        }
      },
      () => {},
    );

    void client
      .connect(wsUrl)
      .then(() => client.interactionStatus())
      .then((status) => {
        setEnabled(status.enabled);
        setMode(status.mode);
        setInteractionState(status.state);
      })
      .catch(() => {});

    return () => {
      client.disconnect();
    };
  }, [wsUrl]);

  // Prune expired annotations
  useEffect(() => {
    const timer = setInterval(() => {
      const now = Date.now();
      setAnnotations((prev) => {
        let changed = false;
        const next: Record<string, OverlayAnnotation> = {};
        for (const [id, ann] of Object.entries(prev)) {
          if (ann.expires_at_ms > now) {
            next[id] = ann;
          } else {
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, 200);
    return () => clearInterval(timer);
  }, []);

  const showAutopilotGlow =
    enabled && mode === "autopilot" && interactionState === "acting";

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        pointerEvents: "none",
        backgroundColor: "transparent",
        overflow: "hidden",
      }}
    >
      <style>{`
        @keyframes fero-overlay-edge-breathe {
          0%, 100% {
            opacity: 0.55;
          }
          50% {
            opacity: 0.95;
          }
        }
        @keyframes fero-overlay-arrow-bob {
          0%, 100% {
            transform: translateY(0px);
          }
          50% {
            transform: translateY(-6px);
          }
        }
      `}</style>

      {/* Subtle breathing screen-edge border glow in autopilot acting state */}
      {showAutopilotGlow && (
        <div
          aria-hidden="true"
          style={{
            position: "fixed",
            inset: 0,
            pointerEvents: "none",
            boxShadow:
              "inset 0 0 28px rgba(59, 130, 246, 0.42), inset 0 0 8px rgba(34, 211, 238, 0.35)",
            border: "1.5px solid rgba(59, 130, 246, 0.35)",
            animation: "fero-overlay-edge-breathe 2.2s ease-in-out infinite",
          }}
        />
      )}

      {/* Annotations */}
      {enabled &&
        Object.values(annotations).map((ann) => (
          <AnnotationLayerItem key={ann.id} ann={ann} />
        ))}

      {/* Active agent desktop cursors */}
      {enabled &&
        Object.values(cursors).map((cursor) => (
          <FeroCursor
            key={cursor.agent_id}
            variant="desktop"
            x={cursor.x}
            y={cursor.y}
            accentColor={cursor.color_hex || cursor.accent_color}
            displayName={cursor.display_name}
            agentLabel={cursor.agent_label}
            clicking={cursor.clicking}
            glowIntensity={cursor.state === "acting" ? 1.3 : 1}
          />
        ))}
    </div>
  );
}
