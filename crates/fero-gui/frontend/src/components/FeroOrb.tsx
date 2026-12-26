import { useEffect, useRef } from "react";
import {
  Keyboard,
  Maximize2,
  Mic,
  MicOff,
  Minimize2,
  PhoneOff,
  Square,
} from "lucide-react";
import type { VoicePhase } from "../store/useFeroStore";

export interface OrbMicBands {
  rms: number;
  bass: number;
  mid: number;
  high: number;
}

interface FeroOrbProps {
  phase: VoicePhase;
  micBands: OrbMicBands;
  ttsLevel: number;
  hasActiveTools: boolean;
  interimTranscript?: string;
  lastSpokenText?: string;
  lastError?: string | null;
  micMuted: boolean;
  focused: boolean;
  keyboardOpen: boolean;
  onOrbClick: () => void;
  onToggleMute: () => void;
  onInterrupt: () => void;
  onToggleKeyboard: () => void;
  onToggleFocus: () => void;
  onExitVoiceMode: () => void;
}

interface Particle {
  angle: number;
  radiusFactor: number;
  speed: number;
  size: number;
  hueOffset: number;
  isToolSpark: boolean;
}

const PHASE_LABELS: Record<VoicePhase, string> = {
  idle: "Hazır",
  listening: "Dinliyor...",
  transcribing: "Anlıyor...",
  thinking: "Düşünüyor...",
  speaking: "Konuşuyor — kesmek için konuşun",
  interrupted: "Durduruldu",
  muted: "Sessiz",
};

function createParticles(): Particle[] {
  const list: Particle[] = [];
  for (let i = 0; i < 24; i += 1) {
    list.push({
      angle: (Math.PI * 2 * i) / 24,
      radiusFactor: 0.42 + ((i * 17) % 45) / 100,
      speed: (i % 2 === 0 ? 1 : -1) * (0.25 + ((i * 13) % 35) / 100),
      size: 1.1 + ((i * 7) % 14) / 10,
      hueOffset: (i * 19) % 40,
      isToolSpark: i % 4 === 0,
    });
  }
  return list;
}

