//! Streaming chat, reasoning, tool calls, and active model capabilities.

import type { DaemonEvent, DaemonHealth, ModelOption, ProviderModelEntry, ThinkLevel } from "../../lib/protocol";
import { extractPartialJsonStringField, nextEntryId } from "../defaults";
import { applyChatPlanDaemonEvent } from "./chatPlanSlice";
import type { ActiveModelCapabilities, FeroWorkbenchState, ToolStatus } from "../types";

function getActiveProviderAndModel(state: FeroWorkbenchState): {
  provider?: string;
  model?: string;
} {
  const activeOpt = state.modelOptions.find((m) => m.is_active || m.active);
  const provider =
    state.health?.active_provider || state.health?.provider || activeOpt?.id || undefined;
  const model =
    state.health?.active_model || state.health?.model || activeOpt?.model || undefined;
  return { provider, model };
}


export function resolveActiveModelCapabilities(
  modelOptions: ModelOption[],
  activeProvider?: string | null,
  activeModel?: string | null,
  health?: DaemonHealth | null,
): ActiveModelCapabilities {
  const opt =
    (activeProvider
      ? modelOptions.find((m) => m.id === activeProvider || m.provider === activeProvider)
      : undefined) ?? modelOptions.find((m) => m.is_active || m.active);

  const targetModel = activeModel || opt?.model || health?.active_model || health?.model;
  const entry: ProviderModelEntry | undefined =
    targetModel && opt?.models
      ? opt.models.find((m) => m.id === targetModel)
      : undefined;

  const contextWindow =
    (entry?.context_window && entry.context_window > 0 ? entry.context_window : null) ??
    (opt?.context_window && opt.context_window > 0 ? opt.context_window : null) ??
    (health?.max_context_tokens && health.max_context_tokens > 0
      ? health.max_context_tokens
      : null) ??
    32768;

  const maxOutputTokens =
    entry?.max_output_tokens ?? opt?.max_output_tokens ?? undefined;

  const supportsTools = entry?.supports_tools ?? opt?.supports_tools ?? true;

  const supportsThinking =
    entry?.supports_thinking ?? opt?.supports_thinking ?? health?.supports_thinking ?? false;

  let supportedThinkLevels: ThinkLevel[] = [];
  if (supportsThinking) {
    if (entry?.supported_think_levels && entry.supported_think_levels.length > 0) {
      supportedThinkLevels = entry.supported_think_levels;
    } else if (opt?.supported_think_levels && opt.supported_think_levels.length > 0) {
      supportedThinkLevels = opt.supported_think_levels;
    } else if (health?.supported_think_levels && health.supported_think_levels.length > 0) {
      supportedThinkLevels = health.supported_think_levels;
    } else {
      supportedThinkLevels = ["off", "low", "medium", "high"];
    }
  }

  return {
    contextWindow,
    maxOutputTokens: maxOutputTokens ?? undefined,
    supportsTools,
    supportsThinking,
    supportedThinkLevels,
  };
}

/** Epoch-guarded event application: silently drops late events from superseded project connections. */

