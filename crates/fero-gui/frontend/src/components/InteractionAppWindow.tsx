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
  Eraser,
  Mic,
  MicOff,
  Play,
  Send,
  Square,
  Volume2,
  XCircle,
} from "lucide-react";
import type { DaemonEvent, EventEnvelope } from "../lib/protocol";
import type {
  AgentIdentity,
  FeroRpcClient,
  InteractionConfig,
  InteractionEvent,
  InteractionMode,
  InteractionState,
  SessionKind,
  VoiceEvent,
  VoiceStatusSnapshot,
} from "../lib/rpcClient";
import { isTauriRuntime } from "../lib/tauriBridge";
import {
  BrowserSpeechRecognizer,
  BrowserSpeechSynthesizer,
  VoiceAudioQueuePlayer,
  VoiceMicController,
  isStopOnlyCommand,
} from "../lib/voiceAudio";
import type { VoicePhase } from "../store/useFeroStore";
import { FeroOrb, type OrbMicBands } from "./FeroOrb";
import {
  IntegrationAppShell,
  type IntegrationAppContext,
} from "./IntegrationAppShell";

const INTERACTION_APP_SESSION_KIND: SessionKind = { kind: "interaction_app" };

interface CompanionChatMessage {
  id: string;
  role: "user" | "assistant" | "notice";
  text: string;
  streaming?: boolean;
}

const SESSION_SCOPED_EVENTS = new Set([
  "agent_state_changed",
  "token_delta",
  "reasoning_delta",
  "user_message",
  "message_completed",
  "tool_call_started",
  "tool_call_finished",
  "error",
]);

