//! Voice microphone capture and STT hook for InteractionHudWindow.

import {
  useCallback,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from "react";
import type { FeroRpcClient, VoiceStatusSnapshot } from "../lib/rpcClient";
import {
  BrowserSpeechRecognizer,
  VoiceMicController,
  isStopOnlyCommand,
} from "../lib/voiceAudio";
import type { OrbMicBands } from "../components/FeroOrb";
import type { HudChatMessage } from "../components/interaction/hudUtils";

export interface UseInteractionHudVoiceParams {
  clientRef: MutableRefObject<FeroRpcClient | null>;
  sessionIdRef: MutableRefObject<string | null>;
  setDraft: Dispatch<SetStateAction<string>>;
  setMessages: Dispatch<SetStateAction<HudChatMessage[]>>;
  sendHudPrompt: (text: string, modality?: "text" | "voice") => Promise<void>;
}

export function useInteractionHudVoice({
  clientRef,
  sessionIdRef,
  setDraft,
  setMessages,
  sendHudPrompt,
}: UseInteractionHudVoiceParams) {
  const [voiceConfig, setVoiceConfig] = useState<VoiceStatusSnapshot | null>(null);
  const [micActive, setMicActive] = useState(false);
  const [micBands, setMicBands] = useState<OrbMicBands>({
    rms: 0,
    bass: 0,
    mid: 0,
    high: 0,
  });
  const micRef = useRef<VoiceMicController | null>(null);
  const browserSttRef = useRef<BrowserSpeechRecognizer | null>(null);

  const stopHudMic = useCallback(() => {
    micRef.current?.stopAll();
    micRef.current = null;
    browserSttRef.current?.stop();
    browserSttRef.current = null;
    setMicActive(false);
    setMicBands({ rms: 0, bass: 0, mid: 0, high: 0 });
  }, []);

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
  }, [clientRef, micActive, sendHudPrompt, sessionIdRef, setDraft, setMessages, stopHudMic, voiceConfig]);

  return {
    voiceConfig,
    setVoiceConfig,
    micActive,
    micBands,
    stopHudMic,
    handleToggleHudMic,
  };
}