export function applyChatDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "agent_state_changed": {
      const isTerminal =
        event.current === "idle" ||
        event.current === "completed" ||
        event.current === "failed" ||
        event.current === "cancelled";
      const nextStream = state.stream.map((item) => {
        if (item.kind === "assistant" && item.streaming && isTerminal) {
          return { ...item, streaming: false };
        }
        if (item.kind === "tool" && item.status === "running" && isTerminal) {
          return {
            ...item,
            status: "err" as const,
            error:
              item.error ??
              (event.reason
                ? `Stopped (${event.current}): ${event.reason}`
                : `Reconciled on agent ${event.current}`),
          };
        }
        return item;
      });
      if (
        event.reason &&
        (event.current === "failed" || event.current === "cancelled")
      ) {
        nextStream.push({
          id: nextEntryId("notice"),
          kind: "notice",
          level: event.current === "failed" ? "error" : "warn",
          text: `${event.current}: ${event.reason}`,
        });
      }
      return {
        ...state,
        agentState: event.current,
        liveCodeStream: isTerminal ? null : state.liveCodeStream,
        stream: nextStream,
      };
    }


    case "token_delta": {
      const addedTokens = Math.max(1, Math.floor(event.delta.length / 4));
      const { provider, model } = getActiveProviderAndModel(state);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          text: last.text + event.delta,
          provider: last.provider ?? provider,
          model: last.model ?? model,
          startedAtMs: last.startedAtMs ?? Date.now(),
        };
        return {
          ...state,
          tokensUsed: state.tokensUsed + addedTokens,
          stream: updated,
        };
      }
      return {
        ...state,
        tokensUsed: state.tokensUsed + addedTokens,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: event.delta,
            streaming: true,
            provider,
            model,
            startedAtMs: Date.now(),
          },
        ],
      };
    }


    case "reasoning_delta": {
      const { provider, model } = getActiveProviderAndModel(state);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          reasoning: (last.reasoning ?? "") + event.delta,
          provider: last.provider ?? provider,
          model: last.model ?? model,
          startedAtMs: last.startedAtMs ?? Date.now(),
        };
        return {
          ...state,
          stream: updated,
        };
      }
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: "",
            reasoning: event.delta,
            streaming: true,
            provider,
            model,
            startedAtMs: Date.now(),
          },
        ],
      };
    }


    case "user_message": {
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "user" && last.text === event.content) {
        return {
          ...state,
          verificationGate: null,
          loopBreakerNotice: null,
          completionNudge: null,
        };
      }
      return {
        ...state,
        verificationGate: null,
        loopBreakerNotice: null,
        completionNudge: null,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("user"),
            kind: "user",
            text: event.content,
          },
        ],
      };
    }


    case "model_changed": {
      const updatedOptions = state.modelOptions.map((opt) => {
        const match = opt.id === event.provider || opt.provider === event.provider;
        return {
          ...opt,
          is_active: match,
          active: match,
          model: match ? event.model : opt.model,
        };
      });
      const caps = resolveActiveModelCapabilities(
        updatedOptions,
        event.provider,
        event.model,
        state.health,
      );
      return {
        ...state,
        thinkLevel: event.think_level,
        modelOptions: updatedOptions,
        maxTokens: caps.contextWindow,
        health: state.health
          ? {
              ...state.health,
              provider: event.provider,
              active_provider: event.provider,
              model: event.model,
              active_model: event.model,
              max_context_tokens: caps.contextWindow,
              think_level: event.think_level,
              supports_thinking: caps.supportsThinking,
              supported_think_levels: caps.supportedThinkLevels,
            }
          : null,
      };
    }


    case "context_telemetry_updated": {
      return {
        ...state,
        contextTelemetry: event.telemetry,
        contextProfile: event.telemetry.profile,
        tokensUsed:
          event.telemetry.active_context_tokens > 0
            ? event.telemetry.active_context_tokens
            : state.tokensUsed,
        maxTokens:
          event.telemetry.context_window > 0
            ? event.telemetry.context_window
            : state.maxTokens,
      };
    }


    case "context_hard_reset": {
      if (event.before_tokens <= 0 && event.after_tokens <= 0) {
        return state;
      }
      const beforeK = (event.before_tokens / 1000).toFixed(1);
      const afterK = (event.after_tokens / 1000).toFixed(1);
      return {
        ...state,
        tokensUsed: event.after_tokens > 0 ? event.after_tokens : state.tokensUsed,
        stream: [
          ...state.stream,
          {
            id: `ctx-reset-${Date.now()}`,
            kind: "notice",
            level: "info",
            text: `⚡ Bağlam temizlendi (${beforeK}K → ${afterK}K token)`,
          },
        ],
      };
    }


    case "turn_telemetry": {
      const totalTokens = event.prompt_tokens + event.completion_tokens;
      let nextStream = state.stream;
      for (let i = state.stream.length - 1; i >= 0; i--) {
        const entry = state.stream[i];
        if (entry.kind === "assistant") {
          nextStream = [...state.stream];
          nextStream[i] = {
            ...entry,
            provider: entry.provider ?? event.provider,
            model: entry.model ?? event.model,
            durationMs: entry.durationMs ?? event.duration_ms,
            promptTokens: entry.promptTokens ?? event.prompt_tokens,
            completionTokens: entry.completionTokens ?? event.completion_tokens,
            totalTokens: entry.totalTokens ?? (totalTokens > 0 ? totalTokens : undefined),
          };
          break;
        }
      }
      return {
        ...state,
        tokensUsed: totalTokens > 0 ? totalTokens : state.tokensUsed,
        stream: nextStream,
        lastTelemetry: {
          agent_id: event.agent_id,
          provider: event.provider,
          model: event.model,
          ttft_ms: event.ttft_ms,
          duration_ms: event.duration_ms,
          prompt_tokens: event.prompt_tokens,
          completion_tokens: event.completion_tokens,
          tokens_per_sec: event.tokens_per_sec,
        },
      };
    }


    case "message_completed": {
      const active = getActiveProviderAndModel(state);
      const computedTotal =
        event.total_tokens ??
        (event.prompt_tokens !== undefined || event.completion_tokens !== undefined
          ? (event.prompt_tokens ?? 0) + (event.completion_tokens ?? 0)
          : undefined);
      const last = state.stream[state.stream.length - 1];
      if (last && last.kind === "assistant" && last.streaming) {
        const updated = [...state.stream];
        updated[updated.length - 1] = {
          ...last,
          text: last.text || event.message,
          streaming: false,
          provider: event.provider ?? last.provider ?? active.provider,
          model: event.model ?? last.model ?? active.model,
          durationMs:
            event.duration_ms ??
            last.durationMs ??
            (last.startedAtMs ? Math.max(0, Date.now() - last.startedAtMs) : undefined),
          promptTokens: event.prompt_tokens ?? last.promptTokens,
          completionTokens: event.completion_tokens ?? last.completionTokens,
          totalTokens: computedTotal ?? last.totalTokens,
        };
        return { ...state, stream: updated };
      }
      if (!event.message) return state;
      return {
        ...state,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("asst"),
            kind: "assistant",
            text: event.message,
            streaming: false,
            provider: event.provider ?? active.provider,
            model: event.model ?? active.model,
            durationMs: event.duration_ms,
            promptTokens: event.prompt_tokens,
            completionTokens: event.completion_tokens,
            totalTokens: computedTotal,
          },
        ],
      };
    }


    case "tool_call_started": {
      const closed = state.stream.map((item, idx) =>
        idx === state.stream.length - 1 &&
        item.kind === "assistant" &&
        item.streaming
          ? { ...item, streaming: false }
          : item,
      );
      const existingIdx = closed.findIndex(
        (item) => item.kind === "tool" && item.call_id === event.call_id,
      );
      if (existingIdx >= 0) {
        const updated = [...closed];
        const existing = updated[existingIdx];
        if (existing.kind === "tool") {
          updated[existingIdx] = {
            ...existing,
            tool: event.tool,
            args: event.args,
            status: "running",
          };
          return { ...state, stream: updated };
        }
      }
      return {
        ...state,
        stream: [
          ...closed,
          {
            id: nextEntryId("tool"),
            kind: "tool",
            call_id: event.call_id,
            tool: event.tool,
            args: event.args,
            status: "running",
          },
        ],
      };
    }


    case "tool_call_args_delta": {
      const prevRaw =
        state.liveCodeStream && state.liveCodeStream.toolCallId === event.tool_call_id
          ? state.liveCodeStream.rawArgs
          : "";
      const rawArgs = prevRaw + event.arguments_delta;
      const filePath =
        extractPartialJsonStringField(rawArgs, "path") ??
        (state.liveCodeStream?.toolCallId === event.tool_call_id
          ? state.liveCodeStream.filePath
          : null);
      const content =
        event.tool_name === "edit_file"
          ? extractPartialJsonStringField(rawArgs, "new_text") ?? ""
          : extractPartialJsonStringField(rawArgs, "content") ?? "";
      const oldText =
        event.tool_name === "edit_file"
          ? extractPartialJsonStringField(rawArgs, "old_text")
          : null;

      return {
        ...state,
        centerMode:
          state.followAiEdits && filePath ? "code" : state.centerMode,
        activityTab:
          state.followAiEdits && filePath ? "explorer" : state.activityTab,
        liveCodeStream: {
          toolCallId: event.tool_call_id,
          toolName: event.tool_name,
          rawArgs,
          filePath,
          content,
          oldText,
          active: true,
        },
      };
    }


    case "tool_call_finished": {
      const nextLiveStream =
        state.liveCodeStream && state.liveCodeStream.toolCallId === event.call_id
          ? null
          : state.liveCodeStream;
      const status: ToolStatus = event.ok
        ? "ok"
        : event.error?.toLowerCase().includes("denied")
          ? "denied"
          : "err";
      // Strictly reconcile by exact call_id (never fuzzy-match by tool name or index)
      const idx = state.stream.findIndex(
        (item) => item.kind === "tool" && item.call_id === event.call_id,
      );
      if (idx >= 0) {
        const existing = state.stream[idx];
        if (existing.kind === "tool") {
          const updated = [...state.stream];
          updated[idx] = {
            ...existing,
            status,
            duration_ms: event.duration_ms,
            output: event.output,
            error: event.error,
          };
          return { ...state, liveCodeStream: nextLiveStream, stream: updated };
        }
      }
      return {
        ...state,
        liveCodeStream: nextLiveStream,
        stream: [
          ...state.stream,
          {
            id: nextEntryId("tool"),
            kind: "tool",
            call_id: event.call_id,
            tool: event.tool,
            args: {},
            status,
            duration_ms: event.duration_ms,
            output: event.output,
            error: event.error,
          },
        ],
      };
    }


    default:
      return applyChatPlanDaemonEvent(state, event);
  }
}
