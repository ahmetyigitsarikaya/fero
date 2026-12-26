import { useEffect, useMemo, useRef, useState } from "react";
import { Loader2, Mic, MicOff, RefreshCw, Volume2 } from "lucide-react";
import type {
  SttProviderKind,
  TtsProviderKind,
  VoiceConfig,
  VoiceMode,
  VoiceStatusSnapshot,
  VoiceTestResponse,
} from "../lib/rpcClient";
import {
  BrowserSpeechSynthesizer,
  isBrowserSpeechRecognitionSupported,
  isBrowserSpeechSynthesisSupported,
  listAudioInputDevices,
  VoiceAudioQueuePlayer,
  VoiceMicController,
} from "../lib/voiceAudio";

type PresetId =
  | "zero_cost"
  | "free_cloud"
  | "local_offline"
  | "openai"
  | "custom";

interface VoicePresetDef {
  id: PresetId;
  label: string;
  summary: string;
  apply: (current: VoiceConfig) => VoiceConfig;
  matches: (cfg: VoiceConfig) => boolean;
}

const VOICE_PRESETS: VoicePresetDef[] = [
  {
    id: "zero_cost",
    label: "Sıfır Maliyet (Önerilen)",
    summary: "Tarayıcı STT + Edge TTS (tr-TR-AhmetNeural)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "browser",
        base_url: "",
        api_key_env: "",
        model: "",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "edge_tts",
        base_url: "",
        api_key_env: "",
        model: "",
        voice: "tr-TR-AhmetNeural",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "browser" &&
      cfg.tts.provider === "edge_tts" &&
      cfg.tts.voice === "tr-TR-AhmetNeural",
  },
  {
    id: "free_cloud",
    label: "Ücretsiz Hızlı Bulut",
    summary: "Groq Whisper (whisper-large-v3-turbo) + Edge TTS",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "https://api.groq.com/openai/v1",
        api_key_env: "GROQ_API_KEY",
        model: "whisper-large-v3-turbo",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "edge_tts",
        base_url: "",
        api_key_env: "",
        model: "",
        voice: "tr-TR-AhmetNeural",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "https://api.groq.com/openai/v1" &&
      cfg.stt.model === "whisper-large-v3-turbo" &&
      cfg.tts.provider === "edge_tts",
  },
  {
    id: "local_offline",
    label: "Lokal / Offline",
    summary: "Local Whisper (127.0.0.1:8000) + Kokoro/Piper (127.0.0.1:8880)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "http://127.0.0.1:8000/v1",
        api_key_env: "",
        model: "whisper-1",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "openai_compat",
        base_url: "http://127.0.0.1:8880/v1",
        api_key_env: "",
        model: "kokoro",
        voice: "af_heart",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "http://127.0.0.1:8000/v1" &&
      cfg.tts.provider === "openai_compat" &&
      cfg.tts.base_url === "http://127.0.0.1:8880/v1",
  },
  {
    id: "openai",
    label: "OpenAI",
    summary: "OpenAI Whisper (whisper-1) + OpenAI TTS (tts-1 / alloy)",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
      speak_responses: true,
      stt: {
        provider: "openai_compat",
        base_url: "https://api.openai.com/v1",
        api_key_env: "OPENAI_API_KEY",
        model: "whisper-1",
        domain_vocabulary: cur.stt.domain_vocabulary ?? [],
        filter_hallucinations: cur.stt.filter_hallucinations ?? true,
        pre_roll_ms: cur.stt.pre_roll_ms ?? 450,
      },
      tts: {
        provider: "openai_compat",
        base_url: "https://api.openai.com/v1",
        api_key_env: "OPENAI_API_KEY",
        model: "tts-1",
        voice: "alloy",
        speed: cur.tts.speed || 1.0,
        format: "mp3",
      },
    }),
    matches: (cfg) =>
      cfg.stt.provider === "openai_compat" &&
      cfg.stt.base_url === "https://api.openai.com/v1" &&
      cfg.tts.provider === "openai_compat" &&
      cfg.tts.base_url === "https://api.openai.com/v1",
  },
  {
    id: "custom",
    label: "Özel (Custom)",
    summary: "STT ve TTS sağlayıcılarını bağımsız olarak yapılandır",
    apply: (cur) => ({
      ...cur,
      enabled: true,
      mode: cur.mode === "off" ? "push_to_talk" : cur.mode,
    }),
    matches: () => false,
  },
];

