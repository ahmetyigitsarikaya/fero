//! Voice Chat v2 controller: PTT, hands-free VAD, barge-in, audio queue playback, and orb state.

import { useCallback, useEffect, useRef, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import type { FeroRpcClient } from "../lib/rpcClient";
import {
  BrowserSpeechRecognizer,
  BrowserSpeechSynthesizer,
  isStopOnlyCommand,
  VoiceAudioQueuePlayer,
  VoiceMicController,
} from "../lib/voiceAudio";
import type { OrbMicBands } from "../components/FeroOrb";
import {
  setVoiceError,
  setVoicePhase,
  setVoiceVadLevel,
  type FeroWorkbenchState,
} from "../store/useFeroStore";

export interface UseVoiceControllerParams {
  rpcRef: MutableRefObject<FeroRpcClient | null>;
  activeSessionIdRef: MutableRefObject<string | null>;
  voiceMicRef: MutableRefObject<VoiceMicController | null>;
  voiceSpeechRecRef: MutableRefObject<BrowserSpeechRecognizer | null>;
  voicePlayerRef: MutableRefObject<VoiceAudioQueuePlayer | null>;
  pttHoldActiveRef: MutableRefObject<boolean>;
  voiceStateRef: MutableRefObject<FeroWorkbenchState["voice"]>;
  voiceSynthRef: MutableRefObject<BrowserSpeechSynthesizer | null>;
  state: FeroWorkbenchState;
  setState: Dispatch<SetStateAction<FeroWorkbenchState>>;
  handsFreeActive: boolean;
  setHandsFreeActive: Dispatch<SetStateAction<boolean>>;
  setVoiceDockOpen: Dispatch<SetStateAction<boolean>>;
  voiceMicMuted: boolean;
  setVoiceMicMuted: Dispatch<SetStateAction<boolean>>;
  setVoiceOrbFocused: Dispatch<SetStateAction<boolean>>;
  setVoiceKeyboardExpanded: Dispatch<SetStateAction<boolean>>;
  setVoiceMicBands: Dispatch<SetStateAction<OrbMicBands>>;
  setVoiceTtsLevel: Dispatch<SetStateAction<number>>;
  setVoiceInterimTranscript: Dispatch<SetStateAction<string>>;
  setVoiceDraftAppend: Dispatch<SetStateAction<{ seq: number; text: string } | null>>;
  handleSendPrompt: (promptText: string, inputModality?: "text" | "voice") => Promise<void>;
}

export function useVoiceController({
  rpcRef,
  activeSessionIdRef,
  voiceMicRef,
  voiceSpeechRecRef,
  voicePlayerRef,
  pttHoldActiveRef,
  voiceStateRef,
  voiceSynthRef,
  state,
  setState,
  handsFreeActive,
  setHandsFreeActive,
  setVoiceDockOpen,
  voiceMicMuted,
  setVoiceMicMuted,
  setVoiceOrbFocused,
  setVoiceKeyboardExpanded,
  setVoiceMicBands,
  setVoiceTtsLevel,
  setVoiceInterimTranscript,
  setVoiceDraftAppend,
  handleSendPrompt,
}: UseVoiceControllerParams) {
  const voiceDraftSeqRef = useRef(1);
  const browserPttTranscriptRef = useRef("");
  const bargeInOccurredRef = useRef(false);
  const interruptedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const handsFreeActiveRef = useRef(handsFreeActive);
  handsFreeActiveRef.current = handsFreeActive;

  useEffect(() => {
    const mic = new VoiceMicController();
    const rec = new BrowserSpeechRecognizer();
    const synth = new BrowserSpeechSynthesizer();
    const player = new VoiceAudioQueuePlayer({
      onIdle: () => {
        setState((prev) =>
          prev.voice.phase === "speaking" ? setVoicePhase(prev, "idle") : prev,
        );
      },
      onError: (msg) => {
        setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
      },
    });
    voiceMicRef.current = mic;
    voiceSpeechRecRef.current = rec;
    voiceSynthRef.current = synth;
    voicePlayerRef.current = player;
    return () => {
      mic.stopAll();
      rec.abort();
      synth.stop();
      player.stopAll();
    };
  }, [setState, voiceMicRef, voicePlayerRef, voiceSpeechRecRef, voiceSynthRef]);

  useEffect(() => {
    voiceStateRef.current = state.voice;
  }, [state.voice, voiceStateRef]);

  useEffect(() => {
    if (state.voice.phase !== "speaking") {
      setVoiceTtsLevel(0);
      return;
    }
    let raf = 0;
    const tick = () => {
      const level = voicePlayerRef.current?.isPlaying
        ? voicePlayerRef.current.getOutputLevel()
        : 0.25 + Math.abs(Math.sin(performance.now() * 0.008)) * 0.25;
      setVoiceTtsLevel(level);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [state.voice.phase]);


  const showInterruptedBriefly = useCallback(() => {
    if (interruptedTimerRef.current) {
      clearTimeout(interruptedTimerRef.current);
    }
    setState((prev) => setVoicePhase(prev, "interrupted"));
    interruptedTimerRef.current = setTimeout(() => {
      interruptedTimerRef.current = null;
      setState((prev) =>
        prev.voice.phase === "interrupted"
          ? setVoicePhase(prev, handsFreeActiveRef.current ? "listening" : "idle")
          : prev,
      );
    }, 1400);
  }, []);

  const handleVoiceInterrupt = useCallback(
    (reason = "user_stop", stopOnly = true) => {
      voicePlayerRef.current?.stopAll();
      voiceSynthRef.current?.stop();
      if (stopOnly) {
        showInterruptedBriefly();
      } else {
        setState((prev) =>
          prev.voice.phase === "speaking" ? setVoicePhase(prev, "idle") : prev,
        );
      }
      const client = rpcRef.current;
      const sessionId = activeSessionIdRef.current;
      if (client && sessionId) {
        void client
          .voiceInterrupt({
            session_id: sessionId,
            reason,
            stop_only: stopOnly,
          })
          .catch(() => {});
      } else if (client) {
        void client.voiceCancel({ reason }).catch(() => {});
      }
    },
    [showInterruptedBriefly],
  );

  const handleVoiceStopSpeaking = useCallback(
    (reason = "user_stop") => {
      handleVoiceInterrupt(reason, reason === "user_stop");
    },
    [handleVoiceInterrupt],
  );

  const deliverVoiceTranscript = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      setVoiceInterimTranscript("");
      if (!trimmed) return;
      const cfg = voiceStateRef.current.status?.config;
      const stopWords = cfg?.barge_in_stop_words ?? [
        "dur",
        "dur bi",
        "sus",
        "kes",
        "tamam dur",
        "bekle",
        "iptal",
        "stop",
      ];
      const wasBargeIn = bargeInOccurredRef.current;
      bargeInOccurredRef.current = false;

      if (isStopOnlyCommand(trimmed, stopWords)) {
        handleVoiceInterrupt(wasBargeIn ? "barge_in_stop_only" : "stop_command", true);
        return;
      }

      if (cfg && cfg.auto_send && cfg.mode !== "dictation_only") {
        await handleSendPrompt(trimmed, "voice");
      } else {
        setVoiceDraftAppend({ seq: voiceDraftSeqRef.current++, text: trimmed });
      }
    },
    [handleSendPrompt, handleVoiceInterrupt],
  );

  const handleVoicePttStart = useCallback(async () => {
    const status = voiceStateRef.current.status;
    if (!status?.active || status.config.mode === "off") return;
    if (pttHoldActiveRef.current) return;
    pttHoldActiveRef.current = true;
    void rpcRef.current?.voiceSetMicOwner("main").catch(() => {});
    setVoiceDockOpen(true);
    setVoiceMicMuted(false);

    if (status.config.barge_in && voiceStateRef.current.phase === "speaking") {
      bargeInOccurredRef.current = true;
      handleVoiceInterrupt("barge_in", false);
    }

    setVoiceInterimTranscript("");
    setState((prev) => setVoiceError(setVoicePhase(prev, "listening"), null));

    if (status.config.stt.provider === "browser") {
      browserPttTranscriptRef.current = "";
      voiceSpeechRecRef.current?.start({
        language: status.config.language,
        continuous: true,
        onInterim: (t) => {
          browserPttTranscriptRef.current = t;
          setVoiceInterimTranscript(t);
        },
        onFinal: (t) => {
          browserPttTranscriptRef.current = t;
          setVoiceInterimTranscript(t);
        },
        onError: (msg) => {
          pttHoldActiveRef.current = false;
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
        onEnd: () => {
          if (!pttHoldActiveRef.current) return;
          pttHoldActiveRef.current = false;
          const captured = browserPttTranscriptRef.current;
          browserPttTranscriptRef.current = "";
          setState((prev) => setVoicePhase(prev, "idle"));
          void deliverVoiceTranscript(captured);
        },
      });
      return;
    }

    try {
      await voiceMicRef.current?.startPushToTalk({
        deviceId: status.config.input_device_id ?? null,
        preRollMs: status.config.stt.pre_roll_ms ?? 450,
        onLevel: (rms) => {
          setState((prev) => setVoiceVadLevel(prev, rms));
        },
        onAudioFrame: (bands) => {
          setVoiceMicBands({
            rms: bands.rms,
            bass: bands.bass,
            mid: bands.mid,
            high: bands.high,
          });
        },
      });
    } catch (err) {
      pttHoldActiveRef.current = false;
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Mikrofon başlatılamadı.",
        ),
      );
    }
  }, [deliverVoiceTranscript, handleVoiceInterrupt]);

  const handleVoicePttStop = useCallback(async () => {
    if (!pttHoldActiveRef.current) return;
    pttHoldActiveRef.current = false;
    const status = voiceStateRef.current.status;
    if (!status) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
      return;
    }

    if (status.config.stt.provider === "browser") {
      voiceSpeechRecRef.current?.stop();
      const captured = browserPttTranscriptRef.current;
      browserPttTranscriptRef.current = "";
      setState((prev) => setVoicePhase(prev, "idle"));
      await deliverVoiceTranscript(captured);
      return;
    }

    const clip = await voiceMicRef.current?.stopPushToTalk();
    setState((prev) => setVoiceVadLevel(prev, 0));
    setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
    if (!clip || !rpcRef.current) {
      setState((prev) => setVoicePhase(prev, "idle"));
      return;
    }
    setState((prev) => setVoicePhase(prev, "transcribing"));
    try {
      const contextHint =
        status.config.stt.domain_vocabulary?.join(", ") || undefined;
      const res = await rpcRef.current.voiceTranscribe({
        audio_base64: clip.audioBase64,
        mime_type: clip.mimeType,
        filename: clip.filename,
        session_id: activeSessionIdRef.current ?? undefined,
        context_hint: contextHint,
      });
      setState((prev) => setVoicePhase(prev, "idle"));
      if (res.ignored) return;
      await deliverVoiceTranscript(res.text);
    } catch (err) {
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Ses yazıya çevrilemedi.",
        ),
      );
    }
  }, [deliverVoiceTranscript]);

  const startHandsFreeCapture = useCallback(async () => {
    const status = voiceStateRef.current.status;
    if (!status?.active || status.config.mode !== "hands_free") return;

    void rpcRef.current?.voiceSetMicOwner("main").catch(() => {});
    setVoiceDockOpen(true);
    setVoiceKeyboardExpanded(false);
    setVoiceMicMuted(false);
    setVoiceInterimTranscript("");
    setState((prev) => setVoiceError(setVoicePhase(prev, "listening"), null));

    if (status.config.stt.provider === "browser") {
      setHandsFreeActive(true);
      voiceSpeechRecRef.current?.start({
        language: status.config.language,
        continuous: true,
        onInterim: (interim) => {
          setVoiceInterimTranscript(interim);
          if (
            voiceStateRef.current.status?.config.barge_in &&
            voiceStateRef.current.phase === "speaking"
          ) {
            bargeInOccurredRef.current = true;
            handleVoiceInterrupt("barge_in", false);
          }
        },
        onFinal: (text) => {
          setVoiceInterimTranscript("");
          if (
            voiceStateRef.current.status?.config.barge_in &&
            voiceStateRef.current.phase === "speaking"
          ) {
            bargeInOccurredRef.current = true;
            handleVoiceInterrupt("barge_in", false);
          }
          void deliverVoiceTranscript(text);
        },
        onError: (msg) => {
          setHandsFreeActive(false);
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
        onEnd: () => {
          setHandsFreeActive(false);
          setState((prev) =>
            prev.voice.phase === "listening" ? setVoicePhase(prev, "idle") : prev,
          );
        },
      });
      return;
    }

    try {
      setHandsFreeActive(true);
      await voiceMicRef.current?.startHandsFreeVad({
        threshold: status.config.vad_threshold,
        silenceMs: Math.max(status.config.vad_silence_ms, 1000),
        minSpeechMs: 350,
        preRollMs: status.config.stt.pre_roll_ms ?? 450,
        deviceId: status.config.input_device_id ?? null,
        bargeIn: status.config.barge_in,
        bargeInMinSpeechMs: status.config.barge_in_min_speech_ms ?? 260,
        isTtsPlaying: () =>
          voiceStateRef.current.phase === "speaking" ||
          (voicePlayerRef.current?.isPlaying ?? false),
        getTtsLevel: () => voicePlayerRef.current?.getOutputLevel() ?? 0,
        onLevel: (rms) => {
          setState((prev) => setVoiceVadLevel(prev, rms));
        },
        onAudioFrame: (bands) => {
          setVoiceMicBands({
            rms: bands.rms,
            bass: bands.bass,
            mid: bands.mid,
            high: bands.high,
          });
        },
        onBargeIn: () => {
          bargeInOccurredRef.current = true;
          handleVoiceInterrupt("barge_in", false);
        },
        onSpeechStart: () => {
          setState((prev) => setVoicePhase(prev, "listening"));
        },
        onUtteranceReady: async (clip) => {
          if (!rpcRef.current) return;
          setState((prev) => setVoicePhase(prev, "transcribing"));
          try {
            const contextHint =
              voiceStateRef.current.status?.config.stt.domain_vocabulary?.join(", ") ||
              undefined;
            const res = await rpcRef.current.voiceTranscribe({
              audio_base64: clip.audioBase64,
              mime_type: clip.mimeType,
              filename: clip.filename,
              session_id: activeSessionIdRef.current ?? undefined,
              context_hint: contextHint,
            });
            setState((prev) => setVoicePhase(prev, "listening"));
            if (res.ignored) return;
            await deliverVoiceTranscript(res.text);
          } catch (err) {
            setState((prev) =>
              setVoiceError(
                setVoicePhase(prev, "listening"),
                err instanceof Error ? err.message : "Ses yazıya çevrilemedi.",
              ),
            );
          }
        },
        onError: (msg) => {
          setHandsFreeActive(false);
          setState((prev) => setVoiceError(setVoicePhase(prev, "idle"), msg));
        },
      });
    } catch (err) {
      setHandsFreeActive(false);
      setState((prev) =>
        setVoiceError(
          setVoicePhase(prev, "idle"),
          err instanceof Error ? err.message : "Eller serbest dinleme başlatılamadı.",
        ),
      );
    }
  }, [deliverVoiceTranscript, handleVoiceInterrupt]);

  const handleVoiceHandsFreeToggle = useCallback(async () => {
    if (handsFreeActive) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setHandsFreeActive(false);
      setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
      return;
    }
    await startHandsFreeCapture();
  }, [handsFreeActive, startHandsFreeCapture]);

  const handleVoiceToggleMute = useCallback(() => {
    if (!voiceMicMuted) {
      setVoiceMicMuted(true);
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "muted"), 0));
    } else {
      setVoiceMicMuted(false);
      if (handsFreeActive) {
        void startHandsFreeCapture();
      } else {
        setState((prev) => setVoicePhase(prev, "idle"));
      }
    }
  }, [handsFreeActive, startHandsFreeCapture, voiceMicMuted]);

  const handleVoiceExitMode = useCallback(() => {
    voiceMicRef.current?.stopAll();
    voiceSpeechRecRef.current?.abort();
    voicePlayerRef.current?.stopAll();
    voiceSynthRef.current?.stop();
    setHandsFreeActive(false);
    setVoiceDockOpen(false);
    setVoiceOrbFocused(false);
    setVoiceKeyboardExpanded(false);
    setVoiceMicMuted(false);
    setVoiceInterimTranscript("");
    setVoiceMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
    setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
  }, []);

  const handleVoiceOrbClick = useCallback(() => {
    const phase = voiceStateRef.current.phase;
    if (phase === "speaking" || phase === "thinking") {
      handleVoiceInterrupt("orb_interrupt", true);
      return;
    }
    const mode = voiceStateRef.current.status?.config.mode;
    if (mode === "hands_free") {
      if (!handsFreeActive) {
        void startHandsFreeCapture();
      } else {
        handleVoiceToggleMute();
      }
      return;
    }
    if (phase === "listening") {
      void handleVoicePttStop();
    } else {
      void handleVoicePttStart();
    }
  }, [
    handleVoiceInterrupt,
    handleVoicePttStart,
    handleVoicePttStop,
    handleVoiceToggleMute,
    handsFreeActive,
    startHandsFreeCapture,
  ]);

  // Global Alt+V Push-to-Talk & Esc barge-in shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !state.activeModalView && voiceStateRef.current.phase === "speaking") {
        e.preventDefault();
        handleVoiceStopSpeaking("user_stop");
        return;
      }
      if (e.altKey && !e.ctrlKey && !e.metaKey && e.key.toLowerCase() === "v") {
        if (e.repeat) return;
        const st = voiceStateRef.current.status;
        if (!st?.active || st.config.mode === "off" || st.config.mode === "hands_free") return;
        e.preventDefault();
        void handleVoicePttStart();
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "v" || !e.altKey) {
        if (pttHoldActiveRef.current) {
          void handleVoicePttStop();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [state.activeModalView, handleVoicePttStart, handleVoicePttStop, handleVoiceStopSpeaking]);

  // Ensure mic tracks are stopped if voice is disabled while hands-free is active
  useEffect(() => {
    if (!state.voice.status?.active && handsFreeActive) {
      voiceMicRef.current?.stopAll();
      voiceSpeechRecRef.current?.stop();
      setHandsFreeActive(false);
      setState((prev) => setVoiceVadLevel(setVoicePhase(prev, "idle"), 0));
    }
  }, [state.voice.status?.active, handsFreeActive]);



  return {
    handleVoiceInterrupt,
    handleVoiceStopSpeaking,
    handleVoicePttStart,
    handleVoicePttStop,
    handleVoiceHandsFreeToggle,
    handleVoiceToggleMute,
    handleVoiceExitMode,
    handleVoiceOrbClick,
  };
}
