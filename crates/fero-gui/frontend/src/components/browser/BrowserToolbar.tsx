//! Browser sandbox control toolbar: status badge, viewport presets, element picker, pause/close, and URL bar.

import type React from "react";
import type { Dispatch, SetStateAction } from "react";
import {
  Bot,
  ChevronDown,
  ChevronUp,
  Crosshair,
  Eye,
  EyeOff,
  Globe,
  Hand,
  Loader2,
  Power,
  Send,
  Terminal,
} from "lucide-react";
import type { BrowserSandboxState } from "../../store/useFeroStore";
import { VIEWPORT_PRESETS, type ViewportPreset } from "./browserUtils";

export interface BrowserToolbarProps {
  browser: BrowserSandboxState;
  connected: boolean;
  statusMeta: { label: string; dotColor: string; borderColor: string; textColor: string };
  busyAction: string | null;
  activePreset: ViewportPreset;
  pickMode: boolean;
  setPickMode: Dispatch<SetStateAction<boolean>>;
  consoleOpen: boolean;
  setConsoleOpen: Dispatch<SetStateAction<boolean>>;
  totalErrorCount: number;
  urlInput: string;
  setUrlInput: Dispatch<SetStateAction<string>>;
  setUrlFocused: Dispatch<SetStateAction<boolean>>;
  onUrlSubmit: (e: React.FormEvent) => Promise<void>;
  onSelectViewportPreset: (preset: ViewportPreset) => Promise<void>;
  onTogglePause: () => Promise<void>;
  onCloseBrowser: () => Promise<void>;
}

