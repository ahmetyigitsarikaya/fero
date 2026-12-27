//! Live microphone RMS meter & TTS/endpoint test panel.

import { Loader2, Mic, MicOff, Volume2 } from "lucide-react";
import type { VoiceConfig } from "../../lib/rpcClient";

export interface AudioDeviceTestPanelProps {
  voiceConfig: VoiceConfig;
  connected: boolean;
  micTesting: boolean;
  micRms: number;
  rmsPct: number;
  thresholdPct: number;
  micError: string | null;
  ttsTesting: boolean;
  ttsTestMsg: { kind: "ok" | "err"; text: string } | null;
  onToggleMicTest: () => Promise<void>;
  onTestVoice: () => Promise<void>;
}

export function AudioDeviceTestPanel({
  voiceConfig,
  connected,
  micTesting,
  micRms,
  rmsPct,
  thresholdPct,
  micError,
  ttsTesting,
  ttsTestMsg,
  onToggleMicTest,
  onTestVoice,
}: AudioDeviceTestPanelProps) {
  const handleToggleMicTest = onToggleMicTest;
  const handleTestVoice = onTestVoice;
  return (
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
  );
}