const VOICE_MODES: { value: VoiceMode; label: string }[] = [
  { value: "off", label: "Kapalı" },
  { value: "dictation_only", label: "Sadece Dikte" },
  { value: "push_to_talk", label: "Bas-Konuş (Alt+V)" },
  { value: "hands_free", label: "Eller Serbest (VAD)" },
];

const STT_PROVIDERS: { value: SttProviderKind; label: string }[] = [
  { value: "none", label: "Yok (Kapalı)" },
  { value: "browser", label: "Tarayıcı (Web Speech API)" },
  { value: "openai_compat", label: "OpenAI Uyumlu (Whisper / Groq / Lokal)" },
];

const TTS_PROVIDERS: { value: TtsProviderKind; label: string }[] = [
  { value: "none", label: "Yok (Kapalı)" },
  { value: "browser", label: "Tarayıcı (speechSynthesis)" },
  { value: "edge_tts", label: "Edge TTS (Ücretsiz)" },
  { value: "openai_compat", label: "OpenAI Uyumlu (OpenAI / Kokoro / Lokal)" },
];

interface VoiceSettingsSectionProps {
  voiceConfig: VoiceConfig;
  voiceStatus: VoiceStatusSnapshot | null;
  connected: boolean;
  onChange: (next: VoiceConfig) => void;
  onTestVoice: (kind: "tts" | "stt", text?: string) => Promise<VoiceTestResponse>;
}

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
    <>
      <section className="card-surface settings-card">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div>
            <h3 className="settings-card-title">Sesli Sohbet (Opt-In)</h3>
            <p className="settings-card-desc">
              Varsayılan olarak kapalıdır. Bir preset seçip kaydettiğinizde mikrofon ve sesli yanıt özellikleri açılır.
            </p>
          </div>
          <span
            className="pill mono"
            style={{
              borderColor: voiceStatus?.active
                ? "var(--emerald-border)"
                : "var(--border-hairline)",
              color: voiceStatus?.active
                ? "var(--emerald-text)"
                : "var(--text-muted)",
            }}
          >
            {voiceStatus?.active ? "Aktif" : "Kapalı"}
          </span>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-enabled-toggle" className="settings-row-label">
              Sesli sohbeti etkinleştir
            </label>
            <div className="settings-row-help">
              Kapalıyken mikrofon izni istenmez ve sohbet çubuğunda kilitli simge gösterilir.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-enabled-toggle">
            <input
              id="voice-enabled-toggle"
              type="checkbox"
              role="switch"
              checked={voiceConfig.enabled}
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  enabled: e.target.checked,
                  mode:
                    e.target.checked && voiceConfig.mode === "off"
                      ? "push_to_talk"
                      : voiceConfig.mode,
                })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div style={{ marginTop: 12 }}>
          <div className="form-label" style={{ marginBottom: 8 }}>
            Tek Tıkla Hazır Profiller
          </div>
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "repeat(auto-fit, minmax(210px, 1fr))",
              gap: 8,
            }}
            role="radiogroup"
            aria-label="Sesli sohbet hazır profilleri"
          >
            {VOICE_PRESETS.map((preset) => {
              const selected = activePresetId === preset.id;
              return (
                <button
                  key={preset.id}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  className={`btn ${selected ? "btn-primary" : ""}`}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "flex-start",
                    textAlign: "left",
                    padding: "10px 12px",
                    height: "auto",
                    gap: 4,
                  }}
                  onClick={() => {
                    setCustomSelected(preset.id === "custom");
                    onChange(preset.apply(voiceConfig));
                  }}
                >
                  <span style={{ fontWeight: 600, fontSize: 12.5 }}>{preset.label}</span>
                  <span
                    style={{
                      fontSize: 11,
                      opacity: selected ? 0.9 : 0.72,
                      fontWeight: 400,
                      lineHeight: 1.35,
                    }}
                  >
                    {preset.summary}
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      </section>

      <section className="card-surface settings-card">
        <h3 className="settings-card-title">Çalışma Modu ve VAD</h3>
        <p className="settings-card-desc">
          Konuşma tetikleme biçimini, otomatik gönderimi ve ses algılama eşiğini ayarlayın.
        </p>

        <div className="form-grid-2">
          <div className="form-field">
            <label htmlFor="voice-mode-select" className="form-label">
              Konuşma Modu
            </label>
            <select
              id="voice-mode-select"
              className="input-field"
              value={voiceConfig.mode}
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  mode: e.target.value as VoiceMode,
                })
              }
            >
              {VOICE_MODES.map((m) => (
                <option key={m.value} value={m.value}>
                  {m.label}
                </option>
              ))}
            </select>
          </div>

          <div className="form-field">
            <label htmlFor="voice-lang-input" className="form-label">
              Dil Kodu (BCP-47)
            </label>
            <input
              id="voice-lang-input"
              type="text"
              className="input-field mono"
              value={voiceConfig.language}
              placeholder="tr-TR"
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  language: e.target.value,
                })
              }
            />
          </div>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-auto-send" className="settings-row-label">
              Transkripsiyonu otomatik gönder
            </label>
            <div className="settings-row-help">
              Kapalıyken konuşma metni sohbet kutusuna yazılır, göndermeden önce düzenleyebilirsiniz.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-auto-send">
            <input
              id="voice-auto-send"
              type="checkbox"
              role="switch"
              checked={voiceConfig.auto_send}
              onChange={(e) =>
                onChange({ ...voiceConfig, auto_send: e.target.checked })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-speak-responses" className="settings-row-label">
              Asistan yanıtlarını sesli oku
            </label>
            <div className="settings-row-help">
              Sesli isteklerden veya aktif moddan gelen yanıtları seçili TTS ile okur.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-speak-responses">
            <input
              id="voice-speak-responses"
              type="checkbox"
              role="switch"
              checked={voiceConfig.speak_responses}
              onChange={(e) =>
                onChange({ ...voiceConfig, speak_responses: e.target.checked })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-barge-in" className="settings-row-label">
              Konuşunca yanıtı kes (Barge-in)
            </label>
            <div className="settings-row-help">
              Asistan konuşurken siz konuşmaya başladığınızda oynatmayı anında durdurur.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-barge-in">
            <input
              id="voice-barge-in"
              type="checkbox"
              role="switch"
              checked={voiceConfig.barge_in}
              onChange={(e) =>
                onChange({ ...voiceConfig, barge_in: e.target.checked })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div className="settings-row">
          <div>
            <label htmlFor="voice-read-code" className="settings-row-label">
              Kod bloklarını sesli oku
            </label>
            <div className="settings-row-help">
              Kapalıyken üç tırnaklı kod blokları özetlenerek atlanır.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-read-code">
            <input
              id="voice-read-code"
              type="checkbox"
              role="switch"
              checked={voiceConfig.read_code_blocks}
              onChange={(e) =>
                onChange({ ...voiceConfig, read_code_blocks: e.target.checked })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div className="form-grid-2" style={{ marginTop: 10 }}>
          <div className="form-field">
            <label htmlFor="voice-vad-threshold" className="form-label">
              VAD Eşiği (RMS: {voiceConfig.vad_threshold.toFixed(3)})
            </label>
            <input
              id="voice-vad-threshold"
              type="range"
              min={0.005}
              max={0.2}
              step={0.005}
              value={voiceConfig.vad_threshold}
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  vad_threshold: Number.parseFloat(e.target.value),
                })
              }
            />
          </div>

          <div className="form-field">
            <label htmlFor="voice-vad-silence" className="form-label">
              Sessizlik Süresi (ms)
            </label>
            <input
              id="voice-vad-silence"
              type="number"
              min={300}
              max={4000}
              step={100}
              className="input-field mono"
              value={voiceConfig.vad_silence_ms}
              onChange={(e) => {
                const val = Number.parseInt(e.target.value, 10);
                if (Number.isFinite(val)) {
                  onChange({ ...voiceConfig, vad_silence_ms: val });
                }
              }}
            />
          </div>
        </div>

        <div className="form-grid-2" style={{ marginTop: 10 }}>
          <div className="form-field">
            <label htmlFor="voice-input-device" className="form-label">
              Mikrofon Cihazı
            </label>
            <div style={{ display: "flex", gap: 6 }}>
              <select
                id="voice-input-device"
                className="input-field"
                value={voiceConfig.input_device_id ?? ""}
                onChange={(e) =>
                  onChange({
                    ...voiceConfig,
                    input_device_id: e.target.value || null,
                  })
                }
              >
                <option value="">Varsayılan Sistem Mikrofonu</option>
                {inputDevices.map((d) => (
                  <option key={d.deviceId} value={d.deviceId}>
                    {d.label}
                  </option>
                ))}
              </select>
              <button
                type="button"
                className="icon-btn"
                title="Cihazları yenile"
                aria-label="Mikrofon cihazlarını yenile"
                onClick={refreshDevices}
              >
                <RefreshCw size={13} />
              </button>
            </div>
          </div>

          <div className="form-field">
            <label htmlFor="voice-barge-in-min-ms" className="form-label">
              Barge-In Min Konuşma (ms)
            </label>
            <input
              id="voice-barge-in-min-ms"
              type="number"
              min={100}
              max={1000}
              step={20}
              className="input-field mono"
              value={voiceConfig.barge_in_min_speech_ms}
              onChange={(e) => {
                const val = Number.parseInt(e.target.value, 10);
                if (Number.isFinite(val)) {
                  onChange({ ...voiceConfig, barge_in_min_speech_ms: val });
                }
              }}
            />
          </div>
        </div>
      </section>

      <section className="card-surface settings-card">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <div>
            <h3 className="settings-card-title">Konuşmayı Metne Çevirme (STT)</h3>
            <p className="settings-card-desc">
              Mikrofon girişini yazıya çeviren sağlayıcı ayarları.
            </p>
          </div>
          {voiceConfig.stt.provider === "openai_compat" &&
            voiceConfig.stt.api_key_env && (
              <span
                className="pill mono"
                style={{
                  borderColor: voiceStatus?.stt_has_key
                    ? "var(--emerald-border)"
                    : "var(--crimson)",
                  color: voiceStatus?.stt_has_key
                    ? "var(--emerald-text)"
                    : "var(--crimson-text)",
                }}
              >
                {voiceStatus?.stt_has_key
                  ? `${voiceConfig.stt.api_key_env} mevcut`
                  : `${voiceConfig.stt.api_key_env} eksik`}
              </span>
            )}
        </div>

        <div className="form-grid-2">
          <div className="form-field">
            <label htmlFor="voice-stt-provider" className="form-label">
              STT Sağlayıcı
            </label>
            <select
              id="voice-stt-provider"
              className="input-field"
              value={voiceConfig.stt.provider}
              onChange={(e) => {
                setCustomSelected(true);
                onChange({
                  ...voiceConfig,
                  stt: {
                    ...voiceConfig.stt,
                    provider: e.target.value as SttProviderKind,
                  },
                });
              }}
            >
              {STT_PROVIDERS.map((p) => (
                <option key={p.value} value={p.value}>
                  {p.label}
                </option>
              ))}
            </select>
          </div>

          <div className="form-field">
            <label htmlFor="voice-stt-model" className="form-label">
              STT Model
            </label>
            <input
              id="voice-stt-model"
              type="text"
              className="input-field mono"
              disabled={voiceConfig.stt.provider !== "openai_compat"}
              placeholder="whisper-large-v3-turbo"
              value={voiceConfig.stt.model}
              onChange={(e) => {
                setCustomSelected(true);
                onChange({
                  ...voiceConfig,
                  stt: { ...voiceConfig.stt, model: e.target.value },
                });
              }}
            />
          </div>
        </div>

        {voiceConfig.stt.provider === "browser" && !browserSttSupported && (
          <div className="notice-line error" role="status">
            Bu tarayıcı/WebView içinde Web Speech API (SpeechRecognition) bulunamadı. Groq Whisper veya Lokal Whisper seçebilirsiniz.
          </div>
        )}

        {voiceConfig.stt.provider === "openai_compat" && (
          <div className="form-grid-2">
            <div className="form-field">
              <label htmlFor="voice-stt-url" className="form-label">
                STT Base URL
              </label>
              <input
                id="voice-stt-url"
                type="text"
                className="input-field mono"
                placeholder="https://api.groq.com/openai/v1"
                value={voiceConfig.stt.base_url}
                onChange={(e) => {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    stt: { ...voiceConfig.stt, base_url: e.target.value },
                  });
                }}
              />
            </div>

            <div className="form-field">
              <label htmlFor="voice-stt-env" className="form-label">
                API Key Ortam Değişkeni
              </label>
              <input
                id="voice-stt-env"
                type="text"
                className="input-field mono"
                placeholder="GROQ_API_KEY"
                value={voiceConfig.stt.api_key_env}
                onChange={(e) => {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    stt: { ...voiceConfig.stt, api_key_env: e.target.value },
                  });
                }}
              />
            </div>
          </div>
        )}

        <div className="settings-row">
          <div>
            <label htmlFor="voice-stt-hallucinations" className="settings-row-label">
              Halüsinasyon Filtresi
            </label>
            <div className="settings-row-help">
              Sessiz ortamlarda Whisper'ın ürettiği hayalet ifadeleri otomatik olarak eler.
            </div>
          </div>
          <label className="switch-control" htmlFor="voice-stt-hallucinations">
            <input
              id="voice-stt-hallucinations"
              type="checkbox"
              role="switch"
              checked={voiceConfig.stt.filter_hallucinations}
              onChange={(e) =>
                onChange({
                  ...voiceConfig,
                  stt: {
                    ...voiceConfig.stt,
                    filter_hallucinations: e.target.checked,
                  },
                })
              }
            />
            <span className="switch-track" aria-hidden="true" />
          </label>
        </div>

        <div className="form-grid-2" style={{ marginTop: 10 }}>
          <div className="form-field">
            <label htmlFor="voice-stt-preroll" className="form-label">
              Pre-Roll Tamponu (ms)
            </label>
            <input
              id="voice-stt-preroll"
              type="number"
              min={0}
              max={1000}
              step={50}
              className="input-field mono"
              value={voiceConfig.stt.pre_roll_ms}
              onChange={(e) => {
                const val = Number.parseInt(e.target.value, 10);
                if (Number.isFinite(val)) {
                  onChange({
                    ...voiceConfig,
                    stt: { ...voiceConfig.stt, pre_roll_ms: val },
                  });
                }
              }}
            />
          </div>

          <div className="form-field">
            <label htmlFor="voice-stt-vocab" className="form-label">
              Alan Sözlüğü (virgülle ayırın)
            </label>
            <input
              id="voice-stt-vocab"
              type="text"
              className="input-field mono"
              placeholder="Fero, SQLite, Tauri, WebSocket"
              value={vocabDraft}
              onChange={(e) => {
                const raw = e.target.value;
                setVocabDraft(raw);
                const parsed = raw
                  .split(",")
                  .map((s) => s.trim())
                  .filter(Boolean);
                onChange({
                  ...voiceConfig,
                  stt: { ...voiceConfig.stt, domain_vocabulary: parsed },
                });
              }}
            />
          </div>
        </div>
      </section>

      <section className="card-surface settings-card">
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <div>
            <h3 className="settings-card-title">Metni Sese Çevirme (TTS)</h3>
            <p className="settings-card-desc">
              Asistan yanıtlarını seslendiren sağlayıcı ve ses tonu ayarları.
            </p>
          </div>
          {voiceConfig.tts.provider === "openai_compat" &&
            voiceConfig.tts.api_key_env && (
              <span
                className="pill mono"
                style={{
                  borderColor: voiceStatus?.tts_has_key
                    ? "var(--emerald-border)"
                    : "var(--crimson)",
                  color: voiceStatus?.tts_has_key
                    ? "var(--emerald-text)"
                    : "var(--crimson-text)",
                }}
              >
                {voiceStatus?.tts_has_key
                  ? `${voiceConfig.tts.api_key_env} mevcut`
                  : `${voiceConfig.tts.api_key_env} eksik`}
              </span>
            )}
        </div>

        <div className="form-grid-3">
          <div className="form-field">
            <label htmlFor="voice-tts-provider" className="form-label">
              TTS Sağlayıcı
            </label>
            <select
              id="voice-tts-provider"
              className="input-field"
              value={voiceConfig.tts.provider}
              onChange={(e) => {
                setCustomSelected(true);
                onChange({
                  ...voiceConfig,
                  tts: {
                    ...voiceConfig.tts,
                    provider: e.target.value as TtsProviderKind,
                  },
                });
              }}
            >
              {TTS_PROVIDERS.map((p) => (
                <option key={p.value} value={p.value}>
                  {p.label}
                </option>
              ))}
            </select>
          </div>

          <div className="form-field">
            <label htmlFor="voice-tts-voice" className="form-label">
              Ses (Voice)
            </label>
            <input
              id="voice-tts-voice"
              type="text"
              className="input-field mono"
              placeholder="tr-TR-AhmetNeural"
              value={voiceConfig.tts.voice}
              onChange={(e) => {
                setCustomSelected(true);
                onChange({
                  ...voiceConfig,
                  tts: { ...voiceConfig.tts, voice: e.target.value },
                });
              }}
            />
          </div>

          <div className="form-field">
            <label htmlFor="voice-tts-speed" className="form-label">
              Hız ({voiceConfig.tts.speed.toFixed(2)}x)
            </label>
            <input
              id="voice-tts-speed"
              type="number"
              min={0.5}
              max={2.0}
              step={0.05}
              className="input-field mono"
              value={voiceConfig.tts.speed}
              onChange={(e) => {
                const val = Number.parseFloat(e.target.value);
                if (Number.isFinite(val)) {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    tts: { ...voiceConfig.tts, speed: val },
                  });
                }
              }}
            />
          </div>
        </div>

        {voiceConfig.tts.provider === "browser" && !browserTtsSupported && (
          <div className="notice-line error" role="status">
            Bu ortamda Tarayıcı speechSynthesis API desteklenmiyor. Edge TTS kullanabilirsiniz.
          </div>
        )}

        {voiceConfig.tts.provider === "openai_compat" && (
          <div className="form-grid-3">
            <div className="form-field">
              <label htmlFor="voice-tts-url" className="form-label">
                TTS Base URL
              </label>
              <input
                id="voice-tts-url"
                type="text"
                className="input-field mono"
                placeholder="https://api.openai.com/v1"
                value={voiceConfig.tts.base_url}
                onChange={(e) => {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    tts: { ...voiceConfig.tts, base_url: e.target.value },
                  });
                }}
              />
            </div>

            <div className="form-field">
              <label htmlFor="voice-tts-model" className="form-label">
                TTS Model
              </label>
              <input
                id="voice-tts-model"
                type="text"
                className="input-field mono"
                placeholder="tts-1"
                value={voiceConfig.tts.model}
                onChange={(e) => {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    tts: { ...voiceConfig.tts, model: e.target.value },
                  });
                }}
              />
            </div>

            <div className="form-field">
              <label htmlFor="voice-tts-env" className="form-label">
                API Key Ortam Değişkeni
              </label>
              <input
                id="voice-tts-env"
                type="text"
                className="input-field mono"
                placeholder="OPENAI_API_KEY"
                value={voiceConfig.tts.api_key_env}
                onChange={(e) => {
                  setCustomSelected(true);
                  onChange({
                    ...voiceConfig,
                    tts: { ...voiceConfig.tts, api_key_env: e.target.value },
                  });
                }}
              />
            </div>
          </div>
        )}
      </section>

      <section className="card-surface settings-card">
        <h3 className="settings-card-title">Donanım ve Ses Testi</h3>
        <p className="settings-card-desc">
          Değişiklikleri kaydettikten sonra ses çıkışını doğrulayın veya mikrofon giriş seviyesini ölçün.
        </p>

        <div style={{ display: "flex", gap: 10, flexWrap: "wrap", alignItems: "center" }}>
          <button
            type="button"
            className={`btn ${micTesting ? "btn-primary" : ""}`}
            onClick={() => void handleToggleMicTest()}
          >
            {micTesting ? <MicOff size={13} /> : <Mic size={13} />}
            {micTesting ? "Mikrofon Testini Durdur" : "Mikrofonu Test Et"}
          </button>

          <button
            type="button"
            className="btn"
            disabled={!connected || ttsTesting}
            onClick={() => void handleTestVoice()}
          >
            {ttsTesting ? (
              <Loader2 size={13} className="spin" />
            ) : (
              <Volume2 size={13} />
            )}
            {ttsTesting ? "Test ediliyor..." : "Sesi Test Et"}
          </button>
        </div>

        {micTesting && (
          <div style={{ marginTop: 12 }}>
            <div
              style={{
                display: "flex",
                justifyContent: "space-between",
                fontSize: 11.5,
                marginBottom: 4,
              }}
              className="mono"
            >
              <span>Canlı Mikrofon Seviyesi (RMS: {micRms.toFixed(3)})</span>
              <span>VAD Eşiği: {voiceConfig.vad_threshold.toFixed(3)}</span>
            </div>
            <div
              role="progressbar"
              aria-label="Canlı mikrofon ses seviyesi"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={rmsPct}
              style={{
                position: "relative",
                height: 10,
                borderRadius: 999,
                background: "var(--bg-surface-2, rgba(255,255,255,0.08))",
                overflow: "hidden",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div
                style={{
                  width: `${rmsPct}%`,
                  height: "100%",
                  background:
                    micRms >= voiceConfig.vad_threshold
                      ? "var(--emerald, #10b981)"
                      : "var(--accent-cyan, #22d3ee)",
                  transition: "width 60ms linear",
                }}
              />
              <div
                aria-hidden="true"
                style={{
                  position: "absolute",
                  top: 0,
                  bottom: 0,
                  left: `${thresholdPct}%`,
                  width: 2,
                  background: "var(--amber, #f59e0b)",
                }}
              />
            </div>
          </div>
        )}

        {micError && (
          <div className="notice-line error" role="status" style={{ marginTop: 10 }}>
            {micError}
          </div>
        )}

        {ttsTestMsg && (
          <div
            role="status"
            aria-live="polite"
            className={`notice-line ${ttsTestMsg.kind === "err" ? "error" : ""}`}
            style={{
              marginTop: 10,
              borderLeftColor:
                ttsTestMsg.kind === "ok" ? "var(--emerald)" : "var(--crimson)",
              color:
                ttsTestMsg.kind === "ok"
                  ? "var(--emerald-text)"
                  : "var(--crimson-text)",
            }}
          >
            {ttsTestMsg.text}
          </div>
        )}
      </section>
    </>
  );
}
