import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  ChevronDown,
  Eraser,
  Mic,
  MicOff,
  Play,
  Send,
  Square,
  X,
  XCircle,
} from "lucide-react";
import {
  FeroRpcClient,
  type AgentIdentity,
  type InteractionConfig,
  type InteractionEvent,
  type InteractionMode,
  type InteractionState,
  type VoiceStatusSnapshot,
} from "../lib/rpcClient";
import { isTauriRuntime } from "../lib/tauriBridge";
import {
  BrowserSpeechRecognizer,
  VoiceMicController,
  isStopOnlyCommand,
} from "../lib/voiceAudio";
import { FeroCursor } from "./FeroCursor";
import type { OrbMicBands } from "./FeroOrb";

interface HudChatMessage {
  id: string;
  role: "user" | "assistant" | "notice";
  text: string;
  streaming?: boolean;
}

interface ConfirmState {
  action_id: string;
  agent_id: string;
  summary: string;
  countdown_secs: number;
  received_at_ms: number;
}

function readWsUrlFromQuery(): string | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(window.location.search);
  const ws = params.get("ws")?.trim();
  return ws || null;
}

function statusMetaFor(
  state: InteractionState,
  mode: InteractionMode,
  agentCount: number,
): { label: string; accent: string; pulse: boolean } {
  const suffix = agentCount > 1 ? ` · ${agentCount} ajan` : "";
  switch (state) {
    case "paused_by_user":
      return { label: "Duraklatıldı", accent: "#f59e0b", pulse: false };
    case "awaiting_confirm":
      return { label: "Onay Bekleniyor", accent: "#f59e0b", pulse: true };
    case "acting":
      return { label: `Çalışıyor${suffix}`, accent: "#3b82f6", pulse: true };
    case "guiding":
      return { label: `Rehber${suffix}`, accent: "#22d3ee", pulse: true };
    case "inspecting":
      return { label: `İnceleniyor${suffix}`, accent: "#38bdf8", pulse: true };
    case "listening":
      return { label: "Dinliyor", accent: "#22d3ee", pulse: true };
    case "idle":
    default:
      if (mode === "autopilot") {
        return { label: `Otopilot${suffix}`, accent: "#3b82f6", pulse: false };
      }
      if (mode === "guide") {
        return { label: `Rehber${suffix}`, accent: "#22d3ee", pulse: false };
      }
      return { label: "Dinliyor", accent: "#64748b", pulse: false };
  }
}

