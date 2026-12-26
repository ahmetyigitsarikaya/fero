import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Minimize2, Pin, PinOff, RotateCcw, X } from "lucide-react";
import type { EventEnvelope } from "../lib/protocol";
import {
  FeroRpcClient,
  type ConnectionState,
  type SessionKind,
} from "../lib/rpcClient";
import { isTauriRuntime } from "../lib/tauriBridge";

export interface IntegrationAppContext {
  client: FeroRpcClient | null;
  connectionState: ConnectionState;
  sessionId: string | null;
  wsUrl: string | null;
  subscribeEvents: (handler: (env: EventEnvelope) => void) => () => void;
  resetSession: () => Promise<void>;
}

export interface IntegrationAppShellProps {
  title: string;
  subtitle?: string;
  sessionKind: SessionKind;
  wsUrl?: string | null;
  accentColor?: string;
  onMinimizeToHud?: () => void;
  onClose?: () => void;
  renderHeaderExtra?: () => ReactNode;
  children: (ctx: IntegrationAppContext) => ReactNode;
}

function readWsUrlFromQuery(): string | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(window.location.search);
  const ws = params.get("ws")?.trim();
  return ws || null;
}

export function IntegrationAppShell({
  title,
  subtitle,
  sessionKind,
  wsUrl: propWsUrl,
  accentColor = "#3b82f6",
  onMinimizeToHud,
  onClose,
  renderHeaderExtra,
  children,
}: IntegrationAppShellProps) {
  const wsUrl = useMemo(
    () => propWsUrl?.trim() || readWsUrlFromQuery(),
    [propWsUrl],
  );
  const clientRef = useRef<FeroRpcClient | null>(null);
  const subscribersRef = useRef(new Set<(env: EventEnvelope) => void>());

  const [connectionState, setConnectionState] =
    useState<ConnectionState>("disconnected");
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [alwaysOnTop, setAlwaysOnTop] = useState<boolean>(true);
  const [sessionError, setSessionError] = useState<string | null>(null);

  const subscribeEvents = useCallback(
    (handler: (env: EventEnvelope) => void) => {
      subscribersRef.current.add(handler);
      return () => {
        subscribersRef.current.delete(handler);
      };
    },
    [],
  );

  const ensureScopedSession = useCallback(
    async (client: FeroRpcClient, forceNew = false): Promise<string | null> => {
      try {
        if (!forceNew) {
          const listRes = await client
            .sessionList({ limit: 20, session_kind: sessionKind })
            .catch(() => null);
          const existing = listRes?.sessions?.find((s) =>
            s.status ? s.status.toLowerCase() !== "closed" : true,
          );
          if (existing?.id) {
            setSessionId(existing.id);
            setSessionError(null);
            return existing.id;
          }
        }
        const created = await client.sessionCreate({
          session_kind: sessionKind,
        });
        setSessionId(created.session_id);
        setSessionError(null);
        return created.session_id;
      } catch (err) {
        setSessionError(
          err instanceof Error
            ? err.message
            : "İzole oturum başlatılamadı.",
        );
        return null;
      }
    },
    [sessionKind],
  );

  const resetSession = useCallback(async () => {
    const client = clientRef.current;
    if (!client) return;
    await ensureScopedSession(client, true);
  }, [ensureScopedSession]);

  useEffect(() => {
    if (!wsUrl) return;
    const client = new FeroRpcClient(
      (env) => {
        for (const sub of subscribersRef.current) {
          sub(env);
        }
      },
      (nextState) => {
        setConnectionState(nextState);
      },
    );
    clientRef.current = client;

    void client
      .connect(wsUrl)
      .then(() => ensureScopedSession(client, false))
      .catch((err) => {
        setSessionError(
          err instanceof Error ? err.message : "Daemon bağlantısı kurulamadı.",
        );
      });

    return () => {
      clientRef.current = null;
      client.disconnect();
    };
  }, [wsUrl, ensureScopedSession]);

  const handleToggleAlwaysOnTop = useCallback(async () => {
    const next = !alwaysOnTop;
    setAlwaysOnTop(next);
    if (isTauriRuntime()) {
      try {
        await getCurrentWindow().setAlwaysOnTop(next);
      } catch {
        // Ignore if window capability restricts alwaysOnTop
      }
    }
  }, [alwaysOnTop]);

  const handleMinimizeToHud = useCallback(() => {
    if (onMinimizeToHud) {
      onMinimizeToHud();
      return;
    }
    if (isTauriRuntime()) {
      void invoke("minimize_interaction_to_hud", {
        wsUrl: wsUrl ?? undefined,
      }).catch(() => {});
    }
  }, [onMinimizeToHud, wsUrl]);

  const handleClose = useCallback(() => {
    if (onClose) {
      onClose();
      return;
    }
    if (isTauriRuntime()) {
      void getCurrentWindow()
        .close()
        .catch(() => {});
    }
  }, [onClose]);

  const statusColor =
    connectionState === "connected"
      ? "#22c55e"
      : connectionState === "connecting"
        ? "#f59e0b"
        : "#ef4444";

  return (
    <div
      style={{
        width: "100vw",
        height: "100vh",
        display: "flex",
        flexDirection: "column",
        backgroundColor: "#090d18",
        color: "#e2e8f0",
        border: `1px solid ${accentColor}38`,
        borderRadius: 12,
        overflow: "hidden",
        boxSizing: "border-box",
      }}
    >
      {/* Frameless Draggable Header */}
      <header
        data-tauri-drag-region
        style={{
          height: 44,
          minHeight: 44,
          padding: "0 10px 0 12px",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          backgroundColor: "rgba(15, 23, 42, 0.92)",
          borderBottom: "1px solid rgba(148, 163, 184, 0.16)",
          userSelect: "none",
          cursor: "grab",
        }}
      >
        <div
          data-tauri-drag-region
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            minWidth: 0,
            flex: 1,
          }}
        >
          <span
            style={{
              width: 8,
              height: 8,
              borderRadius: "50%",
              backgroundColor: accentColor,
              boxShadow: `0 0 10px ${accentColor}`,
              flexShrink: 0,
            }}
          />
          <div
            data-tauri-drag-region
            style={{
              display: "flex",
              flexDirection: "column",
              minWidth: 0,
            }}
          >
            <span
              data-tauri-drag-region
              style={{
                fontSize: 12.5,
                fontWeight: 600,
                color: "#f8fafc",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {title}
            </span>
            {subtitle && (
              <span
                data-tauri-drag-region
                style={{
                  fontSize: 10,
                  color: "#94a3b8",
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {subtitle}
              </span>
            )}
          </div>
          <span
            title={`Bağlantı: ${connectionState}`}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              padding: "2px 7px",
              borderRadius: 9999,
              fontSize: 10,
              fontWeight: 600,
              backgroundColor: "rgba(15, 23, 42, 0.8)",
              border: "1px solid rgba(148, 163, 184, 0.2)",
              color: "#cbd5e1",
              flexShrink: 0,
            }}
          >
            <span
              style={{
                width: 6,
                height: 6,
                borderRadius: "50%",
                backgroundColor: statusColor,
              }}
            />
            {connectionState === "connected"
              ? "Bağlı"
              : connectionState === "connecting"
                ? "Bağlanıyor"
                : "Çevrimdışı"}
          </span>
        </div>

        {/* Non-draggable window controls */}
        <div
          onMouseDown={(e) => e.stopPropagation()}
          style={{
            display: "flex",
            alignItems: "center",
            gap: 4,
            flexShrink: 0,
          }}
        >
          {renderHeaderExtra?.()}

          <button
            type="button"
            title="Yeni İzole Oturum"
            aria-label="Yeni İzole Oturum"
            onClick={() => void resetSession()}
            style={{
              width: 26,
              height: 26,
              borderRadius: 7,
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              border: "1px solid rgba(148, 163, 184, 0.2)",
              backgroundColor: "rgba(30, 41, 59, 0.65)",
              color: "#cbd5e1",
              cursor: "pointer",
            }}
          >
            <RotateCcw size={12} />
          </button>

          <button
            type="button"
            title={alwaysOnTop ? "Üstte Sabitlemeyi Kaldır" : "Her Zaman Üstte"}
            aria-label="Her Zaman Üstte"
            aria-pressed={alwaysOnTop}
            onClick={() => void handleToggleAlwaysOnTop()}
            style={{
              width: 26,
              height: 26,
              borderRadius: 7,
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              border: alwaysOnTop
                ? `1px solid ${accentColor}77`
                : "1px solid rgba(148, 163, 184, 0.2)",
              backgroundColor: alwaysOnTop
                ? `${accentColor}26`
                : "rgba(30, 41, 59, 0.65)",
              color: alwaysOnTop ? "#93c5fd" : "#94a3b8",
              cursor: "pointer",
            }}
          >
            {alwaysOnTop ? <Pin size={12} /> : <PinOff size={12} />}
          </button>

          <button
            type="button"
            title="HUD'a Küçült"
            aria-label="HUD'a Küçült"
            onClick={handleMinimizeToHud}
            style={{
              width: 26,
              height: 26,
              borderRadius: 7,
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              border: "1px solid rgba(148, 163, 184, 0.2)",
              backgroundColor: "rgba(30, 41, 59, 0.65)",
              color: "#cbd5e1",
              cursor: "pointer",
            }}
          >
            <Minimize2 size={12} />
          </button>

          <button
            type="button"
            title="Kapat"
            aria-label="Kapat"
            onClick={handleClose}
            style={{
              width: 26,
              height: 26,
              borderRadius: 7,
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              border: "1px solid rgba(239, 68, 68, 0.35)",
              backgroundColor: "rgba(220, 38, 38, 0.16)",
              color: "#fca5a5",
              cursor: "pointer",
            }}
          >
            <X size={13} />
          </button>
        </div>
      </header>

      {sessionError && (
        <div
          role="alert"
          style={{
            padding: "6px 12px",
            fontSize: 11,
            backgroundColor: "rgba(239, 68, 68, 0.16)",
            borderBottom: "1px solid rgba(239, 68, 68, 0.35)",
            color: "#fca5a5",
          }}
        >
          {sessionError}
        </div>
      )}

      {/* Body */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          display: "flex",
          flexDirection: "column",
        }}
      >
        {children({
          client: clientRef.current,
          connectionState,
          sessionId,
          wsUrl,
          subscribeEvents,
          resetSession,
        })}
      </div>
    </div>
  );
}
