//! Shared types, URL query parser, and status metadata helpers for InteractionHudWindow.

import type { InteractionMode, InteractionState } from "../../lib/rpcClient";

export interface HudChatMessage {
  id: string;
  role: "user" | "assistant" | "notice";
  text: string;
  streaming?: boolean;
}

export interface ConfirmState {
  action_id: string;
  agent_id: string;
  summary: string;
  countdown_secs: number;
  received_at_ms: number;
}

export function readWsUrlFromQuery(): string | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(window.location.search);
  const ws = params.get("ws")?.trim();
  return ws || null;
}

export function statusMetaFor(
  state: InteractionState,
  mode: InteractionMode,
  agentCount: number,
): { label: string; accent: string; pulse: boolean } {
  const suffix = agentCount > 1 ? ` · ${agentCount} ajan` : "";
  switch (state) {
    case "paused_by_user":
      return { label: "Duraklatıldı", accent: "#f59e0b", pulse: false };
    case "awaiting_confirm":
      return { label: "Onay Bekleniyor", accent: "#f59e0b", pulse: true };
    case "acting":
      return { label: `Çalışıyor${suffix}`, accent: "#3b82f6", pulse: true };
    case "guiding":
      return { label: `Rehber${suffix}`, accent: "#22d3ee", pulse: true };
    case "inspecting":
      return { label: `İnceleniyor${suffix}`, accent: "#38bdf8", pulse: true };
    case "listening":
      return { label: "Dinliyor", accent: "#22d3ee", pulse: true };
    case "idle":
    default:
      if (mode === "autopilot") {
        return { label: `Otopilot${suffix}`, accent: "#3b82f6", pulse: false };
      }
      if (mode === "guide") {
        return { label: `Rehber${suffix}`, accent: "#22d3ee", pulse: false };
      }
      return { label: "Dinliyor", accent: "#64748b", pulse: false };
  }
}
