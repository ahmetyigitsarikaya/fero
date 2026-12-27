//! General voice mode/VAD/barge-in toggles and STT provider configuration form.

import type { Dispatch, SetStateAction } from "react";
import { RefreshCw } from "lucide-react";
import type { SttProviderKind, VoiceConfig, VoiceMode, VoiceStatusSnapshot } from "../../lib/rpcClient";
import { STT_PROVIDERS, VOICE_MODES } from "./voicePresets";

export interface GeneralVoiceAndSttFormProps {
  voiceConfig: VoiceConfig;
  voiceStatus: VoiceStatusSnapshot | null;
  onChange: (next: VoiceConfig) => void;
  setCustomSelected: Dispatch<SetStateAction<boolean>>;
  inputDevices: { deviceId: string; label: string }[];
  refreshDevices: () => void;
  browserSttSupported: boolean;
  vocabDraft: string;
  setVocabDraft: Dispatch<SetStateAction<string>>;
}

export function GeneralVoiceAndSttForm({
  voiceConfig,
  voiceStatus,
  onChange,
  setCustomSelected,
  inputDevices,
  refreshDevices,
  browserSttSupported,
  vocabDraft,
  setVocabDraft,
}: GeneralVoiceAndSttFormProps) {
  return (
    <>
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


    </>
  );
}
