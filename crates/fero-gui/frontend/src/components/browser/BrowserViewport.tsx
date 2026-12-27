//! Interactive browser viewport: takeover banner, live JPEG frame, AI FeroCursor overlay, and pointer/key capture.

import type React from "react";
import type { Dispatch, RefObject, SetStateAction } from "react";
import { Eye, EyeOff, Globe, Hand, Loader2, Play } from "lucide-react";
import type { BrowserSandboxState } from "../../store/useFeroStore";
import { FeroCursor } from "../FeroCursor";

export interface BrowserViewportProps {
  browser: BrowserSandboxState;
  connected: boolean;
  busyAction: string | null;
  pickMode: boolean;
  viewportFocused: boolean;
  setViewportFocused: Dispatch<SetStateAction<boolean>>;
  watchHintVisible: boolean;
  viewportW: number;
  viewportH: number;
  urlInput: string;
  setUrlInput: Dispatch<SetStateAction<string>>;
  launchHeadless: boolean;
  setLaunchHeadless: Dispatch<SetStateAction<boolean>>;
  viewportRef: RefObject<HTMLDivElement>;
  imgRef: RefObject<HTMLImageElement>;
  onLaunch: (e?: React.FormEvent) => Promise<void>;
  onTogglePause: () => Promise<void>;
  onMouseDown: (e: React.MouseEvent<HTMLDivElement>) => void;
  onMouseUp: (e: React.MouseEvent<HTMLDivElement>) => void;
  onMouseMove: (e: React.MouseEvent<HTMLDivElement>) => void;
  onWheel: (e: React.WheelEvent<HTMLDivElement>) => void;
  onKeyDown: (e: React.KeyboardEvent<HTMLDivElement>) => void;
  onKeyUp: (e: React.KeyboardEvent<HTMLDivElement>) => void;
}