export function FeroOrb({
  phase,
  micBands,
  ttsLevel,
  hasActiveTools,
  interimTranscript,
  lastSpokenText,
  lastError,
  micMuted,
  focused,
  keyboardOpen,
  onOrbClick,
  onToggleMute,
  onInterrupt,
  onToggleKeyboard,
  onToggleFocus,
  onExitVoiceMode,
}: FeroOrbProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const livePropsRef = useRef({
    phase,
    micBands,
    ttsLevel,
    hasActiveTools,
    micMuted,
  });

  useEffect(() => {
    livePropsRef.current = {
      phase,
      micBands,
      ttsLevel,
      hasActiveTools,
      micMuted,
    };
  }, [phase, micBands, ttsLevel, hasActiveTools, micMuted]);

  const sizePx = focused ? 210 : 128;

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const particles = createParticles();
    const reducedMotionQuery =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-reduced-motion: reduce)")
        : null;

    let rafId = 0;
    let time = 0;
    let lastTs = performance.now();
    let smoothEnergy = 0.08;
    let smoothBass = 0;
    let smoothMid = 0;
    let smoothHigh = 0;
    let hidden = typeof document !== "undefined" ? document.hidden : false;

    const syncCanvasSize = () => {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const targetW = Math.round(sizePx * dpr);
      const targetH = Math.round(sizePx * dpr);
      if (canvas.width !== targetW || canvas.height !== targetH) {
        canvas.width = targetW;
        canvas.height = targetH;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };

    const drawFrame = (now: number) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;
      const reducedMotion = reducedMotionQuery?.matches ?? false;
      if (!reducedMotion) {
        time += dt;
      }

      const {
        phase: curPhase,
        micBands: bands,
        ttsLevel: tts,
        hasActiveTools: toolsActive,
        micMuted: muted,
      } = livePropsRef.current;

      const effectivePhase: VoicePhase = muted && curPhase === "idle" ? "muted" : curPhase;
      const targetEnergy =
        effectivePhase === "speaking"
          ? Math.max(0.24, Math.min(1, tts * 1.15))
          : effectivePhase === "listening"
            ? Math.max(0.18, Math.min(1, bands.rms * 6.5))
            : effectivePhase === "transcribing"
              ? 0.42
              : effectivePhase === "thinking"
                ? 0.34
                : effectivePhase === "interrupted"
                  ? 0.5
                  : effectivePhase === "muted"
                    ? 0.03
                    : 0.1;

      smoothEnergy += (targetEnergy - smoothEnergy) * 0.14;
      smoothBass += (bands.bass - smoothBass) * 0.16;
      smoothMid += (bands.mid - smoothMid) * 0.16;
      smoothHigh += (bands.high - smoothHigh) * 0.16;

      syncCanvasSize();
      const cx = sizePx / 2;
      const cy = sizePx / 2;
      const radius = sizePx * 0.41;

      ctx.clearRect(0, 0, sizePx, sizePx);

      // Outer ambient halo
      const haloColor =
        effectivePhase === "interrupted"
          ? "rgba(245, 158, 11, 0.24)"
          : effectivePhase === "thinking"
            ? "rgba(129, 140, 248, 0.24)"
            : effectivePhase === "muted"
              ? "rgba(100, 116, 139, 0.12)"
              : "rgba(0, 229, 255, 0.22)";

      const haloGrad = ctx.createRadialGradient(
        cx,
        cy,
        radius * 0.65,
        cx,
        cy,
        radius * (1.28 + smoothEnergy * 0.2),
      );
      haloGrad.addColorStop(0, haloColor);
      haloGrad.addColorStop(1, "rgba(0, 0, 0, 0)");
      ctx.fillStyle = haloGrad;
      ctx.beginPath();
      ctx.arc(cx, cy, radius * 1.48, 0, Math.PI * 2);
      ctx.fill();

      // Clip to obsidian sphere
      ctx.save();
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.clip();

      // Deep obsidian base gradient
      const baseGrad = ctx.createRadialGradient(
        cx - radius * 0.28,
        cy - radius * 0.3,
        radius * 0.08,
        cx,
        cy,
        radius,
      );
      baseGrad.addColorStop(0, "#141d33");
      baseGrad.addColorStop(0.55, "#090d18");
      baseGrad.addColorStop(1, "#04060b");
      ctx.fillStyle = baseGrad;
      ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);

      // Multi-layer organic flowing plasma waves
      ctx.globalCompositeOperation = "screen";
      const wavePalette =
        effectivePhase === "interrupted"
          ? ["rgba(245, 158, 11, 0.55)", "rgba(239, 68, 68, 0.4)", "rgba(56, 189, 248, 0.3)"]
          : effectivePhase === "thinking"
            ? ["rgba(99, 102, 241, 0.55)", "rgba(168, 85, 247, 0.45)", "rgba(0, 229, 255, 0.35)"]
            : effectivePhase === "muted"
              ? ["rgba(100, 116, 139, 0.24)", "rgba(71, 85, 105, 0.2)", "rgba(56, 189, 248, 0.14)"]
              : ["rgba(0, 229, 255, 0.58)", "rgba(14, 165, 233, 0.48)", "rgba(99, 102, 241, 0.42)"];

      const ampScale = 0.08 + smoothEnergy * 0.24;
      for (let layer = 0; layer < 3; layer += 1) {
        const layerSpeed = (1.1 + layer * 0.45) * (effectivePhase === "transcribing" ? 2.1 : 1);
        const freq = 2.2 + layer * 0.9;
        const bandMod =
          layer === 0 ? smoothBass : layer === 1 ? smoothMid : smoothHigh;
        const waveAmp = radius * (ampScale + bandMod * 0.16);

        ctx.beginPath();
        const startX = cx - radius - 4;
        const endX = cx + radius + 4;
        ctx.moveTo(startX, cy + radius);
        for (let x = startX; x <= endX; x += 3) {
          const normX = (x - cx) / radius;
          const yOffset =
            Math.sin(normX * freq + time * layerSpeed + layer * 1.7) * waveAmp * 0.6 +
            Math.cos(normX * (freq * 1.6) - time * layerSpeed * 0.8 + layer) * waveAmp * 0.4;
          const y = cy + (layer - 1) * radius * 0.14 + yOffset;
          ctx.lineTo(x, y);
        }
        ctx.lineTo(endX, cy + radius);
        ctx.closePath();

        const waveGrad = ctx.createLinearGradient(cx, cy - radius * 0.5, cx, cy + radius);
        waveGrad.addColorStop(0, wavePalette[layer]);
        waveGrad.addColorStop(1, "rgba(0, 0, 0, 0)");
        ctx.fillStyle = waveGrad;
        ctx.fill();
      }

      // Orbital particles & tool/subagent sparks
      for (const p of particles) {
        if (p.isToolSpark && !toolsActive && effectivePhase === "idle") continue;
        const orbitSpeed =
          p.speed * (0.65 + smoothEnergy * 1.8) * (reducedMotion ? 0 : 1);
        const a = p.angle + time * orbitSpeed;
        const r = radius * (p.radiusFactor + Math.sin(time * 2 + p.angle) * 0.05);
        const px = cx + Math.cos(a) * r;
        const py = cy + Math.sin(a) * r * 0.78;
        const alpha = p.isToolSpark && toolsActive ? 0.85 : 0.25 + smoothEnergy * 0.55;

        ctx.fillStyle =
          p.isToolSpark && toolsActive
            ? `rgba(245, 158, 11, ${alpha.toFixed(2)})`
            : `hsla(${192 + p.hueOffset}, 95%, 68%, ${alpha.toFixed(2)})`;
        ctx.beginPath();
        ctx.arc(px, py, p.size * (0.85 + smoothEnergy * 0.5), 0, Math.PI * 2);
        ctx.fill();
      }

      // Specular glass highlight
      ctx.globalCompositeOperation = "source-over";
      const specGrad = ctx.createRadialGradient(
        cx - radius * 0.35,
        cy - radius * 0.38,
        1,
        cx - radius * 0.25,
        cy - radius * 0.28,
        radius * 0.6,
      );
      specGrad.addColorStop(0, "rgba(255, 255, 255, 0.28)");
      specGrad.addColorStop(1, "rgba(255, 255, 255, 0)");
      ctx.fillStyle = specGrad;
      ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);

      ctx.restore();

      // Luminous Fresnel rim refraction
      ctx.save();
      const rimGrad = ctx.createLinearGradient(
        cx - radius,
        cy - radius,
        cx + radius,
        cy + radius,
      );
      if (effectivePhase === "interrupted") {
        rimGrad.addColorStop(0, "rgba(251, 191, 36, 0.85)");
        rimGrad.addColorStop(1, "rgba(239, 68, 68, 0.65)");
      } else if (effectivePhase === "muted") {
        rimGrad.addColorStop(0, "rgba(148, 163, 184, 0.35)");
        rimGrad.addColorStop(1, "rgba(71, 85, 105, 0.25)");
      } else {
        rimGrad.addColorStop(0, "rgba(0, 229, 255, 0.88)");
        rimGrad.addColorStop(0.5, "rgba(56, 189, 248, 0.6)");
        rimGrad.addColorStop(1, "rgba(99, 102, 241, 0.85)");
      }
      ctx.strokeStyle = rimGrad;
      ctx.lineWidth = 1.6 + smoothEnergy * 1.4;
      ctx.beginPath();
      ctx.arc(cx, cy, radius - 0.5, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();

      if (!hidden && !reducedMotion) {
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    const onVisibility = () => {
      hidden = document.hidden;
      if (!hidden && !(reducedMotionQuery?.matches ?? false)) {
        lastTs = performance.now();
        cancelAnimationFrame(rafId);
        rafId = requestAnimationFrame(drawFrame);
      } else if (hidden) {
        cancelAnimationFrame(rafId);
      }
    };

    document.addEventListener("visibilitychange", onVisibility);
    rafId = requestAnimationFrame(drawFrame);

    return () => {
      cancelAnimationFrame(rafId);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [sizePx]);

  const effectivePhase: VoicePhase = micMuted && phase === "idle" ? "muted" : phase;
  const statusLabel = PHASE_LABELS[effectivePhase];
  const captionText =
    lastError ||
    (interimTranscript?.trim() ? interimTranscript.trim() : "") ||
    (phase === "speaking" && lastSpokenText?.trim() ? lastSpokenText.trim() : "") ||
    "Küreye tıklayarak konuşun veya kesmek için dokunun";

  const canInterrupt = phase === "speaking" || phase === "thinking";

  return (
    <div
      className="fero-orb-dock"
      style={{
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        gap: 10,
        padding: focused ? "22px 18px 16px" : "14px 16px 12px",
        borderRadius: 16,
        background:
          "radial-gradient(circle at 50% 28%, rgba(14, 165, 233, 0.08), rgba(15, 18, 26, 0.94) 68%)",
        border: "1px solid var(--border-hairline)",
        marginBottom: 8,
        transition: "padding 180ms ease",
      }}
    >
      <button
        type="button"
        onClick={onOrbClick}
        aria-label={
          phase === "speaking"
            ? "Konuşmayı kes"
            : phase === "listening"
              ? "Dinlemeyi durdur"
              : "Konuşmayı başlat"
        }
        title={
          phase === "speaking"
            ? "Konuşmayı kes"
            : phase === "listening"
              ? "Dinlemeyi bitir"
              : "Konuşmak için tıklayın"
        }
        style={{
          width: sizePx,
          height: sizePx,
          borderRadius: "999px",
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "center",
          position: "relative",
          background: "transparent",
          border: "none",
          padding: 0,
        }}
      >
        <canvas
          ref={canvasRef}
          style={{
            width: sizePx,
            height: sizePx,
            display: "block",
            pointerEvents: "none",
          }}
        />
      </button>

      <div
        style={{
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          gap: 3,
          maxWidth: "100%",
          textAlign: "center",
        }}
      >
        <span
          className="mono"
          style={{
            fontSize: 11.5,
            fontWeight: 600,
            color:
              effectivePhase === "interrupted"
                ? "var(--amber)"
                : effectivePhase === "listening" || effectivePhase === "speaking"
                  ? "var(--accent-cyan)"
                  : "var(--text-secondary)",
          }}
        >
          {statusLabel}
        </span>
        <span
          aria-live="polite"
          style={{
            fontSize: 12,
            color: lastError ? "var(--crimson-text)" : "var(--text-muted)",
            maxWidth: 520,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
          title={captionText}
        >
          {captionText}
        </span>
      </div>

      <div
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: 8,
          marginTop: 2,
        }}
      >
        <button
          type="button"
          className="icon-btn"
          onClick={onToggleMute}
          title={micMuted ? "Mikrofonu Aç" : "Mikrofon Sustur"}
          aria-label={micMuted ? "Mikrofonu Aç" : "Mikrofon Sustur"}
          aria-pressed={micMuted}
          style={{
            width: 34,
            height: 34,
            borderRadius: "999px",
            border: `1px solid ${micMuted ? "rgba(239, 68, 68, 0.4)" : "var(--border-hairline)"}`,
            background: micMuted ? "var(--crimson-bg)" : "rgba(255,255,255,0.04)",
            color: micMuted ? "var(--crimson-text)" : "var(--text-secondary)",
          }}
        >
          {micMuted ? <MicOff size={14} /> : <Mic size={14} />}
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onInterrupt}
          title="Şimdi Kes / Sustur"
          aria-label="Şimdi Kes / Sustur"
          style={{
            width: 34,
            height: 34,
            borderRadius: "999px",
            border: `1px solid ${canInterrupt ? "rgba(245, 158, 11, 0.55)" : "var(--border-hairline)"}`,
            background: canInterrupt ? "var(--amber-bg)" : "rgba(255,255,255,0.04)",
            color: canInterrupt ? "var(--amber)" : "var(--text-secondary)",
          }}
        >
          <Square size={13} fill={canInterrupt ? "currentColor" : "none"} />
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onToggleKeyboard}
          title={keyboardOpen ? "Klavyeyi Gizle" : "Klavyeyi Aç"}
          aria-label={keyboardOpen ? "Klavyeyi Gizle" : "Klavyeyi Aç"}
          aria-pressed={keyboardOpen}
          style={{
            width: 34,
            height: 34,
            borderRadius: "999px",
            border: `1px solid ${keyboardOpen ? "var(--border-accent)" : "var(--border-hairline)"}`,
            background: keyboardOpen ? "var(--bg-active)" : "rgba(255,255,255,0.04)",
            color: keyboardOpen ? "var(--accent-cyan)" : "var(--text-secondary)",
          }}
        >
          <Keyboard size={14} />
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onToggleFocus}
          title={focused ? "Normal Boyut" : "Odak Modu"}
          aria-label={focused ? "Normal Boyut" : "Odak Modu"}
          aria-pressed={focused}
          style={{
            width: 34,
            height: 34,
            borderRadius: "999px",
            border: `1px solid ${focused ? "var(--border-accent)" : "var(--border-hairline)"}`,
            background: focused ? "var(--bg-active)" : "rgba(255,255,255,0.04)",
            color: focused ? "var(--accent-cyan)" : "var(--text-secondary)",
          }}
        >
          {focused ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
        </button>

        <button
          type="button"
          className="icon-btn"
          onClick={onExitVoiceMode}
          title="Ses Modundan Çık"
          aria-label="Ses Modundan Çık"
          style={{
            width: 34,
            height: 34,
            borderRadius: "999px",
            border: "1px solid var(--border-hairline)",
            background: "rgba(255,255,255,0.04)",
            color: "var(--text-secondary)",
          }}
        >
          <PhoneOff size={14} />
        </button>
      </div>
    </div>
  );
}