export function BrowserToolbar({
  browser,
  connected,
  statusMeta,
  busyAction,
  activePreset,
  pickMode,
  setPickMode,
  consoleOpen,
  setConsoleOpen,
  totalErrorCount,
  urlInput,
  setUrlInput,
  setUrlFocused,
  onUrlSubmit,
  onSelectViewportPreset,
  onTogglePause,
  onCloseBrowser,
}: BrowserToolbarProps) {
  const handleUrlSubmit = onUrlSubmit;
  const handleSelectViewportPreset = onSelectViewportPreset;
  const handleTogglePause = onTogglePause;
  const handleCloseBrowser = onCloseBrowser;
  return (
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 8,
          padding: "10px 12px",
          backgroundColor: "var(--bg-panel)",
          borderBottom: "1px solid var(--border-hairline)",
          flexShrink: 0,
        }}
      >
        {/* Row 1: Status Badge + Controls */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <span
              role="status"
              aria-live="polite"
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                height: 26,
                padding: "0 9px",
                borderRadius: "var(--radius-sm)",
                border: `1px solid ${statusMeta.borderColor}`,
                backgroundColor: "var(--bg-canvas)",
                color: statusMeta.textColor,
                fontSize: 11.5,
                fontWeight: 500,
                whiteSpace: "nowrap",
              }}
            >
              <span
                aria-hidden="true"
                style={{
                  width: 7,
                  height: 7,
                  borderRadius: "50%",
                  backgroundColor: statusMeta.dotColor,
                  boxShadow: browser.active
                    ? `0 0 6px ${statusMeta.dotColor}`
                    : "none",
                }}
              />
              {statusMeta.label}
            </span>

            {browser.active && (
              <span
                className="mono"
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  fontSize: 11,
                  color: "var(--text-muted)",
                  whiteSpace: "nowrap",
                }}
                title={
                  browser.headless
                    ? "Arka planda gizli sandbox tarayıcı çalışıyor"
                    : "Masaüstünde görünür tarayıcı penceresi açık"
                }
              >
                {browser.headless ? (
                  <EyeOff size={12} strokeWidth={1.7} />
                ) : (
                  <Eye size={12} strokeWidth={1.7} />
                )}
                {browser.headless ? "Gizli Sandbox" : "Görünür Pencere"}
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {/* Responsive Viewport Switcher */}
            {browser.active && (
              <div
                role="group"
                aria-label="Ekran boyutu önayarları"
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  height: 28,
                  padding: 2,
                  gap: 2,
                  borderRadius: "var(--radius-sm)",
                  backgroundColor: "var(--bg-canvas)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                {VIEWPORT_PRESETS.map((preset) => {
                  const Icon = preset.icon;
                  const isActive = activePreset === preset.id;
                  const isBusy = busyAction === `viewport:${preset.id}`;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      disabled={!connected || busyAction !== null}
                      aria-pressed={isActive}
                      aria-label={`${preset.label} (${preset.dims})`}
                      title={`${preset.label} (${preset.dims})`}
                      onClick={() => void handleSelectViewportPreset(preset.id)}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        justifyContent: "center",
                        width: 24,
                        height: 22,
                        borderRadius: 4,
                        backgroundColor: isActive ? "var(--bg-active)" : "transparent",
                        border: isActive
                          ? "1px solid var(--border-accent)"
                          : "1px solid transparent",
                        color: isActive ? "var(--accent-cyan)" : "var(--text-secondary)",
                      }}
                    >
                      {isBusy ? (
                        <Loader2 size={11} className="spin" />
                      ) : (
                        <Icon size={12} strokeWidth={1.8} />
                      )}
                    </button>
                  );
                })}
              </div>
            )}

            {/* Element Picker Toggle */}
            {browser.active && (
              <button
                type="button"
                disabled={!connected}
                aria-pressed={pickMode}
                title="Sayfadan bir öğe seçip sohbete ekle"
                onClick={() => setPickMode((v) => !v)}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  height: 28,
                  padding: "0 9px",
                  borderRadius: "var(--radius-sm)",
                  fontSize: 11.5,
                  fontWeight: 500,
                  border: pickMode
                    ? "1px solid var(--border-accent)"
                    : "1px solid var(--border-hairline)",
                  backgroundColor: pickMode ? "var(--bg-active)" : "var(--bg-canvas)",
                  color: pickMode ? "var(--accent-cyan)" : "var(--text-secondary)",
                }}
              >
                <Crosshair size={12} strokeWidth={1.8} />
                <span>Öğeyi Seç</span>
              </button>
            )}

            {browser.active && (
              <button
                type="button"
                disabled={!connected || busyAction !== null}
                onClick={() => void handleTogglePause()}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  height: 28,
                  padding: "0 10px",
                  borderRadius: "var(--radius-sm)",
                  fontSize: 12,
                  fontWeight: 500,
                  border: browser.pausedByUser
                    ? "1px solid rgba(59, 130, 246, 0.45)"
                    : "1px solid rgba(245, 158, 11, 0.45)",
                  backgroundColor: browser.pausedByUser
                    ? "rgba(59, 130, 246, 0.14)"
                    : "var(--amber-bg)",
                  color: browser.pausedByUser ? "#93c5fd" : "var(--amber)",
                }}
              >
                {busyAction === "pause" ? (
                  <Loader2 size={12} className="spin" />
                ) : browser.pausedByUser ? (
                  <Bot size={13} strokeWidth={1.7} />
                ) : (
                  <Hand size={13} strokeWidth={1.7} />
                )}
                <span>
                  {browser.pausedByUser ? "AI'ya Devret" : "Müdahale Et"}
                </span>
              </button>
            )}

            <button
              type="button"
              aria-expanded={consoleOpen}
              aria-controls="browser-sandbox-console"
              onClick={() => setConsoleOpen((v) => !v)}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                height: 28,
                padding: "0 9px",
                borderRadius: "var(--radius-sm)",
                fontSize: 11.5,
                border:
                  totalErrorCount > 0
                    ? "1px solid rgba(239, 68, 68, 0.4)"
                    : "1px solid var(--border-hairline)",
                backgroundColor:
                  totalErrorCount > 0
                    ? "var(--crimson-bg)"
                    : consoleOpen
                      ? "var(--bg-active)"
                      : "var(--bg-canvas)",
                color:
                  totalErrorCount > 0
                    ? "var(--crimson-text)"
                    : "var(--text-secondary)",
              }}
            >
              <Terminal size={12} strokeWidth={1.7} />
              <span>Konsol / Ağ</span>
              {(totalErrorCount > 0 ||
                browser.consoleEvents.length + browser.networkEvents.length > 0) && (
                <span className="mono" style={{ fontSize: 11, fontWeight: 600 }}>
                  {totalErrorCount > 0
                    ? totalErrorCount
                    : browser.consoleEvents.length + browser.networkEvents.length}
                </span>
              )}
              {consoleOpen ? <ChevronDown size={11} /> : <ChevronUp size={11} />}
            </button>

            {browser.active && (
              <button
                type="button"
                disabled={!connected || busyAction !== null}
                onClick={() => void handleCloseBrowser()}
                aria-label="Tarayıcı sandbox'ını kapat"
                title="Tarayıcı sandbox'ını kapat"
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                  height: 28,
                  padding: "0 9px",
                  borderRadius: "var(--radius-sm)",
                  fontSize: 11.5,
                  border: "1px solid var(--border-hairline)",
                  backgroundColor: "var(--bg-canvas)",
                  color: "var(--text-secondary)",
                }}
              >
                {busyAction === "close" ? (
                  <Loader2 size={12} className="spin" />
                ) : (
                  <Power size={12} strokeWidth={1.7} />
                )}
                <span>Kapat</span>
              </button>
            )}
          </div>
        </div>

        {/* Row 2: Editable URL Bar */}
        {browser.active && (
          <form
            onSubmit={(e) => void handleUrlSubmit(e)}
            style={{ display: "flex", alignItems: "center", gap: 6 }}
          >
            <label
              htmlFor="browser-sandbox-url-input"
              style={{
                position: "absolute",
                width: 1,
                height: 1,
                padding: 0,
                margin: -1,
                overflow: "hidden",
                clip: "rect(0, 0, 0, 0)",
                whiteSpace: "nowrap",
                border: 0,
              }}
            >
              Sayfa adresi
            </label>
            <div
              style={{
                flex: 1,
                display: "flex",
                alignItems: "center",
                gap: 7,
                height: 30,
                padding: "0 10px",
                borderRadius: "var(--radius-sm)",
                backgroundColor: "var(--bg-canvas)",
                border: "1px solid var(--border-hairline)",
                minWidth: 0,
              }}
            >
              <Globe
                size={12}
                strokeWidth={1.7}
                style={{ color: "var(--text-muted)", flexShrink: 0 }}
                aria-hidden="true"
              />
              <input
                id="browser-sandbox-url-input"
                type="text"
                className="mono"
                value={urlInput}
                disabled={!connected}
                onFocus={() => setUrlFocused(true)}
                onBlur={() => setUrlFocused(false)}
                onChange={(e) => setUrlInput(e.target.value)}
                placeholder="https://..."
                style={{
                  flex: 1,
                  minWidth: 0,
                  border: "none",
                  background: "transparent",
                  fontSize: 12,
                  color: "var(--text-primary)",
                  outline: "none",
                }}
              />
            </div>
            <button
              type="submit"
              disabled={!connected || busyAction !== null || !urlInput.trim()}
              aria-label="Adrese git"
              style={{
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                gap: 5,
                height: 30,
                padding: "0 10px",
                borderRadius: "var(--radius-sm)",
                border: "1px solid var(--border-strong)",
                backgroundColor: "var(--bg-composer)",
                color: "var(--text-primary)",
                fontSize: 12,
                fontWeight: 500,
              }}
            >
              {busyAction === "navigate" ? (
                <Loader2 size={12} className="spin" />
              ) : (
                <Send size={12} strokeWidth={1.7} />
              )}
              <span>Git</span>
            </button>
          </form>
        )}
      </div>
  );
}