function InteractionAppBody({ ctx }: { ctx: IntegrationAppContext }) {
  const { client, connectionState, sessionId, wsUrl, subscribeEvents } = ctx;

  // Interaction state
  const [mode, setMode] = useState<InteractionMode>("guide");
  const [interactionState, setInteractionState] =
    useState<InteractionState>("listening");
  const [cursorSpeed, setCursorSpeed] = useState<number>(1.0);
  const [roster, setRoster] = useState<AgentIdentity[]>([]);
  const [holderAgentId, setHolderAgentId] = useState<string | null>(null);
  const [queuedAgents, setQueuedAgents] = useState<string[]>([]);
  const [fallbackCursors, setFallbackCursors] = useState<
    Record<string, AgentIdentity>
  >({});

  // Isolated chat stream
  const [messages, setMessages] = useState<CompanionChatMessage[]>([]);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const chatScrollRef = useRef<HTMLDivElement | null>(null);

  // Voice Chat v2 state
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusSnapshot | null>(
    null,
  );
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [voiceMuted, setVoiceMuted] = useState(false);
  const [voiceBands, setVoiceBands] = useState<OrbMicBands>({
    rms: 0,
    bass: 0,
    mid: 0,
    high: 0,
  });
  const [voiceTtsLevel, setVoiceTtsLevel] = useState(0);
  const [voiceInterim, setVoiceInterim] = useState("");
  const [voiceLastSpoken, setVoiceLastSpoken] = useState("");
  const [voiceError, setVoiceError] = useState<string | null>(null);
  const [micActive, setMicActive] = useState(false);
  const [orbOpen, setOrbOpen] = useState(true);

  const micRef = useRef<VoiceMicController | null>(null);
  const speechRecRef = useRef<BrowserSpeechRecognizer | null>(null);
  const synthRef = useRef<BrowserSpeechSynthesizer | null>(null);
  const playerRef = useRef<VoiceAudioQueuePlayer | null>(null);
  const voiceStatusRef = useRef(voiceStatus);
  const voicePhaseRef = useRef(voicePhase);
  const sessionIdRef = useRef(sessionId);
  const clientRef = useRef<FeroRpcClient | null>(client);

  useEffect(() => {
    voiceStatusRef.current = voiceStatus;
  }, [voiceStatus]);

  useEffect(() => {
    voicePhaseRef.current = voicePhase;
  }, [voicePhase]);

  useEffect(() => {
    sessionIdRef.current = sessionId;
  }, [sessionId]);

  useEffect(() => {
    clientRef.current = client;
  }, [client]);

  // Clear messages when isolated sessionId changes
  useEffect(() => {
    setMessages([]);
  }, [sessionId]);

  // Auto-scroll isolated chat
  useEffect(() => {
    const el = chatScrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [messages]);

  // Initialize Voice Chat v2 audio helpers
  useEffect(() => {
    const mic = new VoiceMicController();
    const rec = new BrowserSpeechRecognizer();
    const synth = new BrowserSpeechSynthesizer();
    const player = new VoiceAudioQueuePlayer({
      onIdle: () => {
        setVoicePhase((prev) => (prev === "speaking" ? "idle" : prev));
      },
      onError: (msg) => {
        setVoiceError(msg);
        setVoicePhase("idle");
      },
    });
    micRef.current = mic;
    speechRecRef.current = rec;
    synthRef.current = synth;
    playerRef.current = player;

    return () => {
      mic.stopAll();
      rec.abort();
      synth.stop();
      player.stopAll();
    };
  }, []);

  // Poll TTS level while speaking
  useEffect(() => {
    if (voicePhase !== "speaking") {
      setVoiceTtsLevel(0);
      return;
    }
    const timer = setInterval(() => {
      setVoiceTtsLevel(
        playerRef.current?.isPlaying
          ? playerRef.current.getOutputLevel()
          : 0.4,
      );
    }, 60);
    return () => clearInterval(timer);
  }, [voicePhase]);

  const stopLocalMic = useCallback(() => {
    micRef.current?.stopAll();
    speechRecRef.current?.stop();
    setMicActive(false);
    setVoiceBands({ rms: 0, bass: 0, mid: 0, high: 0 });
    setVoicePhase((prev) => (prev === "listening" ? "idle" : prev));
  }, []);

  const sendPrompt = useCallback(
    async (text: string, modality: "text" | "voice" = "text") => {
      const trimmed = text.trim();
      const activeClient = clientRef.current;
      const activeSess = sessionIdRef.current;
      if (!trimmed || !activeClient || !activeSess) return;

      setSending(true);
      setMessages((prev) => [
        ...prev,
        { id: `u-${Date.now()}-${Math.random()}`, role: "user", text: trimmed },
      ]);

      try {
        await activeClient.agentPrompt({
          session_id: activeSess,
          agent_id: "default",
          prompt: trimmed,
          modality,
        });
      } catch (err) {
        setMessages((prev) => [
          ...prev,
          {
            id: `n-${Date.now()}`,
            role: "notice",
            text:
              err instanceof Error
                ? err.message
                : "İstek gönderilemedi.",
          },
        ]);
      } finally {
        setSending(false);
      }
    },
    [],
  );

  const handleVoiceInterrupt = useCallback((reason: string, stopOnly: boolean) => {
    playerRef.current?.stopAll();
    synthRef.current?.stop();
    setVoicePhase("interrupted");
    const activeClient = clientRef.current;
    const activeSess = sessionIdRef.current;
    if (activeClient && activeSess) {
      void activeClient
        .voiceInterrupt({ session_id: activeSess, reason, stop_only: stopOnly })
        .catch(() => {});
    }
  }, []);

  const deliverVoiceTranscript = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      setVoiceInterim("");
      if (!trimmed) return;
      const stopWords = voiceStatusRef.current?.config.barge_in_stop_words ?? [
        "dur",
        "sus",
        "kes",
        "bekle",
        "iptal",
        "stop",
      ];
      if (isStopOnlyCommand(trimmed, stopWords)) {
        handleVoiceInterrupt("stop_command", true);
        return;
      }
      await sendPrompt(trimmed, "voice");
    },
    [handleVoiceInterrupt, sendPrompt],
  );

  const startCompanionMic = useCallback(async () => {
    const activeClient = clientRef.current;
    const st = voiceStatusRef.current;
    if (!activeClient || !st?.active) {
      setVoiceError("Sesli iletişim aktif değil (Ayarlar → Voice).");
      return;
    }

    // Claim mic focus for interaction_app so Main IDE pauses its mic
    void activeClient.voiceSetMicOwner("interaction_app").catch(() => {});

    setVoiceMuted(false);
    setVoiceError(null);
    setVoiceInterim("");
    setVoicePhase("listening");

    if (st.config.stt.provider === "browser") {
      setMicActive(true);
      speechRecRef.current?.start({
        language: st.config.language,
        continuous: true,
        onInterim: (interim) => {
          setVoiceInterim(interim);
          if (st.config.barge_in && voicePhaseRef.current === "speaking") {
            handleVoiceInterrupt("barge_in", false);
          }
        },
        onFinal: (finalText) => {
          setVoiceInterim("");
          if (st.config.barge_in && voicePhaseRef.current === "speaking") {
            handleVoiceInterrupt("barge_in", false);
          }
          void deliverVoiceTranscript(finalText);
        },
        onError: (msg) => {
          setMicActive(false);
          setVoiceError(msg);
          setVoicePhase("idle");
        },
        onEnd: () => {
          setMicActive(false);
          setVoicePhase((prev) => (prev === "listening" ? "idle" : prev));
        },
      });
      return;
    }

    try {
      setMicActive(true);
      await micRef.current?.startHandsFreeVad({
        threshold: st.config.vad_threshold,
        silenceMs: Math.max(st.config.vad_silence_ms, 900),
        minSpeechMs: 320,
        preRollMs: st.config.stt.pre_roll_ms ?? 450,
        deviceId: st.config.input_device_id ?? null,
        bargeIn: st.config.barge_in,
        bargeInMinSpeechMs: st.config.barge_in_min_speech_ms ?? 260,
        isTtsPlaying: () =>
          voicePhaseRef.current === "speaking" ||
          (playerRef.current?.isPlaying ?? false),
        getTtsLevel: () => playerRef.current?.getOutputLevel() ?? 0,
        onLevel: () => {},
        onAudioFrame: (bands) => {
          setVoiceBands({
            rms: bands.rms,
            bass: bands.bass,
            mid: bands.mid,
            high: bands.high,
          });
        },
        onBargeIn: () => {
          handleVoiceInterrupt("barge_in", false);
        },
        onSpeechStart: () => {
          setVoicePhase("listening");
        },
        onUtteranceReady: async (clip) => {
          if (!clientRef.current) return;
          setVoicePhase("transcribing");
          try {
            const res = await clientRef.current.voiceTranscribe({
              audio_base64: clip.audioBase64,
              mime_type: clip.mimeType,
              filename: clip.filename,
              session_id: sessionIdRef.current ?? undefined,
              context_hint:
                voiceStatusRef.current?.config.stt.domain_vocabulary?.join(
                  ", ",
                ) || undefined,
            });
            setVoicePhase("listening");
            if (!res.ignored) {
              await deliverVoiceTranscript(res.text);
            }
          } catch (err) {
            setVoiceError(
              err instanceof Error ? err.message : "Ses çözümlenemedi.",
            );
            setVoicePhase("listening");
          }
        },
        onError: (msg) => {
          setMicActive(false);
          setVoiceError(msg);
          setVoicePhase("idle");
        },
      });
    } catch (err) {
      setMicActive(false);
      setVoiceError(
        err instanceof Error ? err.message : "Mikrofon başlatılamadı.",
      );
      setVoicePhase("idle");
    }
  }, [deliverVoiceTranscript, handleVoiceInterrupt]);

  // Initial status fetch when connected
  useEffect(() => {
    if (!client || connectionState !== "connected") return;
    void Promise.all([
      client.interactionStatus().catch(() => null),
      client.voiceStatus().catch(() => null),
      client
        .call<{ interaction?: InteractionConfig }>("config.get")
        .catch(() => null),
    ]).then(([iStatus, vStatus, cfg]) => {
      if (iStatus) {
        setMode(iStatus.mode);
        setInteractionState(iStatus.state);
        setHolderAgentId(iStatus.holder_agent_id ?? null);
        setQueuedAgents(iStatus.queued_agents ?? []);
        if (iStatus.config?.cursor_speed) {
          setCursorSpeed(iStatus.config.cursor_speed);
        }
      }
      if (vStatus) {
        setVoiceStatus(vStatus);
      }
      if (cfg?.interaction?.cursor_speed) {
        setCursorSpeed(cfg.interaction.cursor_speed);
      }
    });
  }, [client, connectionState]);

  // Subscribe to daemon events
  useEffect(() => {
    return subscribeEvents((env: EventEnvelope) => {
      const ev = env.event as DaemonEvent | VoiceEvent | InteractionEvent;
      if (!ev || typeof ev.type !== "string") return;

      // Filter session-scoped chat events strictly to this isolated session
      if (
        env.session_id &&
        sessionIdRef.current &&
        env.session_id !== sessionIdRef.current &&
        SESSION_SCOPED_EVENTS.has(ev.type)
      ) {
        return;
      }

      switch (ev.type) {
        case "interaction_state_changed":
          setMode(ev.mode);
          setInteractionState(ev.state);
          break;
        case "interaction_lease_changed":
          setHolderAgentId(ev.holder_agent_id ?? null);
          setQueuedAgents(ev.queued_agents ?? []);
          break;
        case "interaction_roster_updated":
          setRoster(ev.agents ?? []);
          break;
        case "interaction_cursor_update":
          setFallbackCursors((prev) => ({
            ...prev,
            [ev.agent_id]: {
              agent_id: ev.agent_id,
              display_name: ev.display_name || ev.agent_label || ev.agent_id,
              color_hex: ev.color_hex || ev.accent_color || "#3b82f6",
              state: ev.state,
            },
          }));
          break;
        case "interaction_emergency_takeover":
          setInteractionState("paused_by_user");
          break;
        case "voice_mic_focus_changed":
          if (ev.owner_window !== "interaction_app") {
            stopLocalMic();
          }
          break;
        case "voice_speech_started":
          setVoicePhase("speaking");
          break;
        case "voice_audio_chunk":
          setVoicePhase("speaking");
          setVoiceLastSpoken(ev.text || "");
          playerRef.current?.enqueue({
            turnId: ev.turn_id,
            sentenceIndex: ev.sentence_index,
            mimeType: ev.mime_type,
            audioBase64: ev.audio_base64,
          });
          break;
        case "voice_speech_ended":
        case "voice_playback_stopped":
          if (ev.type === "voice_playback_stopped") {
            playerRef.current?.stopAll();
            synthRef.current?.stop();
          }
          setVoicePhase((prev) => (prev === "speaking" ? "idle" : prev));
          break;
        case "voice_config_changed":
          setVoiceStatus((prev) =>
            prev
              ? {
                  ...prev,
                  active: ev.config.enabled && ev.config.mode !== "off",
                  config: ev.config,
                }
              : prev,
          );
          break;
        case "voice_error":
          setVoiceError(ev.message);
          break;
        case "token_delta":
          setMessages((prev) => {
            const last = prev[prev.length - 1];
            if (last && last.role === "assistant" && last.streaming) {
              return [
                ...prev.slice(0, -1),
                { ...last, text: last.text + ev.delta },
              ];
            }
            return [
              ...prev,
              {
                id: `a-${Date.now()}-${Math.random()}`,
                role: "assistant",
                text: ev.delta,
                streaming: true,
              },
            ];
          });
          break;
        case "message_completed":
          setMessages((prev) => {
            const last = prev[prev.length - 1];
            if (last && last.role === "assistant" && last.streaming) {
              return [
                ...prev.slice(0, -1),
                {
                  ...last,
                  text: ev.message || last.text,
                  streaming: false,
                },
              ];
            }
            if (ev.message?.trim()) {
              return [
                ...prev,
                {
                  id: `a-${Date.now()}`,
                  role: "assistant",
                  text: ev.message,
                  streaming: false,
                },
              ];
            }
            return prev;
          });
          if (
            voiceStatusRef.current?.active &&
            voiceStatusRef.current.config.speak_responses &&
            voiceStatusRef.current.config.tts.provider === "browser" &&
            ev.message?.trim()
          ) {
            const cfg = voiceStatusRef.current.config;
            synthRef.current?.speak(ev.message, {
              language: cfg.language,
              speed: cfg.tts.speed,
              voiceName: cfg.tts.voice || undefined,
              readCodeBlocks: cfg.read_code_blocks,
              onStart: () => setVoicePhase("speaking"),
              onEnd: () =>
                setVoicePhase((p) => (p === "speaking" ? "idle" : p)),
              onError: (msg) => {
                setVoiceError(msg);
                setVoicePhase("idle");
              },
            });
          }
          break;
      }
    });
  }, [subscribeEvents, stopLocalMic]);

  const effectiveRoster: AgentIdentity[] = useMemo(() => {
    if (roster.length > 0) return roster;
    const list = Object.values(fallbackCursors);
    if (list.length > 0) return list;
    const synthetic: AgentIdentity[] = [];
    if (holderAgentId) {
      synthetic.push({
        agent_id: holderAgentId,
        display_name: holderAgentId,
        color_hex: "#3b82f6",
        state: interactionState,
        queued: false,
      });
    }
    for (const q of queuedAgents) {
      if (q !== holderAgentId) {
        synthetic.push({
          agent_id: q,
          display_name: q,
          color_hex: "#64748b",
          state: "idle",
          queued: true,
        });
      }
    }
    return synthetic;
  }, [roster, fallbackCursors, holderAgentId, queuedAgents, interactionState]);

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!draft.trim() || sending) return;
    const text = draft;
    setDraft("");
    void sendPrompt(text, "text");
  };

  const handleModeSwitch = (nextMode: InteractionMode) => {
    setMode(nextMode);
    void client?.interactionSetMode(nextMode).catch(() => {});
  };

  const handleSpeedChange = (val: number) => {
    setCursorSpeed(val);
    void client
      ?.call("config.update", {
        scope: "project",
        interaction: { cursor_speed: val },
      })
      .catch(() => {});
  };

  const handleToggleEmergencyStop = () => {
    if (!client) return;
    if (interactionState === "paused_by_user") {
      void client.interactionResume().catch(() => {});
    } else {
      void client.interactionStop().catch(() => {});
    }
  };

  const handleReleaseAgent = (agentId: string) => {
    void client?.interactionReleaseAgent(agentId).catch(() => {});
  };

  const handleMinimizeToHud = () => {
    if (isTauriRuntime()) {
      void invoke("minimize_interaction_to_hud", {
        wsUrl: wsUrl ?? undefined,
      }).catch(() => {});
    }
  };

  return (
    <div
      style={{
        flex: 1,
        minHeight: 0,
        display: "flex",
        flexDirection: "column",
        padding: 10,
        gap: 10,
      }}
    >
      {/* Mode & Emergency Control Bar */}
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          padding: "8px 10px",
          borderRadius: 10,
          backgroundColor: "rgba(15, 23, 42, 0.78)",
          border: "1px solid rgba(148, 163, 184, 0.16)",
        }}
      >
        <div
          role="radiogroup"
          aria-label="Masaüstü kontrol modu"
          style={{
            display: "inline-flex",
            padding: 2,
            borderRadius: 8,
            backgroundColor: "rgba(9, 13, 24, 0.85)",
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

        <label
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            fontSize: 11,
            color: "#94a3b8",
            flex: 1,
            minWidth: 120,
          }}
        >
          <span>Hız</span>
          <input
            type="range"
            min={0.5}
            max={2.0}
            step={0.1}
            value={cursorSpeed}
            onChange={(e) => handleSpeedChange(Number(e.target.value))}
            style={{ flex: 1, accentColor: "#3b82f6" }}
          />
          <span className="mono" style={{ minWidth: 28, textAlign: "right" }}>
            {cursorSpeed.toFixed(1)}x
          </span>
        </label>

        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button
            type="button"
            title="Çizimleri Temizle"
            onClick={() =>
              void client?.interactionClearAnnotations().catch(() => {})
            }
            style={{
              padding: "5px 8px",
              borderRadius: 8,
              border: "1px solid rgba(148, 163, 184, 0.24)",
              backgroundColor: "rgba(30, 41, 59, 0.7)",
              color: "#cbd5e1",
              fontSize: 11,
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              cursor: "pointer",
            }}
          >
            <Eraser size={12} />
          </button>

          <button
            type="button"
            onClick={handleToggleEmergencyStop}
            style={{
              padding: "5px 10px",
              borderRadius: 8,
              border:
                interactionState === "paused_by_user"
                  ? "1px solid rgba(34, 197, 94, 0.55)"
                  : "1px solid rgba(239, 68, 68, 0.6)",
              backgroundColor:
                interactionState === "paused_by_user"
                  ? "rgba(22, 163, 74, 0.22)"
                  : "rgba(220, 38, 38, 0.24)",
              color:
                interactionState === "paused_by_user" ? "#86efac" : "#fca5a5",
              fontSize: 11.5,
              fontWeight: 600,
              display: "inline-flex",
              alignItems: "center",
              gap: 5,
              cursor: "pointer",
            }}
          >
            {interactionState === "paused_by_user" ? (
              <>
                <Play size={11} fill="currentColor" />
                <span>Devam</span>
              </>
            ) : (
              <>
                <Square size={11} fill="currentColor" />
                <span>Durdur</span>
              </>
            )}
          </button>
        </div>
      </div>

      {/* Live Colored Agent Roster */}
      <div
        style={{
          padding: "8px 10px",
          borderRadius: 10,
          backgroundColor: "rgba(15, 23, 42, 0.68)",
          border: "1px solid rgba(148, 163, 184, 0.14)",
          display: "flex",
          flexDirection: "column",
          gap: 6,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            fontSize: 11,
            fontWeight: 600,
            color: "#94a3b8",
          }}
        >
          <span>Aktif Ajan Kadrosu</span>
          <span className="mono">{effectiveRoster.length}</span>
        </div>

        {effectiveRoster.length === 0 ? (
          <div style={{ fontSize: 11, color: "#64748b" }}>
            Şu anda aktif masaüstü ajanı yok.
          </div>
        ) : (
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
            {effectiveRoster.map((agent) => {
              const color = agent.color_hex || "#3b82f6";
              return (
                <div
                  key={agent.agent_id}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 6,
                    padding: "4px 8px",
                    borderRadius: 9999,
                    backgroundColor: "rgba(9, 13, 24, 0.85)",
                    border: `1px solid ${color}77`,
                    fontSize: 11,
                    color: "#f8fafc",
                  }}
                >
                  <span
                    style={{
                      width: 7,
                      height: 7,
                      borderRadius: "50%",
                      backgroundColor: color,
                      boxShadow: `0 0 8px ${color}`,
                    }}
                  />
                  <span style={{ fontWeight: 600 }}>{agent.display_name}</span>
                  <span
                    className="mono"
                    style={{ fontSize: 10, color: "#94a3b8" }}
                  >
                    {agent.queued ? "sırada" : agent.state}
                  </span>
                  <button
                    type="button"
                    title={`${agent.display_name} ajanını durdur`}
                    aria-label={`${agent.display_name} ajanını durdur`}
                    onClick={() => handleReleaseAgent(agent.agent_id)}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                      padding: 0,
                      border: "none",
                      background: "transparent",
                      color: "#fca5a5",
                      cursor: "pointer",
                    }}
                  >
                    <XCircle size={13} />
                  </button>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Mini FeroOrb + Voice Chat v2 Controls */}
      <div
        style={{
          borderRadius: 10,
          backgroundColor: "rgba(15, 23, 42, 0.72)",
          border: "1px solid rgba(148, 163, 184, 0.14)",
          padding: "6px 10px",
          display: "flex",
          flexDirection: "column",
          gap: 6,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <Volume2 size={13} style={{ color: "#38bdf8" }} />
            <span style={{ fontSize: 11.5, fontWeight: 600, color: "#e2e8f0" }}>
              Sesli Kontrol
            </span>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <button
              type="button"
              onClick={() => {
                if (micActive) {
                  stopLocalMic();
                } else {
                  void startCompanionMic();
                }
              }}
              style={{
                padding: "4px 9px",
                borderRadius: 9999,
                fontSize: 11,
                fontWeight: 600,
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                border: micActive
                  ? "1px solid rgba(34, 211, 238, 0.65)"
                  : "1px solid rgba(148, 163, 184, 0.25)",
                backgroundColor: micActive
                  ? "rgba(34, 211, 238, 0.18)"
                  : "rgba(30, 41, 59, 0.7)",
                color: micActive ? "#67e8f9" : "#cbd5e1",
                cursor: "pointer",
              }}
            >
              {micActive ? <Mic size={12} /> : <MicOff size={12} />}
              <span>{micActive ? "Dinliyor" : "Mikrofonu Aç"}</span>
            </button>

            <button
              type="button"
              onClick={() => setOrbOpen((v) => !v)}
              style={{
                padding: "4px 8px",
                borderRadius: 8,
                fontSize: 10.5,
                border: "1px solid rgba(148, 163, 184, 0.2)",
                backgroundColor: "rgba(30, 41, 59, 0.6)",
                color: "#94a3b8",
                cursor: "pointer",
              }}
            >
              {orbOpen ? "Gizle" : "Orb"}
            </button>
          </div>
        </div>

        {orbOpen && (
          <div
            style={{
              maxHeight: 196,
              overflow: "hidden",
              display: "flex",
              justifyContent: "center",
            }}
          >
            <FeroOrb
              phase={voicePhase}
              micBands={voiceBands}
              ttsLevel={voiceTtsLevel}
              hasActiveTools={effectiveRoster.some((a) => a.state === "acting")}
              interimTranscript={voiceInterim}
              lastSpokenText={voiceLastSpoken}
              lastError={voiceError}
              micMuted={voiceMuted}
              focused={false}
              keyboardOpen={false}
              onOrbClick={() => {
                if (micActive) {
                  stopLocalMic();
                } else {
                  void startCompanionMic();
                }
              }}
              onToggleMute={() => {
                if (!voiceMuted) {
                  setVoiceMuted(true);
                  stopLocalMic();
                } else {
                  setVoiceMuted(false);
                  void startCompanionMic();
                }
              }}
              onInterrupt={() => handleVoiceInterrupt("user_stop", true)}
              onToggleKeyboard={() => {}}
              onToggleFocus={() => {}}
              onExitVoiceMode={handleMinimizeToHud}
            />
          </div>
        )}
      </div>

      {/* Isolated Chat Stream */}
      <div
        ref={chatScrollRef}
        style={{
          flex: 1,
          minHeight: 110,
          overflowY: "auto",
          padding: "8px 10px",
          borderRadius: 10,
          backgroundColor: "rgba(9, 13, 24, 0.72)",
          border: "1px solid rgba(148, 163, 184, 0.14)",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        {messages.length === 0 ? (
          <div
            style={{
              margin: "auto",
              textAlign: "center",
              fontSize: 11.5,
              color: "#64748b",
              padding: "12px 8px",
            }}
          >
            İzole Companion App kanalı hazır. Masaüstü görevlerini buradan
            yönlendirebilirsiniz.
          </div>
        ) : (
          messages.map((msg) => (
            <div
              key={msg.id}
              style={{
                alignSelf: msg.role === "user" ? "flex-end" : "flex-start",
                maxWidth: "88%",
                padding: "7px 10px",
                borderRadius: 10,
                fontSize: 12,
                lineHeight: 1.45,
                whiteSpace: "pre-wrap",
                backgroundColor:
                  msg.role === "user"
                    ? "rgba(59, 130, 246, 0.22)"
                    : msg.role === "notice"
                      ? "rgba(239, 68, 68, 0.16)"
                      : "rgba(30, 41, 59, 0.85)",
                border:
                  msg.role === "user"
                    ? "1px solid rgba(59, 130, 246, 0.45)"
                    : msg.role === "notice"
                      ? "1px solid rgba(239, 68, 68, 0.4)"
                      : "1px solid rgba(148, 163, 184, 0.18)",
                color: msg.role === "notice" ? "#fca5a5" : "#f8fafc",
              }}
            >
              {msg.text}
            </div>
          ))
        )}
      </div>

      {/* Text Input */}
      <form
        onSubmit={handleSubmit}
        style={{
          display: "flex",
          alignItems: "center",
          gap: 6,
        }}
      >
        <input
          type="text"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={
            sessionId
              ? "Fero Companion'a görev ver..."
              : "İzole oturum bekleniyor..."
          }
          disabled={!sessionId || connectionState !== "connected"}
          style={{
            flex: 1,
            height: 36,
            padding: "0 12px",
            borderRadius: 9,
            border: "1px solid rgba(148, 163, 184, 0.24)",
            backgroundColor: "rgba(15, 23, 42, 0.9)",
            color: "#f8fafc",
            fontSize: 12.5,
            outline: "none",
          }}
        />
        <button
          type="submit"
          disabled={!draft.trim() || !sessionId || sending}
          aria-label="Gönder"
          style={{
            height: 36,
            padding: "0 12px",
            borderRadius: 9,
            border: "1px solid rgba(59, 130, 246, 0.55)",
            backgroundColor: "rgba(59, 130, 246, 0.24)",
            color: "#93c5fd",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 5,
            fontSize: 12,
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          <Send size={13} />
        </button>
      </form>
    </div>
  );
}

export function InteractionAppWindow() {
  return (
    <IntegrationAppShell
      title="Fero Companion"
      subtitle="Masaüstü Etkileşim & Sesli Kontrol"
      sessionKind={INTERACTION_APP_SESSION_KIND}
      accentColor="#3b82f6"
    >
      {(ctx) => <InteractionAppBody ctx={ctx} />}
    </IntegrationAppShell>
  );
}
