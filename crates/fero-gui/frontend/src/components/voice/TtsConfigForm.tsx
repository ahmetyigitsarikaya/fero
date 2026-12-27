//! TTS provider configuration form (Browser, Edge TTS, OpenAI-compat, Chatterbox).

import type { Dispatch, SetStateAction } from "react";
import type { TtsProviderKind, VoiceConfig, VoiceStatusSnapshot } from "../../lib/rpcClient";
import { TTS_PROVIDERS } from "./voicePresets";

export interface TtsConfigFormProps {
  voiceConfig: VoiceConfig;
  voiceStatus: VoiceStatusSnapshot | null;
  browserTtsSupported: boolean;
  onChange: (next: VoiceConfig) => void;
  setCustomSelected: Dispatch<SetStateAction<boolean>>;
}

export function TtsConfigForm({
  voiceConfig,
  voiceStatus,
  browserTtsSupported,
  onChange,
  setCustomSelected,
}: TtsConfigFormProps) {
  return (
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

  );
}
