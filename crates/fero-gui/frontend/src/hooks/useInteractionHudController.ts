//! Controller hook for InteractionHudWindow managing isolated session, WS RPC, voice mic/TTS, and desktop actions.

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
  FeroRpcClient,
  type AgentIdentity,
  type InteractionConfig,
  type InteractionEvent,
  type InteractionMode,
  type InteractionState,
} from "../lib/rpcClient";
import { isTauriRuntime } from "../lib/tauriBridge";
import { useInteractionHudVoice } from "./useInteractionHudVoice";
import {
  readWsUrlFromQuery,
  statusMetaFor,
  type ConfirmState,
  type HudChatMessage,
} from "../components/interaction/hudUtils";

export function useInteractionHudController() {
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
  const stopHudMicRef = useRef<() => void>(() => {});
  const setVoiceConfigRef = useRef<(v: import("../lib/rpcClient").VoiceStatusSnapshot | null) => void>(() => {});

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
          setVoiceConfigRef.current(vStatus);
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
      stopHudMicRef.current();
      clientRef.current = null;
      client.disconnect();
    };
  }, [wsUrl, syncWindowExpanded]);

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

  const {
    voiceConfig,
    setVoiceConfig,
    micActive,
    micBands,
    stopHudMic,
    handleToggleHudMic,
  } = useInteractionHudVoice({
    clientRef,
    sessionIdRef,
    setDraft,
    setMessages,
    sendHudPrompt,
  });

  useEffect(() => {
    stopHudMicRef.current = stopHudMic;
    setVoiceConfigRef.current = setVoiceConfig;
  }, [stopHudMic, setVoiceConfig]);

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

  return {
    expanded,
    mode,
    interactionState,
    cursorSpeed,
    emergencyReason,
    confirmRequired,
    confirmProgressPct,
    confirmRemainingSecs,
    effectiveRoster,
    toolCount,
    messages,
    draft,
    setDraft,
    sending,
    hudThinkMode,
    voiceConfig,
    micActive,
    micBands,
    meta,
    chatEndRef,
    handleToggleExpand,
    handleModeSwitch,
    handleStopOrResume,
    handleConfirm,
    handleSpeedChange,
    handleToggleHudMic,
    handleSubmitChat,
    clearAnnotations: () =>
      void clientRef.current?.interactionClearAnnotations().catch(() => {}),
    releaseAgent: (agentId: string) =>
      void clientRef.current?.interactionReleaseAgent(agentId).catch(() => {}),
    setThinkLevel: (level: "off" | "low" | "medium" | "high" | "max") => {
      setHudThinkMode(level);
      const mapped = level === "max" ? "high" : level;
      void clientRef.current
        ?.call("thinking.set", { think_level: mapped })
        .catch(() => {});
    },
  };
}
