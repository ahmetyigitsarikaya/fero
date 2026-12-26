import { useCallback, useEffect, useRef, useState } from "react";
import {
  AlertCircle,
  Bot,
  Check,
  ChevronDown,
  ChevronUp,
  Crosshair,
  Eye,
  EyeOff,
  Globe,
  Hand,
  Loader2,
  MessageSquarePlus,
  Monitor,
  Network,
  Play,
  Power,
  Send,
  Smartphone,
  Tablet,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { FeroCursor } from "./FeroCursor";
import type {
  BrowserKeyInputParams,
  BrowserMouseInputParams,
  BrowserPickElementResult,
  BrowserViewportParams,
} from "../lib/rpcClient";
import type {
  BrowserNetworkLogEntry,
  BrowserSandboxState,
} from "../store/useFeroStore";

interface BrowserSandboxPanelProps {
  browser: BrowserSandboxState;
  connected: boolean;
  onOpen: (url?: string, headless?: boolean) => Promise<void>;
  onNavigate: (url: string) => Promise<void>;
  onPause: (paused: boolean) => Promise<void>;
  onMouseInput: (params: BrowserMouseInputParams) => Promise<void>;
  onKeyInput: (params: BrowserKeyInputParams) => Promise<void>;
  onClose: () => Promise<void>;
  onClearConsole: () => void;
  onClearNetwork: () => void;
  onViewport: (params: BrowserViewportParams) => Promise<void>;
  onPickElement: (x: number, y: number) => Promise<BrowserPickElementResult | null>;
  onInsertIntoChat?: (snippet: string) => void;
}

type ViewportPreset = "desktop" | "tablet" | "mobile";

const VIEWPORT_PRESETS: {
  id: ViewportPreset;
  label: string;
  dims: string;
  icon: typeof Monitor;
}[] = [
  { id: "desktop", label: "Masaüstü", dims: "1280×800", icon: Monitor },
  { id: "tablet", label: "Tablet", dims: "768×1024", icon: Tablet },
  { id: "mobile", label: "Mobil", dims: "390×844", icon: Smartphone },
];

function detectViewportPreset(width: number): ViewportPreset {
  if (width <= 480) return "mobile";
  if (width <= 900) return "tablet";
  return "desktop";
}

function formatPickedSnippet(el: BrowserPickElementResult): string {
  const selector = el.selector?.trim() || (el.tag ? el.tag.toLowerCase() : "element");
  const rawLabel = (el.text || el.aria_label || "").replace(/\s+/g, " ").trim();
  const shortLabel = rawLabel.length > 48 ? `${rawLabel.slice(0, 48)}…` : rawLabel;
  if (shortLabel) {
    return `Bu öğeyi düzenle: \`${selector}\` ("${shortLabel}")`;
  }
  if (el.tag) {
    return `Bu öğeyi düzenle: \`${selector}\` (<${el.tag.toLowerCase()}>)`;
  }
  return `Bu öğeyi düzenle: \`${selector}\``;
}

function networkStatusStyle(entry: BrowserNetworkLogEntry): {
  label: string;
  color: string;
  bg: string;
} {
  if (entry.failed || (entry.status !== undefined && entry.status >= 400)) {
    return {
      label: entry.status !== undefined ? String(entry.status) : "ERR",
      color: "var(--crimson-text)",
      bg: "var(--crimson-bg)",
    };
  }
  if (entry.status !== undefined && entry.status >= 200 && entry.status < 300) {
    return {
      label: String(entry.status),
      color: "var(--emerald)",
      bg: "var(--emerald-bg)",
    };
  }
  if (entry.status !== undefined && entry.status >= 300 && entry.status < 400) {
    return {
      label: String(entry.status),
      color: "var(--amber)",
      bg: "var(--amber-bg)",
    };
  }
  return {
    label: entry.status !== undefined ? String(entry.status) : "—",
    color: "var(--text-secondary)",
    bg: "rgba(255, 255, 255, 0.06)",
  };
}

const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta"]);

function mapMouseButton(button: number): "left" | "middle" | "right" {
  if (button === 2) return "right";
  if (button === 1) return "middle";
  return "left";
}

function mapPointerToViewport(
  clientX: number,
  clientY: number,
  img: HTMLImageElement,
  viewportW: number,
  viewportH: number,
): { x: number; y: number } | null {
  const rect = img.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;

  const natW = img.naturalWidth || viewportW;
  const natH = img.naturalHeight || viewportH;
  if (natW <= 0 || natH <= 0) return null;

  const scale = Math.min(rect.width / natW, rect.height / natH);
  const renderedW = natW * scale;
  const renderedH = natH * scale;
  const offsetX = rect.left + (rect.width - renderedW) / 2;
  const offsetY = rect.top + (rect.height - renderedH) / 2;

  const relX = (clientX - offsetX) / renderedW;
  const relY = (clientY - offsetY) / renderedH;
  if (relX < 0 || relX > 1 || relY < 0 || relY > 1) return null;

  return {
    x: Math.max(0, Math.min(viewportW, Math.round(relX * viewportW))),
    y: Math.max(0, Math.min(viewportH, Math.round(relY * viewportH))),
  };
}

function formatCombo(e: React.KeyboardEvent): string {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.metaKey) parts.push("Meta");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey && e.key.length > 1) parts.push("Shift");
  const keyPart = e.key.length === 1 ? e.key.toUpperCase() : e.key;
  parts.push(keyPart);
  return parts.join("+");
}

