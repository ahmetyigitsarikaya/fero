//! Shared props, viewport presets, coordinate mapping, and console/network styling helpers.

import type React from "react";
import { Monitor, Smartphone, Tablet } from "lucide-react";
import type {
  BrowserKeyInputParams,
  BrowserMouseInputParams,
  BrowserPickElementResult,
  BrowserViewportParams,
} from "../../lib/rpcClient";
import type {
  BrowserNetworkLogEntry,
  BrowserSandboxState,
} from "../../store/useFeroStore";

export interface BrowserSandboxPanelProps {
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

export type ViewportPreset = "desktop" | "tablet" | "mobile";

export const VIEWPORT_PRESETS: {
  id: ViewportPreset;
  label: string;
  dims: string;
  icon: typeof Monitor;
}[] = [
  { id: "desktop", label: "Masaüstü", dims: "1280×800", icon: Monitor },
  { id: "tablet", label: "Tablet", dims: "768×1024", icon: Tablet },
  { id: "mobile", label: "Mobil", dims: "390×844", icon: Smartphone },
];

export function detectViewportPreset(width: number): ViewportPreset {
  if (width <= 480) return "mobile";
  if (width <= 900) return "tablet";
  return "desktop";
}

export function formatPickedSnippet(el: BrowserPickElementResult): string {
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

export function networkStatusStyle(entry: BrowserNetworkLogEntry): {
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

export const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta"]);

export function mapMouseButton(button: number): "left" | "middle" | "right" {
  if (button === 2) return "right";
  if (button === 1) return "middle";
  return "left";
}

export function mapPointerToViewport(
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

export function formatCombo(e: React.KeyboardEvent): string {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.metaKey) parts.push("Meta");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey && e.key.length > 1) parts.push("Shift");
  const keyPart = e.key.length === 1 ? e.key.toUpperCase() : e.key;
  parts.push(keyPart);
  return parts.join("+");
}

export function formatConsoleTime(tsMs: number): string {
  if (!tsMs) return "--:--:--";
  const d = new Date(tsMs);
  return d.toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

export function consoleLevelStyle(level: string): {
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


