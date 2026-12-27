//! Swarm subagent live buffers and wave DAG event reducers.

import type { DaemonEvent, FailoverRecord, SubagentMailboxMessage, SubagentRunRow } from "../../lib/protocol";
import { appendBoundedBuffer, createEmptySubagentBuffer, nextEntryId } from "../defaults";
import {
  MAX_SUBAGENT_BUFFER,
  MAX_SUBAGENT_MAILBOX,
  MAX_SUBAGENT_TOOL_CALLS,
  type FeroWorkbenchState,
  type SubagentLiveBuffer,
  type SubagentToolCallEntry,
  type ToolStatus,
} from "../types";

export * from "./swarmActions";

export function applySwarmDaemonEvent(
  state: FeroWorkbenchState,
  event: DaemonEvent,
): FeroWorkbenchState | null {
  switch (event.type) {
    case "subagent_spawned": {
      const now = new Date().toISOString();
      const prevBuf = state.subagentLive[event.agent_id];
      const nextBuf: SubagentLiveBuffer = {
        ...(prevBuf ?? createEmptySubagentBuffer(event.agent_id, event.run_id)),
        agent_id: event.agent_id,
        run_id: event.run_id,
        role: event.role,
        task_name: event.task_name,
        status: "running",
        provider: event.provider,
        model: event.model,
        isolation: event.isolation,
        depth: event.depth,
        preloaded_skills: event.preloaded_skills ?? prevBuf?.preloaded_skills ?? [],
        error: null,
        updated_at: now,
      };
      const existingIdx = state.subagentRuns.findIndex(
        (r) => r.agent_id === event.agent_id,
      );
      const runRow: SubagentRunRow = {
        agent_id: event.agent_id,
        run_id: event.run_id,
        session_id: state.activeSessionId ?? "",
        task_name: event.task_name,
        role: event.role,
        status: "running",
        provider: event.provider,
        model: event.model,
        isolation: event.isolation,
        depth: event.depth,
        worktree_id: null,
        worktree_path: null,
        worktree_preserved: false,
        tokens_used: 0,
        duration_ms: 0,
        summary: "",
        changed_files_json: "[]",
        failover_history_json: "[]",
        messages_checkpoint_json: "[]",
        failure_kind: null,
        error: null,
        created_at: now,
        updated_at: now,
      };
      const nextRuns =
        existingIdx >= 0
          ? state.subagentRuns.map((r, i) =>
              i === existingIdx ? { ...r, ...runRow, created_at: r.created_at } : r,
            )
          : [runRow, ...state.subagentRuns].slice(0, 100);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
        selectedSubagentId: state.selectedSubagentId ?? event.agent_id,
      };
    }


    case "subagent_status_changed": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        status: event.status,
        error:
          event.reason && (event.status === "failed" || event.status === "cancelled")
            ? event.reason
            : prevBuf.error,
        updated_at: now,
      };
      const nextRuns = state.subagentRuns.map((r) =>
        r.agent_id === event.agent_id
          ? {
              ...r,
              status: event.status,
              error:
                event.reason && (event.status === "failed" || event.status === "cancelled")
                  ? event.reason
                  : r.error,
              updated_at: now,
            }
          : r,
      );
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }


    case "subagent_token_delta": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const addedTokens = Math.max(1, Math.floor(event.delta.length / 4));
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            streamText: appendBoundedBuffer(
              prevBuf.streamText,
              event.delta,
              MAX_SUBAGENT_BUFFER,
            ),
            tokens_used: prevBuf.tokens_used + addedTokens,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "subagent_reasoning_delta": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            reasoningText: appendBoundedBuffer(
              prevBuf.reasoningText,
              event.delta,
              MAX_SUBAGENT_BUFFER,
            ),
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "subagent_tool_call_started": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const nextCalls: SubagentToolCallEntry[] = [
        ...prevBuf.toolCalls,
        {
          call_id: event.call_id,
          tool: event.tool,
          args: event.args ?? {},
          status: "running" as const,
        },
      ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "subagent_tool_call_finished": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const status: ToolStatus = event.ok
        ? "ok"
        : event.error?.toLowerCase().includes("denied")
          ? "denied"
          : "err";
      const idx = prevBuf.toolCalls.findIndex((c) => c.call_id === event.call_id);
      const nextCalls: SubagentToolCallEntry[] =
        idx >= 0
          ? prevBuf.toolCalls.map((c, i) =>
              i === idx
                ? {
                    ...c,
                    status,
                    duration_ms: event.duration_ms,
                    error: event.error,
                  }
                : c,
            )
          : [
              ...prevBuf.toolCalls,
              {
                call_id: event.call_id,
                tool: event.tool,
                args: {},
                status,
                duration_ms: event.duration_ms,
                error: event.error,
              },
            ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "subagent_failover": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const record: FailoverRecord = {
        timestamp: now,
        from_provider: event.from_provider,
        from_model: event.from_model,
        to_provider: event.to_provider,
        to_model: event.to_model,
        reason: event.reason,
        tier: event.tier,
      };
      const nextFailovers = [...prevBuf.failovers, record].slice(-32);
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        previousProvider: event.from_provider,
        previousModel: event.from_model,
        provider: event.to_provider,
        model: event.to_model,
        failovers: nextFailovers,
        updated_at: now,
      };
      const nextRuns = state.subagentRuns.map((r) =>
        r.agent_id === event.agent_id
          ? {
              ...r,
              provider: event.to_provider,
              model: event.to_model,
              failover_history_json: JSON.stringify(nextFailovers),
              updated_at: now,
            }
          : r,
      );
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }


    case "subagent_mailbox_message": {
      const now = new Date().toISOString();
      const msg: SubagentMailboxMessage = {
        id: nextEntryId("mbx"),
        run_id: event.run_id,
        from_agent: event.from_agent,
        to_agent: event.to_agent,
        subject: event.subject,
        body: event.body,
        created_at: now,
      };
      const nextLive = { ...state.subagentLive };
      const targets = new Set<string>([event.from_agent]);
      if (event.to_agent === "*" || event.to_agent === "all") {
        for (const id of Object.keys(nextLive)) {
          targets.add(id);
        }
      } else {
        targets.add(event.to_agent);
      }
      for (const agentId of targets) {
        const existing =
          nextLive[agentId] ?? createEmptySubagentBuffer(agentId, event.run_id);
        nextLive[agentId] = {
          ...existing,
          mailbox: [...existing.mailbox, msg].slice(-MAX_SUBAGENT_MAILBOX),
          updated_at: now,
        };
      }
      const nextInspect =
        state.subagentInspect &&
        (state.subagentInspect.run.agent_id === event.from_agent ||
          state.subagentInspect.run.agent_id === event.to_agent ||
          event.to_agent === "*" ||
          event.to_agent === "all")
          ? {
              ...state.subagentInspect,
              mailbox: [...state.subagentInspect.mailbox, msg].slice(-MAX_SUBAGENT_MAILBOX),
            }
          : state.subagentInspect;
      return {
        ...state,
        subagentLive: nextLive,
        subagentInspect: nextInspect,
      };
    }


    case "subagent_completed": {
      const now = new Date().toISOString();
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const changedFiles = event.changed_files ?? prevBuf.changed_files;
      const reconciledCalls: SubagentToolCallEntry[] = prevBuf.toolCalls.map((tc) =>
        tc.status === "running"
          ? {
              ...tc,
              status: "aborted" as const,
              error: tc.error ?? `Aborted on subagent ${event.status}`,
            }
          : tc,
      );
      const nextBuf: SubagentLiveBuffer = {
        ...prevBuf,
        role: event.role || prevBuf.role,
        status: event.status,
        summary: event.summary,
        tokens_used: event.tokens_used,
        duration_ms: event.duration_ms,
        changed_files: changedFiles,
        toolCalls: reconciledCalls,
        worktree_id: event.worktree_id ?? prevBuf.worktree_id ?? null,
        error: event.error ?? null,
        updated_at: now,
      };
      const existingIdx = state.subagentRuns.findIndex(
        (r) => r.agent_id === event.agent_id,
      );
      const nextRuns =
        existingIdx >= 0
          ? state.subagentRuns.map((r, i) =>
              i === existingIdx
                ? {
                    ...r,
                    role: event.role || r.role,
                    status: event.status,
                    summary: event.summary,
                    tokens_used: event.tokens_used,
                    duration_ms: event.duration_ms,
                    changed_files_json: JSON.stringify(changedFiles),
                    worktree_id: event.worktree_id ?? r.worktree_id ?? null,
                    error: event.error ?? null,
                    updated_at: now,
                  }
                : r,
            )
          : [
              {
                agent_id: event.agent_id,
                run_id: event.run_id,
                session_id: state.activeSessionId ?? "",
                task_name: prevBuf.task_name,
                role: event.role,
                status: event.status,
                provider: prevBuf.provider,
                model: prevBuf.model,
                isolation: prevBuf.isolation,
                depth: prevBuf.depth,
                worktree_id: event.worktree_id ?? null,
                worktree_path: null,
                worktree_preserved: false,
                tokens_used: event.tokens_used,
                duration_ms: event.duration_ms,
                summary: event.summary,
                changed_files_json: JSON.stringify(changedFiles),
                failover_history_json: JSON.stringify(prevBuf.failovers),
                messages_checkpoint_json: "[]",
                failure_kind: null,
                error: event.error ?? null,
                created_at: now,
                updated_at: now,
              },
              ...state.subagentRuns,
            ].slice(0, 100);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: nextBuf,
        },
        subagentRuns: nextRuns,
      };
    }


    case "swarm_config_changed":
      return {
        ...state,
        swarmConfig: event.config,
        fullConfig: state.fullConfig
          ? { ...state.fullConfig, swarm: event.config }
          : null,
      };


    case "wave_state_changed": {
      const existingIdx = state.swarmWaves.findIndex(
        (w) => w.wave_index === event.wave.wave_index,
      );
      const nextWaves =
        existingIdx >= 0
          ? state.swarmWaves.map((w, i) => (i === existingIdx ? event.wave : w))
          : [...state.swarmWaves, event.wave];
      nextWaves.sort((a, b) => a.wave_index - b.wave_index);
      return {
        ...state,
        swarmWaves: nextWaves,
      };
    }


    case "subagent_phase_changed": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            waveIndex: event.wave_index,
            phase: event.phase,
            startedAtMs: event.started_at_ms,
            llmWaitMs: event.llm_wait_ms,
            toolExecMs: event.tool_exec_ms,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "shell_retry_observed": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, "");
      const nextRetries = [...(prevBuf.shellRetries ?? []), event.telemetry].slice(-20);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            shellRetries: nextRetries,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    case "worker_tool_aborted": {
      const prevBuf =
        state.subagentLive[event.agent_id] ??
        createEmptySubagentBuffer(event.agent_id, event.run_id);
      const idx = prevBuf.toolCalls.findIndex((c) => c.call_id === event.call_id);
      const nextCalls: SubagentToolCallEntry[] =
        idx >= 0
          ? prevBuf.toolCalls.map((c, i) =>
              i === idx
                ? {
                    ...c,
                    status: "aborted" as const,
                    error: event.reason || c.error,
                  }
                : c,
            )
          : [
              ...prevBuf.toolCalls,
              {
                call_id: event.call_id,
                tool: event.tool,
                args: {},
                status: "aborted" as const,
                error: event.reason,
              },
            ].slice(-MAX_SUBAGENT_TOOL_CALLS);
      return {
        ...state,
        subagentLive: {
          ...state.subagentLive,
          [event.agent_id]: {
            ...prevBuf,
            toolCalls: nextCalls,
            updated_at: new Date().toISOString(),
          },
        },
      };
    }


    default:
      return null;
  }
}