function formatConsoleTime(tsMs: number): string {
  if (!tsMs) return "--:--:--";
  const d = new Date(tsMs);
  return d.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

function consoleLevelStyle(level: string): {
  label: string;
  color: string;
  bg: string;
} {
  const norm = level.toLowerCase();
  if (norm === "error" || norm === "err" || norm === "fatal") {
    return {
      label: "ERR",
      color: "var(--crimson-text)",
      bg: "var(--crimson-bg)",
    };
  }
  if (norm === "warn" || norm === "warning") {
    return {
      label: "WARN",
      color: "var(--amber)",
      bg: "var(--amber-bg)",
    };
  }
  return {
    label: norm === "info" ? "INFO" : "LOG",
    color: "var(--text-secondary)",
    bg: "rgba(255, 255, 255, 0.06)",
  };
}

export function BrowserSandboxPanel({
  browser,
  connected,
  onOpen,
  onNavigate,
  onPause,
  onMouseInput,
  onKeyInput,
  onClose,
  onClearConsole,
  onClearNetwork,
  onViewport,
  onPickElement,
  onInsertIntoChat,
}: BrowserSandboxPanelProps) {
  const [urlInput, setUrlInput] = useState(browser.url || "https://example.com");
  const [urlFocused, setUrlFocused] = useState(false);
  const [launchHeadless, setLaunchHeadless] = useState(true);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [consoleOpen, setConsoleOpen] = useState(false);
  const [devtoolsTab, setDevtoolsTab] = useState<"console" | "network">("console");
  const [viewportFocused, setViewportFocused] = useState(false);
  const [watchHintVisible, setWatchHintVisible] = useState(false);
  const [pickMode, setPickMode] = useState(false);
  const [picking, setPicking] = useState(false);
  const [pickedElement, setPickedElement] = useState<BrowserPickElementResult | null>(
    null,
  );
  const [insertedFeedback, setInsertedFeedback] = useState(false);

  const imgRef = useRef<HTMLImageElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const lastMoveSentRef = useRef(0);
  const watchHintTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const insertedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (!urlFocused && browser.url) {
      setUrlInput(browser.url);
    }
  }, [browser.url, urlFocused]);

  useEffect(() => {
    if (browser.pausedByUser) {
      setWatchHintVisible(false);
    }
  }, [browser.pausedByUser]);

  useEffect(() => {
    if (!browser.active) {
      setPickMode(false);
      setPickedElement(null);
      setPicking(false);
    }
  }, [browser.active]);

  useEffect(() => {
    return () => {
      if (watchHintTimerRef.current) {
        clearTimeout(watchHintTimerRef.current);
      }
      if (insertedTimerRef.current) {
        clearTimeout(insertedTimerRef.current);
      }
    };
  }, []);

  const totalErrorCount = browser.consoleErrorCount + browser.networkErrorCount;
  const viewportW = browser.frame?.width || browser.viewportWidth || 1280;
  const viewportH = browser.frame?.height || browser.viewportHeight || 800;
  const activePreset = detectViewportPreset(browser.viewportWidth || viewportW);

  const handleLaunch = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    if (!connected || busyAction) return;
    setBusyAction("open");
    try {
      const target = urlInput.trim() || undefined;
      await onOpen(target, launchHeadless);
    } finally {
      setBusyAction(null);
    }
  };

  const handleUrlSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!connected || busyAction) return;
    const raw = urlInput.trim();
    if (!raw) return;
    const normalized =
      raw.startsWith("http://") ||
      raw.startsWith("https://") ||
      raw.startsWith("about:")
        ? raw
        : `https://${raw}`;
    setUrlInput(normalized);

    if (!browser.active) {
      setBusyAction("open");
      try {
        await onOpen(normalized, launchHeadless);
      } finally {
        setBusyAction(null);
      }
      return;
    }

    setBusyAction("navigate");
    try {
      await onNavigate(normalized);
    } finally {
      setBusyAction(null);
    }
  };

  const handleTogglePause = async () => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction("pause");
    try {
      const nextPaused = !browser.pausedByUser;
      await onPause(nextPaused);
      if (nextPaused) {
        setTimeout(() => viewportRef.current?.focus(), 0);
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleCloseBrowser = async () => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction("close");
    try {
      await onClose();
    } finally {
      setBusyAction(null);
    }
  };

  const handleSelectViewportPreset = async (preset: ViewportPreset) => {
    if (!connected || !browser.active || busyAction) return;
    setBusyAction(`viewport:${preset}`);
    try {
      await onViewport({ preset });
    } finally {
      setBusyAction(null);
    }
  };

  const handleInsertPickedElement = () => {
    if (!pickedElement || !pickedElement.found || !onInsertIntoChat) return;
    onInsertIntoChat(formatPickedSnippet(pickedElement));
    setInsertedFeedback(true);
    if (insertedTimerRef.current) {
      clearTimeout(insertedTimerRef.current);
    }
    insertedTimerRef.current = setTimeout(() => {
      setInsertedFeedback(false);
    }, 1800);
  };

  const showWatchHint = useCallback(() => {
    setWatchHintVisible(true);
    if (watchHintTimerRef.current) {
      clearTimeout(watchHintTimerRef.current);
    }
    watchHintTimerRef.current = setTimeout(() => {
      setWatchHintVisible(false);
    }, 3600);
  }, []);

  const handleViewportMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active) return;

    if (pickMode) {
      const img = imgRef.current;
      if (!img || picking) return;
      const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
      if (!coords) return;
      e.preventDefault();
      setPicking(true);
      setInsertedFeedback(false);
      void onPickElement(coords.x, coords.y)
        .then((res) => {
          setPickedElement(res);
        })
        .finally(() => {
          setPicking(false);
        });
      return;
    }

    if (!browser.pausedByUser) {
      showWatchHint();
      return;
    }
    viewportRef.current?.focus();
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    e.preventDefault();
    void onMouseInput({
      kind: "down",
      x: coords.x,
      y: coords.y,
      button: mapMouseButton(e.button),
    });
  };

  const handleViewportMouseUp = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    e.preventDefault();
    void onMouseInput({
      kind: "up",
      x: coords.x,
      y: coords.y,
      button: mapMouseButton(e.button),
    });
  };

  const handleViewportMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const now = performance.now();
    if (now - lastMoveSentRef.current < 50) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    lastMoveSentRef.current = now;
    void onMouseInput({
      kind: "move",
      x: coords.x,
      y: coords.y,
    });
  };

  const handleViewportWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser || pickMode) return;
    const img = imgRef.current;
    if (!img) return;
    const coords = mapPointerToViewport(e.clientX, e.clientY, img, viewportW, viewportH);
    if (!coords) return;
    void onMouseInput({
      kind: "wheel",
      x: coords.x,
      y: coords.y,
      delta_y: Math.round(e.deltaY),
    });
  };

  const handleViewportKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser) return;

    // Shift+Escape releases focus back to host UI so keyboard users are never trapped.
    if (e.key === "Escape" && e.shiftKey) {
      e.preventDefault();
      viewportRef.current?.blur();
      return;
    }

    if (MODIFIER_KEYS.has(e.key)) return;
    e.preventDefault();
    e.stopPropagation();

    if (e.ctrlKey || e.metaKey || e.altKey) {
      void onKeyInput({
        kind: "combo",
        combo: formatCombo(e),
      });
      return;
    }

    if (e.key.length === 1) {
      void onKeyInput({
        kind: "char",
        text: e.key,
      });
      return;
    }

    void onKeyInput({
      kind: "down",
      key: e.key,
    });
  };

  const handleViewportKeyUp = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (!browser.active || !browser.pausedByUser) return;
    if (MODIFIER_KEYS.has(e.key)) return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.key.length === 1) return;
    e.preventDefault();
    void onKeyInput({
      kind: "up",
      key: e.key,
    });
  };

  const statusMeta = !browser.active
    ? {
        label: "Kapalı",
        dotColor: "var(--text-muted)",
        borderColor: "var(--border-hairline)",
        textColor: "var(--text-muted)",
      }
    : browser.pausedByUser
      ? {
          label: "Senin Kontrolünde",
          dotColor: "var(--amber)",
          borderColor: "rgba(245, 158, 11, 0.4)",
          textColor: "var(--amber)",
        }
      : {
          label: "AI Kontrolünde",
          dotColor: "#3b82f6",
          borderColor: "rgba(59, 130, 246, 0.4)",
          textColor: "#93c5fd",
        };

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        height: "100%",
        width: "100%",
        minHeight: 0,
        backgroundColor: "var(--bg-canvas)",
      }}
    >
      {/* Control Toolbar */}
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

      {/* Element Picker Confirmation Bar */}
      {browser.active && (pickMode || picking || pickedElement) && (
        <div
          role="status"
          aria-live="polite"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "7px 12px",
            backgroundColor: "rgba(14, 165, 233, 0.1)",
            borderBottom: "1px solid var(--border-accent)",
            fontSize: 12,
            flexShrink: 0,
            minWidth: 0,
          }}
        >
          {picking ? (
            <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--accent-cyan)" }}>
              <Loader2 size={13} className="spin" />
              <span>Öğe inceleniyor...</span>
            </div>
          ) : pickedElement && pickedElement.found ? (
            <>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  minWidth: 0,
                  flex: 1,
                }}
              >
                {pickedElement.tag && (
                  <span
                    className="mono"
                    style={{
                      padding: "1px 6px",
                      borderRadius: 4,
                      backgroundColor: "var(--bg-canvas)",
                      border: "1px solid var(--border-accent)",
                      color: "var(--accent-cyan)",
                      fontSize: 11,
                      fontWeight: 600,
                      flexShrink: 0,
                    }}
                  >
                    &lt;{pickedElement.tag.toLowerCase()}&gt;
                  </span>
                )}
                <code
                  className="mono"
                  title={pickedElement.selector || ""}
                  style={{
                    color: "var(--text-primary)",
                    fontSize: 11.5,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                    maxWidth: 260,
                  }}
                >
                  {pickedElement.selector || "(seçici yok)"}
                </code>
                {(pickedElement.text ||
                  pickedElement.aria_label ||
                  pickedElement.outer_html_excerpt) && (
                  <span
                    title={
                      pickedElement.text ||
                      pickedElement.aria_label ||
                      pickedElement.outer_html_excerpt
                    }
                    style={{
                      color: "var(--text-secondary)",
                      fontSize: 11.5,
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                      minWidth: 0,
                    }}
                  >
                    &ldquo;
                    {(
                      pickedElement.text ||
                      pickedElement.aria_label ||
                      pickedElement.outer_html_excerpt ||
                      ""
                    )
                      .replace(/\s+/g, " ")
                      .trim()}
                    &rdquo;
                  </span>
                )}
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                <button
                  type="button"
                  disabled={!onInsertIntoChat}
                  onClick={handleInsertPickedElement}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 26,
                    padding: "0 10px",
                    borderRadius: "var(--radius-sm)",
                    border: insertedFeedback
                      ? "1px solid var(--emerald-border)"
                      : "1px solid var(--border-accent)",
                    backgroundColor: insertedFeedback
                      ? "var(--emerald-bg)"
                      : "var(--bg-active)",
                    color: insertedFeedback ? "var(--emerald)" : "var(--accent-cyan)",
                    fontSize: 11.5,
                    fontWeight: 600,
                    whiteSpace: "nowrap",
                  }}
                >
                  {insertedFeedback ? (
                    <Check size={12} strokeWidth={2.2} />
                  ) : (
                    <MessageSquarePlus size={12} strokeWidth={1.8} />
                  )}
                  <span>{insertedFeedback ? "Eklendi" : "Sohbete Ekle"}</span>
                </button>
                <button
                  type="button"
                  aria-label="Seçimi temizle"
                  title="Seçimi temizle"
                  onClick={() => setPickedElement(null)}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    justifyContent: "center",
                    width: 24,
                    height: 24,
                    borderRadius: 4,
                    color: "var(--text-secondary)",
                  }}
                >
                  <X size={13} />
                </button>
              </div>
            </>
          ) : pickedElement && !pickedElement.found ? (
            <>
              <span style={{ color: "var(--text-secondary)" }}>
                Bu noktada seçilebilir öğe bulunamadı. Başka bir öğeye tıkla.
              </span>
              <button
                type="button"
                aria-label="Bildirimi kapat"
                onClick={() => setPickedElement(null)}
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  justifyContent: "center",
                  width: 24,
                  height: 24,
                  color: "var(--text-secondary)",
                }}
              >
                <X size={13} />
              </button>
            </>
          ) : (
            <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--accent-cyan)" }}>
              <Crosshair size={13} />
              <span>Öğe seçme modu aktif — incelemek için sayfadaki herhangi bir öğeye tıkla.</span>
            </div>
          )}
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

      {/* Collapsible Console & Network Drawer */}
      {consoleOpen && (
        <section
          id="browser-sandbox-console"
          aria-label="Tarayıcı konsol ve ağ kayıtları"
          style={{
            height: 220,
            display: "flex",
            flexDirection: "column",
            backgroundColor: "var(--bg-panel)",
            borderTop: "1px solid var(--border-strong)",
            flexShrink: 0,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "5px 12px",
              borderBottom: "1px solid var(--border-hairline)",
              fontSize: 11.5,
              color: "var(--text-secondary)",
              gap: 8,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <div
                role="tablist"
                aria-label="Geliştirici araçları sekmeleri"
                style={{ display: "inline-flex", alignItems: "center", gap: 4 }}
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={devtoolsTab === "console"}
                  onClick={() => setDevtoolsTab("console")}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 24,
                    padding: "0 8px",
                    borderRadius: 4,
                    fontSize: 11.5,
                    fontWeight: devtoolsTab === "console" ? 600 : 500,
                    border:
                      devtoolsTab === "console"
                        ? "1px solid var(--border-accent)"
                        : "1px solid transparent",
                    backgroundColor:
                      devtoolsTab === "console" ? "var(--bg-active)" : "transparent",
                    color:
                      devtoolsTab === "console"
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                  }}
                >
                  <Terminal size={11} />
                  <span>Konsol ({browser.consoleEvents.length})</span>
                </button>

                <button
                  type="button"
                  role="tab"
                  aria-selected={devtoolsTab === "network"}
                  onClick={() => setDevtoolsTab("network")}
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 5,
                    height: 24,
                    padding: "0 8px",
                    borderRadius: 4,
                    fontSize: 11.5,
                    fontWeight: devtoolsTab === "network" ? 600 : 500,
                    border:
                      devtoolsTab === "network"
                        ? "1px solid var(--border-accent)"
                        : "1px solid transparent",
                    backgroundColor:
                      devtoolsTab === "network" ? "var(--bg-active)" : "transparent",
                    color:
                      devtoolsTab === "network"
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                  }}
                >
                  <Network size={11} />
                  <span>Ağ ({browser.networkEvents.length})</span>
                </button>
              </div>

              {totalErrorCount > 0 && (
                <span
                  className="mono"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 4,
                    color: "var(--crimson-text)",
                    fontSize: 11,
                    marginLeft: 4,
                  }}
                >
                  <AlertCircle size={11} />
                  {browser.consoleErrorCount} konsol / {browser.networkErrorCount} ağ
                  hatası
                </span>
              )}
            </div>

            <button
              type="button"
              onClick={devtoolsTab === "console" ? onClearConsole : onClearNetwork}
              disabled={
                devtoolsTab === "console"
                  ? browser.consoleEvents.length === 0
                  : browser.networkEvents.length === 0
              }
              aria-label={
                devtoolsTab === "console"
                  ? "Konsol kayıtlarını temizle"
                  : "Ağ kayıtlarını temizle"
              }
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 4,
                height: 24,
                padding: "0 8px",
                borderRadius: 4,
                border: "1px solid var(--border-hairline)",
                color: "var(--text-secondary)",
                fontSize: 11,
                opacity: (
                  devtoolsTab === "console"
                    ? browser.consoleEvents.length === 0
                    : browser.networkEvents.length === 0
                )
                  ? 0.45
                  : 1,
              }}
            >
              <Trash2 size={11} />
              <span>Temizle</span>
            </button>
          </div>

          <div
            className="mono"
            style={{
              flex: 1,
              overflowY: "auto",
              padding: "6px 10px",
              display: "flex",
              flexDirection: "column",
              gap: 4,
              fontSize: 11.5,
            }}
          >
            {devtoolsTab === "console" ? (
              browser.consoleEvents.length === 0 ? (
                <div
                  style={{
                    padding: "16px 4px",
                    color: "var(--text-muted)",
                    fontFamily: "var(--font-sans)",
                    fontSize: 12,
                  }}
                >
                  Henüz konsol kaydı yok.
                </div>
              ) : (
                browser.consoleEvents.map((entry) => {
                  const badge = consoleLevelStyle(entry.level);
                  return (
                    <div
                      key={entry.id}
                      style={{
                        display: "grid",
                        gridTemplateColumns: "62px 44px 1fr",
                        alignItems: "baseline",
                        gap: 8,
                        padding: "3px 4px",
                        borderBottom: "1px solid rgba(255, 255, 255, 0.04)",
                      }}
                    >
                      <span style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                        {formatConsoleTime(entry.timestamp_ms)}
                      </span>
                      <span
                        style={{
                          display: "inline-block",
                          textAlign: "center",
                          padding: "1px 4px",
                          borderRadius: 3,
                          fontSize: 10,
                          fontWeight: 600,
                          color: badge.color,
                          backgroundColor: badge.bg,
                        }}
                      >
                        {badge.label}
                      </span>
                      <div style={{ minWidth: 0, wordBreak: "break-word" }}>
                        <span style={{ color: "var(--text-primary)" }}>
                          {entry.text}
                        </span>
                        {entry.source && (
                          <span
                            style={{
                              marginLeft: 8,
                              color: "var(--text-muted)",
                              fontSize: 10.5,
                            }}
                          >
                            {entry.source}
                          </span>
                        )}
                      </div>
                    </div>
                  );
                })
              )
            ) : browser.networkEvents.length === 0 ? (
              <div
                style={{
                  padding: "16px 4px",
                  color: "var(--text-muted)",
                  fontFamily: "var(--font-sans)",
                  fontSize: 12,
                }}
              >
                Henüz ağ isteği kaydı yok.
              </div>
            ) : (
              browser.networkEvents.map((entry) => {
                const statusBadge = networkStatusStyle(entry);
                return (
                  <div
                    key={entry.id}
                    style={{
                      display: "grid",
                      gridTemplateColumns: "58px 46px 42px 1fr",
                      alignItems: "baseline",
                      gap: 8,
                      padding: "3px 4px",
                      borderBottom: "1px solid rgba(255, 255, 255, 0.04)",
                    }}
                  >
                    <span style={{ color: "var(--text-muted)", fontSize: 10.5 }}>
                      {formatConsoleTime(entry.timestamp_ms)}
                    </span>
                    <span
                      style={{
                        color: "var(--accent-cyan)",
                        fontSize: 10.5,
                        fontWeight: 600,
                      }}
                    >
                      {entry.method.toUpperCase()}
                    </span>
                    <span
                      style={{
                        display: "inline-block",
                        textAlign: "center",
                        padding: "1px 4px",
                        borderRadius: 3,
                        fontSize: 10,
                        fontWeight: 600,
                        color: statusBadge.color,
                        backgroundColor: statusBadge.bg,
                      }}
                    >
                      {statusBadge.label}
                    </span>
                    <div
                      style={{
                        minWidth: 0,
                        display: "flex",
                        alignItems: "baseline",
                        gap: 8,
                      }}
                    >
                      <span
                        title={entry.url}
                        style={{
                          color: "var(--text-primary)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                          minWidth: 0,
                          flex: 1,
                        }}
                      >
                        {entry.url}
                      </span>
                      {entry.error_text && (
                        <span
                          title={entry.error_text}
                          style={{
                            color: "var(--crimson-text)",
                            fontSize: 10.5,
                            whiteSpace: "nowrap",
                            flexShrink: 0,
                          }}
                        >
                          {entry.error_text}
                        </span>
                      )}
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </section>
      )}
    </div>
  );
}
