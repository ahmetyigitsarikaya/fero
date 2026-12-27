//! Thin store composition & barrel re-exports for `FeroWorkbenchState`.

import type { DaemonEvent, EventEnvelope } from "../lib/protocol";
import type { BrowserDaemonEvent, InteractionEvent, VoiceEvent } from "../lib/rpcClient";
import { applyChatDaemonEvent } from "./slices/chatSlice";
import { applyInteractionAndBrowserEvent } from "./slices/interactionSlice";
import { applySessionDaemonEvent } from "./slices/sessionSlice";
import { applySettingsDaemonEvent } from "./slices/settingsSlice";
import { applySwarmDaemonEvent } from "./slices/swarmSlice";
import { applyUiDaemonEvent } from "./slices/uiSlice";
import { applyVoiceDaemonEvent } from "./slices/voiceSlice";
import type { FeroWorkbenchState } from "./types";

export * from "./types";
export * from "./defaults";
export * from "./slices/sessionSlice";
export * from "./slices/chatSlice";
export * from "./slices/swarmSlice";
export * from "./slices/voiceSlice";
export * from "./slices/interactionSlice";
export * from "./slices/settingsSlice";
export * from "./slices/uiSlice";

export type AnyDaemonEvent = DaemonEvent | VoiceEvent | InteractionEvent | BrowserDaemonEvent;

export function applyDaemonEventForEpoch(
  state: FeroWorkbenchState,
  eventEpoch: number,
  event: AnyDaemonEvent,
): FeroWorkbenchState {
  if (eventEpoch !== state.connectionEpoch) {
    return state;
  }
  return applyDaemonEvent(state, event);
}

export function applyDaemonEvent(
  state: FeroWorkbenchState,
  event: AnyDaemonEvent,
): FeroWorkbenchState {
  const voiceOrInt =
    applyInteractionAndBrowserEvent(state, event) ??
    applyVoiceDaemonEvent(state, event);
  if (voiceOrInt) return voiceOrInt;

  const ev = event as DaemonEvent;
  return (
    applySessionDaemonEvent(state, ev) ??
    applyChatDaemonEvent(state, ev) ??
    applySwarmDaemonEvent(state, ev) ??
    applySettingsDaemonEvent(state, ev) ??
    applyUiDaemonEvent(state, ev) ??
    state
  );
}

export function applyHistoryEnvelope(
  state: FeroWorkbenchState,
  env: EventEnvelope,
): FeroWorkbenchState {
  const next = applyDaemonEvent(state, env.event);
  if (!env.metadata || next.stream.length === 0) return next;
  const lastIdx = next.stream.length - 1;
  const last = next.stream[lastIdx];
  if (last.kind !== "assistant") return next;
  const meta = env.metadata;
  const computedTotal =
    meta.total_tokens ??
    (meta.prompt_tokens !== undefined || meta.completion_tokens !== undefined
      ? (meta.prompt_tokens ?? 0) + (meta.completion_tokens ?? 0)
      : undefined);
  const updated = [...next.stream];
  updated[lastIdx] = {
    ...last,
    provider: meta.provider ?? last.provider,
    model: meta.model ?? last.model,
    durationMs: meta.duration_ms ?? last.durationMs,
    promptTokens: meta.prompt_tokens ?? last.promptTokens,
    completionTokens: meta.completion_tokens ?? last.completionTokens,
    totalTokens: computedTotal ?? last.totalTokens,
  };
  return { ...next, stream: updated };
}
