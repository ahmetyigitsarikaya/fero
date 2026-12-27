//! Modular VoiceSettingsSection orchestrating presets, STT/TTS forms, and live audio device tests.

import { useEffect, useMemo, useRef, useState } from "react";
import {
  BrowserSpeechSynthesizer,
  isBrowserSpeechRecognitionSupported,
  isBrowserSpeechSynthesisSupported,
  listAudioInputDevices,
  VoiceAudioQueuePlayer,
  VoiceMicController,
} from "../../lib/voiceAudio";
import { AudioDeviceTestPanel } from "./AudioDeviceTestPanel";
import { GeneralVoiceAndSttForm } from "./GeneralVoiceAndSttForm";
import { TtsConfigForm } from "./TtsConfigForm";
import { VoicePresetBar } from "./VoicePresetBar";
import { VOICE_PRESETS, type PresetId, type VoiceSettingsSectionProps } from "./voicePresets";

export function VoiceSettingsSection({
  voiceConfig,
  voiceStatus,
  connected,
  onChange,
  onTestVoice,
}: VoiceSettingsSectionProps) {
  const [customSelected, setCustomSelected] = useState(false);
  const [micTesting, setMicTesting] = useState(false);
  const [micRms, setMicRms] = useState(0);
  const [micError, setMicError] = useState<string | null>(null);
  const [ttsTesting, setTtsTesting] = useState(false);
  const [ttsTestMsg, setTtsTestMsg] = useState<{
    kind: "ok" | "err";
    text: string;
  } | null>(null);
  const [inputDevices, setInputDevices] = useState<
    Array<{ deviceId: string; label: string }>
  >([]);
  const [vocabDraft, setVocabDraft] = useState(() =>
    (voiceConfig.stt.domain_vocabulary ?? []).join(", "),
  );

  const micCtrlRef = useRef<VoiceMicController | null>(null);
  const audioPlayerRef = useRef<VoiceAudioQueuePlayer | null>(null);
  const speechSynthRef = useRef<BrowserSpeechSynthesizer | null>(null);

  const refreshDevices = () => {
    void listAudioInputDevices().then((list) => setInputDevices(list));
  };

  useEffect(() => {
    refreshDevices();
  }, []);

  useEffect(() => {
    setVocabDraft((voiceConfig.stt.domain_vocabulary ?? []).join(", "));
  }, [voiceConfig.stt.domain_vocabulary]);

  useEffect(() => {
    const mic = new VoiceMicController();
    const player = new VoiceAudioQueuePlayer();
    const synth = new BrowserSpeechSynthesizer();
    micCtrlRef.current = mic;
    audioPlayerRef.current = player;
    speechSynthRef.current = synth;
    return () => {
      mic.stopAll();
      player.stopAll();
      synth.stop();
    };
  }, []);

  const activePresetId = useMemo<PresetId>(() => {
    if (customSelected) return "custom";
    const matched = VOICE_PRESETS.find((p) => p.id !== "custom" && p.matches(voiceConfig));
    return matched ? matched.id : "custom";
  }, [customSelected, voiceConfig]);

  const handleToggleMicTest = async () => {
    const mic = micCtrlRef.current;
    if (!mic) return;
    if (micTesting) {
      mic.stopAll();
      setMicTesting(false);
      setMicRms(0);
      return;
    }
    setMicError(null);
    try {
      await mic.startMicTest((rms) => setMicRms(rms), {
        deviceId: voiceConfig.input_device_id ?? null,
      });
      setMicTesting(true);
      refreshDevices();
    } catch (err) {
      mic.stopAll();
      setMicTesting(false);
      setMicRms(0);
      setMicError(
        err instanceof Error
          ? err.message
          : "Mikrofon açılamadı. Tarayıcı veya sistem izinlerini kontrol edin.",
      );
    }
  };

  const handleTestVoice = async () => {
    if (!connected || ttsTesting) return;
    setTtsTesting(true);
    setTtsTestMsg(null);
    try {
      const sampleText =
        voiceConfig.language.toLowerCase().startsWith("en")
          ? "Hello, voice chat test is ready."
          : "Merhaba, sesli sohbet testi hazır.";
      if (!onTestVoice) {
        setTtsTestMsg({ kind: "err", text: "Ses testi şu anda kullanılamıyor." });
        return;
      }
      const res = await onTestVoice("tts", sampleText);
      if (!res.ok) {
        setTtsTestMsg({
          kind: "err",
          text: res.detail || "Ses testi başarısız oldu. Sağlayıcı ayarlarını kontrol edin.",
        });
        return;
      }
      if (res.audio_base64) {
        await audioPlayerRef.current?.playBase64(
          res.audio_base64,
          res.mime_type || "audio/mpeg",
        );
        setTtsTestMsg({
          kind: "ok",
          text: `Ses testi oynatıldı (${res.provider ?? voiceConfig.tts.provider}${res.voice ? ` / ${res.voice}` : ""}).`,
        });
      } else if (res.mode === "browser_native" || voiceConfig.tts.provider === "browser") {
        const started = speechSynthRef.current?.speak(sampleText, {
          language: voiceConfig.language,
          speed: voiceConfig.tts.speed,
          voiceName: voiceConfig.tts.voice || undefined,
          readCodeBlocks: voiceConfig.read_code_blocks,
        });
        setTtsTestMsg(
          started
            ? { kind: "ok", text: "Tarayıcı sesli okuma (speechSynthesis) testi başlatıldı." }
            : {
                kind: "err",
                text: "Tarayıcı sesli okuma başlatılamadı.",
              },
        );
      } else {
        setTtsTestMsg({
          kind: "ok",
          text: res.detail || "Ses testi başarılı.",
        });
      }
    } catch (err) {
      setTtsTestMsg({
        kind: "err",
        text: err instanceof Error ? err.message : "Ses testi çalıştırılamadı.",
      });
    } finally {
      setTtsTesting(false);
    }
  };

  const rmsPct = Math.min(100, Math.round(micRms * 400));
  const thresholdPct = Math.min(100, Math.round(voiceConfig.vad_threshold * 400));
  const browserSttSupported = isBrowserSpeechRecognitionSupported();
  const browserTtsSupported = isBrowserSpeechSynthesisSupported();

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <VoicePresetBar
        voiceConfig={voiceConfig}
        voiceStatus={voiceStatus}
        activePresetId={activePresetId}
        setCustomSelected={setCustomSelected}
        onChange={onChange}
      />
      <GeneralVoiceAndSttForm
        voiceConfig={voiceConfig}
        voiceStatus={voiceStatus}
        onChange={onChange}
        setCustomSelected={setCustomSelected}
        inputDevices={inputDevices}
        refreshDevices={refreshDevices}
        browserSttSupported={browserSttSupported}
        vocabDraft={vocabDraft}
        setVocabDraft={setVocabDraft}
      />
      <TtsConfigForm
        voiceConfig={voiceConfig}
        voiceStatus={voiceStatus}
        browserTtsSupported={browserTtsSupported}
        onChange={onChange}
        setCustomSelected={setCustomSelected}
      />
      <AudioDeviceTestPanel
        voiceConfig={voiceConfig}
        connected={connected}
        micTesting={micTesting}
        micRms={micRms}
        rmsPct={rmsPct}
        thresholdPct={thresholdPct}
        micError={micError}
        ttsTesting={ttsTesting}
        ttsTestMsg={ttsTestMsg}
        onToggleMicTest={handleToggleMicTest}
        onTestVoice={handleTestVoice}
      />
    </div>
  );
}