export function BrowserViewport({
  browser,
  connected,
  busyAction,
  pickMode,
  viewportFocused,
  setViewportFocused,
  watchHintVisible,
  viewportW,
  viewportH,
  urlInput,
  setUrlInput,
  launchHeadless,
  setLaunchHeadless,
  viewportRef,
  imgRef,
  onLaunch,
  onTogglePause,
  onMouseDown,
  onMouseUp,
  onMouseMove,
  onWheel,
  onKeyDown,
  onKeyUp,
}: BrowserViewportProps) {
  const handleLaunch = onLaunch;
  const handleTogglePause = onTogglePause;
  const handleViewportMouseDown = onMouseDown;
  const handleViewportMouseUp = onMouseUp;
  const handleViewportMouseMove = onMouseMove;
  const handleViewportWheel = onWheel;
  const handleViewportKeyDown = onKeyDown;
  const handleViewportKeyUp = onKeyUp;
  return (
    <>
      {/* Takeover Mode Banner */}
      {browser.active && browser.pausedByUser && !pickMode && (
        <div
          role="status"
          aria-live="polite"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "7px 12px",
            backgroundColor: "var(--amber-bg)",
            borderBottom: "1px solid rgba(245, 158, 11, 0.3)",
            color: "#fde68a",
            fontSize: 12,
            flexShrink: 0,
          }}
        >
          <span>
            Müdahale modu aktif — sayfaya doğrudan tıklayıp yazabilirsin. Bitince
            &apos;AI&apos;ya Devret&apos;e bas.
          </span>
          <span
            className="mono"
            style={{ fontSize: 10.5, color: "var(--amber)", whiteSpace: "nowrap" }}
          >
            Shift+Esc: odaktan çık
          </span>
        </div>
      )}


      {/* Main Viewport Area or Empty State */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          position: "relative",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          overflow: "hidden",
          backgroundColor: "#08090c",
          padding: browser.active ? 10 : 20,
        }}
      >
        {!browser.active ? (
          /* Empty State — Zero Mock Data */
          <form
            onSubmit={(e) => void handleLaunch(e)}
            style={{
              width: "100%",
              maxWidth: 420,
              display: "flex",
              flexDirection: "column",
              gap: 14,
              padding: 20,
              borderRadius: "var(--radius-md)",
              backgroundColor: "var(--bg-panel)",
              border: "1px solid var(--border-hairline)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <div
                style={{
                  width: 34,
                  height: 34,
                  borderRadius: "var(--radius-sm)",
                  backgroundColor: "var(--bg-composer)",
                  border: "1px solid var(--border-strong)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  color: "var(--text-primary)",
                  flexShrink: 0,
                }}
              >
                <Globe size={16} strokeWidth={1.7} />
              </div>
              <div>
                <h2
                  style={{
                    margin: 0,
                    fontSize: 14,
                    fontWeight: 600,
                    color: "var(--text-primary)",
                  }}
                >
                  Tarayıcı Sandbox&apos;ı Kapalı
                </h2>
                <p
                  style={{
                    margin: "2px 0 0",
                    fontSize: 12,
                    color: "var(--text-secondary)",
                  }}
                >
                  Sayfaları canlı izlemek veya doğrudan müdahale etmek için bir
                  oturum başlat.
                </p>
              </div>
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <label
                htmlFor="browser-sandbox-launch-url"
                style={{
                  fontSize: 11.5,
                  fontWeight: 500,
                  color: "var(--text-secondary)",
                }}
              >
                Başlangıç adresi
              </label>
              <input
                id="browser-sandbox-launch-url"
                type="text"
                className="mono"
                value={urlInput}
                disabled={!connected || busyAction !== null}
                onChange={(e) => setUrlInput(e.target.value)}
                placeholder="https://localhost:3000"
                style={{
                  height: 34,
                  padding: "0 10px",
                  borderRadius: "var(--radius-sm)",
                  backgroundColor: "var(--bg-canvas)",
                  border: "1px solid var(--border-strong)",
                  color: "var(--text-primary)",
                  fontSize: 12.5,
                }}
              />
            </div>

            <div
              role="radiogroup"
              aria-label="Tarayıcı görünürlük modu"
              style={{ display: "flex", gap: 8 }}
            >
              <button
                type="button"
                role="radio"
                aria-checked={launchHeadless}
                onClick={() => setLaunchHeadless(true)}
                style={{
                  flex: 1,
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 6,
                  height: 32,
                  borderRadius: "var(--radius-sm)",
                  fontSize: 12,
                  border: launchHeadless
                    ? "1px solid var(--border-accent)"
                    : "1px solid var(--border-hairline)",
                  backgroundColor: launchHeadless
                    ? "var(--bg-active)"
                    : "var(--bg-canvas)",
                  color: launchHeadless
                    ? "var(--text-primary)"
                    : "var(--text-secondary)",
                }}
              >
                <EyeOff size={13} strokeWidth={1.7} />
                <span>Gizli Sandbox</span>
              </button>

              <button
                type="button"
                role="radio"
                aria-checked={!launchHeadless}
                onClick={() => setLaunchHeadless(false)}
                style={{
                  flex: 1,
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 6,
                  height: 32,
                  borderRadius: "var(--radius-sm)",
                  fontSize: 12,
                  border: !launchHeadless
                    ? "1px solid var(--border-accent)"
                    : "1px solid var(--border-hairline)",
                  backgroundColor: !launchHeadless
                    ? "var(--bg-active)"
                    : "var(--bg-canvas)",
                  color: !launchHeadless
                    ? "var(--text-primary)"
                    : "var(--text-secondary)",
                }}
              >
                <Eye size={13} strokeWidth={1.7} />
                <span>Görünür Pencere</span>
              </button>
            </div>

            <button
              type="submit"
              disabled={!connected || busyAction !== null}
              className="btn btn-primary"
              style={{
                height: 36,
                justifyContent: "center",
                gap: 7,
                fontSize: 12.5,
                fontWeight: 500,
              }}
            >
              {busyAction === "open" ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <Play size={13} strokeWidth={2} />
              )}
              <span>
                {busyAction === "open"
                  ? "Tarayıcı başlatılıyor..."
                  : "Sandbox Tarayıcıyı Başlat"}
              </span>
            </button>

            {!connected && (
              <p
                style={{
                  margin: 0,
                  fontSize: 11.5,
                  color: "var(--text-muted)",
                  textAlign: "center",
                }}
              >
                Başlatmak için önce bir projeye bağlan.
              </p>
            )}
          </form>
        ) : (
          /* Live Interactive Viewport */
          <div
            ref={viewportRef}
            tabIndex={0}
            role="application"
            aria-label={
              browser.pausedByUser
                ? "Canlı tarayıcı sandbox görünümü — müdahale modu aktif"
                : "Canlı tarayıcı sandbox görünümü — AI kontrolünde"
            }
            onFocus={() => setViewportFocused(true)}
            onBlur={() => setViewportFocused(false)}
            onMouseDown={handleViewportMouseDown}
            onMouseUp={handleViewportMouseUp}
            onMouseMove={handleViewportMouseMove}
            onWheel={handleViewportWheel}
            onContextMenu={(e) => {
              if (browser.pausedByUser) e.preventDefault();
            }}
            onKeyDown={handleViewportKeyDown}
            onKeyUp={handleViewportKeyUp}
            style={{
              position: "relative",
              width: "100%",
              height: "100%",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              borderRadius: "var(--radius-sm)",
              border: pickMode
                ? "2px solid var(--accent-cyan)"
                : viewportFocused
                  ? browser.pausedByUser
                    ? "2px solid var(--amber)"
                    : "2px solid var(--accent-cyan)"
                  : browser.pausedByUser
                    ? "1px solid rgba(245, 158, 11, 0.35)"
                    : "1px solid var(--border-hairline)",
              backgroundColor: "#050608",
              cursor: pickMode || browser.pausedByUser ? "crosshair" : "default",
              outline: "none",
              overflow: "hidden",
              userSelect: "none",
            }}
          >
            {browser.frame?.jpeg_base64 ? (
              <div
                style={{
                  position: "relative",
                  display: "inline-flex",
                  maxWidth: "100%",
                  maxHeight: "100%",
                  pointerEvents: "none",
                }}
              >
                <img
                  ref={imgRef}
                  src={`data:image/jpeg;base64,${browser.frame.jpeg_base64}`}
                  alt={browser.title || browser.url || "Canlı tarayıcı görüntüsü"}
                  draggable={false}
                  style={{
                    maxWidth: "100%",
                    maxHeight: "100%",
                    width: "auto",
                    height: "auto",
                    objectFit: "contain",
                    display: "block",
                    pointerEvents: "none",
                  }}
                />
                {!browser.pausedByUser && (
                  <FeroCursor
                    variant="browser"
                    style={{
                      left: `${Math.min(100, Math.max(0, (browser.frame.cursor_x / Math.max(1, viewportW)) * 100))}%`,
                      top: `${Math.min(100, Math.max(0, (browser.frame.cursor_y / Math.max(1, viewportH)) * 100))}%`,
                    }}
                  />
                )}
              </div>
            ) : (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  alignItems: "center",
                  gap: 8,
                  color: "var(--text-secondary)",
                  fontSize: 12.5,
                }}
              >
                <Loader2 size={18} className="spin" />
                <span>Canlı görüntü bekleniyor...</span>
                {browser.url && (
                  <span
                    className="mono"
                    style={{ fontSize: 11, color: "var(--text-muted)" }}
                  >
                    {browser.url}
                  </span>
                )}
              </div>
            )}

            {/* Bottom-Left Active AI Action Label */}
            {!browser.pausedByUser && browser.frame?.action_label && (
              <div
                role="status"
                aria-live="polite"
                style={{
                  position: "absolute",
                  left: 12,
                  bottom: 12,
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 7,
                  maxWidth: "calc(100% - 24px)",
                  padding: "6px 10px",
                  borderRadius: "var(--radius-sm)",
                  backgroundColor: "rgba(12, 13, 16, 0.88)",
                  border: "1px solid rgba(59, 130, 246, 0.45)",
                  color: "var(--text-primary)",
                  fontSize: 12,
                  pointerEvents: "none",
                }}
              >
                <span
                  aria-hidden="true"
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: "50%",
                    backgroundColor: "#3b82f6",
                    flexShrink: 0,
                  }}
                />
                <span
                  style={{
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {browser.frame.action_label}
                </span>
              </div>
            )}

            {/* Watching-AI Click Hint (prevents accidental interference) */}
            {!browser.pausedByUser && watchHintVisible && (
              <div
                style={{
                  position: "absolute",
                  top: 12,
                  left: "50%",
                  transform: "translateX(-50%)",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 10,
                  padding: "7px 11px",
                  borderRadius: "var(--radius-sm)",
                  backgroundColor: "rgba(21, 24, 32, 0.96)",
                  border: "1px solid var(--border-strong)",
                  color: "var(--text-primary)",
                  fontSize: 12,
                  zIndex: 5,
                }}
                onMouseDown={(e) => e.stopPropagation()}
              >
                <span>Sayfa şu an AI kontrolünde.</span>
                <button
                  type="button"
                  onClick={() => void handleTogglePause()}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 24,
                    padding: "0 8px",
                    borderRadius: 4,
                    backgroundColor: "var(--amber-bg)",
                    border: "1px solid rgba(245, 158, 11, 0.45)",
                    color: "var(--amber)",
                    fontSize: 11.5,
                    fontWeight: 500,
                  }}
                >
                  <Hand size={11} />
                  <span>Müdahale Et</span>
                </button>
              </div>
            )}

            {/* Bottom-Right Viewport Resolution Tag */}
            <div
              className="mono"
              style={{
                position: "absolute",
                right: 10,
                bottom: 10,
                padding: "2px 6px",
                borderRadius: 4,
                backgroundColor: "rgba(12, 13, 16, 0.78)",
                border: "1px solid var(--border-hairline)",
                color: "var(--text-muted)",
                fontSize: 10.5,
                pointerEvents: "none",
              }}
            >
              {viewportW}×{viewportH}
            </div>
          </div>
        )}
      </div>


    </>
  );
}