export function InteractionHudWindow() {
  const wsUrl = useMemo(() => readWsUrlFromQuery(), []);
  const clientRef = useRef<FeroRpcClient | null>(null);

  const [mode, setMode] = useState<InteractionMode>("guide");
  const [interactionState, setInteractionState] =
    useState<InteractionState>("listening");
  const [holderAgentId, setHolderAgentId] = useState<string | null>(null);
  const [queuedAgents, setQueuedAgents] = useState<string[]>([]);
  const [roster, setRoster] = useState<AgentIdentity[]>([]);
  const [activeCursors, setActiveCursors] = useState<
    Record<string, { name: string; color: string; state: InteractionState }>
  >({});
  const [cursorSpeed, setCursorSpeed] = useState<number>(1.0);
  const [toolCount, setToolCount] = useState<number>(10);
  const [hudThinkMode, setHudThinkMode] = useState<
    "off" | "low" | "medium" | "high" | "max"
  >("medium");
  const [expanded, setExpanded] = useState(false);
  const [confirmRequired, setConfirmRequired] = useState<ConfirmState | null>(
    null,
  );
  const [confirmNowMs, setConfirmNowMs] = useState(() => Date.now());
  const [emergencyReason, setEmergencyReason] = useState<string | null>(null);

  // Integrated compact Companion chat & voice state
  const [sessionId, setSessionId] = useState<string | null>(null);
  const sessionIdRef = useRef<string | null>(null);
  const [messages, setMessages] = useState<HudChatMessage[]>([]);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const chatEndRef = useRef<HTMLDivElement | null>(null);

  const [voiceConfig, setVoiceConfig] = useState<VoiceStatusSnapshot | null>(
    null,
  );
  const [micActive, setMicActive] = useState(false);
  const [micBands, setMicBands] = useState<OrbMicBands>({
    rms: 0,
    bass: 0,
    mid: 0,
    high: 0,
  });
  const micRef = useRef<VoiceMicController | null>(null);
  const browserSttRef = useRef<BrowserSpeechRecognizer | null>(null);

  // Transparent background on outer document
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

  const syncWindowExpanded = useCallback((nextExpanded: boolean) => {
    setExpanded(nextExpanded);
    if (isTauriRuntime()) {
      void invoke("set_interaction_hud_expanded", {
        expanded: nextExpanded,
      }).catch(() => {});
    }
  }, []);

  const handleToggleExpand = useCallback(() => {
    syncWindowExpanded(!expanded);
  }, [expanded, syncWindowExpanded]);

  useEffect(() => {
    sessionIdRef.current = sessionId;
  }, [sessionId]);

  useEffect(() => {
    chatEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages.length, expanded]);

  const stopHudMic = useCallback(() => {
    micRef.current?.stopAll();
    micRef.current = null;
    browserSttRef.current?.stop();
    browserSttRef.current = null;
    setMicActive(false);
    setMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
  }, []);

  // Connect to workspace daemon WebSocket
  useEffect(() => {
    if (!wsUrl) return;
    const client = new FeroRpcClient(
      (env) => {
        const raw = env.event as Record<string, unknown>;
        const ev = env.event as unknown as InteractionEvent;
        if (!ev || typeof ev.type !== "string") return;

        switch (ev.type) {
          case "interaction_state_changed":
            setMode(ev.mode);
            setInteractionState(ev.state);
            if (ev.state !== "awaiting_confirm") {
              setConfirmRequired(null);
            }
            if (ev.state !== "paused_by_user") {
              setEmergencyReason(null);
            }
            break;
          case "interaction_lease_changed":
            setHolderAgentId(ev.holder_agent_id ?? null);
            setQueuedAgents(ev.queued_agents ?? []);
            break;
          case "interaction_roster_updated":
            setRoster(ev.agents ?? []);
            break;
          case "interaction_cursor_update":
            setActiveCursors((prev) => ({
              ...prev,
              [ev.agent_id]: {
                name: ev.display_name || ev.agent_label || ev.agent_id,
                color: ev.color_hex || ev.accent_color || "#22d3ee",
                state: ev.state,
              },
            }));
            break;
          case "interaction_confirm_required":
            setConfirmRequired({
              action_id: ev.action_id,
              agent_id: ev.agent_id,
              summary: ev.summary,
              countdown_secs: Math.max(1, ev.countdown_secs || 3),
              received_at_ms: Date.now(),
            });
            setConfirmNowMs(Date.now());
            setInteractionState("awaiting_confirm");
            syncWindowExpanded(true);
            break;
          case "interaction_emergency_takeover":
            setInteractionState("paused_by_user");
            setEmergencyReason(ev.reason);
            setConfirmRequired(null);
            break;
          default: {
            if (raw.type === "voice_mic_focus_changed") {
              const owner = String(raw.owner_window ?? "");
              if (owner && owner !== "interaction_hud") {
                stopHudMic();
              }
              break;
            }
            const activeSid = sessionIdRef.current;
            if (!activeSid || env.session_id !== activeSid) break;

            if (raw.type === "token_delta") {
              const delta = String(raw.delta ?? "");
              if (!delta) break;
              setMessages((prev) => {
                const last = prev[prev.length - 1];
                if (last && last.role === "assistant" && last.streaming) {
                  return [
                    ...prev.slice(0, -1),
                    { ...last, text: last.text + delta },
                  ];
                }
                return [
                  ...prev,
                  {
                    id: `asst-${Date.now()}`,
                    role: "assistant",
                    text: delta,
                    streaming: true,
                  },
                ];
              });
            } else if (raw.type === "message_completed") {
              const full = String(raw.content ?? "");
              setSending(false);
              setMessages((prev) => {
                const last = prev[prev.length - 1];
                if (last && last.role === "assistant" && last.streaming) {
                  return [
                    ...prev.slice(0, -1),
                    { ...last, text: full || last.text, streaming: false },
                  ];
                }
                if (!full.trim()) return prev;
                return [
                  ...prev,
                  {
                    id: `asst-${Date.now()}`,
                    role: "assistant",
                    text: full,
                    streaming: false,
                  },
                ];
              });
            } else if (raw.type === "error") {
              setSending(false);
              const msg = String(raw.message ?? "Hata oluştu");
              setMessages((prev) => [
                ...prev,
                { id: `err-${Date.now()}`, role: "notice", text: msg },
              ]);
            }
            break;
          }
        }
      },
      () => {},
    );
    clientRef.current = client;

    void client
      .connect(wsUrl)
      .then(async () => {
        const [status, fullCfg, vStatus, sessionsRes] = await Promise.all([
          client.interactionStatus().catch(() => null),
          client
            .call<{ interaction?: InteractionConfig }>("config.get")
            .catch(() => null),
          client.voiceStatus().catch(() => null),
          client
            .sessionList({ limit: 5, session_kind: { kind: "interaction_app" } })
            .catch(() => null),
        ]);
        if (status) {
          setMode(status.mode);
          setInteractionState(status.state);
          setHolderAgentId(status.holder_agent_id ?? null);
          setQueuedAgents(status.queued_agents ?? []);
          if (Array.isArray(status.roster)) {
            setRoster(status.roster);
          }
          if (typeof status.tool_count === "number") {
            setToolCount(status.tool_count);
          }
          if (status.config?.cursor_speed) {
            setCursorSpeed(status.config.cursor_speed);
          }
        }
        if (fullCfg?.interaction?.cursor_speed) {
          setCursorSpeed(fullCfg.interaction.cursor_speed);
        }
        if (vStatus) {
          setVoiceConfig(vStatus);
        }
        const existingSid = sessionsRes?.sessions?.[0]?.id;
        if (existingSid) {
          setSessionId(existingSid);
          const hist = await client
            .call<{ messages?: Array<{ role: string; content: string }> }>(
              "session.history",
              { session_id: existingSid },
            )
            .catch(() => null);
          if (hist?.messages?.length) {
            setMessages(
              hist.messages
                .filter((m) => m.role === "user" || m.role === "assistant")
                .slice(-20)
                .map((m, idx) => ({
                  id: `hist-${idx}`,
                  role: m.role === "user" ? "user" : "assistant",
                  text: m.content,
                })),
            );
          }
        } else {
          const created = await client
            .sessionCreate({
              profile: "safe",
              session_kind: { kind: "interaction_app" },
            })
            .catch(() => null);
          if (created?.session_id) {
            setSessionId(created.session_id);
          }
        }
      })
      .catch(() => {});

    return () => {
      stopHudMic();
      clientRef.current = null;
      client.disconnect();
    };
  }, [wsUrl, syncWindowExpanded, stopHudMic]);

  // Countdown ticker while confirmRequired is active
  useEffect(() => {
    if (!confirmRequired) return;
    const timer = setInterval(() => {
      setConfirmNowMs(Date.now());
    }, 80);
    return () => clearInterval(timer);
  }, [confirmRequired]);

  const effectiveRoster: AgentIdentity[] = useMemo(() => {
    if (roster.length > 0) return roster;
    const map = new Map<string, AgentIdentity>();
    for (const [id, info] of Object.entries(activeCursors)) {
      map.set(id, {
        agent_id: id,
        display_name: info.name,
        color_hex: info.color,
        state: info.state,
        queued: queuedAgents.includes(id),
      });
    }
    if (holderAgentId && !map.has(holderAgentId)) {
      map.set(holderAgentId, {
        agent_id: holderAgentId,
        display_name: holderAgentId,
        color_hex: "#22d3ee",
        state: interactionState,
        queued: false,
      });
    }
    return Array.from(map.values());
  }, [roster, activeCursors, holderAgentId, queuedAgents, interactionState]);

  const meta = statusMetaFor(
    interactionState,
    mode,
    Math.max(1, effectiveRoster.length),
  );

  const sendHudPrompt = useCallback(
    async (text: string, modality: "text" | "voice" = "text") => {
      const trimmed = text.trim();
      const client = clientRef.current;
      if (!trimmed || !client) return;
      let sid = sessionIdRef.current;
      if (!sid) {
        const created = await client
          .sessionCreate({
            profile: "safe",
            session_kind: { kind: "interaction_app" },
          })
          .catch(() => null);
        sid = created?.session_id ?? null;
        if (sid) setSessionId(sid);
      }
      if (!sid) return;
      setSending(true);
      setMessages((prev) => [
        ...prev,
        { id: `usr-${Date.now()}`, role: "user", text: trimmed },
      ]);
      try {
        await client.agentPrompt({
          session_id: sid,
          agent_id: "default",
          prompt: trimmed,
          modality,
        });
      } catch (err) {
        setSending(false);
        setMessages((prev) => [
          ...prev,
          {
            id: `err-${Date.now()}`,
            role: "notice",
            text: err instanceof Error ? err.message : String(err),
          },
        ]);
      }
    },
    [],
  );

  const handleSubmitChat = (e: FormEvent) => {
    e.preventDefault();
    const val = draft.trim();
    if (!val) return;
    setDraft("");
    void sendHudPrompt(val, "text");
  };

  const handleToggleHudMic = useCallback(async () => {
    if (micActive) {
      stopHudMic();
      return;
    }
    const client = clientRef.current;
    if (!client) return;
    await client.voiceSetMicOwner("interaction_hud").catch(() => {});

    const sttProvider = voiceConfig?.config?.stt?.provider ?? "browser";
    const stopWords = voiceConfig?.config?.barge_in_stop_words ?? [
      "dur",
      "sus",
      "kes",
      "bekle",
      "iptal",
      "stop",
    ];
    if (sttProvider === "browser") {
      const recognizer = new BrowserSpeechRecognizer();
      browserSttRef.current = recognizer;
      recognizer.start({
        language: voiceConfig?.config?.language ?? "tr",
        continuous: true,
        onInterim: (text) => setDraft(text),
        onFinal: (text) => {
          const clean = text.trim();
          setDraft("");
          if (!clean) return;
          if (isStopOnlyCommand(clean, stopWords)) {
            void client.interactionStop().catch(() => {});
            return;
          }
          void sendHudPrompt(clean, "voice");
        },
        onError: (msg) => {
          setMessages((prev) => [
            ...prev,
            { id: `mic-err-${Date.now()}`, role: "notice", text: msg },
          ]);
          stopHudMic();
        },
        onEnd: () => {
          setMicActive(false);
        },
      });
      setMicActive(true);
      return;
    }

    const controller = new VoiceMicController();
    micRef.current = controller;
    setMicActive(true);
    await controller.startHandsFreeVad({
      threshold: voiceConfig?.config?.vad_threshold ?? 0.018,
      silenceMs: Math.max(voiceConfig?.config?.vad_silence_ms ?? 1100, 900),
      minSpeechMs: 320,
      preRollMs: voiceConfig?.config?.stt?.pre_roll_ms ?? 450,
      deviceId: voiceConfig?.config?.input_device_id ?? null,
      onLevel: () => {},
      onAudioFrame: (bands) => setMicBands(bands),
      onSpeechStart: () => {},
      onUtteranceReady: async (clip) => {
        try {
          const res = await client.voiceTranscribe({
            audio_base64: clip.audioBase64,
            mime_type: clip.mimeType,
            filename: clip.filename,
            session_id: sessionIdRef.current ?? undefined,
          });
          if (res.ignored) return;
          const clean = (res.text ?? "").trim();
          if (!clean) return;
          if (isStopOnlyCommand(clean, stopWords)) {
            await client.interactionStop().catch(() => {});
            return;
          }
          await sendHudPrompt(clean, "voice");
        } catch (err) {
          setMessages((prev) => [
            ...prev,
            {
              id: `stt-err-${Date.now()}`,
              role: "notice",
              text: err instanceof Error ? err.message : String(err),
            },
          ]);
        }
      },
      onError: (msg) => {
        setMessages((prev) => [
          ...prev,
          { id: `mic-err-${Date.now()}`, role: "notice", text: msg },
        ]);
        stopHudMic();
      },
    });
  }, [micActive, sendHudPrompt, stopHudMic, voiceConfig]);

  const handleStopOrResume = (e: React.MouseEvent) => {
    e.stopPropagation();
    const client = clientRef.current;
    if (!client) return;
    if (interactionState === "paused_by_user") {
      void client.interactionResume().catch(() => {});
    } else {
      void client.interactionStop().catch(() => {});
    }
  };

  const handleModeSwitch = (nextMode: InteractionMode) => {
    setMode(nextMode);
    void clientRef.current?.interactionSetMode(nextMode).catch(() => {});
  };

  const handleConfirm = (approved: boolean) => {
    if (!confirmRequired || !clientRef.current) return;
    const actionId = confirmRequired.action_id;
    setConfirmRequired(null);
    void clientRef.current.interactionConfirm(actionId, approved).catch(() => {});
  };

  const handleSpeedChange = (val: number) => {
    setCursorSpeed(val);
    void clientRef.current
      ?.call("config.update", {
        scope: "project",
        interaction: { cursor_speed: val },
      })
      .catch(() => {});
  };

  const confirmTotalMs = (confirmRequired?.countdown_secs ?? 3) * 1000;
  const confirmElapsedMs = confirmRequired
    ? Math.max(0, confirmNowMs - confirmRequired.received_at_ms)
    : 0;
  const confirmProgressPct = confirmRequired
    ? Math.max(0, Math.min(100, 100 - (confirmElapsedMs / confirmTotalMs) * 100))
    : 0;
  const confirmRemainingSecs = confirmRequired
    ? Math.max(0, Math.ceil((confirmTotalMs - confirmElapsedMs) / 1000))
    : 0;

  return (
    <div
      style={{
        width: "100vw",
        height: "100vh",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        paddingTop: 6,
        backgroundColor: "transparent",
        pointerEvents: "none",
        userSelect: "none",
      }}
    >
      <style>{`
        @keyframes fero-hud-aura-breathe {
          0%, 100% {
            transform: scale(0.95);
            opacity: 0.72;
          }
          50% {
            transform: scale(1.12);
            opacity: 1;
          }
        }
      `}</style>

      {/* Top-Center Skydive Pill */}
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

      {/* Expandable Compact Integrated Companion Drawer */}
      {expanded && (
        <div
          style={{
            pointerEvents: "auto",
            marginTop: 8,
            width: 416,
            maxHeight: 472,
            padding: 12,
            borderRadius: 14,
            backgroundColor: "rgba(9, 13, 24, 0.94)",
            backdropFilter: "blur(18px)",
            border: "1px solid rgba(148, 163, 184, 0.22)",
            boxShadow: "0 18px 40px rgba(0, 0, 0, 0.65)",
            color: "#e2e8f0",
            display: "flex",
            flexDirection: "column",
            gap: 9,
            overflow: "hidden",
          }}
        >
          {/* Confirm Destructive Action Panel */}
          {confirmRequired && (
            <div
              style={{
                padding: 10,
                borderRadius: 10,
                backgroundColor: "rgba(245, 158, 11, 0.12)",
                border: "1px solid rgba(245, 158, 11, 0.45)",
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  fontSize: 11.5,
                  fontWeight: 600,
                  color: "#fcd34d",
                }}
              >
                <span>Onay Gerekiyor ({confirmRequired.agent_id})</span>
                <span className="mono">{confirmRemainingSecs}s</span>
              </div>
              <div style={{ fontSize: 12, color: "#f8fafc", lineHeight: 1.35 }}>
                {confirmRequired.summary}
              </div>
              {/* 3-second animated countdown bar */}
              <div
                style={{
                  height: 4,
                  width: "100%",
                  borderRadius: 9999,
                  backgroundColor: "rgba(255, 255, 255, 0.12)",
                  overflow: "hidden",
                }}
              >
                <div
                  style={{
                    height: "100%",
                    width: `${confirmProgressPct}%`,
                    backgroundColor: "#f59e0b",
                    transition: "width 80ms linear",
                  }}
                />
              </div>
              <div style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
                <button
                  type="button"
                  onClick={() => handleConfirm(false)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    padding: "4px 10px",
                    borderRadius: 7,
                    fontSize: 11.5,
                    fontWeight: 600,
                    backgroundColor: "rgba(239, 68, 68, 0.2)",
                    border: "1px solid rgba(239, 68, 68, 0.45)",
                    color: "#fca5a5",
                    cursor: "pointer",
                  }}
                >
                  <X size={12} />
                  İptal
                </button>
                <button
                  type="button"
                  onClick={() => handleConfirm(true)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    padding: "4px 10px",
                    borderRadius: 7,
                    fontSize: 11.5,
                    fontWeight: 600,
                    backgroundColor: "rgba(34, 197, 94, 0.22)",
                    border: "1px solid rgba(34, 197, 94, 0.5)",
                    color: "#86efac",
                    cursor: "pointer",
                  }}
                >
                  <Check size={12} />
                  Hemen Onayla
                </button>
              </div>
            </div>
          )}

          {emergencyReason && (
            <div
              style={{
                padding: "6px 8px",
                borderRadius: 8,
                backgroundColor: "rgba(245, 158, 11, 0.12)",
                border: "1px solid rgba(245, 158, 11, 0.35)",
                color: "#fcd34d",
                fontSize: 11,
              }}
            >
              {emergencyReason}
            </div>
          )}

          {/* Rehber <-> Otopilot Mode Toggle */}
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
                  setHudThinkMode(val);
                  const mapped = val === "max" ? "high" : val;
                  void clientRef.current
                    ?.call("thinking.set", { think_level: mapped })
                    .catch(() => {});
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
              onClick={() =>
                void clientRef.current
                  ?.interactionClearAnnotations()
                  .catch(() => {})
              }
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

          {/* Aktif Ajan Kadrosu */}
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 5,
              paddingTop: 6,
              borderTop: "1px solid rgba(148, 163, 184, 0.14)",
            }}
          >
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                fontSize: 10.5,
                fontWeight: 600,
                color: "#94a3b8",
                textTransform: "uppercase",
                letterSpacing: "0.04em",
              }}
            >
              <span>Aktif Ajan Kadrosu</span>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <span
                  className="mono"
                  style={{
                    fontSize: 9.5,
                    padding: "1px 6px",
                    borderRadius: 9999,
                    backgroundColor:
                      toolCount > 0
                        ? "rgba(34, 211, 238, 0.14)"
                        : "rgba(239, 68, 68, 0.18)",
                    border:
                      toolCount > 0
                        ? "1px solid rgba(34, 211, 238, 0.35)"
                        : "1px solid rgba(239, 68, 68, 0.4)",
                    color: toolCount > 0 ? "#67e8f9" : "#fca5a5",
                    textTransform: "none",
                    letterSpacing: 0,
                  }}
                >
                  UIA · {toolCount} araç hazır
                </span>
                <span className="mono">{effectiveRoster.length}</span>
              </span>
            </div>
            {effectiveRoster.length === 0 ? (
              <div style={{ fontSize: 11, color: "rgba(148, 163, 184, 0.72)" }}>
                Henüz aktif ajan yok — aşağıdan görev verin.
              </div>
            ) : (
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {effectiveRoster.map((agent) => (
                  <div
                    key={agent.agent_id}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      padding: "3px 8px",
                      borderRadius: 9999,
                      backgroundColor: "rgba(15, 23, 42, 0.85)",
                      border: `1px solid ${agent.color_hex}55`,
                      fontSize: 11,
                    }}
                  >
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: "50%",
                        backgroundColor: agent.color_hex,
                        boxShadow: `0 0 7px ${agent.color_hex}`,
                      }}
                    />
                    <span style={{ fontWeight: 600, color: "#f8fafc" }}>
                      {agent.display_name}
                    </span>
                    <span style={{ color: "#94a3b8", fontSize: 10 }}>
                      {agent.queued ? "Sırada" : agent.state}
                    </span>
                    <button
                      type="button"
                      title="Ajanı serbest bırak"
                      onClick={() =>
                        void clientRef.current
                          ?.interactionReleaseAgent(agent.agent_id)
                          .catch(() => {})
                      }
                      style={{
                        background: "none",
                        border: "none",
                        padding: 0,
                        color: "#94a3b8",
                        cursor: "pointer",
                        display: "inline-flex",
                      }}
                    >
                      <XCircle size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* Kompakt İzole Sohbet Akışı + Mini FeroOrb */}
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 6,
              paddingTop: 6,
              borderTop: "1px solid rgba(148, 163, 184, 0.14)",
              minHeight: 0,
              flex: 1,
            }}
          >
            <div
              style={{
                flex: 1,
                minHeight: 110,
                maxHeight: 190,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 6,
                paddingRight: 2,
              }}
            >
              {messages.length === 0 ? (
                <div
                  style={{
                    fontSize: 11.5,
                    color: "rgba(148, 163, 184, 0.72)",
                    padding: "8px 4px",
                  }}
                >
                  İzole FeroInteraction oturumu hazır. Komut yazın veya mikrofonla konuşun.
                </div>
              ) : (
                messages.map((m) => (
                  <div
                    key={m.id}
                    style={{
                      alignSelf: m.role === "user" ? "flex-end" : "flex-start",
                      maxWidth: "88%",
                      padding: "6px 9px",
                      borderRadius: 10,
                      fontSize: 11.5,
                      lineHeight: 1.4,
                      backgroundColor:
                        m.role === "user"
                          ? "rgba(37, 99, 235, 0.28)"
                          : m.role === "notice"
                            ? "rgba(245, 158, 11, 0.14)"
                            : "rgba(15, 23, 42, 0.88)",
                      border:
                        m.role === "user"
                          ? "1px solid rgba(59, 130, 246, 0.4)"
                          : "1px solid rgba(148, 163, 184, 0.18)",
                      color: m.role === "notice" ? "#fcd34d" : "#f1f5f9",
                      whiteSpace: "pre-wrap",
                    }}
                  >
                    {m.text}
                  </div>
                ))
              )}
              <div ref={chatEndRef} />
            </div>

            <form
              onSubmit={handleSubmitChat}
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
              }}
            >
              <button
                type="button"
                title={micActive ? "Mikrofonu Kapat" : "Sesli Komut"}
                onClick={() => void handleToggleHudMic()}
                style={{
                  position: "relative",
                  width: 32,
                  height: 32,
                  borderRadius: "9999px",
                  border: micActive
                    ? "1px solid rgba(34, 211, 238, 0.65)"
                    : "1px solid rgba(148, 163, 184, 0.25)",
                  backgroundColor: micActive
                    ? "rgba(34, 211, 238, 0.16)"
                    : "rgba(15, 23, 42, 0.9)",
                  color: micActive ? "#22d3ee" : "#94a3b8",
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  cursor: "pointer",
                  flexShrink: 0,
                  overflow: "hidden",
                }}
              >
                {micActive ? (
                  <span
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                      width: 28,
                      height: 28,
                      borderRadius: "9999px",
                      boxShadow: `0 0 ${Math.round(6 + micBands.rms * 24)}px rgba(34, 211, 238, 0.85)`,
                    }}
                  >
                    <Mic size={13} />
                  </span>
                ) : voiceConfig?.active ? (
                  <Mic size={13} />
                ) : (
                  <MicOff size={13} />
                )}
              </button>
              <input
                type="text"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                placeholder="Masaüstü görevi yaz..."
                style={{
                  flex: 1,
                  height: 32,
                  padding: "0 10px",
                  borderRadius: 9,
                  backgroundColor: "rgba(15, 23, 42, 0.9)",
                  border: "1px solid rgba(148, 163, 184, 0.22)",
                  color: "#f8fafc",
                  fontSize: 12,
                  outline: "none",
                }}
              />
              <button
                type="submit"
                disabled={sending || !draft.trim()}
                style={{
                  width: 32,
                  height: 32,
                  borderRadius: 9,
                  border: "1px solid rgba(59, 130, 246, 0.45)",
                  backgroundColor: "rgba(37, 99, 235, 0.3)",
                  color: "#93c5fd",
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  cursor: sending || !draft.trim() ? "not-allowed" : "pointer",
                  opacity: sending || !draft.trim() ? 0.5 : 1,
                  flexShrink: 0,
                }}
              >
                <Send size={13} />
              </button>
            </form>
          </div>
        </div>
      )}
    </div>
  );
}
